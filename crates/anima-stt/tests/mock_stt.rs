// SPDX-License-Identifier: MIT

//! End-to-end test of the OpenAI-compatible transcription path against a
//! mock TCP server, plus VAD-capture-independent client behavior.

mod common;

use std::time::Duration;

use anima_stt::stt::{OpenAiTranscribeClient, SttClient, SttError, SttRequest};

use common::serve_once;

#[tokio::test]
async fn transcribe_pcm_roundtrip_against_mock_server() {
    let (base_url, captured) = serve_once(r#"{"text":"integration transcript"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, Some("test-key".to_string()));

    // 0.25 s of a 440 Hz sine — real bytes through the WAV encoder + multipart.
    let pcm: Vec<i16> = (0..4000)
        .map(|i| {
            ((i as f32 * 440.0 * std::f32::consts::TAU / 16_000.0).sin() * 0.5 * i16::MAX as f32)
                as i16
        })
        .collect();
    let mut request = SttRequest {
        pcm_s16le: pcm.clone(),
        sample_rate: anima_stt::SAMPLE_RATE_HZ,
        language: None,
        model: None,
        prompt: None,
    };
    request.language = Some("en".to_string());
    let text = client
        .transcribe_pcm(request)
        .await
        .expect("transcription must succeed");
    assert_eq!(text, "integration transcript");

    let captured = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert_eq!(captured.method, "POST");
    assert_eq!(captured.path, "/audio/transcriptions");
    assert_eq!(captured.header("authorization"), Some("Bearer test-key"));

    let content_type = captured
        .header("content-type")
        .expect("multipart content-type");
    assert!(
        content_type.starts_with("multipart/form-data; boundary="),
        "expected multipart/form-data with boundary, got: {content_type}"
    );

    // The multipart body: file part named audio.wav, model, response_format, language.
    assert!(captured.body_contains(b"name=\"file\"; filename=\"audio.wav\""));
    assert!(captured.body_contains(b"Content-Type: audio/wav"));
    assert!(captured.body_contains(b"RIFF"));
    assert!(captured.body_contains(b"name=\"model\""));
    assert!(captured.body_contains(b"whisper-1"));
    assert!(captured.body_contains(b"name=\"response_format\""));
    assert!(captured.body_contains(b"json"));
    assert!(captured.body_contains(b"name=\"language\""));
    // 44-byte WAV header + 2 bytes/sample must be present in the body.
    let body_len = captured.body.len();
    assert!(
        body_len > 44 + pcm.len() * 2,
        "body must contain the full WAV payload, got {body_len}"
    );
}

#[tokio::test]
async fn multipart_preserves_request_rate_and_signed_pcm() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None);
    let mut request = SttRequest {
        pcm_s16le: vec![-32768, -1, 0, 32767],
        sample_rate: anima_stt::SAMPLE_RATE_HZ,
        language: None,
        model: None,
        prompt: None,
    };
    request.sample_rate = 8000;
    let text = client
        .transcribe_pcm(request)
        .await
        .expect("transcription must succeed");
    assert_eq!(text, "ok");

    let captured = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    let riff_start = captured
        .body
        .windows(4)
        .position(|window| window == b"RIFF")
        .expect("multipart body must contain the file part RIFF header");
    let wav = &captured.body[riff_start..];
    assert!(wav.len() >= 52, "WAV must contain header and 4 samples");
    let sample_rate = u32::from_le_bytes(wav[24..28].try_into().expect("sample rate bytes"));
    let byte_rate = u32::from_le_bytes(wav[28..32].try_into().expect("byte rate bytes"));
    let data_len = u32::from_le_bytes(wav[40..44].try_into().expect("data length bytes"));
    assert_eq!(sample_rate, 8000);
    assert_eq!(byte_rate, 16000);
    assert_eq!(data_len, 8);
    assert_eq!(
        &wav[44..52],
        [0x00, 0x80, 0xff, 0xff, 0x00, 0x00, 0xff, 0x7f]
    );
}

