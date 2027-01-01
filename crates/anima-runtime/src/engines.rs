// SPDX-License-Identifier: MIT

//! Selected speech engines and bounded, one-time media decoding.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anima_core::settings::{HearingSettings, SpeechSettings};
use anima_speech::{SpeechSynthesizer, SynthesizeOptions, TtsProviderConfig, TtsProviderKind};
use anima_stt::{SttClient, SttRequest};
use futures_util::StreamExt;
use serde_json::{Map, Value};

use crate::downloads::{self, ModelId, ModelInfo};
use crate::onboarding::{SetupHearing, SetupSpeech, SETUP_SPEECH_SAMPLE};
use crate::voice::{
    apply_ust, caption_text, is_virtual_provider, saved_speech, selected_profile, Pcm, UstOptions,
    VoiceError, VoiceRoute,
};
use crate::{ProfilePaths, RuntimeError, RuntimeHandle, Services};

/// A profile-relative choice, never an absolute path or a remote model ID.
/// Only an explicit selection writes this value, not completing a download.
pub const MANAGED_WHISPER_MODEL: &str = "file:anima-managed/whisper";

/// Maximum encoded clip size, retaining the former media-import limit.
pub const MAX_MEDIA_BYTES: usize = 50 * 1024 * 1024;
/// Maximum mono PCM16 input length accepted by whole-utterance transcription.
pub const MAX_TRANSCRIPTION_SAMPLES: usize = MAX_MEDIA_BYTES / 2;
const MAX_TEXT_BYTES: usize = 100_000;
const ENGINE_TIMEOUT: Duration = Duration::from_secs(120);
const DECODE_LIMITS: rune_audio::DecodeLimits = rune_audio::DecodeLimits {
    max_frames: 16 * 1024 * 1024,
    max_channels: 32,
    max_sample_rate: 192_000,
    max_bytes: 64 * 1024 * 1024,
};

/// Scan a RIFF/WAVE header for the `fmt ` format tag, if the container is a
/// WAVE at all. A malformed `fmt` chunk fails closed; foreign containers are
/// left to the decoder.
fn wave_pcm_tag(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        if id == b"fmt " {
            if size < 16 || pos + 10 > bytes.len() {
                return Some(0);
            }
            return Some(u16::from_le_bytes([bytes[pos + 8], bytes[pos + 9]]));
        }
        pos += 8 + size + (size & 1);
    }
    None
}

/// Decode one bounded, encoded audio container to owned interleaved PCM.
///
/// The container supplies the actual rate and channel count. Unrecognized or
/// malformed containers are errors, never implicitly reinterpreted as raw PCM.
/// No device, file, subprocess or network access is performed.
pub fn decode_audio(bytes: &[u8]) -> Result<Pcm, VoiceError> {
    decode_limited(bytes, &DECODE_LIMITS)
}

fn decode_limited(bytes: &[u8], limits: &rune_audio::DecodeLimits) -> Result<Pcm, VoiceError> {
    if bytes.is_empty() || bytes.len() > MAX_MEDIA_BYTES {
        return Err(VoiceError::InvalidAudio);
    }
    // Legacy WAVE admission accepts linear PCM, IEEE float, G.711 A-law and
    // mu-law, and extensible containers whose subformat GUID resolves to one
    // of those. Companded ADPCM and other declarations fail closed.
    if let Some(tag) = wave_pcm_tag(bytes) {
        if !matches!(tag, 1 | 3 | 6 | 7 | 0xFFFE) {
            return Err(VoiceError::InvalidAudio);
        }
    }
    let decoded =
        rune_audio::decode_with_limits(bytes, limits).map_err(|_| VoiceError::InvalidAudio)?;
    Ok(Pcm {
        rate: decoded.info.sample_rate,
        channels: decoded.info.channels,
        samples: decoded.samples,
    })
}

