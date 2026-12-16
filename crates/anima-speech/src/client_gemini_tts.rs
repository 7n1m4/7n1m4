// SPDX-License-Identifier: MIT

//! Google Gemini native text-to-speech.
//!
//! Port of the Vue registry entry (`google-gemini-audio-speech`):
//! `POST {base}models/{model}:generateContent` with header `x-goog-api-key`;
//! body `{contents: [{parts: [{text}]}], generationConfig: {responseModalities: ["AUDIO"],
//! speechConfig: {voiceConfig: {prebuiltVoiceConfig: {voiceName}}}}}`
//! (optional `temperature`).
//!
//! Response: `candidates[0].content.parts[].inlineData.data` — base64 **PCM16 24 kHz mono**,
//! wrapped here into a WAV container (the Vue app does the same via `toWavFromPCM16`).
//!
//! Note (faithful-but-narrower): the Vue code can fall back to the Gemini *chat* provider's
//! API key when no dedicated key is configured; the Rust port requires the dedicated key
//! (cross-provider secret fallback is a store concern, not a client concern).

use serde_json::{json, Map, Value};

use crate::client_common::{error_body, one_shot, url_join};
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;
use crate::types::{AudioStream, SynthesizeOptions};
use crate::wav::{decode_base64, wav_from_pcm16};

/// Client for Gemini's native `generateContent` audio modality.
pub struct GeminiTtsClient {
    pub(crate) id: String,
    pub(crate) base_url: String,
    pub(crate) api_key: String,
    pub(crate) model: String,
    pub(crate) voice: String,
    pub(crate) extra: Map<String, Value>,
    pub(crate) http: reqwest::Client,
}

impl GeminiTtsClient {
    fn full_url(&self, model: &str) -> String {
        // Vue: new URL(`models/${targetModel}:generateContent`, baseUrl)
        url_join(&self.base_url, &format!("models/{model}:generateContent"))
    }
}

