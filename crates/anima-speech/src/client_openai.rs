// SPDX-License-Identifier: MIT

//! OpenAI-compatible `POST {base}/audio/speech` client.
//!
//! Port of the xsai `generateSpeech` path used by the Vue registry for:
//! `openai-audio-speech`, `openai-compatible-audio-speech`, `comet-api-speech`,
//! `xai-audio-speech`, `airi-audio-server`, `chatterbox`, `index-tts-vllm`
//! (Index-TTS really is called through this path by the Vue code —
//! `{base}/tts/audio/speech` — there is no `/synthesize` in the repo or manifest).
//!
//! Body: `{ model, input, voice, speed?, response_format?, ...extra }`.
//! Headers: `Authorization: Bearer <key>` when a key is present.
//! Response: raw audio bytes (mp3 by default on OpenAI; whatever the server sends otherwise).

use serde_json::{Map, Value};

use crate::client_common::{byte_stream, error_body, merge_remote_extra, url_join};
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;
use crate::types::{AudioStream, SynthesizeOptions};

/// Client for the OpenAI-compatible speech endpoint.
pub struct OpenAiSpeechClient {
    pub(crate) id: String,
    pub(crate) base_url: String,
    pub(crate) api_key: Option<String>,
    pub(crate) model: String,
    pub(crate) voice: String,
    pub(crate) extra: Map<String, Value>,
    pub(crate) http: reqwest::Client,
}

impl OpenAiSpeechClient {
    fn full_url(&self) -> String {
        url_join(&self.base_url, "audio/speech")
    }

    fn build_body(&self, text: &str, voice: &str, options: &SynthesizeOptions) -> Value {
        let model = options
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.model.clone());

        let mut body = Map::new();
        body.insert("model".into(), Value::String(model));
        body.insert("input".into(), Value::String(text.to_string()));
        let resolved_voice = if voice.trim().is_empty() {
            self.voice.trim()
        } else {
            voice.trim()
        };
        if !resolved_voice.is_empty() {
            body.insert("voice".into(), Value::String(resolved_voice.to_string()));
        }
        if let Some(speed) = options.speed {
            body.insert(
                "speed".into(),
                serde_json::Number::from_f64(f64::from(speed)).map_or(Value::Null, Value::Number),
            );
        }
        if let Some(format) = options.response_format {
            body.insert(
                "response_format".into(),
                Value::String(format.as_str().into()),
            );
        }
        // Typed fields win over config, then per-call extensions.
        merge_remote_extra(&mut body, &self.extra);
        merge_remote_extra(&mut body, &options.extra);
        Value::Object(body)
    }
}

#[async_trait::async_trait]
impl SpeechSynthesizer for OpenAiSpeechClient {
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

        let client = &self.http;

        let mut request = client
            .post(self.full_url())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(&self.build_body(text, voice, options));
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }

        let resp = request.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let body = error_body(resp).await;
            return Err(SpeechError::Provider(format!(
                "{} answered {} for audio/speech: {body}",
                self.id,
                status.as_u16()
            )));
        }
        Ok(byte_stream(resp.bytes_stream()))
    }
}

#[cfg(test)]
mod tdd_w015_tests {
    use super::*;
    use crate::error::SpeechError;
    use crate::synth::SpeechSynthesizer;
    use crate::test_http::{MockHttpServer, MockResponse};
    use crate::types::{AudioFormat, SynthesizeOptions};
    use futures_util::StreamExt;
    use serde_json::{json, Map};

    fn make_client(base_url: String) -> OpenAiSpeechClient {
        OpenAiSpeechClient {
            id: "openai-test".into(),
            base_url,
            api_key: Some("sk-test-key".into()),
            model: "tts-1".into(),
            voice: "alloy".into(),
            extra: Map::new(),
            http: reqwest::Client::new(),
        }
    }

    fn client_with(mut c: OpenAiSpeechClient, extra: Map<String, Value>) -> OpenAiSpeechClient {
        c.extra = extra;
        c
    }