/// Decode explicitly identified signed little-endian PCM16 without a container.
///
/// Metadata must be nonzero and bounded; incomplete samples or channel frames
/// are rejected. This does not guess a format or substitute a default rate.
pub fn decode_pcm16(bytes: &[u8], rate: u32, channels: u16) -> Result<Pcm, VoiceError> {
    if bytes.len() > MAX_MEDIA_BYTES {
        return Err(VoiceError::InvalidAudio);
    }
    DECODE_LIMITS
        .validate_stream(rate, channels)
        .map_err(|_| VoiceError::InvalidAudio)?;
    let mut samples = Vec::new();
    rune_audio::decode_pcm_packet(
        rune_audio::EbmlCodec::PcmIntLit,
        bytes,
        channels,
        Some(16),
        &DECODE_LIMITS,
        &mut samples,
    )
    .map_err(|_| VoiceError::InvalidAudio)?;
    Ok(Pcm {
        samples,
        rate,
        channels,
    })
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Identity {
    family: String,
    instance: String,
}

#[derive(Clone, PartialEq, Eq)]
enum NativeSpec {
    Whisper(PathBuf),
    // Never reuse a path-based client for a managed selection, even when
    // the user previously entered the same filename manually.
    ManagedWhisper,
    Kokoro {
        model: PathBuf,
        voices: PathBuf,
        voice: String,
        espeak: Option<PathBuf>,
    },
}

#[derive(Clone)]
enum NativeClient {
    #[cfg_attr(not(feature = "kokoro"), allow(dead_code))]
    Speech(Arc<dyn SpeechSynthesizer>),
    #[cfg_attr(not(feature = "whisper-local"), allow(dead_code))]
    Hearing(Arc<dyn SttClient>),
}

struct CachedNative {
    spec: NativeSpec,
    client: NativeClient,
}

/// Profile-owned native inference clients, initialized only by explicit use.
///
/// A retained client is *prepared*, not proof that its lazy native model has
/// finished loading. No constructor probes assets, starts engines or downloads.
#[derive(Default)]
pub struct Engines {
    native: Mutex<HashMap<Identity, CachedNative>>,
}

impl Engines {
    /// Release this profile's retained clients when admission closes.
    pub(crate) fn stop(&self) {
        self.native
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    fn prepare(
        services: &Services,
        identity: &Identity,
        spec: NativeSpec,
    ) -> Result<NativeClient, VoiceError> {
        let mut clients = services
            .engines
            .native
            .lock()
            .map_err(|_| VoiceError::Failed)?;
        if let Some(cached) = clients.get(identity).filter(|cached| cached.spec == spec) {
            return Ok(cached.client.clone());
        }
        // Constructors are lazy; native inference never runs under this lock.
        // A failed replacement leaves the previous client owned, but is never
        // used as a fallback for the rejected configuration.
        let client = build_native(services, &spec)?;
        clients.insert(
            identity.clone(),
            CachedNative {
                spec,
                client: client.clone(),
            },
        );
        Ok(client)
    }
}

struct Account {
    identity: Identity,
    config: Map<String, Value>,
}

impl Account {
    fn from_config(identity: Identity, config: Value) -> Result<Self, VoiceError> {
        let Value::Object(config) = config else {
            return Err(VoiceError::Unavailable);
        };
        Ok(Self { identity, config })
    }
}

struct CloudStt {
    base_url: String,
    api_key: Option<String>,
    model: Option<String>,
}

/// Where a saved dictation route will send a recording, without client credentials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranscriptionDestination {
    /// Audio stays on this device. This does not imply model availability.
    LocalWhisper,
    /// An OpenAI-compatible account, including the resolved primary instance.
    Remote {
        /// Exact account selector. The empty instance is spelled as :*.
        selector: String,
    },
}

/// Whether a device or account label may be displayed verbatim for consent.
/// Reject suspicious labels rather than sanitizing distinct names into one.
pub fn is_safe_recording_label(label: &str) -> bool {
    if label.is_empty() || label.trim() != label || label.chars().any(|c| {
        c.is_control() || matches!(c, '\u{00ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    }) {
        return false;
    }
    let lower = label.to_ascii_lowercase();
    !lower.contains("://")
        && !lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .any(|word| {
                word == "bearer"
                    || ["sk-", "ghp_", "github_pat_"]
                        .iter()
                        .any(|prefix| word.starts_with(prefix))
            })
        && !label
            .match_indices(['=', ':'])
            .any(|(index, _)| anima_core::providers::is_secret_config_key(&label[..index]))
}

// Preparing a retained native client is reserved for actual transcription.
// Setup checks resolve this same configuration without opening either client.
enum TranscriptionSource {
    Whisper(Identity, NativeSpec),
    Cloud(CloudStt),
}

struct TranscriptionPlan {
    source: TranscriptionSource,
    language: Option<String>,
    prompt: Option<String>,
}

struct Transcription {
    client: Arc<dyn SttClient>,
    model: Option<String>,
    language: Option<String>,
    prompt: Option<String>,
}

pub(crate) enum Synthesis {
    Client {
        client: Arc<dyn SpeechSynthesizer>,
        voice: String,
        options: SynthesizeOptions,
    },
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    Piper(PiperPlan),
}

impl Synthesis {
    pub(crate) async fn render(&self, text: &str) -> Result<Pcm, VoiceError> {
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
            return Err(VoiceError::InvalidAudio);
        }
        tokio::time::timeout(ENGINE_TIMEOUT, async {
            let bytes = match self {
                Synthesis::Client {
                    client,
                    voice,
                    options,
                } => {
                    let mut stream = client
                        .synthesize(text, voice, options)
                        .await
                        .map_err(speech_error)?;
                    let mut bytes = Vec::new();
                    while let Some(chunk) = stream.next().await {
                        let chunk = chunk.map_err(speech_error)?;
                        append_audio(&mut bytes, &chunk, MAX_MEDIA_BYTES)?;
                    }
                    bytes
                }
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                Synthesis::Piper(plan) => plan.run(text).await?,
            };
            tokio::task::spawn_blocking(move || {
                let pcm = decode_audio(&bytes)?;
                if pcm.samples.is_empty() {
                    return Err(VoiceError::InvalidAudio);
                }
                Ok(pcm)
            })
            .await
            .map_err(|_| VoiceError::Failed)?
        })
        .await
        .map_err(|_| VoiceError::Failed)?
    }
}

/// A reviewed speech destination without credentials, endpoint or model configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditionAccount {
    selector: String,
    label: String,
    revision: i64,
}

impl AuditionAccount {
    /// Exact account, including an explicit `:*` for the default row.
    pub fn selector(&self) -> &str {
        &self.selector
    }

    /// Account name for display alongside the unambiguous selector.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Piper chooses a voice through the configured model, not a speaker ID.
    pub fn accepts_voice(&self) -> bool {
        normalize_speech(split_selection(&self.selector).0) != "piper-local"
    }
}

impl VoiceRoute {
    async fn synthesis_plan(&self) -> Result<(Synthesis, UstOptions), VoiceError> {
        let route = self.clone();
        // Selection, saved credentials and the revision check must see the
        // same commit. The writer gate is released before provider I/O.
        self.handle
            .write(move |services| {
                route.check_output()?;
                synthesis(services, saved_speech(services)?)
            })
            .await
    }

    /// Synthesize a spoken copy with the saved profile's transform, using only
    /// the account authorized before the preview began. No device is opened.
    pub async fn synthesize(&self, text: &str) -> Result<Pcm, VoiceError> {
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
            return Err(VoiceError::InvalidAudio);
        }
        let _permit = self.handle.acquire()?;
        let (plan, ust) = self.synthesis_plan().await?;
        self.check_output()?;
        // The explicit playground supplies source text, not the queue's
        // already-transformed clips. Keep both authored and generated controls
        // out of this single preview request without applying UST twice.
        let source = caption_text(text);
        let transformed = ust.enabled.then(|| apply_ust(&source, Some(&ust)));
        let spoken = transformed.as_deref().map(caption_text).unwrap_or(source);
        self.render_preview(plan, &spoken).await
    }

    /// Render explicit playground text on exactly the reviewed account. Any
    /// voice override lasts only for this call. No chat profile rules apply.
    pub async fn synthesize_audition(
        &self,
        account: AuditionAccount,
        voice: String,
        text: &str,
    ) -> Result<Pcm, VoiceError> {
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES {
            return Err(VoiceError::InvalidAudio);
        }
        if voice.len() > 256
            || voice.chars().any(char::is_control)
            || (!account.accepts_voice() && !voice.trim().is_empty())
        {
            return Err(VoiceError::Unavailable);
        }
        let _permit = self.handle.acquire()?;
        let route = self.clone();
        let plan = self
            .handle
            .write(move |services| {
                route.check_output()?;
                let mut settings = saved_speech(services)?;
                if !(settings.output_volume > 0.0 && settings.output_volume <= 1.0) {
                    return Err(VoiceError::Denied);
                }
                // A saved profile's model and voice may belong to another account.
                settings.active_provider = account.selector;
                settings.active_model.clear();
                settings.voice = if voice.trim().len() == voice.len() {
                    voice
                } else {
                    voice.trim().to_owned()
                };
                engine_plan(services, settings, Some(account.revision))
            })
            .await?;
        self.render_preview(plan, &caption_text(text)).await
    }

    /// Synthesize only the disclosed setup sentence using the uncommitted
    /// selection. A virtual profile could redirect the request or transform
    /// its text; no profile, UST replacements or chat content enter this call.
    pub async fn synthesize_setup_sample(&self, request: SetupSpeech) -> Result<Pcm, VoiceError> {
        let _permit = self.handle.acquire()?;
        let route = self.clone();
        let plan = self
            .handle
            .write(move |services| {
                route.check_output()?;
                let mut settings = saved_speech(services)?;
                let volume = settings.output_volume as f32;
                if !(volume > 0.0 && volume <= 1.0) {
                    return Err(VoiceError::Denied);
                }
                if is_virtual_provider(&request.provider) {
                    return Err(VoiceError::Unavailable);
                }
                request
                    .apply(&mut settings)
                    .map_err(|_| VoiceError::Unavailable)?;
                engine_plan(services, settings, None)
            })
            .await?;
        self.render_preview(plan, SETUP_SPEECH_SAMPLE).await
    }

    async fn render_preview(&self, plan: Synthesis, spoken: &str) -> Result<Pcm, VoiceError> {
        self.check_output()?;
        let mut revoked = self.output.clone();
        tokio::select! {
            biased;
            _ = revoked.changed() => Err(VoiceError::Cancelled),
            result = plan.render(spoken) => {
                self.check_output()?;
                result
            }
        }
    }

    /// Check the draft account and local Whisper asset, not network access,
    /// inference, microphone consent or model compatibility. No client is started.
    pub async fn check_setup_hearing(&self, request: SetupHearing) -> Result<(), VoiceError> {
        let route = self.clone();
        self.handle
            .write(move |services| {
                route.check_input()?;
                transcription(services, Some(request)).map(|_| ())
            })
            .await?;
        self.check_input()
    }

    /// Transcribe one explicitly recorded setup sample on the route captured
    /// before consent. This does not submit a message or save a preference.
    pub async fn transcribe_setup_sample(
        &self,
        request: SetupHearing,
        pcm: Vec<i16>,
    ) -> Result<String, VoiceError> {
        self.transcribe_selected(pcm, Some(request)).await
    }

    /// Resolve the saved route before consent, without opening a model or a device.
    pub async fn transcription_destination(&self) -> Result<TranscriptionDestination, VoiceError> {
        let route = self.clone();
        let destination = self
            .handle
            .write(move |services| {
                route.check_input()?;
                let (settings, account) = transcription_account(services, None)?;
                let hint = hearing_model(&settings)?;
                let Identity { family, instance } = account.identity;
                if family == "whisper-local" {
                    return Ok::<_, VoiceError>(TranscriptionDestination::LocalWhisper);
                }
                cloud_stt(&family, &account.config, hint)?;
                let instance = if instance.is_empty() { "*" } else { &instance };
                Ok(TranscriptionDestination::Remote {
                    selector: format!("{family}:{instance}"),
                })
            })
            .await?;
        self.check_input()?;
        Ok(destination)
    }

    /// Transcribe a recording on the route captured before consent or picking.
    /// A changed account or listening configuration never receives the samples.
    pub async fn transcribe(&self, pcm: Vec<i16>) -> Result<String, VoiceError> {
        self.transcribe_selected(pcm, None).await
    }

    async fn transcribe_selected(
        &self,
        pcm: Vec<i16>,
        setup: Option<SetupHearing>,
    ) -> Result<String, VoiceError> {
        if pcm.is_empty() || pcm.len() > MAX_TRANSCRIPTION_SAMPLES {
            return Err(VoiceError::InvalidAudio);
        }
        let _permit = self.handle.acquire()?;
        let route = self.clone();
        let selected = self
            .handle
            .write(move |services| {
                route.check_input()?;
                transcription(services, setup)?.prepare(services)
            })
            .await?;
        selected.recognize(self, pcm).await
    }
}

impl Transcription {
    async fn recognize(self, route: &VoiceRoute, pcm: Vec<i16>) -> Result<String, VoiceError> {
        route.check_input()?;
        let request = SttRequest {
            pcm_s16le: pcm,
            sample_rate: anima_stt::SAMPLE_RATE_HZ,
            model: self.model,
            language: self.language,
            prompt: self.prompt,
        };
        tokio::select! {
            biased;
            _ = route.input_revoked() => Err(VoiceError::Cancelled),
            result = tokio::time::timeout(ENGINE_TIMEOUT, self.client.transcribe_pcm(request)) => {
                route.check_input()?;
                result.map_err(|_| VoiceError::Failed)?.map_err(|_| VoiceError::Failed)
            }
        }
    }
}

