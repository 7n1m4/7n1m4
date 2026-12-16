// SPDX-License-Identifier: MIT

//! Aliyun NLS realtime speech transcription over WebSocket.
//!
//! Ported from `packages/stage-ui/src/stores/providers/aliyun/`
//! (deleted web-death C3, `f40c2d277`; `index.ts`, `stream-transcription.ts`, `utils.ts`). Protocol:
//!
//! 1. `wss://nls-gateway-<region>.aliyuncs.com/ws/v1?token=<token>`
//!    (internal regions: `wss://nls-gateway-<region>-internal.aliyuncs.com:80/ws/v1?token=...`)
//! 2. Send `{"header":{…,"namespace":"SpeechTranscriber","name":"StartTranscription"},
//!    "payload":{"format":"pcm","sample_rate":16000, …}}`
//! 3. Stream s16le mono PCM binary frames.
//! 4. Server emits `TranscriptionStarted` → client may send audio;
//!    `TranscriptionResultChanged` (interim, only when
//!    `enable_intermediate_result`) → [`SttEvent::Interim`];
//!    `SentenceEnd` → [`SttEvent::Final`] with `payload.result`;
//!    `TranscriptionCompleted` (answer to `StopTranscription`) ends the session.
//! 5. `{"header":{…,"name":"StopTranscription"}}` — sent by [`SttStream::finish`].
//!
//! **Token acquisition is out of scope.** Aliyun issues NLS tokens via a
//! signed `CreateToken` call against `nls-meta.<region>.aliyuncs.com` using
//! AK/SK HMAC-SHA1 (see `token.ts`, unit-tested against a fixed vector).
//! This crate expects a **pre-issued token** in [`AliyunNlsConfig::token`] —
//! obtain it from the same token service, a proxy, or the Alibaba console.
//! Do not configure raw AK/SK here.

use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use super::{spawn_ws_pump, stream_channels, PumpOutput, SttError, SttEvent, SttStream};

/// Default region.
pub const DEFAULT_REGION: &str = "cn-shanghai";

/// Parsed region → NLS WebSocket endpoint (`utils.ts: nlsWebSocketEndpointFromRegion`).
///
/// Public for tests and diagnostics. Internal regions map to the `:80`
/// `-internal.aliyuncs.com` host, matching the TypeScript implementation.
#[must_use]
pub fn parse_aliyun_ws_url(region: &str) -> String {
    match region {
        "cn-shanghai" | "cn-beijing" | "cn-shenzhen" => {
            format!("wss://nls-gateway-{region}.aliyuncs.com/ws/v1")
        }
        "cn-shanghai-internal" | "cn-beijing-internal" | "cn-shenzhen-internal" => {
            format!("wss://nls-gateway-{region}.aliyuncs.com:80/ws/v1")
        }
        // Unknown regions: keep the public pattern and let the server reject.
        other => format!("wss://nls-gateway-{other}.aliyuncs.com/ws/v1"),
    }
}

/// Aliyun NLS session configuration. `token` is pre-issued; see module docs.
#[derive(Debug, Clone, PartialEq)]
pub struct AliyunNlsConfig {
    /// Region key, e.g. `"cn-shanghai"`. Unknown regions fall back to the
    /// public `nls-gateway-<region>.aliyuncs.com` pattern.
    pub region: String,
    /// Aliyun NLS app key from the console.
    pub app_key: String,
    /// Pre-issued NLS token (constellation of AK/SK NOT supported — see docs).
    pub token: String,
    /// Request interim results (`TranscriptionResultChanged`). Default true.
    pub enable_intermediate_result: bool,
    /// Silence duration (ms) that closes a sentence; Aliyun range 200–2000,
    /// default 800 when `None`.
    pub max_sentence_silence_ms: Option<u32>,
    /// Enable punctuation post-processing (default true).
    pub enable_punctuation_prediction: bool,
    /// Enable inverse text normalization (Chinese numerals → digits), default true.
    pub enable_inverse_text_normalization: bool,
}

impl Default for AliyunNlsConfig {
    fn default() -> Self {
        Self {
            region: DEFAULT_REGION.to_string(),
            app_key: String::new(),
            token: String::new(),
            enable_intermediate_result: true,
            max_sentence_silence_ms: None,
            enable_punctuation_prediction: true,
            enable_inverse_text_normalization: true,
        }
    }
}

/// Streaming Aliyun NLS transcription client.
pub struct AliyunNlsClient {
    config: AliyunNlsConfig,
}

