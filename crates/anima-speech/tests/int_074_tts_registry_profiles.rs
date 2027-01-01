// SPDX-License-Identifier: MIT

//! Integration tests for `anima_speech`: TTS provider registry, voice
//! profiles/UST, config validation, and `build_tts_client` dispatch across
//! registered backends.

use anima_speech::{
    build_tts_client, find_tts_provider, SpeechError, SynthesizeOptions, TtsProviderConfig,
    TtsProviderKind, TTS_PROVIDER_DEFS,
};
#[cfg(feature = "kokoro")]
use anima_speech::{KokoroConfig, KokoroSynthesizer};
use base64::Engine as _;
use futures_util::TryStreamExt as _;
use std::collections::HashSet;
#[cfg(feature = "kokoro")]
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn cfg_for(id: &str) -> TtsProviderConfig {
    TtsProviderConfig {
        id: id.to_owned(),
        ..Default::default()
    }
}

#[test]
fn catalog_has_unique_ids() {
    let expected = [
        "speech-noop",
        "virtual-audio-studio",
        "kokoro-local",
        "moss-nano-local",
        "pocket-tts-local",
        "ming3-local",
        "airi-audio-server",
        "chatterbox",
        "openai-audio-speech",
        "openai-compatible-audio-speech",
        "comet-api-speech",
        "xai-audio-speech",
        "index-tts-vllm",
        "voicevox",
        "aivis-speech",
        "player2-speech",
        "openrouter-audio-speech",
    ];
    assert_eq!(TTS_PROVIDER_DEFS.len(), expected.len());
    let mut seen = HashSet::new();
    for def in TTS_PROVIDER_DEFS {
        assert!(seen.insert(def.id), "duplicate catalog id {}", def.id);
    }
    assert_eq!(seen, HashSet::from(expected));
}

#[test]
fn catalog_rows_complete_and_kebab_ids() {
    let expected_rows = [
        (
            "speech-noop",
            "None",
            "noop",
            "",
            "Empty WAV; plays silence. Matches the Vue noop semantics (empty buffer).",
        ),
        (
            "virtual-audio-studio",
            "Audio Studio (Virtual)",
            "virtual",
            "",
            "Vue-only composition over other engines with JS premium FX; no HTTP contract exists.",
        ),
        (
            "kokoro-local",
            "Kokoro TTS",
            "kokoro",
            "af_heart",
            "In-process ONNX Runtime inference; G2P via espeak-ng when a binary is reachable (env AIRI_QT_ESPEAK or a standard location), rule-based fallback otherwise. Model + voices fetched on first run; never committed.",
        ),
        (
            "moss-nano-local",
            "Moss TTS (Nano)",
            "moss-tts-nano-100m",
            "",
            "In-process adapter (getMossAdapterInstance), not an HTTP service.",
        ),
        (
            "pocket-tts-local",
            "Pocket TTS (Kyutai Local)",
            "english_2026-04",
            "",
            "In-process adapter (getPocketTtsAdapterInstance), not an HTTP service.",
        ),
        (
            "ming3-local",
            "Ming 3.0 TTS",
            "ming3",
            "",
            "In-process WASM adapter (getMing3AdapterInstance), not an HTTP service.",
        ),
        (
            "airi-audio-server",
            "AIRI Audio Server",
            "omnivoice-tts",
            "",
            "OpenAI-compatible; the Vue registry points createOpenAI at it identically.",
        ),
        (
            "chatterbox",
            "Chatterbox (Legacy)",
            "omnivoice-tts",
            "",
            "Legacy alias of AIRI Audio Server (same default base URL).",
        ),
        (
            "openai-audio-speech",
            "OpenAI",
            "tts-1",
            "alloy",
            "POST /audio/speech; speed sent when set; response_format sent when set.",
        ),
        (
            "openai-compatible-audio-speech",
            "OpenAI Compatible",
            "tts-1",
            "alloy",
            "BYO endpoint; no default base URL (required).",
        ),
        (
            "comet-api-speech",
            "CometAPI Speech",
            "tts-1",
            "alloy",
            "OpenAI-compatible hosted gateway.",
        ),
        (
            "xai-audio-speech",
            "xAI",
            "grok-2-tts",
            "Ara",
            "xAI has no model selection; grok-2-tts is the Vue-listed model id.",
        ),
        (
            "index-tts-vllm",
            "Index-TTS by Bilibili",
            "IndexTTS-1.5",
            "",
            "Vue calls xsai generateSpeech against {base}/tts/ → POST localhost:11996/tts/audio/speech. There is NO /synthesize endpoint anywhere in this repo; the Control Center label was not verifiable. Voices at GET {base}/audio/voices.",
        ),
        (
            "voicevox",
            "VOICEVOX",
            "default",
            "",
            "Two-step audio_query → synthesis; speed/pitch/intonation/volume mapped to *Scale fields.",
        ),
        (
            "aivis-speech",
            "AivisSpeech",
            "default",
            "",
            "Identical VOICEVOX-family contract on port 10101.",
        ),
        (
            "player2-speech",
            "Player2 Speech",
            "player2-tts",
            "",
            "Vue uses @xsai-ext createPlayer2: POST {base}/tts/speak, body {audio_format?, play_in_app:false, speed?, text, voice_ids:[voice]}, response JSON {data: base64}. game_key header defaults to 'airi'.",
        ),
        (
            "openrouter-audio-speech",
            "OpenRouter",
            "openai/gpt-audio-mini",
            "alloy",
            "chat/completions modalities [text,audio] stream:true; SSE delta.audio.data base64 PCM16 24 kHz wrapped to WAV (mirrors the Vue wrapper).",
        ),
    ];
    assert_eq!(TTS_PROVIDER_DEFS.len(), expected_rows.len());
    for (id, name, model, voice, note) in expected_rows {
        let def = find_tts_provider(id).unwrap_or_else(|| panic!("{id} missing from catalog"));
        assert!(!def.id.is_empty(), "empty id");
        assert_eq!(def.name, name, "name for {id}");
        assert_eq!(def.default_model, model, "model for {id}");
        assert_eq!(def.default_voice, voice, "voice for {id}");
        assert!(!def.note.is_empty(), "empty note for {id}");
        assert_eq!(def.note, note, "note for {id}");
        assert!(
            def.id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
            "non-kebab catalog id {}",
            def.id
        );
    }
}