impl RuntimeHandle {
    /// Enabled, configured speech accounts for a one-off audition. Do not infer
    /// a primary, start a model, discover voices over the network or save edits.
    pub async fn audition_accounts(&self) -> Result<Vec<AuditionAccount>, VoiceError> {
        let accounts = self
            .providers()
            .await
            .map_err(|_| VoiceError::Unavailable)?;
        Ok(accounts
            .into_iter()
            .filter_map(|row| {
                if !row.enabled || row.instance_id.as_deref() == Some("*") {
                    return None;
                }
                let family = normalize_speech(&row.id);
                let available = match family {
                    "piper-local" => !cfg!(any(target_os = "android", target_os = "ios")),
                    "kokoro-local" => cfg!(feature = "kokoro"),
                    _ => anima_speech::find_tts_provider(family).is_some_and(|def| {
                        !matches!(
                            def.kind,
                            TtsProviderKind::Unsupported | TtsProviderKind::Noop
                        )
                    }),
                };
                if !available {
                    return None;
                }
                let instance = row.instance_id.as_deref().unwrap_or_default();
                let selector = crate::providers::validation_identity(&row.id, instance);
                if engine_selection(&selector) != Some((row.id.as_str(), Some(instance))) {
                    return None;
                }
                Some(AuditionAccount {
                    selector,
                    label: row.label.unwrap_or_default(),
                    revision: row.updated_at,
                })
            })
            .collect())
    }

    /// Synthesize bounded media with the selected voice transform, without playback.
    pub async fn synthesize(&self, text: &str) -> Result<Pcm, VoiceError> {
        self.voice_route()?.synthesize(text).await
    }

    /// Transcribe mono 16 kHz signed PCM16 with the selected whole-utterance engine.
    /// Use `voice_route` before a deferred picker or microphone operation.
    pub async fn transcribe(&self, pcm: Vec<i16>) -> Result<String, VoiceError> {
        self.voice_route()?.transcribe(pcm).await
    }

    /// Retain a real, lazily initialized Kokoro or Whisper inference client.
    ///
    /// `true` means that a client is now retained, including an existing one.
    /// Asset validation is explicit and never downloads or runs inference.
    /// It does not claim that the native model has already been loaded.
    pub async fn prepare_engine(&self, id: &str, instance: &str) -> Result<bool, VoiceError> {
        let identity = native_identity(id, instance)?;
        self.read(move |services| identity.prepare(services, None))
            .await
    }

    /// Release this profile's cached engine client; a second release is false.
    ///
    /// An already accepted inference owns its own reference until it finishes.
    pub async fn release_engine(&self, id: &str, instance: &str) -> Result<bool, VoiceError> {
        let identity = native_identity(id, instance)?;
        self.read(move |services| identity.release(&services.engines))
            .await
    }

    /// Report real cache ownership, without probing a device, model or server.
    pub async fn engine_prepared(&self, id: &str, instance: &str) -> Result<bool, VoiceError> {
        let identity = native_identity(id, instance)?;
        self.read(move |services| identity.prepared(&services.engines))
            .await
    }
}

impl Identity {
    // An editor supplies the exact saved configuration it admitted under the
    // profile write gate. Only unguarded callers may resolve an implicit local default.
    pub(crate) fn prepare(
        self,
        services: &Services,
        reviewed: Option<Value>,
    ) -> Result<bool, VoiceError> {
        let account = match reviewed {
            Some(config) => Account::from_config(self, config)?,
            None => account(services, &self.family, Some(&self.instance), true, None)?,
        };
        let spec = native_spec(services, &account)?;
        Engines::prepare(services, &account.identity, spec)?;
        Ok(true)
    }

    pub(crate) fn release(&self, engines: &Engines) -> Result<bool, VoiceError> {
        Ok(engines
            .native
            .lock()
            .map_err(|_| VoiceError::Failed)?
            .remove(self)
            .is_some())
    }

    pub(crate) fn prepared(&self, engines: &Engines) -> Result<bool, VoiceError> {
        Ok(engines
            .native
            .lock()
            .map_err(|_| VoiceError::Failed)?
            .contains_key(self))
    }
}

fn append_audio(bytes: &mut Vec<u8>, chunk: &[u8], cap: usize) -> Result<(), VoiceError> {
    if chunk.len() > cap.saturating_sub(bytes.len()) {
        return Err(VoiceError::InvalidAudio);
    }
    let needed = bytes.len() + chunk.len();
    if needed > bytes.capacity() {
        let capacity = bytes.capacity().saturating_mul(2).max(needed).min(cap);
        bytes
            .try_reserve_exact(capacity - bytes.len())
            .map_err(|_| VoiceError::Failed)?;
    }
    bytes.extend_from_slice(chunk);
    Ok(())
}

pub(crate) fn normalize_speech(id: &str) -> &str {
    match id.trim() {
        "kokoro" => "kokoro-local",
        "piper" => "piper-local",
        "moss" => "moss-nano-local",
        "pocket" => "pocket-tts-local",
        "ming3" => "ming3-local",
        other => other,
    }
}

pub(crate) fn speech_family(id: &str) -> bool {
    let family = normalize_speech(id);
    family == "piper-local" || anima_speech::find_tts_provider(family).is_some()
}

pub(crate) fn split_selection(selected: &str) -> (&str, Option<&str>) {
    match selected.trim().split_once(':') {
        Some((family, rest)) => {
            let family = family.trim();
            let mut instance = rest.trim();
            while let Some(rest) = instance
                .strip_prefix(family)
                .and_then(|rest| rest.strip_prefix(':'))
            {
                instance = rest;
            }
            (family, Some(if instance == "*" { "" } else { instance }))
        }
        None => (selected.trim(), None),
    }
}

// Never retarget a malformed qualifier: `:*` explicitly selects the default,
// while a bare family follows its primary and `family:` is invalid.
pub(crate) fn engine_selection(provider: &str) -> Option<(&str, Option<&str>)> {
    let (family, instance) = split_selection(provider);
    if family.is_empty() || anima_core::providers::is_retired_provider_id(family) {
        return None;
    }
    if provider.split_once(':').is_some_and(|(id, suffix)| {
        id != family
            || suffix.is_empty()
            || instance != Some(if suffix == "*" { "" } else { suffix })
    }) {
        return None;
    }
    Some((family, instance))
}

fn hearing_provider(selected: &str) -> &str {
    if selected.trim().is_empty() {
        "whisper-local"
    } else {
        selected
    }
}

pub(crate) fn native_identity(id: &str, instance: &str) -> Result<Identity, VoiceError> {
    let family = id.trim();
    if !matches!(normalize_speech(family), "kokoro-local" | "whisper-local") {
        return Err(VoiceError::Unavailable);
    }
    let instance = anima_core::providers::clean_instance_infix(family, Some(instance.trim()));
    Ok(Identity {
        family: family.into(),
        instance: if instance == "*" {
            String::new()
        } else {
            instance
        },
    })
}

fn account(
    services: &Services,
    family: &str,
    instance: Option<&str>,
    local: bool,
    reviewed_revision: Option<i64>,
) -> Result<Account, VoiceError> {
    let repo = services.core.provider_repo();
    let row = match instance {
        // `:*` already decoded to the empty instance. A literal `*` row
        // is a different account, not a replacement for a missing default.
        Some(instance) => repo.get_instance(family, instance),
        None => repo.get(family),
    }
    .map_err(|_| VoiceError::Runtime(RuntimeError::Store))?;
    match row {
        Some(row) => {
            if reviewed_revision.is_some_and(|revision| revision != row.updated_at) {
                return Err(VoiceError::Cancelled);
            }
            // Resolve the original row first. Filtering before selection could
            // redirect a retired primary's text or recording to the default.
            if !row.enabled
                || !anima_core::providers::is_supported_provider(&row)
                || (instance.is_none()
                    && !row.is_primary
                    && !row.instance_id.is_empty()
                    && row.instance_id != "*")
            {
                return Err(VoiceError::Unavailable);
            }
            // A physical star is not addressable as an exact account. Never
            // describe it as the empty instance when reviewing a recording.
            if family == "whisper-local"
                || crate::provider_tools::cloud_transcription(family).is_some()
            {
                let id = &row.instance_id;
                if !id.is_empty()
                    && (id == "*"
                        || !is_safe_recording_label(id)
                        || id
                            .strip_prefix(family)
                            .is_some_and(|rest| rest.starts_with(':'))
                        || crate::provider_tools::Secrets::from_config(&row.config)
                            .contains_in_metadata(id))
                {
                    return Err(VoiceError::Unavailable);
                }
            }
            let instance = if row.instance_id == "*" {
                String::new()
            } else {
                row.instance_id
            };
            Account::from_config(
                Identity {
                    family: family.into(),
                    instance,
                },
                row.config,
            )
        }
        None if local && instance.unwrap_or("").is_empty() => Ok(Account {
            identity: Identity {
                family: family.into(),
                instance: String::new(),
            },
            config: Map::new(),
        }),
        None => Err(VoiceError::Unavailable),
    }
}

fn text_field<'a>(
    config: &'a Map<String, Value>,
    keys: &[&str],
) -> Result<Option<&'a str>, VoiceError> {
    match keys.iter().find_map(|key| config.get(*key)) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.trim()).filter(|value| !value.is_empty())),
        Some(_) => Err(VoiceError::Unavailable),
    }
}

