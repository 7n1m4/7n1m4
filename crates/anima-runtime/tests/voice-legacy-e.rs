// SPDX-License-Identifier: MIT
//! Voice amplitude levels, UST parsing, WAVE decoding and the Piper adapter.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anima_core::settings::SpeechSettings;
use anima_runtime::device::{playback_clock, OutputProcessor};
use anima_runtime::engines::decode_audio;
use anima_runtime::voice::{
    apply_ust, IntentOptions, LinkMode, Meter, Pcm, SpeechInput, UstOptions, Voice, VoiceBackend,
    VoiceError, VoiceEvent, VoiceSettings,
};
use anima_runtime::{ProfilePaths, Runtime};
use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc;

fn mono(samples: &[f32], rate: u32) -> Pcm {
    Pcm {
        samples: samples.to_vec(),
        rate,
        channels: 1,
    }
}

fn near(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 1e-5, "{actual} != {expected}");
}

// ---- Amplitude windows and terminal state (w202/w203) ----

#[test]
fn amplitude_window_reports_rms_and_terminal_state() {
    let cancel = AtomicBool::new(false);
    let mut processor = OutputProcessor::new(mono(&[0.5, 0.5], 1_000), 1_000, 1, 1.0).unwrap();
    let mut one = [0.0_f32; 1];
    let first = processor.render(&mut one, &cancel);
    assert_eq!(first.frames, 1);
    near(first.level, 0.5);
    assert!(!first.finished);
    let last = processor.render(&mut one, &cancel);
    assert_eq!(last.frames, 1);
    near(last.level, 0.5);
    assert!(last.finished);
    // Input after completion is a no-op: no frames, no panic, still finished.
    let after = processor.render(&mut one, &cancel);
    assert_eq!(after.frames, 0);
    assert_eq!(after.level, 0.0);
    assert!(after.finished);

    // Restarting with a fresh processor yields the same level and one terminal frame.
    for _ in 0..3 {
        let mut restarted = OutputProcessor::new(mono(&[1.0], 1_000), 1_000, 1, 1.0).unwrap();
        let mut buf = [0.0_f32; 1];
        let progress = restarted.render(&mut buf, &cancel);
        assert_eq!(progress.frames, 1);
        near(progress.level, 1.0);
        assert!(progress.finished);
    }

    // An empty source is rejected instead of producing a speech frame.
    assert!(matches!(
        Pcm {
            samples: vec![],
            rate: 1_000,
            channels: 1
        }
        .validate(),
        Err(VoiceError::InvalidAudio)
    ));
}

#[test]
fn amplitude_windows_follow_input_order_and_signed_samples() {
    let cancel = AtomicBool::new(false);
    let mut samples = vec![0.5_f32; 10];
    samples.extend(vec![-0.25_f32; 10]);
    samples.push(1.0);
    let mut processor = OutputProcessor::new(mono(&samples, 1_000), 1_000, 1, 1.0).unwrap();
    let mut window = [0.0_f32; 10];
    let first = processor.render(&mut window, &cancel);
    near(first.level, 0.5);
    let second = processor.render(&mut window, &cancel);
    near(second.level, 0.25);
    assert!(!second.finished);
    let mut tail = [0.0_f32; 1];
    let third = processor.render(&mut tail, &cancel);
    near(third.level, 1.0);
    assert!(third.finished);
}

#[test]
fn aborted_playback_emits_no_levels_and_stays_finished() {
    let cancel = AtomicBool::new(true);
    for samples in [vec![0.9, 0.9, 0.9], vec![0.5, 0.5]] {
        let mut processor = OutputProcessor::new(mono(&samples, 1_000), 1_000, 1, 1.0).unwrap();
        let mut buf = [9.0_f32; 3];
        let progress = processor.render(&mut buf, &cancel);
        assert_eq!(progress.frames, 0);
        assert_eq!(progress.level, 0.0);
        assert!(progress.finished);
        assert_eq!(buf, [0.0; 3]);
    }
}

// ---- Lip-sync level scheduling (w204) ----

