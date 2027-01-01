// SPDX-License-Identifier: MIT

//! Integration tests for `anima_speech`'s VOICEVOX-family TTS client against a
//! real local `127.0.0.1:0` TCP/HTTP mock server.
//!
//! Drives the two-step `audio_query` → `synthesis` HTTP protocol over loopback,
//! verifying query-params, request bodies, WAV/PCM response bytes, and HTTP
//! 400/500/invalid-JSON error mapping. `MockHttpServer` is `pub(crate)`, so this
//! test ships its own loopback server and drives the public `build_tts_client`
//! API. `SpeechError`/`SpeechSynthesizer` are not publicly re-exported, so errors
//! are asserted through their `Display` strings. No external network.

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anima_speech::{build_tts_client, SynthesizeOptions, TtsProviderConfig};
use futures_util::StreamExt as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// One HTTP/1.1 request captured by the loopback server.
#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl CapturedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn body_json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|err| {
            panic!(
                "captured request body is not valid JSON ({err}): {:?}",
                self.body_text()
            )
        })
    }
}

/// Scripted reaction for the next incoming request.
enum Script {
    /// Send a complete response and close the connection.
    Reply {
        status: u16,
        content_type: String,
        body: Vec<u8>,
    },
    /// Record the request, then drop the TCP stream without replying.
    Drop,
}

/// Real loopback HTTP/1.1 server bound to `127.0.0.1:0`.
struct LoopbackServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    _task: JoinHandle<()>,
    _shutdown: Option<oneshot::Sender<()>>,
}

impl LoopbackServer {
    async fn start(scripts: Vec<Script>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback server to 127.0.0.1:0");
        let addr = listener
            .local_addr()
            .expect("read loopback server local_addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let queue: VecDeque<Script> = scripts.into_iter().collect();
        let queue = Arc::new(Mutex::new(queue));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let req_store = Arc::clone(&requests);
        let script_queue = Arc::clone(&queue);
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => match accepted {
                        Ok((stream, _peer)) => {
                            let req_store = Arc::clone(&req_store);
                            let script_queue = Arc::clone(&script_queue);
                            tokio::spawn(async move {
                                handle_connection(stream, req_store, script_queue).await;
                            });
                        }
                        Err(_) => break,
                    },
                }
            }
        });

        Self {
            addr,
            requests,
            _task: task,
            _shutdown: Some(shutdown_tx),
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.requests
            .lock()
            .expect("loopback server requests mutex poisoned")
            .clone()
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        if let Some(tx) = self._shutdown.take() {
            let _ = tx.send(());
        }
        self._task.abort();
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    scripts: Arc<Mutex<VecDeque<Script>>>,
) {
    let Ok(Some(req)) = read_http_request(&mut stream).await else {
        return;
    };

    requests
        .lock()
        .expect("loopback server requests mutex poisoned")
        .push(req);

    let script = scripts
        .lock()
        .expect("loopback server scripts mutex poisoned")
        .pop_front()
        .unwrap_or(Script::Reply {
            status: 500,
            content_type: "text/plain".into(),
            body: b"loopback: response queue exhausted".to_vec(),
        });

    match script {
        Script::Reply {
            status,
            content_type,
            body,
        } => {
            let head = format!(
                "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reason_phrase(status),
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.shutdown().await;
        }
        Script::Drop => {
            let _ = stream.shutdown().await;
        }
    }
}

async fn read_http_request(stream: &mut TcpStream) -> std::io::Result<Option<CapturedRequest>> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];

    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let head_bytes = &buf[..header_end];
    let body_start = header_end + 4;
    let head_str = String::from_utf8_lossy(head_bytes);
    let mut lines = head_str.split("\r\n");

    let request_line = match lines.next() {
        Some(line) if !line.is_empty() => line,
        _ => return Ok(None),
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let mut body = Vec::new();
    if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        body.extend_from_slice(&buf[body_start..]);
        while body.len() < len {
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n]);
        }
        body.truncate(len);
    }

    Ok(Some(CapturedRequest {
        method,
        path,
        headers,
        body,
    }))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