fn key_field(config: &Map<String, Value>) -> Result<Option<String>, VoiceError> {
    Ok(text_field(config, &["api_key", "apiKey"])?
        .filter(|key| *key != anima_core::providers::MCP_SECRET_MASK)
        .map(str::to_owned))
}

fn endpoint(value: &str) -> Result<reqwest::Url, VoiceError> {
    let url = reqwest::Url::parse(value).map_err(|_| VoiceError::Unavailable)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(VoiceError::Unavailable);
    }
    Ok(url)
}

fn loopback(url: &reqwest::Url) -> bool {
    matches!(
        url.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
    )
}

fn remote_speech_config(
    id: &str,
    config: &Map<String, Value>,
    settings: &SpeechSettings,
) -> Result<TtsProviderConfig, VoiceError> {
    let definition = anima_speech::find_tts_provider(id).ok_or(VoiceError::Unavailable)?;
    if matches!(
        definition.kind,
        TtsProviderKind::Unsupported | TtsProviderKind::Noop | TtsProviderKind::KokoroLocal
    ) {
        return Err(VoiceError::Unavailable);
    }
    let api_key = key_field(config)?;
    if definition.requires_api_key && api_key.is_none() {
        return Err(VoiceError::Unavailable);
    }
    let base_url = text_field(config, &["base_url", "baseUrl"])?;
    if let Some(base_url) = base_url {
        let url = endpoint(base_url)?;
        if matches!(
            definition.kind,
            TtsProviderKind::OpenAiCompatible
                | TtsProviderKind::VoicevoxFamily
                | TtsProviderKind::Player2
        ) && endpoint(definition.default_base_url).is_ok_and(|default| loopback(&default))
            && !loopback(&url)
        {
            return Err(VoiceError::Unavailable);
        }
    }
    let model = if settings.active_model.trim().is_empty() {
        text_field(config, &["model"])?
    } else {
        Some(settings.active_model.trim())
    };
    let voice = if settings.voice.trim().is_empty() {
        text_field(config, &["voice"])?
    } else {
        Some(settings.voice.trim())
    };
    let extra = match config.get("extra") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(extra)) => extra.clone(),
        Some(_) => return Err(VoiceError::Unavailable),
    };
    let mut extra = extra;
    for (key, value) in config {
        if !matches!(
            key.as_str(),
            "api_key" | "apiKey" | "base_url" | "baseUrl" | "model" | "voice" | "extra"
        ) {
            extra.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    Ok(TtsProviderConfig {
        id: id.into(),
        kind: None,
        api_key,
        base_url: base_url.map(str::to_owned),
        model: model.map(str::to_owned),
        voice: voice.map(str::to_owned),
        extra,
    })
}

// A virtual profile is a local selector, never a provider or a provider voice.
// Do not inherit another account's model hint when the profile has no override.
fn virtual_base(profile: &Value) -> Result<(&str, &str, &str), VoiceError> {
    let provider = profile
        .get("baseProvider")
        .and_then(Value::as_str)
        .ok_or(VoiceError::Unavailable)?;
    let voice = profile
        .get("baseVoice")
        .and_then(Value::as_str)
        .ok_or(VoiceError::Unavailable)?;
    let model = match profile.get("baseModel") {
        None => "",
        Some(Value::String(model)) => model.as_str(),
        _ => return Err(VoiceError::Unavailable),
    };
    crate::settings::valid_voice_profile_base(provider, model, voice)
        .then_some((provider, model, voice))
        .ok_or(VoiceError::Unavailable)
}

pub(crate) fn synthesis(
    services: &Services,
    mut settings: SpeechSettings,
) -> Result<(Synthesis, UstOptions), VoiceError> {
    let ust = if is_virtual_provider(&settings.active_provider) {
        let profile = selected_profile(&settings).ok_or(VoiceError::Unavailable)?;
        let (provider, model, voice) = virtual_base(profile)?;
        let ust = UstOptions::from_profile(profile);
        (
            settings.active_provider,
            settings.active_model,
            settings.voice,
        ) = (provider.to_owned(), model.to_owned(), voice.to_owned());
        ust
    } else {
        UstOptions::from_settings(&settings)
    };
    Ok((engine_plan(services, settings, None)?, ust))
}

fn engine_plan(
    services: &Services,
    settings: SpeechSettings,
    reviewed_revision: Option<i64>,
) -> Result<Synthesis, VoiceError> {
    let (saved_family, instance) =
        engine_selection(&settings.active_provider).ok_or(VoiceError::Unavailable)?;
    let family = normalize_speech(saved_family);
    if family == "speech-noop" {
        return Err(VoiceError::Unavailable);
    }
    // Only an unqualified local family can use machine-local defaults. In
    // particular, a deleted account pinned to `family:*` stays unavailable.
    let local = instance.is_none() && matches!(family, "kokoro-local" | "piper-local");
    let account = account(services, saved_family, instance, local, reviewed_revision)?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if family == "piper-local" {
        let model = chosen_path(
            (!settings.active_model.trim().is_empty()).then_some(settings.active_model.trim()),
            &account.config,
            &["model_path", "modelPath", "model"],
            "PIPER_MODEL",
            None,
        )?;
        let executable = text_field(&account.config, &["executable"])?
            .map(PathBuf::from)
            .or_else(|| environment_path("PIPER_PATH"))
            .unwrap_or_else(|| "piper".into());
        return Ok(Synthesis::Piper(PiperPlan::prepare(model, executable)?));
    }
    let client = if family == "kokoro-local" {
        let spec = kokoro_spec(services, &account, &settings.active_model, &settings.voice)?;
        match Engines::prepare(services, &account.identity, spec)? {
            NativeClient::Speech(client) => client,
            NativeClient::Hearing(_) => return Err(VoiceError::Unavailable),
        }
    } else {
        anima_speech::build_tts_client(remote_speech_config(family, &account.config, &settings)?)
            .map_err(speech_error)?
    };
    let speed = settings.rate as f32;
    let pitch = settings.pitch as f32;
    if !speed.is_finite() || speed <= 0.0 || !pitch.is_finite() {
        return Err(VoiceError::InvalidAudio);
    }
    let options = SynthesizeOptions {
        speed: Some(speed),
        pitch: Some(pitch),
        response_format: Some(anima_speech::AudioFormat::Wav),
        ..Default::default()
    };
    Ok(Synthesis::Client {
        client,
        voice: settings.voice,
        options,
    })
}

fn cloud_stt(
    id: &str,
    config: &Map<String, Value>,
    hint: Option<&str>,
) -> Result<CloudStt, VoiceError> {
    let default = crate::provider_tools::cloud_transcription(id)
        .ok_or(VoiceError::Unavailable)?
        .url;
    let api_key = key_field(config)?;
    // Only an explicitly configured compatible endpoint may be keyless.
    if default.is_some() && api_key.is_none() {
        return Err(VoiceError::Unavailable);
    }
    let base_url = text_field(config, &["base_url", "baseUrl"])?
        .or(default)
        .ok_or(VoiceError::Unavailable)?;
    endpoint(base_url)?;
    let model = match hint.map(str::trim).filter(|model| !model.is_empty()) {
        Some(model) => Some(model),
        None => text_field(config, &["model"])?,
    };
    if model.is_some_and(anima_stt::stt::openai::is_local_model_path) {
        return Err(VoiceError::Unavailable);
    }
    Ok(CloudStt {
        base_url: base_url.trim_end_matches('/').into(),
        api_key,
        model: model.map(str::to_owned),
    })
}

fn hearing_model(settings: &HearingSettings) -> Result<Option<&str>, VoiceError> {
    let model = settings.active_model.trim();
    if model == "custom" {
        let custom = settings.active_custom_model.trim();
        if custom.is_empty() {
            return Err(VoiceError::Unavailable);
        }
        Ok(Some(custom))
    } else {
        Ok(Some(model).filter(|model| !model.is_empty()))
    }
}

fn transcription_account(
    services: &Services,
    setup: Option<SetupHearing>,
) -> Result<(HearingSettings, Account), VoiceError> {
    let mut settings = services
        .core
        .settings()
        .load_section::<HearingSettings>()
        .map_err(|_| VoiceError::Runtime(RuntimeError::Store))?;
    if let Some(request) = setup {
        request
            .apply(&mut settings)
            .map_err(|_| VoiceError::Unavailable)?;
    }
    let (family, instance) = engine_selection(hearing_provider(&settings.active_provider))
        .ok_or(VoiceError::Unavailable)?;
    let local = family == "whisper-local" && instance.is_none();
    let account = account(services, family, instance, local, None)?;
    Ok((settings, account))
}

fn transcription(
    services: &Services,
    setup: Option<SetupHearing>,
) -> Result<TranscriptionPlan, VoiceError> {
    let sample = setup.is_some();
    let (settings, account) = transcription_account(services, setup)?;
    let family = account.identity.family.as_str();
    let language = text_field(&account.config, &["language"])?.map(str::to_owned);
    // A setup grant covers a sample, not the user's normal dictation prompt.
    let prompt = if sample {
        None
    } else {
        text_field(&account.config, &["prompt"])?.map(str::to_owned)
    };
    let hint = hearing_model(&settings)?;
    let source = if family == "whisper-local" {
        let spec = whisper_spec(services, &account, hint)?;
        TranscriptionSource::Whisper(account.identity, spec)
    } else {
        TranscriptionSource::Cloud(cloud_stt(family, &account.config, hint)?)
    };
    Ok(TranscriptionPlan {
        source,
        language,
        prompt,
    })
}

impl TranscriptionPlan {
    fn prepare(self, services: &Services) -> Result<Transcription, VoiceError> {
        let (client, model): (Arc<dyn SttClient>, _) = match self.source {
            TranscriptionSource::Whisper(identity, spec) => {
                let NativeClient::Hearing(client) = Engines::prepare(services, &identity, spec)?
                else {
                    return Err(VoiceError::Unavailable);
                };
                // The client owns its verified loader or explicit path. A request
                // hint must not redirect it to Whisper's default download path.
                (client, None)
            }
            TranscriptionSource::Cloud(selected) => (
                Arc::new(anima_stt::OpenAiTranscribeClient::new(
                    selected.base_url,
                    selected.api_key,
                )),
                selected.model,
            ),
        };
        Ok(Transcription {
            client,
            model,
            language: self.language,
            prompt: self.prompt,
        })
    }
}

fn selected_matches(
    services: &Services,
    selected: &str,
    identity: &Identity,
) -> Result<bool, VoiceError> {
    let Some((family, instance)) = engine_selection(selected) else {
        return Ok(false);
    };
    if family != identity.family {
        return Ok(false);
    }
    if let Some(instance) = instance {
        return Ok(instance == identity.instance);
    }
    let row = services
        .core
        .provider_repo()
        .get(family)
        .map_err(|_| VoiceError::Runtime(RuntimeError::Store))?;
    Ok(row.map_or(identity.instance.is_empty(), |row| {
        row.enabled
            && anima_core::providers::is_supported_provider(&row)
            && (row.instance_id == identity.instance
                || (row.instance_id == "*" && identity.instance.is_empty()))
    }))
}

fn environment_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn chosen_path(
    hint: Option<&str>,
    config: &Map<String, Value>,
    keys: &[&str],
    environment: &str,
    default: Option<PathBuf>,
) -> Result<PathBuf, VoiceError> {
    if let Some(hint) = hint {
        return Ok(PathBuf::from(hint));
    }
    text_field(config, keys)?
        .map(PathBuf::from)
        .or_else(|| environment_path(environment))
        .or(default)
        .ok_or(VoiceError::Unavailable)
}

fn present_file(path: &Path) -> Result<(), VoiceError> {
    if !std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.len() != 0) {
        return Err(VoiceError::Unavailable);
    }
    Ok(())
}

