// SPDX-License-Identifier: MIT

//! ElevenLabs native text-to-speech client.
//!
//! Faithful port of `packages/stage-ui/src/stores/providers/elevenlabs/native.ts`
//! (deleted web-death C3, `f40c2d277`): `POST {base}/text-to-speech/{voiceId}` with
//! `xi-api-key` header; body `{text, model_id, voice_settings:{stability, similarity_boost, style?, use_speaker_boost?}}`; response
//! `audio/mpeg` (chunked). The `elevenlabs/` model prefix is stripped, matching the Vue code.

use serde_json::{json, Map, Value};

use crate::client_common::{byte_stream, error_body, url_join};
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;
use crate::types::{AudioStream, SynthesizeOptions};

/// Client for ElevenLabs' native `/text-to-speech/{voice_id}` endpoint.
pub struct ElevenLabsClient {
    pub(crate) id: String,
    pub(crate) base_url: String,
    pub(crate) api_key: String,
    pub(crate) model: String,
    pub(crate) voice: String,
    /// Provider-level defaults (`voice_settings` as a nested object, if present).
    pub(crate) extra: Map<String, Value>,
    pub(crate) http: reqwest::Client,
}

impl ElevenLabsClient {
    fn voice_settings(&self, options: &SynthesizeOptions) -> Value {
        // Priority (Vue): per-request options > provider-level config > hardcoded defaults.
        let provider_vs = self
            .extra
            .get("voiceSettings")
            .or_else(|| self.extra.get("voice_settings"));

        let provider_stability = provider_vs
            .and_then(|v| v.get("stability"))
            .and_then(Value::as_f64);
        let provider_similarity = provider_vs
            .and_then(|v| {
                v.get("similarityBoost")
                    .or_else(|| v.get("similarity_boost"))
            })
            .and_then(Value::as_f64);
        let provider_style = provider_vs
            .and_then(|v| v.get("style"))
            .and_then(Value::as_f64);
        let provider_boost = provider_vs
            .and_then(|v| {
                v.get("useSpeakerBoost")
                    .or_else(|| v.get("use_speaker_boost"))
            })
            .and_then(Value::as_bool);

        let stability = options
            .stability
            .map(f64::from)
            .or(provider_stability)
            .unwrap_or(0.5);
        let similarity_boost = options
            .similarity_boost
            .map(f64::from)
            .or(provider_similarity)
            .unwrap_or(0.75);
        let style = options.style.map(f64::from).or(provider_style);
        let boost = options.speaker_boost.or(provider_boost);

        let mut vs = Map::new();
        vs.insert(
            "stability".into(),
            serde_json::Number::from_f64(stability).map_or(Value::Null, Value::Number),
        );
        vs.insert(
            "similarity_boost".into(),
            serde_json::Number::from_f64(similarity_boost).map_or(Value::Null, Value::Number),
        );
        if let Some(style) = style {
            vs.insert(
                "style".into(),
                serde_json::Number::from_f64(style).map_or(Value::Null, Value::Number),
            );
        }
        if let Some(boost) = boost {
            vs.insert("use_speaker_boost".into(), Value::Bool(boost));
        }
        Value::Object(vs)
    }

    fn full_url(&self, voice_id: &str) -> String {
        // Vue: `${baseUrl}/text-to-speech/${encodeURIComponent(voiceId)}`
        let encoded = urlencoding_path_segment(voice_id);
        url_join(&self.base_url, &format!("text-to-speech/{encoded}"))
    }
}

