// SPDX-License-Identifier: MIT

//! Catalog and client selection for OpenAI-compatible and local speech providers.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::client_common::{http_client, local_http_client};
use crate::client_openai::OpenAiSpeechClient;
use crate::client_openrouter::OpenRouterAudioClient;
use crate::client_player2::Player2Client;
use crate::client_voicevox::VoicevoxClient;
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;

/// Provider family / wire-shape selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TtsProviderKind {
    /// `POST {base}/audio/speech`, `Authorization: Bearer` — the xsai `generateSpeech` shape.
    OpenAiCompatible,
    /// VOICEVOX-family two-step `audio_query` → `synthesis` (VOICEVOX, AivisSpeech).
    VoicevoxFamily,
    /// Player2 local endpoint (`POST {base}/tts/speak`, JSON `{data: base64}` response).
    Player2,
    /// OpenRouter `chat/completions` streaming audio deltas (PCM16, wrapped to WAV).
    OpenRouterAudio,
    /// In-process Kokoro-82M ONNX inference (P9 lane 3). No network at inference time.
    KokoroLocal,
    /// Local catalog entry without a standalone synthesizer.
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
    /// Bearer credential for OpenAI-compatible speech or chat audio.
    pub api_key: Option<String>,
    /// Base URL override. Falls back to the registry default for `id`.
    pub base_url: Option<String>,
    /// Model override. Falls back to the config/request, then the registry default.
    pub model: Option<String>,
    /// Voice override. Falls back to the per-call voice argument.
    pub voice: Option<String>,
    /// Provider-specific options such as voice settings or instructions.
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

/// OpenAI-compatible services, local engines, composition and the off selection.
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
    TtsProviderDef { id: "voicevox", name: "VOICEVOX", kind: TtsProviderKind::VoicevoxFamily, default_base_url: "http://localhost:50021/", default_model: "default", default_voice: "", requires_api_key: false, status: TtsStatus::Ported, note: "Two-step audio_query → synthesis; speed/pitch/intonation/volume mapped to *Scale fields.", alias_of: None },
    TtsProviderDef { id: "aivis-speech", name: "AivisSpeech", kind: TtsProviderKind::VoicevoxFamily, default_base_url: "http://localhost:10101/", default_model: "default", default_voice: "", requires_api_key: false, status: TtsStatus::Ported, note: "Identical VOICEVOX-family contract on port 10101.", alias_of: Some("voicevox") },
    TtsProviderDef { id: "player2-speech", name: "Player2 Speech", kind: TtsProviderKind::Player2, default_base_url: "http://localhost:4315/v1/", default_model: "player2-tts", default_voice: "", requires_api_key: false, status: TtsStatus::Ported, note: "Vue uses @xsai-ext createPlayer2: POST {base}/tts/speak, body {audio_format?, play_in_app:false, speed?, text, voice_ids:[voice]}, response JSON {data: base64}. game_key header defaults to 'airi'.", alias_of: None },
    TtsProviderDef { id: "openrouter-audio-speech", name: "OpenRouter", kind: TtsProviderKind::OpenRouterAudio, default_base_url: "https://openrouter.ai/api/v1/", default_model: "openai/gpt-audio-mini", default_voice: "alloy", requires_api_key: true, status: TtsStatus::Ported, note: "chat/completions modalities [text,audio] stream:true; SSE delta.audio.data base64 PCM16 24 kHz wrapped to WAV (mirrors the Vue wrapper).", alias_of: None },
];