impl std::fmt::Debug for AliyunNlsClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AliyunNlsClient")
            .field("region", &self.config.region)
            .field("app_key_configured", &!self.config.app_key.is_empty())
            .field("token_configured", &!self.config.token.is_empty())
            .finish_non_exhaustive()
    }
}

impl AliyunNlsClient {
    pub fn new(config: AliyunNlsConfig) -> Result<Self, SttError> {
        if config.app_key.trim().is_empty() {
            return Err(SttError::Config(
                "aliyun NLS app_key must be configured".into(),
            ));
        }
        if config.token.trim().is_empty() {
            return Err(SttError::Config(
                "aliyun NLS token must be configured (pre-issued; AK/SK exchange is out of scope, see the module docs)".into(),
            ));
        }
        if let Some(ms) = config.max_sentence_silence_ms {
            if !(200..=2000).contains(&ms) {
                return Err(SttError::Config(format!(
                    "max_sentence_silence_ms must be within 200..=2000, got {ms}"
                )));
            }
        }
        Ok(Self { config })
    }

    /// The WebSocket URL (without the token query param) this client connects to.
    #[must_use]
    pub fn ws_url(&self) -> String {
        parse_aliyun_ws_url(&self.config.region)
    }

    /// Full handshake URL including the token (used internally and in tests).
    #[must_use]
    pub fn handshake_url(&self) -> String {
        format!("{}?token={}", self.ws_url(), self.config.token)
    }

    /// The `StartTranscription` payload sent on connect.
    #[must_use]
    pub fn start_payload(&self, task_id: &str, message_id: &str) -> serde_json::Value {
        let mut payload = serde_json::json!({
            "format": "pcm",
            "sample_rate": crate::SAMPLE_RATE_HZ,
            "enable_intermediate_result": self.config.enable_intermediate_result,
            "enable_punctuation_prediction": self.config.enable_punctuation_prediction,
            "enable_inverse_text_normalization": self.config.enable_inverse_text_normalization,
        });
        if let Some(ms) = self.config.max_sentence_silence_ms {
            payload["max_sentence_silence"] = serde_json::json!(ms);
        }
        serde_json::json!({
            "header": {
                "appkey": self.config.app_key,
                "message_id": message_id,
                "task_id": task_id,
                "namespace": "SpeechTranscriber",
                "name": "StartTranscription",
            },
            "payload": payload,
        })
    }

    /// The `StopTranscription` payload sent on finish.
    #[must_use]
    pub fn stop_payload(&self, task_id: &str, message_id: &str) -> serde_json::Value {
        serde_json::json!({
            "header": {
                "appkey": self.config.app_key,
                "message_id": message_id,
                "task_id": task_id,
                "namespace": "SpeechTranscriber",
                "name": "StopTranscription",
            },
        })
    }

    /// Open a streaming session. Returns the [`SttStream`] to push frames into.
    /// Audio sent before `TranscriptionStarted` is held back by the writer task.
    pub async fn connect(&self) -> Result<SttStream, SttError> {
        let task_id = nls_message_id();
        let start_message = self.start_payload(&task_id, &nls_message_id()).to_string();
        let stop_message = self.stop_payload(&task_id, &nls_message_id()).to_string();

        let request = self
            .handshake_url()
            .into_client_request()
            .map_err(|e| SttError::Config(format!("invalid aliyun NLS URL: {e}")))?;

        let (ws, _response) = connect_async(request)
            .await
            .map_err(|e| SttError::WebSocket(format!("aliyun NLS handshake failed: {e}")))?;

        let channels = stream_channels(true);
        let stream = spawn_ws_pump(
            ws,
            channels,
            super::WsPumpConfig {
                close_message: stop_message,
                parse: parse_aliyun_message,
                pre_text: Some(start_message),
            },
        );
        Ok(stream)
    }
}

