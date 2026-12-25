// SPDX-License-Identifier: MIT

//! Edge-case tests for the public STT API.
//!
//! These tests are deterministic: no network, no real whisper model, no
//! env-var races with the crate's own unit tests (integration tests run in a
//! separate target).

#[cfg(feature = "whisper-local")]
use anima_stt::stt::whisper_local::{
    check_request, resolve_model_path, WhisperModelError, WhisperRunConfig,
};
use anima_stt::stt::{s16le_bytes, wav_bytes};
use anima_stt::{
    AliyunNlsClient, AliyunNlsConfig, DeepgramStreamingClient, SttError, SttEvent, SttRequest,
    SAMPLE_RATE_HZ,
};
#[cfg(feature = "whisper-local")]
use anima_stt::{SttClient, WhisperLocalClient};
#[cfg(feature = "whisper-local")]
use std::path::PathBuf;

fn mk_req(pcm: Vec<i16>, sample_rate: u32, language: Option<&str>) -> SttRequest {
    SttRequest {
        pcm_s16le: pcm,
        sample_rate,
        language: language.map(str::to_string),
        model: None,
        prompt: None,
    }
}

// ---------------------------------------------------------------------------
// 1. Request config round-trips its fields (including optionals).
// ---------------------------------------------------------------------------

#[test]
fn stt_request_fields_round_trip_preserves_all_optionals() {
    let original = SttRequest {
        pcm_s16le: vec![1, -2, 3],
        sample_rate: SAMPLE_RATE_HZ,
        language: Some("zh".to_string()),
        model: Some("whisper-large-v3".to_string()),
        prompt: Some("names: Anima".to_string()),
    };
    let cloned = original.clone();

    assert_eq!(cloned.pcm_s16le, vec![1, -2, 3]);
    assert_eq!(cloned.sample_rate, SAMPLE_RATE_HZ);
    assert_eq!(cloned.language.as_deref(), Some("zh"));
    assert_eq!(cloned.model.as_deref(), Some("whisper-large-v3"));
    assert_eq!(cloned.prompt.as_deref(), Some("names: Anima"));

    // Original is untouched by the clone mutation.
    assert_eq!(original.language.as_deref(), Some("zh"));

    // Duration: 3 samples at 16 kHz floors to 0 ms.
    assert_eq!(cloned.duration_ms(), 0);
}

// ---------------------------------------------------------------------------
// 2. Empty audio / invalid WAV header -> explicit error, no panic, no text.
// ---------------------------------------------------------------------------

#[cfg(feature = "whisper-local")]
#[test]
fn empty_audio_and_invalid_sample_rate_reject_without_fabrication() {
    // Empty PCM blob is rejected before any model or WAV work.
    let err = check_request(&mk_req(Vec::new(), SAMPLE_RATE_HZ, None)).unwrap_err();
    assert!(matches!(err, SttError::Config(_)));

    // A wrong sample rate is rejected and names the rate.
    let err = check_request(&mk_req(vec![0; 8000], 8000, None)).unwrap_err();
    let msg = match &err {
        SttError::Config(msg) => msg.clone(),
        other => panic!("expected Config, got {other:?}"),
    };
    assert!(msg.contains("8000") || msg.contains("16 kHz"), "got {msg}");
}

#[test]
fn empty_wav_has_valid_header() {
    let empty_wav = wav_bytes(&[], 8000);
    assert_eq!(empty_wav.len(), 44);
    assert_eq!(&empty_wav[0..4], b"RIFF");
    assert_eq!(&empty_wav[8..12], b"WAVE");
}

// ---------------------------------------------------------------------------
// 3. Missing credentials / missing local model path fail loudly.
// ---------------------------------------------------------------------------

#[test]
fn missing_credentials_fail_loudly() {
    // Deepgram requires a non-empty API key.
    let err = DeepgramStreamingClient::new(None).unwrap_err();
    assert!(matches!(err, SttError::Config(_)));
    assert!(err.to_string().contains("api_key"));

    // Aliyun requires both app_key and a pre-issued token.
    let err = AliyunNlsClient::new(AliyunNlsConfig::default()).unwrap_err();
    assert!(matches!(err, SttError::Config(_)));
}

#[cfg(feature = "whisper-local")]
#[tokio::test]
async fn missing_local_model_path_fails_without_fabricated_text() {
    let client = WhisperLocalClient::new(Some(PathBuf::from("/definitely/missing/model.bin")));
    let req = mk_req(vec![0; 1600], SAMPLE_RATE_HZ, None);

    let err = client.transcribe_pcm(req).await.unwrap_err();
    let msg = match &err {
        SttError::Config(msg) => msg.clone(),
        other => panic!("expected Config, got {other:?}"),
    };
    assert!(msg.contains("not found"), "got {msg}");
    assert!(!err.to_string().is_empty());
}