#[test]
fn unsupported_kind_count_is_four() {
    let unsupported: Vec<_> = TTS_PROVIDER_DEFS
        .iter()
        .filter(|d| d.kind == TtsProviderKind::Unsupported)
        .collect();
    assert_eq!(unsupported.len(), 4);
    let expected = [
        (
            "virtual-audio-studio",
            "Vue-only composition over other engines with JS premium FX; no HTTP contract exists.",
        ),
        (
            "moss-nano-local",
            "In-process adapter (getMossAdapterInstance), not an HTTP service.",
        ),
        (
            "pocket-tts-local",
            "In-process adapter (getPocketTtsAdapterInstance), not an HTTP service.",
        ),
        (
            "ming3-local",
            "In-process WASM adapter (getMing3AdapterInstance), not an HTTP service.",
        ),
    ];
    let mut ids: Vec<&str> = unsupported.iter().map(|d| d.id).collect();
    ids.sort_unstable();
    let mut expected_ids: Vec<&str> = expected.iter().map(|(id, _)| *id).collect();
    expected_ids.sort_unstable();
    assert_eq!(ids, expected_ids);
    for (id, note) in expected {
        let def = find_tts_provider(id).expect("unsupported provider row");
        assert_eq!(def.kind, TtsProviderKind::Unsupported, "{id}");
        assert!(!def.note.is_empty(), "unsupported {id} needs a reason note");
        assert_eq!(def.note, note, "{id} reason");
    }
}

#[test]
fn alias_targets_resolve_and_share_kind() {
    let aliases = [
        ("chatterbox", "airi-audio-server"),
        ("aivis-speech", "voicevox"),
        ("openai-compatible-audio-speech", "openai-audio-speech"),
    ];
    for (alias_id, target_id) in aliases {
        let alias = find_tts_provider(alias_id).expect("alias row exists");
        let target = find_tts_provider(target_id).expect("alias target exists");
        assert_eq!(
            alias.alias_of,
            Some(target_id),
            "{} alias_of should be {}",
            alias_id,
            target_id
        );
        assert_eq!(
            alias.kind, target.kind,
            "alias {} must share the wire kind of {}",
            alias_id, target_id
        );
    }
}

#[test]
fn find_tts_provider_is_exact_case_sensitive_no_trim() {
    assert!(find_tts_provider("openai-audio-speech").is_some());
    for miss in [
        "",
        "openai",
        "OpenAI-Audio-Speech",
        " openai-audio-speech",
        "openai-audio-speech ",
        "no-such-provider",
        "speech-noop ",
    ] {
        assert!(find_tts_provider(miss).is_none(), "{miss:?}");
    }
    let noop = find_tts_provider("speech-noop").expect("noop row");
    assert_eq!(noop.id, "speech-noop");
    assert_eq!(noop.kind, TtsProviderKind::Noop);
    assert!(!noop.requires_api_key);
}