// Match the speech families reserved by anima-core's provider policy. A caller
// can supply a qualified account id directly, without going through the store.
fn is_retired_speech_id(id: &str) -> bool {
    let family = id.split_once(':').map_or(id, |(family, _)| family).trim();
    [
        "elevenlabs",
        "elevenlabs-native",
        "microsoft-speech",
        "azure-speech",
        "deepgram-tts",
        "alibaba-cloud-model-studio",
        "volcengine",
        "minimax-speech",
        "mimo-audio-speech",
        "google-gemini-audio-speech",
        "aws-polly-tts",
    ]
    .iter()
    .any(|retired| family.eq_ignore_ascii_case(retired))
}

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
/// Explicit kinds allow custom endpoints, but cannot repurpose retired account ids.
/// Local engine protocols require a loopback host and never follow redirects.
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
    let kind = match (cfg.kind, def) {
        (Some(kind), _) if def.is_some() || !is_retired_speech_id(&cfg.id) => kind,
        (None, Some(def)) => def.kind,
        _ => {
            return Err(SpeechError::InvalidConfig(format!(
                "unknown speech provider id: {}",
                cfg.id
            )));
        }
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
        TtsProviderKind::VoicevoxFamily => {
            let base_url = base_url.unwrap_or_else(|| "http://localhost:50021/".into());
            Ok(Arc::new(VoicevoxClient {
                id: cfg.id,
                family_name: def.map(|d| d.name).unwrap_or("VOICEVOX").to_string(),
                http: local_http_client(&base_url)?,
                base_url,
                voice,
                extra: cfg.extra,
            }))
        }
        TtsProviderKind::Player2 => {
            let base_url = base_url.unwrap_or_else(|| "http://localhost:4315/v1/".into());
            Ok(Arc::new(Player2Client {
                id: cfg.id,
                http: local_http_client(&base_url)?,
                base_url,
                voice,
                game_key: cfg
                    .extra
                    .get("game_key")
                    .and_then(|v| v.as_str())
                    .unwrap_or("airi")
                    .to_string(),
                extra: cfg.extra,
            }))
        }
        TtsProviderKind::OpenRouterAudio => Ok(Arc::new(OpenRouterAudioClient {
            id: cfg.id.clone(),
            base_url: base_url.unwrap_or_else(|| "https://openrouter.ai/api/v1/".into()),
            api_key: api_key.unwrap_or_default(),
            model: model.unwrap_or_else(|| "openai/gpt-audio-mini".into()),
            voice,
            extra: cfg.extra,
            http: http_client(180)?,
        })),
    }
}

#[cfg(test)]
mod tdd_w002_tests {
    use super::*;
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

    async fn collect_audio(stream: crate::types::AudioStream) -> Vec<u8> {
        use futures_util::StreamExt as _;
        let mut stream = stream;
        let mut audio = Vec::new();
        while let Some(chunk) = stream.next().await {
            audio.extend_from_slice(&chunk.expect("audio chunk"));
        }
        audio
    }

    // ---- catalog / find_tts_provider ----