// ---------------------------------------------------------------------------
// 4. wav_bytes produces expected RIFF/WAVE header bytes and payload length.
// ---------------------------------------------------------------------------

#[test]
fn wav_bytes_produces_riff_wave_header_and_payload_length() {
    let samples = vec![-32768i16, -100, 0, 100, 32767];
    let wav = wav_bytes(&samples, SAMPLE_RATE_HZ);

    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(&wav[12..16], b"fmt ");
    assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16); // fmt chunk size
    assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1); // PCM
    assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1); // mono
    assert_eq!(
        u32::from_le_bytes(wav[24..28].try_into().unwrap()),
        SAMPLE_RATE_HZ
    );
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(
        u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize,
        samples.len() * 2
    );
    assert_eq!(wav.len(), 44 + samples.len() * 2);
    assert_eq!(
        u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize,
        wav.len() - 8
    );

    // Round-trip the payload sample-for-sample.
    for (i, &sample) in samples.iter().enumerate() {
        assert_eq!(
            i16::from_le_bytes([wav[44 + i * 2], wav[45 + i * 2]]),
            sample,
            "sample {i} mismatch"
        );
    }
}

// ---------------------------------------------------------------------------
// 5. Language / sample-rate option handling matches exact source behavior.
// ---------------------------------------------------------------------------

#[test]
fn language_and_sample_rate_option_handling_matches_source() {
    // SttRequest carries language through unchanged.
    let req = mk_req(vec![1, 2, 3], SAMPLE_RATE_HZ, Some("zh"));
    assert_eq!(req.language.as_deref(), Some("zh"));
    let req = mk_req(vec![1, 2, 3], SAMPLE_RATE_HZ, None);
    assert_eq!(req.language, None);
}

#[cfg(feature = "whisper-local")]
#[test]
fn whisper_language_and_sample_rate_option_handling_matches_source() {
    // WhisperRunConfig default auto-detects (None); empty string is distinct.
    let cfg = WhisperRunConfig::default();
    assert_eq!(cfg.language, None);
    assert!(!cfg.translate);
    assert!(cfg.no_context);
    assert!(cfg.suppress_blank);
    assert!((1..=8).contains(&cfg.n_threads));

    let mut cfg = cfg.clone();
    cfg.language = Some(String::new());
    assert_eq!(cfg.language.as_deref(), Some(""));

    // check_request accepts exactly the canonical 16 kHz sample rate.
    assert!(check_request(&mk_req(vec![123], SAMPLE_RATE_HZ, None)).is_ok());

    // Every other rate is rejected and names the rate.
    for rate in [0u32, 8000, 15999, 16001, 22050, 44100, 48000] {
        let err = check_request(&mk_req(vec![0; 16], rate, None)).unwrap_err();
        let msg = match &err {
            SttError::Config(msg) => msg.clone(),
            other => panic!("expected Config, got {other:?}"),
        };
        assert!(
            msg.contains(&rate.to_string()),
            "rate {rate} should be named, got {msg}"
        );
    }
}

// ---------------------------------------------------------------------------
// 6. s16le_bytes exact byte layout; SttError / SttEvent display & equality.
// ---------------------------------------------------------------------------

#[test]
fn s16le_exact_bytes_and_event_equality() {
    let bytes = s16le_bytes(&[i16::MIN, i16::MAX, 0, -1, 1]);
    assert_eq!(
        &bytes[..],
        &[0x00u8, 0x80, 0xFF, 0x7F, 0x00, 0x00, 0xFF, 0xFF, 0x01, 0x00]
    );
    assert_eq!(s16le_bytes(&[]).len(), 0);

    assert_eq!(
        SttError::Config("missing key".to_string()).to_string(),
        "configuration: missing key"
    );
    assert_eq!(SttError::Finished.to_string(), "stream is already finished");

    let interim = SttEvent::Interim {
        text: "same".to_string(),
    };
    let final_ev = SttEvent::Final {
        text: "same".to_string(),
    };
    assert_ne!(interim, final_ev);
    assert_eq!(interim.clone(), interim);
}

// ---------------------------------------------------------------------------
// resolve_model_path: explicit wins verbatim (no download path exercised).
// ---------------------------------------------------------------------------

#[cfg(feature = "whisper-local")]
#[test]
fn resolve_model_path_explicit_wins_verbatim() {
    let explicit = PathBuf::from("/tmp/somewhere/model.bin");
    let resolved = resolve_model_path(Some(&explicit)).unwrap();
    assert_eq!(resolved, explicit);

    // WhisperModelError carries details in its display.
    let err = WhisperModelError::ModelTooSmall(7);
    assert!(err.to_string().contains("7 bytes"));
}
