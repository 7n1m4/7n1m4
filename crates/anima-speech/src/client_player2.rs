// SPDX-License-Identifier: MIT

//! Player2 localhost speech endpoint.
//!
//! Faithful port of `@xsai-ext/providers/special/create#createPlayer2`
//! (`node_modules/@xsai-ext/providers/dist/player2-D788vRq_.js`):
//!
//! - `POST {base}/tts/speak` with header `player2-game-key: <game_key>` (default `airi`
//!   in AIRI; `xsai` upstream)
//! - body `{ audio_format?, play_in_app: false, speed?, text, voice_ids: [voice] }`
//! - response `application/json` `{ "data": "<base64 audio/mpeg>" }` — decoded to bytes
//!
//! (`{base}` is the configured URL with any trailing slash; the default is
//! `http://localhost:4315/v1/` → `http://localhost:4315/v1/tts/speak`.)

use serde_json::{Map, Value};

use crate::client_common::{error_body, one_shot, url_join};
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;
use crate::types::{AudioStream, SynthesizeOptions};
use crate::wav::decode_base64;

/// Client for the Player2 local speech endpoint.
pub struct Player2Client {
    pub(crate) id: String,
    pub(crate) base_url: String,
    pub(crate) voice: String,
    pub(crate) game_key: String,
    pub(crate) extra: Map<String, Value>,
    pub(crate) http: reqwest::Client,
}

impl Player2Client {
    fn full_url(&self) -> String {
        url_join(&self.base_url, "tts/speak")
    }
}

#[async_trait::async_trait]
impl SpeechSynthesizer for Player2Client {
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
            self.voice.trim().to_string()
        } else {
            voice.trim().to_string()
        };

        let mut body = Map::new();
        if let Some(format) = options.response_format {
            body.insert("audio_format".into(), Value::String(format.as_str().into()));
        }
        body.insert("play_in_app".into(), Value::Bool(false));
        body.insert(
            "speed".into(),
            serde_json::Number::from_f64(f64::from(options.speed.unwrap_or(1.0)))
                .map_or(Value::Number(1.into()), Value::Number),
        );
        body.insert("text".into(), Value::String(text.to_string()));
        body.insert(
            "voice_ids".into(),
            Value::Array(if resolved_voice.is_empty() {
                Vec::new()
            } else {
                vec![Value::String(resolved_voice)]
            }),
        );
        // Verbatim passthrough (e.g. `audio_format` overrides live above; other fields pass here).
        for (key, value) in &self.extra {
            if key == "game_key"
                || key == "secret_access_key"
                || key == "region"
                || key == "extra_body"
                || key == "app_id"
            {
                continue;
            }
            body.entry(key.clone()).or_insert(value.clone());
        }
        for (key, value) in &options.extra {
            body.entry(key.clone()).or_insert(value.clone());
        }

        let client = &self.http;

        let resp = client
            .post(self.full_url())
            .header("player2-game-key", &self.game_key)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(&Value::Object(body))
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = error_body(resp).await;
            return Err(SpeechError::Provider(format!(
                "{} answered {} for tts/speak: {body}",
                self.id,
                status.as_u16()
            )));
        }
        let payload: Value = resp.json().await.map_err(|err| {
            SpeechError::Provider(format!(
                "{} returned non-JSON from tts/speak: {err}",
                self.id
            ))
        })?;
        let data = payload.get("data").and_then(Value::as_str).ok_or_else(|| {
            SpeechError::Provider(format!("{} response missing string field `data`", self.id))
        })?;
        let bytes = decode_base64(data).ok_or_else(|| {
            SpeechError::Provider(format!("{} response `data` is not valid base64", self.id))
        })?;
        Ok(one_shot(bytes::Bytes::from(bytes)))
    }
}

#[cfg(test)]
mod tdd_w017_tests {
    use super::*;
    use crate::test_http::{MockHttpServer, MockResponse};
    use base64::Engine as _;
    use futures_util::StreamExt as _;

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn client(base_url: String) -> Player2Client {
        Player2Client {
            id: "player2-test".to_string(),
            base_url,
            voice: "configured-voice".to_string(),
            game_key: "airi".to_string(),
            extra: Map::new(),
            http: reqwest::Client::new(),
        }
    }

    fn audio_json(bytes: &[u8]) -> String {
        serde_json::json!({ "data": b64(bytes) }).to_string()
    }