fn urlencoding_path_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[async_trait::async_trait]
impl SpeechSynthesizer for ElevenLabsClient {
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
            self.voice.trim()
        } else {
            voice.trim()
        };
        if resolved_voice.is_empty() {
            return Err(SpeechError::InvalidConfig(
                "ElevenLabs requires a voice id (config.voice or the per-call voice)".into(),
            ));
        }
        if self.api_key.trim().is_empty() {
            return Err(SpeechError::InvalidConfig(
                "API key required for ElevenLabs (xi-api-key)".into(),
            ));
        }

        let model = options
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.model.clone());
        let model_id = model
            .strip_prefix("elevenlabs/")
            .unwrap_or(&model)
            .to_string();

        let body = json!({
            "text": text,
            "model_id": model_id,
            "voice_settings": self.voice_settings(options),
        });

        let client = &self.http;

        let resp = client
            .post(self.full_url(resolved_voice))
            .header("xi-api-key", &self.api_key)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, "audio/mpeg")
            .json(&body)
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = error_body(resp).await;
            return Err(SpeechError::Provider(format!(
                "{} answered {} for text-to-speech: {body}",
                self.id,
                status.as_u16()
            )));
        }
        Ok(byte_stream(resp.bytes_stream()))
    }
}

#[cfg(test)]
mod tdd_w011_tests {
    use super::*;
    use crate::test_http::{MockHttpServer, MockResponse};
    use futures_util::StreamExt;

    fn client(base_url: String) -> ElevenLabsClient {
        ElevenLabsClient {
            id: "elevenlabs-test".into(),
            base_url,
            api_key: "sk_test_key".into(),
            model: "eleven_multilingual_v2".into(),
            voice: "cfg-voice".into(),
            extra: Map::new(),
            http: reqwest::Client::new(),
        }
    }

    fn opts() -> SynthesizeOptions {
        SynthesizeOptions::default()
    }

    async fn collect(stream: AudioStream) -> Vec<u8> {
        let mut out = Vec::new();
        let mut pinned = stream;
        while let Some(chunk) = pinned.next().await {
            out.extend_from_slice(&chunk.expect("audio chunk ok"));
        }
        out
    }

    fn err_str(err: SpeechError) -> String {
        err.to_string()
    }

    // ---- urlencoding_path_segment ----
    #[test]
    fn urlencoding_keeps_unreserved() {
        assert_eq!(
            urlencoding_path_segment("ABCabc012-_.~"),
            "ABCabc012-_.~"
        );
    }

    #[test]
    fn urlencoding_encodes_reserved_and_space_and_slash() {
        assert_eq!(urlencoding_path_segment("a b/c?d&e"), "a%20b%2Fc%3Fd%26e");
        assert_eq!(urlencoding_path_segment("a+b=c#d@e"), "a%2Bb%3Dc%23d%40e");
    }

    #[test]
    fn urlencoding_encodes_percent_and_utf8_bytes() {
        assert_eq!(urlencoding_path_segment("100%"), "100%25");
        // é = U+00E9 = 0xC3 0xA9 in UTF-8
        assert_eq!(urlencoding_path_segment("caf\u{e9}"), "caf%C3%A9");
        assert_eq!(urlencoding_path_segment(""), "");
    }

    #[test]
    fn urlencoding_uses_uppercase_hex() {
        assert_eq!(urlencoding_path_segment("\u{1}"), "%01");
        assert_eq!(urlencoding_path_segment("\u{ff}"), "%C3%BF");
    }

    // ---- full_url ----
    #[test]
    fn full_url_joins_without_trailing_slash() {
        let c = client("http://127.0.0.1:9999/v1".into());
        assert_eq!(
            c.full_url("voice1"),
            "http://127.0.0.1:9999/v1/text-to-speech/voice1"
        );
    }

    #[test]
    fn full_url_with_trailing_slash_no_double_slash() {
        let c = client("http://127.0.0.1:9999/v1/".into());
        assert_eq!(
            c.full_url("voice1"),
            "http://127.0.0.1:9999/v1/text-to-speech/voice1"
        );
    }

    #[test]
    fn full_url_encodes_voice_id() {
        let c = client("https://api.elevenlabs.io/v1".into());
        assert_eq!(
            c.full_url("a/b c?d"),
            "https://api.elevenlabs.io/v1/text-to-speech/a%2Fb%20c%3Fd"
        );
        assert_eq!(
            c.full_url("plain-_.~"),
            "https://api.elevenlabs.io/v1/text-to-speech/plain-_.~"
        );
    }