#[test]
fn lip_sync_levels_are_scheduled_with_playback_clock() {
    let cancel = AtomicBool::new(false);
    let mut processor = OutputProcessor::new(mono(&[0.5; 100], 1_000), 1_000, 1, 1.0).unwrap();
    let mut window = [0.0_f32; 50];
    let first = processor.render(&mut window, &cancel);
    let second = processor.render(&mut window, &cancel);
    assert!(second.finished);
    let (mut clock, mut levels) = playback_clock();
    clock
        .record(Duration::from_millis(10), Duration::ZERO, first, 1_000)
        .unwrap();
    clock
        .record(Duration::from_millis(100), Duration::ZERO, second, 1_000)
        .unwrap();
    assert_eq!(levels.next_level(Duration::from_millis(9)), None);
    near(levels.next_level(Duration::from_millis(10)).unwrap(), 0.5);
    assert_eq!(levels.next_level(Duration::from_millis(99)), None);
    near(levels.next_level(Duration::from_millis(100)).unwrap(), 0.5);
    // Completion silence is scheduled after the last real frame.
    assert_eq!(levels.next_level(Duration::from_millis(149)), None);
    assert_eq!(levels.next_level(Duration::from_millis(150)), Some(0.0));
    assert!(levels.finished(Duration::from_millis(150)));
    assert_eq!(levels.next_level(Duration::from_secs(5)), None);

    // Empty input never records a level.
    let (mut clock, mut empty) = playback_clock();
    let mut silent = OutputProcessor::new(mono(&[0.25; 1], 1_000), 1_000, 1, 1.0).unwrap();
    let mut one = [0.0_f32; 1];
    let progress = silent.render(&mut one, &cancel);
    clock
        .record(Duration::from_millis(5), Duration::ZERO, progress, 1_000)
        .unwrap();
    near(empty.next_level(Duration::from_millis(5)).unwrap(), 0.25);
    assert_eq!(empty.next_level(Duration::from_millis(100)), Some(0.0));
    assert_eq!(empty.next_level(Duration::from_millis(100)), None);
}

struct LevelBackend {
    events: mpsc::UnboundedSender<VoiceEvent>,
    fail: bool,
}

#[async_trait]
impl VoiceBackend for LevelBackend {
    async fn settings(&self) -> Result<VoiceSettings, VoiceError> {
        Ok(VoiceSettings::default())
    }

    async fn synthesize(&self, _text: &str) -> Result<Pcm, VoiceError> {
        Ok(mono(&[0.5], 16_000))
    }

    async fn play(
        &self,
        _pcm: Pcm,
        _settings: &VoiceSettings,
        cancel: Arc<AtomicBool>,
        meter: Meter,
    ) -> Result<(), VoiceError> {
        meter(0.25.into());
        meter(0.75.into());
        if self.fail {
            return Err(VoiceError::Unavailable);
        }
        if cancel.load(Ordering::Acquire) {
            return Err(VoiceError::Cancelled);
        }
        Ok(())
    }

    fn event(&self, event: VoiceEvent) {
        let _ = self.events.send(event);
    }
}

fn level_backend(fail: bool) -> (Arc<dyn VoiceBackend>, mpsc::UnboundedReceiver<VoiceEvent>) {
    let (events, receiver) = mpsc::unbounded_channel();
    (Arc::new(LevelBackend { events, fail }), receiver)
}

