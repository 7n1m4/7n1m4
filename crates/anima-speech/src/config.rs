// SPDX-License-Identifier: MIT

//! Static catalog of every speech provider id in the AIRI port manifest
//! (`docs/port-manifest/speech.md`) plus the builder that turns a
//! [`TtsProviderConfig`] into a boxed [`SpeechSynthesizer`].
//!
//! The catalog mirrors the Vue registry's `speech.ts` metadata: base URLs, default
//! models and credential requirements are the ones the frontend ships. Wire-shape
//! fidelity per family is documented on each def and in the phase note.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::client_common::http_client;
use crate::client_elevenlabs::ElevenLabsClient;
use crate::client_gemini_tts::GeminiTtsClient;
use crate::client_mimo::MimoAudioClient;
use crate::client_minimax::MinimaxClient;
use crate::client_openai::OpenAiSpeechClient;
use crate::client_openrouter::OpenRouterAudioClient;
use crate::client_player2::Player2Client;
use crate::client_polly::PollyClient;
use crate::client_unspeech::{UnspeechBackend, UnspeechProxyClient};
use crate::client_voicevox::VoicevoxClient;
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;

/// Provider family / wire-shape selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TtsProviderKind {
    /// `POST {base}/audio/speech`, `Authorization: Bearer` — the xsai `generateSpeech` shape.
    OpenAiCompatible,
    /// ElevenLabs native `POST /v1/text-to-speech/{voiceId}`.
    ElevenLabsNative,
    /// OpenAI-compatible via the unspeech proxy with provider-prefixed model ids
    /// (`microsoft/…`, `deepgram/…`, `alibaba/…`, `volcengine/…`) and a nested `extra_body`.
    UnspeechProxy(UnspeechBackend),
    /// VOICEVOX-family two-step `audio_query` → `synthesis` (VOICEVOX, AivisSpeech).
    VoicevoxFamily,
    /// Player2 local endpoint (`POST {base}/tts/speak`, JSON `{data: base64}` response).
    Player2,
    /// MiniMax native `POST {base}/t2a_v2` with hex-audio SSE stream.
    Minimax,
    /// Xiaomi MiMo chat-completions-with-audio.
    MimoAudio,
    /// Google Gemini native `generateContent` with `responseModalities: ["AUDIO"]`.
    GeminiNative,
    /// OpenRouter `chat/completions` streaming audio deltas (PCM16, wrapped to WAV).
    OpenRouterAudio,
    /// AWS Polly `POST https://polly.{region}.amazonaws.com/v1/speech` with SigV4.
    Polly,
    /// In-process Kokoro-82M ONNX inference (P9 lane 3). No network at inference time.
    KokoroLocal,
    /// Registered but intentionally not ported (see phase note); builds to a stub error.
    Unsupported,
    /// AIRI `speech-noop` ("None"): synthesizes an empty WAV, no network.
    Noop,
}

/// Free-form runtime configuration for one provider instance.
///
/// Mirrors the plan's `TtsProviderConfig { id, kind, api_key?, base_url?, model?, voice?, extra }`.
#[derive(Debug, Clone, Default)]
pub struct TtsProviderConfig {
    /// Registry id (e.g. `openai-audio-speech`). Selects the family + defaults when `kind` is `None`.
    pub id: String,
    /// Explicit family override. When `None`, the family is looked up from `id`.
    pub kind: Option<TtsProviderKind>,
    /// API key. Transport/meaning is family-specific (Bearer for OpenAI-compatible,
    /// `xi-api-key` for ElevenLabs native, `api-key` for MiMo, SigV4 access key id for Polly…).
    pub api_key: Option<String>,
    /// Base URL override. Falls back to the registry default for `id`.
    pub base_url: Option<String>,
    /// Model override. Falls back to the config/request, then the registry default.
    pub model: Option<String>,
    /// Voice override. Falls back to the per-call voice argument.
    pub voice: Option<String>,
    /// Free-form provider extras (region, secret access key, `extra_body`, voice settings…).
    /// Keys are family-specific; see each client.
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Static metadata for one registry id (base URL, default model, whether credentials are required).
#[derive(Debug, Clone)]
pub struct TtsProviderDef {
    /// Registry id.
    pub id: &'static str,
    /// Human name.
    pub name: &'static str,
    /// Provider family.
    pub kind: TtsProviderKind,
    /// Default base URL (empty when the family needs none / unsupported).
    pub default_base_url: &'static str,
    /// Default model id.
    pub default_model: &'static str,
    /// Default voice id.
    pub default_voice: &'static str,
    /// Whether an API key is required to use the provider.
    pub requires_api_key: bool,
    /// Port status.
    pub status: TtsStatus,
    /// Short note on wire-shape fidelity or why the provider is unsupported.
    pub note: &'static str,
    /// Canonical row this id duplicates, if any (same wire + defaults).
    pub alias_of: Option<&'static str>,
}

/// Port status of a registry id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TtsStatus {
    /// HTTP wire shape ported faithfully from the Vue sources in this repo.
    Ported,
    /// Portable parts implemented; behavior inferred where the repo does not document the wire shape.
    Partial,
    /// In-process/WASM adapter or Vue-only composition; cannot be ported as an HTTP client.
    Unsupported,
}

