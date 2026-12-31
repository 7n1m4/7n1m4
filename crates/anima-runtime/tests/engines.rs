// SPDX-License-Identifier: MIT

use anima_core::settings::{HearingSettings, SpeechSettings};
use anima_runtime::downloads::ModelId;
use anima_runtime::engines::{
    decode_audio, decode_pcm16, MANAGED_WHISPER_MODEL, MAX_TRANSCRIPTION_SAMPLES,
};
use anima_runtime::onboarding::SetupHearing;
use anima_runtime::providers::ProviderEdit;
use anima_runtime::voice::VoiceError;
use anima_runtime::{ProfilePaths, Runtime};

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(8 + data.len() + data.len() % 2);
    bytes.extend_from_slice(id);
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(data);
    if !data.len().is_multiple_of(2) {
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
async fn inference_edits_never_round_vendor_ids_in_model_or_mirrored_selection_rows() {
    use anima_core::settings::{
        ChatProviderSettings, ConsciousnessSettings, LocalLlmSettings, SettingsSection,
        ThemeSettings,
    };
    use anima_core::CoreEvent;
    use anima_runtime::settings::SettingsError;
    use anima_runtime::AppEvent;

    let (dir, runtime) = runtime().await;
    let handle = runtime.handle();
    handle
        .save_provider(ProviderEdit {
            id: "ollama".into(),
            enabled: true,
            ..Default::default()
        })
        .await
        .unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let rows = [
        (
            LocalLlmSettings::KEY,
            r#"{"contextSize":2048, "vendor":{"uid":42}}"#,
        ),
        (
            ChatProviderSettings::KEY,
            r#"{"activeProvider":"ollama","activeModel":"old", "vendor":{"uid":42}}"#,
        ),
        (
            ConsciousnessSettings::KEY,
            r#"{"activeProvider":"ollama","activeModel":"old","activeCustomModel":"custom", "vendor":{"uid":42}}"#,
        ),
    ];
    for (key, raw) in rows {
        db.execute(
            "INSERT OR REPLACE INTO settings (key, value, updated_at) VALUES (?1, ?2, 1)",
            (key, raw),
        )
        .unwrap();
    }
    let local = handle.local_inference().await.unwrap();
    let mut edited = local.clone();
    edited.context_size = 4096;
    let choice = handle.chat_choice().await.unwrap();
    let mut selected = choice.selection.clone();
    selected.active_model = "next".into();
    selected.active_custom_model.clear();
    let mut events = handle.subscribe();
    for (target, original) in rows {
        // Introduce the extension after the draft was loaded. Neither read path is lossy.
        let oversized = original.replace("42", "18446744073709551617");
        db.execute(
            "UPDATE settings SET value = ?2 WHERE key = ?1",
            (target, &oversized),
        )
        .unwrap();
        let result = if target == LocalLlmSettings::KEY {
            assert_eq!(handle.local_inference().await.unwrap().context_size, 2048);
            handle
                .update_local_inference(local.clone(), edited.clone())
                .await
        } else {
            assert!(handle.chat_choice().await.unwrap().selection == choice.selection);
            handle
                .update_chat_choice(choice.clone(), selected.clone())
                .await
        };
        assert!(matches!(result, Err(SettingsError::Invalid)), "{target}");
        for (key, raw) in rows {
            let (stored, stamp): (String, i64) = db
                .query_row(
                    "SELECT value, updated_at FROM settings WHERE key = ?1",
                    [key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(
                stored,
                if key == target {
                    oversized.as_str()
                } else {
                    raw
                }
            );
            assert_eq!(stamp, 1);
        }
        db.execute(
            "UPDATE settings SET value = ?2 WHERE key = ?1",
            (target, original),
        )
        .unwrap();
    }

    // A different committed key fences all preceding settings events on the relay.
    handle
        .update::<ThemeSettings>(|theme| theme.hue = 204.0)
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if let AppEvent::Core(CoreEvent::SettingsChanged { key }) = events.recv().await.unwrap()
            {
                assert!(
                    !rows.iter().any(|(candidate, _)| key == *candidate),
                    "{key}"
                );
                if key == ThemeSettings::KEY {
                    break;
                }
            }
        }
    })
    .await
    .unwrap();

    // The same drafts must commit once each extension holds an ordinary integer.
    handle.update_local_inference(local, edited).await.unwrap();
    handle.update_chat_choice(choice, selected).await.unwrap();
    for (key, _) in rows {
        let raw: String = db
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                row.get(0)
            })
            .unwrap();
        let saved: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(saved["vendor"]["uid"], 42);
        if key == LocalLlmSettings::KEY {
            assert_eq!(saved["contextSize"], 4096);
        } else {
            assert_eq!(saved["activeModel"], "next");
        }
    }
    runtime.shutdown().await.unwrap();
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
    use anima_core::settings::SettingsSection;
    use anima_store::{Database, SettingsRepo};

    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap())
        .set(
            HearingSettings::KEY,
            &serde_json::json!({"activeProvider":"browser-web-speech-api"}),
        )
        .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    assert!(matches!(
        handle.transcribe(vec![1, -1]).await,
        Err(VoiceError::Unavailable)
    ));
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
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn saved_local_model_paths_never_reach_cloud_dictation() {
    let (_directory, runtime) = runtime().await;
    let handle = runtime.handle();
    let provider = "openai-compatible-audio-transcription:studio";
    handle
        .save_provider(ProviderEdit {
            id: "openai-compatible-audio-transcription".into(),
            instance_id: "studio".into(),
            base_url: Some("http://127.0.0.1:0/v1".into()),
            enabled: true,
            model: "~/private/account-model".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    for model in ["", "/private/profile-model", "custom"] {
        let saved = handle
            .update::<HearingSettings>(move |hearing| {
                hearing.active_provider = provider.into();
                hearing.active_model = model.into();
                hearing.active_custom_model = r"C:\private\custom-model".into();
            })
            .await
            .unwrap();
        let route = handle.voice_route().unwrap();
        assert!(matches!(
            route.transcribe(vec![1, -2]).await,
            Err(VoiceError::Unavailable)
        ));
        assert_eq!(handle.settings::<HearingSettings>().await.unwrap(), saved);
    }
    let route = handle.voice_route().unwrap();
    let choice = |model: &str| SetupHearing {
        provider: provider.into(),
        model: Some(model.into()),
    };
    assert!(matches!(
        route.check_setup_hearing(choice("")).await,
        Err(VoiceError::Unavailable)
    ));
    route
        .check_setup_hearing(choice("org/Whisper-V3.gguf"))
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn setup_hearing_resolves_the_exact_draft_without_rerouting_a_held_sample() {
    let (_directory, runtime) = runtime().await;
    let handle = runtime.handle();
    let before = handle
        .update::<HearingSettings>(|s| {
            s.active_provider = "openai-audio-transcription:work:studio".into();
            s.active_model = "custom".into();
            s.active_custom_model = "/private/previous.bin".into();
        })
        .await
        .unwrap();
    let family = "openai-audio-transcription";
    for (instance, enabled, keyed) in [
        ("work:studio", true, true),
        ("disabled", false, true),
        ("keyless", true, false),
    ] {
        handle
            .save_provider(ProviderEdit {
                id: family.into(),
                instance_id: instance.into(),
                enabled,
                primary: instance == "work:studio",
                api_key: keyed.then(|| "fixture-only".into()),
                ..Default::default()
            })
            .await
            .unwrap();
    }
    let route = handle.voice_route().unwrap();
    let choice = |provider: &str| SetupHearing {
        provider: provider.into(),
        model: Some("whisper-1".into()),
    };
    let selected = choice("openai-audio-transcription:work:studio");
    route.check_setup_hearing(selected.clone()).await.unwrap();
    route.check_setup_hearing(choice(family)).await.unwrap();
    let retained = SetupHearing {
        model: Some("custom".into()),
        ..selected.clone()
    };
    assert!(matches!(
        route.check_setup_hearing(retained).await,
        Err(VoiceError::Unavailable)
    ));
    for id in [
        "openai-audio-transcription:missing",
        "openai-audio-transcription:disabled",
        "openai-audio-transcription:keyless",
        "openai-audio-transcription:*",
        "openai-audio-transcription:",
        "openai-audio-transcription: work:studio",
        "openai-audio-transcription:openai-audio-transcription:work:studio",
    ] {
        assert!(matches!(
            route.check_setup_hearing(choice(id)).await,
            Err(VoiceError::Unavailable)
        ));
    }
    assert_eq!(handle.settings::<HearingSettings>().await.unwrap(), before);
    assert!(handle.delete_provider(family, "work:studio").await.unwrap());
    assert!(matches!(
        route.transcribe_setup_sample(selected, vec![1, -2]).await,
        Err(VoiceError::Cancelled)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn explicit_hearing_default_never_borrows_a_literal_star_accounts_key() {
    use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider};

    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let family = "openai-audio-transcription";
    // Seed the physical row directly: the account editor stores `:*` as "".
    ProviderRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap())
        .upsert_instance(&StoredProvider {
            id: family.into(),
            instance_id: "*".into(),
            kind: ProviderKind::OpenAiCompatible,
            config: serde_json::json!({"apiKey":"fixture-literal-star"}),
            enabled: true,
            is_primary: false,
            label: String::new(),
            updated_at: 0,
        })
        .unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let selected = SetupHearing {
        provider: format!("{family}:*"),
        model: Some("whisper-1".into()),
    };
    let original = handle.voice_route().unwrap();
    assert!(matches!(
        original.check_setup_hearing(selected.clone()).await,
        Err(VoiceError::Unavailable)
    ));
    handle
        .save_provider(ProviderEdit {
            id: family.into(),
            api_key: Some("fixture-default".into()),
            enabled: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(matches!(
        original.check_setup_hearing(selected.clone()).await,
        Err(VoiceError::Cancelled)
    ));
    handle
        .voice_route()
        .unwrap()
        .check_setup_hearing(selected)
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn audition_uses_only_the_reviewed_account_voice_and_text_without_changing_chat() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let (_directory, runtime) = runtime().await;
    let handle = runtime.handle();
    let server = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let endpoint = format!("http://{}/v1/", server.local_addr().unwrap());
    let family = "openai-compatible-audio-speech";
    let account = |instance: &str| ProviderEdit {
        id: family.into(),
        instance_id: instance.into(),
        model: format!("{instance}-model"),
        enabled: instance != "disabled",
        primary: instance == "chat",
        base_url: Some(endpoint.clone()),
        api_key: Some(format!("fixture-key-{instance}")),
        ..Default::default()
    };
    for instance in ["chat", "try", "disabled"] {
        handle.save_provider(account(instance)).await.unwrap();
    }
    let before = handle
        .update::<SpeechSettings>(move |s| {
            s.active_provider = family.into();
            s.active_model = "chat-model".into();
            s.voice = "chat-voice".into();
            s.enabled = true;
            s.output_volume = 1.0;
        })
        .await
        .unwrap();
    let choices = handle.audition_accounts().await.unwrap();
    assert!(!format!("{choices:?}").contains("fixture-key"));
    assert!(!choices
        .iter()
        .any(|row| row.selector().ends_with(":disabled")));
    let choice = choices
        .into_iter()
        .find(|row| row.selector() == "openai-compatible-audio-speech:try")
        .unwrap();
    async fn receive(server: &tokio::net::TcpListener, instance: &str) -> serde_json::Value {
        let (socket, _) = server.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut headers).await.unwrap(), 0);
        }
        let headers = headers.to_ascii_lowercase();
        assert!(headers.contains(&format!("authorization: bearer fixture-key-{instance}\r\n")));
        let len = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap()
            .parse::<usize>()
            .unwrap();
        let mut body = vec![0; len];
        reader.read_exact(&mut body).await.unwrap();
        let bytes = wave(1, 16, 16_000, 1, &s16(&[8192, -8192]), &[]);
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        );
        reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
        reader.get_mut().write_all(&bytes).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }
    let route = handle.voice_route().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let (pcm, body) = tokio::join!(
            route.synthesize_audition(choice.clone(), "  nova  ".into(), "Try this sentence."),
            receive(&server, "try"),
        );
        assert_eq!(pcm.unwrap().samples, [0.25, -0.25]);
        assert_eq!(body["model"], "try-model");
        assert_eq!(body["voice"], "nova");
        assert_eq!(body["input"], "Try this sentence.");
        let (pcm, body) = tokio::join!(route.synthesize("Next reply"), receive(&server, "chat"));
        pcm.unwrap();
        assert_eq!(body["model"], "chat-model");
        assert_eq!(body["voice"], "chat-voice");
        assert_eq!(body["input"], "Next reply");
    })
    .await
    .unwrap();
    drop(server);
    assert!(!route.output_changed());
    assert_eq!(handle.settings::<SpeechSettings>().await.unwrap(), before);

    let mut replacement = account("try");
    replacement.model = "different".into();
    handle.save_provider(replacement).await.unwrap();
    assert!(matches!(
        handle
            .voice_route()
            .unwrap()
            .synthesize_audition(choice, String::new(), "Do not send")
            .await,
        Err(VoiceError::Cancelled)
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

#[cfg(all(unix, not(any(target_os = "android", target_os = "ios"))))]
mod profile_speech {
    use super::*;
    use anima_core::settings::{ChatSettings, ThemeSettings};
    use anima_runtime::onboarding::SetupSpeech;
    use anima_runtime::settings::{VoiceProfile, VoiceProfileError};
    use anima_runtime::voice::{CaptionMode, IntentOptions, VoiceRoute};
    use anima_store::{Database, ProviderKind, ProviderRepo, StoredProvider};
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    // Observe the exact bytes at Piper's external boundary, not a parallel
    // implementation of the queue. An empty output file deliberately fails
    // decoding before any real playback; no process-wide environment edits.
    fn fixture() -> (TempDir, Runtime) {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        std::fs::create_dir_all(&paths.data).unwrap();
        let script = directory.path().join("capture-stdin");
        std::fs::write(
            &script,
            "#!/bin/sh\ncat >> \"$2.spoken\"\nprintf '\\n' >> \"$2.spoken\"\n: > \"$4\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(directory.path().join("pet.onnx"), b"asset presence only").unwrap();
        std::fs::write(directory.path().join("pet.onnx.json"), b"{}").unwrap();
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        db.with_connection(|conn| {
            conn.execute_batch("CREATE TABLE speech_commits (edits INTEGER);
                INSERT INTO speech_commits VALUES (0);
                CREATE TRIGGER speech_edits AFTER UPDATE ON settings WHEN NEW.key = 'settings/speech'
                BEGIN UPDATE speech_commits SET edits = edits + 1; END;")?;
            Ok(())
        }).unwrap();
        ProviderRepo::new(db)
            .upsert_instance(&StoredProvider {
                id: "piper-local".into(),
                instance_id: "reader".into(),
                kind: ProviderKind::LocalServer,
                config: json!({"executable":script, "model": directory.path().join("other.onnx")}),
                enabled: true,
                updated_at: 0,
                label: String::new(),
                is_primary: false,
            })
            .unwrap();
        (directory, Runtime::open(paths).unwrap())
    }

    async fn captioned(route: &VoiceRoute, raw: &str) {
        let job = route
            .speak_captioned(
                raw.into(),
                IntentOptions::default(),
                CaptionMode::Sentences,
                |_, _, _| panic!("invalid media cannot drive captions"),
            )
            .unwrap();
        assert!(matches!(job.wait().await, Err(VoiceError::InvalidAudio)));
    }

    fn recorded(directory: &TempDir) -> String {
        std::fs::read_to_string(directory.path().join("pet.onnx.spoken")).unwrap()
    }

    #[tokio::test]
    async fn setup_preview_honors_mute_and_sends_only_the_disclosed_sentence_without_writeback() {
        let (directory, runtime) = fixture();
        let handle = runtime.handle();
        let request = SetupSpeech {
            starter: "aria".into(),
            provider: "piper-local:reader".into(),
            model: directory.path().join("pet.onnx").to_str().unwrap().into(),
            voice: String::new(),
            rate: Some(1.2),
            pitch: Some(-1.0),
        };
        handle
            .update::<SpeechSettings>(|s| {
                s.enabled = false;
                s.output_volume = 0.0;
            })
            .await
            .unwrap();
        let muted = handle.voice_route().unwrap();
        assert!(matches!(
            muted.synthesize_setup_sample(request.clone()).await,
            Err(VoiceError::Denied)
        ));
        let saved = handle
            .update::<SpeechSettings>(|s| s.output_volume = 0.6)
            .await
            .unwrap();
        assert!(matches!(
            muted.synthesize_setup_sample(request.clone()).await,
            Err(VoiceError::Cancelled)
        ));
        let current = handle.voice_route().unwrap();
        assert!(matches!(
            current.synthesize_setup_sample(request).await,
            Err(VoiceError::InvalidAudio)
        ));
        assert_eq!(
            recorded(&directory),
            "Hello! This is a sample of my voice.\n"
        );
        assert_eq!(handle.settings::<SpeechSettings>().await.unwrap(), saved);
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn saved_profile_replaces_tilde_once_in_captioned_speech_and_preview_without_writeback() {
        let (directory, runtime) = fixture();
        let handle = runtime.handle();
        let model = directory.path().join("pet.onnx");
        handle.update::<SpeechSettings>(move |speech| {
            speech.voice_profiles = vec![json!({
                "id":"pet-voice", "name":"Pet", "baseProvider":"piper-local:reader",
                "baseVoice":"kitten", "baseModel":model, "ust":{
                    "enabled":true, "customReplacements":[{"pattern":"say", "replacement":"say once"}]
                }
            })];
        }).await.unwrap();
        let profiles = handle.voice_profiles().await.unwrap();
        let selected = handle
            .select_voice_profile(profiles.profiles[0].clone())
            .await
            .unwrap();
        let original = selected.profiles[0].clone();
        let startup = handle.voice_route().unwrap();
        handle
            .update::<ThemeSettings>(|theme| theme.dark = !theme.dark)
            .await
            .unwrap();
        assert!(handle
            .update::<SpeechSettings>(|speech| speech.rate = f64::NAN)
            .await
            .is_err());
        captioned(&startup, "a~b").await;
        assert_eq!(recorded(&directory), "a~b\n");

        let delayed = startup.synthesize("stale preview");
        let mut nyan = original.clone();
        nyan.ust.tilde_replacement = Some("nyan".into());
        let saved = handle
            .edit_voice_profile(original.clone(), nyan)
            .await
            .unwrap();
        let current = handle.voice_route().unwrap();
        assert!(matches!(delayed.await, Err(VoiceError::Cancelled)));
        assert!(matches!(
            startup.speak_intent("stale reply".into(), IntentOptions::default()),
            Err(VoiceError::Cancelled)
        ));
        captioned(&current, "a~b").await;
        captioned(&current, "say a~b").await;
        assert!(matches!(
            current.synthesize("say a~b").await,
            Err(VoiceError::InvalidAudio)
        ));
        assert_eq!(
            recorded(&directory),
            "a~b\na nyan b\nsay once a nyan b\nsay once a nyan b\n"
        );

        // A late write from the initial load cannot replace the active profile
        // or revoke its route. Later valid edits still reach the very next job.
        assert_eq!(
            handle
                .edit_voice_profile(original.clone(), original)
                .await
                .unwrap_err(),
            VoiceProfileError::Conflict
        );
        captioned(&current, "a~b").await;
        let nyan = saved.profiles[0].clone();
        let mut meow = nyan.clone();
        meow.ust.tilde_replacement = Some("meow".into());
        handle.edit_voice_profile(nyan, meow).await.unwrap();
        assert!(matches!(
            current.synthesize("late nyan").await,
            Err(VoiceError::Cancelled)
        ));
        captioned(&handle.voice_route().unwrap(), "a~b").await;
        assert_eq!(
            recorded(&directory),
            "a~b\na nyan b\nsay once a nyan b\nsay once a nyan b\na nyan b\na meow b\n"
        );
        runtime.shutdown().await.unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let conn = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        let updates: i64 = conn
            .query_row("SELECT edits FROM speech_commits", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            updates, 3,
            "only selection and the two explicit edits may write speech"
        );
    }

    #[tokio::test]
    async fn failed_profile_reload_keeps_the_selected_transform_and_a_later_edit_recovers() {
        let (directory, runtime) = fixture();
        let handle = runtime.handle();
        let mut pet = VoiceProfile {
            id: "pet-voice".into(),
            name: "Pet".into(),
            base_provider: "piper-local:reader".into(),
            base_model: directory
                .path()
                .join("pet.onnx")
                .to_string_lossy()
                .into_owned(),
            base_voice: "kitten".into(),
            ..VoiceProfile::default()
        };
        pet.ust.tilde_replacement = Some("nyan".into());
        let created = handle.create_voice_profile(pet).await.unwrap();
        handle
            .select_voice_profile(created.profiles[0].clone())
            .await
            .unwrap();
        captioned(&handle.voice_route().unwrap(), "a~b").await;

        // A malformed legacy sibling makes the editor's reload fail. It must
        // neither replace the valid selection nor turn the next reply raw.
        handle
            .update::<SpeechSettings>(|speech| {
                speech
                    .voice_profiles
                    .push(json!({"id":"broken", "ust":true}));
            })
            .await
            .unwrap();
        assert_eq!(
            handle.voice_profiles().await.unwrap_err(),
            VoiceProfileError::Malformed
        );
        captioned(&handle.voice_route().unwrap(), "a~b").await;
        handle
            .update::<SpeechSettings>(|speech| speech.voice_profiles.truncate(1))
            .await
            .unwrap();
        let nyan = handle.voice_profiles().await.unwrap().profiles.remove(0);
        let mut meow = nyan.clone();
        meow.ust.tilde_replacement = Some("meow".into());
        handle.edit_voice_profile(nyan, meow).await.unwrap();
        captioned(&handle.voice_route().unwrap(), "a~b").await;
        assert_eq!(recorded(&directory), "a nyan b\na nyan b\na meow b\n");
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn speech_changes_before_first_turn_revoke_old_work_and_use_the_latest_transform() {
        let (directory, runtime) = fixture();
        let handle = runtime.handle();
        let before = handle.voice_route().unwrap();
        handle
            .update::<ChatSettings>(|chat| chat.stream_idle_timeout_ms += 1)
            .await
            .unwrap();
        assert!(!before.output_changed());
        let profiles = handle
            .create_voice_profile(VoiceProfile {
                id: "pet-voice".into(),
                name: "Pet".into(),
                base_provider: "piper-local:reader".into(),
                base_model: directory
                    .path()
                    .join("pet.onnx")
                    .to_string_lossy()
                    .into_owned(),
                base_voice: "kitten".into(),
                ..VoiceProfile::default()
            })
            .await
            .unwrap();
        handle
            .select_voice_profile(profiles.profiles[0].clone())
            .await
            .unwrap();
        let selected = handle.voice_route().unwrap();
        let change = || {
            handle.update::<SpeechSettings>(|speech| {
                speech.rate += 0.25;
                speech.voice_profiles[0]["ust"]["tildeReplacement"] = json!("nyan");
            })
        };
        tokio::try_join!(change(), change(), change()).unwrap();
        for stale in [before, selected] {
            assert!(matches!(
                stale.speak_intent("late".into(), IntentOptions::default()),
                Err(VoiceError::Cancelled)
            ));
        }
        captioned(&handle.voice_route().unwrap(), "a~b").await;
        assert_eq!(recorded(&directory), "a nyan b\n");
        runtime.shutdown().await.unwrap();
    }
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
async fn rejected_managed_whisper_cannot_reuse_a_manual_client_or_replace_its_file() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let manual = root.path().join("manual.bin");
    std::fs::write(&manual, b"local user file").unwrap();
    let local = manual.to_string_lossy().into_owned();
    let provider = "whisper-local:studio";
    handle
        .save_provider(ProviderEdit {
            id: "whisper-local".into(),
            instance_id: "studio".into(),
            enabled: true,
            model: local.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let saved = handle
        .update::<HearingSettings>(move |h| {
            h.active_provider = provider.into();
            h.active_model = local;
        })
        .await
        .unwrap();
    // Preparing a manual file constructs only a lazy client, never inference.
    let prepared = handle.prepare_engine("whisper-local", "studio").await;
    if cfg!(feature = "whisper-local") {
        assert!(prepared.unwrap());
    } else {
        assert!(matches!(prepared, Err(VoiceError::Unavailable)));
    }
    let managed = paths.managed_model_path(ModelId::Whisper);
    std::fs::create_dir_all(managed.parent().unwrap()).unwrap();
    std::fs::write(&managed, b"not the pinned artifact").unwrap();
    let choice = handle
        .update_hearing(
            Some((
                saved.active_provider,
                saved.active_model,
                saved.active_custom_model,
            )),
            |h| h.active_model = MANAGED_WHISPER_MODEL.into(),
        )
        .await
        .unwrap();
    assert!(matches!(
        handle.prepare_engine("whisper-local", "studio").await,
        Err(VoiceError::Unavailable)
    ));
    let route = handle.voice_route().unwrap();
    assert!(matches!(
        route
            .check_setup_hearing(SetupHearing {
                provider: provider.into(),
                model: Some(MANAGED_WHISPER_MODEL.into()),
            })
            .await,
        Err(VoiceError::Unavailable)
    ));
    assert!(matches!(
        route.transcribe(vec![1, -2]).await,
        Err(VoiceError::Unavailable)
    ));
    assert_eq!(handle.settings::<HearingSettings>().await.unwrap(), choice);
    assert_eq!(std::fs::read(&manual).unwrap(), b"local user file");
    assert_eq!(std::fs::read(&managed).unwrap(), b"not the pinned artifact");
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
