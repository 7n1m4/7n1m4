// SPDX-License-Identifier: MIT
//! Outbound live conversation and dictation with typed, session-owned events.

use std::future::Future;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, Weak,
};
use std::time::{Duration, Instant};

use anima_core::settings::{
    CardsSettings, HearingSettings, SettingsSection, SpeechSettings, UserProfileSettings,
};
use anima_stt::SttEvent;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest,
    http::{header::AUTHORIZATION, HeaderValue, Request},
    protocol::WebSocketConfig,
    Message,
};
use tokio_tungstenite::WebSocketStream;
use zeroize::Zeroizing;

use crate::voice::{Pcm, VoiceError, VoiceRoute};
use crate::{RuntimeError, RuntimeHandle};

const LIVE_ENDPOINT: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContent";
const LIVE_MODEL: &str = "models/gemini-3.1-flash-live-preview";
const GOOGLE_PROVIDER: &str = "google-generative-ai";
const DEEPGRAM_PROVIDER: &str = "deepgram-transcription";
const MAX_SESSIONS: usize = 8;
const SESSION_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_SESSION_AGE: Duration = Duration::from_secs(4 * 60 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const CLOSE_GRACE: Duration = Duration::from_secs(1);
const CANCEL_POLL: Duration = Duration::from_millis(20);
const MAX_CHUNK_BYTES: usize = 64 * 1024;
const MAX_TEXT_BYTES: usize = 64 * 1024;
const MAX_PCM_BYTES: usize = 256 * 1024;
const MAX_FRAME_BYTES: usize = 1024 * 1024;
const MAX_SETUP_EVENTS: usize = 128;

/// Explicit input to one Live conversation. PCM is mono signed 16-bit at 16 kHz.
#[derive(Debug)]
pub enum LiveInput {
    /// One bounded microphone chunk; no audio encoding crosses the app boundary.
    Audio(Vec<i16>),
    /// A user-authored text turn.
    Text(String),
    /// End audio input and close this session; later input is not submitted.
    End,
}

/// Typed provider output belonging only to the invocation that owns its channel.
#[derive(Debug)]
pub enum LiveEvent {
    /// Provider setup completed; capture may now start.
    Ready,
    /// One decoded provider audio chunk, in provider order.
    Audio(Pcm),
    /// A provisional dictation segment, replacing the previous provisional text.
    Interim(String),
    /// A Gemini input-transcription delta, or one finalized dictation segment.
    User(String),
    /// A Gemini output-transcription delta for the current assistant turn.
    Assistant(String),
    /// Gemini completed a turn, or the dictation stream finished draining.
    ///
    /// A Live session itself ends when `run_live` returns, not on this event.
    Finished,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Live,
    Dictation,
}

struct Activity {
    created: Instant,
    last_input: Instant,
}

struct Control {
    kind: Kind,
    cancel: Arc<AtomicBool>,
    stopped: AtomicBool,
    activity: Mutex<Activity>,
}

impl Control {
    fn check_at(&self, now: Instant) -> Result<(), VoiceError> {
        if self.cancel.load(Ordering::Acquire) || self.stopped.load(Ordering::Acquire) {
            return Err(VoiceError::Cancelled);
        }
        let activity = self.activity.lock().map_err(|_| VoiceError::Failed)?;
        if now.saturating_duration_since(activity.last_input) >= SESSION_TTL
            || (self.kind == Kind::Dictation
                && now.saturating_duration_since(activity.created) >= MAX_SESSION_AGE)
        {
            return Err(VoiceError::Unavailable);
        }
        Ok(())
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.cancel.store(true, Ordering::Release);
    }
}

/// Profile-owned provider capacity and cancellation, without detached socket tasks.
#[derive(Default)]
pub(crate) struct Sessions {
    active: Mutex<Vec<Weak<Control>>>,
}

impl Sessions {
    fn reserve_at(
        &self,
        kind: Kind,
        cancel: Arc<AtomicBool>,
        now: Instant,
    ) -> Result<Session, VoiceError> {
        let mut active = self.active.lock().map_err(|_| VoiceError::Failed)?;
        let mut count = 0;
        active.retain(|weak| {
            let Some(control) = weak.upgrade() else {
                return false;
            };
            if control.check_at(now).is_err() {
                control.stop();
                return false;
            }
            count += usize::from(control.kind == kind);
            true
        });
        if count >= MAX_SESSIONS {
            return Err(VoiceError::Unavailable);
        }
        let control = Arc::new(Control {
            kind,
            cancel,
            stopped: AtomicBool::new(false),
            activity: Mutex::new(Activity {
                created: now,
                last_input: now,
            }),
        });
        control.check_at(now)?;
        active.push(Arc::downgrade(&control));
        Ok(Session {
            control,
            revision: None,
        })
    }

    /// Cancel current sessions only. A failed runtime shutdown may admit new ones.
    pub(crate) fn stop(&self) {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for control in active.drain(..).filter_map(|weak| weak.upgrade()) {
            control.stop();
        }
    }
}

struct Session {
    control: Arc<Control>,
    revision: Option<tokio::sync::watch::Receiver<()>>,
}

impl Session {
    fn check_at(&self, now: Instant) -> Result<(), VoiceError> {
        if self
            .revision
            .as_ref()
            .is_some_and(|route| route.has_changed().unwrap_or(true))
        {
            return Err(VoiceError::Cancelled);
        }
        self.control.check_at(now)
    }

    fn check(&self) -> Result<(), VoiceError> {
        self.check_at(Instant::now())
    }

    fn touch_at(&self, now: Instant) {
        if let Ok(mut activity) = self.control.activity.lock() {
            activity.last_input = now;
        }
    }

    async fn cancelled(&self) -> VoiceError {
        loop {
            if let Err(error) = self.check() {
                return error;
            }
            tokio::time::sleep(CANCEL_POLL).await;
        }
    }

    async fn wait<T>(
        &self,
        events: &mpsc::Sender<LiveEvent>,
        operation: impl Future<Output = Result<T, VoiceError>>,
    ) -> Result<T, VoiceError> {
        self.check()?;
        tokio::select! {
            biased;
            error = self.cancelled() => Err(error),
            _ = events.closed() => Err(VoiceError::Cancelled),
            result = operation => {
                self.check()?;
                result
            }
        }
    }

    async fn wait_input<I, T>(
        &self,
        input: &mpsc::Receiver<I>,
        events: &mpsc::Sender<LiveEvent>,
        operation: impl Future<Output = Result<T, VoiceError>>,
    ) -> Result<Option<T>, VoiceError> {
        self.check()?;
        tokio::select! {
            biased;
            _ = async {
                loop {
                    if input.is_closed() && input.is_empty() {
                        return;
                    }
                    tokio::time::sleep(CANCEL_POLL).await;
                }
            } => Ok(None),
            result = self.wait(events, operation) => result.map(Some),
        }
    }

    async fn publish(
        &self,
        events: &mpsc::Sender<LiveEvent>,
        event: LiveEvent,
    ) -> Result<(), VoiceError> {
        let slot = self
            .wait(events, async {
                events.reserve().await.map_err(|_| VoiceError::Cancelled)
            })
            .await?;
        self.check()?;
        slot.send(event);
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.control.stop();
    }
}

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

impl RuntimeHandle {
    /// Run one outbound Gemini Live conversation using saved Google credentials.
    ///
    /// The selected character, saved user profile and speech voice personalize
    /// setup. Search grounding is included only when explicitly requested.
    /// Dropping this future, closing its event receiver, cancellation, profile
    /// shutdown, idle expiry and input end all release the owned provider socket.
    pub async fn run_live(
        &self,
        input: mpsc::Receiver<LiveInput>,
        events: mpsc::Sender<LiveEvent>,
        cancel: Arc<AtomicBool>,
        grounding: bool,
    ) -> Result<(), VoiceError> {
        let route = self
            .voice_route()
            .inspect_err(|_| cancel.store(true, Ordering::Release))?;
        route.run_live(input, events, cancel, grounding).await
    }

    /// Start a Deepgram microphone session on the currently selected account.
    pub async fn run_dictation(
        &self,
        input: mpsc::Receiver<Vec<i16>>,
        events: mpsc::Sender<LiveEvent>,
        cancel: Arc<AtomicBool>,
    ) -> Result<(), VoiceError> {
        let route = self
            .voice_route()
            .inspect_err(|_| cancel.store(true, Ordering::Release))?;
        route.run_dictation(input, events, cancel).await
    }
}

impl VoiceRoute {
    /// Start Live on the route captured before the view scheduled this work.
    pub async fn run_live(
        &self,
        input: mpsc::Receiver<LiveInput>,
        events: mpsc::Sender<LiveEvent>,
        cancel: Arc<AtomicBool>,
        grounding: bool,
    ) -> Result<(), VoiceError> {
        let _cancel_on_drop = CancelOnDrop(cancel.clone());
        let permit = self.handle.acquire()?;
        if cancel.load(Ordering::Acquire) || events.is_closed() {
            return Err(VoiceError::Cancelled);
        }
        if input.is_closed() && input.is_empty() {
            return Ok(());
        }
        let mut session = permit.live.reserve_at(Kind::Live, cancel, Instant::now())?;
        session.revision = Some(self.output.clone());
        let route = self.clone();
        let Some(config) = session
            .wait_input(
                &input,
                &events,
                self.handle.write(move |services| {
                    route.check_output()?;
                    live_config(&services.core, grounding)
                }),
            )
            .await?
        else {
            return Ok(());
        };
        let mut endpoint = reqwest::Url::parse(LIVE_ENDPOINT).map_err(|_| VoiceError::Failed)?;
        endpoint.query_pairs_mut().append_pair("key", &config.key);
        let request = endpoint
            .as_str()
            .into_client_request()
            .map_err(|_| VoiceError::Failed)?;
        let Some((socket, _)) = session
            .wait_input(
                &input,
                &events,
                timed(tokio_tungstenite::connect_async_with_config(
                    request,
                    Some(socket_config()),
                    true,
                )),
            )
            .await?
        else {
            return Ok(());
        };
        gemini_session(socket, input, events, session, config.setup).await
    }

    /// Run selected Deepgram streaming dictation with finalized and interim text.
    ///
    /// This never changes the draft or sends chat itself. Other selected engines
    /// are not silently replaced by Deepgram; whole-utterance engines use
    /// [`RuntimeHandle::transcribe`] with explicitly bounded captured PCM.
    pub async fn run_dictation(
        &self,
        input: mpsc::Receiver<Vec<i16>>,
        events: mpsc::Sender<LiveEvent>,
        cancel: Arc<AtomicBool>,
    ) -> Result<(), VoiceError> {
        let _cancel_on_drop = CancelOnDrop(cancel.clone());
        let permit = self.handle.acquire()?;
        if cancel.load(Ordering::Acquire) || events.is_closed() {
            return Err(VoiceError::Cancelled);
        }
        if input.is_closed() && input.is_empty() {
            return Ok(());
        }
        let mut session = permit
            .live
            .reserve_at(Kind::Dictation, cancel, Instant::now())?;
        session.revision = Some(self.input.clone());
        let route = self.clone();
        let Some(config) = session
            .wait_input(
                &input,
                &events,
                self.handle.write(move |services| {
                    route.check_input()?;
                    dictation_config(&services.core)
                }),
            )
            .await?
        else {
            return Ok(());
        };
        let request = config.request()?;
        let Some((socket, _)) = session
            .wait_input(
                &input,
                &events,
                timed(tokio_tungstenite::connect_async_with_config(
                    request,
                    Some(socket_config()),
                    true,
                )),
            )
            .await?
        else {
            return Ok(());
        };
        dictation_session(socket, input, events, session).await
    }
}

// These adapters own credentials and provider JSON only at the outbound edge.
// There is no app-to-app envelope, local listener, or view-facing raw frame.
struct LiveConfig {
    key: Zeroizing<String>,
    setup: String,
}

struct DictationConfig {
    key: Zeroizing<String>,
    endpoint: reqwest::Url,
}

impl DictationConfig {
    fn request(&self) -> Result<Request<()>, VoiceError> {
        let mut request = self
            .endpoint
            .as_str()
            .into_client_request()
            .map_err(|_| VoiceError::Failed)?;
        let header = Zeroizing::new(format!("Token {}", self.key.as_str()));
        request.headers_mut().insert(
            AUTHORIZATION,
            HeaderValue::from_str(&header).map_err(|_| VoiceError::Unavailable)?,
        );
        Ok(request)
    }
}

fn provider_row(
    core: &anima_core::AppCore,
    selected: &str,
    required: &str,
) -> Result<anima_store::StoredProvider, VoiceError> {
    let (family, instance) = selected
        .trim()
        .split_once(':')
        .map_or((selected.trim(), None), |(family, instance)| {
            (family, Some(instance))
        });
    if family != required {
        return Err(VoiceError::Unavailable);
    }
    let repo = core.provider_repo();
    let row = if let Some(instance) = instance {
        let instance = anima_core::providers::clean_instance_infix(family, Some(instance));
        repo.get_instance(family, if instance == "*" { "" } else { &instance })
            .map_err(RuntimeError::from)?
    } else {
        // A bare family authorizes its primary/default, never an arbitrary named
        // sibling that merely happens to have a key.
        repo.list()
            .map_err(RuntimeError::from)?
            .into_iter()
            .filter(|row| row.id == family && (row.is_primary || row.instance_id.is_empty()))
            .max_by_key(|row| row.is_primary)
    };
    row.filter(|row| row.enabled).ok_or(VoiceError::Unavailable)
}

fn provider_key(row: &anima_store::StoredProvider) -> Result<Zeroizing<String>, VoiceError> {
    row.config
        .get("api_key")
        .or_else(|| row.config.get("apiKey"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty() && *key != anima_core::providers::MCP_SECRET_MASK)
        .map(|key| Zeroizing::new(key.to_owned()))
        .ok_or(VoiceError::Unavailable)
}

fn live_config(core: &anima_core::AppCore, grounding: bool) -> Result<LiveConfig, VoiceError> {
    let row = provider_row(core, GOOGLE_PROVIDER, GOOGLE_PROVIDER)?;
    let key = provider_key(&row)?;
    let store = core.settings();
    let speech = store
        .load_section::<SpeechSettings>()
        .map_err(RuntimeError::from)?;
    let profile = store
        .load_opt::<UserProfileSettings>(UserProfileSettings::KEY)
        .map_err(RuntimeError::from)?;
    let selected = store
        .load_section::<CardsSettings>()
        .map_err(RuntimeError::from)?;
    let persona = if selected.active_card_id.is_empty() {
        "You are an AI assistant.".into()
    } else {
        let row = anima_store::CardRepo::new(core.db.clone())
            .get(&selected.active_card_id)
            .map_err(RuntimeError::from)?
            .ok_or(VoiceError::Unavailable)?;
        let card = anima_core::cards::parse_card_json(row.document.as_bytes())
            .map_err(|_| VoiceError::Failed)?;
        let data = card.data;
        let mut greetings = data.alternate_greetings;
        if !data.first_mes.is_empty() {
            greetings.insert(0, data.first_mes);
        }
        anima_types::PersonaPrompt {
            system_prompt: Some(data.system_prompt),
            nickname: data.nickname,
            description: Some(data.description),
            personality: Some(data.personality),
            scenario: Some(data.scenario),
            greetings: Some(greetings),
            acting_directives: None,
            artistry_instruction: None,
            text_journal_instruction: None,
            sandbox_instruction: None,
            dating_sim_premise: None,
            dating_sim_appearances: None,
            dating_sim_scene: None,
        }
        .join()
    };
    let persona = anima_core::prompt::PromptBuilder::new(persona)
        .user_profile(profile.as_ref())
        .build();
    // A virtual selector is local, not a Google prebuilt voice. Do not send
    // its ID, its legacy display name or another provider's base voice.
    let voice = if speech.voice.trim().is_empty()
        || crate::voice::is_virtual_provider(&speech.active_provider)
    {
        "Puck"
    } else {
        speech.voice.trim()
    };
    let setup = setup_message(voice, &persona, grounding)?.to_string();
    if setup.len() > MAX_FRAME_BYTES {
        return Err(VoiceError::Failed);
    }
    Ok(LiveConfig { key, setup })
}

fn dictation_config(core: &anima_core::AppCore) -> Result<DictationConfig, VoiceError> {
    let hearing = core
        .settings()
        .load_section::<HearingSettings>()
        .map_err(RuntimeError::from)?;
    let row = provider_row(core, &hearing.active_provider, DEEPGRAM_PROVIDER)?;
    let key = provider_key(&row)?;
    let base = row
        .config
        .get("base_url")
        .or_else(|| row.config.get("baseUrl"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|base| !base.is_empty())
        .unwrap_or(anima_stt::stt::deepgram::DEFAULT_BASE_URL);
    let mut endpoint = reqwest::Url::parse(base).map_err(|_| VoiceError::Unavailable)?;
    // The account editor supplies the HTTPS API base. Keep its authority and
    // any proxy prefix on the TLS streaming connection.
    if endpoint.scheme() == "https" {
        endpoint
            .set_scheme("wss")
            .map_err(|_| VoiceError::Unavailable)?;
    }
    if endpoint.scheme() != "wss"
        || endpoint.host_str().is_none()
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.fragment().is_some()
    {
        return Err(VoiceError::Unavailable);
    }
    let path = endpoint.path().trim_end_matches('/');
    let prefix = path
        .strip_suffix("/v1/listen")
        .or_else(|| path.strip_suffix("/v1"))
        .unwrap_or(path);
    endpoint.set_path(&format!("{prefix}/v1/listen"));
    endpoint.set_query(None);
    let row_model = row
        .config
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("");
    let model = [
        hearing.active_custom_model.as_str(),
        hearing.active_model.as_str(),
        row_model,
    ]
    .into_iter()
    .map(|model| model.trim())
    .find(|model| !model.is_empty())
    .unwrap_or(anima_stt::stt::DEEPGRAM_DEFAULT_MODEL);
    let language = hearing
        .transcription_provider_settings
        .get(DEEPGRAM_PROVIDER)
        .and_then(|options| options.get("language"))
        .or_else(|| row.config.get("language"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|language| !language.is_empty());
    {
        let mut query = endpoint.query_pairs_mut();
        query
            .append_pair("model", model)
            .append_pair("interim_results", "true")
            .append_pair("encoding", "linear16")
            .append_pair("sample_rate", "16000")
            .append_pair("channels", "1");
        if let Some(language) = language {
            query.append_pair("language", language);
        }
    }
    Ok(DictationConfig { key, endpoint })
}

fn setup_message(voice: &str, persona: &str, grounding: bool) -> Result<Value, VoiceError> {
    if voice.len() > MAX_TEXT_BYTES || persona.len() > MAX_TEXT_BYTES {
        return Err(VoiceError::Failed);
    }
    let mut setup = json!({
        "model": LIVE_MODEL,
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": {"voiceConfig": {"prebuiltVoiceConfig": {"voiceName": voice}}}
        },
        "historyConfig": {"initialHistoryInClientContent": true},
        "systemInstruction": {"parts": [{"text": persona}]},
        "inputAudioTranscription": {},
        "outputAudioTranscription": {}
    });
    if grounding {
        setup["tools"] = json!([{"google_search": {}}]);
    }
    Ok(json!({"setup": setup}))
}

fn socket_config() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(MAX_FRAME_BYTES),
        max_frame_size: Some(MAX_FRAME_BYTES),
        max_write_buffer_size: MAX_FRAME_BYTES * 2,
        ..WebSocketConfig::default()
    }
}

async fn timed<T, E>(future: impl Future<Output = Result<T, E>>) -> Result<T, VoiceError> {
    tokio::time::timeout(CONNECT_TIMEOUT, future)
        .await
        .map_err(|_| VoiceError::Unavailable)?
        .map_err(|_| VoiceError::Failed)
}

fn pcm_bytes(samples: &[i16]) -> Result<Vec<u8>, VoiceError> {
    if samples.len() > MAX_CHUNK_BYTES / 2 {
        return Err(VoiceError::InvalidAudio);
    }
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(bytes)
}

fn encode_input(input: LiveInput) -> Result<Option<Message>, VoiceError> {
    let value = match input {
        LiveInput::Audio(samples) => {
            if samples.is_empty() {
                return Ok(None);
            }
            let bytes = pcm_bytes(&samples)?;
            json!({"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":base64::engine::general_purpose::STANDARD.encode(bytes)}}})
        }
        LiveInput::Text(text) => {
            if text.len() > MAX_TEXT_BYTES {
                return Err(VoiceError::Failed);
            }
            if text.trim().is_empty() {
                return Ok(None);
            }
            json!({"realtimeInput":{"text":text}})
        }
        LiveInput::End => json!({"realtimeInput":{"audioStreamEnd":true}}),
    };
    Ok(Some(Message::Text(value.to_string())))
}

