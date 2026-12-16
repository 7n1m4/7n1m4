// SPDX-License-Identifier: MIT

//! Deepgram streaming transcription over WebSocket.
//!
//! Endpoint: `wss://api.deepgram.com/v1/listen?model=nova-3&interim_results=true
//! &encoding=linear16&sample_rate=16000&channels=1`
//! Auth: `Authorization: Token <api_key>` header on the WS handshake.
//!
//! Audio is raw s16le mono PCM at 16 kHz in binary frames. Deepgram replies
//! with `Results` JSON messages; `is_final == false` yields [`SttEvent::Interim`],
//! `is_final == true` yields [`SttEvent::Final`]. `Metadata`, keepalive and
//! other message types are ignored. Sending `{"type":"CloseStream"}` (done by
//! [`SttStream::finish`]) asks the server to finish any in-flight utterance and
//! close; final events are still delivered until the server closes.
//!
//! The constructor errors when no API key is available — there is no
//! unauthenticated mode.

use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header;

use super::{spawn_ws_pump, stream_channels, PumpOutput, SttError, SttEvent, SttStream};

pub const DEFAULT_BASE_URL: &str = "wss://api.deepgram.com";
pub const DEEPGRAM_DEFAULT_MODEL: &str = "nova-3";
/// Deprecated alias; use [`DEEPGRAM_DEFAULT_MODEL`].
#[deprecated(note = "use DEEPGRAM_DEFAULT_MODEL")]
pub const DEFAULT_MODEL: &str = DEEPGRAM_DEFAULT_MODEL;

/// Streaming Deepgram transcription client.
pub struct DeepgramStreamingClient {
    base_url: String,
    api_key: String,
    model: String,
    language: Option<String>,
}

impl std::fmt::Debug for DeepgramStreamingClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeepgramStreamingClient")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key_configured", &true)
            .finish_non_exhaustive()
    }
}

impl DeepgramStreamingClient {
    /// `api_key` must be non-empty — construction fails otherwise.
    pub fn new(api_key: Option<String>) -> Result<Self, SttError> {
        let api_key = api_key.filter(|k| !k.trim().is_empty()).ok_or_else(|| {
            SttError::Config("deepgram api_key must be configured (non-empty)".into())
        })?;
        Ok(Self {
            base_url: DEFAULT_BASE_URL.to_string(),
            api_key,
            model: DEEPGRAM_DEFAULT_MODEL.to_string(),
            language: None,
        })
    }

    /// Override the WebSocket base URL (proxy/test setups).
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into().trim_end_matches('/').to_string();
        self
    }

    /// Override the model (default `nova-3`).
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    /// Set a BCP-47 language hint (`&language=` query param).
    #[must_use]
    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = Some(language.into());
        self
    }

    /// The endpoint URL the next session will connect to (for diagnostics).
    #[must_use]
    pub fn listen_url(&self) -> String {
        let mut url = format!(
            "{}/v1/listen?model={}&interim_results=true&encoding=linear16&sample_rate={}&channels=1",
            self.base_url,
            self.model,
            crate::SAMPLE_RATE_HZ
        );
        if let Some(language) = &self.language {
            url.push_str("&language=");
            url.push_str(language);
        }
        url
    }

    /// Open a streaming session. Returns the [`SttStream`] to push frames into.
    pub async fn connect(&self) -> Result<SttStream, SttError> {
        let mut request = self
            .listen_url()
            .into_client_request()
            .map_err(|e| SttError::Config(format!("invalid deepgram URL: {e}")))?;
        request.headers_mut().insert(
            header::AUTHORIZATION,
            header::HeaderValue::from_str(&format!("Token {}", self.api_key))
                .map_err(|e| SttError::Config(format!("invalid deepgram api_key header: {e}")))?,
        );

        let (ws, _response) = connect_async(request)
            .await
            .map_err(|e| SttError::WebSocket(format!("deepgram handshake failed: {e}")))?;

        let channels = stream_channels(false);
        let stream = spawn_ws_pump(
            ws,
            channels,
            super::WsPumpConfig {
                close_message: r#"{"type":"CloseStream"}"#.to_string(),
                parse: parse_deepgram_message,
                pre_text: None,
            },
        );
        Ok(stream)
    }
}

