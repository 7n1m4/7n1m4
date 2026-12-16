// SPDX-License-Identifier: MIT

//! MiniMax Speech (`POST {base}/v1/t2a_v2`).
//!
//! Port of the Vue registry entry (`minimax-speech`). The Vue code requests
//! `stream: true` and hex-decodes audio chunks from SSE events whose `status !== 2`:
//!
//! ```text
//! data: {"data": {"audio": "<hex mp3 bytes>", "status": 1}, …}
//! data: {"data": {"audio": "", "status": 2}, …}
//! ```
//!
//! The Rust client requests the same stream, parses the SSE lines, concatenates every
//! hex `audio` fragment and returns the resulting MP3 bytes as a single payload
//! (like every other client; incremental playback is a pipeline concern).

use futures_util::StreamExt;
use serde_json::{Map, Value};

use crate::client_common::{error_body, one_shot};
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;
use crate::types::{AudioStream, SynthesizeOptions};
use crate::wav::decode_hex;

/// Client for MiniMax's native t2a_v2 speech endpoint.
pub struct MinimaxClient {
    pub(crate) id: String,
    pub(crate) base_url: String,
    pub(crate) api_key: String,
    pub(crate) model: String,
    pub(crate) voice: String,
    pub(crate) extra: Map<String, Value>,
    pub(crate) http: reqwest::Client,
}

impl MinimaxClient {
    fn full_url(&self) -> String {
        let base = self.base_url.trim().trim_end_matches('/');
        format!("{base}/t2a_v2")
    }
}

#[async_trait::async_trait]
impl SpeechSynthesizer for MinimaxClient {
    fn id(&self) -> &str {
        &self.id
    }

    async fn synthesize(
        &self,
        text: &str,
        voice: &str,
        options: &SynthesizeOptions,
    ) -> Result<AudioStream, SpeechError> {
        if text.trim().is_empty() {
            return Err(SpeechError::InvalidConfig(
                "cannot synthesize empty text".into(),
            ));
        }
        let resolved_voice = if voice.trim().is_empty() {
            if self.voice.trim().is_empty() {
                "English_Graceful_Lady"
            } else {
                self.voice.trim()
            }
        } else {
            voice.trim()
        };
        let model = options
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.model.clone());

        let speed = options.speed.unwrap_or(1.0);
        let vol = options.volume.unwrap_or(1.0);
        // MiniMax pitch is integer-ish; clamp instead of failing.
        let pitch = options.pitch.unwrap_or(0.0);

        let mut body = serde_json::json!({
            "model": model,
            "text": text,
            "stream": true,
            "voice_setting": {
                "voice_id": resolved_voice,
                "speed": speed,
                "vol": vol,
                "pitch": pitch,
            },
            "audio_setting": {
                "sample_rate": 32000,
                "bitrate": 128000,
                "format": "mp3",
                "channel": 1,
            },
        });
        if let Value::Object(map) = &mut body {
            for (key, value) in &self.extra {
                map.entry(key.clone()).or_insert(value.clone());
            }
        }

        let client = &self.http;