    async fn collect(stream: AudioStream) -> Vec<u8> {
        let mut out = Vec::new();
        let mut stream = stream;
        while let Some(item) = stream.next().await {
            out.extend_from_slice(&item.expect("audio chunk should be Ok"));
        }
        out
    }

    #[tokio::test]
    async fn id_returns_configured_id() {
        let server =
            MockHttpServer::start([MockResponse::json(200, "{}"), MockResponse::json(200, "{}")])
                .await;
        let c = client(server.base_url());
        assert_eq!(c.id(), "player2-test");
        let mut c2 = client(server.base_url());
        c2.id = "other-id".to_string();
        assert_eq!(c2.id(), "other-id");

        let cases = [(&c, "first", "player2-test"), (&c2, "second", "other-id")];
        for (client, text, expected_id) in cases {
            let err = client
                .synthesize(text, "", &SynthesizeOptions::default())
                .await
                .err()
                .expect("a response without audio data must fail");
            let SpeechError::Provider(message) = err else {
                panic!("expected a provider error");
            };
            assert_eq!(
                message,
                format!("{expected_id} response missing string field `data`")
            );
        }

        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        for (request, text) in requests.iter().zip(["first", "second"]) {
            assert_eq!(request.method, "POST");
            assert_eq!(request.path, "/tts/speak");
            assert_eq!(request.body_json()["text"], text);
        }
    }

    #[test]
    fn full_url_with_trailing_slash() {
        let c = client("http://localhost:4315/v1/".to_string());
        assert_eq!(c.full_url(), "http://localhost:4315/v1/tts/speak");
    }

    #[test]
    fn full_url_without_trailing_slash() {
        let c = client("http://localhost:4315/v1".to_string());
        assert_eq!(c.full_url(), "http://localhost:4315/v1/tts/speak");
    }

    #[test]
    fn full_url_trims_surrounding_whitespace() {
        let c = client("  http://localhost:4315/v1/  ".to_string());
        assert_eq!(c.full_url(), "http://localhost:4315/v1/tts/speak");
    }

    #[test]
    fn full_url_root_base() {
        let c = client("http://127.0.0.1:4315".to_string());
        assert_eq!(c.full_url(), "http://127.0.0.1:4315/tts/speak");
    }