fn voicevox_cfg(base_url: &str) -> TtsProviderConfig {
    TtsProviderConfig {
        id: "voicevox".to_owned(),
        base_url: Some(base_url.to_owned()),
        ..Default::default()
    }
}

/// Collect every chunk of an audio stream into one `Vec<u8>`.
async fn collect_bytes<S, Item, E>(mut stream: S) -> Vec<u8>
where
    S: futures_util::Stream<Item = Result<Item, E>> + Unpin,
    Item: std::ops::Deref<Target = [u8]>,
    E: std::fmt::Debug,
{
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.expect("audio chunk");
        out.extend_from_slice(&chunk);
    }
    out
}

/// Extract the `Display` string of an error from a `Result`, panicking on `Ok`.
fn err_msg<T, E: std::fmt::Display>(result: Result<T, E>) -> String {
    match result {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected error, got Ok"),
    }
}

/// Minimal silent WAV: RIFF/WAVE, mono 16-bit PCM, 24 kHz, zero data bytes.
const SILENT_WAV: &[u8] = &[
    0x52, 0x49, 0x46, 0x46, // RIFF
    0x24, 0x00, 0x00, 0x00, // chunk size 36
    0x57, 0x41, 0x56, 0x45, // WAVE
    0x66, 0x6d, 0x74, 0x20, // fmt
    0x10, 0x00, 0x00, 0x00, // 16
    0x01, 0x00, // PCM
    0x01, 0x00, // 1 channel
    0x40, 0x5e, 0x00, 0x00, // 24000 Hz
    0x80, 0x3e, 0x00, 0x00, // 48000 byte rate
    0x02, 0x00, // block align 2
    0x10, 0x00, // 16 bits
    0x64, 0x61, 0x74, 0x61, // data
    0x00, 0x00, 0x00, 0x00, // data size 0
];

const AUDIO_QUERY_JSON: &str = r#"{"speedScale":0.5,"pitchScale":9.0,"intonationScale":9.0,"volumeScale":9.0,"accentPhrases":[],"kana":"テスト","outputSamplingRate":24000}"#;

// ---- happy path: two-step audio_query -> synthesis ----

#[tokio::test]
async fn happy_path_two_step_audio_query_then_synthesis() {
    let server = LoopbackServer::start(vec![
        Script::Reply {
            status: 200,
            content_type: "application/json".into(),
            body: AUDIO_QUERY_JSON.as_bytes().to_vec(),
        },
        Script::Reply {
            status: 200,
            content_type: "audio/wav".into(),
            body: SILENT_WAV.to_vec(),
        },
    ])
    .await;

    let client = build_tts_client(voicevox_cfg(&server.base_url())).expect("build voicevox");
    let audio = collect_bytes(
        client
            .synthesize("テストです", "3", &SynthesizeOptions::default())
            .await
            .expect("synthesize"),
    )
    .await;
    assert_eq!(audio, SILENT_WAV);

    let reqs = server.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(
        reqs[0].path,
        "/audio_query?speaker=3&text=%E3%83%86%E3%82%B9%E3%83%88%E3%81%A7%E3%81%99"
    );
    assert_eq!(reqs[0].header("content-type"), Some("application/json"));
    assert!(reqs[0].body.is_empty(), "audio_query sends no body");
    assert_eq!(reqs[1].method, "POST");
    assert_eq!(reqs[1].path, "/synthesis?speaker=3");
    assert_eq!(reqs[1].header("content-type"), Some("application/json"));
    let sent = reqs[1].body_json();
    assert_eq!(sent["speedScale"], serde_json::json!(1.0));
    assert_eq!(sent["pitchScale"], serde_json::json!(0.0));
    assert_eq!(sent["intonationScale"], serde_json::json!(1.0));
    assert_eq!(sent["volumeScale"], serde_json::json!(1.0));
    assert_eq!(sent["kana"], serde_json::json!("テスト"));
}