fn whisper_spec(
    services: &Services,
    account: &Account,
    hint: Option<&str>,
) -> Result<NativeSpec, VoiceError> {
    if !cfg!(feature = "whisper-local") {
        return Err(VoiceError::Unavailable);
    }
    whisper_source(
        &services.paths,
        &account.config,
        hint,
        ModelId::Whisper.info(),
    )
}

fn whisper_source(
    paths: &ProfilePaths,
    config: &Map<String, Value>,
    hint: Option<&str>,
    managed: &ModelInfo,
) -> Result<NativeSpec, VoiceError> {
    if hint == Some(MANAGED_WHISPER_MODEL) {
        // Check every preparation, including a warm client. A missing, removed
        // or changed managed file must never fall through to a different model.
        downloads::verify_file(paths, managed).map_err(|_| VoiceError::Unavailable)?;
        return Ok(NativeSpec::ManagedWhisper);
    }
    let model = chosen_path(
        hint,
        config,
        &["model_path", "modelPath", "model"],
        "AIRI_QT_WHISPER_MODEL",
        Some(paths.cache.join("models/ggml-base.en.bin")),
    )?;
    // An account default or environment variable cannot opt into a managed
    // model, nor reinterpret the reserved selector as a relative filename.
    if model == Path::new(MANAGED_WHISPER_MODEL) {
        return Err(VoiceError::Unavailable);
    }
    present_file(&model)?;
    Ok(NativeSpec::Whisper(model))
}

fn native_spec(services: &Services, account: &Account) -> Result<NativeSpec, VoiceError> {
    match normalize_speech(&account.identity.family) {
        "whisper-local" => {
            let settings = services
                .core
                .settings()
                .load_section::<HearingSettings>()
                .map_err(|_| VoiceError::Runtime(RuntimeError::Store))?;
            let hint = if selected_matches(
                services,
                hearing_provider(&settings.active_provider),
                &account.identity,
            )? {
                hearing_model(&settings)?
            } else {
                None
            };
            whisper_spec(services, account, hint)
        }
        "kokoro-local" => {
            let settings = saved_speech(services)?;
            let selection = if is_virtual_provider(&settings.active_provider) {
                selected_profile(&settings).and_then(|profile| virtual_base(profile).ok())
            } else {
                Some((
                    settings.active_provider.as_str(),
                    settings.active_model.as_str(),
                    settings.voice.as_str(),
                ))
            };
            if let Some((provider, model, voice)) = selection {
                if selected_matches(services, provider, &account.identity)? {
                    return kokoro_spec(services, account, model, voice);
                }
            }
            kokoro_spec(services, account, "", "")
        }
        _ => Err(VoiceError::Unavailable),
    }
}

fn kokoro_spec(
    services: &Services,
    account: &Account,
    model: &str,
    voice: &str,
) -> Result<NativeSpec, VoiceError> {
    if !cfg!(feature = "kokoro") {
        return Err(VoiceError::Unavailable);
    }
    let model = chosen_path(
        (!model.trim().is_empty()).then_some(model.trim()),
        &account.config,
        &["model_path", "modelPath", "model"],
        "AIRI_QT_KOKORO_MODEL",
        Some(services.paths.cache.join("models/kokoro/kokoro-v1.0.onnx")),
    )?;
    let voices = chosen_path(
        None,
        &account.config,
        &["voices_dir", "voicesDir"],
        "AIRI_QT_KOKORO_VOICES_DIR",
        model.parent().map(|parent| parent.join("voices")),
    )?;
    let voice = if voice.trim().is_empty() {
        text_field(&account.config, &["voice"])?.unwrap_or("af_heart")
    } else {
        voice.trim()
    };
    if voice.len() > 32
        || !voice
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err(VoiceError::Unavailable);
    }
    present_file(&model)?;
    present_file(&voices.join(format!("{voice}.bin")))?;
    let espeak = optional_espeak(&account.config)?;
    Ok(NativeSpec::Kokoro {
        model,
        voices,
        voice: voice.into(),
        espeak,
    })
}

fn optional_espeak(config: &Map<String, Value>) -> Result<Option<PathBuf>, VoiceError> {
    let path = text_field(config, &["espeak_path", "espeakPath"])?
        .map(PathBuf::from)
        .or_else(|| environment_path("AIRI_QT_ESPEAK"));
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if path.is_some() {
        return Err(VoiceError::Unavailable);
    }
    if let Some(path) = &path {
        present_file(path)?;
    }
    Ok(path)
}

fn build_native(services: &Services, spec: &NativeSpec) -> Result<NativeClient, VoiceError> {
    match spec {
        NativeSpec::ManagedWhisper => {
            #[cfg(feature = "whisper-local")]
            {
                // A blocking lazy load can outlive its request. Admit that read
                // separately and retain no strong reference in the cached client.
                let handle = services.handle.clone();
                let client = anima_stt::WhisperLocalClient::from_verified_bytes(move || {
                    let permit = handle.acquire().map_err(|_| {
                        anima_stt::SttError::Config("Whisper profile closed".into())
                    })?;
                    downloads::verified_whisper_bytes(&permit.paths).map_err(|_| {
                        anima_stt::SttError::Config("Whisper model verification failed".into())
                    })
                });
                Ok(NativeClient::Hearing(Arc::new(client)))
            }
            #[cfg(not(feature = "whisper-local"))]
            {
                let _ = services;
                Err(VoiceError::Unavailable)
            }
        }
        NativeSpec::Whisper(model) => {
            #[cfg(feature = "whisper-local")]
            {
                Ok(NativeClient::Hearing(Arc::new(
                    anima_stt::WhisperLocalClient::new(Some(model.clone())),
                )))
            }
            #[cfg(not(feature = "whisper-local"))]
            {
                let _ = model;
                Err(VoiceError::Unavailable)
            }
        }
        NativeSpec::Kokoro {
            model,
            voices,
            voice,
            espeak,
        } => {
            #[cfg(feature = "kokoro")]
            {
                let client =
                    anima_speech::KokoroSynthesizer::with_config(anima_speech::KokoroConfig {
                        model_path: model.clone(),
                        voices_dir: voices.clone(),
                        voice: voice.clone(),
                        auto_download: false,
                        espeak_path: espeak.clone(),
                        download_timeout_secs: 0,
                    })
                    .map_err(speech_error)?;
                Ok(NativeClient::Speech(Arc::new(client)))
            }
            #[cfg(not(feature = "kokoro"))]
            {
                let _ = (model, voices, voice, espeak);
                Err(VoiceError::Unavailable)
            }
        }
    }
}