/// The complete catalog — every id from the Vue speech registry (26 ids; the plan said 27,
/// the registry in this repo defines 26).
pub const TTS_PROVIDER_DEFS: &[TtsProviderDef] = &[
    TtsProviderDef { id: "speech-noop", name: "None", kind: TtsProviderKind::Noop, default_base_url: "", default_model: "noop", default_voice: "", requires_api_key: false, status: TtsStatus::Ported, note: "Empty WAV; plays silence. Matches the Vue noop semantics (empty buffer).", alias_of: None },
    TtsProviderDef { id: "virtual-audio-studio", name: "Audio Studio (Virtual)", kind: TtsProviderKind::Unsupported, default_base_url: "", default_model: "virtual", default_voice: "", requires_api_key: false, status: TtsStatus::Unsupported, note: "Vue-only composition over other engines with JS premium FX; no HTTP contract exists.", alias_of: None },
    TtsProviderDef { id: "kokoro-local", name: "Kokoro TTS", kind: TtsProviderKind::KokoroLocal, default_base_url: "", default_model: "kokoro", default_voice: "af_heart", requires_api_key: false, status: TtsStatus::Partial, note: "In-process ONNX Runtime inference; G2P via espeak-ng when a binary is reachable (env AIRI_QT_ESPEAK or a standard location), rule-based fallback otherwise. Model + voices fetched on first run; never committed.", alias_of: None },
    TtsProviderDef { id: "moss-nano-local", name: "Moss TTS (Nano)", kind: TtsProviderKind::Unsupported, default_base_url: "", default_model: "moss-tts-nano-100m", default_voice: "", requires_api_key: false, status: TtsStatus::Unsupported, note: "In-process adapter (getMossAdapterInstance), not an HTTP service.", alias_of: None },
    TtsProviderDef { id: "pocket-tts-local", name: "Pocket TTS (Kyutai Local)", kind: TtsProviderKind::Unsupported, default_base_url: "", default_model: "english_2026-04", default_voice: "", requires_api_key: false, status: TtsStatus::Unsupported, note: "In-process adapter (getPocketTtsAdapterInstance), not an HTTP service.", alias_of: None },
    TtsProviderDef { id: "ming3-local", name: "Ming 3.0 TTS", kind: TtsProviderKind::Unsupported, default_base_url: "", default_model: "ming3", default_voice: "", requires_api_key: false, status: TtsStatus::Unsupported, note: "In-process WASM adapter (getMing3AdapterInstance), not an HTTP service.", alias_of: None },
    TtsProviderDef { id: "airi-audio-server", name: "AIRI Audio Server", kind: TtsProviderKind::OpenAiCompatible, default_base_url: "http://127.0.0.1:8095/v1/", default_model: "omnivoice-tts", default_voice: "", requires_api_key: false, status: TtsStatus::Ported, note: "OpenAI-compatible; the Vue registry points createOpenAI at it identically.", alias_of: None },
    TtsProviderDef { id: "chatterbox", name: "Chatterbox (Legacy)", kind: TtsProviderKind::OpenAiCompatible, default_base_url: "http://127.0.0.1:8095/v1/", default_model: "omnivoice-tts", default_voice: "", requires_api_key: false, status: TtsStatus::Ported, note: "Legacy alias of AIRI Audio Server (same default base URL).", alias_of: Some("airi-audio-server") },
    TtsProviderDef { id: "openai-audio-speech", name: "OpenAI", kind: TtsProviderKind::OpenAiCompatible, default_base_url: "https://api.openai.com/v1/", default_model: "tts-1", default_voice: "alloy", requires_api_key: true, status: TtsStatus::Ported, note: "POST /audio/speech; speed sent when set; response_format sent when set.", alias_of: None },
    TtsProviderDef { id: "openai-compatible-audio-speech", name: "OpenAI Compatible", kind: TtsProviderKind::OpenAiCompatible, default_base_url: "", default_model: "tts-1", default_voice: "alloy", requires_api_key: false, status: TtsStatus::Ported, note: "BYO endpoint; no default base URL (required).", alias_of: Some("openai-audio-speech") },
    TtsProviderDef { id: "comet-api-speech", name: "CometAPI Speech", kind: TtsProviderKind::OpenAiCompatible, default_base_url: "https://api.cometapi.com/v1/", default_model: "tts-1", default_voice: "alloy", requires_api_key: true, status: TtsStatus::Ported, note: "OpenAI-compatible hosted gateway.", alias_of: None },
    TtsProviderDef { id: "xai-audio-speech", name: "xAI", kind: TtsProviderKind::OpenAiCompatible, default_base_url: "https://api.x.ai/v1/", default_model: "grok-2-tts", default_voice: "Ara", requires_api_key: true, status: TtsStatus::Ported, note: "xAI has no model selection; grok-2-tts is the Vue-listed model id.", alias_of: None },
    TtsProviderDef { id: "index-tts-vllm", name: "Index-TTS by Bilibili", kind: TtsProviderKind::OpenAiCompatible, default_base_url: "http://localhost:11996/tts/", default_model: "IndexTTS-1.5", default_voice: "", requires_api_key: false, status: TtsStatus::Ported, note: "Vue calls xsai generateSpeech against {base}/tts/ → POST localhost:11996/tts/audio/speech. There is NO /synthesize endpoint anywhere in this repo; the Control Center label was not verifiable. Voices at GET {base}/audio/voices.", alias_of: None },
    TtsProviderDef { id: "elevenlabs", name: "ElevenLabs", kind: TtsProviderKind::ElevenLabsNative, default_base_url: "https://api.elevenlabs.io/v1/", default_model: "eleven_multilingual_v2", default_voice: "", requires_api_key: true, status: TtsStatus::Ported, note: "Native API (xi-api-key); voice id in URL path; voice_settings mapped from options.", alias_of: None },
    TtsProviderDef { id: "microsoft-speech", name: "Microsoft / Azure Speech", kind: TtsProviderKind::UnspeechProxy(UnspeechBackend::Microsoft), default_base_url: "https://unspeech.hyp3r.link/v1/", default_model: "v1", default_voice: "", requires_api_key: true, status: TtsStatus::Ported, note: "unspeech proxy; model microsoft/{model}; extra_body: deployment_id/region/sample_rate/(lang,gender,voice|disable_ssml).", alias_of: None },
    TtsProviderDef { id: "deepgram-tts", name: "Deepgram", kind: TtsProviderKind::UnspeechProxy(UnspeechBackend::Deepgram), default_base_url: "https://unspeech.hyp3r.link/v1/", default_model: "aura-2", default_voice: "", requires_api_key: true, status: TtsStatus::Ported, note: "unspeech proxy; model deepgram/{model}.", alias_of: None },
    TtsProviderDef { id: "alibaba-cloud-model-studio", name: "Alibaba Cloud Model Studio", kind: TtsProviderKind::UnspeechProxy(UnspeechBackend::Alibaba), default_base_url: "https://unspeech.hyp3r.link/v1/", default_model: "cosyvoice-v2", default_voice: "", requires_api_key: true, status: TtsStatus::Ported, note: "unspeech proxy; model alibaba/{model}; extra_body: pitch/rate/sample_rate/volume.", alias_of: None },
    TtsProviderDef { id: "volcengine", name: "Volcengine", kind: TtsProviderKind::UnspeechProxy(UnspeechBackend::Volcengine), default_base_url: "https://unspeech.hyp3r.link/v1/", default_model: "v1", default_voice: "", requires_api_key: true, status: TtsStatus::Ported, note: "unspeech proxy; model volcengine/{model}; extra_body {app:{appid,token},user?,audio?}; requires extra.app_id (Vue: config.app.appId).", alias_of: None },
    TtsProviderDef { id: "voicevox", name: "VOICEVOX", kind: TtsProviderKind::VoicevoxFamily, default_base_url: "http://localhost:50021/", default_model: "default", default_voice: "", requires_api_key: false, status: TtsStatus::Ported, note: "Two-step audio_query → synthesis; speed/pitch/intonation/volume mapped to *Scale fields.", alias_of: None },
    TtsProviderDef { id: "aivis-speech", name: "AivisSpeech", kind: TtsProviderKind::VoicevoxFamily, default_base_url: "http://localhost:10101/", default_model: "default", default_voice: "", requires_api_key: false, status: TtsStatus::Ported, note: "Identical VOICEVOX-family contract on port 10101.", alias_of: Some("voicevox") },
    TtsProviderDef { id: "player2-speech", name: "Player2 Speech", kind: TtsProviderKind::Player2, default_base_url: "http://localhost:4315/v1/", default_model: "player2-tts", default_voice: "", requires_api_key: false, status: TtsStatus::Ported, note: "Vue uses @xsai-ext createPlayer2: POST {base}/tts/speak, body {audio_format?, play_in_app:false, speed?, text, voice_ids:[voice]}, response JSON {data: base64}. game_key header defaults to 'airi'.", alias_of: None },
    TtsProviderDef { id: "minimax-speech", name: "MiniMax Speech", kind: TtsProviderKind::Minimax, default_base_url: "https://api.minimax.io", default_model: "speech-2.8-hd", default_voice: "English_Graceful_Lady", requires_api_key: true, status: TtsStatus::Ported, note: "POST /v1/t2a_v2 stream:true; hex audio in SSE events (status != 2); mp3 out; music yields 32 kHz mono.", alias_of: None },
    TtsProviderDef { id: "mimo-audio-speech", name: "Xiaomi MiMo", kind: TtsProviderKind::MimoAudio, default_base_url: "https://api.xiaomimimo.com/v1/", default_model: "mimo-v2.5-tts", default_voice: "mimo_default", requires_api_key: true, status: TtsStatus::Ported, note: "chat/completions with audio {voice, format:'wav'}; 'api-key' header (not Bearer); base64 WAV in choices[0].message.audio.data.", alias_of: None },
    TtsProviderDef { id: "google-gemini-audio-speech", name: "Google Gemini", kind: TtsProviderKind::GeminiNative, default_base_url: "https://generativelanguage.googleapis.com/v1beta/", default_model: "gemini-2.5-flash-preview-tts", default_voice: "Kore", requires_api_key: true, status: TtsStatus::Ported, note: "Native generateContent responseModalities [AUDIO]; inlineData base64 PCM16 24 kHz mono wrapped to WAV. Dedicated key only (Vue also falls back to the Gemini chat key — not wired here).", alias_of: None },
    TtsProviderDef { id: "openrouter-audio-speech", name: "OpenRouter", kind: TtsProviderKind::OpenRouterAudio, default_base_url: "https://openrouter.ai/api/v1/", default_model: "openai/gpt-audio-mini", default_voice: "alloy", requires_api_key: true, status: TtsStatus::Ported, note: "chat/completions modalities [text,audio] stream:true; SSE delta.audio.data base64 PCM16 24 kHz wrapped to WAV (mirrors the Vue wrapper).", alias_of: None },
    TtsProviderDef { id: "aws-polly-tts", name: "Amazon AWS Polly", kind: TtsProviderKind::Polly, default_base_url: "", default_model: "neural", default_voice: "Ivy", requires_api_key: true, status: TtsStatus::Partial, note: "SigV4-signed POST https://polly.{region}.amazonaws.com/v1/speech {Engine,OutputFormat:mp3,Text,VoiceId}. api_key = Access Key ID; extra.secret_access_key + extra.region required. Signature is self-graded (no AWS test vector in-repo); verify against a live account before relying on it.", alias_of: None },
];