#[derive(Default)]
struct DecodedFrame {
    ready: bool,
    events: Vec<LiveEvent>,
}

fn transcript(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    let mut end = text.len().min(MAX_TEXT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Some(text[..end].to_owned())
}

fn decode_live(text: &str) -> Result<DecodedFrame, VoiceError> {
    if text.len() > MAX_FRAME_BYTES {
        return Err(VoiceError::Failed);
    }
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Ok(DecodedFrame::default());
    };
    if value.get("error").is_some() {
        return Err(VoiceError::Failed);
    }
    let mut frame = DecodedFrame {
        ready: value.get("setupComplete").is_some_and(Value::is_object),
        events: Vec::new(),
    };
    let Some(content) = value.get("serverContent") else {
        return Ok(frame);
    };
    if let Some(text) = content
        .get("inputTranscription")
        .and_then(|value| value.get("text"))
        .and_then(Value::as_str)
        .and_then(transcript)
    {
        frame.events.push(LiveEvent::User(text));
    }
    if let Some(text) = content
        .get("outputTranscription")
        .and_then(|value| value.get("text"))
        .and_then(Value::as_str)
        .and_then(transcript)
    {
        frame.events.push(LiveEvent::Assistant(text));
    }
    if let Some(parts) = content
        .get("modelTurn")
        .and_then(|value| value.get("parts"))
        .and_then(Value::as_array)
    {
        for part in parts {
            let Some(inline) = part.get("inlineData") else {
                continue;
            };
            if let Some(pcm) = decode_pcm(inline)? {
                frame.events.push(LiveEvent::Audio(pcm));
            }
        }
    }
    if content.get("turnComplete").and_then(Value::as_bool) == Some(true) {
        frame.events.push(LiveEvent::Finished);
    }
    Ok(frame)
}

