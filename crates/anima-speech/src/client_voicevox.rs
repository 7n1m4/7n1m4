// SPDX-License-Identifier: MIT

//! VOICEVOX-family localhost engines: VOICEVOX (:50021) and AivisSpeech (:10101).
//!
//! Faithful port of `packages/stage-ui/src/stores/providers/voicevox/engine.ts` (deleted web-death C3, `f40c2d277`).
//! Two-step HTTP contract (all plain JSON POSTs):
//!
//! 1. `POST {base}audio_query?speaker={styleId}&text={text}` → audio query JSON
//!    (intonationScale, pitchScale, speedScale, volumeScale + engine fields)
//! 2. `POST {base}synthesis?speaker={styleId}` with the (parameter-adjusted) audio
//!    query JSON as body → WAV bytes.
//!
//! Base URL defaults carry a trailing slash; query strings are URL-encoded.

use serde_json::{Map, Value};

use crate::client_common::{error_body, one_shot, truncate, url_join};
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;
use crate::types::{AudioStream, SynthesizeOptions};

/// Client for VOICEVOX-compatible engines (VOICEVOX, AivisSpeech).
pub struct VoicevoxClient {
    pub(crate) id: String,
    pub(crate) family_name: String,
    pub(crate) base_url: String,
    pub(crate) voice: String,
    pub(crate) extra: Map<String, Value>,
    pub(crate) http: reqwest::Client,
}

impl VoicevoxClient {
    fn endpoint(&self, path: &str, params: &[(&str, &str)]) -> String {
        let joined = url_join(&self.base_url, path);
        if params.is_empty() {
            return joined;
        }
        let query = params
            .iter()
            .map(|(key, value)| format!("{}={}", query_encode(key), query_encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{joined}?{query}")
    }

    fn provider_params(&self) -> (f64, f64, f64, f64) {
        // Vue defaults: voiceSettings { intonation: 1, pitch: 0, speed: 1, volume: 1 }
        let settings = self
            .extra
            .get("voiceSettings")
            .or_else(|| self.extra.get("voice_settings"))
            .and_then(Value::as_object);
        let get = |key: &str| settings.and_then(|s| s.get(key)).and_then(Value::as_f64);
        let intonation = get("intonation").unwrap_or(1.0);
        let pitch = get("pitch").unwrap_or(0.0);
        let speed = get("speed").unwrap_or(1.0);
        let volume = get("volume").unwrap_or(1.0);
        (intonation, pitch, speed, volume)
    }

    fn apply_parameters(&self, query: &mut Value, options: &SynthesizeOptions) {
        let (intonation, pitch, speed, volume) = self.provider_params();
        let speed = options.speed.map_or(speed, f64::from);
        let pitch = options.pitch.map_or(pitch, f64::from);
        let intonation = options.intonation.map_or(intonation, f64::from);
        let volume = options.volume.map_or(volume, f64::from);

        if let Value::Object(map) = query {
            set_number(map, "speedScale", speed);
            set_number(map, "pitchScale", pitch);
            set_number(map, "intonationScale", intonation);
            set_number(map, "volumeScale", volume);
        }
    }
}

fn set_number(map: &mut Map<String, Value>, key: &str, value: f64) {
    map.insert(
        key.to_string(),
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number),
    );
}

fn query_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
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
impl SpeechSynthesizer for VoicevoxClient {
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
        let style_id = if voice.trim().is_empty() {
            self.voice.trim()
        } else {
            voice.trim()
        };
        if style_id.is_empty() {
            return Err(SpeechError::InvalidConfig(format!(
                "{} requires a style id (speaker) — pass it as the voice argument",
                self.family_name
            )));
        }

        let client = &self.http;