#[test]
fn tts_provider_kind_serde_kebab_round_trip() {
    let cases = [
        (TtsProviderKind::OpenAiCompatible, "open-ai-compatible"),
        (TtsProviderKind::VoicevoxFamily, "voicevox-family"),
        (TtsProviderKind::Player2, "player2"),
        (TtsProviderKind::OpenRouterAudio, "open-router-audio"),
        (TtsProviderKind::KokoroLocal, "kokoro-local"),
        (TtsProviderKind::Unsupported, "unsupported"),
        (TtsProviderKind::Noop, "noop"),
    ];
    for (kind, tag) in cases {
        let encoded = serde_json::to_string(&kind).expect("serialize kind");
        assert_eq!(encoded, format!("\"{tag}\""), "external tag for {kind:?}");
        let decoded: TtsProviderKind = serde_json::from_str(&encoded).expect("deserialize kind");
        assert_eq!(decoded, kind, "round trip for {kind:?}");
        assert_eq!(
            serde_json::from_str::<TtsProviderKind>(&format!("\"{tag}\""))
                .expect("deserialize tag"),
            kind,
            "tag {tag} maps to {kind:?}"
        );
    }
    assert!(serde_json::from_str::<TtsProviderKind>("\"banana\"").is_err());
    assert!(serde_json::from_str::<TtsProviderKind>("\"openai-compatible\"").is_err());
    assert!(serde_json::from_str::<TtsProviderKind>("\"OpenAiCompatible\"").is_err());
}

#[test]
fn build_rejects_unknown_id_invalid_config() {
    match build_tts_client(cfg_for("no-such-provider")) {
        Err(SpeechError::InvalidConfig(msg)) => {
            assert!(
                msg.contains("unknown speech provider id: no-such-provider"),
                "{msg}"
            );
        }
        Err(other) => panic!("expected InvalidConfig for unknown id, got {other:?}"),
        Ok(_) => panic!("expected InvalidConfig for unknown id, got Ok"),
    }
    match build_tts_client(cfg_for("")) {
        Err(SpeechError::InvalidConfig(msg)) => {
            assert!(msg.contains("unknown speech provider id: "), "{msg}");
        }
        Err(other) => panic!("expected InvalidConfig for empty id, got {other:?}"),
        Ok(_) => panic!("expected InvalidConfig for empty id, got Ok"),
    }
}

#[test]
fn retired_accounts_cannot_be_reinterpreted_as_custom_speech_endpoints() {
    for id in [
        "elevenlabs",
        "google-gemini-audio-speech",
        "aws-polly-tts",
        "minimax-speech",
        "mimo-audio-speech",
        "microsoft-speech",
        "deepgram-tts",
        "alibaba-cloud-model-studio",
        "volcengine",
        "  ELEVENLABS ",
        "ELEVENLABS:work",
        "elevenlabs-native",
        " ElevenLabs-Native :work",
        "azure-speech",
        "AZURE-SPEECH:*",
        "microsoft-speech:account:subaccount",
    ] {
        for kind in [
            None,
            Some(TtsProviderKind::OpenAiCompatible),
            Some(TtsProviderKind::OpenRouterAudio),
        ] {
            let cfg = TtsProviderConfig {
                id: id.into(),
                kind,
                api_key: Some("old-secret".into()),
                base_url: Some("https://example.invalid/v1/".into()),
                ..Default::default()
            };
            assert!(
                matches!(build_tts_client(cfg), Err(SpeechError::InvalidConfig(message))
                if message.contains("unknown speech provider") && !message.contains("old-secret")),
                "{id}: {kind:?}"
            );
        }
    }
}

#[test]
fn custom_speech_identity_is_not_blocked_by_substrings_instance_or_model() {
    for id in [
        "custom-elevenlabs-native",
        "azure-speech-proxy",
        "custom:elevenlabs",
    ] {
        let client = build_tts_client(TtsProviderConfig {
            id: id.into(),
            kind: Some(TtsProviderKind::OpenAiCompatible),
            base_url: Some("http://127.0.0.1:9/v1/".into()),
            model: Some("elevenlabs-native/voice".into()),
            ..Default::default()
        })
        .expect("explicit compatible endpoint");
        assert_eq!(client.id(), id);
    }
}

