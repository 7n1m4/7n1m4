// SPDX-License-Identifier: MIT

//! Xiaomi MiMo audio speech.
//!
//! Port of the Vue registry entry (`mimo-audio-speech`):
//! `POST {base}chat/completions` with header `api-key: <key>` (NOT Bearer); body
//! `{model, messages: [{role:'user', content:'Synthesize speech'}, {role:'assistant', content: input}],
//!    audio: {voice, format: 'wav'}}`.
//! Response: `{choices: [{message: {audio: {data: "<base64 wav>"}}}]}`.

use serde_json::{Map, Value};

use crate::client_common::{error_body, one_shot, url_join};
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;
use crate::types::{AudioStream, SynthesizeOptions};
use crate::wav::decode_base64;

/// Client for the Xiaomi MiMo chat-completions-with-audio endpoint.
pub struct MimoAudioClient {
    pub(crate) id: String,
    pub(crate) base_url: String,
    pub(crate) api_key: String,
    pub(crate) model: String,
    pub(crate) voice: String,
    pub(crate) extra: Map<String, Value>,
    pub(crate) http: reqwest::Client,
}

impl MimoAudioClient {
    fn full_url(&self) -> String {
        url_join(&self.base_url, "chat/completions")
    }
}

#[async_trait::async_trait]
impl SpeechSynthesizer for MimoAudioClient {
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
                "mimo_default"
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

        let audio_format = options
            .response_format
            .map(|f| f.as_str().to_string())
            .unwrap_or_else(|| "wav".to_string());

        let mut body = serde_json::json!({
            "model": model,
            "messages": [
                { "role": "user", "content": "Synthesize speech" },
                { "role": "assistant", "content": text },
            ],
            "audio": { "voice": resolved_voice, "format": audio_format },
        });
        if let Value::Object(map) = &mut body {
            for (key, value) in &self.extra {
                map.entry(key.clone()).or_insert(value.clone());
            }
        }

        let client = &self.http;

        let resp = client
            .post(self.full_url())
            .header("api-key", &self.api_key)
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
        let payload: Value = resp.json().await.map_err(|err| {
            SpeechError::Provider(format!(
                "{} returned non-JSON from chat/completions: {err}",
                self.id
            ))
        })?;
        let audio_base64 = payload
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("audio"))
            .and_then(|a| a.get("data"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                SpeechError::Provider(format!(
                    "{} response missing choices[0].message.audio.data",
                    self.id
                ))
            })?;
        let bytes = decode_base64(audio_base64).ok_or_else(|| {
            SpeechError::Provider(format!("{} audio.data is not valid base64", self.id))
        })?;
        Ok(one_shot(bytes::Bytes::from(bytes)))
    }
}
#[cfg(test)]
mod tdd_w013_tests {
    use super::*;
    use crate::test_http::{MockHttpServer, MockResponse};
    use crate::types::AudioFormat;
    use futures_util::StreamExt;

    fn client(base_url: String) -> MimoAudioClient {
        MimoAudioClient {
            id: "mimo-audio-speech".to_string(),
            base_url,
            api_key: "test-key-123".to_string(),
            model: "mimo-tts".to_string(),
            voice: "configured-voice".to_string(),
            extra: Map::new(),
            http: reqwest::Client::new(),
        }
    }

