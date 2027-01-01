// SPDX-License-Identifier: MIT

//! OpenRouter audio models.
//!
//! Port of the Vue registry entry (`openrouter-audio-speech`). OpenRouter does not expose
//! a plain `/audio/speech` for arbitrary audio models; the Vue app routes through
//! `chat/completions` with `modalities: ['text', 'audio']` and `stream: true`, then
//! concatenates the base64 PCM16 deltas and wraps them in a WAV header:
//!
//! - POST `{base}chat/completions` (`https://openrouter.ai/api/v1/`)
//! - headers `Authorization: Bearer`, `Content-Type: application/json`
//! - body `{model: model || 'openai/gpt-audio-mini',
//!          messages: [{role:'user', content: 'Read this text aloud exactly as written, without any commentary or extra words:\n\n{text}'}],
//!          modalities: ['text', 'audio'],
//!          audio: {voice: voice || 'alloy', format: 'pcm16'},
//!          stream: true}`
//! - SSE `data: {choices:[{delta:{audio:{data: "<base64>"}}}]}` → concat → PCM16 24 kHz mono → WAV
//!
//! This is intentionally minimal — it implements exactly what the Vue code does and no more.

use futures_util::StreamExt;
use serde_json::{Map, Value};

use crate::client_common::{error_body, merge_remote_extra, one_shot, url_join};
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;
use crate::types::{AudioStream, SynthesizeOptions};
use crate::wav::{decode_base64, wav_from_pcm16};

/// Client for OpenRouter-hosted audio models.
pub struct OpenRouterAudioClient {
    pub(crate) id: String,
    pub(crate) base_url: String,
    pub(crate) api_key: String,
    pub(crate) model: String,
    pub(crate) voice: String,
    pub(crate) extra: Map<String, Value>,
    pub(crate) http: reqwest::Client,
}

impl OpenRouterAudioClient {
    fn full_url(&self) -> String {
        url_join(&self.base_url, "chat/completions")
    }
}

