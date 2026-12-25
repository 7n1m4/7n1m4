// SPDX-License-Identifier: MIT

use anima_core::settings::{HearingSettings, SpeechSettings};
use anima_runtime::engines::{decode_audio, decode_pcm16, MAX_TRANSCRIPTION_SAMPLES};
use anima_runtime::providers::ProviderEdit;
use anima_runtime::voice::VoiceError;
use anima_runtime::{ProfilePaths, Runtime};

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8 + data.len() + data.len() % 2);
    bytes.extend_from_slice(id);
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(data);
    if data.len() % 2 != 0 {
        bytes.push(0);
    }
    bytes
}

fn wave(format: u16, bits: u16, rate: u32, channels: u16, data: &[u8], extras: &[u8]) -> Vec<u8> {
    let align = channels * bits / 8;
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&format.to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&rate.to_le_bytes());
    fmt.extend_from_slice(&(rate * u32::from(align)).to_le_bytes());
    fmt.extend_from_slice(&align.to_le_bytes());
    fmt.extend_from_slice(&bits.to_le_bytes());
    let mut body = b"WAVE".to_vec();
    body.extend_from_slice(extras);
    body.extend_from_slice(&chunk(b"fmt ", &fmt));
    body.extend_from_slice(&chunk(b"data", data));
    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&body);
    bytes
}

fn s16(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

#[test]
fn wave_pcm16_mono_preserves_signed_extrema_and_learned_rate() {
    for (values, expected) in [
        (
            vec![32767, -32768, 16384, 0, -16384],
            vec![32767.0 / 32768.0, -1.0, 0.5, 0.0, -0.5],
        ),
        (
            vec![-32768, 0, 32767, 16384],
            vec![-1.0, 0.0, 32767.0 / 32768.0, 0.5],
        ),
    ] {
        let pcm = decode_audio(&wave(1, 16, 8_000, 1, &s16(&values), &[])).unwrap();
        assert_eq!((pcm.rate, pcm.channels), (8_000, 1));
        assert_eq!(pcm.samples, expected);
    }
}

#[test]
fn wave_pcm16_stereo_preserves_every_interleaved_channel() {
    for (rate, values) in [
        (16_000, vec![-32768, 10, 32767, 20, 256, 30]),
        (48_000, vec![16384, -32768, -8192, 32767]),
    ] {
        let pcm = decode_audio(&wave(1, 16, rate, 2, &s16(&values), &[])).unwrap();
        assert_eq!((pcm.rate, pcm.channels), (rate, 2));
        let expected: Vec<f32> = values.iter().map(|&s| f32::from(s) / 32768.0).collect();
        assert_eq!(pcm.samples, expected);
    }
}

#[test]
fn wave_unsigned_pcm8_uses_128_as_silence() {
    for (data, expected) in [
        (vec![128, 0, 255], vec![0.0, -1.0, 127.0 / 128.0]),
        (vec![0, 128, 255], vec![-1.0, 0.0, 127.0 / 128.0]),
        (
            vec![0, 128, 255, 64, 192],
            vec![-1.0, 0.0, 127.0 / 128.0, -0.5, 0.5],
        ),
    ] {
        let pcm = decode_audio(&wave(1, 8, 8_000, 1, &data, &[])).unwrap();
        assert_eq!((pcm.rate, pcm.channels), (8_000, 1));
        assert_eq!(pcm.samples, expected);
    }
}

#[test]
fn wave_float32_preserves_signed_fractions_without_integer_scaling() {
    for (rate, values) in [
        (44_100, vec![0.5f32, -0.25, 1.0]),
        (16_000, vec![-1.0, 0.5, 1.0, -0.25, 0.0]),
    ] {
        let data: Vec<u8> = values.iter().flat_map(|s| s.to_le_bytes()).collect();
        let pcm = decode_audio(&wave(3, 32, rate, 1, &data, &[])).unwrap();
        assert_eq!((pcm.rate, pcm.channels), (rate, 1));
        assert_eq!(pcm.samples, values);
    }
}

#[test]
fn odd_unknown_wave_chunks_preserve_following_audio() {
    for (id, rate, channels, extra) in [
        (b"JUNK", 22_050, 2, [9, 9, 9]),
        (b"PAD ", 44_100, 1, [1, 2, 3]),
    ] {
        let bytes = wave(
            1,
            16,
            rate,
            channels,
            &s16(&[16384, -16384]),
            &chunk(id, &extra),
        );
        let pcm = decode_audio(&bytes).unwrap();
        assert_eq!((pcm.rate, pcm.channels), (rate, channels));
        assert_eq!(pcm.samples, [0.5, -0.5]);
    }
}

#[test]
fn raw_pcm_requires_explicit_metadata_and_complete_frames() {
    let bytes = s16(&[-32768, 10, 32767, 20, 0, -16384]);
    let pcm = decode_pcm16(&bytes, 24_000, 2).unwrap();
    assert_eq!((pcm.rate, pcm.channels), (24_000, 2));
    assert_eq!(
        pcm.samples,
        [
            -1.0,
            10.0 / 32768.0,
            32767.0 / 32768.0,
            20.0 / 32768.0,
            0.0,
            -0.5
        ]
    );
    assert!(matches!(
        decode_audio(&bytes),
        Err(VoiceError::InvalidAudio)
    ));
    for (rate, channels, data) in [
        (0, 1, bytes.as_slice()),
        (16_000, 0, bytes.as_slice()),
        (16_000, 2, &bytes[..10]),
        (16_000, 1, &bytes[..11]),
    ] {
        assert!(matches!(
            decode_pcm16(data, rate, channels),
            Err(VoiceError::InvalidAudio)
        ));
    }
}

#[test]
fn malformed_media_is_rejected_instead_of_treated_as_pcm() {
    let valid = wave(1, 16, 16_000, 1, &s16(&[8192]), &[]);
    let mut bad_riff = valid.clone();
    bad_riff[..4].copy_from_slice(b"RIFX");
    let mut bad_wave = valid.clone();
    bad_wave[8..12].copy_from_slice(b"WAVX");
    let mut truncated = valid.clone();
    truncated[40..44].copy_from_slice(&100u32.to_le_bytes());
    let mut short_fmt = b"RIFF".to_vec();
    short_fmt.extend_from_slice(&20u32.to_le_bytes());
    short_fmt.extend_from_slice(b"WAVE");
    short_fmt.extend_from_slice(&chunk(b"fmt ", &[0; 8]));
    let unsupported = wave(2, 16, 16_000, 1, &s16(&[0]), &[]);
    for bytes in [
        vec![0; 64],
        b"RIF".to_vec(),
        b"RIFF\x04\0\0\0WAVE".to_vec(),
        bad_riff,
        bad_wave,
        truncated,
        short_fmt,
        unsupported,
    ] {
        assert!(matches!(
            decode_audio(&bytes),
            Err(VoiceError::InvalidAudio)
        ));
    }
}

async fn runtime() -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap();
    (directory, runtime)
}