// ---- query params and URL encoding ----

#[tokio::test]
async fn query_params_and_text_url_encoding() {
    let server = LoopbackServer::start(vec![
        Script::Reply {
            status: 200,
            content_type: "application/json".into(),
            body: AUDIO_QUERY_JSON.as_bytes().to_vec(),
        },
        Script::Reply {
            status: 200,
            content_type: "audio/wav".into(),
            body: SILENT_WAV.to_vec(),
        },
    ])
    .await;

    let client = build_tts_client(voicevox_cfg(&server.base_url())).expect("build voicevox");
    let _ = collect_bytes(
        client
            .synthesize("hi & bye?", "42", &SynthesizeOptions::default())
            .await
            .expect("synthesize"),
    )
    .await;

    let reqs = server.requests();
    assert_eq!(
        reqs[0].path,
        "/audio_query?speaker=42&text=hi%20%26%20bye%3F"
    );
    assert_eq!(reqs[1].path, "/synthesis?speaker=42");
}

// ---- synthesis body applies scale options and preserves server fields ----

#[tokio::test]
async fn synthesis_body_applies_options_and_preserves_fields() {
    let server = LoopbackServer::start(vec![
        Script::Reply {
            status: 200,
            content_type: "application/json".into(),
            body: AUDIO_QUERY_JSON.as_bytes().to_vec(),
        },
        Script::Reply {
            status: 200,
            content_type: "audio/wav".into(),
            body: SILENT_WAV.to_vec(),
        },
    ])
    .await;

    let client = build_tts_client(voicevox_cfg(&server.base_url())).expect("build voicevox");
    let opts = SynthesizeOptions {
        speed: Some(2.0),
        volume: Some(0.25),
        ..Default::default()
    };
    let _ = collect_bytes(
        client
            .synthesize("x", "3", &opts)
            .await
            .expect("synthesize"),
    )
    .await;

    let reqs = server.requests();
    let sent = reqs[1].body_json();
    assert_eq!(sent["speedScale"], serde_json::json!(2.0), "option wins");
    assert_eq!(sent["volumeScale"], serde_json::json!(0.25), "option wins");
    assert_eq!(
        sent["pitchScale"],
        serde_json::json!(0.0),
        "provider default"
    );
    assert_eq!(
        sent["intonationScale"],
        serde_json::json!(1.0),
        "provider default"
    );
    assert_eq!(
        sent["kana"],
        serde_json::json!("テスト"),
        "non-scale field preserved"
    );
}

// ---- HTTP 400 on audio_query ----

#[tokio::test]
async fn http_400_on_audio_query_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 400,
        content_type: "text/plain".into(),
        body: b"bad speaker".to_vec(),
    }])
    .await;

    let client = build_tts_client(voicevox_cfg(&server.base_url())).expect("build voicevox");
    let msg = err_msg(
        client
            .synthesize("hello", "3", &SynthesizeOptions::default())
            .await,
    );
    assert!(msg.contains("provider error"), "{msg}");
    assert!(msg.contains("400"), "{msg}");
    assert!(msg.contains("audio_query"), "{msg}");
    assert!(msg.contains("VOICEVOX"), "{msg}");
    assert_eq!(server.requests().len(), 1, "400 must not reach synthesis");
}

// ---- HTTP 500 on synthesis ----

#[tokio::test]
async fn http_500_on_synthesis_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![
        Script::Reply {
            status: 200,
            content_type: "application/json".into(),
            body: AUDIO_QUERY_JSON.as_bytes().to_vec(),
        },
        Script::Reply {
            status: 500,
            content_type: "text/plain".into(),
            body: b"synth exploded".to_vec(),
        },
    ])
    .await;

    let client = build_tts_client(voicevox_cfg(&server.base_url())).expect("build voicevox");
    let msg = err_msg(
        client
            .synthesize("hello", "3", &SynthesizeOptions::default())
            .await,
    );
    assert!(msg.contains("provider error"), "{msg}");
    assert!(msg.contains("500"), "{msg}");
    assert!(msg.contains("synthesis"), "{msg}");
    let reqs = server.requests();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[1].path.starts_with("/synthesis?speaker=3"));
}

