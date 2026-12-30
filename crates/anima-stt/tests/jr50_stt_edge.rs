// SPDX-License-Identifier: MIT

//! Edge-case tests for the public STT API.
//!
//! These tests are deterministic: no network, no real whisper model, no
//! env-var races with the crate's own unit tests (integration tests run in a
//! separate target).

use anima_stt::stt::wav_bytes;
#[cfg(feature = "whisper-local")]
use anima_stt::stt::whisper_local::{
    check_request, resolve_model_path, WhisperModelError, WhisperRunConfig,
};
#[cfg(feature = "whisper-local")]
use anima_stt::{SttClient, SttError, WhisperLocalClient};
use anima_stt::{SttRequest, SAMPLE_RATE_HZ};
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
    #[path = "common/mod.rs"]
    mod common;
    use anima_stt::{OpenAiTranscribeClient, SttClient};
    use std::time::Duration;

    fn split_at_delimiter<'a>(bytes: &'a [u8], delimiter: &[u8]) -> (&'a [u8], &'a [u8]) {
        let index = bytes
            .windows(delimiter.len())
            .position(|window| window == delimiter)
            .expect("missing multipart delimiter");
        (&bytes[..index], &bytes[index + delimiter.len()..])
    }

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

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let short = SttRequest {
        pcm_s16le: (1..15).chain([-32767]).collect(),
        ..original.clone()
    };
    let full = SttRequest {
        pcm_s16le: (1..16).chain([-4660]).collect(),
        ..original
    };
    let short_bytes = [
        1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7, 0, 8, 0, 9, 0, 10, 0, 11, 0, 12, 0, 13, 0, 14, 0,
        0x01, 0x80,
    ];
    let full_bytes = [
        1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7, 0, 8, 0, 9, 0, 10, 0, 11, 0, 12, 0, 13, 0, 14, 0,
        15, 0, 0xcc, 0xed,
    ];
    for (request, duration, pcm, reply, transcript) in [
        (
            cloned,
            0,
            &[1_u8, 0, 254, 255, 3, 0][..],
            r#"{"text":"three"}"#,
            "three",
        ),
        (
            short,
            0,
            &short_bytes[..],
            r#"{"text":"fifteen"}"#,
            "fifteen",
        ),
        (full, 1, &full_bytes[..], r#"{"text":"sixteen"}"#, "sixteen"),
    ] {
        assert_eq!(request.duration_ms(), duration);
        let (peer, receiver) = common::serve_once(reply);
        let client = OpenAiTranscribeClient::new(peer, None).with_model("fallback-model");
        let result = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), client.transcribe_pcm(request))
                .await
                .expect("loopback transcription timed out")
        });
        assert_eq!(result.unwrap(), transcript);
        let captured = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(captured.method, "POST");
        assert_eq!(captured.path, "/audio/transcriptions");
        assert!(!captured.body_contains(b"fallback-model"));
        let boundary = captured
            .header("content-type")
            .unwrap()
            .strip_prefix("multipart/form-data; boundary=")
            .expect("multipart boundary");
        assert!(!boundary.is_empty());
        let delimiter = format!("\r\n--{boundary}");
        let delimiter = delimiter.as_bytes();
        let mut rest = captured.body.strip_prefix(&delimiter[2..]).unwrap();
        let mut parts = std::collections::HashMap::new();
        while rest != b"--\r\n" {
            let (part, next) = split_at_delimiter(rest.strip_prefix(b"\r\n").unwrap(), delimiter);
            rest = next;
            let (headers, body) = split_at_delimiter(part, b"\r\n\r\n");
            let headers = std::str::from_utf8(headers).unwrap();
            let disposition = headers
                .lines()
                .find_map(|line| line.strip_prefix("Content-Disposition: form-data; "))
                .expect("form-data disposition");
            let name = disposition
                .split("; ")
                .find_map(|param| param.strip_prefix("name=\"")?.strip_suffix('"'))
                .expect("named part");
            assert!(parts.insert(name, body).is_none(), "duplicate {name} part");
            if name == "file" {
                assert!(disposition
                    .split("; ")
                    .any(|p| p == r#"filename="audio.wav""#));
                assert!(headers
                    .lines()
                    .any(|line| line.eq_ignore_ascii_case("content-type: audio/wav")));
            }
        }
        assert_eq!(parts.len(), 5);
        assert_eq!(parts["language"], b"zh");
        assert_eq!(parts["model"], b"whisper-large-v3");
        assert_eq!(parts["prompt"], b"names: Anima");
        assert_eq!(parts["response_format"], b"json");

        let wav = parts["file"];
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[4..8], &(36 + pcm.len() as u32).to_le_bytes());
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(&wav[16..20], &16_u32.to_le_bytes());
        assert_eq!(&wav[20..24], &[1, 0, 1, 0]); // PCM, mono
        assert_eq!(&wav[24..28], &16_000_u32.to_le_bytes());
        assert_eq!(&wav[28..32], &32_000_u32.to_le_bytes());
        assert_eq!(&wav[32..36], &[2, 0, 16, 0]); // block alignment, bits per sample
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(&wav[40..44], &(pcm.len() as u32).to_le_bytes());
        assert_eq!(&wav[44..], pcm);
    }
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
// 3. A missing local model path fails loudly.
// ---------------------------------------------------------------------------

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
// 6. Exact signed PCM payload in the uploaded WAV.
// ---------------------------------------------------------------------------

#[test]
fn wav_payload_uses_signed_little_endian_samples() {
    let wav = wav_bytes(&[i16::MIN, i16::MAX, 0, -1, 1], SAMPLE_RATE_HZ);
    assert_eq!(
        &wav[44..],
        &[0x00u8, 0x80, 0xFF, 0x7F, 0x00, 0x00, 0xFF, 0xFF, 0x01, 0x00]
    );
    assert!(wav_bytes(&[], SAMPLE_RATE_HZ)[44..].is_empty());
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