async fn next_event(events: &mut mpsc::UnboundedReceiver<VoiceEvent>) -> VoiceEvent {
    tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn lip_sync_levels_are_latest_only_and_failures_surface() {
    let voice = Voice::default();
    let (backend, mut events) = level_backend(false);
    let intent = voice
        .enqueue(
            Arc::clone(&backend),
            SpeechInput::Pcm(mono(&[0.5], 16_000)),
            IntentOptions::default(),
        )
        .unwrap();
    // Intermediate 0.25 is superseded by the latest 0.75 before delivery.
    assert!(matches!(next_event(&mut events).await, VoiceEvent::Level(pose) if pose.level == 0.75));
    assert!(matches!(next_event(&mut events).await, VoiceEvent::Stopped));
    assert!(!intent.wait().await.unwrap().aborted);

    // A fresh utterance emits its own latest level.
    let second = voice
        .enqueue(
            Arc::clone(&backend),
            SpeechInput::Pcm(mono(&[0.5], 16_000)),
            IntentOptions::default(),
        )
        .unwrap();
    assert!(matches!(next_event(&mut events).await, VoiceEvent::Level(pose) if pose.level == 0.75));
    assert!(matches!(next_event(&mut events).await, VoiceEvent::Stopped));
    assert!(!second.wait().await.unwrap().aborted);

    // A genuine playback failure surfaces an error event and settles the intent.
    let (failing, mut failures) = level_backend(true);
    let failed = voice
        .enqueue(
            failing,
            SpeechInput::Pcm(mono(&[0.5], 16_000)),
            IntentOptions::default(),
        )
        .unwrap();
    let mut saw_error = false;
    loop {
        match next_event(&mut failures).await {
            VoiceEvent::Error(error) => {
                assert!(matches!(error, VoiceError::Unavailable));
                saw_error = true;
            }
            VoiceEvent::Stopped => break,
            VoiceEvent::Level(_) => {}
        }
    }
    assert!(saw_error);
    assert!(matches!(failed.wait().await, Err(VoiceError::Unavailable)));
}

#[tokio::test]
async fn aborting_playback_suppresses_levels_and_never_replays() {
    let voice = Voice::default();
    let (backend, mut events) = level_backend(false);
    let intent = voice
        .enqueue(
            Arc::clone(&backend),
            SpeechInput::Pcm(mono(&[0.5], 16_000)),
            IntentOptions::default(),
        )
        .unwrap();
    voice.stop();
    let mut levels = 0;
    while let Ok(event) = events.try_recv() {
        if matches!(event, VoiceEvent::Level(_)) {
            levels += 1;
        }
    }
    assert!(levels <= 1, "no level may arrive after stop");
    match intent.wait().await {
        Ok(_) | Err(VoiceError::Cancelled) => {}
        other => panic!("unexpected outcome: {other:?}"),
    }
    assert_eq!(voice.pending(), 0);
}

// ---- UST configured from speech settings (w206) ----

fn speech_with_ust(ust: serde_json::Value) -> SpeechSettings {
    SpeechSettings {
        active_provider: "piper".into(),
        voice: "pet-voice".into(),
        voice_profiles: vec![json!({
            "baseProvider": "piper", "baseVoice": "pet-voice", "ust": ust
        })],
        ..SpeechSettings::default()
    }
}

#[test]
fn ust_settings_parse_link_modes_and_legacy_options() {
    let mute = UstOptions::from_settings(&speech_with_ust(json!({
        "enabled": true, "preserveMarkdownLinks": "mute"
    })));
    assert_eq!(mute.links, LinkMode::Mute);
    assert_eq!(apply_ust("[label](https://x)", Some(&mute)), "");

    let raw = UstOptions::from_settings(&speech_with_ust(json!({
        "enabled": true, "preserveMarkdownLinks": "raw"
    })));
    assert_eq!(raw.links, LinkMode::Raw);
    assert_eq!(
        apply_ust("see https://y now", Some(&raw)),
        "see https://y now"
    );

    let flatten = UstOptions::from_settings(&speech_with_ust(json!({
        "enabled": true, "mode": "flatten"
    })));
    assert_eq!(apply_ust("*smiles*", Some(&flatten)), "smiles");

    let custom = UstOptions::from_settings(&speech_with_ust(json!({
        "enabled": true, "mode": "custom", "customStripChars": "#%@"
    })));
    assert_eq!(custom.legacy_custom_strip_chars, "#%@");
    assert_eq!(apply_ust("a#b%c@d", Some(&custom)), "abcd");

    let symbols = UstOptions::from_settings(&speech_with_ust(json!({
        "enabled": true, "stripSymbols": true
    })));
    assert!(symbols.strip_symbols);
    assert_eq!(apply_ust("a @b #c", Some(&symbols)), "a b c");
}

// ---- WAVE container and PCM decoding (w207) ----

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

fn fmt_chunk(format: u16, bits: u16, rate: u32, channels: u16) -> Vec<u8> {
    let align = channels * bits / 8;
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&format.to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&rate.to_le_bytes());
    fmt.extend_from_slice(&(rate * u32::from(align)).to_le_bytes());
    fmt.extend_from_slice(&align.to_le_bytes());
    fmt.extend_from_slice(&bits.to_le_bytes());
    chunk(b"fmt ", &fmt)
}

