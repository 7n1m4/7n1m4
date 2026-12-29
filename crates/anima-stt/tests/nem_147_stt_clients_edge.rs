// SPDX-License-Identifier: MIT

//! OpenAI-compatible configuration and request validation without network access.

use anima_stt::{OpenAiTranscribeClient, SttRequest, SAMPLE_RATE_HZ};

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