#[async_trait::async_trait]
impl SpeechSynthesizer for GeminiTtsClient {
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
                "missing input text for Gemini TTS".into(),
            ));
        }
        let resolved_voice = if voice.trim().is_empty() {
            if self.voice.trim().is_empty() {
                "Kore"
            } else {
                self.voice.trim()
            }
        } else {
            voice.trim()
        };
        if self.api_key.trim().is_empty() {
            return Err(SpeechError::InvalidConfig(
                "API key required for Gemini TTS".into(),
            ));
        }
        let model = options
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.model.clone());

        let mut generation_config = Map::new();
        generation_config.insert(
            "responseModalities".into(),
            Value::Array(vec![Value::String("AUDIO".into())]),
        );
        generation_config.insert(
            "speechConfig".into(),
            json!({ "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": resolved_voice } } }),
        );
        if let Some(temperature) = self.extra.get("temperature").and_then(Value::as_f64) {
            generation_config.insert(
                "temperature".into(),
                serde_json::Number::from_f64(temperature).map_or(Value::Null, Value::Number),
            );
        }
        if let Some(temperature) = options.extra.get("temperature").and_then(Value::as_f64) {
            generation_config.insert(
                "temperature".into(),
                serde_json::Number::from_f64(temperature).map_or(Value::Null, Value::Number),
            );
        }

        let body = json!({
            "contents": [{ "parts": [{ "text": text }] }],
            "generationConfig": Value::Object(generation_config),
        });

        let client = &self.http;

        let resp = client
            .post(self.full_url(&model))
            .header("x-goog-api-key", &self.api_key)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(&body)
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = error_body(resp).await;
            return Err(SpeechError::Provider(format!(
                "{} answered {} for generateContent: {body}",
                self.id,
                status.as_u16()
            )));
        }
        let payload: Value = resp.json().await.map_err(|err| {
            SpeechError::Provider(format!(
                "{} returned non-JSON from generateContent: {err}",
                self.id
            ))
        })?;
        let audio_base64 = payload
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
            .and_then(|parts| {
                parts.iter().find_map(|part| {
                    part.get("inlineData")
                        .or_else(|| part.get("inline_data"))
                        .and_then(|d| d.get("data"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
            })
            .ok_or_else(|| {
                SpeechError::Provider(format!(
                    "{} response missing candidates[0].content.parts[].inlineData.data",
                    self.id
                ))
            })?;
        let pcm = decode_base64(&audio_base64).ok_or_else(|| {
            SpeechError::Provider(format!("{} inlineData.data is not valid base64", self.id))
        })?;
        // PCM16 24 kHz mono → WAV (matches the Vue app's toWavFromPCM16(pcmBytes, 24000)).
        let wav = wav_from_pcm16(&pcm, 24_000, 1);
        Ok(one_shot(bytes::Bytes::from(wav)))
    }
}

#[cfg(test)]
mod tdd_w012_tests {
    use super::*;
    use crate::test_http::{MockHttpServer, MockResponse};
    use base64::Engine as _;
    use futures_util::StreamExt;
    use serde_json::Map;

    fn client(base_url: &str) -> GeminiTtsClient {
        GeminiTtsClient {
            id: "gemini-test".into(),
            base_url: base_url.into(),
            api_key: "test-key".into(),
            model: "gemini-2.5-flash-preview-tts".into(),
            voice: String::new(),
            extra: Map::new(),
            http: reqwest::Client::new(),
        }
    }

    fn audio_json(pcm: &[u8]) -> String {
        let b64 = base64::engine::general_purpose::STANDARD.encode(pcm);
        json!({
            "candidates": [{
                "content": { "parts": [{ "inlineData": { "mimeType": "audio/l16;rate=24000", "data": b64 } }] }
            }]
        })
        .to_string()
    }

    async fn collect(stream: AudioStream) -> Vec<u8> {
        let mut stream = stream;
        let mut out = Vec::new();
        while let Some(item) = stream.next().await {
            out.extend_from_slice(&item.expect("stream chunk"));
        }
        out
    }

    fn voice_name(body: &serde_json::Value) -> &str {
        body["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"]
            .as_str()
            .expect("voiceName")
    }

    #[test]
    fn id_returns_configured_id() {
        let c = client("http://127.0.0.1:9/v1beta/");
        assert_eq!(c.id(), "gemini-test");
        assert_eq!(SpeechSynthesizer::id(&c), "gemini-test");
    }

    #[test]
    fn full_url_joins_without_trailing_slash() {
        let c = client("http://127.0.0.1:1234/v1beta");
        assert_eq!(
            c.full_url("gemini-2.5-flash-preview-tts"),
            "http://127.0.0.1:1234/v1beta/models/gemini-2.5-flash-preview-tts:generateContent"
        );
    }

    #[test]
    fn full_url_joins_with_trailing_slash_without_doubling() {
        let c = client("http://127.0.0.1:1234/v1beta/");
        assert_eq!(
            c.full_url("m1"),
            "http://127.0.0.1:1234/v1beta/models/m1:generateContent"
        );
    }

    #[test]
    fn full_url_preserves_empty_model_suffix() {
        let c = client("http://h/");
        assert_eq!(c.full_url(""), "http://h/models/:generateContent");
    }

    #[tokio::test]
    async fn empty_text_is_invalid_config_and_sends_no_request() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[1, 0]))]).await;
        let c = client(&server.base_url());
        for text in ["", "   ", "\n\t "] {
            let err = c
                .synthesize(text, "Kore", &SynthesizeOptions::default())
                .await
                .err()
                .expect("empty text errors");
            assert!(
                matches!(&err, SpeechError::InvalidConfig(m) if m.contains("missing input text")),
                "{err:?}"
            );
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn blank_api_key_is_invalid_config_and_sends_no_request() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[1, 0]))]).await;
        let mut c = client(&server.base_url());
        c.api_key = "  ".into();
        let err = c
            .synthesize("hello", "Kore", &SynthesizeOptions::default())
            .await
            .err()
            .expect("blank key errors");
        assert!(
            matches!(&err, SpeechError::InvalidConfig(m) if m.contains("API key required")),
            "{err:?}"
        );
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn happy_path_posts_expected_request_and_wraps_pcm_as_wav() {
        let pcm = [1u8, 0, 2, 0, 255, 127];
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&pcm))]).await;
        let c = client(&format!("{}/v1beta", server.base_url()));
        let stream = c
            .synthesize("Hello world", "Puck", &SynthesizeOptions::default())
            .await
            .expect("synthesize");
        let wav = collect(stream).await;

        let reqs = server.requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].method, "POST");
        assert_eq!(
            reqs[0].path,
            "/v1beta/models/gemini-2.5-flash-preview-tts:generateContent"
        );
        assert_eq!(reqs[0].header("x-goog-api-key"), Some("test-key"));
        let ct = reqs[0].header("content-type").expect("content-type");
        assert!(ct.contains("application/json"), "{ct}");
        assert!(reqs[0].header("authorization").is_none());

        let body = reqs[0].body_json();
        assert_eq!(body["contents"][0]["parts"][0]["text"], "Hello world");
        assert_eq!(
            body["generationConfig"]["responseModalities"],
            serde_json::json!(["AUDIO"])
        );
        assert_eq!(voice_name(&body), "Puck");
        assert!(body["generationConfig"].get("temperature").is_none());

        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + pcm.len());
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 24_000);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(&wav[44..], &pcm);
    }

    #[tokio::test]
    async fn default_voice_is_kore_when_param_and_client_voice_blank() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[0, 0]))]).await;
        let c = client(&server.base_url());
        let _ = collect(
            c.synthesize("hi", "  ", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        assert_eq!(voice_name(&server.requests()[0].body_json()), "Kore");
    }

    #[tokio::test]
    async fn client_voice_fallback_trimmed_when_param_blank() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[0, 0]))]).await;
        let mut c = client(&server.base_url());
        c.voice = "  Zephyr  ".into();
        let _ = collect(
            c.synthesize("hi", "", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        assert_eq!(voice_name(&server.requests()[0].body_json()), "Zephyr");
    }

    #[tokio::test]
    async fn explicit_voice_is_trimmed_and_beats_client_voice() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[0, 0]))]).await;
        let mut c = client(&server.base_url());
        c.voice = "Zephyr".into();
        let _ = collect(
            c.synthesize("hi", "  Aoede ", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        assert_eq!(voice_name(&server.requests()[0].body_json()), "Aoede");
    }

    #[tokio::test]
    async fn options_model_override_trimmed_and_blank_falls_back() {
        let server = MockHttpServer::start([
            MockResponse::json(200, audio_json(&[0, 0])),
            MockResponse::json(200, audio_json(&[0, 0])),
            MockResponse::json(200, audio_json(&[0, 0])),
        ])
        .await;
        let c = client(&server.base_url());
        let opts = SynthesizeOptions {
            model: Some("  custom-model ".into()),
            ..Default::default()
        };
        let _ = collect(c.synthesize("hi", "Kore", &opts).await.expect("ok")).await;
        let opts_blank = SynthesizeOptions {
            model: Some("   ".into()),
            ..Default::default()
        };
        let _ = collect(
            c.synthesize("hi", "Kore", &opts_blank)
                .await
                .expect("ok"),
        )
        .await;
        let _ = collect(
            c.synthesize("hi", "Kore", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        let reqs = server.requests();
        assert_eq!(reqs[0].path, "/models/custom-model:generateContent");
        assert_eq!(
            reqs[1].path,
            "/models/gemini-2.5-flash-preview-tts:generateContent"
        );
        assert_eq!(reqs[2].path, reqs[1].path);
    }

    #[tokio::test]
    async fn temperature_from_client_extra_then_options_override() {
        let server = MockHttpServer::start([
            MockResponse::json(200, audio_json(&[0, 0])),
            MockResponse::json(200, audio_json(&[0, 0])),
        ])
        .await;
        let mut c = client(&server.base_url());
        c.extra.insert("temperature".into(), json!(0.7));
        let _ = collect(
            c.synthesize("hi", "Kore", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        let mut opts = SynthesizeOptions::default();
        opts.extra.insert("temperature".into(), json!(1.25));
        let _ = collect(c.synthesize("hi", "Kore", &opts).await.expect("ok")).await;
        let reqs = server.requests();
        assert_eq!(reqs[0].body_json()["generationConfig"]["temperature"], 0.7);
        assert_eq!(reqs[1].body_json()["generationConfig"]["temperature"], 1.25);
    }

    #[tokio::test]
    async fn non_numeric_temperature_is_omitted() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[0, 0]))]).await;
        let mut c = client(&server.base_url());
        c.extra.insert("temperature".into(), json!("warm"));
        let mut opts = SynthesizeOptions::default();
        opts.extra.insert("temperature".into(), json!(true));
        let _ = collect(c.synthesize("hi", "Kore", &opts).await.expect("ok")).await;
        let body = server.requests()[0].body_json();
        assert!(body["generationConfig"].get("temperature").is_none());
    }

    #[tokio::test]
    async fn text_is_sent_verbatim_untrimmed() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[0, 0]))]).await;
        let c = client(&server.base_url());
        let _ = collect(
            c.synthesize("  spaced text  ", "Kore", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        let body = server.requests()[0].body_json();
        assert_eq!(body["contents"][0]["parts"][0]["text"], "  spaced text  ");
    }

    #[tokio::test]
    async fn snake_case_inline_data_and_later_part_are_found() {
        let pcm = [9u8, 0];
        let b64 = base64::engine::general_purpose::STANDARD.encode(pcm);
        let payload = json!({
            "candidates": [{ "content": { "parts": [
                { "text": "not audio" },
                { "inline_data": { "data": b64 } }
            ] } }]
        })
        .to_string();
        let server = MockHttpServer::start([MockResponse::json(200, payload)]).await;
        let c = client(&server.base_url());
        let wav = collect(
            c.synthesize("hi", "Kore", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        assert_eq!(&wav[44..], &pcm);
    }

    #[tokio::test]
    async fn empty_base64_yields_header_only_wav() {
        let server = MockHttpServer::start([MockResponse::json(200, audio_json(&[]))]).await;
        let c = client(&server.base_url());
        let wav = collect(
            c.synthesize("hi", "Kore", &SynthesizeOptions::default())
                .await
                .expect("ok"),
        )
        .await;
        assert_eq!(wav.len(), 44);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 0);
    }

    #[tokio::test]
    async fn missing_inline_data_is_provider_error() {
        for payload in [
            json!({}).to_string(),
            json!({ "candidates": [] }).to_string(),
            json!({ "candidates": [{ "content": { "parts": [{ "text": "x" }] } }] }).to_string(),
            json!({ "candidates": [{ "content": { "parts": [{ "inlineData": { "mimeType": "audio/x" } }] } }] }).to_string(),
            json!({ "candidates": [{ "content": { "parts": [{ "inlineData": { "data": 42 } }] } }] }).to_string(),
        ] {
            let server = MockHttpServer::start([MockResponse::json(200, payload)]).await;
            let c = client(&server.base_url());
            let err = c
                .synthesize("hi", "Kore", &SynthesizeOptions::default())
                .await
                .err()
                .expect("missing audio errors");
            assert!(
                matches!(&err, SpeechError::Provider(m) if m.contains("missing candidates[0].content.parts[].inlineData.data") && m.contains("gemini-test")),
                "{err:?}"
            );
        }
    }

    #[tokio::test]
    async fn invalid_base64_is_provider_error() {
        let payload = json!({
            "candidates": [{ "content": { "parts": [{ "inlineData": { "data": "!!!not-base64!!!" } }] } }]
        })
        .to_string();
        let server = MockHttpServer::start([MockResponse::json(200, payload)]).await;
        let c = client(&server.base_url());
        let err = c
            .synthesize("hi", "Kore", &SynthesizeOptions::default())
            .await
            .err()
            .expect("bad base64 errors");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("not valid base64")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn non_json_success_body_is_provider_error() {
        let server = MockHttpServer::start([MockResponse::text(200, "<html>oops</html>")]).await;
        let c = client(&server.base_url());
        let err = c
            .synthesize("hi", "Kore", &SynthesizeOptions::default())
            .await
            .err()
            .expect("non-json errors");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("non-JSON") && m.contains("gemini-test")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn http_error_status_includes_status_and_body() {
        for (status, body_text) in [(404u16, "model not found"), (500, "internal boom"), (429, "quota")] {
            let server =
                MockHttpServer::start([MockResponse::text(status, body_text)]).await;
            let c = client(&server.base_url());
            let err = c
                .synthesize("hi", "Kore", &SynthesizeOptions::default())
                .await
                .err()
                .expect("http error");
            assert!(
                matches!(&err, SpeechError::Provider(m)
                    if m.contains("gemini-test")
                        && m.contains(&status.to_string())
                        && m.contains(body_text)
                        && m.contains("generateContent")),
                "{err:?}"
            );
            assert_eq!(server.requests().len(), 1);
        }
    }

    #[tokio::test]
    async fn dropped_connection_is_transport_error() {
        let server = MockHttpServer::start([MockResponse::drop_connection()]).await;
        let c = client(&server.base_url());
        let err = c
            .synthesize("hi", "Kore", &SynthesizeOptions::default())
            .await
            .err()
            .expect("dropped connection errors");
        assert!(matches!(err, SpeechError::Transport(_)), "{err:?}");
    }
}