/// Look up a registry def by id.
#[must_use]
pub fn find_tts_provider(id: &str) -> Option<&'static TtsProviderDef> {
    TTS_PROVIDER_DEFS.iter().find(|d| d.id == id)
}

fn merged_base_url(
    cfg: &TtsProviderConfig,
    def: Option<&'static TtsProviderDef>,
) -> Option<String> {
    cfg.base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| def.map(|d| d.default_base_url).filter(|s| !s.is_empty()))
        .map(str::to_owned)
}

#[test]
fn blank_aivis_url_keeps_its_own_endpoint() {
    let def = find_tts_provider("aivis-speech");
    let default = "http://localhost:10101/";
    for (base_url, expected) in [
        (None, default),
        (Some(""), default),
        (Some("  \t"), default),
        (Some(" https://example.org/ "), "https://example.org/"),
    ] {
        let cfg = TtsProviderConfig {
            base_url: base_url.map(str::to_owned),
            ..Default::default()
        };
        assert_eq!(merged_base_url(&cfg, def).as_deref(), Some(expected));
    }
}

#[test]
fn explicit_unsupported_kind_bypasses_unknown_id_lookup() {
    let cfg = TtsProviderConfig {
        id: "not-in-catalog".to_owned(),
        kind: Some(TtsProviderKind::Unsupported),
        ..Default::default()
    };
    match build_tts_client(cfg) {
        Err(SpeechError::UnsupportedProvider(msg)) => {
            assert!(msg.starts_with("not-in-catalog: "), "{msg}");
        }
        Err(other) => panic!("expected UnsupportedProvider, got {other:?}"),
        Ok(_) => panic!("expected UnsupportedProvider, got Ok"),
    }
}

