// SPDX-License-Identifier: MIT

//! Unspeech proxy client (Azure/Microsoft, Deepgram, Alibaba, Volcengine).
//!
//! The AIRI frontend never talks to these providers natively; it points xsai's
//! `generateSpeech` at an `unspeech` instance (default public instance
//! `https://unspeech.hyp3r.link/v1/`) with a provider-prefixed model id
//! (`microsoft/v1`, `deepgram/aura-2`, `alibaba/cosyvoice-v2`, `volcengine/v1`).
//!
//! Wire body (observed via `node_modules/unspeech/dist/index.mjs` and
//! `node_modules/@xsai/generate-speech/dist/index.js`):
//!
//! ```json
//! {
//!   "model": "microsoft/v1",
//!   "input": "…",
//!   "voice": "Aria",
//!   "extra_body": { "region": "westus", "sample_rate": 24000 }
//! }
//! ```
//!
//! The unspeech server relays `extra_body` to the upstream provider unchanged; inner
//! keys are snake_case **as produced by the frontend's own `objCamelToSnake` call**.
//! Callers must therefore pass wire-shaped keys in `extra.extra_body` / `options.extra`
//! (e.g. `deployment_id`, `region`, `sample_rate`, `pitch`, `rate`, `volume`,
//! `lang`, `gender`, `voice`, `disable_ssml`, or volcengine's `app`/`user`/`audio`).
//!
//! Volcengine additionally nests `app: {appid, token}` — the Vue code builds it from
//! `config.app.appId` (required) and the API key as token. The Rust port mirrors that:
//! `api_key` is the token, `extra.app_id` is the AppID.
//!
//! If the hosted unspeech instance is not reachable / not desired, point `base_url` at a
//! self-hosted unspeech (`http://localhost:5933/v1/`) or set `extra.extra_body` for a
//! direct upstream shim. There is no client-side fallback to the native vendor APIs.

use serde_json::{Map, Value};

use crate::client_common::{byte_stream, error_body, url_join};
use crate::error::SpeechError;
use crate::synth::SpeechSynthesizer;
use crate::types::{AudioStream, SynthesizeOptions};

/// Which unspeech upstream this instance fronts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UnspeechBackend {
    Microsoft,
    /// Deepgram Aura (`deepgram/{model}`).
    Deepgram,
    /// Alibaba Cloud Model Studio / CosyVoice (`alibaba/{model}`).
    Alibaba,
    /// Volcengine / ByteDance speech (`volcengine/{model}`).
    Volcengine,
}

impl UnspeechBackend {
    /// Model id prefix used on the wire.
    #[must_use]
    pub fn model_prefix(self) -> &'static str {
        match self {
            UnspeechBackend::Microsoft => "microsoft",
            UnspeechBackend::Deepgram => "deepgram",
            UnspeechBackend::Alibaba => "alibaba",
            UnspeechBackend::Volcengine => "volcengine",
        }
    }
}

/// Client for an unspeech proxy instance.
pub struct UnspeechProxyClient {
    pub(crate) id: String,
    pub(crate) backend: UnspeechBackend,
    pub(crate) base_url: String,
    pub(crate) api_key: String,
    pub(crate) model: String,
    pub(crate) voice: String,
    pub(crate) extra: Map<String, Value>,
    pub(crate) http: reqwest::Client,
}

impl UnspeechProxyClient {
    fn build_extra_body(&self, options: &SynthesizeOptions) -> Map<String, Value> {
        // Config-level extra_body (deployment-shaped), then options-level passthrough,
        // then backend-derived defaults. Options win over config; explicit backend
        // derivation (volcengine app block) only fills gaps.
        let mut body = Map::new();

        if let Some(configured) = self.extra.get("extra_body").and_then(Value::as_object) {
            body.extend(configured.clone());
        }
        body.extend(options.extra.clone());

        for key in ["pitch", "rate", "sample_rate", "volume"] {
            // Promote top-level provider extras into extra_body when they speak unspeech's language.
            if let Some(value) = self.extra.get(key) {
                body.entry(key.to_string()).or_insert_with(|| value.clone());
            }
        }

        match self.backend {
            UnspeechBackend::Volcengine => {
                let app_id = self
                    .extra
                    .get("app_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(app_id) = app_id {
                    let entry = body
                        .entry("app".to_string())
                        .or_insert_with(|| Value::Object(Map::new()));
                    if let Value::Object(app) = entry {
                        app.entry("appid".to_string())
                            .or_insert_with(|| Value::String(app_id.to_string()));
                        if !self.api_key.trim().is_empty() {
                            app.entry("token".to_string())
                                .or_insert_with(|| Value::String(self.api_key.clone()));
                        }
                    }
                }
            }
            UnspeechBackend::Microsoft => {
                for key in [
                    "deployment_id",
                    "region",
                    "sample_rate",
                    "lang",
                    "gender",
                    "voice",
                    "disable_ssml",
                ] {
                    if let Some(value) = self.extra.get(key) {
                        body.entry(key.to_string()).or_insert_with(|| value.clone());
                    }
                }
            }
            UnspeechBackend::Alibaba | UnspeechBackend::Deepgram => {}
        }

        body
    }