    fn audio_json(b64: &str) -> String {
        format!(r#"{{"choices":[{{"message":{{"audio":{{"data":"{b64}"}}}}}}]}}"#)
    }

    async fn collect(stream: AudioStream) -> Vec<u8> {
        let mut out = Vec::new();
        let mut pinned = stream;
        while let Some(item) = pinned.next().await {
            let chunk = item.expect("audio chunk");
            out.extend_from_slice(&chunk);
        }
        out
    }

    #[test]
    fn id_returns_configured_id() {
        assert_eq!(client("http://x".into()).id(), "mimo-audio-speech");
        let mut c = client("http://x".into());
        c.id = "custom".into();
        assert_eq!(c.id(), "custom");
    }

    #[test]
    fn full_url_joins_without_trailing_slash() {
        assert_eq!(
            client("http://127.0.0.1:9/api".into()).full_url(),
            "http://127.0.0.1:9/api/chat/completions"
        );
    }

    #[test]
    fn full_url_keeps_single_slash_with_trailing_slash() {
        assert_eq!(
            client("http://127.0.0.1:9/api/".into()).full_url(),
            "http://127.0.0.1:9/api/chat/completions"
        );
    }

    #[test]
    fn full_url_trims_surrounding_whitespace_in_base() {
        assert_eq!(
            client("  http://host/v1  ".into()).full_url(),
            "http://host/v1/chat/completions"
        );
    }

    #[tokio::test]
    async fn empty_text_is_invalid_config_without_request() {
        let server = MockHttpServer::start([] as [MockResponse; 0]).await;
        let c = client(server.base_url());
        for text in ["", "   ", "\n\t"] {
            let err = c
                .synthesize(text, "v", &SynthesizeOptions::default())
                .await
                .err()
                .expect("expected error");
            assert!(
                matches!(&err, SpeechError::InvalidConfig(m) if m.contains("empty text")),
                "{err:?}"
            );
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn happy_path_posts_auth_body_and_decodes_base64() {
        let server =
            MockHttpServer::start([MockResponse::json(200, audio_json("AQIDBA=="))]).await;
        let c = client(server.base_url());
        let out = c
            .synthesize("hello world", "my-voice", &SynthesizeOptions::default())
            .await
            .expect("synth");
        assert_eq!(collect(out).await, vec![1u8, 2, 3, 4]);
        let reqs = server.requests();
        assert_eq!(reqs.len(), 1);
        let req = &reqs[0];
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/chat/completions");
        assert_eq!(req.header("api-key"), Some("test-key-123"));
        assert_eq!(req.header("Authorization"), None);
        let ct = req.header("content-type").unwrap_or("");
        assert!(ct.contains("application/json"), "{ct}");
        let body = req.body_json();
        assert_eq!(body["model"], "mimo-tts");
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"], "Synthesize speech");
        assert_eq!(body["messages"][1]["role"], "assistant");
        assert_eq!(body["messages"][1]["content"], "hello world");
        assert_eq!(body["audio"]["voice"], "my-voice");
        assert_eq!(body["audio"]["format"], "wav");
    }

    #[tokio::test]
    async fn voice_trims_explicit_and_prefers_it() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json("AQI="))]).await;
        let c = client(server.base_url());
        let _ = collect(
            c.synthesize("hi", "  explicit  ", &SynthesizeOptions::default())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(server.requests()[0].body_json()["audio"]["voice"], "explicit");
    }

