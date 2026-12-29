// SPDX-License-Identifier: MIT

//! Deterministic loopback tests for the OpenAI-compatible (including Groq)
//! transcription client (`stt::OpenAiTranscribeClient`) against a local
//! `127.0.0.1:0` mock HTTP server.
//!
//! No network, no real models, no env-var races. Each test spins up its own
//! one-shot mock server via `common::serve_once`/`serve_once_with` and asserts
//! on the captured HTTP request and the mapped `SttError`.

mod common;

use std::time::Duration;

use anima_stt::stt::{OpenAiTranscribeClient, SttClient, SttError, SttRequest};
use anima_stt::SAMPLE_RATE_HZ;

use common::{serve_once, serve_once_with};

fn sample_request() -> SttRequest {
    SttRequest {
        pcm_s16le: vec![-32_768, -1, 0, 32_767],
        sample_rate: SAMPLE_RATE_HZ,
        language: None,
        model: None,
        prompt: None,
    }
}

/// Loopback URL whose listener has already been dropped, so a connection
/// attempt fails fast as refused rather than hanging.
fn dead_loopback_url() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind dead probe listener");
    let addr = listener.local_addr().expect("dead probe addr");
    drop(listener);
    format!("http://{addr}")
}

#[tokio::test]
async fn transcribe_success_returns_text_and_unicode() {
    let (base_url, _captured) = serve_once(r#"{"text":"héllo 🎧"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None);
    let text = client
        .transcribe_pcm(sample_request())
        .await
        .expect("valid JSON text field must succeed");
    assert_eq!(text, "héllo 🎧");
}

#[tokio::test]
async fn bearer_auth_header_forwarded_when_key_present() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, Some("sekrit".to_string()));
    let _ = client
        .transcribe_pcm(sample_request())
        .await
        .expect("transcription must succeed");
    let captured = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert_eq!(captured.header("authorization"), Some("Bearer sekrit"));
}

#[tokio::test]
async fn no_authorization_header_when_key_absent() {
    for key in [None, Some(String::new()), Some("   ".to_string())] {
        let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
        let client = OpenAiTranscribeClient::new(&base_url, key);
        let _ = client
            .transcribe_pcm(sample_request())
            .await
            .expect("keyless transcription must succeed against mock");
        let captured = captured
            .recv_timeout(Duration::from_secs(10))
            .expect("mock server must receive the request");
        assert_eq!(captured.header("authorization"), None);
    }
}

#[tokio::test]
async fn multipart_file_model_response_format_forwarded() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None).with_model("whisper-large-v3-turbo");
    let _ = client
        .transcribe_pcm(sample_request())
        .await
        .expect("transcription must succeed");
    let captured = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert_eq!(captured.method, "POST");
    assert_eq!(captured.path, "/audio/transcriptions");
    assert!(captured.body_contains(b"name=\"file\"; filename=\"audio.wav\""));
    assert!(captured.body_contains(b"Content-Type: audio/wav"));
    assert!(captured.body_contains(b"RIFF"));
    assert!(captured.body_contains(b"name=\"model\""));
    assert!(captured.body_contains(b"whisper-large-v3-turbo"));
    assert!(captured.body_contains(b"name=\"response_format\""));
    assert!(captured.body_contains(b"json"));
}

#[tokio::test]
async fn language_and_prompt_parts_sent_only_when_set() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None);
    let mut request = sample_request();
    request.language = Some("en".to_string());
    request.prompt = Some("bias toward proper nouns".to_string());
    let _ = client
        .transcribe_pcm(request)
        .await
        .expect("transcription must succeed");
    let captured = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert!(captured.body_contains(b"name=\"language\""));
    assert!(captured.body_contains(b"en"));
    assert!(captured.body_contains(b"name=\"prompt\""));
    assert!(captured.body_contains(b"bias toward proper nouns"));
}

#[tokio::test]
async fn request_model_override_beats_client_default() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None).with_model("client-model");
    let mut request = sample_request();
    request.model = Some("request-model".to_string());
    let _ = client
        .transcribe_pcm(request)
        .await
        .expect("transcription must succeed");
    let captured = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert!(captured.body_contains(b"name=\"model\""));
    assert!(captured.body_contains(b"request-model"));
    assert!(!captured.body_contains(b"client-model"));
}

#[tokio::test]
async fn http_error_maps_to_provider_error() {
    let (base_url, _captured) = serve_once_with(401, "Unauthorized", r#"{"error":"bad api key"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, Some("wrong-key".to_string()));
    let err = client
        .transcribe_pcm(sample_request())
        .await
        .expect_err("401 must fail");
    match err {
        SttError::Provider { status, body } => {
            assert_eq!(status, 401);
            assert!(body.contains("bad api key"));
        }
        other => panic!("expected SttError::Provider, got {other:?}"),
    }
}

#[tokio::test]
async fn empty_pcm_rejected_before_network() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None);
    let err = client
        .transcribe_pcm(SttRequest {
            pcm_s16le: Vec::new(),
            sample_rate: SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        })
        .await
        .expect_err("empty PCM must be rejected");
    assert!(matches!(err, SttError::Config(_)));
    // The mock server must never have been contacted.
    assert!(captured.recv_timeout(Duration::from_millis(500)).is_err());
}