// ---- invalid JSON on audio_query ----

#[tokio::test]
async fn invalid_json_on_audio_query_maps_to_provider_error() {
    let server = LoopbackServer::start(vec![Script::Reply {
        status: 200,
        content_type: "application/json".into(),
        body: b"not json at all".to_vec(),
    }])
    .await;

    let client = build_tts_client(voicevox_cfg(&server.base_url())).expect("build voicevox");
    let msg = err_msg(
        client
            .synthesize("hello", "3", &SynthesizeOptions::default())
            .await,
    );
    assert!(msg.contains("/audio_query"), "{msg}");
    assert!(msg.contains("not JSON"), "{msg}");
    assert_eq!(server.requests().len(), 1);
}

// ---- empty text rejected before any network ----

#[tokio::test]
async fn empty_text_rejected_before_network() {
    let server = LoopbackServer::start(Vec::<Script>::new()).await;
    let client = build_tts_client(voicevox_cfg(&server.base_url())).expect("build voicevox");

    for text in ["", "   ", "\n\t"] {
        let msg = err_msg(
            client
                .synthesize(text, "3", &SynthesizeOptions::default())
                .await,
        );
        assert!(msg.contains("invalid config"), "{msg}");
        assert!(msg.contains("empty text"), "{msg}");
    }
    assert!(server.requests().is_empty());
}

// ---- missing voice rejected before any network ----

#[tokio::test]
async fn missing_voice_rejected_before_network() {
    let server = LoopbackServer::start(Vec::<Script>::new()).await;
    let client = build_tts_client(voicevox_cfg(&server.base_url())).expect("build voicevox");

    let msg = err_msg(
        client
            .synthesize("hello", "", &SynthesizeOptions::default())
            .await,
    );
    assert!(msg.contains("invalid config"), "{msg}");
    assert!(msg.contains("requires a style id"), "{msg}");
    assert!(msg.contains("VOICEVOX"), "{msg}");
    assert!(server.requests().is_empty());
}

// ---- connection drop on audio_query is a transport error ----

#[tokio::test]
async fn connection_drop_on_audio_query_is_transport_error() {
    let server = LoopbackServer::start(vec![Script::Drop]).await;
    let client = build_tts_client(voicevox_cfg(&server.base_url())).expect("build voicevox");

    let msg = err_msg(
        client
            .synthesize("hello", "3", &SynthesizeOptions::default())
            .await,
    );
    assert!(msg.contains("transport error"), "{msg}");
    assert_eq!(server.requests().len(), 1);
}

// ---- WAV/PCM response bytes delivered end to end ----

#[tokio::test]
async fn wav_bytes_delivered_end_to_end() {
    let server = LoopbackServer::start(vec![
        Script::Reply {
            status: 200,
            content_type: "application/json".into(),
            body: AUDIO_QUERY_JSON.as_bytes().to_vec(),
        },
        Script::Reply {
            status: 200,
            content_type: "audio/wav".into(),
            body: SILENT_WAV.to_vec(),
        },
    ])
    .await;

    let client = build_tts_client(voicevox_cfg(&server.base_url())).expect("build voicevox");
    let audio = collect_bytes(
        client
            .synthesize("pcm check", "3", &SynthesizeOptions::default())
            .await
            .expect("synthesize"),
    )
    .await;
    assert_eq!(audio.len(), 44);
    assert_eq!(&audio[0..4], b"RIFF");
    assert_eq!(&audio[8..12], b"WAVE");
    assert_eq!(&audio[40..44], b"\x00\x00\x00\x00");
    assert_eq!(server.requests().len(), 2);
}