fn merged_model(cfg: &TtsProviderConfig, def: Option<&'static TtsProviderDef>) -> Option<String> {
    cfg.model
        .clone()
        .or_else(|| def.map(|d| d.default_model.to_string()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn merged_voice(
    cfg: &TtsProviderConfig,
    def: Option<&'static TtsProviderDef>,
    call_voice: &str,
) -> String {
    let v = cfg
        .voice
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match v {
        Some(v) => v.to_string(),
        None if !call_voice.trim().is_empty() => call_voice.trim().to_string(),
        None => def.map(|d| d.default_voice).unwrap_or_default().to_string(),
    }
}

/// Build a boxed synthesizer for a provider configuration.
///
/// Resolution order for family: `cfg.kind` → catalog lookup of `cfg.id` → error.
/// Resolution order for `base_url`/`model`: explicit config → catalog default → family default.
///
/// # Errors
///
/// Returns `SpeechError::InvalidConfig` for unknown ids, missing required credentials or
/// missing base URLs, and `SpeechError::UnsupportedProvider` for catalog entries that are
/// registered but intentionally not ported or require a disabled build feature.
pub fn build_tts_client(cfg: TtsProviderConfig) -> Result<Arc<dyn SpeechSynthesizer>, SpeechError> {
    build_tts_client_with_voice(cfg, "")
}

/// As [`build_tts_client`], with a per-call default voice seed used when neither the config
/// nor the catalog provide one.
///
/// # Errors
///
/// See [`build_tts_client`].
pub fn build_tts_client_with_voice(
    cfg: TtsProviderConfig,
    call_voice: &str,
) -> Result<Arc<dyn SpeechSynthesizer>, SpeechError> {
    let def = find_tts_provider(&cfg.id);
    let kind = match cfg.kind {
        Some(k) => k,
        None => def.map(|d| d.kind).ok_or_else(|| {
            SpeechError::InvalidConfig(format!("unknown speech provider id: {}", cfg.id))
        })?,
    };

    let api_key = cfg
        .api_key
        .clone()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let base_url = merged_base_url(&cfg, def);
    let model = merged_model(&cfg, def);
    let voice = merged_voice(&cfg, def, call_voice);

    let requires_key = def.map(|d| d.requires_api_key).unwrap_or(false);
    if requires_key && api_key.is_none() {
        return Err(SpeechError::InvalidConfig(format!(
            "API key required for speech provider {}",
            cfg.id
        )));
    }

    match kind {
        TtsProviderKind::Noop => Ok(Arc::new(crate::client_noop::NoopSynthesizer::new(
            cfg.id.clone(),
        ))),
        TtsProviderKind::Unsupported => {
            let note = def.map(|d| d.note).unwrap_or("no port exists");
            Err(SpeechError::UnsupportedProvider(format!(
                "{}: {note}",
                cfg.id
            )))
        }
        #[cfg(feature = "kokoro")]
        TtsProviderKind::KokoroLocal => {
            let mut kcfg = crate::KokoroConfig::default();
            if !voice.is_empty() {
                kcfg.voice = voice;
            }
            Ok(Arc::new(crate::KokoroSynthesizer::with_config(kcfg)?))
        }
        #[cfg(not(feature = "kokoro"))]
        TtsProviderKind::KokoroLocal => Err(SpeechError::UnsupportedProvider(format!(
            "{}: Kokoro is not included in this build; enable the `kokoro` feature",
            cfg.id
        ))),
        TtsProviderKind::OpenAiCompatible => {
            let base = base_url.ok_or_else(|| {
                SpeechError::InvalidConfig(format!("base_url required for {}", cfg.id))
            })?;
            Ok(Arc::new(OpenAiSpeechClient {
                id: cfg.id.clone(),
                base_url: base,
                api_key,
                model: model.unwrap_or_else(|| "tts-1".into()),
                voice,
                extra: cfg.extra,
                http: http_client(120)?,
            }))
        }
        TtsProviderKind::ElevenLabsNative => Ok(Arc::new(ElevenLabsClient {
            id: cfg.id.clone(),
            base_url: base_url.unwrap_or_else(|| "https://api.elevenlabs.io/v1/".into()),
            api_key: api_key.unwrap_or_default(),
            model: model.unwrap_or_else(|| "eleven_multilingual_v2".into()),
            voice,
            extra: cfg.extra,
            http: http_client(120)?,
        })),
        TtsProviderKind::UnspeechProxy(backend) => Ok(Arc::new(UnspeechProxyClient {
            id: cfg.id.clone(),
            backend,
            base_url: base_url.unwrap_or_else(|| "https://unspeech.hyp3r.link/v1/".into()),
            api_key: api_key.unwrap_or_default(),
            model: model.unwrap_or_default(),
            voice,
            extra: cfg.extra,
            http: http_client(120)?,
        })),
        TtsProviderKind::VoicevoxFamily => Ok(Arc::new(VoicevoxClient {
            id: cfg.id.clone(),
            family_name: def.map(|d| d.name).unwrap_or("VOICEVOX").to_string(),
            base_url: base_url.unwrap_or_else(|| "http://localhost:50021/".into()),
            voice,
            extra: cfg.extra,
            http: http_client(120)?,
        })),
        TtsProviderKind::Player2 => Ok(Arc::new(Player2Client {
            id: cfg.id.clone(),
            base_url: base_url.unwrap_or_else(|| "http://localhost:4315/v1/".into()),
            voice,
            game_key: cfg
                .extra
                .get("game_key")
                .and_then(|v| v.as_str())
                .unwrap_or("airi")
                .to_string(),
            extra: cfg.extra,
            http: http_client(120)?,
        })),
        TtsProviderKind::Minimax => Ok(Arc::new(MinimaxClient {
            id: cfg.id.clone(),
            base_url: base_url.unwrap_or_else(|| "https://api.minimax.io".into()),
            api_key: api_key.unwrap_or_default(),
            model: model.unwrap_or_else(|| "speech-2.8-hd".into()),
            voice,
            extra: cfg.extra,
            http: http_client(120)?,
        })),
        TtsProviderKind::MimoAudio => Ok(Arc::new(MimoAudioClient {
            id: cfg.id.clone(),
            base_url: base_url.unwrap_or_else(|| "https://api.xiaomimimo.com/v1/".into()),
            api_key: api_key.unwrap_or_default(),
            model: model.unwrap_or_else(|| "mimo-v2.5-tts".into()),
            voice,
            extra: cfg.extra,
            http: http_client(120)?,
        })),
        TtsProviderKind::GeminiNative => Ok(Arc::new(GeminiTtsClient {
            id: cfg.id.clone(),
            base_url: base_url
                .unwrap_or_else(|| "https://generativelanguage.googleapis.com/v1beta/".into()),
            api_key: api_key.unwrap_or_default(),
            model: model.unwrap_or_else(|| "gemini-2.5-flash-preview-tts".into()),
            voice,
            extra: cfg.extra,
            http: http_client(120)?,
        })),
        TtsProviderKind::OpenRouterAudio => Ok(Arc::new(OpenRouterAudioClient {
            id: cfg.id.clone(),
            base_url: base_url.unwrap_or_else(|| "https://openrouter.ai/api/v1/".into()),
            api_key: api_key.unwrap_or_default(),
            model: model.unwrap_or_else(|| "openai/gpt-audio-mini".into()),
            voice,
            extra: cfg.extra,
            http: http_client(180)?,
        })),
        TtsProviderKind::Polly => {
            // Vue maps config.apiKey onto accessKeyId; secret + region are separate fields.
            let secret = cfg
                .extra
                .get("secret_access_key")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .ok_or_else(|| {
                    SpeechError::InvalidConfig(
                        "aws-polly-tts requires extra.secret_access_key (config.api_key is the Access Key ID)".into(),
                    )
                })?;
            let region = cfg
                .extra
                .get("region")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("us-east-1")
                .to_string();
            Ok(Arc::new(PollyClient {
                id: cfg.id.clone(),
                region,
                access_key_id: api_key.unwrap_or_default(),
                secret_access_key: secret,
                model: model.unwrap_or_else(|| "neural".into()),
                voice,
                http: http_client(120)?,
            }))
        }
    }
}

#[cfg(test)]
mod tdd_w002_tests {
    use super::*;
    use crate::client_unspeech::UnspeechBackend;
    use std::collections::HashSet;

    static RICH_DEF: TtsProviderDef = TtsProviderDef {
        id: "rich-test",
        name: "Rich Test",
        kind: TtsProviderKind::OpenAiCompatible,
        default_base_url: "https://def.example/v1/",
        default_model: "def-model",
        default_voice: "def-voice",
        requires_api_key: false,
        status: TtsStatus::Ported,
        note: "rich note",
        alias_of: None,
    };

    static EMPTY_DEF: TtsProviderDef = TtsProviderDef {
        id: "empty-test",
        name: "Empty Test",
        kind: TtsProviderKind::OpenAiCompatible,
        default_base_url: "",
        default_model: "",
        default_voice: "",
        requires_api_key: true,
        status: TtsStatus::Ported,
        note: "empty note",
        alias_of: None,
    };

    fn cfg_with(id: &str, kind: Option<TtsProviderKind>) -> TtsProviderConfig {
        TtsProviderConfig {
            id: id.to_owned(),
            kind,
            ..Default::default()
        }
    }

    fn invalid_msg(res: Result<Arc<dyn SpeechSynthesizer>, SpeechError>) -> String {
        match res {
            Err(SpeechError::InvalidConfig(m)) => m,
            Err(other) => panic!("expected InvalidConfig, got {other:?}"),
            Ok(_) => panic!("expected InvalidConfig, got Ok"),
        }
    }

    fn unsupported_msg(res: Result<Arc<dyn SpeechSynthesizer>, SpeechError>) -> String {
        match res {
            Err(SpeechError::UnsupportedProvider(m)) => m,
            Err(other) => panic!("expected UnsupportedProvider, got {other:?}"),
            Ok(_) => panic!("expected UnsupportedProvider, got Ok"),
        }
    }

    fn built_id(res: Result<Arc<dyn SpeechSynthesizer>, SpeechError>) -> String {
        match res {
            Ok(client) => client.id().to_owned(),
            Err(e) => panic!("expected built client, got {e:?}"),
        }
    }

    // ---- catalog / find_tts_provider ----

    #[test]
    fn catalog_has_26_unique_ids() {
        assert_eq!(TTS_PROVIDER_DEFS.len(), 26);
        let ids: HashSet<&str> = TTS_PROVIDER_DEFS.iter().map(|d| d.id).collect();
        assert_eq!(ids.len(), TTS_PROVIDER_DEFS.len());
    }

    #[test]
    fn catalog_entries_have_names_notes_and_models() {
        for d in TTS_PROVIDER_DEFS {
            assert!(!d.id.is_empty(), "empty id");
            assert!(!d.name.is_empty(), "empty name for {}", d.id);
            assert!(!d.default_model.is_empty(), "empty model for {}", d.id);
            assert!(!d.note.is_empty(), "empty note for {}", d.id);
        }
    }

    #[test]
    fn alias_targets_exist_in_catalog() {
        let mut alias_count = 0;
        for d in TTS_PROVIDER_DEFS {
            if let Some(target) = d.alias_of {
                alias_count += 1;
                assert!(
                    find_tts_provider(target).is_some(),
                    "{} aliases missing {target}",
                    d.id
                );
            }
        }
        assert!(
            alias_count >= 3,
            "expected several aliases, got {alias_count}"
        );
    }

    #[test]
    fn unsupported_status_matches_unsupported_kind() {
        for d in TTS_PROVIDER_DEFS {
            assert_eq!(
                d.status == TtsStatus::Unsupported,
                d.kind == TtsProviderKind::Unsupported,
                "status/kind mismatch for {}",
                d.id
            );
        }
    }

    #[test]
    fn find_returns_exact_def_fields_for_known_ids() {
        let openai = find_tts_provider("openai-audio-speech").expect("openai def");
        assert_eq!(openai.name, "OpenAI");
        assert_eq!(openai.kind, TtsProviderKind::OpenAiCompatible);
        assert_eq!(openai.default_base_url, "https://api.openai.com/v1/");
        assert_eq!(openai.default_model, "tts-1");
        assert_eq!(openai.default_voice, "alloy");
        assert!(openai.requires_api_key);
        assert_eq!(openai.status, TtsStatus::Ported);

        let noop = find_tts_provider("speech-noop").expect("noop def");
        assert_eq!(noop.kind, TtsProviderKind::Noop);
        assert!(!noop.requires_api_key);

        let polly = find_tts_provider("aws-polly-tts").expect("polly def");
        assert_eq!(polly.kind, TtsProviderKind::Polly);
        assert_eq!(polly.status, TtsStatus::Partial);
        assert!(polly.requires_api_key);
        assert_eq!(polly.default_voice, "Ivy");

        let byo = find_tts_provider("openai-compatible-audio-speech").expect("byo def");
        assert_eq!(byo.default_base_url, "");
        assert!(!byo.requires_api_key);
        assert_eq!(byo.alias_of, Some("openai-audio-speech"));

        let eleven = find_tts_provider("elevenlabs").expect("elevenlabs def");
        assert_eq!(eleven.kind, TtsProviderKind::ElevenLabsNative);
        assert_eq!(eleven.default_model, "eleven_multilingual_v2");

        let ms = find_tts_provider("microsoft-speech").expect("microsoft def");
        assert_eq!(
            ms.kind,
            TtsProviderKind::UnspeechProxy(UnspeechBackend::Microsoft)
        );
    }

    #[test]
    fn find_is_case_sensitive_and_does_not_trim() {
        assert!(find_tts_provider("OpenAI-Audio-Speech").is_none());
        assert!(find_tts_provider(" openai-audio-speech").is_none());
        assert!(find_tts_provider("openai-audio-speech ").is_none());
        assert!(find_tts_provider("").is_none());
        assert!(find_tts_provider("no-such-provider").is_none());
    }

    #[test]
    fn find_returns_reference_into_static_catalog() {
        let found: &'static TtsProviderDef = find_tts_provider("voicevox").expect("voicevox def");
        let expected = TTS_PROVIDER_DEFS
            .iter()
            .find(|d| d.id == "voicevox")
            .expect("catalog entry");
        assert_eq!(found.id, expected.id);
        assert_eq!(found.name, expected.name);
        assert_eq!(found.kind, expected.kind);
        assert_eq!(found.status, expected.status);
        assert_eq!(found.default_base_url, "http://localhost:50021/");
        assert_eq!(found.default_model, expected.default_model);
        assert_eq!(found.default_voice, expected.default_voice);
    }

    // ---- TtsProviderConfig basics ----

    #[test]
    fn default_config_is_empty() {
        let cfg = TtsProviderConfig::default();
        assert_eq!(cfg.id, "");
        assert_eq!(cfg.kind, None);
        assert_eq!(cfg.api_key, None);
        assert_eq!(cfg.base_url, None);
        assert_eq!(cfg.model, None);
        assert_eq!(cfg.voice, None);
        assert!(cfg.extra.is_empty());
    }

    #[test]
    fn cloned_config_is_independent() {
        let mut cfg = cfg_with("elevenlabs", None);
        cfg.api_key = Some("original".to_owned());
        let mut clone = cfg.clone();
        clone.api_key = Some("changed".to_owned());
        clone
            .extra
            .insert("region".to_owned(), serde_json::json!("eu-west-1"));
        assert_eq!(cfg.api_key.as_deref(), Some("original"));
        assert!(!cfg.extra.contains_key("region"));
        assert_eq!(clone.id, "elevenlabs");
    }

    // ---- serde: TtsProviderKind / UnspeechBackend / TtsStatus ----

    #[test]
    fn kind_serializes_to_kebab_case_and_round_trips() {
        let cases: &[(TtsProviderKind, &str)] = &[
            (TtsProviderKind::OpenAiCompatible, "open-ai-compatible"),
            (TtsProviderKind::ElevenLabsNative, "eleven-labs-native"),
            (TtsProviderKind::VoicevoxFamily, "voicevox-family"),
            (TtsProviderKind::Player2, "player2"),
            (TtsProviderKind::Minimax, "minimax"),
            (TtsProviderKind::MimoAudio, "mimo-audio"),
            (TtsProviderKind::GeminiNative, "gemini-native"),
            (TtsProviderKind::OpenRouterAudio, "open-router-audio"),
            (TtsProviderKind::Polly, "polly"),
            (TtsProviderKind::KokoroLocal, "kokoro-local"),
            (TtsProviderKind::Unsupported, "unsupported"),
            (TtsProviderKind::Noop, "noop"),
        ];
        for (kind, wire) in cases {
            let encoded = serde_json::to_string(kind).expect("serialize kind");
            assert_eq!(encoded, format!("\"{wire}\""));
            let decoded: TtsProviderKind =
                serde_json::from_str(&encoded).expect("deserialize kind");
            assert_eq!(decoded, *kind);
        }
    }

    #[test]
    fn unspeech_proxy_kind_round_trips_each_backend() {
        let cases: &[(UnspeechBackend, &str)] = &[
            (UnspeechBackend::Microsoft, "microsoft"),
            (UnspeechBackend::Deepgram, "deepgram"),
            (UnspeechBackend::Alibaba, "alibaba"),
            (UnspeechBackend::Volcengine, "volcengine"),
        ];
        for (backend, wire) in cases {
            let kind = TtsProviderKind::UnspeechProxy(*backend);
            let encoded = serde_json::to_string(&kind).expect("serialize unspeech kind");
            assert_eq!(encoded, format!("{{\"unspeech-proxy\":\"{wire}\"}}"));
            let decoded: TtsProviderKind =
                serde_json::from_str(&encoded).expect("deserialize unspeech kind");
            assert_eq!(decoded, kind);
            assert_eq!(backend.model_prefix(), *wire);
        }
    }

    #[test]
    fn kind_deserialize_rejects_unknown_and_non_kebab_names() {
        for bad in [
            "\"bogus\"",
            "\"OpenAiCompatible\"",
            "\"openai-compatible\"",
            "\"OPENAI-COMPATIBLE\"",
            "\"\"",
            "42",
            "{\"unspeech-proxy\":\"bogus\"}",
        ] {
            assert!(
                serde_json::from_str::<TtsProviderKind>(bad).is_err(),
                "expected rejection of {bad}"
            );
        }
    }

    #[test]
    fn status_variants_are_distinct() {
        let all = [
            TtsStatus::Ported,
            TtsStatus::Partial,
            TtsStatus::Unsupported,
        ];
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate() {
                assert_eq!(i == j, a == b);
            }
        }
    }

    // ---- merged_base_url ----

    #[test]
    fn merged_base_url_prefers_trimmed_explicit_value() {
        let cfg = TtsProviderConfig {
            base_url: Some("  https://example.org/v1/  ".to_owned()),
            ..Default::default()
        };
        assert_eq!(
            merged_base_url(&cfg, Some(&RICH_DEF)).as_deref(),
            Some("https://example.org/v1/")
        );
        // Explicit wins even without a def.
        assert_eq!(
            merged_base_url(&cfg, None).as_deref(),
            Some("https://example.org/v1/")
        );
    }

    #[test]
    fn merged_base_url_falls_back_to_nonempty_def_default() {
        for blank in [None, Some(String::new()), Some(" \t ".to_owned())] {
            let cfg = TtsProviderConfig {
                base_url: blank,
                ..Default::default()
            };
            assert_eq!(
                merged_base_url(&cfg, Some(&RICH_DEF)).as_deref(),
                Some("https://def.example/v1/")
            );
        }
    }

    #[test]
    fn merged_base_url_is_none_when_explicit_and_def_are_blank() {
        for (blank, def) in [
            (None, Some(&EMPTY_DEF)),
            (Some(String::new()), Some(&EMPTY_DEF)),
            (Some("  ".to_owned()), Some(&EMPTY_DEF)),
            (None, None),
            (Some(String::new()), None),
            (Some("  ".to_owned()), None),
        ] {
            let cfg = TtsProviderConfig {
                base_url: blank,
                ..Default::default()
            };
            assert_eq!(merged_base_url(&cfg, def), None);
        }
    }

    // ---- merged_model ----

    #[test]
    fn merged_model_prefers_trimmed_explicit_value() {
        let cfg = TtsProviderConfig {
            model: Some("  custom-model  ".to_owned()),
            ..Default::default()
        };
        assert_eq!(
            merged_model(&cfg, Some(&RICH_DEF)).as_deref(),
            Some("custom-model")
        );
        assert_eq!(merged_model(&cfg, None).as_deref(), Some("custom-model"));
    }

    #[test]
    fn merged_model_falls_back_to_def_default_when_unset() {
        let cfg = TtsProviderConfig::default();
        assert_eq!(
            merged_model(&cfg, Some(&RICH_DEF)).as_deref(),
            Some("def-model")
        );
        // Real catalog def.
        let eleven = find_tts_provider("elevenlabs");
        assert_eq!(
            merged_model(&cfg, eleven).as_deref(),
            Some("eleven_multilingual_v2")
        );
    }

    #[test]
    fn merged_model_blank_explicit_suppresses_def_default() {
        // Pins current behavior: an explicit blank model trims to empty and
        // filters out instead of falling through to the def default.
        for blank in ["", "   ", "\t"] {
            let cfg = TtsProviderConfig {
                model: Some(blank.to_owned()),
                ..Default::default()
            };
            assert_eq!(merged_model(&cfg, Some(&RICH_DEF)), None);
        }
    }

    #[test]
    fn merged_model_is_none_without_explicit_or_def_model() {
        let cfg = TtsProviderConfig::default();
        assert_eq!(merged_model(&cfg, None), None);
        assert_eq!(merged_model(&cfg, Some(&EMPTY_DEF)), None);
    }

    // ---- merged_voice ----

    #[test]
    fn merged_voice_prefers_config_voice() {
        let cfg = TtsProviderConfig {
            voice: Some("  cfg-voice  ".to_owned()),
            ..Default::default()
        };
        assert_eq!(
            merged_voice(&cfg, Some(&RICH_DEF), "call-voice"),
            "cfg-voice"
        );
        assert_eq!(merged_voice(&cfg, None, ""), "cfg-voice");
    }

    #[test]
    fn merged_voice_uses_call_voice_when_config_voice_blank() {
        for blank in [None, Some(String::new()), Some("   ".to_owned())] {
            let cfg = TtsProviderConfig {
                voice: blank,
                ..Default::default()
            };
            assert_eq!(
                merged_voice(&cfg, Some(&RICH_DEF), "  call-voice  "),
                "call-voice"
            );
            assert_eq!(merged_voice(&cfg, None, "call-voice"), "call-voice");
        }
    }

    #[test]
    fn merged_voice_falls_back_to_def_then_empty() {
        let cfg = TtsProviderConfig::default();
        assert_eq!(merged_voice(&cfg, Some(&RICH_DEF), "  "), "def-voice");
        assert_eq!(merged_voice(&cfg, Some(&EMPTY_DEF), ""), "");
        assert_eq!(merged_voice(&cfg, None, ""), "");
        assert_eq!(merged_voice(&cfg, None, "   "), "");
    }

    // ---- build_tts_client: kind resolution + credential/base validation ----

    #[test]
    fn unknown_id_without_kind_is_invalid_config() {
        let msg = invalid_msg(build_tts_client(cfg_with("no-such-id", None)));
        assert_eq!(msg, "unknown speech provider id: no-such-id");
    }

    #[test]
    fn empty_id_without_kind_is_invalid_config() {
        let msg = invalid_msg(build_tts_client(cfg_with("", None)));
        assert_eq!(msg, "unknown speech provider id: ");
    }

    #[test]
    fn required_api_key_missing_or_blank_is_rejected() {
        for key in [None, Some(String::new()), Some("   ".to_owned())] {
            let mut cfg = cfg_with("openai-audio-speech", None);
            cfg.api_key = key;
            let msg = invalid_msg(build_tts_client(cfg));
            assert_eq!(
                msg,
                "API key required for speech provider openai-audio-speech"
            );
        }
    }

    #[test]
    fn required_key_check_uses_catalog_def_even_with_explicit_kind() {
        // Explicit kind does not bypass the catalog-derived key requirement.
        let msg = invalid_msg(build_tts_client(cfg_with(
            "openai-audio-speech",
            Some(TtsProviderKind::OpenAiCompatible),
        )));
        assert!(
            msg.starts_with("API key required for speech provider"),
            "{msg}"
        );

        // Even an explicit Noop kind is gated by the def's requirement.
        let msg = invalid_msg(build_tts_client(cfg_with(
            "openai-audio-speech",
            Some(TtsProviderKind::Noop),
        )));
        assert!(
            msg.starts_with("API key required for speech provider"),
            "{msg}"
        );
    }

    #[test]
    fn provider_without_key_requirement_builds_without_key() {
        // voicevox (catalog) requires no key.
        assert_eq!(
            built_id(build_tts_client(cfg_with("voicevox", None))),
            "voicevox"
        );
        // airi-audio-server likewise, via its catalog default base URL.
        assert_eq!(
            built_id(build_tts_client(cfg_with("airi-audio-server", None))),
            "airi-audio-server"
        );
    }

    #[test]
    fn openai_compatible_without_any_base_url_is_rejected() {
        // Unknown id + explicit kind: no def, no base configured.
        let msg = invalid_msg(build_tts_client(cfg_with(
            "custom-openai",
            Some(TtsProviderKind::OpenAiCompatible),
        )));
        assert_eq!(msg, "base_url required for custom-openai");

        // Catalog BYO entry with an empty default base URL.
        let msg = invalid_msg(build_tts_client(cfg_with(
            "openai-compatible-audio-speech",
            None,
        )));
        assert_eq!(msg, "base_url required for openai-compatible-audio-speech");

        // A blank base_url does not rescue it.
        let mut cfg = cfg_with("custom-openai", Some(TtsProviderKind::OpenAiCompatible));
        cfg.base_url = Some("   ".to_owned());
        assert_eq!(
            invalid_msg(build_tts_client(cfg)),
            "base_url required for custom-openai"
        );
    }

    #[test]
    fn openai_compatible_with_base_url_builds() {
        let mut cfg = cfg_with("custom-openai", Some(TtsProviderKind::OpenAiCompatible));
        cfg.base_url = Some("  http://localhost:9999/v1/  ".to_owned());
        assert_eq!(built_id(build_tts_client(cfg)), "custom-openai");

        let mut cfg = cfg_with("openai-compatible-audio-speech", None);
        cfg.base_url = Some("http://127.0.0.1:1234/v1/".to_owned());
        assert_eq!(
            built_id(build_tts_client(cfg)),
            "openai-compatible-audio-speech"
        );
    }

    #[test]
    fn explicit_kind_with_unknown_id_bypasses_catalog_lookup() {
        // No def => no key requirement; family hardcoded fallbacks apply.
        let mut cfg = cfg_with("totally-custom", Some(TtsProviderKind::ElevenLabsNative));
        cfg.api_key = Some("  key-123  ".to_owned());
        assert_eq!(built_id(build_tts_client(cfg)), "totally-custom");

        let cfg = cfg_with("totally-custom", Some(TtsProviderKind::VoicevoxFamily));
        assert_eq!(built_id(build_tts_client(cfg)), "totally-custom");
    }

    // ---- build_tts_client: per-kind arms ----

    #[tokio::test]
    async fn noop_from_catalog_builds_and_emits_empty_wav() {
        use futures_util::StreamExt as _;
        let client = build_tts_client(cfg_with("speech-noop", None)).expect("noop builds");
        assert_eq!(client.id(), "speech-noop");
        let stream = client
            .synthesize("hello", "", &crate::types::SynthesizeOptions::default())
            .await
            .expect("noop synthesize");
        let chunks: Vec<_> = stream.collect().await;
        assert_eq!(chunks.len(), 1);
        let bytes = chunks
            .into_iter()
            .next()
            .expect("one chunk")
            .expect("chunk ok");
        assert_eq!(bytes.len(), 44, "empty WAV is header only");
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[8..12], b"WAVE");
    }

    #[test]
    fn noop_with_explicit_kind_and_unknown_id_builds() {
        assert_eq!(
            built_id(build_tts_client(cfg_with(
                "my-silence",
                Some(TtsProviderKind::Noop)
            ))),
            "my-silence"
        );
    }

    #[test]
    fn unsupported_from_catalog_includes_def_note() {
        let msg = unsupported_msg(build_tts_client(cfg_with("moss-nano-local", None)));
        assert!(msg.starts_with("moss-nano-local: "), "{msg}");
        assert!(msg.contains("In-process adapter"), "{msg}");
    }

    #[test]
    fn unsupported_with_unknown_id_uses_fallback_note() {
        let msg = unsupported_msg(build_tts_client(cfg_with(
            "ghost-provider",
            Some(TtsProviderKind::Unsupported),
        )));
        assert_eq!(msg, "ghost-provider: no port exists");
    }

    #[test]
    fn explicit_remote_family_fallbacks_build_with_unknown_id() {
        let kinds = [
            TtsProviderKind::ElevenLabsNative,
            TtsProviderKind::UnspeechProxy(UnspeechBackend::Microsoft),
            TtsProviderKind::UnspeechProxy(UnspeechBackend::Deepgram),
            TtsProviderKind::UnspeechProxy(UnspeechBackend::Alibaba),
            TtsProviderKind::UnspeechProxy(UnspeechBackend::Volcengine),
            TtsProviderKind::VoicevoxFamily,
            TtsProviderKind::Player2,
            TtsProviderKind::Minimax,
            TtsProviderKind::MimoAudio,
            TtsProviderKind::GeminiNative,
            TtsProviderKind::OpenRouterAudio,
        ];
        for kind in kinds {
            let mut cfg = cfg_with("custom-remote", Some(kind));
            cfg.api_key = Some("test-key".to_owned());
            assert_eq!(
                built_id(build_tts_client(cfg)),
                "custom-remote",
                "kind {kind:?}"
            );
        }
    }

    #[test]
    fn catalog_remote_providers_build_with_key() {
        for id in [
            "elevenlabs",
            "microsoft-speech",
            "deepgram-tts",
            "alibaba-cloud-model-studio",
            "volcengine",
            "minimax-speech",
            "mimo-audio-speech",
            "google-gemini-audio-speech",
            "openrouter-audio-speech",
            "comet-api-speech",
            "xai-audio-speech",
        ] {
            let mut cfg = cfg_with(id, None);
            cfg.api_key = Some("test-key".to_owned());
            assert_eq!(built_id(build_tts_client(cfg)), id, "id {id}");
        }
    }

    #[test]
    fn player2_game_key_extra_variants_build() {
        // String game_key.
        let mut cfg = cfg_with("player2-speech", None);
        cfg.extra
            .insert("game_key".to_owned(), serde_json::json!("my-game"));
        assert_eq!(built_id(build_tts_client(cfg)), "player2-speech");

        // Missing game_key (defaults internally).
        assert_eq!(
            built_id(build_tts_client(cfg_with("player2-speech", None))),
            "player2-speech"
        );

        // Non-string game_key falls back internally.
        let mut cfg = cfg_with("player2-speech", None);
        cfg.extra
            .insert("game_key".to_owned(), serde_json::json!(42));
        assert_eq!(built_id(build_tts_client(cfg)), "player2-speech");
    }

    fn assert_kokoro_factory(id: &str, result: Result<Arc<dyn SpeechSynthesizer>, SpeechError>) {
        #[cfg(feature = "kokoro")]
        match result {
            Ok(client) => assert_eq!(client.id(), id),
            Err(SpeechError::Provider(message)) => assert!(
                message.starts_with("kokoro model not found at ")
                    && message.ends_with(" and auto-download disabled"),
                "{id}: {message}"
            ),
            Err(other) => panic!("{id}: expected Kokoro or a missing model, got {other:?}"),
        }
        #[cfg(not(feature = "kokoro"))]
        assert_eq!(
            unsupported_msg(result),
            format!("{id}: Kokoro is not included in this build; enable the `kokoro` feature")
        );
    }

    #[cfg(feature = "kokoro")]
    #[test]
    fn kokoro_local_builds_or_reports_missing_model() {
        let cfg = cfg_with("kokoro-local", None);
        assert_kokoro_factory("kokoro-local", build_tts_client_with_voice(cfg, "af_heart"));
    }

    #[cfg(not(feature = "kokoro"))]
    #[test]
    fn disabled_kokoro_preserves_selection_and_reports_required_feature() {
        let def = find_tts_provider("kokoro-local").expect("Kokoro remains selectable");
        assert_eq!(def.kind, TtsProviderKind::KokoroLocal);
        assert_eq!(def.default_voice, "af_heart");
        assert_eq!(def.default_model, "kokoro");

        for cfg in [
            cfg_with("kokoro-local", None),
            cfg_with("custom-local-voice", Some(TtsProviderKind::KokoroLocal)),
        ] {
            let id = cfg.id.clone();
            assert_kokoro_factory(&id, build_tts_client_with_voice(cfg, "af_heart"));
        }
    }

    #[test]
    fn build_tts_client_with_voice_accepts_call_voice_seed() {
        let mut cfg = cfg_with("openai-audio-speech", None);
        cfg.api_key = Some("test-key".to_owned());
        assert_eq!(
            built_id(build_tts_client_with_voice(cfg.clone(), "  alloy  ")),
            "openai-audio-speech"
        );
        assert_eq!(
            built_id(build_tts_client_with_voice(cfg, "")),
            "openai-audio-speech"
        );
    }

    // ---- build_tts_client: Polly arm ----

    fn polly_catalog_cfg() -> TtsProviderConfig {
        let mut cfg = cfg_with("aws-polly-tts", None);
        cfg.api_key = Some("AKIDEXAMPLE".to_owned());
        cfg
    }

    #[test]
    fn polly_requires_secret_access_key() {
        // Missing secret.
        let msg = invalid_msg(build_tts_client(polly_catalog_cfg()));
        assert!(msg.contains("extra.secret_access_key"), "{msg}");

        // Blank secret.
        let mut cfg = polly_catalog_cfg();
        cfg.extra
            .insert("secret_access_key".to_owned(), serde_json::json!("   "));
        assert!(invalid_msg(build_tts_client(cfg)).contains("extra.secret_access_key"));

        // Non-string secret.
        let mut cfg = polly_catalog_cfg();
        cfg.extra
            .insert("secret_access_key".to_owned(), serde_json::json!(123));
        assert!(invalid_msg(build_tts_client(cfg)).contains("extra.secret_access_key"));
    }

    #[test]
    fn polly_with_secret_builds_with_region_variants() {
        // No region (defaults internally).
        let mut cfg = polly_catalog_cfg();
        cfg.extra
            .insert("secret_access_key".to_owned(), serde_json::json!("s3cr3t"));
        assert_eq!(built_id(build_tts_client(cfg)), "aws-polly-tts");

        // Blank region (defaults internally).
        let mut cfg = polly_catalog_cfg();
        cfg.extra
            .insert("secret_access_key".to_owned(), serde_json::json!("s3cr3t"));
        cfg.extra
            .insert("region".to_owned(), serde_json::json!("  "));
        assert_eq!(built_id(build_tts_client(cfg)), "aws-polly-tts");

        // Explicit padded region; non-string region also defaults.
        let mut cfg = polly_catalog_cfg();
        cfg.extra.insert(
            "secret_access_key".to_owned(),
            serde_json::json!("  s3cr3t  "),
        );
        cfg.extra
            .insert("region".to_owned(), serde_json::json!(" eu-west-1 "));
        assert_eq!(built_id(build_tts_client(cfg)), "aws-polly-tts");

        let mut cfg = polly_catalog_cfg();
        cfg.extra
            .insert("secret_access_key".to_owned(), serde_json::json!("s3cr3t"));
        cfg.extra.insert("region".to_owned(), serde_json::json!(7));
        assert_eq!(built_id(build_tts_client(cfg)), "aws-polly-tts");
    }

    #[test]
    fn polly_catalog_key_requirement_precedes_secret_check() {
        // No api_key at all: the API-key error wins over the secret error.
        let mut cfg = cfg_with("aws-polly-tts", None);
        cfg.extra
            .insert("secret_access_key".to_owned(), serde_json::json!("s3cr3t"));
        let msg = invalid_msg(build_tts_client(cfg));
        assert_eq!(msg, "API key required for speech provider aws-polly-tts");
    }

    #[test]
    fn polly_explicit_kind_unknown_id_needs_secret_but_not_key() {
        let mut cfg = cfg_with("my-polly", Some(TtsProviderKind::Polly));
        // No def => no api_key requirement; secret still demanded.
        assert!(invalid_msg(build_tts_client(cfg.clone())).contains("extra.secret_access_key"));
        cfg.extra
            .insert("secret_access_key".to_owned(), serde_json::json!("s3cr3t"));
        assert_eq!(built_id(build_tts_client(cfg)), "my-polly");
    }

    // ---- whole-catalog sweep ----

    #[test]
    fn every_catalog_entry_builds_or_reports_unsupported() {
        for def in TTS_PROVIDER_DEFS {
            let mut extra = serde_json::Map::new();
            extra.insert(
                "secret_access_key".to_owned(),
                serde_json::json!("test-secret"),
            );
            extra.insert("region".to_owned(), serde_json::json!("us-east-1"));
            let cfg = TtsProviderConfig {
                id: def.id.to_owned(),
                kind: None,
                api_key: Some("test-key".to_owned()),
                base_url: Some("http://127.0.0.1:9/v1/".to_owned()),
                model: None,
                voice: None,
                extra,
            };
            let res = build_tts_client(cfg);
            match def.kind {
                TtsProviderKind::Unsupported => {
                    let msg = unsupported_msg(res);
                    assert_eq!(msg, format!("{}: {}", def.id, def.note));
                }
                TtsProviderKind::KokoroLocal => assert_kokoro_factory(def.id, res),
                _ => {
                    let client = res.unwrap_or_else(|e| {
                        panic!("{}: expected Ok, got {e:?}", def.id);
                    });
                    assert_eq!(client.id(), def.id);
                }
            }
        }
    }
}