    fn full_url(&self) -> String {
        url_join(&self.base_url, "audio/speech")
    }
}

#[async_trait::async_trait]
impl SpeechSynthesizer for UnspeechProxyClient {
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
            return Err(SpeechError::InvalidConfig(format!(
                "API key required for unspeech proxy provider {}",
                self.id
            )));
        }
        if self.backend == UnspeechBackend::Volcengine
            && !self.extra.contains_key("app_id")
            && !self.extra.contains_key("extra_body")
        {
            return Err(SpeechError::InvalidConfig(
                "volcengine requires extra.app_id (the Volcengine AppID; config.app.appId in the Vue app)".into(),
            ));
        }

        let model = options
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.model.clone());
        let prefixed_model = if model.starts_with(&format!("{}/", self.backend.model_prefix())) {
            model
        } else {
            format!("{}/{model}", self.backend.model_prefix())
        };

        let resolved_voice = if voice.trim().is_empty() {
            self.voice.trim()
        } else {
            voice.trim()
        };

        let mut body = Map::new();
        body.insert("model".into(), Value::String(prefixed_model));
        body.insert("input".into(), Value::String(text.to_string()));
        if !resolved_voice.is_empty() {
            body.insert("voice".into(), Value::String(resolved_voice.to_string()));
        }
        let extra_body = self.build_extra_body(options);
        if !extra_body.is_empty() {
            body.insert("extra_body".into(), Value::Object(extra_body));
        }

        let client = &self.http;

        let resp = client
            .post(self.full_url())
            .bearer_auth(&self.api_key)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(&Value::Object(body))
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = error_body(resp).await;
            return Err(SpeechError::Provider(format!(
                "{} (unspeech) answered {} for audio/speech: {body}",
                self.id,
                status.as_u16()
            )));
        }
        Ok(byte_stream(resp.bytes_stream()))
    }
}

#[cfg(test)]
mod tdd_w019_tests {
    use super::*;
    use crate::error::SpeechError;
    use crate::synth::SpeechSynthesizer;
    use crate::test_http::{MockHttpServer, MockResponse};
    use futures_util::StreamExt;
    use serde_json::json;

    fn client(backend: UnspeechBackend, base_url: String) -> UnspeechProxyClient {
        UnspeechProxyClient {
            id: "unspeech-test".to_string(),
            backend,
            base_url,
            api_key: "secret-key".to_string(),
            model: "v1".to_string(),
            voice: "Aria".to_string(),
            extra: Map::new(),
            http: reqwest::Client::new(),
        }
    }

    fn with_extra(mut c: UnspeechProxyClient, extra: Map<String, Value>) -> UnspeechProxyClient {
        c.extra = extra;
        c
    }