fn speech_error(error: anima_speech::SpeechError) -> VoiceError {
    match error {
        anima_speech::SpeechError::InvalidConfig(_)
        | anima_speech::SpeechError::UnsupportedProvider(_)
        | anima_speech::SpeechError::Io(_)
        | anima_speech::SpeechError::Espeak(_) => VoiceError::Unavailable,
        anima_speech::SpeechError::Transport(_) | anima_speech::SpeechError::Provider(_) => {
            VoiceError::Failed
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) struct PiperPlan {
    model: PathBuf,
    executable: PathBuf,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl PiperPlan {
    fn prepare(model: PathBuf, executable: PathBuf) -> Result<Self, VoiceError> {
        present_file(&model)?;
        let executable = if cfg!(target_os = "windows") && executable.extension().is_none() {
            executable.with_extension("exe")
        } else {
            executable
        };
        let mut sidecar = model.as_os_str().to_os_string();
        sidecar.push(".json");
        present_file(Path::new(&sidecar))?;
        let executable = if executable.components().count() > 1 || executable.is_absolute() {
            executable
        } else {
            let path = std::env::var_os("PATH").ok_or(VoiceError::Unavailable)?;
            std::env::split_paths(&path)
                .filter(|path| path.is_absolute())
                .map(|path| path.join(&executable))
                .find(|path| executable_file(path))
                .ok_or(VoiceError::Unavailable)?
        };
        if !executable_file(&executable) {
            return Err(VoiceError::Unavailable);
        }
        Ok(Self { model, executable })
    }

    async fn run(&self, text: &str) -> Result<Vec<u8>, VoiceError> {
        use std::process::Stdio;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let directory = tempfile::tempdir().map_err(|_| VoiceError::Unavailable)?;
        let output = directory.path().join("speech.wav");
        let mut child = tokio::process::Command::new(&self.executable)
            .arg("--model")
            .arg(&self.model)
            .arg("--output_file")
            .arg(&output)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| VoiceError::Unavailable)?;
        let result = tokio::time::timeout(Duration::from_secs(60), async {
            let mut stdin = child.stdin.take().ok_or(VoiceError::Unavailable)?;
            stdin
                .write_all(text.as_bytes())
                .await
                .map_err(|_| VoiceError::Unavailable)?;
            stdin
                .shutdown()
                .await
                .map_err(|_| VoiceError::Unavailable)?;
            drop(stdin);
            let status = child.wait().await.map_err(|_| VoiceError::Unavailable)?;
            if !status.success() {
                return Err(VoiceError::Unavailable);
            }
            let file = tokio::fs::File::open(&output)
                .await
                .map_err(|_| VoiceError::Unavailable)?;
            let metadata = file.metadata().await.map_err(|_| VoiceError::Unavailable)?;
            if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_MEDIA_BYTES as u64
            {
                return Err(VoiceError::InvalidAudio);
            }
            let mut bytes = Vec::new();
            file.take(MAX_MEDIA_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| VoiceError::Unavailable)?;
            if bytes.len() > MAX_MEDIA_BYTES
                || !bytes.starts_with(b"RIFF")
                || bytes.get(8..12) != Some(b"WAVE")
            {
                return Err(VoiceError::InvalidAudio);
            }
            Ok(bytes)
        })
        .await;
        match result {
            Ok(result) => result,
            Err(_) => {
                let _ = child.kill().await;
                Err(VoiceError::Failed)
            }
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        path.extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn closing_the_profile_drops_a_blocked_transcription_before_releasing_its_permit() {
        use tokio::sync::{mpsc, oneshot};
        struct HeldClient(mpsc::UnboundedSender<(Vec<i16>, oneshot::Sender<String>)>);

        #[async_trait::async_trait]
        impl SttClient for HeldClient {
            fn id(&self) -> &str {
                "held"
            }
            async fn transcribe_pcm(
                &self,
                request: SttRequest,
            ) -> Result<String, anima_stt::SttError> {
                let (reply, wait) = oneshot::channel();
                self.0.send((request.pcm_s16le, reply)).unwrap();
                wait.await
                    .map_err(|_| anima_stt::SttError::Config("request cancelled".into()))
            }
        }

        let root = tempfile::tempdir().unwrap();
        let runtime =
            crate::Runtime::open(crate::ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let route = runtime.handle().voice_route().unwrap();
        let (called, mut calls) = mpsc::unbounded_channel();
        let plan = Transcription {
            client: Arc::new(HeldClient(called)),
            model: None,
            language: None,
            prompt: None,
        };
        let task = tokio::spawn(async move {
            let _permit = route.handle.acquire().unwrap();
            plan.recognize(&route, vec![32, -64]).await
        });
        let (samples, late) = calls.recv().await.unwrap();
        assert_eq!(samples, [32, -64]);
        let (closed, result) = tokio::join!(runtime.shutdown(), async {
            let result = tokio::time::timeout(Duration::from_secs(2), task).await;
            let rejected = late.send("stale words".to_owned()).is_err();
            (result, rejected)
        });
        closed.unwrap();
        assert!(matches!(result, (Ok(Ok(Err(VoiceError::Cancelled))), true)));
    }

    #[test]
    fn encoded_collection_refuses_the_first_excess_byte_without_appending_it() {
        let mut bytes = vec![1, 2];
        append_audio(&mut bytes, &[3, 4], 4).unwrap();
        assert_eq!(bytes, [1, 2, 3, 4]);
        assert!(matches!(
            append_audio(&mut bytes, &[5], 4),
            Err(VoiceError::InvalidAudio)
        ));
        assert_eq!(bytes, [1, 2, 3, 4]);
    }

    #[test]
    fn decode_limits_reject_frames_and_decoded_allocations_before_output() {
        let bytes = anima_stt::stt::wav_bytes(&[-32768, 0, 16384], 16_000);
        let limited = rune_audio::DecodeLimits {
            max_frames: 2,
            ..DECODE_LIMITS
        };
        assert!(matches!(
            decode_limited(&bytes, &limited),
            Err(VoiceError::InvalidAudio)
        ));
        let limited = rune_audio::DecodeLimits {
            max_bytes: 8,
            ..DECODE_LIMITS
        };
        assert!(matches!(
            decode_limited(&bytes, &limited),
            Err(VoiceError::InvalidAudio)
        ));
        let limited = rune_audio::DecodeLimits {
            max_frames: 3,
            max_bytes: 12,
            ..DECODE_LIMITS
        };
        assert_eq!(
            decode_limited(&bytes, &limited).unwrap().samples,
            [-1.0, 0.0, 0.5]
        );
    }

    #[tokio::test]
    async fn managed_whisper_reopens_offline_and_never_falls_back_after_tampering() {
        use downloads::FIXTURE;

        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let runtime = crate::Runtime::open(paths.clone()).unwrap();
        let local = root.path().join("own-model.bin");
        std::fs::write(&local, b"manual").unwrap();
        let config = json!({"modelPath": local});
        let config = config.as_object().unwrap();
        let file = paths
            .managed_model_path(ModelId::Whisper)
            .with_file_name("fixture.bin");
        let directory = file.parent().unwrap();
        std::fs::create_dir_all(directory).unwrap();
        std::fs::write(&file, b"abc").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Both managed directories must be private even on hosts with umask 0002.
            for dir in directory.ancestors().take(2) {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let handle = runtime.handle();
        let manual = local.to_string_lossy().into_owned();
        let saved = handle
            .update::<HearingSettings>(move |settings| {
                settings.active_provider = "whisper-local".into();
                settings.active_model = manual;
            })
            .await
            .unwrap();
        assert!(matches!(
            whisper_source(&paths, config, hearing_model(&saved).unwrap(), &FIXTURE),
            Ok(NativeSpec::Whisper(path)) if path == local
        ));
        handle
            .update_hearing(
                Some((
                    saved.active_provider,
                    saved.active_model,
                    saved.active_custom_model,
                )),
                |settings| settings.active_model = MANAGED_WHISPER_MODEL.into(),
            )
            .await
            .unwrap();
        runtime.shutdown().await.unwrap();

        let reopened = crate::Runtime::open(paths.clone()).unwrap();
        let saved = reopened
            .handle()
            .settings::<HearingSettings>()
            .await
            .unwrap();
        let resolve = || whisper_source(&paths, config, hearing_model(&saved)?, &FIXTURE);
        assert!(matches!(resolve(), Ok(NativeSpec::ManagedWhisper)));
        std::fs::write(&file, b"abd").unwrap();
        assert!(matches!(resolve(), Err(VoiceError::Unavailable)));
        std::fs::remove_file(&file).unwrap();
        assert!(matches!(resolve(), Err(VoiceError::Unavailable)));
        assert!(matches!(
            whisper_source(&paths, config, None, &FIXTURE),
            Ok(NativeSpec::Whisper(path)) if path == local
        ));
        assert_eq!(std::fs::read(local).unwrap(), b"manual");
        reopened.shutdown().await.unwrap();
    }

    #[test]
    fn cloud_transcription_cannot_receive_a_managed_whisper_selector() {
        let row = json!({"baseUrl":"https://example.invalid/v1", "model":MANAGED_WHISPER_MODEL});
        for hint in [None, Some(MANAGED_WHISPER_MODEL)] {
            assert!(matches!(
                cloud_stt(
                    "openai-compatible-audio-transcription",
                    row.as_object().unwrap(),
                    hint
                ),
                Err(VoiceError::Unavailable)
            ));
        }
    }

    #[test]
    fn cloud_transcription_rejects_local_hints_without_guessing_from_model_extensions() {
        let resolve = |saved: &str, hint: Option<&str>| {
            let row = json!({"baseUrl":"https://example.invalid/v1", "model":saved});
            cloud_stt(
                "openai-compatible-audio-transcription",
                row.as_object().unwrap(),
                hint,
            )
        };
        for path in [
            " /private/model ",
            "./model",
            "../model",
            "~/model",
            "FiLe:///private/model",
            r"C:\Users\reader\model",
            "D:/models/whisper",
            r"\\server\share\model",
        ] {
            assert!(matches!(resolve(path, None), Err(VoiceError::Unavailable)));
            assert!(matches!(
                resolve("whisper-1", Some(path)),
                Err(VoiceError::Unavailable)
            ));
        }
        for name in [
            "transcriber.bin",
            "org/model.gguf",
            "org/v2/whisper.bin",
            "acme/Whisper-V3",
        ] {
            assert_eq!(resolve(name, None).unwrap().model.as_deref(), Some(name));
            assert_eq!(
                resolve("/private/model", Some(name))
                    .unwrap()
                    .model
                    .as_deref(),
                Some(name)
            );
        }
    }

    #[test]
    fn cloud_stt_preserves_saved_endpoint_optional_key_and_explicit_model_hint() {
        let row = json!({"baseUrl":" https://proxy.example.invalid/v1/ ","model":"saved-model"});
        let selected = cloud_stt(
            "openai-compatible-audio-transcription",
            row.as_object().unwrap(),
            Some("chosen-model"),
        )
        .unwrap();
        assert_eq!(selected.base_url, "https://proxy.example.invalid/v1");
        assert!(selected.api_key.is_none());
        assert_eq!(selected.model.as_deref(), Some("chosen-model"));
        let selected = cloud_stt(
            "openai-compatible-audio-transcription",
            row.as_object().unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(selected.model.as_deref(), Some("saved-model"));

        let groq = json!({
            "baseUrl": "https://api.groq.com/openai/v1/",
            "apiKey": "fixture-groq",
            "model": "whisper-large-v3-turbo"
        });
        let selected = cloud_stt(
            "openai-compatible-audio-transcription",
            groq.as_object().unwrap(),
            None,
        )
        .unwrap();
        assert_eq!(selected.base_url, "https://api.groq.com/openai/v1");
        assert_eq!(selected.api_key.as_deref(), Some("fixture-groq"));
        assert_eq!(selected.model.as_deref(), Some("whisper-large-v3-turbo"));
    }

    #[test]
    fn cloud_stt_rejects_unadmitted_hint_and_bad_saved_credential_types() {
        for id in [
            "deepgram-transcription",
            "aliyun-nls-transcription",
            "browser-web-speech-api",
            "mimo-audio-transcription",
            "unknown",
        ] {
            let row = json!({"baseUrl":"https://example.invalid/v1", "apiKey":"fixture"});
            assert!(matches!(
                cloud_stt(id, row.as_object().unwrap(), None),
                Err(VoiceError::Unavailable)
            ));
        }
        for row in [json!({}), json!({"apiKey":"********"})] {
            assert!(matches!(
                cloud_stt("openai-audio-transcription", row.as_object().unwrap(), None),
                Err(VoiceError::Unavailable)
            ));
        }
        for row in [
            json!({}),
            json!({"base_url":" "}),
            json!({"base_url":"https://example.invalid/v1","apiKey":42}),
        ] {
            assert!(matches!(
                cloud_stt(
                    "openai-compatible-audio-transcription",
                    row.as_object().unwrap(),
                    None
                ),
                Err(VoiceError::Unavailable)
            ));
        }
    }

    #[tokio::test]
    async fn retired_primary_kind_cannot_redirect_speech_or_recordings_to_a_compatible_default() {
        use anima_core::settings::SettingsSection;
        use anima_store::{Database, ProviderKind, ProviderRepo, SettingsRepo, StoredProvider};

        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        std::fs::create_dir_all(&paths.data).unwrap();
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        SettingsRepo::new(db.clone()).set(
            HearingSettings::KEY,
            &json!({"activeProvider":"openai-audio-transcription:openai-audio-transcription:*"}),
        ).unwrap();
        let repo = ProviderRepo::new(db);
        for id in ["openai-audio-speech", "openai-audio-transcription"] {
            for (instance, kind) in [
                ("", ProviderKind::OpenAiCompatible),
                ("old", ProviderKind::GoogleGemini),
            ] {
                repo.upsert_instance(&StoredProvider {
                    id: id.into(),
                    kind,
                    instance_id: instance.into(),
                    config: json!({"apiKey":format!("fixture-{instance}")}),
                    enabled: true,
                    is_primary: instance == "old",
                    label: String::new(),
                    updated_at: 0,
                })
                .unwrap();
            }
        }
        drop(repo);
        let runtime = crate::Runtime::open(paths).unwrap();
        runtime.handle().read(|services| -> Result<(), VoiceError> {
            assert!(matches!(transcription(services, None), Err(VoiceError::Unavailable)));
            for suffix in ["", ":old", ":", ":*"] {
                let speech = engine_plan(services, SpeechSettings {
                    active_provider: format!("openai-audio-speech{suffix}"),
                    ..Default::default()
                }, None);
                let hearing = transcription(services, Some(SetupHearing {
                    provider: format!("openai-audio-transcription{suffix}"),
                    model: Some("whisper-1".into()),
                }));
                if suffix == ":*" {
                    assert!(matches!(speech, Ok(Synthesis::Client { client, .. }) if client.id() == "openai-audio-speech"));
                    assert!(matches!(hearing?.source, TranscriptionSource::Cloud(config) if config.api_key.as_deref() == Some("fixture-")));
                } else {
                    assert!(matches!(speech, Err(VoiceError::Unavailable)));
                    assert!(matches!(hearing, Err(VoiceError::Unavailable)));
                }
            }
            Ok(())
        }).await.unwrap();
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn alias_adapter_dispatch_never_borrows_another_saved_family() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::ProfilePaths::preview(directory.path()).unwrap();
        let runtime = tokio::task::spawn_blocking(move || crate::Runtime::open(paths))
            .await
            .unwrap()
            .unwrap();
        let handle = runtime.handle();
        handle
            .save_provider(crate::providers::ProviderEdit {
                id: "openai-compatible-audio-speech".into(),
                instance_id: "work".into(),
                base_url: Some("https://api.groq.com/openai/v1".into()),
                api_key: Some("fixture-only-key".into()),
                enabled: true,
                ..Default::default()
            })
            .await
            .unwrap();
        handle
            .update::<SpeechSettings>(|settings| {
                settings.active_provider = "openai-compatible-audio-speech:work".into();
                settings.voice = "chosen-voice".into();
            })
            .await
            .unwrap();
        let (plan, _) = handle
            .voice_route()
            .unwrap()
            .synthesis_plan()
            .await
            .unwrap();
        match plan {
            Synthesis::Client { client, voice, .. } => {
                assert_eq!(client.id(), "openai-compatible-audio-speech");
                assert_eq!(voice, "chosen-voice");
            }
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            Synthesis::Piper(_) => panic!("wrong engine family"),
        }
        handle
            .update::<SpeechSettings>(|settings| {
                settings.active_provider = "openai-audio-speech:work".into()
            })
            .await
            .unwrap();
        let result = handle.voice_route().unwrap().synthesis_plan().await;
        assert!(matches!(result, Err(VoiceError::Unavailable)));
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn virtual_synthesis_uses_the_same_id_or_name_for_the_transform_and_exact_base_account() {
        let root = tempfile::tempdir().unwrap();
        let paths = crate::ProfilePaths::preview(root.path()).unwrap();
        let runtime = crate::Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        for instance in ["", "chosen"] {
            handle
                .save_provider(crate::providers::ProviderEdit {
                    id: "openai-audio-speech".into(),
                    instance_id: instance.into(),
                    primary: instance == "chosen",
                    enabled: true,
                    api_key: Some("fixture-only-key".into()),
                    ..Default::default()
                })
                .await
                .unwrap();
        }
        handle.update::<SpeechSettings>(|speech| {
            speech.active_provider = "virtual-audio-studio".into();
            speech.voice = "pet".into();
            speech.voice_profiles = vec![
                json!({"id":"sibling", "name":"pet", "baseProvider":"openai-audio-speech:*",
                    "baseVoice":"sibling-voice", "ust":{"enabled":true,"tildeReplacement":"wrong"}}),
                json!({"id":"pet", "name":"Pet", "baseProvider":"openai-audio-speech",
                    "baseVoice":"utterance-voice", "effects":{"opaque":42},
                    "ust":{"enabled":true,"tildeReplacement":"nyan"}}),
            ];
        }).await.unwrap();
        for selector in ["pet", "Pet"] {
            handle
                .update::<SpeechSettings>(move |speech| speech.voice = selector.into())
                .await
                .unwrap();
            let (plan, ust) = handle
                .voice_route()
                .unwrap()
                .synthesis_plan()
                .await
                .unwrap();
            assert_eq!(apply_ust("a~b", Some(&ust)), "a nyan b");
            match plan {
                Synthesis::Client { client, voice, .. } => {
                    assert_eq!(client.id(), "openai-audio-speech");
                    assert_eq!(voice, "utterance-voice");
                }
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                Synthesis::Piper(_) => panic!("wrong engine family"),
            }
        }
        // An ambiguous legacy name, a stale named account or a malformed
        // provider cannot select the first row or the working primary.
        for (selector, provider) in [
            ("Both", "openai-audio-speech"),
            ("missing-id", "openai-audio-speech"),
            ("Pet", "openai-audio-speech:missing"),
            ("Pet", "openai-audio-speech:"),
            ("Pet", "virtual-audio-studio"),
            ("Pet", "elevenlabs-native:chosen"),
        ] {
            // An imported profile can predate the current editor's validation.
            handle
                .read(move |services| -> Result<(), VoiceError> {
                    let mut speech = saved_speech(services)?;
                    speech.voice = selector.into();
                    speech.voice_profiles[0]["name"] = json!("Both");
                    speech.voice_profiles[1]["name"] =
                        json!(if selector == "Both" { "Both" } else { "Pet" });
                    speech.voice_profiles[1]["baseProvider"] = json!(provider);
                    assert!(matches!(
                        synthesis(services, speech),
                        Err(VoiceError::Unavailable)
                    ));
                    Ok(())
                })
                .await
                .unwrap();
        }
        let authorized = handle.voice_route().unwrap();
        assert!(handle
            .delete_provider("openai-audio-speech", "chosen")
            .await
            .unwrap());
        assert!(matches!(
            authorized.synthesis_plan().await,
            Err(VoiceError::Cancelled)
        ));
        runtime.shutdown().await.unwrap();

        let reopened = crate::Runtime::open(paths).unwrap();
        let handle = reopened.handle();
        let speech = handle.settings::<SpeechSettings>().await.unwrap();
        assert_eq!(speech.active_provider, "virtual-audio-studio");
        assert_eq!(speech.voice, "Pet");
        assert_eq!(
            speech.voice_profiles[0]["baseProvider"],
            "openai-audio-speech:*"
        );
        assert_eq!(
            speech.voice_profiles[1]["baseProvider"],
            "openai-audio-speech:chosen"
        );
        assert_eq!(speech.voice_profiles[1]["effects"]["opaque"], 42);
        assert!(matches!(
            handle.voice_route().unwrap().synthesis_plan().await,
            Err(VoiceError::Unavailable)
        ));
        reopened.shutdown().await.unwrap();
    }

    #[test]
    fn speech_uses_only_saved_credentials_and_keeps_loopback_families_local() {
        let settings = SpeechSettings::default();
        for row in [
            json!({}),
            json!({"apiKey":"********"}),
            json!({"api_key":42}),
        ] {
            assert!(matches!(
                remote_speech_config("openai-audio-speech", row.as_object().unwrap(), &settings),
                Err(VoiceError::Unavailable)
            ));
        }
        let saved = json!({"apiKey":"fixture-only-key","baseUrl":"https://saved.example.invalid/v1","model":"saved-model"});
        let config =
            remote_speech_config("openai-audio-speech", saved.as_object().unwrap(), &settings)
                .unwrap();
        assert_eq!(config.api_key.as_deref(), Some("fixture-only-key"));
        assert_eq!(
            config.base_url.as_deref(),
            Some("https://saved.example.invalid/v1")
        );
        assert_eq!(config.model.as_deref(), Some("saved-model"));
        let redirected = json!({"base_url":"http://example.invalid:50021"});
        assert!(matches!(
            remote_speech_config("voicevox", redirected.as_object().unwrap(), &settings),
            Err(VoiceError::Unavailable)
        ));
        for url in [
            "http://localhost:50021",
            "http://127.0.0.1:50021",
            "http://[::1]:50021",
        ] {
            let saved = json!({"base_url":url});
            assert_eq!(
                remote_speech_config("voicevox", saved.as_object().unwrap(), &settings)
                    .unwrap()
                    .base_url
                    .as_deref(),
                Some(url)
            );
        }
    }

    #[cfg(all(feature = "kokoro", not(any(target_os = "android", target_os = "ios"))))]
    #[tokio::test]
    async fn preparing_kokoro_uses_its_account_voice_instead_of_another_engines_selection() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::ProfilePaths::preview(directory.path()).unwrap();
        let runtime = tokio::task::spawn_blocking(move || crate::Runtime::open(paths))
            .await
            .unwrap()
            .unwrap();
        let handle = runtime.handle();
        handle
            .update::<SpeechSettings>(|settings| {
                settings.active_provider = "openai-audio-speech".into();
                settings.voice = "alloy".into();
            })
            .await
            .unwrap();
        let model = directory.path().join("voice.onnx");
        std::fs::write(&model, b"asset presence only").unwrap();
        std::fs::write(
            directory.path().join("af_bella.bin"),
            b"asset presence only",
        )
        .unwrap();
        let config = json!({"model_path": model, "voices_dir": directory.path(), "voice":"af_bella", "espeak_path": model});
        handle
            .read(move |services| -> Result<(), VoiceError> {
                let account = Account {
                    identity: native_identity("kokoro-local", "reader")?,
                    config: config.as_object().unwrap().clone(),
                };
                let spec = native_spec(services, &account)?;
                assert!(matches!(&spec, NativeSpec::Kokoro { voice, .. } if voice == "af_bella"));
                Engines::prepare(services, &account.identity, spec)?;
                Ok(())
            })
            .await
            .unwrap();
        assert!(handle
            .engine_prepared("kokoro-local", "reader")
            .await
            .unwrap());
        runtime.shutdown().await.unwrap();
    }

    #[cfg(all(feature = "kokoro", not(any(target_os = "android", target_os = "ios"))))]
    #[tokio::test]
    async fn kokoro_preparation_reads_the_virtual_base_voice_and_model_only_for_its_account() {
        let root = tempfile::tempdir().unwrap();
        let runtime =
            crate::Runtime::open(crate::ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let selected = root.path().join("selected.onnx");
        let sibling = root.path().join("sibling.onnx");
        for asset in [
            &selected,
            &sibling,
            &root.path().join("af_bella.bin"),
            &root.path().join("af_heart.bin"),
        ] {
            std::fs::write(asset, b"asset presence only").unwrap();
        }
        let profile = json!({"id":"local-id", "baseProvider":"kokoro-local:reader",
            "baseVoice":"af_bella", "baseModel":selected});
        handle
            .update::<SpeechSettings>(move |settings| {
                settings.active_provider = "virtual-audio-studio".into();
                settings.active_model = "not-the-base-model".into();
                settings.voice = "local-id".into();
                settings.voice_profiles = vec![profile];
            })
            .await
            .unwrap();
        let config = json!({"model_path":sibling, "voices_dir":root.path(), "voice":"af_heart", "espeak_path":sibling});
        handle
            .read(move |services| -> Result<(), VoiceError> {
                for (instance, expected_model, expected_voice) in [
                    ("reader", &selected, "af_bella"),
                    ("other", &sibling, "af_heart"),
                ] {
                    let account = Account {
                        identity: native_identity("kokoro-local", instance)?,
                        config: config.as_object().unwrap().clone(),
                    };
                    let spec = native_spec(services, &account)?;
                    assert!(matches!(&spec, NativeSpec::Kokoro { model, voice, .. }
                    if model == expected_model && voice == expected_voice));
                }
                Ok(())
            })
            .await
            .unwrap();
        runtime.shutdown().await.unwrap();
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn piper_requires_model_sidecar_and_executable_before_any_process() {
        let directory = tempfile::tempdir().unwrap();
        let model = directory.path().join("voice.onnx");
        let executable = directory.path().join("missing-piper");
        assert!(matches!(
            PiperPlan::prepare(model.clone(), executable.clone()),
            Err(VoiceError::Unavailable)
        ));
        std::fs::write(&model, b"fixture-model-not-loaded").unwrap();
        assert!(matches!(
            PiperPlan::prepare(model.clone(), executable.clone()),
            Err(VoiceError::Unavailable)
        ));
        std::fs::write(model.with_extension("onnx.json"), b"{}").unwrap();
        assert!(matches!(
            PiperPlan::prepare(model, executable),
            Err(VoiceError::Unavailable)
        ));
    }
}
