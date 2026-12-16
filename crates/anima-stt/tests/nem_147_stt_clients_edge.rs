// SPDX-License-Identifier: MIT

//! Deterministic integration tests for STT client config/credential validation.
//!
//! Covers `crates/anima-stt/src/stt/{deepgram,aliyun,openai}.rs` public exports
//! only — no network, no real models, no env-var races.

use anima_stt::{
    AliyunNlsClient, AliyunNlsConfig, DeepgramStreamingClient, OpenAiTranscribeClient, SttRequest,
    SAMPLE_RATE_HZ,
};
use anima_stt::stt::parse_aliyun_ws_url;

// ---------------------------------------------------------------------------
// Deepgram
// ---------------------------------------------------------------------------

#[test]
fn deepgram_constructor_rejects_missing_or_empty_api_key() {
    assert!(DeepgramStreamingClient::new(None).is_err());
    assert!(DeepgramStreamingClient::new(Some(String::new())).is_err());
    assert!(DeepgramStreamingClient::new(Some("   ".to_string())).is_err());
    assert!(DeepgramStreamingClient::new(Some("dg-key".to_string())).is_ok());
}

#[test]
fn deepgram_listen_url_defaults_and_overrides() {
    let client = DeepgramStreamingClient::new(Some("dg-key".into())).unwrap();

    // Defaults: public endpoint, nova-3, fixed sample rate, stereo-off mono.
    let url = client.listen_url();
    assert!(url.starts_with("wss://api.deepgram.com/v1/listen?"));
    assert!(url.contains("model=nova-3"));
    assert!(url.contains("interim_results=true"));
    assert!(url.contains("encoding=linear16"));
    assert!(url.contains(&format!("sample_rate={SAMPLE_RATE_HZ}")));
    assert!(url.contains("channels=1"));

    // Overrides: base URL (trailing slash trimmed), model, language appended last.
    let overridden = client
        .with_base_url("wss://proxy.example.test/")
        .with_model("nova-2-general")
        .with_language("de-DE");
    let url = overridden.listen_url();
    assert!(url.starts_with("wss://proxy.example.test/v1/listen?"));
    assert!(url.contains("model=nova-2-general"));
    assert!(url.ends_with("&language=de-DE"));
    assert!(url.contains(&format!("sample_rate={SAMPLE_RATE_HZ}")));
}

// ---------------------------------------------------------------------------
// Aliyun
// ---------------------------------------------------------------------------

#[test]
fn aliyun_constructor_requires_app_key_token_and_validates_silence() {
    // Missing both app_key and token: error.
    assert!(AliyunNlsClient::new(AliyunNlsConfig::default()).is_err());

    // app_key only: error (no token).
    let app_only = AliyunNlsConfig {
        app_key: "ak-app".into(),
        ..Default::default()
    };
    assert!(AliyunNlsClient::new(app_only).is_err());

    // token only: error (no app_key).
    let token_only = AliyunNlsConfig {
        token: "tok".into(),
        ..Default::default()
    };
    assert!(AliyunNlsClient::new(token_only).is_err());

    // Both present: ok.
    let both = AliyunNlsConfig {
        app_key: "app".into(),
        token: "tok".into(),
        ..Default::default()
    };
    assert!(AliyunNlsClient::new(both.clone()).is_ok());

    // max_sentence_silence_ms: 199 err, 200 ok, 2000 ok, 2001 err.
    let mut cfg = both.clone();
    cfg.max_sentence_silence_ms = Some(199);
    assert!(AliyunNlsClient::new(cfg).is_err());

    let mut cfg = both.clone();
    cfg.max_sentence_silence_ms = Some(200);
    assert!(AliyunNlsClient::new(cfg).is_ok());

    let mut cfg = both.clone();
    cfg.max_sentence_silence_ms = Some(2000);
    assert!(AliyunNlsClient::new(cfg).is_ok());

    let mut cfg = both;
    cfg.max_sentence_silence_ms = Some(2001);
    assert!(AliyunNlsClient::new(cfg).is_err());
}

#[test]
fn aliyun_ws_url_default_and_region_overrides() {
    // Default public regions.
    assert_eq!(
        parse_aliyun_ws_url("cn-shanghai"),
        "wss://nls-gateway-cn-shanghai.aliyuncs.com/ws/v1"
    );
    assert_eq!(
        parse_aliyun_ws_url("cn-beijing"),
        "wss://nls-gateway-cn-beijing.aliyuncs.com/ws/v1"
    );
    assert_eq!(
        parse_aliyun_ws_url("cn-shenzhen"),
        "wss://nls-gateway-cn-shenzhen.aliyuncs.com/ws/v1"
    );

    // Internal regions map to the :80 -internal host.
    assert_eq!(
        parse_aliyun_ws_url("cn-shanghai-internal"),
        "wss://nls-gateway-cn-shanghai-internal.aliyuncs.com:80/ws/v1"
    );

    // Unknown regions keep the public pattern.
    assert_eq!(
        parse_aliyun_ws_url("eu-central-1"),
        "wss://nls-gateway-eu-central-1.aliyuncs.com/ws/v1"
    );
}

// ---------------------------------------------------------------------------
// OpenAI
// ---------------------------------------------------------------------------

#[test]
fn openai_empty_api_key_and_base_url_trimming_and_overrides() {
    // Empty / whitespace key collapses to None; construction is infallible.
    let client = OpenAiTranscribeClient::new("https://api.openai.com/v1/", None);
    assert_eq!(client.base_url(), "https://api.openai.com/v1");

    // Custom base URL, trailing slash trimmed.
    let custom = OpenAiTranscribeClient::new("https://proxy.test/v1/", Some("sk-123".into()));
    assert_eq!(custom.base_url(), "https://proxy.test/v1");

    // Debug reports key presence without leaking the key.
    let dbg = format!("{custom:?}");
    assert!(dbg.contains("api_key_configured: true"));
    assert!(!dbg.contains("sk-123"));

    let keyless = OpenAiTranscribeClient::new("https://proxy.test/v1", Some("   ".into()));
    let dbg = format!("{keyless:?}");
    assert!(dbg.contains("api_key_configured: false"));
}

#[test]
fn openai_request_language_model_and_sample_rate_zero_guard() {
    // Language and model are optionals carried by SttRequest.
    let req = SttRequest {
        pcm_s16le: vec![0, 1, -1],
        sample_rate: SAMPLE_RATE_HZ,
        language: Some("zh".into()),
        model: Some("whisper-large-v3".into()),
        prompt: Some("names: Anima".into()),
    };
    assert_eq!(req.language.as_deref(), Some("zh"));
    assert_eq!(req.model.as_deref(), Some("whisper-large-v3"));
    assert_eq!(req.prompt.as_deref(), Some("names: Anima"));

    // A zero sample rate is guarded: duration_ms returns 0, no division by zero.
    let zero_rate = SttRequest {
        pcm_s16le: vec![0; 100],
        sample_rate: 0,
        language: None,
        model: None,
        prompt: None,
    };
    assert_eq!(zero_rate.duration_ms(), 0);

    // Non-zero rate computes normally.
    let normal = SttRequest {
        pcm_s16le: vec![0; 8_000],
        sample_rate: SAMPLE_RATE_HZ,
        language: None,
        model: None,
        prompt: None,
    };
    assert_eq!(normal.duration_ms(), 500);
}