    #[tokio::test]
    async fn voice_falls_back_to_trimmed_configured_when_explicit_blank() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json("AQI="))]).await;
        let mut c = client(server.base_url());
        c.voice = "  cfg-voice  ".into();
        let _ = collect(
            c.synthesize("hi", "   ", &SynthesizeOptions::default())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(server.requests()[0].body_json()["audio"]["voice"], "cfg-voice");
    }

    #[tokio::test]
    async fn voice_falls_back_to_mimo_default_when_both_blank() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json("AQI="))]).await;
        let mut c = client(server.base_url());
        c.voice = "   ".into();
        let _ = collect(
            c.synthesize("hi", "", &SynthesizeOptions::default())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(server.requests()[0].body_json()["audio"]["voice"], "mimo_default");
    }

    #[tokio::test]
    async fn model_override_is_trimmed_and_used() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json("AQI="))]).await;
        let c = client(server.base_url());
        let opts = SynthesizeOptions {
            model: Some("  other-model  ".into()),
            ..Default::default()
        };
        let _ = collect(c.synthesize("hi", "v", &opts).await.unwrap()).await;
        assert_eq!(server.requests()[0].body_json()["model"], "other-model");
    }

    #[tokio::test]
    async fn blank_model_override_falls_back_to_configured() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json("AQI="))]).await;
        let c = client(server.base_url());
        let opts = SynthesizeOptions {
            model: Some("   ".into()),
            ..Default::default()
        };
        let _ = collect(c.synthesize("hi", "v", &opts).await.unwrap()).await;
        assert_eq!(server.requests()[0].body_json()["model"], "mimo-tts");
    }

    #[tokio::test]
    async fn response_format_option_maps_to_audio_format() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json("AQI="))]).await;
        let c = client(server.base_url());
        let opts = SynthesizeOptions {
            speed: Some(2.0),
            pitch: Some(0.5),
            response_format: Some(AudioFormat::Mp3),
            ..Default::default()
        };
        let _ = collect(c.synthesize("hi", "v", &opts).await.unwrap()).await;
        let body = server.requests()[0].body_json();
        assert_eq!(body["audio"]["format"], "mp3");
        assert!(body.get("speed").is_none());
        assert!(body.get("pitch").is_none());
    }

    #[tokio::test]
    async fn extra_keys_added_but_cannot_overwrite_existing() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json("AQI="))]).await;
        let mut c = client(server.base_url());
        c.extra.insert("stream".into(), Value::Bool(false));
        c.extra.insert("model".into(), Value::String("hijack".into()));
        c.extra.insert("audio".into(), Value::String("hijack".into()));
        let _ = collect(
            c.synthesize("hi", "voice1", &SynthesizeOptions::default())
                .await
                .unwrap(),
        )
        .await;
        let body = server.requests()[0].body_json();
        assert_eq!(body["stream"], false);
        assert_eq!(body["model"], "mimo-tts");
        assert_eq!(body["audio"]["voice"], "voice1");
    }

    #[tokio::test]
    async fn api_key_header_sent_verbatim_even_when_empty() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json("AQI="))]).await;
        let mut c = client(server.base_url());
        c.api_key = String::new();
        let _ = collect(
            c.synthesize("hi", "v", &SynthesizeOptions::default())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(server.requests()[0].header("api-key"), Some(""));
    }

    #[tokio::test]
    async fn text_sent_verbatim_not_trimmed() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json("AQI="))]).await;
        let c = client(server.base_url());
        let _ = collect(
            c.synthesize("  spaced text  ", "v", &SynthesizeOptions::default())
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(
            server.requests()[0].body_json()["messages"][1]["content"],
            "  spaced text  "
        );
    }

    #[tokio::test]
    async fn empty_base64_yields_empty_audio() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(""))]).await;
        let c = client(server.base_url());
        let out = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .unwrap();
        assert!(collect(out).await.is_empty());
    }

    #[tokio::test]
    async fn non_json_success_is_provider_error() {
        let server = MockHttpServer::start([MockResponse::text(200, "not json at all")]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("expected error");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("non-JSON") && m.contains("mimo-audio-speech")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn missing_audio_data_variants_are_provider_errors() {
        let payloads = [
            "{}",
            r#"{"choices":[]}"#,
            r#"{"choices":[{}]}"#,
            r#"{"choices":[{"message":{}}]}"#,
            r#"{"choices":[{"message":{"audio":{}}}]}"#,
            r#"{"choices":[{"message":{"audio":{"data":123}}}]}"#,
            r#"{"choices":"nope"}"#,
        ];
        for p in payloads {
            let server = MockHttpServer::start([MockResponse::json(200, p)]).await;
            let c = client(server.base_url());
            let err = c
                .synthesize("hi", "v", &SynthesizeOptions::default())
                .await
                .err()
                .expect("expected error");
            assert!(
                matches!(&err, SpeechError::Provider(m) if m.contains("missing choices[0].message.audio.data")),
                "{p} -> {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn invalid_base64_is_provider_error() {
        let server =
            MockHttpServer::start([MockResponse::json(200, audio_json("!!!not-base64!!!"))]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("expected error");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("not valid base64")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn unauthorized_is_provider_error_with_status_and_body() {
        let server = MockHttpServer::start([MockResponse::text(401, "bad api key")]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("expected error");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("401") && m.contains("bad api key") && m.contains("mimo-audio-speech")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn server_error_is_provider_error_with_status_and_body() {
        let server =
            MockHttpServer::start([MockResponse::text(500, "internal boom")]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("expected error");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("500") && m.contains("internal boom")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn dropped_connection_is_transport_error() {
        let server = MockHttpServer::start([MockResponse::drop_connection()]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("expected error");
        assert!(matches!(err, SpeechError::Transport(_)), "{err:?}");
    }
}