#[tokio::test]
async fn empty_or_oversized_inputs_fail_before_provider_selection() {
    let (_directory, runtime) = runtime().await;
    let handle = runtime.handle();
    for text in ["", " \t\n"] {
        assert!(matches!(
            handle.synthesize(text).await,
            Err(VoiceError::InvalidAudio)
        ));
    }
    let oversized = "x".repeat(100_001);
    assert!(matches!(
        handle.synthesize(&oversized).await,
        Err(VoiceError::InvalidAudio)
    ));
    assert!(matches!(
        handle.transcribe(Vec::new()).await,
        Err(VoiceError::InvalidAudio)
    ));
    assert!(matches!(
        handle
            .transcribe(vec![0; MAX_TRANSCRIPTION_SAMPLES + 1])
            .await,
        Err(VoiceError::InvalidAudio)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn selected_cloud_speech_requires_its_own_saved_credentials() {
    let (_directory, runtime) = runtime().await;
    let handle = runtime.handle();
    handle
        .save_provider(ProviderEdit {
            id: "openai-audio-speech".into(),
            instance_id: "other".into(),
            api_key: Some("fixture-not-a-real-key".into()),
            enabled: true,
            primary: true,
            ..Default::default()
        })
        .await
        .unwrap();
    handle
        .update::<SpeechSettings>(|s| s.active_provider = "openai-audio-speech:missing".into())
        .await
        .unwrap();
    assert!(matches!(
        handle.synthesize("hello").await,
        Err(VoiceError::Unavailable)
    ));
    handle
        .save_provider(ProviderEdit {
            id: "openai-audio-speech".into(),
            instance_id: "keyless".into(),
            enabled: true,
            ..Default::default()
        })
        .await
        .unwrap();
    handle
        .update::<SpeechSettings>(|s| s.active_provider = "openai-audio-speech:keyless".into())
        .await
        .unwrap();
    assert!(matches!(
        handle.synthesize("hello").await,
        Err(VoiceError::Unavailable)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn missing_or_disabled_transcription_account_never_falls_back_to_local() {
    let (_directory, runtime) = runtime().await;
    let handle = runtime.handle();
    handle
        .update::<HearingSettings>(|s| {
            s.active_provider = "openai-audio-transcription:missing".into()
        })
        .await
        .unwrap();
    assert!(matches!(
        handle.transcribe(vec![1, -1]).await,
        Err(VoiceError::Unavailable)
    ));
    handle
        .save_provider(ProviderEdit {
            id: "openai-compatible-audio-transcription".into(),
            enabled: false,
            base_url: Some("https://example.invalid/v1".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    handle
        .update::<HearingSettings>(|s| {
            s.active_provider = "openai-compatible-audio-transcription".into()
        })
        .await
        .unwrap();
    assert!(matches!(
        handle.transcribe(vec![1, -1]).await,
        Err(VoiceError::Unavailable)
    ));
    handle
        .update::<HearingSettings>(|s| s.active_provider = "browser-web-speech-api".into())
        .await
        .unwrap();
    assert!(matches!(
        handle.transcribe(vec![1, -1]).await,
        Err(VoiceError::Unavailable)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn held_recordings_cannot_follow_a_reselected_or_reconfigured_provider() {
    let (_directory, runtime) = runtime().await;
    let handle = runtime.handle();
    let local = handle.voice_route().unwrap();
    let account = |enabled| ProviderEdit {
        id: "openai-compatible-audio-transcription".into(),
        instance_id: "work".into(),
        enabled,
        ..Default::default()
    };
    handle.save_provider(account(true)).await.unwrap();
    handle
        .update::<HearingSettings>(|s| {
            s.active_provider = "openai-compatible-audio-transcription:work".into()
        })
        .await
        .unwrap();
    assert!(matches!(
        local.transcribe(vec![1, -2]).await,
        Err(VoiceError::Cancelled)
    ));
    let before = handle.voice_route().unwrap();
    handle.save_provider(account(false)).await.unwrap();
    handle.save_provider(account(true)).await.unwrap();
    assert!(matches!(
        before.transcribe(vec![3, -4]).await,
        Err(VoiceError::Cancelled)
    ));
    assert!(matches!(
        handle.transcribe(vec![3, -4]).await,
        Err(VoiceError::Unavailable)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn deleted_primary_cannot_redirect_speech_or_recordings_to_the_default_after_reopen() {
    let (directory, runtime) = runtime().await;
    let handle = runtime.handle();
    let speech = "openai-audio-speech";
    let hearing = "openai-compatible-audio-transcription";
    for id in [speech, hearing] {
        for instance in ["", "chosen"] {
            handle
                .save_provider(ProviderEdit {
                    id: id.into(),
                    instance_id: instance.into(),
                    enabled: true,
                    primary: instance == "chosen",
                    ..Default::default()
                })
                .await
                .unwrap();
        }
    }
    handle
        .update::<SpeechSettings>(move |s| s.active_provider = speech.into())
        .await
        .unwrap();
    handle
        .update::<HearingSettings>(move |s| s.active_provider = hearing.into())
        .await
        .unwrap();
    for id in [speech, hearing] {
        assert!(handle.delete_provider(id, "chosen").await.unwrap());
    }
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
    let handle = reopened.handle();
    assert_eq!(
        handle
            .settings::<SpeechSettings>()
            .await
            .unwrap()
            .active_provider,
        format!("{speech}:chosen")
    );
    assert_eq!(
        handle
            .settings::<HearingSettings>()
            .await
            .unwrap()
            .active_provider,
        format!("{hearing}:chosen")
    );
    assert!(matches!(
        handle.synthesize("private utterance").await,
        Err(VoiceError::Unavailable)
    ));
    assert!(matches!(
        handle.transcribe(vec![1, -2]).await,
        Err(VoiceError::Unavailable)
    ));
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn piper_missing_explicit_model_is_unavailable_without_spawning() {
    let (directory, runtime) = runtime().await;
    let missing = directory
        .path()
        .join("no-piper-model.onnx")
        .to_string_lossy()
        .into_owned();
    runtime
        .handle()
        .update::<SpeechSettings>(move |s| {
            s.active_provider = "piper".into();
            s.active_model = missing;
        })
        .await
        .unwrap();
    assert!(matches!(
        runtime.handle().synthesize("hello").await,
        Err(VoiceError::Unavailable)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn native_missing_models_cannot_be_prepared_or_fabricate_output() {
    let (directory, runtime) = runtime().await;
    let handle = runtime.handle();
    let missing = directory
        .path()
        .join("not-installed.bin")
        .to_string_lossy()
        .into_owned();
    let whisper_path = missing.clone();
    handle
        .update::<HearingSettings>(move |s| {
            s.active_provider = "whisper-local".into();
            s.active_model = whisper_path;
        })
        .await
        .unwrap();
    handle
        .update::<SpeechSettings>(move |s| {
            s.active_provider = "kokoro-local".into();
            s.active_model = missing;
        })
        .await
        .unwrap();
    for id in ["kokoro-local", "whisper-local"] {
        assert!(matches!(
            handle.prepare_engine(id, "").await,
            Err(VoiceError::Unavailable)
        ));
        assert!(!handle.engine_prepared(id, "").await.unwrap());
        assert!(!handle.release_engine(id, "").await.unwrap());
        assert!(!handle.release_engine(id, "").await.unwrap());
    }
    assert!(matches!(
        handle.synthesize("hello").await,
        Err(VoiceError::Unavailable)
    ));
    assert!(matches!(
        handle.transcribe(vec![1, -1]).await,
        Err(VoiceError::Unavailable)
    ));
    runtime.shutdown().await.unwrap();
}