    #[tokio::test]
    async fn empty_text_is_invalid_config_and_sends_nothing() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[1]))]).await;
        let c = client(server.base_url());
        for text in ["", "   ", "\t\n"] {
            let err = c
                .synthesize(text, "v", &SynthesizeOptions::default())
                .await
                .err()
                .expect("empty text must error");
            assert!(
                matches!(&err, SpeechError::InvalidConfig(m) if m.contains("empty text")),
                "{err:?}"
            );
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn happy_path_defaults_headers_body_and_bytes() {
        let payload = [0u8, 1, 2, 250, 255];
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&payload))]).await;
        let c = client(server.base_url());
        let stream = c
            .synthesize("hello world", "", &SynthesizeOptions::default())
            .await
            .expect("synthesize should succeed");
        assert_eq!(collect(stream).await, payload);
        let reqs = server.requests();
        assert_eq!(reqs.len(), 1);
        let req = &reqs[0];
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/tts/speak");
        assert_eq!(req.header("player2-game-key"), Some("airi"));
        assert_eq!(req.header("content-type"), Some("application/json"));
        let body = req.body_json();
        assert_eq!(body["play_in_app"], Value::Bool(false));
        assert_eq!(body["speed"], serde_json::json!(1.0));
        assert_eq!(body["text"], "hello world");
        assert_eq!(body["voice_ids"], serde_json::json!(["configured-voice"]));
        assert!(body.get("audio_format").is_none());
    }

    #[tokio::test]
    async fn happy_path_with_voice_arg_format_speed_and_extra() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[9, 8]))]).await;
        let mut c = client(format!("{}/v1", server.base_url()));
        c.game_key = "my-game".to_string();
        let mut extra = Map::new();
        extra.insert("locale".to_string(), Value::String("en".to_string()));
        c.extra = extra;
        let mut opts = SynthesizeOptions {
            speed: Some(1.5),
            response_format: Some(crate::types::AudioFormat::Wav),
            ..Default::default()
        };
        opts.extra
            .insert("emotion".to_string(), Value::String("calm".to_string()));
        let stream = c
            .synthesize("hi", "  spoken-voice  ", &opts)
            .await
            .expect("ok");
        assert_eq!(collect(stream).await, vec![9, 8]);
        let reqs = server.requests();
        let req = &reqs[0];
        assert_eq!(req.path, "/v1/tts/speak");
        assert_eq!(req.header("player2-game-key"), Some("my-game"));
        let body = req.body_json();
        assert_eq!(body["audio_format"], "wav");
        assert_eq!(body["speed"], serde_json::json!(1.5));
        assert_eq!(body["voice_ids"], serde_json::json!(["spoken-voice"]));
        assert_eq!(body["locale"], "en");
        assert_eq!(body["emotion"], "calm");
    }

    #[tokio::test]
    async fn whitespace_voice_arg_falls_back_to_configured_trimmed() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[1]))]).await;
        let mut c = client(server.base_url());
        c.voice = "  cfg-voice  ".to_string();
        let _ = c
            .synthesize("hi", "   ", &SynthesizeOptions::default())
            .await
            .expect("ok");
        assert_eq!(
            server.requests()[0].body_json()["voice_ids"],
            serde_json::json!(["cfg-voice"])
        );
    }

    #[tokio::test]
    async fn blank_voice_arg_and_blank_configured_yields_empty_voice_ids() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[1]))]).await;
        let mut c = client(server.base_url());
        c.voice = "   ".to_string();
        let _ = c
            .synthesize("hi", "", &SynthesizeOptions::default())
            .await
            .expect("ok");
        assert_eq!(
            server.requests()[0].body_json()["voice_ids"],
            serde_json::json!([])
        );
    }

    #[tokio::test]
    async fn blocked_extra_keys_skipped_and_core_fields_not_overridden() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[1]))]).await;
        let mut c = client(server.base_url());
        for k in [
            "game_key",
            "secret_access_key",
            "region",
            "extra_body",
            "app_id",
        ] {
            c.extra
                .insert(k.to_string(), Value::String("LEAK".to_string()));
        }
        c.extra
            .insert("text".to_string(), Value::String("override".to_string()));
        c.extra.insert("play_in_app".to_string(), Value::Bool(true));
        c.extra
            .insert("custom".to_string(), Value::String("kept".to_string()));
        let mut opts = SynthesizeOptions::default();
        opts.extra
            .insert("speed".to_string(), serde_json::json!(9.9));
        opts.extra
            .insert("custom2".to_string(), Value::String("kept2".to_string()));
        let _ = c.synthesize("real text", "v", &opts).await.expect("ok");
        let body = server.requests()[0].body_json();
        for k in [
            "game_key",
            "secret_access_key",
            "region",
            "extra_body",
            "app_id",
        ] {
            assert!(body.get(k).is_none(), "blocked key {k} leaked: {body}");
        }
        // Body built before extra insertion uses entry().or_insert, so core fields win.
        assert_eq!(body["text"], "real text");
        assert_eq!(body["play_in_app"], Value::Bool(false));
        assert_eq!(body["speed"], serde_json::json!(1.0));
        assert_eq!(body["custom"], "kept");
        assert_eq!(body["custom2"], "kept2");
    }

    #[tokio::test]
    async fn every_response_format_maps_to_audio_format() {
        for (fmt, expected) in [
            (crate::types::AudioFormat::Mp3, "mp3"),
            (crate::types::AudioFormat::Opus, "opus"),
            (crate::types::AudioFormat::Aac, "aac"),
            (crate::types::AudioFormat::Flac, "flac"),
            (crate::types::AudioFormat::Wav, "wav"),
            (crate::types::AudioFormat::Pcm, "pcm"),
        ] {
            let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[1]))]).await;
            let c = client(server.base_url());
            let opts = SynthesizeOptions {
                response_format: Some(fmt),
                ..Default::default()
            };
            let _ = c.synthesize("hi", "v", &opts).await.expect("ok");
            assert_eq!(
                server.requests()[0].body_json()["audio_format"],
                Value::String(expected.to_string())
            );
        }
    }

    #[tokio::test]
    async fn non_finite_speed_falls_back_to_one() {
        for speed in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[1]))]).await;
            let c = client(server.base_url());
            let opts = SynthesizeOptions {
                speed: Some(speed),
                ..Default::default()
            };
            let _ = c.synthesize("hi", "v", &opts).await.expect("ok");
            assert_eq!(
                server.requests()[0].body_json()["speed"],
                serde_json::json!(1)
            );
        }
    }

    #[tokio::test]
    async fn zero_and_negative_speed_pass_through() {
        for (speed, expected) in [(0.0f32, 0.0f64), (-0.5f32, -0.5f64), (2.0f32, 2.0f64)] {
            let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[1]))]).await;
            let c = client(server.base_url());
            let opts = SynthesizeOptions {
                speed: Some(speed),
                ..Default::default()
            };
            let _ = c.synthesize("hi", "v", &opts).await.expect("ok");
            assert_eq!(
                server.requests()[0].body_json()["speed"].as_f64(),
                Some(expected)
            );
        }
    }

    #[tokio::test]
    async fn empty_base64_data_yields_empty_audio() {
        let server = MockHttpServer::start([MockResponse::json(200, "{\"data\":\"\"}")]).await;
        let c = client(server.base_url());
        let stream = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .expect("empty data is valid base64");
        assert_eq!(collect(stream).await, Vec::<u8>::new());
    }

    #[tokio::test]
    async fn status_401_and_500_are_provider_errors_with_body() {
        for (status, body_text) in [(401u16, "bad game key"), (500u16, "server exploded")] {
            let server = MockHttpServer::start([MockResponse::text(status, body_text)]).await;
            let c = client(server.base_url());
            let err = c
                .synthesize("hi", "v", &SynthesizeOptions::default())
                .await
                .err()
                .expect("must error");
            match err {
                SpeechError::Provider(msg) => {
                    assert!(msg.contains(&status.to_string()), "{msg}");
                    assert!(msg.contains(body_text), "{msg}");
                    assert!(msg.contains("player2-test"), "{msg}");
                }
                other => panic!("expected Provider, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn status_404_is_provider_error() {
        let server = MockHttpServer::start([MockResponse::empty(404)]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("must error");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("404")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn malformed_json_response_is_provider_error() {
        for bad in ["not json", "", "{\"data\":", "<html>oops</html>"] {
            let server = MockHttpServer::start([MockResponse::json(200, bad)]).await;
            let c = client(server.base_url());
            let err = c
                .synthesize("hi", "v", &SynthesizeOptions::default())
                .await
                .err()
                .expect("must error");
            assert!(
                matches!(&err, SpeechError::Provider(m) if m.contains("non-JSON")),
                "{bad:?} -> {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn missing_or_non_string_data_is_provider_error() {
        for payload in [
            "{}",
            "{\"other\":\"AQ==\"}",
            "{\"data\":123}",
            "{\"data\":null}",
            "{\"data\":[1,2]}",
            "[]",
            "\"just a string\"",
        ] {
            let server = MockHttpServer::start([MockResponse::json(200, payload)]).await;
            let c = client(server.base_url());
            let err = c
                .synthesize("hi", "v", &SynthesizeOptions::default())
                .await
                .err()
                .expect("must error");
            assert!(
                matches!(&err, SpeechError::Provider(m) if m.contains("missing string field `data`")),
                "{payload} -> {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn invalid_base64_data_is_provider_error() {
        for bad in ["!!!not-base64!!!", "====", "a b c", "AQ"] {
            let payload = serde_json::json!({ "data": bad }).to_string();
            let server = MockHttpServer::start([MockResponse::json(200, payload)]).await;
            let c = client(server.base_url());
            let err = c
                .synthesize("hi", "v", &SynthesizeOptions::default())
                .await
                .err()
                .expect("must error");
            assert!(
                matches!(&err, SpeechError::Provider(m) if m.contains("not valid base64")),
                "{bad:?} -> {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn drop_connection_is_transport_error() {
        let server = MockHttpServer::start([MockResponse::drop_connection()]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("must error");
        assert!(matches!(err, SpeechError::Transport(_)), "{err:?}");
    }

    #[tokio::test]
    async fn unsupported_fields_in_options_are_ignored() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[7]))]).await;
        let c = client(server.base_url());
        let opts = SynthesizeOptions {
            model: Some("some-model".to_string()),
            pitch: Some(0.5),
            intonation: Some(0.5),
            volume: Some(0.5),
            ..Default::default()
        };
        let _ = c.synthesize("hi", "v", &opts).await.expect("ok");
        let body = server.requests()[0].body_json();
        for k in ["model", "pitch", "intonation", "volume"] {
            assert!(body.get(k).is_none(), "ignored option {k} present: {body}");
        }
    }
}