    #[test]
    fn catalog_has_unique_ids() {
        assert_eq!(TTS_PROVIDER_DEFS.len(), 17);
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
            if matches!(
                d.kind,
                TtsProviderKind::Noop
                    | TtsProviderKind::KokoroLocal
                    | TtsProviderKind::Unsupported
                    | TtsProviderKind::VoicevoxFamily
                    | TtsProviderKind::Player2
            ) {
                assert!(
                    !d.requires_api_key,
                    "local provider {} must not require a key",
                    d.id
                );
            }
            if d.kind == TtsProviderKind::OpenRouterAudio {
                assert!(
                    d.requires_api_key,
                    "chat audio provider {} requires a key",
                    d.id
                );
            }
            if d.status == TtsStatus::Ported
                && !matches!(d.kind, TtsProviderKind::Noop | TtsProviderKind::KokoroLocal)
                && d.id != "openai-compatible-audio-speech"
            {
                assert!(
                    !d.default_base_url.is_empty(),
                    "missing default base URL for {}",
                    d.id
                );
            }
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

        let byo = find_tts_provider("openai-compatible-audio-speech").expect("byo def");
        assert_eq!(byo.default_base_url, "");
        assert!(!byo.requires_api_key);
        assert_eq!(byo.alias_of, Some("openai-audio-speech"));

        let audio = find_tts_provider("openrouter-audio-speech").expect("chat audio def");
        assert_eq!(audio.kind, TtsProviderKind::OpenRouterAudio);
        assert_eq!(audio.default_model, "openai/gpt-audio-mini");
        assert!(audio.requires_api_key);

        // The requirement metadata must drive the factory's actual validation.
        assert_eq!(
            invalid_msg(build_tts_client(cfg_with("openai-audio-speech", None))),
            "API key required for speech provider openai-audio-speech"
        );
        assert_eq!(
            invalid_msg(build_tts_client(cfg_with(
                "openai-compatible-audio-speech",
                None,
            ))),
            "base_url required for openai-compatible-audio-speech"
        );
        assert_eq!(
            built_id(build_tts_client(cfg_with("speech-noop", None))),
            "speech-noop"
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

    #[tokio::test]
    async fn find_returns_reference_into_static_catalog() {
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

        // A blank base URL resolves to the voicevox catalog endpoint, and the
        // resolved URL reaches the wire on a real client.
        let cfg = cfg_with("voicevox", None);
        assert_eq!(
            merged_base_url(&cfg, Some(found)).as_deref(),
            Some("http://localhost:50021/")
        );
        let server = crate::test_http::MockHttpServer::start([
            crate::test_http::MockResponse::json(200, r#"{"kana":"テスト"}"#),
            crate::test_http::MockResponse::bytes(200, "audio/wav", []),
        ])
        .await;
        let mut cfg = cfg_with("voicevox", None);
        cfg.base_url = Some(server.base_url());
        let client = build_tts_client(cfg).expect("voicevox builds");
        let _ = client
            .synthesize("hello", "1", &crate::types::SynthesizeOptions::default())
            .await
            .expect("voicevox synthesize");
        let requests = server.requests();
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].path, "/audio_query?speaker=1&text=hello");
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
        assert_eq!(
            invalid_msg(build_tts_client(cfg)),
            "unknown speech provider id: "
        );
    }

    #[test]
    fn cloned_config_is_independent() {
        use crate::test_http::{MockHttpServer, MockResponse};
        use crate::types::SynthesizeOptions;
        use futures_util::StreamExt as _;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let original =
                MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1, 2])]).await;
            let edited =
                MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![3, 4])]).await;
            let mut cfg = cfg_with("openai-audio-speech", None);
            cfg.api_key = Some("original".to_owned());
            cfg.base_url = Some(original.base_url());
            cfg.model = Some("tts-1".to_owned());
            let active = build_tts_client(cfg.clone()).unwrap();

            let mut clone = cfg.clone();
            clone.api_key = Some("changed".to_owned());
            clone.base_url = Some(edited.base_url());
            clone.model = Some("tts-1-hd".to_owned());
            clone
                .extra
                .insert("region".to_owned(), serde_json::json!("eu-west-1"));
            assert_eq!(cfg.api_key.as_deref(), Some("original"));
            assert!(!cfg.extra.contains_key("region"));
            assert_eq!(clone.id, "openai-audio-speech");
            assert_eq!(clone.api_key.as_deref(), Some("changed"));
            assert_eq!(clone.extra["region"], "eu-west-1");
            let updated = build_tts_client(clone).unwrap();

            for (client, server, auth, model, expected) in [
                (active, original, "Bearer original", "tts-1", [1, 2]),
                (updated, edited, "Bearer changed", "tts-1-hd", [3, 4]),
            ] {
                let mut stream = client
                    .synthesize("hello", "alloy", &SynthesizeOptions::default())
                    .await
                    .unwrap();
                let mut audio = Vec::new();
                while let Some(chunk) = stream.next().await {
                    audio.extend_from_slice(&chunk.unwrap());
                }
                assert_eq!(audio, expected);
                let requests = server.requests();
                assert_eq!(requests.len(), 1);
                assert_eq!(requests[0].method, "POST");
                assert_eq!(requests[0].path, "/audio/speech");
                assert_eq!(requests[0].header("Authorization"), Some(auth));
                assert_eq!(requests[0].body_json()["model"], model);
            }
        });
    }

    // ---- serde: TtsProviderKind / TtsStatus ----

    #[test]
    fn kind_serializes_to_kebab_case_and_round_trips() {
        let cases: &[(TtsProviderKind, &str)] = &[
            (TtsProviderKind::OpenAiCompatible, "open-ai-compatible"),
            (TtsProviderKind::VoicevoxFamily, "voicevox-family"),
            (TtsProviderKind::Player2, "player2"),
            (TtsProviderKind::OpenRouterAudio, "open-router-audio"),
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
    fn kind_deserialize_rejects_unknown_and_non_kebab_names() {
        for bad in [
            "\"bogus\"",
            "\"OpenAiCompatible\"",
            "\"openai-compatible\"",
            "\"OPENAI-COMPATIBLE\"",
            "\"\"",
            "42",
            "{\"unspeech-proxy\":\"bogus\"}",
            "{\"unspeech-proxy\":\"microsoft\"}",
            "\"eleven-labs-native\"",
            "\"minimax\"",
            "\"mimo-audio\"",
            "\"gemini-native\"",
            "\"polly\"",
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
        // Each status maps to distinct factory availability.
        assert_eq!(
            built_id(build_tts_client(cfg_with("speech-noop", None))),
            "speech-noop"
        );
        assert_kokoro_factory(
            "kokoro-local",
            build_tts_client(cfg_with("kokoro-local", None)),
        );
        let unsupported = unsupported_msg(build_tts_client(cfg_with("moss-nano-local", None)));
        assert!(
            unsupported.starts_with("moss-nano-local: "),
            "{unsupported}"
        );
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
        let openai = find_tts_provider("openai-audio-speech");
        assert_eq!(merged_model(&cfg, openai).as_deref(), Some("tts-1"));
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
        use crate::test_http::{MockHttpServer, MockResponse};
        use crate::types::SynthesizeOptions;
        use crate::wav::wav_from_pcm16;
        use futures_util::StreamExt as _;

        async fn synthesize(id: &str, base: String, text: &str, voice: &str) -> Vec<u8> {
            let mut cfg = cfg_with(id, None);
            cfg.base_url = Some(base);
            let client = build_tts_client(cfg).unwrap();
            let mut stream = client
                .synthesize(text, voice, &SynthesizeOptions::default())
                .await
                .unwrap();
            let mut audio = Vec::new();
            while let Some(chunk) = stream.next().await {
                audio.extend_from_slice(&chunk.unwrap());
            }
            audio
        }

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

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let vox_audio = wav_from_pcm16(&[0, 128, 255, 127], 24_000, 1);
            let vox = MockHttpServer::start([
                MockResponse::json(200, r#"{"kana":"テスト","outputSamplingRate":24000}"#),
                MockResponse::bytes(200, "audio/wav", vox_audio.as_slice()),
            ])
            .await;
            let airi_audio = wav_from_pcm16(&[42, 0, 0, 255], 16_000, 1);
            let airi = MockHttpServer::start([MockResponse::bytes(
                200,
                "audio/wav",
                airi_audio.as_slice(),
            )])
            .await;

            assert_eq!(
                synthesize("voicevox", vox.base_url(), "test & go", "42").await,
                vox_audio
            );
            assert_eq!(
                synthesize("airi-audio-server", airi.url("v1/"), "AIRI speaks", "nova").await,
                airi_audio
            );

            let vox_requests = vox.requests();
            let airi_requests = airi.requests();
            assert_eq!(vox_requests.len(), 2);
            assert_eq!(airi_requests.len(), 1);
            for request in vox_requests.iter().chain(&airi_requests) {
                assert_eq!(request.method, "POST");
                assert_eq!(request.header("Authorization"), None);
            }
            assert_eq!(
                vox_requests[0].path,
                "/audio_query?speaker=42&text=test%20%26%20go"
            );
            assert_eq!(vox_requests[1].path, "/synthesis?speaker=42");
            let query = vox_requests[1].body_json();
            assert_eq!(query["kana"], "テスト");
            assert_eq!(query["outputSamplingRate"], 24_000);

            assert_eq!(airi_requests[0].path, "/v1/audio/speech");
            let body = airi_requests[0].body_json();
            assert_eq!(body["model"], "omnivoice-tts");
            assert_eq!(body["input"], "AIRI speaks");
            assert_eq!(body["voice"], "nova");
        });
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

    #[tokio::test]
    async fn openai_compatible_with_base_url_builds() {
        use crate::test_http::{MockHttpServer, MockResponse};
        use crate::types::SynthesizeOptions;
        use futures_util::StreamExt as _;
        let mut cfg = cfg_with("custom-openai", Some(TtsProviderKind::OpenAiCompatible));
        cfg.base_url = Some("  http://localhost:9999/v1/  ".to_owned());
        assert_eq!(built_id(build_tts_client(cfg)), "custom-openai");

        let mut cfg = cfg_with("openai-compatible-audio-speech", None);
        cfg.base_url = Some("http://127.0.0.1:1234/v1/".to_owned());
        assert_eq!(
            built_id(build_tts_client(cfg)),
            "openai-compatible-audio-speech"
        );

        let custom = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", [1, 2])]).await;
        let byo = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", [3, 4])]).await;
        let mut explicit = cfg_with("custom-openai", Some(TtsProviderKind::OpenAiCompatible));
        let localhost = custom.url("v1/").replace("127.0.0.1", "localhost");
        explicit.base_url = Some(format!("  {localhost}  "));
        let mut catalog = cfg_with("openai-compatible-audio-speech", None);
        catalog.base_url = Some(byo.url("v1/"));

        for (cfg, server, text, expected, voice) in [
            (explicit, &custom, "Custom speech", [1, 2], None),
            (catalog, &byo, "Catalog speech", [3, 4], Some("alloy")),
        ] {
            let client = build_tts_client(cfg).unwrap();
            let mut stream = client
                .synthesize(text, "", &SynthesizeOptions::default())
                .await
                .unwrap();
            let mut audio = Vec::new();
            while let Some(chunk) = stream.next().await {
                audio.extend_from_slice(&chunk.unwrap());
            }
            assert_eq!(audio, expected);

            let requests = server.requests();
            assert_eq!(requests.len(), 1);
            let request = &requests[0];
            assert_eq!(request.method, "POST");
            assert_eq!(request.path, "/v1/audio/speech");
            assert_eq!(request.header("Authorization"), None);
            let body = request.body_json();
            assert_eq!(body["input"], text);
            assert_eq!(body["model"], "tts-1");
            match voice {
                Some(name) => assert_eq!(body["voice"], name),
                None => assert!(body.get("voice").is_none()),
            }
        }
    }

    #[tokio::test]
    async fn explicit_kind_with_unknown_id_bypasses_catalog_lookup() {
        use crate::test_http::{MockHttpServer, MockResponse};
        use crate::types::SynthesizeOptions;
        use crate::wav::wav_from_pcm16;
        use futures_util::StreamExt as _;

        let wav = wav_from_pcm16(&[12, 0, 33, 255], 24_000, 1);
        let server = MockHttpServer::start([
            MockResponse::json(200, r#"{"kana":"カスタム"}"#),
            MockResponse::bytes(200, "audio/wav", wav.as_slice()),
        ])
        .await;
        let mut cfg = cfg_with("totally-custom", None);
        cfg.base_url = Some(server.base_url());
        assert!(matches!(
            build_tts_client(cfg.clone()),
            Err(SpeechError::InvalidConfig(_))
        ));
        cfg.kind = Some(TtsProviderKind::VoicevoxFamily);
        let client = build_tts_client(cfg).unwrap();
        assert_eq!(client.id(), "totally-custom");

        let mut stream = client
            .synthesize("A + B?", "37", &SynthesizeOptions::default())
            .await
            .unwrap();
        let mut audio = Vec::new();
        while let Some(chunk) = stream.next().await {
            audio.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(audio, wav);

        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        for request in &requests {
            assert_eq!(request.method, "POST");
            assert_eq!(request.header("Authorization"), None);
        }
        assert_eq!(
            requests[0].path,
            "/audio_query?speaker=37&text=A%20%2B%20B%3F"
        );
        assert_eq!(requests[1].path, "/synthesis?speaker=37");
        assert_eq!(requests[1].body_json()["kana"], "カスタム");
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

    #[tokio::test]
    async fn noop_with_explicit_kind_and_unknown_id_builds() {
        let client = build_tts_client(cfg_with("my-silence", Some(TtsProviderKind::Noop)))
            .expect("explicit noop kind builds");
        assert_eq!(client.id(), "my-silence");
        let audio = collect_audio(
            client
                .synthesize("hello", "", &crate::types::SynthesizeOptions::default())
                .await
                .expect("noop synthesize"),
        )
        .await;
        assert_eq!(audio.len(), 44, "empty WAV is header only");
        assert_eq!(&audio[0..4], b"RIFF");
        assert_eq!(&audio[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes(audio[40..44].try_into().unwrap()), 0);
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

    #[tokio::test]
    async fn explicit_remote_family_fallbacks_build_with_unknown_id() {
        use crate::test_http::{MockHttpServer, MockResponse};
        use crate::types::SynthesizeOptions;
        use crate::wav::wav_from_pcm16;

        let wav = wav_from_pcm16(&[1, 0, 255, 127], 24_000, 1);

        // VoicevoxFamily: audio_query then synthesis.
        let vox = MockHttpServer::start([
            MockResponse::json(200, r#"{"kana":"テスト"}"#),
            MockResponse::bytes(200, "audio/wav", wav.as_slice()),
        ])
        .await;
        let mut cfg = cfg_with("custom-remote", Some(TtsProviderKind::VoicevoxFamily));
        cfg.base_url = Some(vox.base_url());
        let client = build_tts_client(cfg).expect("voicevox family builds");
        assert_eq!(client.id(), "custom-remote");
        assert_eq!(
            collect_audio(
                client
                    .synthesize("hello", "37", &SynthesizeOptions::default())
                    .await
                    .expect("voicevox synthesize"),
            )
            .await,
            wav
        );
        let requests = vox.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].path, "/audio_query?speaker=37&text=hello");
        assert_eq!(requests[1].path, "/synthesis?speaker=37");
        assert_eq!(requests[1].body_json()["kana"], "テスト");

        // Player2: /tts/speak JSON base64 response.
        let p2 = MockHttpServer::start([MockResponse::json(200, r#"{"data":"AQID"}"#)]).await;
        let mut cfg = cfg_with("custom-remote", Some(TtsProviderKind::Player2));
        cfg.base_url = Some(p2.base_url());
        cfg.api_key = Some("test-key".to_owned());
        let client = build_tts_client(cfg).expect("player2 builds");
        assert_eq!(client.id(), "custom-remote");
        assert_eq!(
            collect_audio(
                client
                    .synthesize("hello", "voice", &SynthesizeOptions::default())
                    .await
                    .expect("player2 synthesize"),
            )
            .await,
            [1, 2, 3]
        );
        let requests = p2.requests();
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].path, "/tts/speak");
        assert_eq!(requests[0].body_json()["text"], "hello");

        // OpenRouterAudio: chat completions SSE audio delta wrapped to WAV.
        let or = MockHttpServer::start([MockResponse::sse(concat!(
            r#"data: {"choices":[{"delta":{"audio":{"data":"AQIDBA=="}}}]}"#,
            "\n\ndata: [DONE]\n\n"
        ))])
        .await;
        let mut cfg = cfg_with("custom-remote", Some(TtsProviderKind::OpenRouterAudio));
        cfg.base_url = Some(or.base_url());
        cfg.api_key = Some("test-key".to_owned());
        let client = build_tts_client(cfg).expect("openrouter builds");
        assert_eq!(client.id(), "custom-remote");
        let audio = collect_audio(
            client
                .synthesize("hello", "", &SynthesizeOptions::default())
                .await
                .expect("openrouter synthesize"),
        )
        .await;
        assert_eq!(&audio[..4], b"RIFF");
        assert_eq!(&audio[8..12], b"WAVE");
        assert_eq!(&audio[44..], &[1, 2, 3, 4]);
        let requests = or.requests();
        assert_eq!(requests[0].path, "/chat/completions");
        let body = requests[0].body_json();
        assert_eq!(body["stream"], true);
        assert_eq!(body["modalities"][0], "text");
    }

    #[test]
    fn catalog_remote_providers_build_with_key() {
        use crate::test_http::{CapturedRequest, MockHttpServer, MockResponse};
        use crate::types::SynthesizeOptions;
        use futures_util::StreamExt as _;
        use serde_json::json;

        async fn synthesize(
            id: &str,
            input: &str,
            response: MockResponse,
        ) -> (CapturedRequest, Vec<u8>) {
            let server = MockHttpServer::start([response]).await;
            let mut cfg = cfg_with(id, None);
            cfg.base_url = Some(server.base_url());
            cfg.api_key = Some(format!("test-key-{id}"));
            let client = build_tts_client(cfg).expect("build catalog speech client");
            assert_eq!(client.id(), id, "id {id}");
            let mut stream = client
                .synthesize(input, "", &SynthesizeOptions::default())
                .await
                .expect("loopback synthesis");
            let mut audio = Vec::new();
            while let Some(chunk) = stream.next().await {
                audio.extend_from_slice(&chunk.expect("audio chunk"));
            }

            let mut requests = server.requests();
            assert_eq!(requests.len(), 1, "{id}");
            let request = requests.pop().unwrap();
            assert_eq!(request.method, "POST");
            let bearer = format!("Bearer test-key-{id}");
            assert!(request.header("Authorization") == Some(bearer.as_str()));
            (request, audio)
        }

        let check = async {
            for (id, input, model, voice, bytes) in [
                (
                    "openai-audio-speech",
                    "OpenAI sample",
                    "tts-1",
                    "alloy",
                    [1, 2],
                ),
                ("comet-api-speech", "Comet sample", "tts-1", "alloy", [3, 4]),
                (
                    "xai-audio-speech",
                    "xAI sample",
                    "grok-2-tts",
                    "Ara",
                    [5, 6],
                ),
            ] {
                let response = MockResponse::bytes(200, "audio/mpeg", bytes);
                let (request, audio) = synthesize(id, input, response).await;
                assert_eq!(request.path, "/audio/speech");
                let body = request.body_json();
                assert_eq!(body["input"], input);
                assert_eq!(body["model"], model);
                assert_eq!(body["voice"], voice);
                assert!(body.get("messages").is_none());
                assert!(body.get("modalities").is_none());
                assert_eq!(audio, bytes, "{id}");
            }

            let response = MockResponse::sse(concat!(
                r#"data: {"choices":[{"delta":{"audio":{"data":"AQIDBA=="}}}]}"#,
                "\n\ndata: [DONE]\n\n"
            ));
            let (request, wav) =
                synthesize("openrouter-audio-speech", "OpenRouter sample", response).await;
            assert_eq!(request.path, "/chat/completions");
            let body = request.body_json();
            assert_eq!(body["model"], "openai/gpt-audio-mini");
            assert_eq!(body["stream"], true);
            assert_eq!(body["modalities"], json!(["text", "audio"]));
            assert_eq!(body["audio"], json!({"voice": "alloy", "format": "pcm16"}));
            assert!(body.get("input").is_none());
            let message = &body["messages"][0];
            assert_eq!(message["role"], "user");
            assert!(message["content"]
                .as_str()
                .unwrap()
                .ends_with("\n\nOpenRouter sample"));
            assert_eq!(&wav[..4], b"RIFF");
            assert_eq!(&wav[8..12], b"WAVE");
            assert_eq!(&wav[44..], &[1, 2, 3, 4]);
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), check)
                .await
                .expect("timed out waiting for catalog speech requests");
        });
    }

    #[test]
    fn player2_game_key_extra_variants_build() {
        use crate::test_http::{MockHttpServer, MockResponse};
        use crate::types::SynthesizeOptions;
        use futures_util::StreamExt as _;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            for (key, expected) in [
                (Some(serde_json::json!("my-game")), "my-game"),
                (None, "airi"),
                (Some(serde_json::json!(42)), "airi"),
            ] {
                let server =
                    MockHttpServer::start([MockResponse::json(200, r#"{"data":"AQID"}"#)]).await;
                let mut cfg = cfg_with("player2-speech", None);
                cfg.base_url = Some(server.base_url());
                if let Some(key) = key {
                    cfg.extra.insert("game_key".to_owned(), key);
                }
                let client = build_tts_client(cfg).expect("Player2 builds");
                assert_eq!(client.id(), "player2-speech");
                let mut stream = client
                    .synthesize("hello", "voice", &SynthesizeOptions::default())
                    .await
                    .expect("local Player2 synthesis");
                let mut audio = Vec::new();
                while let Some(chunk) = stream.next().await {
                    audio.extend_from_slice(&chunk.unwrap());
                }
                assert_eq!(audio, [1, 2, 3]);

                let requests = server.requests();
                assert_eq!(requests.len(), 1);
                let request = &requests[0];
                assert_eq!(request.method, "POST");
                assert_eq!(request.path, "/tts/speak");
                assert_eq!(request.header("player2-game-key"), Some(expected));
                let body = request.body_json();
                assert_eq!(body["text"], "hello");
                assert!(body.get("game_key").is_none());
            }
        });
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
        struct EnvGuard(Option<std::ffi::OsString>);
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                match &self.0 {
                    Some(value) => std::env::set_var("AIRI_QT_KOKORO_MODEL", value),
                    None => std::env::remove_var("AIRI_QT_KOKORO_MODEL"),
                }
            }
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("kokoro-v1.0.onnx");
        let guard = EnvGuard(std::env::var_os("AIRI_QT_KOKORO_MODEL"));
        std::env::set_var("AIRI_QT_KOKORO_MODEL", &missing);

        let err = match build_tts_client_with_voice(cfg_with("kokoro-local", None), "af_heart") {
            Err(SpeechError::Provider(message)) => message,
            Err(other) => panic!("expected missing-model Provider error, got {other:?}"),
            Ok(_) => panic!("missing Kokoro model must not build with auto-download disabled"),
        };
        assert_eq!(
            err,
            format!(
                "kokoro model not found at {} and auto-download disabled",
                missing.display()
            )
        );
        std::fs::write(&missing, b"placeholder").expect("write placeholder model");
        let client = build_tts_client_with_voice(cfg_with("kokoro-local", None), "af_heart")
            .expect("seeded Kokoro builds once model file exists");
        assert_eq!(client.id(), "kokoro-local");
        drop(guard);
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
        use crate::test_http::{MockHttpServer, MockResponse};
        use crate::types::SynthesizeOptions;
        use futures_util::StreamExt as _;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let check = async {
            let responses = [[1, 2], [3, 4], [5, 6], [7, 8]];
            let server = MockHttpServer::start(
                responses.map(|bytes| MockResponse::bytes(200, "audio/mpeg", bytes)),
            )
            .await;
            let mut cfg = cfg_with("openai-audio-speech", None);
            cfg.base_url = Some(server.base_url());
            cfg.api_key = Some("test-key".to_owned());
            assert_eq!(
                built_id(build_tts_client_with_voice(cfg.clone(), "  alloy  ")),
                "openai-audio-speech"
            );
            assert_eq!(
                built_id(build_tts_client_with_voice(cfg, "")),
                "openai-audio-speech"
            );

            let cases = [
                (
                    "openai-audio-speech",
                    "test-key",
                    "tts-1",
                    "  alloy  ",
                    "OpenAI seeded",
                    "alloy",
                ),
                (
                    "openai-audio-speech",
                    "test-key",
                    "tts-1",
                    "",
                    "OpenAI default",
                    "alloy",
                ),
                (
                    "xai-audio-speech",
                    "xai-test-key",
                    "grok-2-tts",
                    "  alloy  ",
                    "xAI seeded",
                    "alloy",
                ),
                (
                    "xai-audio-speech",
                    "xai-test-key",
                    "grok-2-tts",
                    "",
                    "xAI default",
                    "Ara",
                ),
            ];
            for ((id, key, _, seed, input, _), expected) in cases.into_iter().zip(responses) {
                let mut cfg = cfg_with(id, None);
                cfg.base_url = Some(server.base_url());
                cfg.api_key = Some(key.to_owned());
                let client = build_tts_client_with_voice(cfg, seed).expect("build speech client");
                let mut stream = client
                    .synthesize(input, "", &SynthesizeOptions::default())
                    .await
                    .expect("loopback synthesis");
                let mut audio = Vec::new();
                while let Some(chunk) = stream.next().await {
                    audio.extend_from_slice(&chunk.expect("audio chunk"));
                }
                assert_eq!(audio, expected, "{input}");
            }

            let requests = server.requests();
            assert_eq!(requests.len(), 4);
            for (request, (_, key, model, _, input, voice)) in requests.iter().zip(cases) {
                assert_eq!(request.method, "POST");
                assert_eq!(request.path, "/audio/speech");
                let bearer = format!("Bearer {key}");
                assert!(request.header("Authorization") == Some(bearer.as_str()));
                let body = request.body_json();
                assert_eq!(body["input"], input);
                assert_eq!(body["model"], model);
                assert_eq!(body["voice"], voice, "{input}");
            }
        };
        runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), check)
                .await
                .expect("timed out waiting for seeded speech requests");
        });
    }

    #[test]
    fn local_protocols_reject_non_loopback_and_ambiguous_endpoints() {
        for id in ["voicevox", "aivis-speech", "player2-speech"] {
            for base in [
                "https://localhost.example.invalid/",
                "https://127.0.0.1@example.invalid/",
                "http://user@localhost:50021/",
                "http://[::2]/",
                "file://localhost/data",
                "http://localhost/?query",
                "http://localhost/#fragment",
                "not a url",
            ] {
                let mut cfg = cfg_with(id, None);
                cfg.base_url = Some(base.to_owned());
                let message = invalid_msg(build_tts_client(cfg));
                assert!(message.contains("loopback"), "{id}: {base}");
                assert!(!message.contains(base));
            }
            for base in [
                "http://127.0.0.1:50022/",
                "http://[::1]/v1/",
                "https://LOCALHOST/",
            ] {
                let mut cfg = cfg_with(id, None);
                cfg.base_url = Some(base.to_owned());
                assert_eq!(built_id(build_tts_client(cfg)), id);
            }
        }
    }

    // ---- whole-catalog sweep ----

    #[tokio::test]
    async fn every_catalog_entry_builds_or_reports_unsupported() {
        use crate::types::SynthesizeOptions;
        for def in TTS_PROVIDER_DEFS {
            let cfg = TtsProviderConfig {
                id: def.id.to_owned(),
                kind: None,
                api_key: Some("test-key".to_owned()),
                base_url: Some("http://127.0.0.1:9/v1/".to_owned()),
                model: None,
                voice: None,
                extra: Default::default(),
            };
            let res = build_tts_client(cfg);
            match def.kind {
                TtsProviderKind::Unsupported => {
                    let msg = unsupported_msg(res);
                    assert_eq!(msg, format!("{}: {}", def.id, def.note));
                }
                TtsProviderKind::KokoroLocal => assert_kokoro_factory(def.id, res),
                TtsProviderKind::Noop => {
                    let client = res.unwrap_or_else(|e| {
                        panic!("{}: expected Ok, got {e:?}", def.id);
                    });
                    assert_eq!(client.id(), def.id);
                    let audio = collect_audio(
                        client
                            .synthesize("hello", "", &SynthesizeOptions::default())
                            .await
                            .unwrap_or_else(|e| {
                                panic!("{}: noop synthesize failed: {e:?}", def.id)
                            }),
                    )
                    .await;
                    assert_eq!(audio.len(), 44, "{}: empty WAV is header only", def.id);
                }
                _ => {
                    let client = res.unwrap_or_else(|e| {
                        panic!("{}: expected Ok, got {e:?}", def.id);
                    });
                    assert_eq!(client.id(), def.id);
                    let err = client
                        .synthesize("", "37", &SynthesizeOptions::default())
                        .await
                        .err()
                        .unwrap_or_else(|| panic!("{}: empty text must be rejected", def.id));
                    assert!(
                        matches!(&err, SpeechError::InvalidConfig(m) if m == "cannot synthesize empty text"),
                        "{}: unexpected error {err:?}",
                        def.id
                    );
                }
            }
        }
    }
}