    async fn collect(mut stream: AudioStream) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk.expect("audio chunk"));
        }
        out
    }

    #[test]
    fn backend_prefixes_and_id() {
        assert_eq!(UnspeechBackend::Microsoft.model_prefix(), "microsoft");
        assert_eq!(UnspeechBackend::Deepgram.model_prefix(), "deepgram");
        assert_eq!(UnspeechBackend::Alibaba.model_prefix(), "alibaba");
        assert_eq!(UnspeechBackend::Volcengine.model_prefix(), "volcengine");
        let c = client(UnspeechBackend::Microsoft, "http://x/v1/".into());
        assert_eq!(c.id(), "unspeech-test");
    }

    #[test]
    fn full_url_normalizes_trailing_slash() {
        assert_eq!(
            client(UnspeechBackend::Microsoft, "http://h/v1".into()).full_url(),
            "http://h/v1/audio/speech"
        );
        assert_eq!(
            client(UnspeechBackend::Microsoft, "http://h/v1/".into()).full_url(),
            "http://h/v1/audio/speech"
        );
        assert_eq!(
            client(UnspeechBackend::Microsoft, "http://h".into()).full_url(),
            "http://h/audio/speech"
        );
        // whitespace trimmed by url_join
        assert_eq!(
            client(UnspeechBackend::Microsoft, "  http://h/v1/  ".into()).full_url(),
            "http://h/v1/audio/speech"
        );
    }

    #[test]
    fn backend_serde_kebab() {
        assert_eq!(
            serde_json::to_value(UnspeechBackend::Microsoft).expect("ser"),
            json!("microsoft")
        );
        assert_eq!(
            serde_json::from_value::<UnspeechBackend>(json!("volcengine")).expect("de"),
            UnspeechBackend::Volcengine
        );
        assert!(serde_json::from_value::<UnspeechBackend>(json!("bogus")).is_err());
    }

    #[tokio::test]
    async fn empty_text_rejected_before_network() {
        let s = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(UnspeechBackend::Microsoft, s.base_url());
        for t in ["", "   ", "\t\n"] {
            let err = c
                .synthesize(t, "Aria", &SynthesizeOptions::default())
                .await
                .err()
                .expect("err");
            assert!(matches!(&err, SpeechError::InvalidConfig(m) if m.contains("empty text")), "{err:?}");
        }
        assert!(s.requests().is_empty());
    }

    #[tokio::test]
    async fn empty_api_key_rejected() {
        let s = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        for key in ["", "   "] {
            let mut c = client(UnspeechBackend::Deepgram, s.base_url());
            c.api_key = key.into();
            let err = c
                .synthesize("hi", "v", &SynthesizeOptions::default())
                .await
                .err()
                .expect("err");
            assert!(matches!(&err, SpeechError::InvalidConfig(m) if m.contains("unspeech-test")), "{err:?}");
        }
        assert!(s.requests().is_empty());
    }

    #[tokio::test]
    async fn volcengine_without_app_id_or_extra_body_rejected() {
        let s = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(UnspeechBackend::Volcengine, s.base_url());
        let err = c
            .synthesize("hi", "v", &SynthesizeOptions::default())
            .await
            .err()
            .expect("err");
        assert!(matches!(&err, SpeechError::InvalidConfig(m) if m.contains("app_id")), "{err:?}");
        assert!(s.requests().is_empty());
        // extra_body presence satisfies gate (even without app_id)
        let mut extra = Map::new();
        extra.insert("extra_body".into(), json!({"app": {"appid": "1"}}));
        let c2 = with_extra(client(UnspeechBackend::Volcengine, s.base_url()), extra);
        assert!(c2.synthesize("hi", "v", &SynthesizeOptions::default()).await.is_ok());
    }

    #[tokio::test]
    async fn microsoft_happy_path_headers_body_audio() {
        let s = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![9, 8, 7])]).await;
        let mut extra = Map::new();
        extra.insert("region".into(), json!("westus"));
        extra.insert("deployment_id".into(), json!("dep1"));
        extra.insert("disable_ssml".into(), json!(true));
        let c = with_extra(client(UnspeechBackend::Microsoft, format!("{}/v1", s.base_url())), extra);
        let out = collect(c.synthesize("hello", "", &SynthesizeOptions::default()).await.expect("ok")).await;
        assert_eq!(out, vec![9, 8, 7]);
        let reqs = s.requests();
        assert_eq!(reqs.len(), 1);
        let r = &reqs[0];
        assert_eq!(r.method, "POST");
        assert_eq!(r.path, "/v1/audio/speech");
        assert_eq!(r.header("authorization"), Some("Bearer secret-key"));
        assert!(r.header("content-type").expect("ct").contains("application/json"));
        let b = r.body_json();
        assert_eq!(b["model"], json!("microsoft/v1"));
        assert_eq!(b["input"], json!("hello"));
        assert_eq!(b["voice"], json!("Aria")); // fallback to client voice
        assert_eq!(b["extra_body"]["region"], json!("westus"));
        assert_eq!(b["extra_body"]["deployment_id"], json!("dep1"));
        assert_eq!(b["extra_body"]["disable_ssml"], json!(true));
        assert!(b.get("speed").is_none());
    }

    #[tokio::test]
    async fn model_prefixing_and_overrides() {
        let s = MockHttpServer::start([
            MockResponse::bytes(200, "audio/mpeg", vec![1]),
            MockResponse::bytes(200, "audio/mpeg", vec![2]),
            MockResponse::bytes(200, "audio/mpeg", vec![3]),
            MockResponse::bytes(200, "audio/mpeg", vec![4]),
        ]).await;
        let mut c2 = client(UnspeechBackend::Deepgram, s.base_url());
        c2.model = "aura-2".into();
        // already prefixed via options -> unchanged
        let o = SynthesizeOptions { model: Some("deepgram/aura-2".into()), ..Default::default() };
        let _ = c2.synthesize("a", "nova", &o).await.expect("ok");
        // unprefixed options model -> prefixed
        let o = SynthesizeOptions { model: Some(" aura-1 ".into()), ..Default::default() };
        let _ = c2.synthesize("b", "nova", &o).await.expect("ok");
        // blank options model -> config model prefixed
        let o = SynthesizeOptions { model: Some("  ".into()), ..Default::default() };
        let _ = c2.synthesize("c", "nova", &o).await.expect("ok");
        // foreign prefix -> backend prefix prepended
        let o = SynthesizeOptions { model: Some("openai/tts-1".into()), ..Default::default() };
        let _ = c2.synthesize("d", "nova", &o).await.expect("ok");
        let reqs = s.requests();
        assert_eq!(reqs[0].body_json()["model"], json!("deepgram/aura-2"));
        assert_eq!(reqs[1].body_json()["model"], json!("deepgram/aura-1")); // trimmed
        assert_eq!(reqs[2].body_json()["model"], json!("deepgram/aura-2"));
        assert_eq!(reqs[3].body_json()["model"], json!("deepgram/openai/tts-1"));
    }

    #[tokio::test]
    async fn voice_trim_and_omission() {
        let s = MockHttpServer::start([
            MockResponse::bytes(200, "audio/mpeg", vec![1]),
            MockResponse::bytes(200, "audio/mpeg", vec![2]),
            MockResponse::bytes(200, "audio/mpeg", vec![3]),
        ]).await;
        let mut c = client(UnspeechBackend::Alibaba, s.base_url());
        c.voice = "  ".into();
        let _ = c.synthesize("x", "  Long  ", &SynthesizeOptions::default()).await.expect("o1");
        let _ = c.synthesize("y", "  ", &SynthesizeOptions::default()).await.expect("o2");
        let _ = c.synthesize("z", "", &SynthesizeOptions::default()).await.expect("o3");
        let reqs = s.requests();
        assert_eq!(reqs[0].body_json()["voice"], json!("Long"));
        assert!(reqs[1].body_json().get("voice").is_none(), "blank voice omitted");
        assert!(reqs[2].body_json().get("extra_body").is_none(), "no extra when empty");
    }

    #[tokio::test]
    async fn extra_body_merge_precedence() {
        let s = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let mut extra = Map::new();
        extra.insert("extra_body".into(), json!({"region": "from-config", "sample_rate": 24000, "lang": "en"}));
        extra.insert("pitch".into(), json!(1.5));
        extra.insert("rate".into(), json!(1.1));
        // Microsoft promotion should NOT override extra_body/config values (or_insert)
        let c = with_extra(client(UnspeechBackend::Microsoft, s.base_url()), extra);
        let mut opts = SynthesizeOptions::default();
        opts.extra.insert("sample_rate".into(), json!(44100)); // options win over config extra_body
        opts.extra.insert("custom_key".into(), json!("kept"));
        let _ = c.synthesize("hi", "Aria", &opts).await.expect("ok");
        let eb = s.requests()[0].body_json()["extra_body"].clone();
        assert_eq!(eb["sample_rate"], json!(44100));
        assert_eq!(eb["region"], json!("from-config"));
        assert_eq!(eb["lang"], json!("en"));
        assert_eq!(eb["pitch"], json!(1.5));
        assert_eq!(eb["rate"], json!(1.1));
        assert_eq!(eb["custom_key"], json!("kept"));
    }

    #[tokio::test]
    async fn generic_promotion_for_deepgram_and_alibaba() {
        let s = MockHttpServer::start([
            MockResponse::bytes(200, "audio/mpeg", vec![1]),
            MockResponse::bytes(200, "audio/mpeg", vec![2]),
        ]).await;
        for backend in [UnspeechBackend::Deepgram, UnspeechBackend::Alibaba] {
            let mut extra = Map::new();
            extra.insert("pitch".into(), json!(2));
            extra.insert("volume".into(), json!(0.5));
            extra.insert("region".into(), json!("should-not-promote"));
            let c = with_extra(client(backend, s.base_url()), extra);
            let _ = c.synthesize("hi", "v", &SynthesizeOptions::default()).await.expect("ok");
        }
        let reqs = s.requests();
        for r in &reqs {
            let eb = r.body_json()["extra_body"].clone();
            assert_eq!(eb["pitch"], json!(2));
            assert_eq!(eb["volume"], json!(0.5));
            assert!(eb.get("region").is_none(), "region only promoted for Microsoft");
        }
    }

    #[tokio::test]
    async fn microsoft_promotes_all_keys_but_options_win() {
        let s = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let mut extra = Map::new();
        for k in ["deployment_id", "region", "lang", "gender", "voice", "disable_ssml"] {
            extra.insert(k.into(), json!(format!("{k}-val")));
        }
        extra.insert("sample_rate".into(), json!(16000));
        let c = with_extra(client(UnspeechBackend::Microsoft, s.base_url()), extra);
        let mut opts = SynthesizeOptions::default();
        opts.extra.insert("region".into(), json!("option-region"));
        let _ = c.synthesize("hi", "Aria", &opts).await.expect("ok");
        let eb = s.requests()[0].body_json()["extra_body"].clone();
        assert_eq!(eb["deployment_id"], json!("deployment_id-val"));
        assert_eq!(eb["region"], json!("option-region"));
        assert_eq!(eb["lang"], json!("lang-val"));
        assert_eq!(eb["gender"], json!("gender-val"));
        assert_eq!(eb["voice"], json!("voice-val"));
        assert_eq!(eb["disable_ssml"], json!("disable_ssml-val")); // string passthrough verbatim
        assert_eq!(eb["sample_rate"], json!(16000));
    }

    #[tokio::test]
    async fn volcengine_app_block_derivation() {
        let s = MockHttpServer::start([MockResponse::bytes(200, "audio/opus", vec![5])]).await;
        let mut extra = Map::new();
        extra.insert("app_id".into(), json!(" 12345 "));
        extra.insert("extra_body".into(), json!({"audio": {"encoding": "mp3"}}));
        let c = with_extra(client(UnspeechBackend::Volcengine, s.base_url()), extra);
        let _ = c.synthesize("hi", "spk", &SynthesizeOptions::default()).await.expect("ok");
        let b = s.requests()[0].body_json();
        assert_eq!(b["model"], json!("volcengine/v1"));
        assert_eq!(b["extra_body"]["app"]["appid"], json!("12345")); // trimmed
        assert_eq!(b["extra_body"]["app"]["token"], json!("secret-key"));
        assert_eq!(b["extra_body"]["audio"]["encoding"], json!("mp3"));
    }

    #[tokio::test]
    async fn volcengine_existing_app_wins_and_blank_app_id_no_block() {
        let s = MockHttpServer::start([
            MockResponse::bytes(200, "audio/mpeg", vec![1]),
            MockResponse::bytes(200, "audio/mpeg", vec![2]),
        ]).await;
        // existing app in extra_body/options not overwritten
        let mut extra = Map::new();
        extra.insert("app_id".into(), json!("999"));
        extra.insert("extra_body".into(), json!({"app": {"appid": "keep", "token": "keep-tok"}}));
        let c = with_extra(client(UnspeechBackend::Volcengine, s.base_url()), extra);
        let _ = c.synthesize("hi", "v", &SynthesizeOptions::default()).await.expect("ok");
        let eb = s.requests()[0].body_json()["extra_body"].clone();
        assert_eq!(eb["app"]["appid"], json!("keep"));
        assert_eq!(eb["app"]["token"], json!("keep-tok"));
        // blank app_id with extra_body present: gate passes, no app derived
        let mut extra2 = Map::new();
        extra2.insert("app_id".into(), json!("   "));
        extra2.insert("extra_body".into(), json!({"user": "u1"}));
        let c2 = with_extra(client(UnspeechBackend::Volcengine, s.base_url()), extra2);
        let _ = c2.synthesize("hi", "v", &SynthesizeOptions::default()).await.expect("ok");
        let eb2 = s.requests()[1].body_json()["extra_body"].clone();
        assert!(eb2.get("app").is_none());
        assert_eq!(eb2["user"], json!("u1"));
    }

    #[tokio::test]
    async fn volcengine_non_string_app_id_no_block_and_nonobject_app_passthrough() {
        let s = MockHttpServer::start([
            MockResponse::bytes(200, "audio/mpeg", vec![1]),
            MockResponse::bytes(200, "audio/mpeg", vec![2]),
        ]).await;
        let mut extra = Map::new();
        extra.insert("app_id".into(), json!(42)); // non-string
        extra.insert("extra_body".into(), json!({"x": 1}));
        let c = with_extra(client(UnspeechBackend::Volcengine, s.base_url()), extra);
        let _ = c.synthesize("hi", "v", &SynthesizeOptions::default()).await.expect("ok");
        assert!(s.requests()[0].body_json()["extra_body"].get("app").is_none());
        // app already a non-object via options: derivation must not panic/overwrite
        let mut extra2 = Map::new();
        extra2.insert("app_id".into(), json!("777"));
        let c2 = with_extra(client(UnspeechBackend::Volcengine, s.base_url()), extra2);
        let mut opts = SynthesizeOptions::default();
        opts.extra.insert("app".into(), json!("literal"));
        let _ = c2.synthesize("hi", "v", &opts).await.expect("ok");
        assert_eq!(s.requests()[1].body_json()["extra_body"]["app"], json!("literal"));
    }

    #[tokio::test]
    async fn non_object_extra_body_ignored() {
        let s = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let mut extra = Map::new();
        extra.insert("extra_body".into(), json!("not-an-object"));
        let c = with_extra(client(UnspeechBackend::Deepgram, s.base_url()), extra);
        let _ = c.synthesize("hi", "v", &SynthesizeOptions::default()).await.expect("ok");
        assert!(s.requests()[0].body_json().get("extra_body").is_none());
    }

    #[tokio::test]
    async fn error_statuses_become_provider_errors() {
        let s = MockHttpServer::start([
            MockResponse::text(400, "bad request detail"),
            MockResponse::json(401, r#"{"error":"unauthorized"}"#),
            MockResponse::text(500, "upstream exploded"),
            MockResponse::empty(503),
        ]).await;
        let c = client(UnspeechBackend::Microsoft, s.base_url());
        for code in [400u16, 401, 500, 503] {
            let err = c.synthesize("hi", "Aria", &SynthesizeOptions::default()).await.err().expect("err");
            assert!(matches!(&err, SpeechError::Provider(m) if m.contains(&code.to_string()) && m.contains("unspeech-test") && m.contains("audio/speech")), "{code} {err:?}");
        }
        // Exhausted mock queue defaults to a 500 Provider error.
        let err = c.synthesize("hi", "Aria", &SynthesizeOptions::default()).await.err().expect("err");
        assert!(matches!(&err, SpeechError::Provider(m) if m.contains("500")), "{err:?}");
        // body text present for 400/500 in captured errors verified above via contains check pattern; re-check one:
        let s2 = MockHttpServer::start([MockResponse::text(429, "rate limited xyz")]).await;
        let c2 = client(UnspeechBackend::Deepgram, s2.base_url());
        let e = c2.synthesize("hi", "v", &SynthesizeOptions::default()).await.err().expect("e");
        assert!(e.to_string().contains("rate limited xyz"), "{e}");
    }

    #[tokio::test]
    async fn drop_connection_is_transport_error() {
        let s = MockHttpServer::start([MockResponse::drop_connection()]).await;
        let c = client(UnspeechBackend::Alibaba, s.base_url());
        let err = c.synthesize("hi", "v", &SynthesizeOptions::default()).await.err().expect("err");
        assert!(matches!(err, SpeechError::Transport(_)), "{err:?}");
    }

    #[tokio::test]
    async fn empty_success_body_yields_empty_audio() {
        let s = MockHttpServer::start([MockResponse::empty(200)]).await;
        let c = client(UnspeechBackend::Deepgram, s.base_url());
        let out = collect(c.synthesize("hi", "v", &SynthesizeOptions::default()).await.expect("ok")).await;
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn whitespace_text_in_input_preserved_in_body() {
        let s = MockHttpServer::start([MockResponse::bytes(200, "audio/mpeg", vec![1])]).await;
        let c = client(UnspeechBackend::Microsoft, s.base_url());
        let _ = c.synthesize("  spaced  ", "Aria", &SynthesizeOptions::default()).await.expect("ok");
        assert_eq!(s.requests()[0].body_json()["input"], json!("  spaced  "));
    }
}