    async fn collect(mut stream: crate::types::AudioStream) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk.expect("audio chunk"));
        }
        out
    }

    // ---- id / full_url ----

    #[tokio::test]
    async fn id_returns_configured_id() {
        let c = make_client("https://api.example.com/v1".into());
        assert_eq!(c.id(), "openai-test");
        let server = MockHttpServer::start([MockResponse::text(503, "busy")]).await;
        let c = make_client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("503 must not produce audio");
        let SpeechError::Provider(message) = err else {
            panic!("expected provider error");
        };
        assert!(
            message.contains("openai-test answered 503 for audio/speech"),
            "{message}"
        );
    }

    #[test]
    fn full_url_without_trailing_slash() {
        let c = make_client("https://api.example.com/v1".into());
        assert_eq!(c.full_url(), "https://api.example.com/v1/audio/speech");
    }

    #[test]
    fn full_url_with_trailing_slash_no_double() {
        let c = make_client("https://api.example.com/v1/".into());
        assert_eq!(c.full_url(), "https://api.example.com/v1/audio/speech");
    }

    #[test]
    fn full_url_trims_whitespace_around_base() {
        let c = make_client("  https://api.example.com/v1  ".into());
        assert_eq!(c.full_url(), "https://api.example.com/v1/audio/speech");
    }

    #[test]
    fn full_url_preserves_prefix_path() {
        let c = make_client("https://host/tts/audio".into());
        assert_eq!(c.full_url(), "https://host/tts/audio/audio/speech");
    }

    // ---- build_body: model ----
    #[test]
    fn build_body_defaults_model_input_voice() {
        let c = make_client("https://x".into());
        let b = c.build_body("hello", "nova", &SynthesizeOptions::default());
        assert_eq!(b["model"], json!("tts-1"));
        assert_eq!(b["input"], json!("hello"));
        assert_eq!(b["voice"], json!("nova"));
        assert!(b.get("speed").is_none());
        assert!(b.get("response_format").is_none());
    }

    #[test]
    fn build_body_model_override_trimmed() {
        let c = make_client("https://x".into());
        let opts = SynthesizeOptions {
            model: Some(" tts-1-hd ".into()),
            ..Default::default()
        };
        assert_eq!(c.build_body("hi", "v", &opts)["model"], json!("tts-1-hd"));
    }

    #[test]
    fn build_body_blank_model_override_falls_back() {
        let c = make_client("https://x".into());
        for m in ["", "   "] {
            let opts = SynthesizeOptions {
                model: Some(m.into()),
                ..Default::default()
            };
            assert_eq!(
                c.build_body("hi", "v", &opts)["model"],
                json!("tts-1"),
                "model={m:?}"
            );
        }
    }

    // ---- build_body: voice ----
    #[test]
    fn build_body_blank_voice_falls_back_to_configured() {
        let c = make_client("https://x".into());
        for v in ["", "  "] {
            assert_eq!(
                c.build_body("hi", v, &SynthesizeOptions::default())["voice"],
                json!("alloy")
            );
        }
    }

    #[test]
    fn build_body_voice_trimmed() {
        let c = make_client("https://x".into());
        assert_eq!(
            c.build_body("hi", "  echo  ", &SynthesizeOptions::default())["voice"],
            json!("echo")
        );
    }

    #[test]
    fn build_body_omits_voice_when_both_empty() {
        let mut c = make_client("https://x".into());
        c.voice = "  ".into();
        let b = c.build_body("hi", "", &SynthesizeOptions::default());
        assert!(b.get("voice").is_none());
        assert_eq!(b["input"], json!("hi"));
    }

    #[test]
    fn build_body_configured_voice_trimmed_on_fallback() {
        let mut c = make_client("https://x".into());
        c.voice = "  shimmer ".into();
        assert_eq!(
            c.build_body("hi", "", &SynthesizeOptions::default())["voice"],
            json!("shimmer")
        );
    }

    // ---- build_body: speed / format ----
    #[test]
    fn build_body_speed_and_format_serialized() {
        let c = make_client("https://x".into());
        let opts = SynthesizeOptions {
            speed: Some(1.5),
            response_format: Some(AudioFormat::Opus),
            ..Default::default()
        };
        let b = c.build_body("hi", "v", &opts);
        assert_eq!(b["speed"], json!(1.5));
        assert_eq!(b["response_format"], json!("opus"));
    }

    #[test]
    fn build_body_all_response_formats() {
        let c = make_client("https://x".into());
        for (fmt, tag) in [
            (AudioFormat::Mp3, "mp3"),
            (AudioFormat::Aac, "aac"),
            (AudioFormat::Flac, "flac"),
            (AudioFormat::Wav, "wav"),
            (AudioFormat::Pcm, "pcm"),
        ] {
            let opts = SynthesizeOptions {
                response_format: Some(fmt),
                ..Default::default()
            };
            assert_eq!(
                c.build_body("hi", "v", &opts)["response_format"],
                json!(tag)
            );
        }
    }

    #[test]
    fn build_body_speed_zero_and_negative_pass_through() {
        let c = make_client("https://x".into());
        let opts = SynthesizeOptions {
            speed: Some(0.0),
            ..Default::default()
        };
        assert_eq!(c.build_body("hi", "v", &opts)["speed"], json!(0.0));
        let opts = SynthesizeOptions {
            speed: Some(-0.5),
            ..Default::default()
        };
        assert_eq!(c.build_body("hi", "v", &opts)["speed"], json!(-0.5));
    }

    #[test]
    fn build_body_nan_speed_becomes_null() {
        let c = make_client("https://x".into());
        let opts = SynthesizeOptions {
            speed: Some(f32::NAN),
            ..Default::default()
        };
        assert_eq!(c.build_body("hi", "v", &opts)["speed"], Value::Null);
    }

    #[test]
    fn build_body_infinite_speed_becomes_null() {
        let c = make_client("https://x".into());
        for s in [f32::INFINITY, f32::NEG_INFINITY] {
            let opts = SynthesizeOptions {
                speed: Some(s),
                ..Default::default()
            };
            assert_eq!(c.build_body("hi", "v", &opts)["speed"], Value::Null);
        }
    }

    // ---- build_body: extra merging ----
    #[test]
    fn build_body_typed_fields_win_over_config_extra() {
        let mut extra = Map::new();
        extra.insert("model".into(), json!("evil-model"));
        extra.insert("voice".into(), json!("evil-voice"));
        extra.insert("speed".into(), json!(9.0));
        let c = client_with(make_client("https://x".into()), extra);
        let opts = SynthesizeOptions {
            speed: Some(2.0),
            ..Default::default()
        };
        let b = c.build_body("hi", "real", &opts);
        assert_eq!(b["model"], json!("tts-1"));
        assert_eq!(b["voice"], json!("real"));
        assert_eq!(b["speed"], json!(2.0));
    }

    #[test]
    fn build_body_config_extra_passthrough_and_blocklist() {
        let mut extra = Map::new();
        extra.insert("instructions".into(), json!("speak softly"));
        extra.insert("extra".into(), json!("nope"));
        extra.insert("game_key".into(), json!("secret"));
        extra.insert("secret_access_key".into(), json!("secret"));
        extra.insert("region".into(), json!("us-east-1"));
        let c = client_with(make_client("https://x".into()), extra);
        let b = c.build_body("hi", "v", &SynthesizeOptions::default());
        assert_eq!(b["instructions"], json!("speak softly"));
        for blocked in ["extra", "game_key", "secret_access_key", "region"] {
            assert!(b.get(blocked).is_none(), "blocked key leaked: {blocked}");
        }
    }

    #[test]
    fn build_body_options_extra_merged_after_config_extra() {
        let mut cfg_extra = Map::new();
        cfg_extra.insert("language".into(), json!("en"));
        cfg_extra.insert("shared".into(), json!("from-config"));
        let c = client_with(make_client("https://x".into()), cfg_extra);
        let mut opts = SynthesizeOptions::default();
        opts.extra.insert("shared".into(), json!("from-options"));
        opts.extra.insert("lang_only_opt".into(), json!(42));
        let b = c.build_body("hi", "v", &opts);
        assert_eq!(b["language"], json!("en"));
        assert_eq!(
            b["shared"],
            json!("from-config"),
            "config extra inserted first wins via entry().or_insert"
        );
        assert_eq!(b["lang_only_opt"], json!(42));
    }

    #[test]
    fn per_call_extras_cannot_reintroduce_account_secrets() {
        let client = make_client("https://example.invalid".into());
        let mut options = SynthesizeOptions::default();
        options
            .extra
            .insert("secret_access_key".into(), json!("private"));
        options.extra.insert("game_key".into(), json!("private"));
        options
            .extra
            .insert("extra_body".into(), json!({"app": {"token": "private"}}));
        let body = client.build_body("hi", "v", &options);
        assert!(!body.to_string().contains("private"));
        options
            .extra
            .insert("extra_body".into(), json!({"sample_rate": 24000}));
        assert_eq!(
            client.build_body("hi", "v", &options)["extra_body"]["sample_rate"],
            24000
        );
    }

    #[test]
    fn build_body_options_extra_cannot_shadow_typed_fields() {
        let c = make_client("https://x".into());
        let mut opts = SynthesizeOptions::default();
        opts.extra.insert("model".into(), json!("shadow"));
        opts.extra.insert("input".into(), json!("shadow"));
        let b = c.build_body("real-text", "v", &opts);
        assert_eq!(b["model"], json!("tts-1"));
        assert_eq!(b["input"], json!("real-text"));
    }

    #[test]
    fn build_body_preserves_text_verbatim() {
        let c = make_client("https://x".into());
        let b = c.build_body("  spaced \n text  ", "v", &SynthesizeOptions::default());
        assert_eq!(b["input"], json!("  spaced \n text  "));
    }

    #[test]
    fn build_body_ignores_unsupported_typed_fields() {
        let c = make_client("https://x".into());
        let opts = SynthesizeOptions {
            pitch: Some(1.0),
            intonation: Some(0.5),
            volume: Some(0.5),
            ..Default::default()
        };
        let b = c.build_body("hi", "v", &opts);
        for k in ["pitch", "intonation", "volume"] {
            assert!(b.get(k).is_none(), "unsupported field leaked: {k}");
        }
    }

    // ---- synthesize: validation ----
    #[tokio::test]
    async fn synthesize_empty_text_invalid_config_no_request() {
        let server = MockHttpServer::start([] as [MockResponse; 0]).await;
        let c = make_client(server.base_url());
        for text in ["", "   ", "\n\t "] {
            let err = c
                .synthesize(text, "v", &SynthesizeOptions::default())
                .await
                .err()
                .expect("empty text must error");
            assert!(
                matches!(&err, SpeechError::InvalidConfig(m) if m.contains("empty")),
                "got: {err:?}"
            );
        }
        assert!(server.requests().is_empty());
    }

    // ---- synthesize: happy path ----
    #[tokio::test]
    async fn synthesize_happy_path_bearer_auth_and_body() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1, 2, 3, 4])]).await;
        let c = make_client(server.base_url());
        let opts = SynthesizeOptions {
            speed: Some(1.25),
            response_format: Some(AudioFormat::Mp3),
            ..Default::default()
        };
        let audio = collect(
            c.synthesize("hello world", "nova", &opts)
                .await
                .expect("synthesize ok"),
        )
        .await;
        assert_eq!(audio, vec![1, 2, 3, 4]);
        let reqs = server.requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].method, "POST");
        assert_eq!(reqs[0].path, "/audio/speech");
        assert_eq!(reqs[0].header("Authorization"), Some("Bearer sk-test-key"));
        assert_eq!(reqs[0].header("Content-Type"), Some("application/json"));
        let body = reqs[0].body_json();
        assert_eq!(body["model"], json!("tts-1"));
        assert_eq!(body["input"], json!("hello world"));
        assert_eq!(body["voice"], json!("nova"));
        assert_eq!(body["speed"], json!(1.25));
        assert_eq!(body["response_format"], json!("mp3"));
    }

    #[tokio::test]
    async fn synthesize_without_api_key_omits_auth_header() {
        let server = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![9])]).await;
        let mut c = make_client(server.base_url());
        c.api_key = None;
        let audio = collect(
            c.synthesize("hi", "", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        assert_eq!(audio, vec![9]);
        let reqs = server.requests();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].header("Authorization").is_none());
        assert_eq!(
            reqs[0].body_json()["voice"],
            json!("alloy"),
            "fallback voice used"
        );
    }

    #[tokio::test]
    async fn synthesize_empty_api_key_still_sends_bearer() {
        let server = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![7])]).await;
        let mut c = make_client(server.base_url());
        c.api_key = Some(String::new());
        let _ = collect(
            c.synthesize("hi", "v", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        assert_eq!(server.requests()[0].header("Authorization"), Some("Bearer"));
    }

    #[tokio::test]
    async fn synthesize_base_url_with_trailing_slash_and_prefix() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/wav", vec![5, 6])]).await;
        let c = make_client(format!("{}/", server.base_url()));
        let audio = collect(
            c.synthesize("hi", "v", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        assert_eq!(audio, vec![5, 6]);
        assert_eq!(server.requests()[0].path, "/audio/speech");
    }

    #[tokio::test]
    async fn synthesize_empty_audio_body_yields_empty_stream() {
        let server = MockHttpServer::start([MockResponse::empty(200)]).await;
        let c = make_client(server.base_url());
        let audio = collect(
            c.synthesize("hi", "v", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        assert!(audio.is_empty());
    }

    #[tokio::test]
    async fn synthesize_model_override_and_extra_on_wire() {
        let server = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![3])]).await;
        let mut cfg_extra = Map::new();
        cfg_extra.insert("instructions".into(), json!("whisper"));
        cfg_extra.insert("region".into(), json!("blocked"));
        cfg_extra.insert("extra_json".into(), json!({
            "secret_access_key": "private-config",
            "region": "eu",
            "layers": [
                {"awsAccessKeyId": "private-id", "maxTokens": 256},
                [{"headers": {"AUTHORIZATION": "private-auth", "X-Api-Key": "private-key", "x-region": "eu"}}],
                null, 7
            ]
        }));
        let c = client_with(make_client(server.base_url()), cfg_extra);
        let mut opts = SynthesizeOptions {
            model: Some("tts-1-hd".into()),
            ..Default::default()
        };
        opts.extra.insert("language".into(), json!("fr"));
        opts.extra.insert(
            "extra_body".into(),
            json!({
                "app": {"token": "private-token", "mode": "narration"},
                "voices": [{"accessToken": "private-access", "gain": 1.5}],
                "sample_rate": 24000
            }),
        );
        let _ = collect(c.synthesize("bonjour", "", &opts).await.expect("ok")).await;
        let requests = server.requests();
        assert_eq!(
            requests[0].header("Authorization"),
            Some("Bearer sk-test-key")
        );
        assert!(!requests[0].body_text().contains("private-"));
        let body = requests[0].body_json();
        assert_eq!(
            body["extra_json"],
            json!({
                "region": "eu",
                "layers": [{"maxTokens": 256}, [{"headers": {"x-region": "eu"}}], null, 7]
            })
        );
        assert_eq!(
            body["extra_body"],
            json!({
                "app": {"mode": "narration"}, "voices": [{"gain": 1.5}], "sample_rate": 24000
            })
        );
        assert_eq!(body["model"], json!("tts-1-hd"));
        assert_eq!(body["instructions"], json!("whisper"));
        assert_eq!(body["language"], json!("fr"));
        assert!(body.get("region").is_none());
    }

    // ---- synthesize: HTTP errors ----
    #[tokio::test]
    async fn synthesize_401_provider_error_with_body() {
        let server =
            MockHttpServer::start([MockResponse::json(401, r#"{"error":"bad key"}"#)]).await;
        let c = make_client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("401 must error");
        let msg = err.to_string();
        assert!(msg.contains("401"), "status in msg: {msg}");
        assert!(msg.contains("openai-test"), "id in msg: {msg}");
        assert!(msg.contains("bad key"), "body in msg: {msg}");
        assert!(matches!(err, SpeechError::Provider(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn synthesize_500_provider_error() {
        let server = MockHttpServer::start([MockResponse::text(500, "internal boom")]).await;
        let c = make_client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("500 must error");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("500") && m.contains("internal boom")),
            "got: {err:?}"
        );
    }

    #[tokio::test]
    async fn synthesize_404_and_429_provider_error() {
        // enqueue two scripted responses; FIFO order
        let server = MockHttpServer::start([
            MockResponse::text(404, "no model"),
            MockResponse::text(429, "slow down"),
        ])
        .await;
        let c = make_client(server.base_url());
        let e1 = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("404");
        assert!(
            matches!(&e1, SpeechError::Provider(m) if m.contains("404") && m.contains("no model")),
            "{e1:?}"
        );
        let e2 = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("429");
        assert!(
            matches!(&e2, SpeechError::Provider(m) if m.contains("429") && m.contains("slow down")),
            "{e2:?}"
        );
        assert_eq!(server.requests().len(), 2);
    }

    #[tokio::test]
    async fn synthesize_error_body_truncated_and_trimmed() {
        let long = "x".repeat(600);
        let server = MockHttpServer::start([MockResponse::text(400, format!("  {long}  "))]).await;
        let c = make_client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("400");
        // error_body trims and truncates at 512 chars + ellipsis; Provider may contain the ellipsis char
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("400") && m.chars().count() < 600),
            "got len={:?}",
            if let SpeechError::Provider(m) = &err {
                m.chars().count()
            } else {
                0
            }
        );
        let expected = format!(
            "openai-test answered 400 for audio/speech: {}…",
            "x".repeat(512)
        );
        assert!(
            matches!(&err, SpeechError::Provider(m) if m == &expected),
            "expected exact trimmed response prefix and ellipsis, got: {err:?}"
        );
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].path, "/audio/speech");
        assert_eq!(
            requests[0].header("Authorization"),
            Some("Bearer sk-test-key")
        );
        assert_eq!(requests[0].header("Content-Type"), Some("application/json"));
        assert_eq!(
            requests[0].body_json(),
            json!({"model": "tts-1", "input": "hi", "voice": "v"})
        );
    }

    #[tokio::test]
    async fn synthesize_redirect_3xx_is_provider_error() {
        let server = MockHttpServer::start([MockResponse::empty(302)]).await;
        let c = make_client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("3xx not success");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("302")),
            "got: {err:?}"
        );
    }

    #[tokio::test]
    async fn synthesize_drop_connection_transport_error() {
        let server = MockHttpServer::start([MockResponse::drop_connection()]).await;
        let c = make_client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("drop must error");
        assert!(
            matches!(err, SpeechError::Transport(_)),
            "expected Transport, got: {err:?}"
        );
    }

    #[tokio::test]
    async fn synthesize_unreachable_port_transport_error() {
        // Start then drop server to get a closed loopback port promptly.
        let url = {
            let s = MockHttpServer::start([] as [MockResponse; 0]).await;
            s.base_url()
        };
        let c = make_client(url);
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("unreachable must error");
        assert!(matches!(err, SpeechError::Transport(_)), "got: {err:?}");
    }
}
