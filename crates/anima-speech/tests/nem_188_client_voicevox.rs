// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the VOICEVOX-family speech clients
//! (VOICEVOX and AivisSpeech) through the public `anima_speech` API.
//!
//! Only publicly re-exported symbols are used: `build_tts_client`,
//! `find_tts_provider`, `TtsProviderConfig`, `TtsProviderKind`,
//! `TTS_PROVIDER_DEFS`, `SynthesizeOptions`, and the `SpeechSynthesizer`
//! trait methods on the resulting client. Synthesis runs against a local
//! `127.0.0.1:0` loopback mock of the two-step `audio_query` → `synthesis`
//! protocol; validation failures assert that no request is sent at all.
//! No external network.
//!
//! `SpeechError` is module-private, so errors are asserted through their
//! `Display` representation (`to_string`).

use std::sync::{Arc, Mutex};

use anima_speech::{
    build_tts_client, find_tts_provider, SynthesizeOptions, TtsProviderConfig, TtsProviderKind,
    TTS_PROVIDER_DEFS,
};
use futures_util::StreamExt as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

fn voicevox_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "voicevox".to_owned(),
        ..Default::default()
    }
}

fn aivis_cfg() -> TtsProviderConfig {
    TtsProviderConfig {
        id: "aivis-speech".to_owned(),
        ..Default::default()
    }
}

/// One request captured by the loopback mock.
#[derive(Debug, Clone)]
struct Captured {
    path: String,
    body: String,
}

/// Minimal loopback mock of a VOICEVOX-family engine: answers `audio_query`
/// with a query JSON document and every other POST with fixed WAV bytes.
struct MockVoicevox {
    base_url: String,
    requests: Arc<Mutex<Vec<Captured>>>,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

const AUDIO_QUERY_JSON: &str = r#"{"speedScale":0.5,"pitchScale":9.0,"intonationScale":9.0,"volumeScale":9.0,"kana":"テスト","outputSamplingRate":24000}"#;
const WAV_BYTES: &[u8] = b"RIFF\x24\x00\x00\x00WAVE-fake-pcm";

impl MockVoicevox {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback mock on 127.0.0.1:0");
        let addr = listener.local_addr().expect("loopback mock local_addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let store = Arc::clone(&requests);
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => match accepted {
                        Ok((mut stream, _)) => {
                            let store = Arc::clone(&store);
                            tokio::spawn(async move {
                                let Some((path, body)) = read_request(&mut stream).await else {
                                    return;
                                };
                                store
                                    .lock()
                                    .expect("mock requests mutex")
                                    .push(Captured { path: path.clone(), body });
                                let (content_type, payload): (&str, &[u8]) =
                                    if path.starts_with("/audio_query") {
                                        ("application/json", AUDIO_QUERY_JSON.as_bytes())
                                    } else {
                                        ("audio/wav", WAV_BYTES)
                                    };
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    payload.len()
                                );
                                let _ = stream.write_all(head.as_bytes()).await;
                                let _ = stream.write_all(payload).await;
                                let _ = stream.shutdown().await;
                            });
                        }
                        Err(_) => break,
                    },
                }
            }
        });

        Self {
            base_url: format!("http://127.0.0.1:{}/", addr.port()),
            requests,
            shutdown: Some(shutdown_tx),
            task,
        }
    }

    fn requests(&self) -> Vec<Captured> {
        self.requests.lock().expect("mock requests mutex").clone()
    }
}

impl Drop for MockVoicevox {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        self.task.abort();
    }
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<(String, String)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let path = head.lines().next()?.split_whitespace().nth(1)?.to_string();
    let len = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < len {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(len);
    Some((path, String::from_utf8_lossy(&body).into_owned()))
}

async fn drain<S, Item, E>(mut stream: S) -> Vec<u8>
where
    S: futures_util::Stream<Item = Result<Item, E>> + Unpin,
    Item: std::ops::Deref<Target = [u8]>,
    E: std::fmt::Debug,
{
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        out.extend_from_slice(&chunk.expect("audio chunk"));
    }
    out
}