fn decode_pcm(inline: &Value) -> Result<Option<Pcm>, VoiceError> {
    let Some(mime) = inline.get("mimeType").and_then(Value::as_str) else {
        return Ok(None);
    };
    let mut parameters = mime.split(';');
    if parameters.next().map(str::trim) != Some("audio/pcm") {
        return Ok(None);
    }
    let mut rate = 24000;
    for parameter in parameters {
        let Some((name, value)) = parameter.trim().split_once('=') else {
            continue;
        };
        if name.trim() == "rate" {
            let Ok(parsed) = value.trim().parse::<u32>() else {
                return Ok(None);
            };
            rate = parsed;
        } else if name.trim() == "channels" && value.trim() != "1" {
            return Ok(None);
        }
    }
    let limits = rune_audio::DecodeLimits {
        max_frames: (MAX_PCM_BYTES / 2) as u64,
        max_channels: 1,
        max_sample_rate: 192000,
        max_bytes: MAX_PCM_BYTES * 2,
    };
    if limits.validate_stream(rate, 1).is_err() {
        return Ok(None);
    }
    let Some(encoded) = inline.get("data").and_then(Value::as_str) else {
        return Ok(None);
    };
    if encoded.len() > MAX_PCM_BYTES.div_ceil(3) * 4 {
        return Err(VoiceError::InvalidAudio);
    }
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return Ok(None);
    };
    if bytes.len() > MAX_PCM_BYTES {
        return Err(VoiceError::InvalidAudio);
    }
    if bytes.is_empty() || bytes.len() % 2 != 0 {
        return Ok(None);
    }
    let mut samples = Vec::new();
    rune_audio::decode_pcm_packet(
        rune_audio::ebml::EbmlCodec::PcmIntLit,
        &bytes,
        1,
        Some(16),
        &limits,
        &mut samples,
    )
    .map_err(|_| VoiceError::InvalidAudio)?;
    Ok(Some(Pcm {
        samples,
        rate,
        channels: 1,
    }))
}