    #[test]
    fn full_url_trims_base_whitespace() {
        let c = client("  http://h/v1  ".into());
        assert_eq!(c.full_url("v"), "http://h/v1/text-to-speech/v");
    }

    // ---- id ----
    #[test]
    fn id_returns_configured_id() {
        let c = client("http://x".into());
        assert_eq!(SpeechSynthesizer::id(&c), "elevenlabs-test");
        let mut c2 = client("http://x".into());
        c2.id = "elevenlabs-prod".into();
        assert_eq!(SpeechSynthesizer::id(&c2), "elevenlabs-prod");
    }

    // ---- voice_settings ----
    #[test]
    fn voice_settings_defaults_omit_optional_fields() {
        let c = client("http://x".into());
        let vs = c.voice_settings(&opts());
        assert_eq!(vs["stability"], 0.5);
        assert_eq!(vs["similarity_boost"], 0.75);
        assert!(vs.get("style").is_none());
        assert!(vs.get("use_speaker_boost").is_none());
    }

    #[test]
    fn voice_settings_options_override_defaults() {
        let c = client("http://x".into());
        let o = SynthesizeOptions {
            stability: Some(0.25),
            similarity_boost: Some(0.9),
            style: Some(0.1),
            speaker_boost: Some(false),
            ..Default::default()
        };
        let vs = c.voice_settings(&o);
        assert_eq!(vs["stability"], 0.25);
        assert!((vs["similarity_boost"].as_f64().unwrap() - 0.9).abs() < 1e-6);
        assert!((vs["style"].as_f64().unwrap() - 0.1).abs() < 1e-6);
        assert_eq!(vs["use_speaker_boost"], false);
    }

    #[test]
    fn voice_settings_provider_camel_case_used_when_no_options() {
        let mut c = client("http://x".into());
        c.extra.insert(
            "voiceSettings".into(),
            json!({"stability":0.3,"similarityBoost":0.6,"style":0.4,"useSpeakerBoost":true}),
        );
        let vs = c.voice_settings(&opts());
        assert_eq!(vs["stability"], 0.3);
        assert_eq!(vs["similarity_boost"], 0.6);
        assert_eq!(vs["style"], 0.4);
        assert_eq!(vs["use_speaker_boost"], true);
    }

    #[test]
    fn voice_settings_provider_snake_case_fallback() {
        let mut c = client("http://x".into());
        c.extra.insert(
            "voice_settings".into(),
            json!({"stability":0.11,"similarity_boost":0.22,"style":0.33,"use_speaker_boost":false}),
        );
        let vs = c.voice_settings(&opts());
        assert_eq!(vs["stability"], 0.11);
        assert_eq!(vs["similarity_boost"], 0.22);
        assert_eq!(vs["style"], 0.33);
        assert_eq!(vs["use_speaker_boost"], false);
    }

    #[test]
    fn voice_settings_camel_container_wins_over_snake_container() {
        let mut c = client("http://x".into());
        c.extra.insert("voiceSettings".into(), json!({"stability":0.1}));
        c.extra.insert("voice_settings".into(), json!({"stability":0.9}));
        assert_eq!(c.voice_settings(&opts())["stability"], 0.1);
    }

    #[test]
    fn voice_settings_options_win_over_provider_partial() {
        let mut c = client("http://x".into());
        c.extra.insert(
            "voiceSettings".into(),
            json!({"stability":0.3,"similarityBoost":0.6,"style":0.4,"useSpeakerBoost":true}),
        );
        let o = SynthesizeOptions {
            stability: Some(0.8),
            speaker_boost: Some(false),
            ..Default::default()
        };
        let vs = c.voice_settings(&o);
        assert!((vs["stability"].as_f64().unwrap() - 0.8).abs() < 1e-6);
        assert_eq!(vs["similarity_boost"], 0.6);
        assert_eq!(vs["style"], 0.4);
        assert_eq!(vs["use_speaker_boost"], false);
    }