#[tokio::test]
async fn voicevox_builds_from_catalog_with_correct_id() {
    let client = build_tts_client(voicevox_cfg()).expect("voicevox client must build");
    assert_eq!(client.id(), "voicevox");
    assert_eq!(client.degraded_reason(), None);

    // The same provider id, pointed at a loopback engine, synthesizes audio end to end.
    let mock = MockVoicevox::start().await;
    let client = build_tts_client(TtsProviderConfig {
        id: "voicevox".to_owned(),
        base_url: Some(mock.base_url.clone()),
        ..Default::default()
    })
    .expect("voicevox client with loopback base_url must build");
    let audio = drain(
        client
            .synthesize("テスト", "3", &SynthesizeOptions::default())
            .await
            .expect("synthesize"),
    )
    .await;
    assert_eq!(audio, WAV_BYTES);

    let reqs = mock.requests();
    assert_eq!(reqs.len(), 2, "two-step protocol");
    assert_eq!(
        reqs[0].path,
        "/audio_query?speaker=3&text=%E3%83%86%E3%82%B9%E3%83%88"
    );
    assert_eq!(reqs[1].path, "/synthesis?speaker=3");
    assert!(
        reqs[1].body.contains("\"kana\":\"テスト\""),
        "{}",
        reqs[1].body
    );
}

#[tokio::test]
async fn aivis_speech_builds_from_catalog_with_correct_id() {
    let client = build_tts_client(aivis_cfg()).expect("aivis-speech client must build");
    assert_eq!(client.id(), "aivis-speech");
    assert_eq!(client.degraded_reason(), None);

    // AivisSpeech speaks the same two-step protocol; drive it through a loopback engine.
    let mock = MockVoicevox::start().await;
    let client = build_tts_client(TtsProviderConfig {
        id: "aivis-speech".to_owned(),
        base_url: Some(mock.base_url.clone()),
        ..Default::default()
    })
    .expect("aivis-speech client with loopback base_url must build");
    let audio = drain(
        client
            .synthesize("こんにちは", "8", &SynthesizeOptions::default())
            .await
            .expect("synthesize"),
    )
    .await;
    assert_eq!(audio, WAV_BYTES);

    let reqs = mock.requests();
    assert_eq!(reqs.len(), 2, "two-step protocol");
    assert_eq!(
        reqs[0].path,
        "/audio_query?speaker=8&text=%E3%81%93%E3%82%93%E3%81%AB%E3%81%A1%E3%81%AF"
    );
    assert_eq!(reqs[1].path, "/synthesis?speaker=8");
}

#[test]
fn voicevox_catalog_def_metadata() {
    let def = find_tts_provider("voicevox").expect("voicevox def must exist");
    assert_eq!(def.id, "voicevox");
    assert_eq!(def.name, "VOICEVOX");
    assert_eq!(def.kind, TtsProviderKind::VoicevoxFamily);
    assert_eq!(def.default_base_url, "http://localhost:50021/");
    assert_eq!(def.default_model, "default");
    assert_eq!(def.default_voice, "");
    assert!(!def.requires_api_key);
    assert_eq!(def.alias_of, None);
}

#[test]
fn aivis_speech_catalog_def_metadata() {
    let def = find_tts_provider("aivis-speech").expect("aivis-speech def must exist");
    assert_eq!(def.id, "aivis-speech");
    assert_eq!(def.name, "AivisSpeech");
    assert_eq!(def.kind, TtsProviderKind::VoicevoxFamily);
    assert_eq!(def.default_base_url, "http://localhost:10101/");
    assert_eq!(def.default_model, "default");
    assert_eq!(def.default_voice, "");
    assert!(!def.requires_api_key);
    assert_eq!(def.alias_of, Some("voicevox"));
}

#[test]
fn tts_provider_defs_contains_voicevox_family() {
    let ids: Vec<&str> = TTS_PROVIDER_DEFS.iter().map(|d| d.id).collect();
    assert!(
        ids.contains(&"voicevox"),
        "voicevox missing from catalog: {ids:?}"
    );
    assert!(
        ids.contains(&"aivis-speech"),
        "aivis-speech missing from catalog: {ids:?}"
    );
    let voicevox = TTS_PROVIDER_DEFS
        .iter()
        .find(|d| d.id == "voicevox")
        .expect("voicevox row");
    assert_eq!(voicevox.kind, TtsProviderKind::VoicevoxFamily);
    let aivis = TTS_PROVIDER_DEFS
        .iter()
        .find(|d| d.id == "aivis-speech")
        .expect("aivis-speech row");
    assert_eq!(aivis.kind, TtsProviderKind::VoicevoxFamily);

    // Both entries resolve to a buildable client with the catalog defaults.
    for id in ["voicevox", "aivis-speech"] {
        let built = build_tts_client(TtsProviderConfig {
            id: id.to_owned(),
            ..Default::default()
        })
        .expect("catalog entry must build");
        assert_eq!(built.id(), id);
        assert_eq!(built.degraded_reason(), None);
    }
}