fn decode_dictation(text: &str) -> Result<Option<SttEvent>, VoiceError> {
    if text.len() > MAX_FRAME_BYTES {
        return Err(VoiceError::Failed);
    }
    let value: Value = serde_json::from_str(text).map_err(|_| VoiceError::Failed)?;
    match value.get("type").and_then(Value::as_str) {
        Some("Error" | "error") => Err(VoiceError::Failed),
        Some("Results") => {
            let Some(text) = value
                .get("channel")
                .and_then(|channel| channel.get("alternatives"))
                .and_then(Value::as_array)
                .and_then(|alternatives| alternatives.first())
                .and_then(|alternative| alternative.get("transcript"))
                .and_then(Value::as_str)
            else {
                return Ok(None);
            };
            let text = transcript(text.trim());
            if value.get("is_final").and_then(Value::as_bool) == Some(true) {
                // An empty final retracts the interim line without adding words.
                Ok(Some(SttEvent::Final {
                    text: text.unwrap_or_default(),
                }))
            } else {
                Ok(text.map(|text| SttEvent::Interim { text }))
            }
        }
        _ => Ok(None),
    }
}

fn event_bytes(event: &LiveEvent) -> usize {
    match event {
        LiveEvent::Audio(pcm) => pcm.samples.len() * std::mem::size_of::<f32>(),
        LiveEvent::Interim(text) | LiveEvent::User(text) | LiveEvent::Assistant(text) => text.len(),
        LiveEvent::Ready | LiveEvent::Finished => 1,
    }
}

async fn gemini_session<S: AsyncRead + AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
    mut input: mpsc::Receiver<LiveInput>,
    events: mpsc::Sender<LiveEvent>,
    session: Session,
    setup: String,
) -> Result<(), VoiceError> {
    if input.is_closed() && input.is_empty() {
        return Ok(());
    }
    session
        .wait(&events, timed(socket.send(Message::Text(setup))))
        .await?;
    let mut ready = false;
    let result = drive_live(&mut socket, &mut input, &events, &session, &mut ready).await;
    // Cleanup has its own short budget and deliberately ignores cancellation:
    // explicit stop still attempts audioStreamEnd before the provider Close.
    let _ = tokio::time::timeout(CLOSE_GRACE, async {
        if ready {
            if let Ok(Some(end)) = encode_input(LiveInput::End) {
                let _ = socket.send(end).await;
            }
        }
        let _ = socket.close(None).await;
    })
    .await;
    result
}

async fn drive_live<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    input: &mut mpsc::Receiver<LiveInput>,
    events: &mpsc::Sender<LiveEvent>,
    session: &Session,
    ready: &mut bool,
) -> Result<(), VoiceError> {
    let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
    let mut pending = None;
    let mut buffered = Vec::new();
    let mut buffered_bytes = 0;
    loop {
        session.check()?;
        if *ready {
            if let Some(message) = pending.take() {
                session.wait(events, timed(socket.send(message))).await?;
                session.touch_at(Instant::now());
            }
        }
        tokio::select! {
            error = session.cancelled() => return Err(error),
            _ = events.closed() => return Err(VoiceError::Cancelled),
            _ = tokio::time::sleep_until(deadline), if !*ready => return Err(VoiceError::Unavailable),
            item = input.recv(), if *ready || pending.is_none() => {
                let Some(item) = item else { return Ok(()) };
                if matches!(item, LiveInput::End) {
                    return Ok(());
                }
                if let Some(message) = encode_input(item)? {
                    if *ready {
                        session.wait(events, timed(socket.send(message))).await?;
                        session.touch_at(Instant::now());
                    } else {
                        pending = Some(message);
                    }
                }
            }
            message = socket.next() => {
                match message {
                    Some(Ok(Message::Text(text))) => {
                        let frame = decode_live(&text)?;
                        if frame.ready && !*ready {
                            *ready = true;
                            session.publish(events, LiveEvent::Ready).await?;
                            for event in buffered.drain(..) {
                                session.publish(events, event).await?;
                            }
                        }
                        if *ready {
                            for event in frame.events {
                                session.publish(events, event).await?;
                            }
                        } else {
                            for event in frame.events {
                                buffered_bytes += event_bytes(&event);
                                if buffered.len() >= MAX_SETUP_EVENTS || buffered_bytes > MAX_FRAME_BYTES {
                                    return Err(VoiceError::Failed);
                                }
                                buffered.push(event);
                            }
                        }
                    }
                    Some(Ok(Message::Ping(_))) => session.wait(events, timed(socket.flush())).await?,
                    Some(Ok(Message::Close(_))) | None => return if *ready { Ok(()) } else { Err(VoiceError::Failed) },
                    Some(Ok(_)) => {},
                    Some(Err(_)) => return Err(VoiceError::Failed),
                }
            }
        }
    }
}