        let query_url = self.endpoint("audio_query", &[("speaker", style_id), ("text", text)]);
        let query_resp = client
            .post(&query_url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .send()
            .await?;
        let status = query_resp.status();
        if !status.is_success() {
            let body = error_body(query_resp).await;
            return Err(SpeechError::Provider(format!(
                "{} answered {} for audio_query: {body}",
                self.family_name,
                status.as_u16()
            )));
        }
        let raw_query = query_resp.text().await.map_err(SpeechError::from)?;
        let mut audio_query: Value = serde_json::from_str(&raw_query).map_err(|_err| {
            SpeechError::Provider(format!(
                "Speech engine answered /audio_query with a body that is not JSON: {}",
                truncate(&raw_query, 200)
            ))
        })?;
        self.apply_parameters(&mut audio_query, options);

        let synthesis_url = self.endpoint("synthesis", &[("speaker", style_id)]);
        let synth_resp = client
            .post(&synthesis_url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(&audio_query)
            .send()
            .await?;
        let status = synth_resp.status();
        if !status.is_success() {
            let body = error_body(synth_resp).await;
            return Err(SpeechError::Provider(format!(
                "{} answered {} for synthesis: {body}",
                self.family_name,
                status.as_u16()
            )));
        }
        let bytes = synth_resp.bytes().await.map_err(SpeechError::from)?;
        Ok(one_shot(bytes))
    }
}

#[cfg(test)]
mod tdd_w020_tests {
    use futures_util::StreamExt;
    use serde_json::{json, Map, Value};

    use super::{query_encode, set_number, VoicevoxClient};
    use crate::error::SpeechError;
    use crate::synth::SpeechSynthesizer;
    use crate::test_http::{MockHttpServer, MockResponse};
    use crate::types::{AudioStream, SynthesizeOptions};

    fn client(base_url: String) -> VoicevoxClient {
        VoicevoxClient {
            id: "voicevox-test".to_string(),
            family_name: "VOICEVOX".to_string(),
            base_url,
            voice: " 3 ".to_string(),
            extra: Map::new(),
            http: reqwest::Client::new(),
        }
    }

    fn client_with_extra(base_url: String, extra: Map<String, Value>) -> VoicevoxClient {
        VoicevoxClient {
            extra,
            ..client(base_url)
        }
    }

    async fn collect(stream: AudioStream) -> Vec<u8> {
        let mut stream = stream;
        let mut out = Vec::new();
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk.expect("audio chunk"));
        }
        out
    }

    const QUERY_JSON: &str = r#"{"speedScale":0.5,"pitchScale":9.0,"intonationScale":9.0,"volumeScale":9.0,"accentPhrases":[],"kana":"テスト","outputSamplingRate":24000}"#;

    #[test]
    fn query_encode_leaves_unreserved_and_encodes_reserved_and_unicode() {
        assert_eq!(query_encode("AZaz09-_.~"), "AZaz09-_.~");
        assert_eq!(
            query_encode("a b&c=d?e/f+g%h"),
            "a%20b%26c%3Dd%3Fe%2Ff%2Bg%25h"
        );
        assert_eq!(query_encode(""), "");
        // Hand-checked UTF-8 percent encoding: テ = E3 83 86.
        assert_eq!(query_encode("テ"), "%E3%83%86");
        assert_eq!(query_encode("#@:;,!*()'"), "%23%40%3A%3B%2C%21%2A%28%29%27");
    }

    #[test]
    fn endpoint_no_params_and_trailing_slash_normalization() {
        let no_slash = client("http://127.0.0.1:50021".to_string());
        assert_eq!(
            no_slash.endpoint("audio_query", &[]),
            "http://127.0.0.1:50021/audio_query"
        );
        let with_slash = client("http://127.0.0.1:50021/".to_string());
        assert_eq!(
            with_slash.endpoint("synthesis", &[]),
            "http://127.0.0.1:50021/synthesis"
        );
        // Whitespace around base is trimmed by url_join.
        let padded = client("  http://127.0.0.1:50021  ".to_string());
        assert_eq!(
            padded.endpoint("synthesis", &[]),
            "http://127.0.0.1:50021/synthesis"
        );
    }

    #[test]
    fn endpoint_encodes_keys_values_and_joins_params() {
        let c = client("http://127.0.0.1:50021/".to_string());
        assert_eq!(
            c.endpoint(
                "audio_query",
                &[("speaker", "3"), ("text", "hi there&you?")]
            ),
            "http://127.0.0.1:50021/audio_query?speaker=3&text=hi%20there%26you%3F"
        );
        assert_eq!(
            c.endpoint("synthesis", &[("weird key", "a/b")]),
            "http://127.0.0.1:50021/synthesis?weird%20key=a%2Fb"
        );
    }