#[tokio::test]
async fn model_override_is_forwarded() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None).with_model("whisper-large-v3-turbo");
    let request = SttRequest {
        pcm_s16le: vec![0; 1600],
        sample_rate: anima_stt::SAMPLE_RATE_HZ,
        language: None,
        model: None,
        prompt: None,
    };
    let _ = client
        .transcribe_pcm(request)
        .await
        .expect("transcription must succeed");
    let captured = captured.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(captured.body_contains(b"whisper-large-v3-turbo"));
}

#[tokio::test]
async fn transcription_model_overrides_are_isolated() {
    let (base_url_a, captured_a) = serve_once(r#"{"text":"transcript a"}"#);
    let (base_url_b, captured_b) = serve_once(r#"{"text":"transcript b"}"#);
    let client_a = OpenAiTranscribeClient::new(&base_url_a, None).with_model("model-a");
    let client_b = OpenAiTranscribeClient::new(&base_url_b, None).with_model("model-b");

    let text_a = client_a
        .transcribe_pcm(SttRequest {
            pcm_s16le: vec![0; 1600],
            sample_rate: anima_stt::SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        })
        .await
        .expect("model-a transcription must succeed");
    let text_b = client_b
        .transcribe_pcm(SttRequest {
            pcm_s16le: vec![0; 1600],
            sample_rate: anima_stt::SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        })
        .await
        .expect("model-b transcription must succeed");

    assert_eq!(text_a, "transcript a");
    assert_eq!(text_b, "transcript b");

    let req_a = captured_a.recv_timeout(Duration::from_secs(10)).unwrap();
    let req_b = captured_b.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(req_a.body_contains(b"name=\"model\""));
    assert!(req_a.body_contains(b"model-a"));
    assert!(!req_a.body_contains(b"model-b"));
    assert!(req_b.body_contains(b"name=\"model\""));
    assert!(req_b.body_contains(b"model-b"));
    assert!(!req_b.body_contains(b"model-a"));
}

#[tokio::test]
async fn http_error_maps_to_provider_error() {
    let (base_url, _captured) =
        common::serve_once_with(401, "Unauthorized", r#"{"error":"bad api key"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, Some("wrong-key".to_string()));
    let request = SttRequest {
        pcm_s16le: vec![0; 1600],
        sample_rate: anima_stt::SAMPLE_RATE_HZ,
        language: None,
        model: None,
        prompt: None,
    };
    let err = client
        .transcribe_pcm(request)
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
async fn empty_pcm_is_rejected_before_network() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None);
    let err = client
        .transcribe_pcm(SttRequest {
            pcm_s16le: vec![],
            sample_rate: anima_stt::SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        })
        .await
        .expect_err("empty PCM must be rejected");
    assert!(matches!(err, SttError::Config(_)));
    // The mock server should never have been contacted.
    assert!(captured.recv_timeout(Duration::from_millis(500)).is_err());
}

#[tokio::test]
async fn request_model_and_prompt_override_client_defaults() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None).with_model("client-model");
    let mut request = SttRequest {
        pcm_s16le: vec![0; 1600],
        sample_rate: anima_stt::SAMPLE_RATE_HZ,
        language: None,
        model: None,
        prompt: None,
    };
    request.model = Some("request-model".to_string());
    request.prompt = Some("bias toward proper nouns".to_string());
    let _ = client
        .transcribe_pcm(request)
        .await
        .expect("transcription must succeed");
    let captured = captured.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(captured.body_contains(b"name=\"model\""));
    assert!(captured.body_contains(b"request-model"));
    assert!(!captured.body_contains(b"client-model"));
    assert!(captured.body_contains(b"name=\"prompt\""));
    assert!(captured.body_contains(b"bias toward proper nouns"));
    // Language was not set on the request, so no language part is sent.
    assert!(!captured.body_contains(b"name=\"language\""));
}

#[tokio::test]
async fn missing_text_field_is_protocol_error() {
    let (base_url, _captured) = serve_once(r#"{"unexpected": true}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None);
    let err = client
        .transcribe_pcm(SttRequest {
            pcm_s16le: vec![0; 1600],
            sample_rate: anima_stt::SAMPLE_RATE_HZ,
            language: None,
            model: None,
            prompt: None,
        })
        .await
        .expect_err("missing text field must fail");
    assert!(matches!(err, SttError::Protocol(_)));
}