#[async_trait::async_trait]
impl SpeechSynthesizer for OpenRouterAudioClient {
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
        if self.api_key.trim().is_empty() {
            return Err(SpeechError::InvalidConfig(
                "API key required for OpenRouter".into(),
            ));
        }
        let resolved_voice = if voice.trim().is_empty() {
            if self.voice.trim().is_empty() {
                "alloy"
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

        let mut body = serde_json::json!({
            "model": model,
            "messages": [
                { "role": "user", "content": format!("Read this text aloud exactly as written, without any commentary or extra words:\n\n{text}") },
            ],
            "modalities": ["text", "audio"],
            "audio": { "voice": resolved_voice, "format": "pcm16" },
            "stream": true,
        });
        if let Value::Object(map) = &mut body {
            merge_remote_extra(map, &self.extra);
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
                "{} answered {} for chat/completions: {body}",
                self.id,
                status.as_u16()
            )));
        }

        let mut stream = resp.bytes_stream();
        let mut parser = anima_llm::SseParser::new();
        let mut base64_audio = String::new();
        let mut done = false;
        while let Some(item) = stream.next().await {
            let bytes = item.map_err(SpeechError::from)?;
            for frame in parser.feed(&bytes) {
                match frame {
                    anima_llm::SseItem::Done => done = true,
                    anima_llm::SseItem::Frame(frame) => {
                        if let Ok(chunk) = serde_json::from_str::<Value>(&frame.data) {
                            if let Some(audio) = chunk
                                .get("choices")
                                .and_then(Value::as_array)
                                .and_then(|c| c.first())
                                .and_then(|c| c.get("delta"))
                                .and_then(|d| d.get("audio"))
                                .and_then(|a| a.get("data"))
                                .and_then(Value::as_str)
                            {
                                base64_audio.push_str(audio);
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
                    if let Ok(chunk) = serde_json::from_str::<Value>(&frame.data) {
                        if let Some(audio) = chunk
                            .get("choices")
                            .and_then(Value::as_array)
                            .and_then(|c| c.first())
                            .and_then(|c| c.get("delta"))
                            .and_then(|d| d.get("audio"))
                            .and_then(|a| a.get("data"))
                            .and_then(Value::as_str)
                        {
                            base64_audio.push_str(audio);
                        }
                    }
                }
            }
        }

        if base64_audio.is_empty() {
            return Err(SpeechError::Provider(format!(
                "{} returned no audio deltas (SSE stream was empty or malformed)",
                self.id,
            )));
        }
        let pcm = decode_base64(&base64_audio).ok_or_else(|| {
            SpeechError::Provider(format!("{} audio deltas are not valid base64", self.id))
        })?;
        let wav = wav_from_pcm16(&pcm, 24_000, 1);
        Ok(one_shot(bytes::Bytes::from(wav)))
    }
}

#[cfg(test)]
mod tdd_w016_tests {
    use super::*;
    use crate::test_http::{MockHttpServer, MockResponse};
    use base64::Engine as _;

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn client(base_url: String) -> OpenRouterAudioClient {
        OpenRouterAudioClient {
            id: "openrouter-audio-speech".to_string(),
            base_url,
            api_key: "sk-test-key".to_string(),
            model: "openai/gpt-audio-mini".to_string(),
            voice: "alloy".to_string(),
            extra: serde_json::Map::new(),
            http: reqwest::Client::new(),
        }
    }

    fn sse_frame(audio_b64: &str) -> String {
        format!(
            "data: {{\"choices\":[{{\"delta\":{{\"audio\":{{\"data\":\"{audio_b64}\"}}}}}}]}}\n\n"
        )
    }

    async fn collect(stream: AudioStream) -> Vec<u8> {
        let mut stream = stream;
        let mut out = Vec::new();
        while let Some(item) = stream.next().await {
            out.extend_from_slice(&item.expect("audio chunk ok"));
        }
        out
    }

    fn opts() -> SynthesizeOptions {
        SynthesizeOptions::default()
    }

    #[test]
    fn id_returns_configured_id() {
        let c = client("http://127.0.0.1:9".to_string());
        assert_eq!(c.id(), "openrouter-audio-speech");

        let check = async {
            let server = MockHttpServer::start([
                MockResponse::text(503, "busy"),
                MockResponse::text(503, "busy"),
            ])
            .await;
            let cases = [
                (
                    "openrouter-audio-speech",
                    None,
                    "catalog-test-key",
                    "catalog/model",
                    "coral",
                ),
                (
                    "reader-loopback:amber",
                    Some(crate::TtsProviderKind::OpenRouterAudio),
                    "reader-test-key",
                    "reader/model",
                    "amber",
                ),
            ];
            for &(id, kind, key, model, voice) in &cases {
                let adapter = crate::build_tts_client(crate::TtsProviderConfig {
                    id: id.into(),
                    kind,
                    base_url: Some(server.base_url()),
                    api_key: Some(key.into()),
                    model: Some(model.into()),
                    voice: Some(voice.into()),
                    ..Default::default()
                })
                .expect("build loopback chat audio adapter");
                assert_eq!(adapter.id(), id);
                let err = adapter
                    .synthesize("Read this aloud", "", &opts())
                    .await
                    .err()
                    .expect("503 must not produce audio");
                let SpeechError::Provider(message) = &err else {
                    panic!("expected a provider error for {id}");
                };
                let display = err.to_string();
                assert!(!message.contains(key) && !display.contains(key));
                let expected = format!("{id} answered 503 for chat/completions: busy");
                assert_eq!(message, &expected);
                assert_eq!(display, format!("provider error: {expected}"));
            }

            let requests = server.requests();
            assert_eq!(requests.len(), 2);
            for (request, (_, _, key, model, voice)) in requests.iter().zip(cases) {
                assert_eq!(request.method, "POST");
                assert_eq!(request.path, "/chat/completions");
                let bearer = format!("Bearer {key}");
                assert!(request.header("authorization") == Some(bearer.as_str()));
                let body = request.body_json();
                assert_eq!(body["model"], model);
                assert_eq!(body["stream"], true);
                assert_eq!(body["modalities"], serde_json::json!(["text", "audio"]));
                assert_eq!(
                    body["audio"],
                    serde_json::json!({"voice": voice, "format": "pcm16"})
                );
            }
        };
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build loopback runtime")
            .block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(5), check)
                    .await
                    .expect("timed out waiting for chat audio requests");
            });
    }

    #[test]
    fn full_url_joins_without_trailing_slash() {
        let c = client("http://127.0.0.1:9/api/v1".to_string());
        assert_eq!(c.full_url(), "http://127.0.0.1:9/api/v1/chat/completions");
        // A trailing slash on the base normalizes without a double separator.
        let c = client("http://127.0.0.1:9/api/v1/".to_string());
        assert_eq!(c.full_url(), "http://127.0.0.1:9/api/v1/chat/completions");
    }

    #[test]
    fn full_url_trims_surrounding_whitespace_on_base() {
        let c = client("  http://127.0.0.1:9/api/v1  ".to_string());
        assert_eq!(c.full_url(), "http://127.0.0.1:9/api/v1/chat/completions");
    }

    #[tokio::test]
    async fn empty_text_is_invalid_config_and_sends_nothing() {
        let server = MockHttpServer::start([] as [MockResponse; 0]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("", "alloy", &opts())
            .await
            .err()
            .expect("empty text must fail");
        assert!(
            matches!(&err, SpeechError::InvalidConfig(m) if m == "cannot synthesize empty text"),
            "{err:?}"
        );
        for text in ["   ", "\t\n"] {
            let err = c
                .synthesize(text, "alloy", &opts())
                .await
                .err()
                .expect("whitespace text must fail");
            assert!(
                matches!(&err, SpeechError::InvalidConfig(m) if m.contains("empty text")),
                "{text:?} -> {err:?}"
            );
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn whitespace_only_text_is_invalid_config() {
        let server = MockHttpServer::start([] as [MockResponse; 0]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("  \t\n ", "alloy", &opts())
            .await
            .err()
            .expect("whitespace text must fail");
        assert!(
            matches!(&err, SpeechError::InvalidConfig(m) if m.contains("empty text")),
            "{err:?}"
        );
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn empty_text_check_precedes_api_key_check() {
        let server = MockHttpServer::start([] as [MockResponse; 0]).await;
        let mut c = client(server.base_url());
        c.api_key = String::new();
        let err = c
            .synthesize("", "alloy", &opts())
            .await
            .err()
            .expect("empty text must fail first");
        assert!(
            matches!(&err, SpeechError::InvalidConfig(m) if m == "cannot synthesize empty text"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn missing_api_key_is_invalid_config_and_sends_nothing() {
        let server = MockHttpServer::start([] as [MockResponse; 0]).await;
        let mut c = client(server.base_url());
        c.api_key = "   ".to_string();
        let err = c
            .synthesize("hello airflow", "alloy", &opts())
            .await
            .err()
            .expect("blank api key must fail");
        assert!(
            matches!(&err, SpeechError::InvalidConfig(m) if m == "API key required for OpenRouter"),
            "{err:?}"
        );
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn happy_path_sse_audio_concatenated_and_wrapped_as_wav24k() {
        let pcm: Vec<u8> = vec![0x01, 0x00, 0x00, 0x00, 0xff, 0x7f, 0x00, 0x80, 0x34, 0x12];
        let encoded = b64(&pcm);
        let (first, second) = encoded.split_at(encoded.len() / 2);
        let body = format!("{}{}data: [DONE]\n\n", sse_frame(first), sse_frame(second));
        let server = MockHttpServer::start([MockResponse::sse(body)]).await;
        let c = client(format!("{}/api/v1/", server.base_url()));
        let wav = collect(
            c.synthesize("Hello world", "nice-voice", &opts())
                .await
                .expect("synth ok"),
        )
        .await;

        let reqs = server.requests();
        assert_eq!(reqs.len(), 1);
        let req = &reqs[0];
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/api/v1/chat/completions");
        assert_eq!(req.header("Authorization"), Some("Bearer sk-test-key"));
        let ct = req.header("content-type").unwrap_or("");
        assert!(ct.contains("application/json"), "content-type={ct}");
        let body = req.body_json();
        assert_eq!(body["model"], "openai/gpt-audio-mini");
        assert_eq!(body["modalities"], serde_json::json!(["text", "audio"]));
        assert_eq!(
            body["audio"],
            serde_json::json!({"voice": "nice-voice", "format": "pcm16"})
        );
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(
            body["messages"][0]["content"],
            "Read this text aloud exactly as written, without any commentary or extra words:\n\nHello world"
        );

        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1);
        assert_eq!(
            u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]),
            24_000
        );
        assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16);
        assert_eq!(
            u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]) as usize,
            pcm.len()
        );
        assert_eq!(&wav[44..], pcm.as_slice());
    }

    #[tokio::test]
    async fn voice_falls_back_to_client_voice_and_is_trimmed() {
        let pcm = vec![0x02, 0x00];
        let server = MockHttpServer::start([MockResponse::sse(format!(
            "{}data: [DONE]\n\n",
            sse_frame(&b64(&pcm))
        ))])
        .await;
        let mut c = client(server.base_url());
        c.voice = "  client-voice  ".to_string();
        let _ = collect(c.synthesize("hi", "   ", &opts()).await.expect("ok")).await;
        assert_eq!(
            server.requests()[0].body_json()["audio"]["voice"],
            "client-voice"
        );
    }

    #[tokio::test]
    async fn voice_defaults_to_alloy_when_arg_and_client_blank() {
        let pcm = vec![0x02, 0x00];
        let server = MockHttpServer::start([MockResponse::sse(format!(
            "{}data: [DONE]\n\n",
            sse_frame(&b64(&pcm))
        ))])
        .await;
        let mut c = client(server.base_url());
        c.voice = "  ".to_string();
        let _ = collect(c.synthesize("hi", "", &opts()).await.expect("ok")).await;
        assert_eq!(server.requests()[0].body_json()["audio"]["voice"], "alloy");
    }

    #[tokio::test]
    async fn explicit_voice_is_trimmed_and_wins_over_client() {
        let pcm = vec![0x02, 0x00];
        let server = MockHttpServer::start([MockResponse::sse(format!(
            "{}data: [DONE]\n\n",
            sse_frame(&b64(&pcm))
        ))])
        .await;
        let c = client(server.base_url());
        let _ = collect(
            c.synthesize("hi", "  arg-voice ", &opts())
                .await
                .expect("ok"),
        )
        .await;
        assert_eq!(
            server.requests()[0].body_json()["audio"]["voice"],
            "arg-voice"
        );
    }

    #[tokio::test]
    async fn options_model_trimmed_wins_over_client_model() {
        let pcm = vec![0x02, 0x00];
        let server = MockHttpServer::start([MockResponse::sse(format!(
            "{}data: [DONE]\n\n",
            sse_frame(&b64(&pcm))
        ))])
        .await;
        let c = client(server.base_url());
        let mut o = opts();
        o.model = Some("  custom/model-1 ".to_string());
        let _ = collect(c.synthesize("hi", "alloy", &o).await.expect("ok")).await;
        assert_eq!(server.requests()[0].body_json()["model"], "custom/model-1");
    }

    #[tokio::test]
    async fn blank_options_model_falls_back_to_client_model() {
        let pcm = vec![0x02, 0x00];
        let server = MockHttpServer::start([MockResponse::sse(format!(
            "{}data: [DONE]\n\n",
            sse_frame(&b64(&pcm))
        ))])
        .await;
        let c = client(server.base_url());
        let mut o = opts();
        o.model = Some("   ".to_string());
        let _ = collect(c.synthesize("hi", "alloy", &o).await.expect("ok")).await;
        assert_eq!(
            server.requests()[0].body_json()["model"],
            "openai/gpt-audio-mini"
        );
    }

    #[tokio::test]
    async fn empty_client_model_is_sent_verbatim_when_no_override() {
        let pcm = vec![0x02, 0x00];
        let server = MockHttpServer::start([MockResponse::sse(format!(
            "{}data: [DONE]\n\n",
            sse_frame(&b64(&pcm))
        ))])
        .await;
        let mut c = client(server.base_url());
        c.model = String::new();
        let _ = collect(c.synthesize("hi", "alloy", &opts()).await.expect("ok")).await;
        assert_eq!(server.requests()[0].body_json()["model"], "");
    }

    #[tokio::test]
    async fn extra_fields_inserted_but_do_not_override_built_ins() {
        let pcm = vec![0x02, 0x00];
        let server = MockHttpServer::start([MockResponse::sse(format!(
            "{}data: [DONE]\n\n",
            sse_frame(&b64(&pcm))
        ))])
        .await;
        let mut c = client(server.base_url());
        c.extra
            .insert("temperature".to_string(), serde_json::json!(0.5));
        c.extra
            .insert("secret_access_key".into(), serde_json::json!("private"));
        c.extra
            .insert("game_key".into(), serde_json::json!("private"));
        c.extra.insert(
            "extra_json".into(),
            serde_json::json!([{
                "headers": {"Proxy-Authorization": "private", "X-Locale": "fr"},
                "apiKey": "private", "rate": 1.2
            }]),
        );
        c.extra
            .insert("model".to_string(), serde_json::json!("should-not-win"));
        c.extra
            .insert("stream".to_string(), serde_json::json!(false));
        let _ = collect(c.synthesize("hi", "alloy", &opts()).await.expect("ok")).await;
        let body = server.requests()[0].body_json();
        assert_eq!(body["temperature"], 0.5);
        assert!(body.get("secret_access_key").is_none());
        assert!(body.get("game_key").is_none());
        assert_eq!(
            body["extra_json"],
            serde_json::json!([{
                "headers": {"X-Locale": "fr"}, "rate": 1.2
            }])
        );
        assert_eq!(body["model"], "openai/gpt-audio-mini");
        assert_eq!(body["stream"], true);
    }

    #[tokio::test]
    async fn options_extra_is_not_merged_into_body() {
        let pcm = vec![0x02, 0x00];
        let server = MockHttpServer::start([MockResponse::sse(format!(
            "{}data: [DONE]\n\n",
            sse_frame(&b64(&pcm))
        ))])
        .await;
        let c = client(server.base_url());
        let mut o = opts();
        o.extra
            .insert("client_only_field".to_string(), serde_json::json!("x"));
        let _ = collect(c.synthesize("hi", "alloy", &o).await.expect("ok")).await;
        assert!(server.requests()[0]
            .body_json()
            .get("client_only_field")
            .is_none());
    }

    #[tokio::test]
    async fn text_with_special_chars_preserved_in_prompt() {
        let pcm = vec![0x02, 0x00];
        let server = MockHttpServer::start([MockResponse::sse(format!(
            "{}data: [DONE]\n\n",
            sse_frame(&b64(&pcm))
        ))])
        .await;
        let c = client(server.base_url());
        let text = "Quote \"hi\" \\ line\nsecond—and é";
        let _ = collect(c.synthesize(text, "alloy", &opts()).await.expect("ok")).await;
        let content = server.requests()[0].body_json()["messages"][0]["content"]
            .as_str()
            .expect("content str")
            .to_string();
        assert!(content.ends_with(text), "{content:?}");
    }

    #[tokio::test]
    async fn sse_without_done_flushes_final_frame_on_eof() {
        let pcm = vec![0x09, 0x00, 0x08, 0x00];
        // No trailing blank line and no [DONE]: parser.finish() must surface it.
        let body = format!(
            "data: {{\"choices\":[{{\"delta\":{{\"audio\":{{\"data\":\"{}\"}}}}}}]}}",
            b64(&pcm)
        );
        let server = MockHttpServer::start([MockResponse::sse(body)]).await;
        let c = client(server.base_url());
        let wav = collect(c.synthesize("hi", "alloy", &opts()).await.expect("ok")).await;
        assert_eq!(&wav[44..], pcm.as_slice());
    }

    #[tokio::test]
    async fn malformed_and_non_audio_sse_frames_are_skipped() {
        let pcm = vec![0x05, 0x00];
        let body = format!(
            "data: not-json\n\ndata: {{\"choices\":[{{\"delta\":{{\"content\":\"hi\"}}}}]}}\n\ndata: {{\"choices\":[]}}\n\n{}data: [DONE]\n\n",
            sse_frame(&b64(&pcm))
        );
        let server = MockHttpServer::start([MockResponse::sse(body)]).await;
        let c = client(server.base_url());
        let wav = collect(c.synthesize("hi", "alloy", &opts()).await.expect("ok")).await;
        assert_eq!(&wav[44..], pcm.as_slice());
    }

    #[tokio::test]
    async fn empty_sse_stream_is_provider_error() {
        let server = MockHttpServer::start([MockResponse::sse("data: [DONE]\n\n")]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "alloy", &opts())
            .await
            .err()
            .expect("empty must fail");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("openrouter-audio-speech") && m.contains("no audio deltas")),
            "{err:?}"
        );
        // An empty HTTP body is the same no-audio provider outcome.
        let server = MockHttpServer::start([MockResponse::empty(200)]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "alloy", &opts())
            .await
            .err()
            .expect("empty must fail");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("no audio deltas")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn non_string_audio_data_is_ignored_then_no_audio_error() {
        let body =
            "data: {\"choices\":[{\"delta\":{\"audio\":{\"data\":123}}}]}\n\ndata: [DONE]\n\n";
        let server = MockHttpServer::start([MockResponse::sse(body)]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "alloy", &opts())
            .await
            .err()
            .expect("must fail");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("no audio deltas")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn invalid_base64_audio_is_provider_error() {
        let server = MockHttpServer::start([MockResponse::sse(format!(
            "{}data: [DONE]\n\n",
            sse_frame("!!!not_base64!!!")
        ))])
        .await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "alloy", &opts())
            .await
            .err()
            .expect("bad b64 must fail");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("not valid base64")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn http_401_is_provider_error_with_status_and_body() {
        let server = MockHttpServer::start([MockResponse::json(
            401,
            r#"{"error":{"message":"bad key"}}"#,
        )])
        .await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "alloy", &opts())
            .await
            .err()
            .expect("401 must fail");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("401") && m.contains("bad key") && m.contains("chat/completions")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn http_500_is_provider_error_with_status_and_body() {
        let server = MockHttpServer::start([MockResponse::text(500, "upstream exploded")]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "alloy", &opts())
            .await
            .err()
            .expect("500 must fail");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("500") && m.contains("upstream exploded")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn http_429_is_provider_error_with_status() {
        let server = MockHttpServer::start([MockResponse::text(429, "slow down")]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "alloy", &opts())
            .await
            .err()
            .expect("429 must fail");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("429") && m.contains("slow down")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn dropped_connection_is_transport_error() {
        let server = MockHttpServer::start([MockResponse::drop_connection()]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "alloy", &opts())
            .await
            .err()
            .expect("drop must fail");
        assert!(matches!(&err, SpeechError::Transport(_)), "{err:?}");
        assert_eq!(server.requests().len(), 1);
    }
}