    #[tokio::test]
    async fn id_returns_stored_id() {
        let c = client("http://x".to_string());
        assert_eq!(c.id(), "voicevox-test");
        // The stored id picks the VOICEVOX family name used in provider errors.
        let server = MockHttpServer::start([MockResponse::text(500, "engine down")]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hello", "3", &SynthesizeOptions::default())
            .await
            .err()
            .expect("500 must error");
        assert!(
            matches!(&err, SpeechError::Provider(m) if m.contains("VOICEVOX answered 500")),
            "{err:?}"
        );
        assert_eq!(
            server.requests().len(),
            1,
            "synthesis stops after audio_query"
        );
    }

    #[test]
    fn provider_params_defaults_without_settings() {
        let c = client("http://x".to_string());
        assert_eq!(c.provider_params(), (1.0, 0.0, 1.0, 1.0));
    }

    #[test]
    fn provider_params_camel_case_voice_settings() {
        let mut extra = Map::new();
        extra.insert(
            "voiceSettings".to_string(),
            json!({"intonation": 1.5, "pitch": -0.25, "speed": 1.25, "volume": 0.8}),
        );
        let c = client_with_extra("http://x".to_string(), extra);
        assert_eq!(c.provider_params(), (1.5, -0.25, 1.25, 0.8));
    }

    #[test]
    fn provider_params_snake_case_fallback_and_partial_and_non_numeric() {
        let mut extra = Map::new();
        extra.insert(
            "voice_settings".to_string(),
            json!({"speed": 2.0, "pitch": "high", "volume": null}),
        );
        let c = client_with_extra("http://x".to_string(), extra);
        // intonation/volume default, pitch non-numeric -> default 0.
        assert_eq!(c.provider_params(), (1.0, 0.0, 2.0, 1.0));
    }

    #[test]
    fn provider_params_camel_takes_precedence_over_snake() {
        let mut extra = Map::new();
        extra.insert("voiceSettings".to_string(), json!({"speed": 1.1}));
        extra.insert("voice_settings".to_string(), json!({"speed": 2.2}));
        let c = client_with_extra("http://x".to_string(), extra);
        assert_eq!(c.provider_params().2, 1.1);
    }

    #[tokio::test]
    async fn provider_params_non_object_settings_ignored() {
        let wav = b"RIFF....WAVE-default-settings".to_vec();
        let server = MockHttpServer::start([
            MockResponse::json(200, QUERY_JSON),
            MockResponse::bytes(200, "audio/wav", wav.clone()),
        ])
        .await;
        let mut extra = Map::new();
        extra.insert("voiceSettings".to_string(), json!("nope"));
        let c = client_with_extra(server.base_url(), extra);
        assert_eq!(c.provider_params(), (1.0, 0.0, 1.0, 1.0));

        let audio = collect(
            c.synthesize("hello", "3", &SynthesizeOptions::default())
                .await
                .expect("synthesize with non-object settings"),
        )
        .await;
        assert_eq!(audio, wav);

        let reqs = server.requests();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].method, "POST");
        assert_eq!(reqs[0].path, "/audio_query?speaker=3&text=hello");
        assert_eq!(reqs[1].method, "POST");
        assert_eq!(reqs[1].path, "/synthesis?speaker=3");
        assert_eq!(
            reqs[1].body_json(),
            json!({
                "intonationScale": 1.0,
                "pitchScale": 0.0,
                "speedScale": 1.0,
                "volumeScale": 1.0,
                "accentPhrases": [],
                "kana": "テスト",
                "outputSamplingRate": 24000
            })
        );
    }

    #[test]
    fn set_number_finite_and_non_finite() {
        let mut map = Map::new();
        set_number(&mut map, "a", 1.5);
        set_number(&mut map, "b", f64::NAN);
        set_number(&mut map, "c", f64::INFINITY);
        assert_eq!(map["a"], json!(1.5));
        assert_eq!(map["b"], Value::Null);
        assert_eq!(map["c"], Value::Null);
    }

    #[test]
    fn apply_parameters_defaults_overwrite_server_scales_preserving_other_fields() {
        let c = client("http://x".to_string());
        let mut query = json!({"speedScale": 0.5, "pitchScale": 9.0, "kana": "x"});
        c.apply_parameters(&mut query, &SynthesizeOptions::default());
        assert_eq!(query["speedScale"], json!(1.0));
        assert_eq!(query["pitchScale"], json!(0.0));
        assert_eq!(query["intonationScale"], json!(1.0));
        assert_eq!(query["volumeScale"], json!(1.0));
        assert_eq!(query["kana"], json!("x"));
    }

    #[test]
    fn apply_parameters_options_override_provider_params() {
        let mut extra = Map::new();
        extra.insert(
            "voiceSettings".to_string(),
            json!({"intonation": 1.5, "pitch": 0.5, "speed": 1.5, "volume": 0.5}),
        );
        let c = client_with_extra("http://x".to_string(), extra);
        let mut query = json!({});
        let opts = SynthesizeOptions {
            speed: Some(2.0),
            pitch: Some(-1.0),
            intonation: Some(2.5),
            volume: Some(0.25),
            ..Default::default()
        };
        c.apply_parameters(&mut query, &opts);
        assert_eq!(query["speedScale"], json!(2.0));
        assert_eq!(query["pitchScale"], json!(-1.0));
        assert_eq!(query["intonationScale"], json!(2.5));
        assert_eq!(query["volumeScale"], json!(0.25));
    }

    #[test]
    fn apply_parameters_partial_options_keep_provider_values_and_nan_becomes_null() {
        let c = client("http://x".to_string());
        let mut query = json!({});
        let opts = SynthesizeOptions {
            speed: Some(f32::NAN),
            ..Default::default()
        };
        c.apply_parameters(&mut query, &opts);
        assert_eq!(query["speedScale"], Value::Null);
        assert_eq!(query["pitchScale"], json!(0.0));
    }

    #[tokio::test]
    async fn apply_parameters_non_object_query_is_noop() {
        let opts = SynthesizeOptions {
            speed: Some(3.0),
            ..Default::default()
        };
        for mut query in [json!([1, 2]), json!("txt"), json!(42), Value::Null] {
            let before = query.clone();
            let wav = vec![0, 255, 42];
            let server = MockHttpServer::start([
                MockResponse::json(200, &before.to_string()),
                MockResponse::bytes(200, "audio/wav", wav.clone()),
            ])
            .await;
            let c = client(server.base_url());
            c.apply_parameters(&mut query, &opts);
            assert_eq!(query, before);

            let audio = collect(
                c.synthesize("hello", "3", &opts)
                    .await
                    .expect("synthesize with non-object audio query"),
            )
            .await;
            assert_eq!(audio, wav);
            let reqs = server.requests();
            assert_eq!(reqs.len(), 2);
            assert_eq!(reqs[0].method, "POST");
            assert_eq!(reqs[0].path, "/audio_query?speaker=3&text=hello");
            assert_eq!(reqs[1].method, "POST");
            assert_eq!(reqs[1].path, "/synthesis?speaker=3");
            assert_eq!(reqs[1].body_json(), before);
        }
    }

    #[tokio::test]
    async fn synthesize_empty_or_whitespace_text_invalid_config_no_requests() {
        let server = MockHttpServer::start([] as [MockResponse; 0]).await;
        let c = client(server.base_url());
        // Mock base has no trailing slash; client adds via url_join.
        for text in ["", "   ", "\n\t"] {
            let err = c
                .synthesize(text, "3", &SynthesizeOptions::default())
                .await
                .err()
                .expect("empty text must error");
            assert!(
                matches!(&err, SpeechError::InvalidConfig(m) if m == "cannot synthesize empty text"),
                "got {err:?}"
            );
        }
        assert!(server.requests().is_empty());
    }

    #[tokio::test]
    async fn synthesize_missing_style_id_invalid_config_no_requests() {
        let server = MockHttpServer::start([] as [MockResponse; 0]).await;
        let mut c = client(server.base_url());
        c.voice = "   ".to_string();
        let err = c
            .synthesize("hello", "", &SynthesizeOptions::default())
            .await
            .err()
            .expect("missing speaker must error");
        match &err {
            SpeechError::InvalidConfig(m) => {
                assert!(m.contains("VOICEVOX"), "{m}");
                assert!(m.contains("style id"), "{m}");
            }
            other => panic!("got {other:?}"),
        }
        assert!(server.requests().is_empty());
        // Whitespace-only voice arg also falls back to (blank) default.
        let err2 = c
            .synthesize("hello", "  ", &SynthesizeOptions::default())
            .await
            .err()
            .expect("must error");
        assert!(matches!(err2, SpeechError::InvalidConfig(_)));
    }

    #[tokio::test]
    async fn happy_two_step_defaults_and_request_shape() {
        let wav: Vec<u8> = b"RIFF....WAVEfmt-fake".to_vec();
        let server = MockHttpServer::start([
            MockResponse::json(200, QUERY_JSON),
            MockResponse::bytes(200, "audio/wav", wav.clone()),
        ])
        .await;
        let c = client(format!("{}/", server.base_url()));
        let audio = collect(
            c.synthesize("テストです", "", &SynthesizeOptions::default())
                .await
                .expect("synthesize"),
        )
        .await;
        assert_eq!(audio, wav);

        let reqs = server.requests();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].method, "POST");
        // voice default " 3 " is trimmed to "3"; text percent-encoded.
        assert_eq!(
            reqs[0].path,
            "/audio_query?speaker=3&text=%E3%83%86%E3%82%B9%E3%83%88%E3%81%A7%E3%81%99"
        );
        assert_eq!(reqs[0].header("content-type"), Some("application/json"));
        assert!(reqs[0].body.is_empty(), "audio_query sends no body");
        assert_eq!(reqs[1].method, "POST");
        assert_eq!(reqs[1].path, "/synthesis?speaker=3");
        assert_eq!(reqs[1].header("content-type"), Some("application/json"));
        let sent = reqs[1].body_json();
        assert_eq!(sent["speedScale"], json!(1.0));
        assert_eq!(sent["pitchScale"], json!(0.0));
        assert_eq!(sent["intonationScale"], json!(1.0));
        assert_eq!(sent["volumeScale"], json!(1.0));
        // Server-provided non-scale fields preserved verbatim.
        assert_eq!(sent["kana"], json!("テスト"));
        assert_eq!(sent["outputSamplingRate"], json!(24000));
        assert_eq!(sent["accentPhrases"], json!([]));
    }

    #[tokio::test]
    async fn happy_two_step_voice_override_trimmed_and_options_and_extra_applied() {
        let server = MockHttpServer::start([
            MockResponse::json(200, QUERY_JSON),
            MockResponse::bytes(200, "audio/wav", vec![9, 8, 7]),
        ])
        .await;
        let mut extra = Map::new();
        extra.insert(
            "voiceSettings".to_string(),
            json!({"intonation": 1.5, "pitch": 0.5, "speed": 1.5, "volume": 0.5}),
        );
        let c = client_with_extra(server.base_url(), extra);
        let opts = SynthesizeOptions {
            speed: Some(2.0),
            volume: Some(0.25),
            // pitch/intonation fall back to provider_params from extra.
            ..Default::default()
        };
        let audio = collect(
            c.synthesize("hi & bye?", " 42 ", &opts)
                .await
                .expect("synth"),
        )
        .await;
        assert_eq!(audio, vec![9, 8, 7]);
        let reqs = server.requests();
        assert_eq!(
            reqs[0].path,
            "/audio_query?speaker=42&text=hi%20%26%20bye%3F"
        );
        assert_eq!(reqs[1].path, "/synthesis?speaker=42");
        let sent = reqs[1].body_json();
        assert_eq!(sent["speedScale"], json!(2.0), "option wins over extra");
        assert_eq!(sent["volumeScale"], json!(0.25), "option wins over extra");
        assert_eq!(sent["pitchScale"], json!(0.5), "extra fallback");
        assert_eq!(sent["intonationScale"], json!(1.5), "extra fallback");
    }

    #[tokio::test]
    async fn happy_non_object_audio_query_passed_through_to_synthesis() {
        let server = MockHttpServer::start([
            MockResponse::json(200, "[1,2,3]"),
            MockResponse::bytes(200, "audio/wav", vec![1]),
        ])
        .await;
        let c = client(server.base_url());
        let audio = collect(
            c.synthesize("x", "3", &SynthesizeOptions::default())
                .await
                .expect("synth"),
        )
        .await;
        assert_eq!(audio, vec![1]);
        assert_eq!(server.requests()[1].body_json(), json!([1, 2, 3]));
    }

    #[tokio::test]
    async fn happy_empty_wav_synthesis_returns_empty_stream() {
        let server =
            MockHttpServer::start([MockResponse::json(200, "{}"), MockResponse::empty(200)]).await;
        let c = client(server.base_url());
        let audio = collect(
            c.synthesize("x", "3", &SynthesizeOptions::default())
                .await
                .expect("synth"),
        )
        .await;
        assert!(audio.is_empty());
        assert_eq!(server.requests().len(), 2);
    }

    #[tokio::test]
    async fn step1_4xx_and_5xx_provider_error_only_one_request() {
        for (status, body) in [
            (400u16, "bad speaker"),
            (401, "unauthorized"),
            (500, "engine down"),
            (503, "busy"),
        ] {
            let server = MockHttpServer::start([MockResponse::text(status, body)]).await;
            let c = client(server.base_url());
            let err = c
                .synthesize("hello", "3", &SynthesizeOptions::default())
                .await
                .err()
                .expect("step1 error");
            match &err {
                SpeechError::Provider(m) => {
                    assert!(m.contains(&status.to_string()), "{m}");
                    assert!(m.contains(body), "{m}");
                    assert!(m.contains("audio_query"), "{m}");
                    assert!(m.contains("VOICEVOX"), "{m}");
                }
                other => panic!("status {status}: got {other:?}"),
            }
            assert_eq!(
                server.requests().len(),
                1,
                "status {status} must not reach synthesis"
            );
        }
    }

    #[tokio::test]
    async fn step2_4xx_and_5xx_provider_error_after_two_requests() {
        for (status, body) in [
            (400u16, "bad query"),
            (500, "synth exploded"),
            (502, "bad gw"),
        ] {
            let server = MockHttpServer::start([
                MockResponse::json(200, QUERY_JSON),
                MockResponse::text(status, body),
            ])
            .await;
            let c = client(server.base_url());
            let err = c
                .synthesize("hello", "3", &SynthesizeOptions::default())
                .await
                .err()
                .expect("step2 error");
            match &err {
                SpeechError::Provider(m) => {
                    assert!(m.contains(&status.to_string()), "{m}");
                    assert!(m.contains(body), "{m}");
                    assert!(m.contains("synthesis"), "{m}");
                }
                other => panic!("status {status}: got {other:?}"),
            }
            let reqs = server.requests();
            assert_eq!(reqs.len(), 2);
            assert!(reqs[1].path.starts_with("/synthesis?speaker=3"));
        }
    }

    #[tokio::test]
    async fn step1_malformed_or_empty_json_provider_error() {
        for body in ["not json at all", "", "{unclosed", "<html>err</html>"] {
            let server = MockHttpServer::start([MockResponse::text(200, body)]).await;
            let c = client(server.base_url());
            let err = c
                .synthesize("hello", "3", &SynthesizeOptions::default())
                .await
                .err()
                .expect("malformed json must error");
            match &err {
                SpeechError::Provider(m) => {
                    assert!(m.contains("/audio_query"), "{m}");
                    assert!(m.contains("not JSON"), "{m}");
                }
                other => panic!("body {body:?}: got {other:?}"),
            }
            assert_eq!(server.requests().len(), 1);
        }
    }

    #[tokio::test]
    async fn step1_connection_drop_is_transport_error() {
        let server = MockHttpServer::start([MockResponse::drop_connection()]).await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hello", "3", &SynthesizeOptions::default())
            .await
            .err()
            .expect("drop must error");
        assert!(
            matches!(err, SpeechError::Transport(_)),
            "expected Transport, got {err:?}"
        );
        assert_eq!(server.requests().len(), 1);
    }

    #[tokio::test]
    async fn step2_connection_drop_is_transport_error() {
        let server = MockHttpServer::start([
            MockResponse::json(200, QUERY_JSON),
            MockResponse::drop_connection(),
        ])
        .await;
        let c = client(server.base_url());
        let err = c
            .synthesize("hello", "3", &SynthesizeOptions::default())
            .await
            .err()
            .expect("drop must error");
        assert!(
            matches!(err, SpeechError::Transport(_)),
            "expected Transport, got {err:?}"
        );
        assert_eq!(server.requests().len(), 2);
    }

    #[tokio::test]
    async fn step1_valid_json_scalar_null_passes_through() {
        // `null` parses as JSON successfully; synthesis body becomes `null`.
        let server = MockHttpServer::start([
            MockResponse::json(200, "null"),
            MockResponse::bytes(200, "audio/wav", vec![5]),
        ])
        .await;
        let c = client(server.base_url());
        let audio = collect(
            c.synthesize("x", "3", &SynthesizeOptions::default())
                .await
                .expect("synth"),
        )
        .await;
        assert_eq!(audio, vec![5]);
        assert_eq!(server.requests()[1].body_json(), Value::Null);
    }
}