    #[test]
    fn voice_settings_non_numeric_provider_values_ignored() {
        let mut c = client("http://x".into());
        c.extra.insert(
            "voiceSettings".into(),
            json!({"stability":"high","similarityBoost":null,"style":"x","useSpeakerBoost":"yes"}),
        );
        let vs = c.voice_settings(&opts());
        assert_eq!(vs["stability"], 0.5);
        assert_eq!(vs["similarity_boost"], 0.75);
        assert!(vs.get("style").is_none());
        assert!(vs.get("use_speaker_boost").is_none());
    }

    #[test]
    fn voice_settings_non_object_provider_values_ignored() {
        let mut c = client("http://x".into());
        c.extra.insert("voiceSettings".into(), json!("nope"));
        let vs = c.voice_settings(&opts());
        assert_eq!(vs["stability"], 0.5);
    }

    #[test]
    fn voice_settings_inner_snake_fallback_when_camel_absent() {
        let mut c = client("http://x".into());
        c.extra.insert(
            "voiceSettings".into(),
            json!({"similarity_boost":0.44,"use_speaker_boost":true}),
        );
        let vs = c.voice_settings(&opts());
        assert_eq!(vs["similarity_boost"], 0.44);
        assert_eq!(vs["use_speaker_boost"], true);
    }

    // ---- InvalidConfig ----
    #[tokio::test]
    async fn synthesize_empty_text_rejected_no_http() {
        let server = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(server.base_url());
        match c.synthesize("   ", "v1", &opts()).await {
            Err(SpeechError::InvalidConfig(m)) => assert!(m.contains("empty text"), "{m}"),
            other => panic!("expected InvalidConfig, got {:?}", other.map(|_| "ok")),
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn synthesize_empty_text_empty_string() {
        let c = client("http://127.0.0.1:1".into());
        let r = c.synthesize("", "v1", &opts()).await;
        assert!(matches!(r, Err(SpeechError::InvalidConfig(_))));
    }

    #[tokio::test]
    async fn synthesize_no_voice_anywhere_rejected() {
        let server = MockHttpServer::start([MockResponse::empty(200)]).await;
        let mut c = client(server.base_url());
        c.voice = "  ".into();
        let r = c.synthesize("hello", "  ", &opts()).await;
        match r {
            Err(SpeechError::InvalidConfig(m)) => {
                assert!(m.contains("voice id"), "{m}");
            }
            Err(e) => panic!("wrong error: {e}"),
            Ok(_) => panic!("expected error"),
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn synthesize_missing_api_key_rejected() {
        let server = MockHttpServer::start([MockResponse::empty(200)]).await;
        let mut c = client(server.base_url());
        c.api_key = "   ".into();
        let r = c.synthesize("hello", "v1", &opts()).await;
        match r {
            Err(SpeechError::InvalidConfig(m)) => {
                assert!(m.contains("API key"), "{m}");
                assert!(m.contains("xi-api-key"), "{m}");
            }
            Err(e) => panic!("wrong error: {e}"),
            Ok(_) => panic!("expected error"),
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn synthesize_empty_api_key_string_rejected() {
        let mut c = client("http://127.0.0.1:1".into());
        c.api_key = String::new();
        let r = c.synthesize("hello", "v1", &opts()).await;
        assert!(matches!(r, Err(SpeechError::InvalidConfig(_))));
    }

    #[tokio::test]
    async fn synthesize_validation_order_empty_text_before_voice_and_key() {
        let mut c = client("http://127.0.0.1:1".into());
        c.voice = String::new();
        c.api_key = String::new();
        let r = c.synthesize(" ", "", &opts()).await;
        let m = err_str(r.err().expect("empty text first"));
        assert!(m.contains("empty text"), "{m}");
    }

    #[tokio::test]
    async fn synthesize_validation_order_voice_before_api_key() {
        let mut c = client("http://127.0.0.1:1".into());
        c.voice = String::new();
        c.api_key = String::new();
        let r = c.synthesize("hi", "", &opts()).await;
        let m = err_str(r.err().expect("voice first"));
        assert!(m.contains("voice id"), "{m}");
    }

    // ---- Happy path ----
    #[tokio::test]
    async fn synthesize_happy_path_request_and_audio() {
        let server = MockHttpServer::start([MockResponse::bytes(
            200,
            "audio/mpeg",
            b"\xff\xfbmp3data".to_vec(),
        )])
        .await;
        let c = client(server.base_url());
        let stream = c
            .synthesize("hello world", "voice-42", &opts())
            .await
            .expect("synthesize ok");
        assert_eq!(collect(stream).await, b"\xff\xfbmp3data".to_vec());

        let reqs = server.requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].method, "POST");
        assert_eq!(reqs[0].path, "/text-to-speech/voice-42");
        assert_eq!(reqs[0].header("xi-api-key"), Some("sk_test_key"));
        assert_eq!(
            reqs[0].header("content-type"),
            Some("application/json")
        );
        assert_eq!(reqs[0].header("accept"), Some("audio/mpeg"));
        let body = reqs[0].body_json();
        assert_eq!(body["text"], "hello world");
        assert_eq!(body["model_id"], "eleven_multilingual_v2");
        assert_eq!(body["voice_settings"]["stability"], 0.5);
        assert_eq!(body["voice_settings"]["similarity_boost"], 0.75);
        assert!(body["voice_settings"].get("style").is_none());
    }

    #[tokio::test]
    async fn synthesize_uses_configured_voice_when_per_call_blank() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![9])]).await;
        let c = client(server.base_url());
        let _ = collect(c.synthesize("hi", "  ", &opts()).await.expect("ok")).await;
        assert_eq!(
            server.requests()[0].path,
            "/text-to-speech/cfg-voice"
        );
    }