async fn dictation_session<S: AsyncRead + AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
    mut input: mpsc::Receiver<Vec<i16>>,
    events: mpsc::Sender<LiveEvent>,
    session: Session,
) -> Result<(), VoiceError> {
    if input.is_closed() && input.is_empty() {
        return Ok(());
    }
    session.publish(&events, LiveEvent::Ready).await?;
    let mut ended = false;
    let result = drive_dictation(&mut socket, &mut input, &events, &session, &mut ended).await;
    let result = match result {
        Ok(()) => session.publish(&events, LiveEvent::Finished).await,
        Err(error) => Err(error),
    };
    let _ = tokio::time::timeout(CLOSE_GRACE, async {
        if !ended {
            let _ = socket
                .send(Message::Text(r#"{"type":"CloseStream"}"#.into()))
                .await;
        }
        let _ = socket.close(None).await;
    })
    .await;
    result
}

async fn drive_dictation<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    input: &mut mpsc::Receiver<Vec<i16>>,
    events: &mpsc::Sender<LiveEvent>,
    session: &Session,
    ended: &mut bool,
) -> Result<(), VoiceError> {
    let mut finish_deadline = tokio::time::Instant::now() + MAX_SESSION_AGE;
    loop {
        session.check()?;
        tokio::select! {
            error = session.cancelled() => return Err(error),
            _ = events.closed() => return Err(VoiceError::Cancelled),
            _ = tokio::time::sleep_until(finish_deadline), if *ended => return Ok(()),
            samples = input.recv(), if !*ended => {
                match samples {
                    Some(samples) if !samples.is_empty() => {
                        let bytes = pcm_bytes(&samples)?;
                        session.wait(events, timed(socket.send(Message::Binary(bytes)))).await?;
                        session.touch_at(Instant::now());
                    }
                    Some(_) => {},
                    None => {
                        *ended = true;
                        session.wait(events, timed(socket.send(Message::Text(r#"{"type":"CloseStream"}"#.into())))).await?;
                        finish_deadline = tokio::time::Instant::now() + CLOSE_GRACE;
                    }
                }
            }
            message = socket.next() => {
                match message {
                    Some(Ok(Message::Text(text))) => {
                        match decode_dictation(&text)? {
                            Some(SttEvent::Interim { text }) => session.publish(events, LiveEvent::Interim(text)).await?,
                            Some(SttEvent::Final { text }) => session.publish(events, LiveEvent::User(text)).await?,
                            Some(SttEvent::Error { .. }) => return Err(VoiceError::Failed),
                            None => {},
                        }
                    }
                    Some(Ok(Message::Ping(_))) => session.wait(events, timed(socket.flush())).await?,
                    Some(Ok(Message::Close(_))) | None => return Ok(()),
                    Some(Ok(_)) => {},
                    Some(Err(_)) => return Err(VoiceError::Failed),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use serde_json::json;
    use tokio_tungstenite::{tungstenite::protocol::Role, WebSocketStream};

    fn cancelled() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    fn audio_frame(bytes: &[u8], mime: &str) -> String {
        json!({"serverContent":{"modelTurn":{"parts":[{"inlineData":{
            "mimeType":mime,"data":base64::engine::general_purpose::STANDARD.encode(bytes)
        }}]}}})
        .to_string()
    }

    async fn sockets() -> (
        WebSocketStream<tokio::io::DuplexStream>,
        WebSocketStream<tokio::io::DuplexStream>,
    ) {
        let (client, provider) = tokio::io::duplex(4096);
        tokio::join!(
            WebSocketStream::from_raw_socket(client, Role::Client, Some(socket_config())),
            WebSocketStream::from_raw_socket(provider, Role::Server, Some(socket_config())),
        )
    }

    #[test]
    fn provider_pcm_and_transcriptions_keep_turn_order_and_sample_rates() {
        let bytes = [0, 0, 255, 127, 0, 128];
        let frame = json!({"serverContent":{
            "inputTranscription":{"text":"hi there"},
            "outputTranscription":{"text":"hello"},
            "modelTurn":{"parts":[
                {"inlineData":{"mimeType":"image/png","data":"AAAA"}},
                {"inlineData":{"mimeType":"audio/pcm;rate=24000","data":base64::engine::general_purpose::STANDARD.encode(bytes)}},
                {"inlineData":{"mimeType":"audio/pcm;rate=16000","data":"AQACAA=="}}
            ]},"turnComplete":true
        }});
        let decoded = decode_live(&frame.to_string()).unwrap();
        assert!(!decoded.ready);
        assert!(matches!(&decoded.events[0], LiveEvent::User(text) if text == "hi there"));
        assert!(matches!(&decoded.events[1], LiveEvent::Assistant(text) if text == "hello"));
        let LiveEvent::Audio(pcm) = &decoded.events[2] else {
            panic!("missing PCM")
        };
        assert_eq!((pcm.rate, pcm.channels), (24000, 1));
        assert_eq!(pcm.samples, vec![0.0, 32767.0 / 32768.0, -1.0]);
        let LiveEvent::Audio(pcm) = &decoded.events[3] else {
            panic!("missing second PCM")
        };
        assert_eq!(pcm.rate, 16000);
        assert_eq!(pcm.samples, vec![1.0 / 32768.0, 2.0 / 32768.0]);
        assert!(matches!(decoded.events[4], LiveEvent::Finished));
        assert_eq!(decoded.events.len(), 5);
        assert!(decode_live("not json at all").unwrap().events.is_empty());
    }

    #[test]
    fn malformed_and_non_audio_parts_never_manufacture_transcripts() {
        for frame in [
            "not json",
            "{}",
            r#"{"serverContent":{"modelTurn":{"parts":[]}}}"#,
        ] {
            let decoded = decode_live(frame).unwrap();
            assert!(!decoded.ready);
            assert!(decoded.events.is_empty());
        }
        for frame in [
            audio_frame(&[1, 2, 3], "audio/pcm;rate=24000"),
            audio_frame(&[1, 2], "image/png"),
            audio_frame(&[1, 2], "audio/pcm;rate=0"),
            audio_frame(&[1, 2], "audio/pcm;rate=240000"),
            r#"{"serverContent":{"modelTurn":{"parts":[{"inlineData":{"mimeType":"audio/pcm","data":"!!!"}}]}}}"#.into(),
        ] {
            assert!(decode_live(&frame).unwrap().events.is_empty());
        }
        let decoded = decode_live(r#"{"serverContent":{"inputTranscription":{"text":""},"outputTranscription":{"text":""},"modelTurn":{"parts":[{"inlineData":{"mimeType":"audio/pcm;rate=24000","data":"AQID"}}]},"turnComplete":true}}"#).unwrap();
        assert!(matches!(decoded.events.as_slice(), [LiveEvent::Finished]));
    }

    #[test]
    fn live_transcription_deltas_preserve_word_separating_whitespace() {
        let mut spoken = String::new();
        for fragment in ["hello", " ", "世界"] {
            let decoded = decode_live(
                &json!({"serverContent":{"outputTranscription":{"text":fragment}}}).to_string(),
            )
            .unwrap();
            for event in decoded.events {
                if let LiveEvent::Assistant(text) = event {
                    spoken.push_str(&text);
                }
            }
        }
        assert_eq!(spoken, "hello 世界");
    }

    #[test]
    fn provider_error_payloads_are_value_free_failures_not_transcripts() {
        let secret = "Authorization: Token private-secret?key=private-secret";
        let error = decode_live(&json!({"error":{"message":secret},"serverContent":{"outputTranscription":{"text":"must not escape"}}}).to_string()).err().unwrap();
        assert!(matches!(error, VoiceError::Failed));
        assert!(!error.to_string().contains(secret));
        let error = decode_dictation(&json!({"type":"Error","message":secret}).to_string())
            .err()
            .unwrap();
        assert!(matches!(error, VoiceError::Failed));
        assert!(!error.to_string().contains("private-secret"));
        assert!(matches!(
            decode_dictation("not json"),
            Err(VoiceError::Failed)
        ));
    }

    #[test]
    fn dictation_interim_and_final_are_distinct_and_unicode_is_preserved() {
        let interim = decode_dictation(r#"{"type":"Results","is_final":false,"channel":{"alternatives":[{"transcript":"  こんにち  "}]}}"#).unwrap();
        assert_eq!(
            interim,
            Some(SttEvent::Interim {
                text: "こんにち".into()
            })
        );
        let final_text = decode_dictation(r#"{"type":"Results","is_final":true,"channel":{"alternatives":[{"transcript":"こんにちは"}]}}"#).unwrap();
        assert_eq!(
            final_text,
            Some(SttEvent::Final {
                text: "こんにちは".into()
            })
        );
        assert_eq!(
            decode_dictation(r#"{"type":"Metadata","transcript":"not speech"}"#).unwrap(),
            None
        );
        assert_eq!(
            decode_dictation(
                r#"{"type":"Results","channel":{"alternatives":[{"transcript":" "}]}}"#
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn input_encoding_preserves_text_pcm_and_exact_stream_end_with_real_bounds() {
        let Message::Text(text) = encode_input(LiveInput::Text("hi".into())).unwrap().unwrap()
        else {
            panic!("not text")
        };
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({"realtimeInput":{"text":"hi"}})
        );
        let Message::Text(audio) = encode_input(LiveInput::Audio(vec![1, -2, i16::MIN]))
            .unwrap()
            .unwrap()
        else {
            panic!("not PCM")
        };
        assert_eq!(
            serde_json::from_str::<Value>(&audio).unwrap(),
            json!({"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":"AQD+/wCA"}}})
        );
        let Message::Text(end) = encode_input(LiveInput::End).unwrap().unwrap() else {
            panic!("not end")
        };
        assert_eq!(
            serde_json::from_str::<Value>(&end).unwrap(),
            json!({"realtimeInput":{"audioStreamEnd":true}})
        );
        assert!(encode_input(LiveInput::Text("  ".into()))
            .unwrap()
            .is_none());
        assert!(encode_input(LiveInput::Audio(vec![])).unwrap().is_none());
        assert!(encode_input(LiveInput::Audio(vec![0; MAX_CHUNK_BYTES / 2])).is_ok());
        assert!(matches!(
            encode_input(LiveInput::Audio(vec![0; MAX_CHUNK_BYTES / 2 + 1])),
            Err(VoiceError::InvalidAudio)
        ));
        assert!(encode_input(LiveInput::Text("x".repeat(MAX_TEXT_BYTES))).is_ok());
        assert!(matches!(
            encode_input(LiveInput::Text("x".repeat(MAX_TEXT_BYTES + 1))),
            Err(VoiceError::Failed)
        ));
    }

    #[test]
    fn provider_frame_pcm_and_unicode_bounds_are_enforced_at_the_boundary() {
        let frame = audio_frame(&vec![0; MAX_PCM_BYTES], "audio/pcm");
        let decoded = decode_live(&frame).unwrap();
        let LiveEvent::Audio(pcm) = &decoded.events[0] else {
            panic!("missing bounded PCM")
        };
        assert_eq!(pcm.samples.len(), MAX_PCM_BYTES / 2);
        assert!(matches!(
            decode_live(&audio_frame(&vec![0; MAX_PCM_BYTES + 2], "audio/pcm")),
            Err(VoiceError::InvalidAudio)
        ));
        assert!(matches!(
            decode_live(&" ".repeat(MAX_FRAME_BYTES + 1)),
            Err(VoiceError::Failed)
        ));
        let original = format!("{}é", "x".repeat(MAX_TEXT_BYTES - 1));
        let decoded = decode_live(
            &json!({"serverContent":{"inputTranscription":{"text":original}}}).to_string(),
        )
        .unwrap();
        assert!(
            matches!(&decoded.events[0], LiveEvent::User(text) if text == &"x".repeat(MAX_TEXT_BYTES - 1))
        );
    }

    #[test]
    fn session_limits_release_on_drop_cancel_expiry_and_shutdown_without_poisoning_retry() {
        let sessions = Sessions::default();
        let now = Instant::now();
        let mut live = Vec::new();
        let mut dictation = Vec::new();
        for _ in 0..MAX_SESSIONS {
            live.push(sessions.reserve_at(Kind::Live, cancelled(), now).unwrap());
            dictation.push(
                sessions
                    .reserve_at(Kind::Dictation, cancelled(), now)
                    .unwrap(),
            );
        }
        assert!(matches!(
            sessions.reserve_at(Kind::Live, cancelled(), now),
            Err(VoiceError::Unavailable)
        ));
        assert!(matches!(
            sessions.reserve_at(Kind::Dictation, cancelled(), now),
            Err(VoiceError::Unavailable)
        ));
        live.pop();
        let replacement = sessions.reserve_at(Kind::Live, cancelled(), now).unwrap();
        dictation[0].control.cancel.store(true, Ordering::Release);
        assert!(sessions
            .reserve_at(Kind::Dictation, cancelled(), now)
            .is_ok());
        sessions.stop();
        assert!(matches!(
            replacement.check_at(now),
            Err(VoiceError::Cancelled)
        ));
        assert!(sessions.reserve_at(Kind::Live, cancelled(), now).is_ok());
        let expiring = sessions.reserve_at(Kind::Live, cancelled(), now).unwrap();
        assert!(matches!(
            expiring.check_at(now + SESSION_TTL),
            Err(VoiceError::Unavailable)
        ));
        let capped = sessions
            .reserve_at(Kind::Dictation, cancelled(), now)
            .unwrap();
        capped.touch_at(now + MAX_SESSION_AGE - Duration::from_secs(1));
        assert!(matches!(
            capped.check_at(now + MAX_SESSION_AGE),
            Err(VoiceError::Unavailable)
        ));
        let refreshed = sessions.reserve_at(Kind::Live, cancelled(), now).unwrap();
        refreshed.touch_at(now + SESSION_TTL - Duration::from_secs(1));
        assert!(refreshed.check_at(now + SESSION_TTL).is_ok());
        assert!(matches!(
            refreshed.check_at(now + SESSION_TTL * 2 - Duration::from_secs(1)),
            Err(VoiceError::Unavailable)
        ));
    }

    #[test]
    fn expiring_real_capacity_cancels_old_producers_before_admitting_a_replacement() {
        let sessions = Sessions::default();
        let now = Instant::now();
        let old = (0..MAX_SESSIONS)
            .map(|_| sessions.reserve_at(Kind::Live, cancelled(), now).unwrap())
            .collect::<Vec<_>>();
        let replacement = sessions
            .reserve_at(Kind::Live, cancelled(), now + SESSION_TTL)
            .unwrap();
        assert!(old
            .iter()
            .all(|session| session.control.cancel.load(Ordering::Acquire)));
        assert!(replacement.check_at(now + SESSION_TTL).is_ok());
    }

    fn core_fixture() -> (tempfile::TempDir, anima_core::AppCore) {
        let directory = tempfile::tempdir().unwrap();
        let database = anima_store::Database::open(&directory.path().join("live.sqlite")).unwrap();
        (directory, anima_core::AppCore::new(database))
    }

    fn save_provider(
        core: &anima_core::AppCore,
        id: &str,
        instance: &str,
        primary: bool,
        enabled: bool,
        config: Value,
    ) {
        core.provider_repo()
            .upsert_instance(&anima_store::StoredProvider {
                id: id.into(),
                instance_id: instance.into(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config,
                enabled,
                updated_at: 0,
                label: String::new(),
                is_primary: primary,
            })
            .unwrap();
    }

    #[test]
    fn saved_character_profile_and_voice_personalize_the_actual_live_setup() {
        let (_directory, core) = core_fixture();
        save_provider(
            &core,
            GOOGLE_PROVIDER,
            "",
            false,
            true,
            json!({"api_key":"fixture-google-key"}),
        );
        anima_store::CardRepo::new(core.db.clone()).insert("aria", r#"{"name":"Aria","system_prompt":"You are Aria.","description":"A quiet companion.","personality":"Curious"}"#, "Aria").unwrap();
        core.settings()
            .save_section(&CardsSettings {
                active_card_id: "aria".into(),
            })
            .unwrap();
        core.settings()
            .save_section(&SpeechSettings {
                voice: "Kore".into(),
                ..SpeechSettings::default()
            })
            .unwrap();
        core.settings()
            .save_section(&UserProfileSettings {
                name: "Mira".into(),
                description: "Loves books".into(),
                prompt: "Be concise".into(),
                voice_profile_id: String::new(),
            })
            .unwrap();
        let config = live_config(&core, false).unwrap();
        let setup: Value = serde_json::from_str(&config.setup).unwrap();
        let prompt = setup["setup"]["systemInstruction"]["parts"][0]["text"]
            .as_str()
            .unwrap();
        assert_eq!(prompt, "You are Aria.\nA quiet companion.\nCurious\n\n[User Profile]\nName: Mira\nDescription: Loves books\nPrompt: Be concise");
        assert_eq!(
            setup["setup"]["generationConfig"]["speechConfig"]["voiceConfig"]
                ["prebuiltVoiceConfig"]["voiceName"],
            "Kore"
        );
        assert!(!config.setup.contains("fixture-google-key"));
    }

    #[test]
    fn live_setup_keeps_virtual_voice_selectors_and_foreign_base_voices_local() {
        let (_directory, core) = core_fixture();
        save_provider(
            &core,
            GOOGLE_PROVIDER,
            "",
            false,
            true,
            json!({"api_key":"fixture-google-key"}),
        );
        core.settings()
            .save_section(&UserProfileSettings {
                voice_profile_id: "private-user-id".into(),
                ..UserProfileSettings::default()
            })
            .unwrap();
        for (provider, selector) in [
            ("virtual-audio-studio", "private-id"),
            ("virtual-audio-studio", "private-name"),
            (" virtual-audio-studio ", "private-missing"),
            ("virtual-audio-studio:other", "private-id"),
        ] {
            core.settings()
                .save_section(&SpeechSettings {
                    active_provider: provider.into(),
                    voice: selector.into(),
                    voice_profiles: vec![json!({"id":"private-id", "name":"private-name",
                    "baseProvider":"piper:work", "baseVoice":"private-base"})],
                    ..SpeechSettings::default()
                })
                .unwrap();
            let config = live_config(&core, false).unwrap();
            let setup: Value = serde_json::from_str(&config.setup).unwrap();
            assert_eq!(
                setup["setup"]["generationConfig"]["speechConfig"]["voiceConfig"]
                    ["prebuiltVoiceConfig"]["voiceName"],
                "Puck"
            );
            assert!(!config.setup.contains("private-"));
        }
    }

    #[test]
    fn unsaved_personalization_does_not_invent_a_user_profile_or_enable_grounding() {
        let (_directory, core) = core_fixture();
        save_provider(
            &core,
            GOOGLE_PROVIDER,
            "",
            false,
            true,
            json!({"api_key":"fixture-google-key"}),
        );
        let config = live_config(&core, false).unwrap();
        let value: Value = serde_json::from_str(&config.setup).unwrap();
        let setup = &value["setup"];
        assert_eq!(setup["model"], "models/gemini-3.1-flash-live-preview");
        assert_eq!(
            setup["generationConfig"]["responseModalities"],
            json!(["AUDIO"])
        );
        assert_eq!(
            setup["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]
                ["voiceName"],
            "Puck"
        );
        assert_eq!(
            setup["systemInstruction"]["parts"][0]["text"],
            "You are an AI assistant."
        );
        assert!(setup.get("tools").is_none());
    }

    #[test]
    fn credentials_require_an_enabled_selected_instance_and_never_use_an_arbitrary_sibling() {
        let (_directory, core) = core_fixture();
        save_provider(
            &core,
            GOOGLE_PROVIDER,
            "other",
            false,
            true,
            json!({"apiKey":"sibling-key"}),
        );
        assert!(matches!(
            live_config(&core, false),
            Err(VoiceError::Unavailable)
        ));
        save_provider(
            &core,
            GOOGLE_PROVIDER,
            "",
            false,
            false,
            json!({"apiKey":"disabled-key"}),
        );
        assert!(matches!(
            live_config(&core, false),
            Err(VoiceError::Unavailable)
        ));
        save_provider(
            &core,
            GOOGLE_PROVIDER,
            "",
            true,
            true,
            json!({"apiKey":"********"}),
        );
        assert!(matches!(
            live_config(&core, false),
            Err(VoiceError::Unavailable)
        ));
        save_provider(
            &core,
            DEEPGRAM_PROVIDER,
            "chosen",
            false,
            true,
            json!({"apiKey":"chosen-key","model":"nova-3"}),
        );
        core.settings().save_section(&HearingSettings {
            active_provider: format!("{DEEPGRAM_PROVIDER}:chosen"),
            active_custom_model: "nova custom&language=wrong".into(),
            transcription_provider_settings: json!({"deepgram-transcription":{"language":"ja"}}),
            ..HearingSettings::default()
        }).unwrap();
        let config = dictation_config(&core).unwrap();
        assert_eq!(config.key.as_str(), "chosen-key");
        let query = config
            .endpoint
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(
            query.get("model").map(|model| model.as_ref()),
            Some("nova custom&language=wrong")
        );
        assert_eq!(
            query.get("language").map(|language| language.as_ref()),
            Some("ja")
        );
        assert!(!config.endpoint.as_str().contains("chosen-key"));
        core.settings()
            .save_section(&HearingSettings {
                active_provider: "whisper-local".into(),
                ..HearingSettings::default()
            })
            .unwrap();
        assert!(matches!(
            dictation_config(&core),
            Err(VoiceError::Unavailable)
        ));
    }

    #[tokio::test]
    async fn deepgram_allows_stream_setup_but_never_sends_a_recording_as_openai_multipart() {
        let directory = tempfile::tempdir().unwrap();
        let runtime =
            crate::Runtime::open(crate::ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        handle
            .save_provider(crate::providers::ProviderEdit {
                id: DEEPGRAM_PROVIDER.into(),
                primary: true,
                enabled: true,
                api_key: Some("fixture-key".into()),
                base_url: Some("https://example.invalid/v1".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        handle
            .update::<HearingSettings>(|s| s.active_provider = DEEPGRAM_PROVIDER.into())
            .await
            .unwrap();
        handle
            .read(|services| -> Result<(), VoiceError> {
                let stream = dictation_config(&services.core)?;
                assert_eq!(stream.endpoint.scheme(), "wss");
                assert_eq!(stream.endpoint.path(), "/v1/listen");
                Ok(())
            })
            .await
            .unwrap();
        assert!(matches!(
            handle.transcribe(vec![1, -2]).await,
            Err(VoiceError::Unavailable)
        ));
        runtime.shutdown().await.unwrap();
    }

    #[test]
    fn dictation_accepts_the_catalog_https_base_without_duplicating_the_listen_path() {
        let (_directory, core) = core_fixture();
        core.settings()
            .save_section(&HearingSettings {
                active_provider: DEEPGRAM_PROVIDER.into(),
                ..HearingSettings::default()
            })
            .unwrap();
        for (base, expected) in [
            (
                "https://api.deepgram.com/v1",
                "wss://api.deepgram.com/v1/listen",
            ),
            (
                "wss://voice.example.invalid/proxy",
                "wss://voice.example.invalid/proxy/v1/listen",
            ),
            (
                "https://voice.example.invalid/proxy/v1/listen/",
                "wss://voice.example.invalid/proxy/v1/listen",
            ),
        ] {
            save_provider(
                &core,
                DEEPGRAM_PROVIDER,
                "",
                true,
                true,
                json!({"api_key":"fixture-key", "base_url":base}),
            );
            let config = dictation_config(&core).unwrap();
            assert_eq!(config.endpoint.as_str().split('?').next(), Some(expected));
            assert!(!config.endpoint.as_str().contains("fixture-key"));
        }
        for base in [
            "http://voice.example.invalid",
            "ws://voice.example.invalid",
            "https://name@voice.example.invalid",
        ] {
            save_provider(
                &core,
                DEEPGRAM_PROVIDER,
                "",
                true,
                true,
                json!({"api_key":"fixture-key", "base_url":base}),
            );
            assert!(matches!(
                dictation_config(&core),
                Err(VoiceError::Unavailable)
            ));
        }
    }

    #[tokio::test]
    async fn a_closed_input_before_setup_does_not_send_setup_or_emit_ready() {
        let (socket, mut provider) = sockets().await;
        let session = Sessions::default()
            .reserve_at(Kind::Live, cancelled(), Instant::now())
            .unwrap();
        let (input, receiver) = mpsc::channel(1);
        drop(input);
        let (events, mut received) = mpsc::channel(1);
        gemini_session(socket, receiver, events, session, "{}".into())
            .await
            .unwrap();
        assert!(received.recv().await.is_none());
        assert!(provider
            .next()
            .await
            .is_none_or(|message| !matches!(message, Ok(Message::Text(_)))));
    }

    #[test]
    fn personalized_setup_keeps_audio_grounding_opt_in_and_requests_transcriptions() {
        let plain = setup_message("Kore", "You are Aria.", false).unwrap();
        let setup = &plain["setup"];
        assert_eq!(setup["model"], "models/gemini-3.1-flash-live-preview");
        assert_eq!(
            setup["generationConfig"]["responseModalities"],
            json!(["AUDIO"])
        );
        assert_eq!(
            setup["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]
                ["voiceName"],
            "Kore"
        );
        assert_eq!(
            setup["systemInstruction"]["parts"][0]["text"],
            "You are Aria."
        );
        assert_eq!(
            setup["historyConfig"]["initialHistoryInClientContent"],
            true
        );
        assert_eq!(setup["inputAudioTranscription"], json!({}));
        assert_eq!(setup["outputAudioTranscription"], json!({}));
        assert!(setup.get("tools").is_none());
        assert_eq!(
            setup_message("Kore", "You are Aria.", true).unwrap()["setup"]["tools"],
            json!([{"google_search":{}}])
        );
    }

    #[tokio::test]
    async fn cancellation_before_setup_ack_discards_early_transcripts_and_releases_socket() {
        let (socket, mut provider) = sockets().await;
        let sessions = Sessions::default();
        let cancel = cancelled();
        let session = sessions
            .reserve_at(Kind::Live, cancel.clone(), Instant::now())
            .unwrap();
        let (_input, input) = mpsc::channel(1);
        let (events, mut received) = mpsc::channel(4);
        let running = tokio::spawn(gemini_session(
            socket,
            input,
            events,
            session,
            json!({"setup":{}}).to_string(),
        ));
        assert!(matches!(provider.next().await, Some(Ok(Message::Text(_)))));
        provider
            .send(Message::Text(
                r#"{"serverContent":{"outputTranscription":{"text":"old words"}}}"#.into(),
            ))
            .await
            .unwrap();
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), running)
                .await
                .unwrap()
                .unwrap(),
            Err(VoiceError::Cancelled)
        ));
        assert!(received.recv().await.is_none());
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(1), provider.next())
                .await
                .unwrap(),
            Some(Ok(Message::Close(_)))
        ));
    }

    #[tokio::test]
    async fn provider_setup_failure_discards_buffered_events_and_does_not_emit_ready() {
        let (socket, mut provider) = sockets().await;
        let session = Sessions::default()
            .reserve_at(Kind::Live, cancelled(), Instant::now())
            .unwrap();
        let (_input, input) = mpsc::channel(1);
        let (events, mut received) = mpsc::channel(4);
        let running = tokio::spawn(gemini_session(socket, input, events, session, "{}".into()));
        provider.next().await.unwrap().unwrap();
        provider
            .send(Message::Text(
                r#"{"serverContent":{"inputTranscription":{"text":"uncommitted"}}}"#.into(),
            ))
            .await
            .unwrap();
        provider
            .send(Message::Text(
                r#"{"error":{"message":"api_key=must-not-leak"}}"#.into(),
            ))
            .await
            .unwrap();
        assert!(matches!(running.await.unwrap(), Err(VoiceError::Failed)));
        assert!(received.recv().await.is_none());
    }

    #[tokio::test]
    async fn successful_setup_releases_early_frames_after_ready_then_ends_audio_once() {
        let (socket, mut provider) = sockets().await;
        let session = Sessions::default()
            .reserve_at(Kind::Live, cancelled(), Instant::now())
            .unwrap();
        let (input, receiver) = mpsc::channel(1);
        let (events, mut received) = mpsc::channel(4);
        let running = tokio::spawn(gemini_session(
            socket,
            receiver,
            events,
            session,
            "{}".into(),
        ));
        provider.next().await.unwrap().unwrap();
        provider
            .send(Message::Text(
                r#"{"serverContent":{"inputTranscription":{"text":"early"}}}"#.into(),
            ))
            .await
            .unwrap();
        provider
            .send(Message::Text(r#"{"setupComplete":{}}"#.into()))
            .await
            .unwrap();
        assert!(matches!(received.recv().await, Some(LiveEvent::Ready)));
        assert!(matches!(received.recv().await, Some(LiveEvent::User(text)) if text == "early"));
        provider
            .send(Message::Text(
                r#"{"serverContent":{"inputTranscription":{"text":"later"}}}"#.into(),
            ))
            .await
            .unwrap();
        assert!(matches!(received.recv().await, Some(LiveEvent::User(text)) if text == "later"));
        input.send(LiveInput::End).await.unwrap();
        let Message::Text(end) = provider.next().await.unwrap().unwrap() else {
            panic!("missing stream end")
        };
        assert_eq!(
            serde_json::from_str::<Value>(&end).unwrap(),
            json!({"realtimeInput":{"audioStreamEnd":true}})
        );
        assert!(matches!(provider.next().await, Some(Ok(Message::Close(_)))));
        running.await.unwrap().unwrap();
        assert!(received.recv().await.is_none());
        assert!(input.send(LiveInput::Audio(vec![9])).await.is_err());
    }

    #[tokio::test]
    async fn cancelling_an_active_live_session_ends_audio_before_close_even_with_backpressure() {
        let (socket, mut provider) = sockets().await;
        let cancel = cancelled();
        let session = Sessions::default()
            .reserve_at(Kind::Live, cancel.clone(), Instant::now())
            .unwrap();
        let (_input, receiver) = mpsc::channel(1);
        let (events, mut received) = mpsc::channel(1);
        let running = tokio::spawn(gemini_session(
            socket,
            receiver,
            events,
            session,
            "{}".into(),
        ));
        provider.next().await.unwrap().unwrap();
        provider
            .send(Message::Text(r#"{"setupComplete":{}}"#.into()))
            .await
            .unwrap();
        assert!(matches!(received.recv().await, Some(LiveEvent::Ready)));
        provider.send(Message::Text(r#"{"serverContent":{"inputTranscription":{"text":"hi"},"outputTranscription":{"text":"hello"}}}"#.into())).await.unwrap();
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), running)
                .await
                .unwrap()
                .unwrap(),
            Err(VoiceError::Cancelled)
        ));
        let Message::Text(end) = provider.next().await.unwrap().unwrap() else {
            panic!("missing stream end")
        };
        assert_eq!(
            serde_json::from_str::<Value>(&end).unwrap(),
            json!({"realtimeInput":{"audioStreamEnd":true}})
        );
        assert!(matches!(provider.next().await, Some(Ok(Message::Close(_)))));
    }

    #[tokio::test]
    async fn dropping_the_running_future_cancels_capture_and_releases_real_capacity() {
        let sessions = Sessions::default();
        let mut leases = (0..MAX_SESSIONS)
            .map(|_| {
                sessions
                    .reserve_at(Kind::Live, cancelled(), Instant::now())
                    .unwrap()
            })
            .collect::<Vec<_>>();
        assert!(matches!(
            sessions.reserve_at(Kind::Live, cancelled(), Instant::now()),
            Err(VoiceError::Unavailable)
        ));
        let lease = leases.pop().unwrap();
        let cancel = lease.control.cancel.clone();
        let (socket, mut provider) = sockets().await;
        let (_input, receiver) = mpsc::channel(1);
        let (events, mut received) = mpsc::channel(1);
        let running = tokio::spawn(gemini_session(socket, receiver, events, lease, "{}".into()));
        provider.next().await.unwrap().unwrap();
        running.abort();
        assert!(running.await.unwrap_err().is_cancelled());
        assert!(cancel.load(Ordering::Acquire));
        assert!(received.recv().await.is_none());
        assert!(sessions
            .reserve_at(Kind::Live, cancelled(), Instant::now())
            .is_ok());
    }

    #[tokio::test]
    async fn provider_transport_rejects_an_oversized_frame_before_any_delivery() {
        let (socket, mut provider) = sockets().await;
        let session = Sessions::default()
            .reserve_at(Kind::Live, cancelled(), Instant::now())
            .unwrap();
        let (_input, receiver) = mpsc::channel(1);
        let (events, mut received) = mpsc::channel(1);
        let running = tokio::spawn(gemini_session(
            socket,
            receiver,
            events,
            session,
            "{}".into(),
        ));
        provider.next().await.unwrap().unwrap();
        let sending = provider.send(Message::Text("x".repeat(MAX_FRAME_BYTES + 1)));
        let (result, _) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(running, sending)
        })
        .await
        .unwrap();
        assert!(matches!(result.unwrap(), Err(VoiceError::Failed)));
        assert!(received.recv().await.is_none());
    }

    #[tokio::test]
    async fn dictation_drains_final_segment_after_close_and_never_exposes_provider_errors() {
        let (socket, mut provider) = sockets().await;
        let session = Sessions::default()
            .reserve_at(Kind::Dictation, cancelled(), Instant::now())
            .unwrap();
        let (input, receiver) = mpsc::channel(1);
        let (events, mut received) = mpsc::channel(4);
        let running = tokio::spawn(dictation_session(socket, receiver, events, session));
        assert!(matches!(received.recv().await, Some(LiveEvent::Ready)));
        input.send(vec![1, -2]).await.unwrap();
        assert_eq!(
            provider.next().await.unwrap().unwrap(),
            Message::Binary(vec![1, 0, 254, 255])
        );
        provider.send(Message::Text(r#"{"type":"Results","is_final":false,"channel":{"alternatives":[{"transcript":"uncertain"}]}}"#.into())).await.unwrap();
        provider.send(Message::Text(r#"{"type":"Results","is_final":true,"channel":{"alternatives":[{"transcript":""}]}}"#.into())).await.unwrap();
        assert!(
            matches!(received.recv().await, Some(LiveEvent::Interim(text)) if text == "uncertain")
        );
        assert!(
            matches!(tokio::time::timeout(Duration::from_secs(1), received.recv()).await.unwrap(), Some(LiveEvent::User(text)) if text.is_empty())
        );
        drop(input);
        let Message::Text(end) = provider.next().await.unwrap().unwrap() else {
            panic!("missing CloseStream")
        };
        assert_eq!(
            serde_json::from_str::<Value>(&end).unwrap(),
            json!({"type":"CloseStream"})
        );
        provider.send(Message::Text(r#"{"type":"Results","is_final":true,"channel":{"alternatives":[{"transcript":"last word"}]}}"#.into())).await.unwrap();
        provider.close(None).await.unwrap();
        assert!(
            matches!(received.recv().await, Some(LiveEvent::User(text)) if text == "last word")
        );
        assert!(matches!(received.recv().await, Some(LiveEvent::Finished)));
        running.await.unwrap().unwrap();
        assert!(received.recv().await.is_none());
    }
}