fn wave_parts(parts: &[u8]) -> Vec<u8> {
    let mut body = b"WAVE".to_vec();
    body.extend_from_slice(parts);
    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&body);
    bytes
}

fn wave(format: u16, bits: u16, rate: u32, channels: u16, data: &[u8]) -> Vec<u8> {
    let mut parts = fmt_chunk(format, bits, rate, channels);
    parts.extend_from_slice(&chunk(b"data", data));
    wave_parts(&parts)
}

fn s16(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

#[test]
fn wav_headers_validate_and_reject_malformed_inputs() {
    let valid = wave(1, 16, 16_000, 1, &s16(&[8192]));
    for short in [vec![1u8, 2, 3], Vec::new(), b"RIFF\x04\0\0\0WAVE".to_vec()] {
        assert!(matches!(
            decode_audio(&short),
            Err(VoiceError::InvalidAudio)
        ));
    }
    let mut bad_riff = valid.clone();
    bad_riff[..4].copy_from_slice(b"RIFX");
    assert!(matches!(
        decode_audio(&bad_riff),
        Err(VoiceError::InvalidAudio)
    ));
    let mut bad_wave = valid.clone();
    bad_wave[8..12].copy_from_slice(b"WAVX");
    assert!(matches!(
        decode_audio(&bad_wave),
        Err(VoiceError::InvalidAudio)
    ));

    // Declared data length beyond the file is truncated media.
    let mut parts = fmt_chunk(1, 16, 16_000, 1);
    let mut data = b"data".to_vec();
    data.extend_from_slice(&100u32.to_le_bytes());
    data.extend_from_slice(&s16(&[1, 2]));
    parts.extend_from_slice(&data);
    assert!(matches!(
        decode_audio(&wave_parts(&parts)),
        Err(VoiceError::InvalidAudio)
    ));

    // A truncated unknown chunk before the format is also rejected.
    let mut parts = chunk(b"JUNK", &[1, 2]);
    let last = parts.len();
    parts[last - 6..last - 2].copy_from_slice(&50u32.to_le_bytes());
    parts.extend_from_slice(&fmt_chunk(1, 16, 16_000, 1));
    parts.extend_from_slice(&chunk(b"data", &s16(&[0])));
    assert!(matches!(
        decode_audio(&wave_parts(&parts)),
        Err(VoiceError::InvalidAudio)
    ));

    // Short fmt chunks are rejected.
    for len in [0usize, 8, 15] {
        let mut parts = b"fmt ".to_vec();
        parts.extend_from_slice(&(len as u32).to_le_bytes());
        parts.extend_from_slice(&vec![0u8; len]);
        if len % 2 != 0 {
            parts.push(0);
        }
        parts.extend_from_slice(&chunk(b"data", &s16(&[0])));
        assert!(
            matches!(
                decode_audio(&wave_parts(&parts)),
                Err(VoiceError::InvalidAudio)
            ),
            "fmt length {len}"
        );
    }

    // Empty data chunk is valid but yields no samples.
    let mut parts = fmt_chunk(1, 16, 16_000, 1);
    parts.extend_from_slice(&chunk(b"data", &[]));
    assert!(decode_audio(&wave_parts(&parts))
        .unwrap()
        .samples
        .is_empty());
    let missing_data = wave_parts(&fmt_chunk(1, 16, 16_000, 1));
    assert!(matches!(
        decode_audio(&missing_data),
        Err(VoiceError::InvalidAudio)
    ));
    let missing_fmt = wave_parts(&chunk(b"data", &s16(&[0])));
    assert!(matches!(
        decode_audio(&missing_fmt),
        Err(VoiceError::InvalidAudio)
    ));
    assert!(matches!(
        decode_audio(&wave(1, 16, 16_000, 0, &s16(&[0]))),
        Err(VoiceError::InvalidAudio)
    ));
    assert!(matches!(
        decode_audio(&wave(1, 16, 0, 1, &s16(&[0]))),
        Err(VoiceError::InvalidAudio)
    ));
}

#[test]
fn wav_chunk_traversal_handles_padding_order_and_partial_samples() {
    // Odd-length JUNK chunk consumes its pad byte.
    let mut parts = chunk(b"JUNK", &[9, 9, 9]);
    parts.extend_from_slice(&fmt_chunk(1, 16, 22_050, 1));
    parts.extend_from_slice(&chunk(b"data", &s16(&[16384, -16384])));
    let decoded = decode_audio(&wave_parts(&parts)).unwrap();
    assert_eq!((decoded.rate, decoded.channels), (22_050, 1));
    assert_eq!(decoded.samples, vec![0.5, -0.5]);

    // Data chunk before fmt still decodes.
    let mut parts = chunk(b"data", &s16(&[8192]));
    parts.extend_from_slice(&fmt_chunk(1, 16, 22_050, 1));
    let decoded = decode_audio(&wave_parts(&parts)).unwrap();
    assert_eq!(decoded.rate, 22_050);
    assert_eq!(decoded.samples, vec![0.25]);

    // A trailing incomplete 16-bit sample is dropped.
    let mut data = s16(&[32767]);
    data.push(0x7F);
    let decoded = decode_audio(&wave(1, 16, 8_000, 1, &data)).unwrap();
    assert_eq!(decoded.samples.len(), 1);
    near(decoded.samples[0], 32767.0 / 32768.0);
}

#[test]
fn wav_decodes_deep_integer_and_float_samples() {
    let mut data = Vec::new();
    for value in [8388607i32, -8388608, 0, 4194304, -4194304] {
        data.extend_from_slice(&value.to_le_bytes()[..3]);
    }
    data.extend_from_slice(&[0xAA, 0xBB]);
    let decoded = decode_audio(&wave(1, 24, 16_000, 1, &data)).unwrap();
    let expected = [8388607.0 / 8388608.0, -1.0, 0.0, 0.5, -0.5];
    assert_eq!(decoded.samples.len(), expected.len());
    for (actual, expected) in decoded.samples.iter().zip(expected) {
        near(*actual, expected);
    }

    let mut data = Vec::new();
    for value in [-2147483648i32, 2147483647, 0, 1073741824, -1073741824] {
        data.extend_from_slice(&value.to_le_bytes());
    }
    data.extend_from_slice(&[1, 2]);
    let decoded = decode_audio(&wave(1, 32, 16_000, 1, &data)).unwrap();
    let expected = [-1.0, 2147483647.0 / 2147483648.0, 0.0, 0.5, -0.5];
    assert_eq!(decoded.samples.len(), expected.len());
    for (actual, expected) in decoded.samples.iter().zip(expected) {
        near(*actual, expected);
    }

    let mut data = Vec::new();
    for value in [-1.0f32, 0.0, 0.5, 1.0, -0.25] {
        data.extend_from_slice(&value.to_le_bytes());
    }
    data.extend_from_slice(&[9, 9]);
    let decoded = decode_audio(&wave(3, 32, 16_000, 1, &data)).unwrap();
    assert_eq!(decoded.samples, vec![-1.0, 0.0, 0.5, 1.0, -0.25]);

    let mut data = Vec::new();
    for value in [0.1f64, -0.75, 1.0] {
        data.extend_from_slice(&value.to_le_bytes());
    }
    data.extend_from_slice(&[9, 9]);
    let decoded = decode_audio(&wave(3, 64, 16_000, 1, &data)).unwrap();
    let expected = [0.1_f32, -0.75, 1.0];
    assert_eq!(decoded.samples.len(), expected.len());
    for (actual, expected) in decoded.samples.iter().zip(expected) {
        near(*actual, expected);
    }
}

#[test]
fn wav_unsupported_formats_are_rejected_without_guessing() {
    for (format, bits) in [(1u16, 12u16), (1, 0), (3, 16), (99, 16)] {
        let bytes = wave(format, bits, 16_000, 1, &[0u8; 8]);
        assert!(
            matches!(decode_audio(&bytes), Err(VoiceError::InvalidAudio)),
            "format={format} bits={bits}"
        );
    }
    // A-law 8-bit is decoded by the real container support.
    let mut data = vec![0u8; 4];
    data[0] = 0xD5;
    assert!(decode_audio(&wave(6, 8, 8_000, 1, &data)).is_ok());
}

// ---- Piper adapter (w205) ----

fn wav_bytes(rate: u32, samples: &[i16]) -> Vec<u8> {
    wave(1, 16, rate, 1, &s16(samples))
}

#[cfg(unix)]
fn octal_escapes(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("\\{byte:03o}")).collect()
}