/// 32-char lowercase hex identifier (Aliyun requires exact 32-hex message ids).
/// Derived by hashing high-resolution timestamp, a process-local counter and the
/// pid with SHA-256 — unique enough for NLS session/message correlation.
pub fn nls_message_id() -> String {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let mut hasher = Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(counter.to_le_bytes());
    hasher.update(pid.to_le_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(32);
    for byte in &digest[..16] {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Parse one Aliyun server message. Pure; unit-tested against the payload
/// shapes from `index.ts` (`ServerEvent`).
pub(crate) fn parse_aliyun_message(text: &str) -> PumpOutput {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return PumpOutput {
            event: Some(SttEvent::Error {
                message: format!("unparseable aliyun NLS message: {text:.200}"),
            }),
            ..PumpOutput::IGNORED
        };
    };

    let header = value.get("header");
    let name = header
        .and_then(|h| h.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or("");
    let status = header
        .and_then(|h| h.get("status"))
        .and_then(|s| s.as_u64());

    // Any non-20000000 status is an error frame (e.g. invalid token, throttling).
    if let Some(status) = status {
        if status != 20_000_000 {
            let message = header
                .and_then(|h| h.get("status_message"))
                .and_then(|m| m.as_str())
                .unwrap_or("unknown aliyun NLS error")
                .to_string();
            return PumpOutput {
                event: Some(SttEvent::Error {
                    message: format!("aliyun NLS status {status}: {message}"),
                }),
                ..PumpOutput::IGNORED
            };
        }
    }

    match name {
        "TranscriptionStarted" => PumpOutput {
            started: true,
            ..PumpOutput::IGNORED
        },
        "TranscriptionResultChanged" => {
            let result = value
                .get("payload")
                .and_then(|p| p.get("result"))
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if result.is_empty() {
                return PumpOutput::IGNORED;
            }
            PumpOutput {
                event: Some(SttEvent::Interim { text: result }),
                ..PumpOutput::IGNORED
            }
        }
        "SentenceEnd" => {
            let result = value
                .get("payload")
                .and_then(|p| p.get("result"))
                .and_then(|r| r.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            PumpOutput {
                event: Some(SttEvent::Final { text: result }),
                ..PumpOutput::IGNORED
            }
        }
        "TranscriptionCompleted" => PumpOutput {
            completed: true,
            ..PumpOutput::IGNORED
        },
        // SentenceBegin, others: not surfaced.
        _ => PumpOutput::IGNORED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws_url_matches_typescript_mapping() {
        assert_eq!(
            parse_aliyun_ws_url("cn-shanghai"),
            "wss://nls-gateway-cn-shanghai.aliyuncs.com/ws/v1"
        );
        assert_eq!(
            parse_aliyun_ws_url("cn-beijing"),
            "wss://nls-gateway-cn-beijing.aliyuncs.com/ws/v1"
        );
        assert_eq!(
            parse_aliyun_ws_url("cn-shenzhen"),
            "wss://nls-gateway-cn-shenzhen.aliyuncs.com/ws/v1"
        );
        assert_eq!(
            parse_aliyun_ws_url("cn-shanghai-internal"),
            "wss://nls-gateway-cn-shanghai-internal.aliyuncs.com:80/ws/v1"
        );
        assert_eq!(
            parse_aliyun_ws_url("cn-beijing-internal"),
            "wss://nls-gateway-cn-beijing-internal.aliyuncs.com:80/ws/v1"
        );
        assert_eq!(
            parse_aliyun_ws_url("cn-shenzhen-internal"),
            "wss://nls-gateway-cn-shenzhen-internal.aliyuncs.com:80/ws/v1"
        );
    }

    #[test]
    fn constructor_requires_app_key_and_token() {
        assert!(AliyunNlsClient::new(AliyunNlsConfig::default()).is_err());
        let app_only = AliyunNlsConfig {
            app_key: "ak-app".to_string(),
            ..Default::default()
        };
        assert!(AliyunNlsClient::new(app_only.clone()).is_err());
        let with_token = AliyunNlsConfig {
            token: "tok".to_string(),
            ..app_only
        };
        assert!(AliyunNlsClient::new(with_token).is_ok());
    }

    #[test]
    fn constructor_validates_max_sentence_silence_range() {
        let base = AliyunNlsConfig {
            app_key: "app".into(),
            token: "tok".into(),
            ..Default::default()
        };
        let mut cfg = base.clone();
        cfg.max_sentence_silence_ms = Some(199);
        assert!(AliyunNlsClient::new(cfg).is_err());
        let mut cfg = base.clone();
        cfg.max_sentence_silence_ms = Some(2000);
        assert!(AliyunNlsClient::new(cfg).is_ok());
        let mut cfg = base;
        cfg.max_sentence_silence_ms = Some(2001);
        assert!(AliyunNlsClient::new(cfg).is_err());
    }

    #[test]
    fn start_payload_matches_typescript_shape() {
        let cfg = AliyunNlsConfig {
            region: "cn-shanghai".into(),
            app_key: "my-app".into(),
            token: "my-token".into(),
            enable_intermediate_result: true,
            max_sentence_silence_ms: Some(800),
            enable_punctuation_prediction: true,
            enable_inverse_text_normalization: true,
        };
        let client = AliyunNlsClient::new(cfg).unwrap();
        let payload = client.start_payload("task123", "msg123");
        assert_eq!(payload["header"]["appkey"], "my-app");
        assert_eq!(payload["header"]["namespace"], "SpeechTranscriber");
        assert_eq!(payload["header"]["name"], "StartTranscription");
        assert_eq!(payload["header"]["task_id"], "task123");
        assert_eq!(payload["header"]["message_id"], "msg123");
        assert_eq!(payload["payload"]["format"], "pcm");
        assert_eq!(payload["payload"]["sample_rate"], crate::SAMPLE_RATE_HZ);
        assert_eq!(payload["payload"]["enable_intermediate_result"], true);
        assert_eq!(payload["payload"]["max_sentence_silence"], 800);

        let stop = client.stop_payload("task123", "msg124");
        assert_eq!(stop["header"]["name"], "StopTranscription");
        assert!(stop.get("payload").is_none());
    }

    #[test]
    fn nls_message_id_is_32_hex() {
        let id = nls_message_id();
        assert_eq!(id.len(), 32);
        assert!(id
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(nls_message_id(), id);
    }

    #[test]
    fn parses_transcription_started() {
        let msg = r#"{"header":{"appkey":"a","message_id":"m","task_id":"t","namespace":"SpeechTranscriber","name":"TranscriptionStarted","status":20000000,"status_message":"GATEWAY"},"payload":{"session_id":"s"}}"#;
        let out = parse_aliyun_message(msg);
        assert!(out.started);
        assert_eq!(out.event, None);
    }

    #[test]
    fn parses_interim_result_changed() {
        let msg = r#"{"header":{"namespace":"SpeechTranscriber","name":"TranscriptionResultChanged","status":20000000},"payload":{"index":1,"time":800,"result":"你好","status":20000000}}"#;
        let out = parse_aliyun_message(msg);
        assert_eq!(
            out.event,
            Some(SttEvent::Interim {
                text: "你好".into()
            })
        );
    }

    #[test]
    fn parses_sentence_end_as_final() {
        let msg = r#"{"header":{"namespace":"SpeechTranscriber","name":"SentenceEnd","status":20000000},"payload":{"index":1,"time":1500,"begin_time":0,"result":"你好世界","confidence":0.98,"status":20000000}}"#;
        let out = parse_aliyun_message(msg);
        assert_eq!(
            out.event,
            Some(SttEvent::Final {
                text: "你好世界".into()
            })
        );
    }

    #[test]
    fn parses_transcription_completed() {
        let msg = r#"{"header":{"namespace":"SpeechTranscriber","name":"TranscriptionCompleted","status":20000000},"payload":{}}"#;
        assert!(parse_aliyun_message(msg).completed);
    }

    #[test]
    fn error_status_is_forwarded() {
        let msg = r#"{"header":{"namespace":"SpeechTranscriber","name":"SentenceEnd","status":40000001,"status_message":"INVALID_TOKEN"},"payload":{}}"#;
        let out = parse_aliyun_message(msg);
        assert!(
            matches!(out.event, Some(SttEvent::Error { ref message }) if message.contains("40000001"))
        );
    }

    #[test]
    fn sentence_begin_is_ignored() {
        let msg = r#"{"header":{"namespace":"SpeechTranscriber","name":"SentenceBegin","status":20000000},"payload":{"index":1,"time":0}}"#;
        assert_eq!(parse_aliyun_message(msg).event, None);
    }

    #[test]
    fn interim_then_final_transcript() {
        let interim = r#"{"header":{"namespace":"SpeechTranscriber","name":"TranscriptionResultChanged","status":20000000},"payload":{"index":1,"time":800,"result":"hi","status":20000000}}"#;
        let out = parse_aliyun_message(interim);
        assert_eq!(out.event, Some(SttEvent::Interim { text: "hi".into() }));
        assert!(!out.started && !out.completed);

        let fin = r#"{"header":{"namespace":"SpeechTranscriber","name":"SentenceEnd","status":20000000},"payload":{"index":1,"time":1500,"begin_time":0,"result":"hi there","confidence":0.98,"status":20000000}}"#;
        let out = parse_aliyun_message(fin);
        assert_eq!(
            out.event,
            Some(SttEvent::Final {
                text: "hi there".into()
            })
        );
        assert!(!out.started && !out.completed);
    }

    #[test]
    fn malformed_json_after_interim_is_error() {
        let interim = r#"{"header":{"namespace":"SpeechTranscriber","name":"TranscriptionResultChanged","status":20000000},"payload":{"result":"hi"}}"#;
        assert_eq!(
            parse_aliyun_message(interim).event,
            Some(SttEvent::Interim { text: "hi".into() })
        );
        let out = parse_aliyun_message("{not-json");
        assert!(
            matches!(out.event, Some(SttEvent::Error { ref message }) if message.contains("unparseable aliyun NLS message: {not-json"))
        );
        assert!(!out.started && !out.completed);
    }
}

#[cfg(test)]
mod tdd_w037_tests {
    use super::*;
    use std::collections::HashSet;

    fn valid_cfg() -> AliyunNlsConfig {
        AliyunNlsConfig {
            app_key: "app".into(),
            token: "tok".into(),
            ..Default::default()
        }
    }

    fn err_message(out: &PumpOutput) -> String {
        match &out.event {
            Some(SttEvent::Error { message }) => message.clone(),
            other => panic!("expected Error event, got {other:?}"),
        }
    }

    #[test]
    fn ws_url_unknown_empty_and_uppercase_regions_use_public_pattern() {
        assert_eq!(
            parse_aliyun_ws_url("eu-west-1"),
            "wss://nls-gateway-eu-west-1.aliyuncs.com/ws/v1"
        );
        assert_eq!(
            parse_aliyun_ws_url(""),
            "wss://nls-gateway-.aliyuncs.com/ws/v1"
        );
        // Region keys are case-sensitive: uppercase falls through to `other`.
        assert_eq!(
            parse_aliyun_ws_url("CN-SHANGHAI"),
            "wss://nls-gateway-CN-SHANGHAI.aliyuncs.com/ws/v1"
        );
        assert_eq!(
            parse_aliyun_ws_url("ap-southeast-2-internal"),
            "wss://nls-gateway-ap-southeast-2-internal.aliyuncs.com/ws/v1"
        );
        assert_eq!(
            parse_aliyun_ws_url(DEFAULT_REGION),
            "wss://nls-gateway-cn-shanghai.aliyuncs.com/ws/v1"
        );
    }

    #[test]
    fn default_config_values() {
        let cfg = AliyunNlsConfig::default();
        assert_eq!(cfg.region, "cn-shanghai");
        assert!(cfg.app_key.is_empty());
        assert!(cfg.token.is_empty());
        assert!(cfg.enable_intermediate_result);
        assert_eq!(cfg.max_sentence_silence_ms, None);
        assert!(cfg.enable_punctuation_prediction);
        assert!(cfg.enable_inverse_text_normalization);
    }

    #[test]
    fn constructor_rejects_whitespace_only_credentials_with_config_error() {
        let mut cfg = valid_cfg();
        cfg.app_key = "   \t ".into();
        match AliyunNlsClient::new(cfg) {
            Err(SttError::Config(m)) => assert!(m.contains("app_key must be configured"), "{m}"),
            other => panic!("expected Config error for blank app_key, got {other:?}"),
        }

        let mut cfg = valid_cfg();
        cfg.token = "\n  ".into();
        match AliyunNlsClient::new(cfg) {
            Err(SttError::Config(m)) => {
                assert!(m.contains("token must be configured"), "{m}");
                assert!(m.contains("AK/SK exchange is out of scope"), "{m}");
            }
            other => panic!("expected Config error for blank token, got {other:?}"),
        }
    }

    #[test]
    fn constructor_accepts_padded_but_nonblank_credentials() {
        let mut cfg = valid_cfg();
        cfg.app_key = "  app  ".into();
        cfg.token = "\ttok\n".into();
        assert!(AliyunNlsClient::new(cfg).is_ok());
    }

    #[test]
    fn constructor_checks_app_key_before_token_and_silence() {
        let cfg = AliyunNlsConfig {
            max_sentence_silence_ms: Some(0),
            ..Default::default()
        };
        match AliyunNlsClient::new(cfg) {
            Err(SttError::Config(m)) => assert!(m.contains("app_key"), "{m}"),
            other => panic!("expected app_key error first, got {other:?}"),
        }

        let mut cfg = valid_cfg();
        cfg.token = String::new();
        cfg.max_sentence_silence_ms = Some(0);
        match AliyunNlsClient::new(cfg) {
            Err(SttError::Config(m)) => assert!(m.contains("token must be configured"), "{m}"),
            other => panic!("expected token error before silence, got {other:?}"),
        }
    }

    #[test]
    fn constructor_silence_boundaries_and_error_message() {
        for (ms, ok) in [(0u32, false), (200, true), (800, true), (2000, true), (2001, false)] {
            let mut cfg = valid_cfg();
            cfg.max_sentence_silence_ms = Some(ms);
            let result = AliyunNlsClient::new(cfg);
            assert_eq!(result.is_ok(), ok, "ms={ms}");
            if !ok {
                match result {
                    Err(SttError::Config(m)) => {
                        assert!(m.contains("200..=2000"), "{m}");
                        assert!(m.contains(&format!("got {ms}")), "{m}");
                    }
                    other => panic!("expected Config error for ms={ms}, got {other:?}"),
                }
            }
        }
        let mut cfg = valid_cfg();
        cfg.max_sentence_silence_ms = None;
        assert!(AliyunNlsClient::new(cfg).is_ok());
    }

    #[test]
    fn debug_output_masks_secrets_and_reports_presence() {
        let mut cfg = valid_cfg();
        cfg.app_key = "supersecret-appkey".into();
        cfg.token = "supersecret-token".into();
        cfg.region = "cn-beijing".into();
        let client = AliyunNlsClient::new(cfg).unwrap();
        let dbg = format!("{client:?}");
        assert!(dbg.contains("cn-beijing"), "{dbg}");
        assert!(dbg.contains("app_key_configured: true"), "{dbg}");
        assert!(dbg.contains("token_configured: true"), "{dbg}");
        assert!(!dbg.contains("supersecret-appkey"), "{dbg}");
        assert!(!dbg.contains("supersecret-token"), "{dbg}");
    }

    #[test]
    fn ws_and_handshake_urls_for_public_and_internal_regions() {
        let mut cfg = valid_cfg();
        cfg.region = "cn-shanghai-internal".into();
        cfg.token = "tok-123".into();
        let client = AliyunNlsClient::new(cfg).unwrap();
        assert_eq!(
            client.ws_url(),
            "wss://nls-gateway-cn-shanghai-internal.aliyuncs.com:80/ws/v1"
        );
        assert_eq!(
            client.handshake_url(),
            "wss://nls-gateway-cn-shanghai-internal.aliyuncs.com:80/ws/v1?token=tok-123"
        );

        let mut cfg = valid_cfg();
        cfg.region = "us-east-1".into();
        let client = AliyunNlsClient::new(cfg).unwrap();
        assert_eq!(
            client.handshake_url(),
            "wss://nls-gateway-us-east-1.aliyuncs.com/ws/v1?token=tok"
        );
    }

    #[test]
    fn start_payload_propagates_disabled_flags_and_omits_silence_when_none() {
        let mut cfg = valid_cfg();
        cfg.enable_intermediate_result = false;
        cfg.enable_punctuation_prediction = false;
        cfg.enable_inverse_text_normalization = false;
        cfg.max_sentence_silence_ms = None;
        let client = AliyunNlsClient::new(cfg).unwrap();
        let payload = client.start_payload("task-A", "msg-B");
        assert_eq!(payload["header"]["task_id"], "task-A");
        assert_eq!(payload["header"]["message_id"], "msg-B");
        assert_eq!(payload["header"]["appkey"], "app");
        assert_eq!(payload["payload"]["enable_intermediate_result"], false);
        assert_eq!(payload["payload"]["enable_punctuation_prediction"], false);
        assert_eq!(
            payload["payload"]["enable_inverse_text_normalization"],
            false
        );
        assert!(payload["payload"].get("max_sentence_silence").is_none());

        let mut cfg = valid_cfg();
        cfg.max_sentence_silence_ms = Some(200);
        let client = AliyunNlsClient::new(cfg).unwrap();
        let payload = client.start_payload("t", "m");
        assert_eq!(payload["payload"]["max_sentence_silence"], 200);
    }

    #[test]
    fn stop_payload_header_is_exact_and_has_no_payload_key() {
        let client = AliyunNlsClient::new(valid_cfg()).unwrap();
        let stop = client.stop_payload("task-9", "msg-7");
        assert_eq!(stop["header"]["appkey"], "app");
        assert_eq!(stop["header"]["message_id"], "msg-7");
        assert_eq!(stop["header"]["task_id"], "task-9");
        assert_eq!(stop["header"]["namespace"], "SpeechTranscriber");
        assert_eq!(stop["header"]["name"], "StopTranscription");
        assert!(stop.get("payload").is_none());
        let header_keys: HashSet<&str> = stop["header"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            header_keys,
            HashSet::from(["appkey", "message_id", "task_id", "namespace", "name"])
        );
    }

    #[test]
    fn nls_message_ids_are_unique_across_batch() {
        let ids: HashSet<String> = (0..64).map(|_| nls_message_id()).collect();
        assert_eq!(ids.len(), 64);
        for id in &ids {
            assert_eq!(id.len(), 32);
            assert!(
                id.chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                "{id}"
            );
        }
    }

    #[test]
    fn parse_empty_and_truncated_input_is_error() {
        let out = parse_aliyun_message("");
        assert_eq!(
            err_message(&out),
            "unparseable aliyun NLS message: "
        );
        assert!(!out.started && !out.completed);

        let long = "x".repeat(300);
        let out = parse_aliyun_message(&long);
        let msg = err_message(&out);
        assert!(msg.starts_with("unparseable aliyun NLS message: "), "{msg}");
        assert_eq!(msg.matches('x').count(), 200, "{msg}");
    }

    #[test]
    fn parse_non_object_json_is_ignored() {
        for text in ["[]", "\"hello\"", "42", "null", "true", "[{\"header\":{}}]"] {
            let out = parse_aliyun_message(text);
            assert_eq!(out.event, None, "{text}");
            assert!(!out.started && !out.completed, "{text}");
        }
    }

    #[test]
    fn parse_missing_or_malformed_header_is_ignored() {
        for msg in [
            r#"{"payload":{"result":"hi"}}"#,
            r#"{"header":null,"payload":{"result":"hi"}}"#,
            r#"{"header":"SpeechTranscriber","payload":{"result":"hi"}}"#,
            r#"{"header":{"status":20000000},"payload":{"result":"hi"}}"#,
            r#"{"header":{"name":42,"status":20000000},"payload":{"result":"hi"}}"#,
            r#"{"header":{"name":null},"payload":{"result":"hi"}}"#,
        ] {
            let out = parse_aliyun_message(msg);
            assert_eq!(out.event, None, "{msg}");
            assert!(!out.started && !out.completed, "{msg}");
        }
    }

    #[test]
    fn parse_error_status_without_message_falls_back_to_unknown() {
        let out = parse_aliyun_message(
            r#"{"header":{"name":"SentenceEnd","status":40000001},"payload":{"result":"hi"}}"#,
        );
        assert_eq!(
            err_message(&out),
            "aliyun NLS status 40000001: unknown aliyun NLS error"
        );
        assert!(!out.started && !out.completed);

        let out = parse_aliyun_message(
            r#"{"header":{"name":"SentenceEnd","status":123,"status_message":42},"payload":{}}"#,
        );
        assert_eq!(
            err_message(&out),
            "aliyun NLS status 123: unknown aliyun NLS error"
        );

        let out = parse_aliyun_message(
            r#"{"header":{"name":"SentenceEnd","status":40000001,"status_message":"INVALID_TOKEN"},"payload":{"result":"hi"}}"#,
        );
        assert_eq!(
            err_message(&out),
            "aliyun NLS status 40000001: INVALID_TOKEN"
        );
    }

    #[test]
    fn parse_error_status_takes_precedence_over_started_and_completed() {
        let out = parse_aliyun_message(
            r#"{"header":{"name":"TranscriptionStarted","status":40000001,"status_message":"BAD"},"payload":{}}"#,
        );
        assert!(!out.started && !out.completed);
        assert!(matches!(out.event, Some(SttEvent::Error { .. })));

        let out = parse_aliyun_message(
            r#"{"header":{"name":"TranscriptionCompleted","status":40000001,"status_message":"BAD"},"payload":{}}"#,
        );
        assert!(!out.started && !out.completed);
        assert!(matches!(out.event, Some(SttEvent::Error { .. })));

        let out = parse_aliyun_message(
            r#"{"header":{"name":"TranscriptionResultChanged","status":1,"status_message":"X"},"payload":{"result":"hi"}}"#,
        );
        assert!(matches!(out.event, Some(SttEvent::Error { .. })));
    }

    #[test]
    fn parse_non_numeric_status_is_treated_as_absent() {
        for status in ["\"40000001\"", "-1", "20.5", "null", "true"] {
            let msg = format!(
                r#"{{"header":{{"name":"SentenceEnd","status":{status}}},"payload":{{"result":"done"}}}}"#
            );
            let out = parse_aliyun_message(&msg);
            assert_eq!(
                out.event,
                Some(SttEvent::Final {
                    text: "done".into()
                }),
                "{msg}"
            );
        }
        // Missing status entirely still dispatches by name.
        let out = parse_aliyun_message(
            r#"{"header":{"name":"TranscriptionCompleted"},"payload":{}}"#,
        );
        assert!(out.completed);
        assert_eq!(out.event, None);
    }

    #[test]
    fn parse_interim_trims_and_ignores_blank_results() {
        let out = parse_aliyun_message(
            r#"{"header":{"name":"TranscriptionResultChanged","status":20000000},"payload":{"result":"  hello world  "}}"#,
        );
        assert_eq!(
            out.event,
            Some(SttEvent::Interim {
                text: "hello world".into()
            })
        );

        for msg in [
            r#"{"header":{"name":"TranscriptionResultChanged","status":20000000},"payload":{"result":"   "}}"#,
            r#"{"header":{"name":"TranscriptionResultChanged","status":20000000},"payload":{"result":""}}"#,
            r#"{"header":{"name":"TranscriptionResultChanged","status":20000000},"payload":{}}"#,
            r#"{"header":{"name":"TranscriptionResultChanged","status":20000000}}"#,
            r#"{"header":{"name":"TranscriptionResultChanged","status":20000000},"payload":null}"#,
            r#"{"header":{"name":"TranscriptionResultChanged","status":20000000},"payload":{"result":42}}"#,
            r#"{"header":{"name":"TranscriptionResultChanged","status":20000000},"payload":{"result":{}}}"#,
        ] {
            let out = parse_aliyun_message(msg);
            assert_eq!(out.event, None, "{msg}");
            assert!(!out.started && !out.completed, "{msg}");
        }
    }

    #[test]
    fn parse_sentence_end_emits_final_even_when_result_blank_or_missing() {
        for (msg, expected) in [
            (
                r#"{"header":{"name":"SentenceEnd","status":20000000},"payload":{"result":"  done.  "}}"#,
                "done.",
            ),
            (
                r#"{"header":{"name":"SentenceEnd","status":20000000},"payload":{"result":""}}"#,
                "",
            ),
            (
                r#"{"header":{"name":"SentenceEnd","status":20000000},"payload":{"result":"   "}}"#,
                "",
            ),
            (
                r#"{"header":{"name":"SentenceEnd","status":20000000},"payload":{}}"#,
                "",
            ),
            (
                r#"{"header":{"name":"SentenceEnd","status":20000000}}"#,
                "",
            ),
            (
                r#"{"header":{"name":"SentenceEnd","status":20000000},"payload":{"result":42}}"#,
                "",
            ),
        ] {
            let out = parse_aliyun_message(msg);
            assert_eq!(
                out.event,
                Some(SttEvent::Final {
                    text: expected.into()
                }),
                "{msg}"
            );
            assert!(!out.started && !out.completed, "{msg}");
        }
    }

    #[test]
    fn parse_name_dispatch_is_case_and_whitespace_sensitive() {
        for name in ["sentenceend", "SentenceEnd ", " SentenceEnd", "SENTENCEEND", "Transcriptionstarted"] {
            let msg = format!(
                r#"{{"header":{{"name":"{name}","status":20000000}},"payload":{{"result":"hi"}}}}"#
            );
            let out = parse_aliyun_message(&msg);
            assert_eq!(out.event, None, "{msg}");
            assert!(!out.started && !out.completed, "{msg}");
        }
    }

    #[test]
    fn parse_unknown_name_with_result_is_ignored() {
        let out = parse_aliyun_message(
            r#"{"header":{"name":"SomethingElse","status":20000000},"payload":{"result":"hi"}}"#,
        );
        assert_eq!(out.event, None);
        assert!(!out.started && !out.completed);
    }

    #[test]
    fn parse_started_and_completed_carry_no_event() {
        let out = parse_aliyun_message(
            r#"{"header":{"name":"TranscriptionStarted","status":20000000},"payload":{"result":"ignored"}}"#,
        );
        assert!(out.started);
        assert!(!out.completed);
        assert_eq!(out.event, None);

        let out = parse_aliyun_message(
            r#"{"header":{"name":"TranscriptionCompleted","status":20000000},"payload":{"result":"ignored"}}"#,
        );
        assert!(out.completed);
        assert!(!out.started);
        assert_eq!(out.event, None);
    }
}