#[tokio::test]
async fn missing_text_field_is_protocol_error() {
    let (base_url, _captured) = serve_once(r#"{"unexpected": true}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None);
    let err = client
        .transcribe_pcm(sample_request())
        .await
        .expect_err("missing text field must fail");
    assert!(matches!(err, SttError::Protocol(_)));
}

#[tokio::test]
async fn connection_refused_maps_to_http_error() {
    let client = OpenAiTranscribeClient::new(dead_loopback_url(), None);
    let err = client
        .transcribe_pcm(sample_request())
        .await
        .expect_err("connection to a dead port must fail");
    assert!(
        matches!(err, SttError::Http(_)),
        "expected SttError::Http, got {err:?}"
    );
}

fn groq_request() -> SttRequest {
    SttRequest {
        pcm_s16le: vec![0, 100, -100],
        sample_rate: SAMPLE_RATE_HZ,
        language: None,
        model: None,
        prompt: None,
    }
}

#[tokio::test]
async fn groq_transcribe_success_returns_text() {
    let (base_url, captured) = serve_once(r#"{"text":"transcription from groq"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, Some("gsk-test-key".to_string()))
        .with_model("whisper-large-v3-turbo");

    let text = client
        .transcribe_pcm(groq_request())
        .await
        .expect("successful transcription must return text");
    assert_eq!(text, "transcription from groq");

    let cap = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert_eq!(cap.method, "POST");
    assert_eq!(cap.path, "/audio/transcriptions");
    assert_eq!(cap.header("authorization"), Some("Bearer gsk-test-key"));
    assert!(cap.body_contains(b"whisper-large-v3-turbo"));
}

#[tokio::test]
async fn groq_bearer_auth_and_model_forwarded() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, Some("sekrit".to_string()))
        .with_model("client-model");
    let mut req = groq_request();
    req.model = Some("request-model".to_string());
    let _ = client
        .transcribe_pcm(req)
        .await
        .expect("transcription must succeed");

    let cap = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert_eq!(cap.header("authorization"), Some("Bearer sekrit"));
    assert!(cap.body_contains(b"name=\"model\""));
    assert!(cap.body_contains(b"request-model"));
    assert!(!cap.body_contains(b"client-model"));
    assert!(cap.body_contains(b"name=\"response_format\""));
    assert!(cap.body_contains(b"name=\"file\"; filename=\"audio.wav\""));
    assert!(cap.body_contains(b"Content-Type: audio/wav"));
}

#[tokio::test]
async fn groq_no_key_no_authorization_header() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None);
    let _ = client
        .transcribe_pcm(groq_request())
        .await
        .expect("keyless transcription must succeed");

    let cap = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert_eq!(cap.header("authorization"), None);
    assert!(!cap
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("authorization")));
}

#[tokio::test]
async fn groq_http_error_maps_to_provider_error() {
    let (base_url, _captured) =
        serve_once_with(401, "Unauthorized", r#"{"error":"invalid API key"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, Some("k".to_string()));
    let err = client
        .transcribe_pcm(groq_request())
        .await
        .expect_err("401 must map to a provider error");
    match err {
        SttError::Provider { status, body } => {
            assert_eq!(status, 401);
            assert_eq!(body, r#"{"error":"invalid API key"}"#);
        }
        other => panic!("expected SttError::Provider, got {other:?}"),
    }
}

#[tokio::test]
async fn groq_multipart_contains_wav_file_part() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None);
    let mut req = groq_request();
    req.pcm_s16le = vec![-32768, 32767];
    req.sample_rate = SAMPLE_RATE_HZ;
    let _ = client
        .transcribe_pcm(req)
        .await
        .expect("transcription must succeed");

    let cap = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert_eq!(cap.method, "POST");
    assert_eq!(cap.path, "/audio/transcriptions");
    assert!(cap.body_contains(b"name=\"file\"; filename=\"audio.wav\""));
    assert!(cap.body_contains(b"Content-Type: audio/wav"));
    let riff_pos = cap
        .body
        .windows(4)
        .position(|w| w == b"RIFF")
        .expect("multipart body must contain a RIFF/WAV file part");
    let wav = &cap.body[riff_pos..];
    assert!(wav.len() >= 44);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(
        u32::from_le_bytes(wav[24..28].try_into().unwrap()),
        SAMPLE_RATE_HZ
    );
}