#[test]
fn build_rejects_missing_blank_api_key() {
    for key in [None, Some(String::new()), Some("   ".to_owned())] {
        let mut cfg = cfg_for("openai-audio-speech");
        cfg.api_key = key;
        match build_tts_client(cfg) {
            Err(SpeechError::InvalidConfig(msg)) => {
                assert!(
                    msg.contains("API key required for speech provider openai-audio-speech"),
                    "{msg}"
                );
            }
            Err(other) => panic!("expected InvalidConfig for missing key, got {other:?}"),
            Ok(_) => panic!("expected InvalidConfig for missing key, got Ok"),
        }
    }
    // A provider without a key requirement builds without a key.
    let client = build_tts_client(cfg_for("voicevox")).expect("voicevox builds without key");
    assert_eq!(client.id(), "voicevox");
}

#[test]
fn build_requires_base_url_for_openai_compatible_byo() {
    match build_tts_client(cfg_for("openai-compatible-audio-speech")) {
        Err(SpeechError::InvalidConfig(msg)) => {
            assert!(
                msg.contains("base_url required for openai-compatible-audio-speech"),
                "{msg}"
            );
        }
        Err(other) => panic!("expected InvalidConfig for missing base_url, got {other:?}"),
        Ok(_) => panic!("expected InvalidConfig for missing base_url, got Ok"),
    }
    let mut cfg = cfg_for("openai-compatible-audio-speech");
    cfg.base_url = Some("http://127.0.0.1:9/v1/".to_owned());
    assert_eq!(
        build_tts_client(cfg)
            .expect("builds once base_url supplied")
            .id(),
        "openai-compatible-audio-speech"
    );
    // A blank base_url does not rescue it.
    let mut cfg = cfg_for("custom-openai");
    cfg.kind = Some(TtsProviderKind::OpenAiCompatible);
    cfg.base_url = Some("   ".to_owned());
    match build_tts_client(cfg) {
        Err(SpeechError::InvalidConfig(msg)) => {
            assert!(msg.contains("base_url required"), "{msg}");
        }
        Err(other) => panic!("expected InvalidConfig for blank base_url, got {other:?}"),
        Ok(_) => panic!("expected InvalidConfig for blank base_url, got Ok"),
    }
}

/// One-connection-per-request loopback TTS mock. Routes by path so each
/// provider family's wire contract gets a real parser-visible response.
async fn start_loopback_tts_mock() -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback TTS mock");
    let addr = listener.local_addr().expect("loopback TTS mock addr");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let head_end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let content_length: usize = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse().ok())
                    })
                    .unwrap_or(0);
                while buf.len() < head_end + 4 + content_length {
                    let n = match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&chunk[..n]);
                }
                let path = head
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("")
                    .to_string();
                let body = mock_tts_body(&path);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    format!("http://127.0.0.1:{}/", addr.port())
}