#[cfg(unix)]
fn write_piper_script(
    directory: &std::path::Path,
    name: &str,
    state: &std::path::Path,
    tail: &str,
    wav: Option<&[u8]>,
) {
    use std::os::unix::fs::PermissionsExt;
    let model_state = state.join("model");
    let args_state = state.join("args");
    let stdin_state = state.join("stdin");
    let mut script = format!(
        "#!/bin/sh\nout=\"\"\nmodel=\"\"\nwhile [ $# -gt 0 ]; do\n case \"$1\" in\n  --model) model=\"$2\"; shift 2;;\n  --output_file) out=\"$2\"; shift 2;;\n  *) shift;;\n esac\ndone\nprintf '%s' \"$model\" > '{}'\nprintf '%s' \"$*\" > '{}'\ncat > '{}'\n",
        model_state.display(),
        args_state.display(),
        stdin_state.display(),
    );
    if let Some(wav) = wav {
        script.push_str(&format!("printf '{}' > \"$out\"\n", octal_escapes(wav)));
    }
    script.push_str(tail);
    let path = directory.join(name);
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn piper_engine_uses_saved_paths_captures_text_and_maps_failures() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    let model = directory.path().join("voice.onnx");
    std::fs::write(&model, b"fixture-model").unwrap();
    std::fs::write(directory.path().join("voice.onnx.json"), b"{}").unwrap();
    let model_path = model.to_string_lossy().into_owned();
    let piper_model = model_path.clone();
    handle
        .update::<SpeechSettings>(move |s| {
            s.active_provider = "piper".into();
            s.active_model = piper_model;
        })
        .await
        .unwrap();

    // Missing model or sidecar is unavailable without spawning anything.
    let missing = directory.path().join("absent.onnx");
    let missing_path = missing.to_string_lossy().into_owned();
    handle
        .update::<SpeechSettings>(move |s| s.active_model = missing_path.clone())
        .await
        .unwrap();
    assert!(matches!(
        handle.synthesize("hello").await,
        Err(VoiceError::Unavailable)
    ));
    std::fs::write(&missing, b"x").unwrap();
    assert!(matches!(
        handle.synthesize("hello").await,
        Err(VoiceError::Unavailable)
    )); // no sidecar
    let restored_model = model_path.clone();
    handle
        .update::<SpeechSettings>(move |s| s.active_model = restored_model)
        .await
        .unwrap();

    // Empty transport text is rejected before the engine is consulted.
    for blank in ["", " \t\n"] {
        assert!(matches!(
            handle.synthesize(blank).await,
            Err(VoiceError::InvalidAudio)
        ));
    }

    let state = directory.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let wav = wav_bytes(8_000, &[32767, -32768, 0, 16384]);
    write_piper_script(directory.path(), "piper-adapter", &state, "", Some(&wav));
    std::env::set_var("PIPER_PATH", directory.path().join("piper-adapter"));

    let pcm = handle.synthesize("exact text ✓").await.unwrap();
    assert_eq!((pcm.rate, pcm.channels), (8_000, 1));
    let expected = [32767.0 / 32768.0, -1.0, 0.0, 0.5];
    assert_eq!(pcm.samples.len(), expected.len());
    for (actual, expected) in pcm.samples.iter().zip(expected) {
        near(*actual, expected);
    }
    assert_eq!(
        std::fs::read_to_string(state.join("stdin")).unwrap(),
        "exact text ✓"
    );
    // The adapter consumes --model/--output_file into keyed files; leftovers
    // must be empty, proving both flags were consumed and the text stayed on
    // stdin rather than becoming a positional argument.
    let args = std::fs::read_to_string(state.join("args")).unwrap();
    assert!(
        args.is_empty(),
        "canonical flags consumed, no positional leftovers: {args}"
    );
    assert_eq!(
        std::fs::read_to_string(state.join("model")).unwrap(),
        model.to_string_lossy()
    );

    // The Rune provider catalog offers piper-local. The exact selected account
    // supplies the model, not an arbitrary sibling or the legacy family.
    handle
        .save_provider(anima_runtime::providers::ProviderEdit {
            id: "piper-local".into(),
            instance_id: "reader".into(),
            model: model_path,
            enabled: true,
            ..Default::default()
        })
        .await
        .unwrap();
    handle
        .update::<SpeechSettings>(|s| {
            s.active_provider = "piper-local:reader".into();
            s.active_model.clear();
        })
        .await
        .unwrap();
    let selected = handle.synthesize("catalog voice").await.unwrap();
    assert_eq!(selected, pcm);
    assert_eq!(
        std::fs::read_to_string(state.join("stdin")).unwrap(),
        "catalog voice"
    );
    handle
        .update::<SpeechSettings>(|s| s.active_provider = "piper-local:missing".into())
        .await
        .unwrap();
    assert!(matches!(
        handle.synthesize("wrong account").await,
        Err(VoiceError::Unavailable)
    ));
    assert_eq!(
        std::fs::read_to_string(state.join("stdin")).unwrap(),
        "catalog voice"
    );
    let restored_model = model.to_string_lossy().into_owned();
    handle
        .update::<SpeechSettings>(move |s| {
            s.active_provider = "piper".into();
            s.active_model = restored_model;
        })
        .await
        .unwrap();

    // The second synthesis takes its rate from the newer WAVE.
    let second_wav = wav_bytes(24_000, &[16384]);
    write_piper_script(
        directory.path(),
        "piper-adapter",
        &state,
        "",
        Some(&second_wav),
    );
    std::env::set_var("PIPER_PATH", directory.path().join("piper-adapter"));
    let second = handle.synthesize("again").await.unwrap();
    assert_eq!(second.rate, 24_000);

    // Nonzero exit and exit-0-without-WAVE are unavailable.
    write_piper_script(
        directory.path(),
        "piper-adapter",
        &state,
        "echo boom >&2\nexit 3\n",
        None,
    );
    std::env::set_var("PIPER_PATH", directory.path().join("piper-adapter"));
    assert!(matches!(
        handle.synthesize("hello").await,
        Err(VoiceError::Unavailable)
    ));
    write_piper_script(directory.path(), "piper-adapter", &state, "exit 0\n", None);
    std::env::set_var("PIPER_PATH", directory.path().join("piper-adapter"));
    assert!(matches!(
        handle.synthesize("hello").await,
        Err(VoiceError::Unavailable)
    ));

    // Invalid WAVE bytes are rejected as invalid audio.
    write_piper_script(
        directory.path(),
        "piper-adapter",
        &state,
        "printf '\\001\\002\\003\\004' > \"$out\"\n",
        None,
    );
    std::env::set_var("PIPER_PATH", directory.path().join("piper-adapter"));
    assert!(matches!(
        handle.synthesize("hello").await,
        Err(VoiceError::InvalidAudio)
    ));

    // Bare executable names resolve through PATH.
    let bin = directory.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_piper_script(&bin, "anima-piper-w205", &state, "", Some(&wav));
    let original_path = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", format!("{}:{}", bin.display(), original_path));
    std::env::set_var("PIPER_PATH", "anima-piper-w205");
    assert!(handle.synthesize("by name").await.is_ok());

    // An absent bare name or an absent explicit path is unavailable.
    std::env::set_var("PIPER_PATH", "anima-no-such-piper-w205");
    assert!(matches!(
        handle.synthesize("hello").await,
        Err(VoiceError::Unavailable)
    ));
    std::env::set_var("PIPER_PATH", directory.path().join("no-such-piper"));
    assert!(matches!(
        handle.synthesize("hello").await,
        Err(VoiceError::Unavailable)
    ));

    std::env::remove_var("PIPER_PATH");
    std::env::set_var("PATH", original_path);
    runtime.shutdown().await.unwrap();
}