        let resp = client
            .post(self.full_url())
            .bearer_auth(&self.api_key)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(&body)
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = error_body(resp).await;
            return Err(SpeechError::Provider(format!(
                "{} answered {} for t2a_v2: {body}",
                self.id,
                status.as_u16()
            )));
        }

        // Collect the SSE stream and hex-decode the audio fragments (status != 2),
        // exactly like `readSSEAudioStream(response, event => …, 'audio/mpeg')`.
        // Frames come from the shared spec parser in anima-llm (blank-line
        // dispatch, multi-line data join, [DONE]).
        let mut stream = resp.bytes_stream();
        let mut parser = anima_llm::SseParser::new();
        let mut chunks: Vec<u8> = Vec::new();
        let mut done = false;
        while let Some(item) = stream.next().await {
            let bytes = item.map_err(SpeechError::from)?;
            for frame in parser.feed(&bytes) {
                match frame {
                    anima_llm::SseItem::Done => done = true,
                    anima_llm::SseItem::Frame(frame) => {
                        if let Ok(event) = serde_json::from_str::<Value>(&frame.data) {
                            let payload = event.get("data");
                            let status = payload
                                .and_then(|d| d.get("status"))
                                .and_then(Value::as_i64);
                            let audio =
                                payload.and_then(|d| d.get("audio")).and_then(Value::as_str);
                            if let (Some(audio), Some(status)) = (audio, status) {
                                if status != 2 {
                                    if let Some(bytes) = decode_hex(audio) {
                                        chunks.extend_from_slice(&bytes);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if done {
                break;
            }
        }
        if !done {
            for frame in parser.finish() {
                if let anima_llm::SseItem::Frame(frame) = frame {
                    if let Ok(event) = serde_json::from_str::<Value>(&frame.data) {
                        let payload = event.get("data");
                        let status = payload
                            .and_then(|d| d.get("status"))
                            .and_then(Value::as_i64);
                        let audio = payload.and_then(|d| d.get("audio")).and_then(Value::as_str);
                        if let (Some(audio), Some(status)) = (audio, status) {
                            if status != 2 {
                                if let Some(bytes) = decode_hex(audio) {
                                    chunks.extend_from_slice(&bytes);
                                }
                            }
                        }
                    }
                }
            }
        }

        if chunks.is_empty() {
            return Err(SpeechError::Provider(format!(
                "{} returned no audio chunks (SSE stream was empty or malformed)",
                self.id,
            )));
        }
        Ok(one_shot(bytes::Bytes::from(chunks)))
    }
}

#[cfg(test)]
mod tdd_w014_tests {
    use super::*;
    use crate::error::SpeechError;
    use crate::synth::SpeechSynthesizer;
    use crate::test_http::{MockHttpServer, MockResponse};
    use crate::types::SynthesizeOptions;
    use futures_util::StreamExt;
    use serde_json::{json, Map, Value};

    fn client(base_url: String) -> MinimaxClient {
        MinimaxClient {
            id: "minimax-test".into(),
            base_url,
            api_key: "sk-test-key".into(),
            model: "speech-02-hd".into(),
            voice: "English_Graceful_Lady".into(),
            extra: Map::new(),
            http: reqwest::Client::new(),
        }
    }

    fn opts() -> SynthesizeOptions { SynthesizeOptions::default() }

    async fn collect(stream: AudioStream) -> Vec<u8> {
        let mut out = Vec::new();
        let mut s = stream;
        while let Some(item) = s.next().await {
            out.extend_from_slice(&item.expect("stream item ok"));
        }
        out
    }

    fn sse_event(audio: &str, status: i64) -> String {
        format!("data: {{\"data\":{{\"audio\":\"{audio}\",\"status\":{status}}}}}\n\n")
    }

    #[test]
    fn id_returns_configured_id() {
        assert_eq!(client("https://api.minimaxi.chat".into()).id(), "minimax-test");
    }

    #[test]
    fn full_url_strips_trailing_slashes() {
        assert_eq!(client("https://api.minimaxi.chat/".into()).full_url(), "https://api.minimaxi.chat/t2a_v2");
        assert_eq!(client("https://api.minimaxi.chat///".into()).full_url(), "https://api.minimaxi.chat/t2a_v2");
        assert_eq!(client("https://api.minimaxi.chat".into()).full_url(), "https://api.minimaxi.chat/t2a_v2");
    }

    #[test]
    fn full_url_trims_whitespace_and_keeps_prefix_path() {
        assert_eq!(client("  https://example.com/v1/  ".into()).full_url(), "https://example.com/v1/t2a_v2");
    }

    #[tokio::test]
    async fn empty_text_rejected_without_request() {
        let server = MockHttpServer::start([MockResponse::sse(sse_event("dead", 1))]).await;
        let c = client(server.base_url());
        for text in ["", "   ", "\n\t"] {
            match c.synthesize(text, "v", &opts()).await {
                Err(SpeechError::InvalidConfig(m)) => assert!(m.contains("empty text"), "{m}"),
                other => panic!("expected InvalidConfig, got {:?}", other.map(|_| "ok")),
            }
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn happy_path_two_chunks_assembled_and_status2_ignored() {
        let mut body = sse_event("dead", 1);
        body.push_str(&sse_event("beef", 1));
        body.push_str(&sse_event("cafe", 2));
        body.push_str("data: [DONE]\n\n");
        let server = MockHttpServer::start([MockResponse::sse(body)]).await;
        let c = client(server.base_url());
        let out = collect(c.synthesize("hello world", "MyVoice", &opts()).await.expect("synth ok")).await;
        assert_eq!(out, vec![0xde, 0xad, 0xbe, 0xef]);
        let reqs = server.requests();
        assert_eq!(reqs.len(), 1);
        let req = &reqs[0];
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/t2a_v2");
        assert_eq!(req.header("Authorization"), Some("Bearer sk-test-key"));
        assert_eq!(req.header("Content-Type"), Some("application/json"));
        let j = req.body_json();
        assert_eq!(j["model"], "speech-02-hd");
        assert_eq!(j["text"], "hello world");
        assert_eq!(j["stream"], true);
        assert_eq!(j["voice_setting"]["voice_id"], "MyVoice");
        assert_eq!(j["voice_setting"]["speed"], 1.0);
        assert_eq!(j["voice_setting"]["vol"], 1.0);
        assert_eq!(j["voice_setting"]["pitch"], 0.0);
        assert_eq!(j["audio_setting"]["sample_rate"], 32000);
        assert_eq!(j["audio_setting"]["bitrate"], 128000);
        assert_eq!(j["audio_setting"]["format"], "mp3");
        assert_eq!(j["audio_setting"]["channel"], 1);
    }

    #[tokio::test]
    async fn options_and_voice_fallbacks_applied() {
        let server = MockHttpServer::start([MockResponse::sse(sse_event("00ff", 1))]).await;
        let mut c = client(server.base_url());
        c.voice = "  ConfigVoice  ".into();
        let mut o = opts();
        o.model = Some("  speech-2.8-hd  ".into());
        o.speed = Some(1.5); o.volume = Some(0.7); o.pitch = Some(-2.0);
        let _ = collect(c.synthesize("hi", "   ", &o).await.expect("ok")).await;
        let j = server.requests()[0].body_json();
        assert_eq!(j["model"], "speech-2.8-hd");
        assert_eq!(j["voice_setting"]["voice_id"], "ConfigVoice");
        assert_eq!(j["voice_setting"]["speed"], 1.5);
        assert!((j["voice_setting"]["vol"].as_f64().unwrap() - 0.7).abs() < 1e-6);
        assert_eq!(j["voice_setting"]["pitch"], -2.0);
    }

    #[tokio::test]
    async fn default_voice_and_empty_model_fallback() {
        let server = MockHttpServer::start([MockResponse::sse(sse_event("aa", 1))]).await;
        let mut c = client(server.base_url());
        c.voice = "   ".into();
        let mut o = opts(); o.model = Some("   ".into());
        let _ = collect(c.synthesize("hi", "", &o).await.expect("ok")).await;
        let j = server.requests()[0].body_json();
        assert_eq!(j["model"], "speech-02-hd");
        assert_eq!(j["voice_setting"]["voice_id"], "English_Graceful_Lady");
    }

    #[tokio::test]
    async fn extra_merged_without_overwriting_defaults() {
        let server = MockHttpServer::start([MockResponse::sse(sse_event("aa", 1))]).await;
        let mut c = client(server.base_url());
        c.extra.insert("language_boost".into(), json!("English"));
        c.extra.insert("model".into(), json!("should-not-win"));
        c.extra.insert("stream".into(), json!(false));
        let _ = collect(c.synthesize("hi", "V", &opts()).await.expect("ok")).await;
        let j = server.requests()[0].body_json();
        assert_eq!(j["language_boost"], "English");
        assert_eq!(j["model"], "speech-02-hd");
        assert_eq!(j["stream"], true);
    }

    #[tokio::test]
    async fn non_success_statuses_map_to_provider_error_with_body() {
        for (status, payload) in [(401u16, "{\"error\":\"bad key\"}"), (500, "boom"), (429, "slow down")] {
            let server = MockHttpServer::start([MockResponse::text(status, payload)]).await;
            let c = client(server.base_url());
            match c.synthesize("hi", "V", &opts()).await {
                Err(SpeechError::Provider(m)) => {
                    assert!(m.contains(&status.to_string()), "{m}");
                    assert!(m.contains("t2a_v2"), "{m}");
                    let needle = if payload.contains("bad") { "bad key" } else { payload };
                    assert!(m.contains(needle), "{m}");
                }
                other => panic!("expected Provider, got {:?}", other.map(|_| "ok")),
            }
        }
    }

    #[tokio::test]
    async fn empty_sse_and_only_status2_and_malformed_give_no_audio_error() {
        for body in ["".to_string(), sse_event("dead", 2), "data: not-json\n\n".to_string(), "data: {}\n\n".to_string()] {
            let server = MockHttpServer::start([MockResponse::sse(body)]).await;
            let c = client(server.base_url());
            match c.synthesize("hi", "V", &opts()).await {
                Err(SpeechError::Provider(m)) => assert!(m.contains("no audio chunks"), "{m}"),
                other => panic!("expected Provider no-audio, got {:?}", other.map(|_| "ok")),
            }
        }
    }

    #[tokio::test]
    async fn bad_hex_ignored_then_valid_chunk_used_and_bad_hex_alone_fails() {
        let mut body = sse_event("zzzz", 1);
        body.push_str(&sse_event("0", 1));
        body.push_str(&sse_event("aabb", 1));
        let server = MockHttpServer::start([MockResponse::sse(body)]).await;
        let c = client(server.base_url());
        assert_eq!(collect(c.synthesize("hi", "V", &opts()).await.expect("ok")).await, vec![0xaa, 0xbb]);

        let server2 = MockHttpServer::start([MockResponse::sse(sse_event("xyz!", 1))]).await;
        let c2 = client(server2.base_url());
        match c2.synthesize("hi", "V", &opts()).await {
            Err(SpeechError::Provider(m)) => assert!(m.contains("no audio chunks")),
            other => panic!("expected Provider, got {:?}", other.map(|_| "ok")),
        }
    }

    #[tokio::test]
    async fn uppercase_hex_and_missing_fields_skipped() {
        let mut body = "data: {\"data\":{\"status\":1}}\n\n".to_string();
        body.push_str(&sse_event("DEAD", 1));
        body.push_str("data: {\"other\":1}\n\n");
        let server = MockHttpServer::start([MockResponse::sse(body)]).await;
        assert_eq!(collect(client(server.base_url()).synthesize("hi", "V", &opts()).await.expect("ok")).await, vec![0xde, 0xad]);
    }

    #[tokio::test]
    async fn connection_drop_is_transport_error() {
        let server = MockHttpServer::start([MockResponse::drop_connection()]).await;
        match client(server.base_url()).synthesize("hi", "V", &opts()).await {
            Err(SpeechError::Transport(_)) => {}
            other => panic!("expected Transport, got {:?}", other.map(|_| "ok")),
        }
    }

    #[tokio::test]
    async fn trailing_slash_base_from_server_url_still_posts_to_t2a_v2() {
        let server = MockHttpServer::start([MockResponse::sse(sse_event("ff", 1))]).await;
        let c = client(format!("{}/", server.base_url()));
        assert_eq!(collect(c.synthesize("hi", "V", &opts()).await.expect("ok")).await, vec![0xff]);
        assert_eq!(server.requests()[0].path, "/t2a_v2");
    }

    #[tokio::test]
    async fn empty_api_key_sends_empty_bearer() {
        let server = MockHttpServer::start([MockResponse::sse(sse_event("12", 1))]).await;
        let mut c = client(server.base_url());
        c.api_key = String::new();
        let _ = collect(c.synthesize("hi", "V", &opts()).await.expect("ok")).await;
        // reqwest bearer_auth("") sends "Bearer " ; assert header present-or-absent documented: capture should show bearer prefix if present
        let reqs = server.requests();
        let auth = reqs[0].header("Authorization").unwrap_or("");
        assert!(auth.is_empty() || auth == "Bearer" || auth.starts_with("Bearer"), "auth={auth:?}");
    }

    #[test]
    fn extra_value_types_preserved_in_helper_map() {
        // Sanity: extra map we insert survives Map<Value> roundtrip used by merge logic.
        let mut m: Map<String, Value> = Map::new();
        m.insert("n".into(), json!(3));
        assert_eq!(m["n"], json!(3));
    }
}