/// Parse one Deepgram server message. Pure; unit-tested.
pub(crate) fn parse_deepgram_message(text: &str) -> PumpOutput {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return PumpOutput {
            event: Some(SttEvent::Error {
                message: format!("unparseable deepgram message: {text:.200}"),
            }),
            ..PumpOutput::IGNORED
        };
    };

    match value.get("type").and_then(|t| t.as_str()) {
        Some("Results") => {
            let transcript = value
                .get("channel")
                .and_then(|c| c.get("alternatives"))
                .and_then(|a| a.get(0))
                .and_then(|a| a.get("transcript"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if transcript.is_empty() {
                return PumpOutput::IGNORED;
            }
            let is_final = value
                .get("is_final")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            PumpOutput {
                event: Some(if is_final {
                    SttEvent::Final { text: transcript }
                } else {
                    SttEvent::Interim { text: transcript }
                }),
                ..PumpOutput::IGNORED
            }
        }
        Some("Error") | Some("error") => {
            let message = value
                .get("message")
                .or_else(|| value.get("description"))
                .and_then(|m| m.as_str())
                .unwrap_or("unknown deepgram error")
                .to_string();
            PumpOutput {
                event: Some(SttEvent::Error { message }),
                ..PumpOutput::IGNORED
            }
        }
        // Metadata, SpeechStarted, UtteranceEnd, KeepAlive acks: not surfaced.
        _ => PumpOutput::IGNORED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructor_requires_api_key() {
        assert!(DeepgramStreamingClient::new(None).is_err());
        assert!(DeepgramStreamingClient::new(Some(String::new())).is_err());
        assert!(DeepgramStreamingClient::new(Some("   ".to_string())).is_err());
        assert!(DeepgramStreamingClient::new(Some("dg-key".to_string())).is_ok());
    }

    #[test]
    fn listen_url_contains_expected_params() {
        let client = DeepgramStreamingClient::new(Some("dg-key".into())).unwrap();
        let url = client.listen_url();
        assert!(url.starts_with("wss://api.deepgram.com/v1/listen?model=nova-3"));
        assert!(url.contains("interim_results=true"));
        assert!(url.contains("encoding=linear16"));
        assert!(url.contains(&format!("sample_rate={}", crate::SAMPLE_RATE_HZ)));
        assert!(url.contains("channels=1"));
        let with_lang = client.with_language("en-US");
        assert!(with_lang.listen_url().contains("language=en-US"));
    }

    #[test]
    fn parses_interim_result() {
        let msg = r#"{"type":"Results","channel":{"alternatives":[{"transcript":"hello"}]},"is_final":false}"#;
        let out = parse_deepgram_message(msg);
        assert_eq!(
            out.event,
            Some(SttEvent::Interim {
                text: "hello".into()
            })
        );
        assert!(!out.started && !out.completed);
    }

    #[test]
    fn parses_final_result() {
        let msg = r#"{"type":"Results","channel":{"alternatives":[{"transcript":"hello world"}]},"is_final":true,"speech_final":true}"#;
        let out = parse_deepgram_message(msg);
        assert_eq!(
            out.event,
            Some(SttEvent::Final {
                text: "hello world".into()
            })
        );
    }

    #[test]
    fn empty_transcript_is_ignored() {
        let msg =
            r#"{"type":"Results","channel":{"alternatives":[{"transcript":""}]},"is_final":true}"#;
        assert_eq!(parse_deepgram_message(msg).event, None);
    }

    #[test]
    fn empty_alternatives_then_final() {
        let empty = r#"{"type":"Results","channel":{"alternatives":[]},"is_final":false}"#;
        assert_eq!(parse_deepgram_message(empty).event, None);

        let final_msg = r#"{"type":"Results","channel":{"alternatives":[{"transcript":"hello"}]},"is_final":true}"#;
        assert_eq!(
            parse_deepgram_message(final_msg).event,
            Some(SttEvent::Final {
                text: "hello".into()
            })
        );
    }

    #[test]
    fn metadata_is_ignored() {
        let msg = r#"{"type":"Metadata","request_id":"abc"}"#;
        assert_eq!(parse_deepgram_message(msg).event, None);
    }

    #[test]
    fn error_message_is_forwarded() {
        let msg = r#"{"type":"Error","message":"invalid credentials"}"#;
        let out = parse_deepgram_message(msg);
        assert_eq!(
            out.event,
            Some(SttEvent::Error {
                message: "invalid credentials".into()
            })
        );
    }

    #[test]
    fn garbage_message_becomes_error_event() {
        let out = parse_deepgram_message("not json");
        assert!(matches!(out.event, Some(SttEvent::Error { .. })));
    }
}

#[cfg(test)]
mod tdd_w038_tests {
    use super::*;

    fn client() -> DeepgramStreamingClient {
        DeepgramStreamingClient::new(Some("dg-key".into())).unwrap()
    }

    fn ignored(out: &PumpOutput) {
        assert_eq!(out.event, None);
        assert!(!out.started);
        assert!(!out.completed);
    }

    #[test]
    #[allow(deprecated)]
    fn constants_match_documented_defaults() {
        assert_eq!(DEFAULT_BASE_URL, "wss://api.deepgram.com");
        assert_eq!(DEEPGRAM_DEFAULT_MODEL, "nova-3");
        assert_eq!(DEFAULT_MODEL, DEEPGRAM_DEFAULT_MODEL);
    }

    #[test]
    fn constructor_rejects_tab_and_newline_only_keys() {
        for key in ["\t", "\n", " \t\n\r "] {
            let err = DeepgramStreamingClient::new(Some(key.to_string())).unwrap_err();
            assert!(
                matches!(&err, SttError::Config(m) if m == "deepgram api_key must be configured (non-empty)"),
                "key {key:?} gave {err:?}"
            );
        }
    }

    #[test]
    fn constructor_preserves_surrounding_whitespace_in_key() {
        let c = DeepgramStreamingClient::new(Some("  dg-key  ".into())).unwrap();
        assert_eq!(c.api_key, "  dg-key  ");
    }

    #[test]
    fn constructor_defaults_are_deepgram_base_and_nova3_without_language() {
        let c = client();
        assert_eq!(c.base_url, DEFAULT_BASE_URL);
        assert_eq!(c.model, DEEPGRAM_DEFAULT_MODEL);
        assert_eq!(c.language, None);
        assert_eq!(c.api_key, "dg-key");
    }

    #[test]
    fn debug_output_redacts_api_key_but_shows_routing_fields() {
        let c = DeepgramStreamingClient::new(Some("super-secret-dg-key".into()))
            .unwrap()
            .with_model("nova-2")
            .with_base_url("wss://proxy.example.com/");
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("super-secret-dg-key"), "leaked key in {dbg}");
        assert!(dbg.contains("DeepgramStreamingClient"));
        assert!(dbg.contains("wss://proxy.example.com"));
        assert!(dbg.contains("nova-2"));
        assert!(dbg.contains("api_key_configured: true"));
    }

    #[test]
    fn listen_url_is_exact_for_defaults() {
        let expected = format!(
            "wss://api.deepgram.com/v1/listen?model=nova-3&interim_results=true&encoding=linear16&sample_rate={}&channels=1",
            crate::SAMPLE_RATE_HZ
        );
        assert_eq!(client().listen_url(), expected);
    }

    #[test]
    fn listen_url_is_exact_with_all_overrides_and_language_last() {
        let url = client()
            .with_base_url("ws://127.0.0.1:6121/")
            .with_model("nova-2-general")
            .with_language("de-DE")
            .listen_url();
        let expected = format!(
            "ws://127.0.0.1:6121/v1/listen?model=nova-2-general&interim_results=true&encoding=linear16&sample_rate={}&channels=1&language=de-DE",
            crate::SAMPLE_RATE_HZ
        );
        assert_eq!(url, expected);
    }

    #[test]
    fn with_base_url_trims_only_trailing_slashes() {
        assert_eq!(client().with_base_url("wss://h").base_url, "wss://h");
        assert_eq!(client().with_base_url("wss://h/").base_url, "wss://h");
        assert_eq!(client().with_base_url("wss://h///").base_url, "wss://h");
        assert_eq!(
            client().with_base_url("wss://h/a/b//").base_url,
            "wss://h/a/b"
        );
        assert_eq!(client().with_base_url("/").base_url, "");
        assert_eq!(client().with_base_url("").base_url, "");
    }

    #[test]
    fn with_base_url_empty_yields_relative_listen_path() {
        let url = client().with_base_url("/").listen_url();
        assert!(url.starts_with("/v1/listen?model=nova-3"), "{url}");
    }

    #[test]
    fn with_model_overrides_and_empty_model_is_emitted_verbatim() {
        assert!(client().with_model("nova-2").listen_url().contains("model=nova-2&"));
        assert!(client().with_model("").listen_url().contains("model=&interim_results=true"));
    }

    #[test]
    fn with_language_second_call_replaces_first() {
        let url = client().with_language("en-US").with_language("fr-FR").listen_url();
        assert!(url.contains("language=fr-FR"), "{url}");
        assert!(!url.contains("en-US"), "{url}");
        assert_eq!(url.matches("&language=").count(), 1);
    }

    #[test]
    fn with_language_empty_string_still_appends_param() {
        let url = client().with_language("").listen_url();
        assert!(url.ends_with("&language="), "{url}");
    }

    #[test]
    fn model_and_language_are_not_percent_encoded() {
        // Pins current raw-interpolation behavior (see bug note in report).
        let url = client()
            .with_model("nova 3&channels=99")
            .with_language("en US&x=1")
            .listen_url();
        assert!(url.contains("model=nova 3&channels=99&"), "{url}");
        assert!(url.contains("language=en US&x=1"), "{url}");
    }

    #[test]
    fn builders_chain_in_any_order() {
        let a = client()
            .with_language("es-ES")
            .with_model("nova-2")
            .with_base_url("wss://h.example.com///")
            .listen_url();
        let b = client()
            .with_base_url("wss://h.example.com")
            .with_model("nova-2")
            .with_language("es-ES")
            .listen_url();
        assert_eq!(a, b);
    }

    #[test]
    fn results_transcript_is_trimmed_but_inner_whitespace_preserved() {
        let msg = r#"{"type":"Results","channel":{"alternatives":[{"transcript":"  hello  world  "}]},"is_final":false}"#;
        let out = parse_deepgram_message(msg);
        assert_eq!(
            out.event,
            Some(SttEvent::Interim {
                text: "hello  world".into()
            })
        );
    }

    #[test]
    fn results_whitespace_only_transcript_is_ignored() {
        for transcript in ["   ", "\t\n", " \u{00a0} "] {
            let msg = format!(
                r#"{{"type":"Results","channel":{{"alternatives":[{{"transcript":{}}}]}} ,"is_final":true}}"#,
                serde_json::to_string(transcript).unwrap()
            );
            ignored(&parse_deepgram_message(&msg));
        }
    }

    #[test]
    fn results_missing_final_flag_defaults_to_interim() {
        let msg = r#"{"type":"Results","channel":{"alternatives":[{"transcript":"hi"}]}}"#;
        assert_eq!(
            parse_deepgram_message(msg).event,
            Some(SttEvent::Interim { text: "hi".into() })
        );
    }

    #[test]
    fn results_non_bool_final_flag_defaults_to_interim() {
        for flag in [r#""true""#, "1", "null", "[]"] {
            let msg = format!(
                r#"{{"type":"Results","channel":{{"alternatives":[{{"transcript":"hi"}}]}},"is_final":{flag}}}"#
            );
            assert_eq!(
                parse_deepgram_message(&msg).event,
                Some(SttEvent::Interim { text: "hi".into() }),
                "flag {flag}"
            );
        }
    }

    #[test]
    fn results_speech_final_alone_does_not_make_final() {
        let interim = r#"{"type":"Results","channel":{"alternatives":[{"transcript":"hi"}]},"is_final":false,"speech_final":true}"#;
        assert_eq!(
            parse_deepgram_message(interim).event,
            Some(SttEvent::Interim { text: "hi".into() })
        );
        // And is_final=true is final even when speech_final is absent/false.
        for suffix in ["", r#","speech_final":false"#] {
            let msg = format!(
                r#"{{"type":"Results","channel":{{"alternatives":[{{"transcript":"hi"}}]}},"is_final":true{suffix}}}"#
            );
            assert_eq!(
                parse_deepgram_message(&msg).event,
                Some(SttEvent::Final { text: "hi".into() })
            );
        }
    }

    #[test]
    fn results_uses_only_first_alternative() {
        let msg = r#"{"type":"Results","channel":{"alternatives":[{"transcript":"first"},{"transcript":"second"}]},"is_final":true}"#;
        assert_eq!(
            parse_deepgram_message(msg).event,
            Some(SttEvent::Final { text: "first".into() })
        );
    }

    #[test]
    fn results_malformed_channel_shapes_are_ignored() {
        let cases = [
            r#"{"type":"Results","is_final":true}"#,
            r#"{"type":"Results","channel":null,"is_final":true}"#,
            r#"{"type":"Results","channel":"nope","is_final":true}"#,
            r#"{"type":"Results","channel":{},"is_final":true}"#,
            r#"{"type":"Results","channel":{"alternatives":{}},"is_final":true}"#,
            r#"{"type":"Results","channel":{"alternatives":"nope"},"is_final":true}"#,
            r#"{"type":"Results","channel":{"alternatives":[{}]},"is_final":true}"#,
            r#"{"type":"Results","channel":{"alternatives":[null]},"is_final":true}"#,
            r#"{"type":"Results","channel":{"alternatives":[{"transcript":null}]},"is_final":true}"#,
            r#"{"type":"Results","channel":{"alternatives":[{"transcript":123}]},"is_final":true}"#,
            r#"{"type":"Results","channel":{"alternatives":[{"transcript":true}]},"is_final":true}"#,
            r#"{"type":"Results","channel":{"alternatives":[{"transcript":["hi"]}]},"is_final":true}"#,
        ];
        for msg in cases {
            ignored(&parse_deepgram_message(msg));
        }
    }

    #[test]
    fn final_and_error_outputs_do_not_set_started_or_completed() {
        let fin = r#"{"type":"Results","channel":{"alternatives":[{"transcript":"done"}]},"is_final":true}"#;
        let out = parse_deepgram_message(fin);
        assert!(matches!(out.event, Some(SttEvent::Final { .. })));
        assert!(!out.started && !out.completed);

        let err = r#"{"type":"Error","message":"boom"}"#;
        let out = parse_deepgram_message(err);
        assert!(matches!(out.event, Some(SttEvent::Error { .. })));
        assert!(!out.started && !out.completed);
    }

    #[test]
    fn lowercase_error_type_is_forwarded() {
        let msg = r#"{"type":"error","message":"bad audio"}"#;
        assert_eq!(
            parse_deepgram_message(msg).event,
            Some(SttEvent::Error {
                message: "bad audio".into()
            })
        );
    }

    #[test]
    fn error_falls_back_to_description_when_message_missing() {
        let msg = r#"{"type":"Error","description":"quota exceeded"}"#;
        assert_eq!(
            parse_deepgram_message(msg).event,
            Some(SttEvent::Error {
                message: "quota exceeded".into()
            })
        );
    }

    #[test]
    fn error_message_wins_over_description() {
        let msg = r#"{"type":"Error","message":"m","description":"d"}"#;
        assert_eq!(
            parse_deepgram_message(msg).event,
            Some(SttEvent::Error { message: "m".into() })
        );
    }

    #[test]
    fn error_without_usable_message_is_unknown() {
        let cases = [
            r#"{"type":"Error"}"#,
            r#"{"type":"Error","message":42}"#,
            r#"{"type":"Error","description":null}"#,
            r#"{"type":"error","code":401}"#,
        ];
        for msg in cases {
            assert_eq!(
                parse_deepgram_message(msg).event,
                Some(SttEvent::Error {
                    message: "unknown deepgram error".into()
                }),
                "{msg}"
            );
        }
    }

    #[test]
    fn error_non_string_message_blocks_description_fallback() {
        // `get("message").or_else(description)`: a present-but-non-string
        // message prevents consulting description, yielding the fallback.
        let msg = r#"{"type":"Error","message":42,"description":"real cause"}"#;
        assert_eq!(
            parse_deepgram_message(msg).event,
            Some(SttEvent::Error {
                message: "unknown deepgram error".into()
            })
        );
    }

    #[test]
    fn error_empty_string_message_is_forwarded_verbatim() {
        let msg = r#"{"type":"Error","message":"","description":"d"}"#;
        assert_eq!(
            parse_deepgram_message(msg).event,
            Some(SttEvent::Error { message: String::new() })
        );
    }

    #[test]
    fn non_results_types_are_ignored_case_sensitively() {
        let cases = [
            r#"{"type":"SpeechStarted","channel_index":0}"#,
            r#"{"type":"UtteranceEnd","last_word_end":1.2}"#,
            r#"{"type":"KeepAlive"}"#,
            r#"{"type":"Metadata","transaction_key":"k"}"#,
            r#"{"type":"results","channel":{"alternatives":[{"transcript":"hi"}]},"is_final":true}"#,
            r#"{"type":"RESULTS","channel":{"alternatives":[{"transcript":"hi"}]},"is_final":true}"#,
            r#"{"type":"CloseStream"}"#,
            r#"{"type":""}"#,
            r#"{"type":null}"#,
            r#"{"type":42}"#,
            r#"{"channel":{"alternatives":[{"transcript":"hi"}]},"is_final":true}"#,
            r#"{}"#,
        ];
        for msg in cases {
            ignored(&parse_deepgram_message(msg));
        }
    }

    #[test]
    fn valid_json_non_objects_are_ignored() {
        for msg in ["[]", "[1,2]", "\"Results\"", "42", "true", "null"] {
            ignored(&parse_deepgram_message(msg));
        }
    }

    #[test]
    fn garbage_message_error_includes_prefix_and_raw_text() {
        let out = parse_deepgram_message("{broken json");
        assert_eq!(
            out.event,
            Some(SttEvent::Error {
                message: "unparseable deepgram message: {broken json".into()
            })
        );
        assert!(!out.started && !out.completed);
    }

    #[test]
    fn empty_input_becomes_error_event() {
        assert_eq!(
            parse_deepgram_message("").event,
            Some(SttEvent::Error {
                message: "unparseable deepgram message: ".into()
            })
        );
    }

    #[test]
    fn garbage_message_is_truncated_to_200_chars() {
        let long = "a".repeat(500);
        let expected = format!("unparseable deepgram message: {}", "a".repeat(200));
        assert_eq!(
            parse_deepgram_message(&long).event,
            Some(SttEvent::Error { message: expected })
        );
    }

    #[test]
    fn garbage_message_of_exactly_200_chars_is_not_truncated() {
        let exact = "b".repeat(200);
        let expected = format!("unparseable deepgram message: {exact}");
        assert_eq!(
            parse_deepgram_message(&exact).event,
            Some(SttEvent::Error { message: expected })
        );
    }

    #[tokio::test]
    async fn connect_with_invalid_url_is_config_error_before_network() {
        let c = client().with_base_url("wss://exa mple.com");
        match c.connect().await {
            Err(SttError::Config(m)) => {
                assert!(m.starts_with("invalid deepgram URL:"), "{m}")
            }
            Err(other) => panic!("expected Config error, got {other:?}"),
            Ok(_) => panic!("expected Config error, connected"),
        }
    }

    #[tokio::test]
    async fn connect_with_newline_in_api_key_is_config_error_before_network() {
        let c = DeepgramStreamingClient::new(Some("bad\nkey".into())).unwrap();
        match c.connect().await {
            Err(SttError::Config(m)) => {
                assert!(m.starts_with("invalid deepgram api_key header:"), "{m}")
            }
            Err(other) => panic!("expected Config error, got {other:?}"),
            Ok(_) => panic!("expected Config error, connected"),
        }
    }

    #[tokio::test]
    async fn connect_to_refused_loopback_port_is_websocket_error() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let c = client().with_base_url(format!("ws://{addr}"));
        match c.connect().await {
            Err(SttError::WebSocket(m)) => {
                assert!(m.starts_with("deepgram handshake failed:"), "{m}")
            }
            Err(other) => panic!("expected WebSocket error, got {other:?}"),
            Ok(_) => panic!("expected WebSocket error, connected"),
        }
    }
}