fn mock_tts_body(path: &str) -> Vec<u8> {
    if path.contains("audio_query") {
        return br#"{"speedScale":1.0,"pitchScale":0.0,"intonationScale":1.0,"volumeScale":1.0}"#
            .to_vec();
    }
    if path.contains("/synthesis") {
        return b"voicevox-synthesis-wav".to_vec();
    }
    if path.contains("/tts/speak") {
        let data = base64::engine::general_purpose::STANDARD.encode(b"player2-audio");
        return format!(r#"{{"data":"{data}"}}"#).into_bytes();
    }
    if path.contains("/chat/completions") {
        let data = base64::engine::general_purpose::STANDARD.encode(b"openrouter-pcm16");
        return format!(
            "data: {{\"choices\":[{{\"delta\":{{\"audio\":{{\"data\":\"{data}\"}}}}}}]}}\n\ndata: [DONE]\n\n"
        )
        .into_bytes();
    }
    if path.contains("/audio/speech") {
        return b"openai-compatible-audio".to_vec();
    }
    b"unexpected-tts-path".to_vec()
}

#[tokio::test]
async fn build_dispatches_every_catalog_id() {
    let base_url = start_loopback_tts_mock().await;
    for def in TTS_PROVIDER_DEFS {
        let cfg = TtsProviderConfig {
            id: def.id.to_owned(),
            kind: None,
            api_key: Some("test-key".to_owned()),
            base_url: Some(base_url.clone()),
            model: None,
            voice: None,
            extra: Default::default(),
        };
        let res = build_tts_client(cfg);
        match def.kind {
            TtsProviderKind::Unsupported => match res {
                Err(SpeechError::UnsupportedProvider(msg)) => {
                    assert!(
                        msg.starts_with(def.id),
                        "{}: msg starts with id, got {msg:?}",
                        def.id
                    );
                    assert!(
                        msg.contains(def.note),
                        "{}: msg contains note, got {msg:?}",
                        def.id
                    );
                }
                Err(other) => panic!("{}: expected UnsupportedProvider, got {other:?}", def.id),
                Ok(_) => panic!("{}: expected UnsupportedProvider, got Ok", def.id),
            },
            #[cfg(feature = "kokoro")]
            TtsProviderKind::KokoroLocal => match res {
                Ok(client) => assert_eq!(client.id(), def.id, "{0} id", def.id),
                Err(SpeechError::Provider(msg)) => {
                    assert!(msg.contains("kokoro"), "{0}: {msg}", def.id);
                }
                Err(other) => panic!("{0}: expected Ok/Provider, got {other:?}", def.id),
            },
            #[cfg(not(feature = "kokoro"))]
            TtsProviderKind::KokoroLocal => match res {
                Err(SpeechError::UnsupportedProvider(msg)) => {
                    assert!(msg.contains(def.id), "{msg}");
                    assert!(msg.contains("enable the `kokoro` feature"), "{msg}");
                }
                Err(other) => panic!("expected disabled-engine error, got {other:?}"),
                Ok(_) => panic!("disabled Kokoro must not build a synthesizer"),
            },
            _ => {
                let client =
                    res.unwrap_or_else(|e| panic!("{}: expected Ok build, got {e:?}", def.id));
                assert_eq!(client.id(), def.id, "{0} id", def.id);
                let voice = if matches!(def.kind, TtsProviderKind::VoicevoxFamily) {
                    "1"
                } else {
                    ""
                };
                let stream = client
                    .synthesize("hello there", voice, &SynthesizeOptions::default())
                    .await
                    .unwrap_or_else(|e| panic!("{}: expected Ok synthesis, got {e:?}", def.id));
                let audio: Vec<u8> = stream
                    .try_fold(Vec::new(), |mut acc, chunk| async move {
                        acc.extend(&chunk);
                        Ok(acc)
                    })
                    .await
                    .unwrap_or_else(|e| panic!("{}: synthesis stream error, got {e:?}", def.id));
                match def.kind {
                    TtsProviderKind::OpenAiCompatible => assert_eq!(
                        audio, b"openai-compatible-audio",
                        "{}: real synthesis wire body",
                        def.id
                    ),
                    TtsProviderKind::VoicevoxFamily => assert_eq!(
                        audio, b"voicevox-synthesis-wav",
                        "{}: real synthesis wire body",
                        def.id
                    ),
                    TtsProviderKind::Player2 => assert_eq!(
                        audio, b"player2-audio",
                        "{}: real synthesis wire body",
                        def.id
                    ),
                    TtsProviderKind::OpenRouterAudio => {
                        assert_eq!(&audio[..4], b"RIFF", "{}: WAV wrapper", def.id);
                        assert_eq!(&audio[8..12], b"WAVE", "{}: WAV wrapper", def.id);
                    }
                    TtsProviderKind::Noop => {
                        assert_eq!(audio.len(), 44, "{}: silent WAV", def.id);
                        assert_eq!(&audio[0..4], b"RIFF", "{}: silent WAV", def.id);
                    }
                    _ => panic!("{}: unhandled kind {:?}", def.id, def.kind),
                }
            }
        }
    }
}

#[tokio::test]
async fn noop_client_id_and_silent_wav() {
    let client = build_tts_client(cfg_for("speech-noop")).expect("build noop");
    assert_eq!(client.id(), "speech-noop");
    assert_eq!(client.degraded_reason(), None);

    let stream = client
        .synthesize(
            "anything at all",
            "ignored-voice",
            &SynthesizeOptions::default(),
        )
        .await
        .expect("noop synthesize");
    let wav: Vec<u8> = stream
        .try_fold(Vec::new(), |mut acc, chunk| async move {
            acc.extend(&chunk);
            Ok(acc)
        })
        .await
        .expect("collect noop stream");
    assert_eq!(wav.len(), 44);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(
        u32::from_le_bytes(wav[40..44].try_into().expect("data size")),
        0
    );
}

#[cfg(feature = "kokoro")]
#[test]
fn kokoro_local_missing_model_provider_error() {
    let dir = tempdir().expect("tempdir");
    let config = KokoroConfig {
        model_path: dir.path().join("kokoro-v1.0.onnx"),
        voices_dir: dir.path().join("voices"),
        voice: "am_michael".to_owned(),
        auto_download: false,
        espeak_path: None,
        download_timeout_secs: 0,
    };
    match KokoroSynthesizer::with_config(config) {
        Err(SpeechError::Provider(msg)) => {
            assert!(msg.contains("kokoro"), "{msg}");
            assert!(msg.contains("auto-download disabled"), "{msg}");
        }
        Err(other) => panic!("expected Provider error, got {other:?}"),
        Ok(_) => panic!("expected missing-model error, got Ok"),
    }
}