#[tokio::test]
async fn synthesize_rejects_empty_text_before_network() {
    let mock = MockVoicevox::start().await;
    let client = build_tts_client(TtsProviderConfig {
        id: "voicevox".to_owned(),
        base_url: Some(mock.base_url.clone()),
        ..Default::default()
    })
    .expect("voicevox client must build");

    for text in ["", "   ", "\n\t", " "] {
        let err = match client
            .synthesize(text, "3", &SynthesizeOptions::default())
            .await
        {
            Err(e) => e,
            Ok(_) => panic!("expected an error for text {text:?}"),
        };
        let msg = err.to_string();
        assert!(msg.contains("invalid config"), "text {text:?}: {msg}");
        assert!(
            msg.contains("cannot synthesize empty text"),
            "text {text:?}: {msg}"
        );
    }
    assert!(
        mock.requests().is_empty(),
        "empty/whitespace text must not reach the engine"
    );
}

#[tokio::test]
async fn synthesize_rejects_missing_voice_before_network() {
    let mock = MockVoicevox::start().await;
    let client = build_tts_client(TtsProviderConfig {
        id: "voicevox".to_owned(),
        base_url: Some(mock.base_url.clone()),
        ..Default::default()
    })
    .expect("voicevox client must build");
    for voice in ["", "   "] {
        let err = match client
            .synthesize("hello", voice, &SynthesizeOptions::default())
            .await
        {
            Err(e) => e,
            Ok(_) => panic!("expected an error for voice {voice:?}"),
        };
        let msg = err.to_string();
        assert!(msg.contains("invalid config"), "voice {voice:?}: {msg}");
        assert!(msg.contains("style id"), "voice {voice:?}: {msg}");
        assert!(msg.contains("VOICEVOX"), "voice {voice:?}: {msg}");
    }
    assert!(
        mock.requests().is_empty(),
        "missing voice must not reach the engine"
    );
}

#[tokio::test]
async fn build_tts_client_with_explicit_base_url_for_voicevox() {
    let mock = MockVoicevox::start().await;
    let cfg = TtsProviderConfig {
        id: "voicevox".to_owned(),
        base_url: Some(mock.base_url.clone()),
        ..Default::default()
    };
    let client = build_tts_client(cfg).expect("voicevox with explicit base_url must build");
    assert_eq!(client.id(), "voicevox");

    // The explicit endpoint is really used for both protocol steps.
    let audio = drain(
        client
            .synthesize("hello", "3", &SynthesizeOptions::default())
            .await
            .expect("synthesize"),
    )
    .await;
    assert_eq!(audio, WAV_BYTES);
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].path, "/audio_query?speaker=3&text=hello");
    assert_eq!(reqs[1].path, "/synthesis?speaker=3");
}

#[tokio::test]
async fn build_tts_client_with_voice_config_and_kind_override_for_voicevox() {
    let mock = MockVoicevox::start().await;
    let cfg = TtsProviderConfig {
        id: "custom-voicevox".to_owned(),
        kind: Some(TtsProviderKind::VoicevoxFamily),
        base_url: Some(mock.base_url.clone()),
        voice: Some("8".to_owned()),
        ..Default::default()
    };
    let client = build_tts_client(cfg).expect("custom voicevox client must build");
    assert_eq!(client.id(), "custom-voicevox");

    // An empty call voice falls back to the configured voice, which the engine receives.
    let audio = drain(
        client
            .synthesize("hello", "", &SynthesizeOptions::default())
            .await
            .expect("synthesize"),
    )
    .await;
    assert_eq!(audio, WAV_BYTES);
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].path, "/audio_query?speaker=8&text=hello");
    assert_eq!(reqs[1].path, "/synthesis?speaker=8");
}