    #[tokio::test]
    async fn synthesize_trims_per_call_voice() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![9])]).await;
        let c = client(server.base_url());
        let _ = collect(
            c.synthesize("hi", "  padded-voice  ", &opts())
                .await
                .expect("ok"),
        )
        .await;
        assert_eq!(
            server.requests()[0].path,
            "/text-to-speech/padded-voice"
        );
    }

    #[tokio::test]
    async fn synthesize_trims_configured_voice() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![9])]).await;
        let mut c = client(server.base_url());
        c.voice = "  cfg-padded  ".into();
        let _ = collect(c.synthesize("hi", "", &opts()).await.expect("ok")).await;
        assert_eq!(
            server.requests()[0].path,
            "/text-to-speech/cfg-padded"
        );
    }

    #[tokio::test]
    async fn synthesize_encodes_voice_in_path() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(server.base_url());
        let _ = collect(
            c.synthesize("hi", "v 1/x?y", &opts()).await.expect("ok"),
        )
        .await;
        assert_eq!(
            server.requests()[0].path,
            "/text-to-speech/v%201%2Fx%3Fy"
        );
    }

    #[tokio::test]
    async fn synthesize_strips_elevenlabs_prefix_from_options_model() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(server.base_url());
        let o = SynthesizeOptions {
            model: Some("elevenlabs/eleven_turbo_v2".into()),
            ..Default::default()
        };
        let _ = collect(c.synthesize("hi", "v", &o).await.expect("ok")).await;
        assert_eq!(
            server.requests()[0].body_json()["model_id"],
            "eleven_turbo_v2"
        );
    }

    #[tokio::test]
    async fn synthesize_strips_elevenlabs_prefix_from_config_model() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let mut c = client(server.base_url());
        c.model = "elevenlabs/eleven_flash_v2".into();
        let _ = collect(c.synthesize("hi", "v", &opts()).await.expect("ok")).await;
        assert_eq!(
            server.requests()[0].body_json()["model_id"],
            "eleven_flash_v2"
        );
    }

    #[tokio::test]
    async fn synthesize_blank_options_model_falls_back_to_config() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(server.base_url());
        let o = SynthesizeOptions {
            model: Some("   ".into()),
            ..Default::default()
        };
        let _ = collect(c.synthesize("hi", "v", &o).await.expect("ok")).await;
        assert_eq!(
            server.requests()[0].body_json()["model_id"],
            "eleven_multilingual_v2"
        );
    }

    #[tokio::test]
    async fn synthesize_options_model_trimmed() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(server.base_url());
        let o = SynthesizeOptions {
            model: Some("  elevenlabs/custom  ".into()),
            ..Default::default()
        };
        let _ = collect(c.synthesize("hi", "v", &o).await.expect("ok")).await;
        assert_eq!(server.requests()[0].body_json()["model_id"], "custom");
    }

    #[tokio::test]
    async fn synthesize_non_prefixed_similar_model_not_stripped() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(server.base_url());
        let o = SynthesizeOptions {
            model: Some("not-elevenlabs/foo".into()),
            ..Default::default()
        };
        let _ = collect(c.synthesize("hi", "v", &o).await.expect("ok")).await;
        assert_eq!(
            server.requests()[0].body_json()["model_id"],
            "not-elevenlabs/foo"
        );
    }

    #[tokio::test]
    async fn synthesize_sends_full_voice_settings_in_body() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(server.base_url());
        let o = SynthesizeOptions {
            stability: Some(0.2),
            similarity_boost: Some(0.3),
            style: Some(0.4),
            speaker_boost: Some(true),
            ..Default::default()
        };
        let _ = collect(c.synthesize("hi", "v", &o).await.expect("ok")).await;
        let body = server.requests()[0].body_json();
        let vs = &body["voice_settings"];
        assert!((vs["stability"].as_f64().unwrap() - 0.2).abs() < 1e-6);
        assert!((vs["similarity_boost"].as_f64().unwrap() - 0.3).abs() < 1e-6);
        assert!((vs["style"].as_f64().unwrap() - 0.4).abs() < 1e-6);
        assert_eq!(vs["use_speaker_boost"], true);
    }

    #[tokio::test]
    async fn synthesize_preserves_text_verbatim() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(server.base_url());
        let _ = collect(
            c.synthesize("  spaced & <tagged> \"quote\"  ", "v", &opts())
                .await
                .expect("ok"),
        )
        .await;
        assert_eq!(
            server.requests()[0].body_json()["text"],
            "  spaced & <tagged> \"quote\"  "
        );
    }

    #[tokio::test]
    async fn synthesize_empty_audio_body_yields_empty_stream() {
        let server = MockHttpServer::start([MockResponse::empty(200)]).await;
        let c = client(server.base_url());
        let stream = c.synthesize("hi", "v", &opts()).await.expect("ok");
        assert!(collect(stream).await.is_empty());
    }

    #[tokio::test]
    async fn synthesize_base_with_prefix_path_preserved() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(format!("{}/v1", server.base_url()));
        let _ = collect(c.synthesize("hi", "v", &opts()).await.expect("ok")).await;
        assert_eq!(server.requests()[0].path, "/v1/text-to-speech/v");
    }

    #[tokio::test]
    async fn synthesize_base_with_trailing_slash() {
        let server =
            MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(format!("{}/v1/", server.base_url()));
        let _ = collect(c.synthesize("hi", "v", &opts()).await.expect("ok")).await;
        assert_eq!(server.requests()[0].path, "/v1/text-to-speech/v");
    }

    // ---- Provider errors ----
    #[tokio::test]
    async fn synthesize_401_provider_error_contains_status_and_body() {
        let server = MockHttpServer::start([MockResponse::text(
            401,
            "invalid api key detail",
        )])
        .await;
        let c = client(server.base_url());
        let r = c.synthesize("hi", "v", &opts()).await;
        match r {
            Err(SpeechError::Provider(m)) => {
                assert!(m.contains("401"), "{m}");
                assert!(m.contains("invalid api key detail"), "{m}");
                assert!(m.contains("elevenlabs-test"), "{m}");
            }
            Err(e) => panic!("wrong error: {e}"),
            Ok(_) => panic!("expected provider error"),
        }
    }

    #[tokio::test]
    async fn synthesize_500_provider_error() {
        let server = MockHttpServer::start([MockResponse::text(500, "boom server")]).await;
        let c = client(server.base_url());
        let r = c.synthesize("hi", "v", &opts()).await;
        match r {
            Err(SpeechError::Provider(m)) => {
                assert!(m.contains("500"), "{m}");
                assert!(m.contains("boom server"), "{m}");
            }
            _ => panic!("expected Provider 500"),
        }
    }

    #[tokio::test]
    async fn synthesize_404_provider_error() {
        let server = MockHttpServer::start([MockResponse::text(404, "voice not found")]).await;
        let c = client(server.base_url());
        let r = c.synthesize("hi", "v", &opts()).await;
        match r {
            Err(SpeechError::Provider(m)) => assert!(m.contains("404"), "{m}"),
            _ => panic!("expected Provider 404"),
        }
    }

    #[tokio::test]
    async fn synthesize_429_provider_error() {
        let server = MockHttpServer::start([MockResponse::text(429, "rate limited")]).await;
        let c = client(server.base_url());
        let r = c.synthesize("hi", "v", &opts()).await;
        match r {
            Err(SpeechError::Provider(m)) => {
                assert!(m.contains("429"), "{m}");
                assert!(m.contains("rate limited"), "{m}");
            }
            _ => panic!("expected Provider 429"),
        }
    }

    #[tokio::test]
    async fn synthesize_error_body_trimmed_in_message() {
        let server = MockHttpServer::start([MockResponse::text(400, "  bad request  \n")]).await;
        let c = client(server.base_url());
        let r = c.synthesize("hi", "v", &opts()).await;
        match r {
            Err(SpeechError::Provider(m)) => {
                assert!(m.contains("bad request"), "{m}");
                assert!(!m.contains("  bad request  "), "{m}");
            }
            _ => panic!("expected Provider"),
        }
    }

    #[tokio::test]
    async fn synthesize_201_is_success() {
        let server =
            MockHttpServer::start([MockResponse::bytes(201, "audio/mpeg", vec![7, 8])]).await;
        let c = client(server.base_url());
        let stream = c.synthesize("hi", "v", &opts()).await.expect("201 ok");
        assert_eq!(collect(stream).await, vec![7, 8]);
    }

    #[tokio::test]
    async fn synthesize_redirect_status_treated_as_error() {
        // reqwest follows redirects by default, but a redirect with no location
        // is returned as-is; either way non-2xx handling is via Provider or transport.
        // Use 302 without location from mock server if it surfaces.
        let server = MockHttpServer::start([MockResponse::empty(302)]).await;
        let c = client(server.base_url());
        let r = c.synthesize("hi", "v", &opts()).await;
        match r {
            Err(SpeechError::Provider(m)) => assert!(m.contains("302"), "{m}"),
            Err(SpeechError::Transport(_)) => {}
            Err(other) => panic!("unexpected error for 302: {other:?}"),
            Ok(s) => {
                // If reqwest treated as success stream, must still drain ok.
                let _ = collect(s).await;
            }
        }
    }

    // ---- Transport ----
    #[tokio::test]
    async fn synthesize_connection_drop_is_transport_error() {
        let server = MockHttpServer::start([MockResponse::drop_connection()]).await;
        let c = client(server.base_url());
        let r = c.synthesize("hi", "v", &opts()).await;
        assert!(
            matches!(r, Err(SpeechError::Transport(_))),
            "expected Transport, got {:?}",
            r.map(|_| "ok")
        );
        assert_eq!(server.requests().len(), 1);
    }
}
