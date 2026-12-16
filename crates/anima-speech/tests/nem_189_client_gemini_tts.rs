// SPDX-License-Identifier: MIT
//! Deterministic edge-case integration tests for `GeminiTtsClient` via public exports
//! of `anima_speech`.
//!
//! Uses only the public API surface (`build_tts_client`, `SynthesizeOptions`,
//! `TtsProviderConfig`, `TTS_PROVIDER_DEFS`). No external network — every request
//! is served by a local loopback mock HTTP server bound to `127.0.0.1:0`.
//!
//! `SpeechError` and `SpeechSynthesizer` are module-private, so errors are asserted
//! through their `Display` representation (`to_string`), and client values are
//! handled via type inference (no explicit `dyn SpeechSynthesizer` annotations).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anima_speech::{build_tts_client, SynthesizeOptions, TtsProviderConfig};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use futures_util::StreamExt as _;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

// ---------------------------------------------------------------------------
// Local loopback mock HTTP server (raw tokio TCP, deterministic, no external net)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct CapturedRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct ScriptedResponse {
    status: u16,
    content_type: String,
    body: Vec<u8>,
}

struct MockServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    _task: tokio::task::JoinHandle<()>,
}

impl MockServer {
    async fn start(responses: Vec<ScriptedResponse>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server to 127.0.0.1:0");
        let addr = listener.local_addr().expect("read mock server addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let responses = Arc::new(Mutex::new(responses));

        let req_store = Arc::clone(&requests);
        let resp_queue = Arc::clone(&responses);
        let task = tokio::spawn(async move {
            loop {
                let (stream, _peer) = match listener.accept().await {
                    Ok(s) => s,
                    Err(_) => break,
                };
                let req_store = Arc::clone(&req_store);
                let resp_queue = Arc::clone(&resp_queue);
                tokio::spawn(async move {
                    handle_connection(stream, req_store, resp_queue).await;
                });
            }
        });

        Self {
            addr,
            requests,
            _task: task,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.requests.lock().expect("mock requests mutex").clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self._task.abort();
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    responses: Arc<Mutex<Vec<ScriptedResponse>>>,
) {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];

    // Read until the end of the HTTP headers.
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        match stream.read(&mut chunk).await {
            Ok(0) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return,
        }
    };

    let head_str = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head_str.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let body_start = header_end + 4;
    let mut body = buf[body_start..].to_vec();
    if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        while body.len() < len {
            match stream.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => body.extend_from_slice(&chunk[..n]),
                Err(_) => break,
            }
        }
        body.truncate(len);
    }

    requests
        .lock()
        .expect("mock requests mutex")
        .push(CapturedRequest { method, path, headers, body });

    let next = responses
        .lock()
        .expect("mock responses mutex")
        .remove(0);

    let reason = match next.status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    };
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        next.status,
        reason,
        next.content_type,
        next.body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    if !next.body.is_empty() {
        let _ = stream.write_all(&next.body).await;
    }
    let _ = stream.shutdown().await;
}

fn audio_payload(pcm: &[u8]) -> String {
    let b64 = B64.encode(pcm);
    json!({
        "candidates": [{
            "content": { "parts": [{ "inlineData": { "mimeType": "audio/l16;rate=24000", "data": b64 } }] }
        }]
    })
    .to_string()
}

fn voice_name(body: &serde_json::Value) -> &str {
    body["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"]
        .as_str()
        .expect("voiceName")
}

// ---------------------------------------------------------------------------
// Macro helpers (client types are module-private; use type inference)
// ---------------------------------------------------------------------------

/// Build a Gemini client backed by the given mock base URL.
macro_rules! gemini_client {
    ($base_url:expr) => {{
        let cfg = TtsProviderConfig {
            id: "google-gemini-audio-speech".to_owned(),
            api_key: Some("test-key".to_owned()),
            base_url: Some($base_url.to_owned()),
            ..Default::default()
        };
        build_tts_client(cfg).expect("build gemini client")
    }};
}

/// Build a Gemini client with a configured voice.
macro_rules! gemini_client_with_voice {
    ($base_url:expr, $voice:expr) => {{
        let mut cfg = TtsProviderConfig {
            id: "google-gemini-audio-speech".to_owned(),
            api_key: Some("test-key".to_owned()),
            base_url: Some($base_url.to_owned()),
            ..Default::default()
        };
        cfg.voice = Some($voice.to_owned());
        build_tts_client(cfg).expect("build gemini client with voice")
    }};
}

/// Build a Gemini client with extra config.
macro_rules! gemini_client_with_extra {
    ($base_url:expr, $extra:expr) => {{
        let mut cfg = TtsProviderConfig {
            id: "google-gemini-audio-speech".to_owned(),
            api_key: Some("test-key".to_owned()),
            base_url: Some($base_url.to_owned()),
            extra: serde_json::Map::new(),
            ..Default::default()
        };
        cfg.extra = $extra;
        build_tts_client(cfg).expect("build gemini client with extra")
    }};
}

/// Synthesize and collect all bytes from the stream.
macro_rules! collect_wav {
    ($client:expr, $text:expr, $voice:expr, $opts:expr) => {{
        let mut stream = $client.synthesize($text, $voice, $opts).await.expect("synthesize");
        let mut out = Vec::new();
        while let Some(chunk) = stream.next().await {
            out.extend_from_slice(&chunk.expect("stream chunk"));
        }
        out
    }};
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn build_without_api_key_is_invalid_config_before_any_request() {
    let server = MockServer::start(vec![ScriptedResponse {
        status: 200,
        content_type: "application/json".into(),
        body: audio_payload(&[]).into_bytes(),
    }])
    .await;
    let mut cfg = TtsProviderConfig {
        id: "google-gemini-audio-speech".to_owned(),
        api_key: None,
        base_url: Some(server.base_url()),
        ..Default::default()
    };
    let msg = build_tts_client(cfg.clone()).err().expect("expected error").to_string();
    assert!(
        msg.contains("API key required for speech provider google-gemini-audio-speech"),
        "{msg}"
    );
    assert!(server.requests().is_empty());

    for key in [Some(String::new()), Some("   ".to_owned())] {
        cfg.api_key = key;
        let msg = build_tts_client(cfg.clone()).err().expect("expected error").to_string();
        assert!(msg.contains("API key required"), "{msg}");
    }
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn id_returns_the_configured_id() {
    let server = MockServer::start(vec![ScriptedResponse {
        status: 200,
        content_type: "application/json".into(),
        body: audio_payload(&[]).into_bytes(),
    }])
    .await;
    let client = gemini_client!(server.base_url());
    assert_eq!(client.id(), "google-gemini-audio-speech");
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn empty_text_is_invalid_config_and_sends_no_request() {
    let server = MockServer::start(vec![ScriptedResponse {
        status: 200,
        content_type: "application/json".into(),
        body: audio_payload(&[1, 0]).into_bytes(),
    }])
    .await;
    let client = gemini_client!(server.base_url());
    for text in ["", "   ", "\n\t "] {
        let err = client
            .synthesize(text, "Kore", &SynthesizeOptions::default())
            .await
            .err().expect("expected error");
        let msg = err.to_string();
        assert!(
            msg.contains("missing input text for Gemini TTS"),
            "{msg}"
        );
    }
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn happy_path_posts_expected_request_and_wraps_pcm_as_wav() {
    let pcm = [1u8, 0, 2, 0, 255, 127];
    let server = MockServer::start(vec![ScriptedResponse {
        status: 200,
        content_type: "application/json".into(),
        body: audio_payload(&pcm).into_bytes(),
    }])
    .await;
    let client = gemini_client!(&format!("{}/v1beta", server.base_url()));
    let wav = collect_wav!(
        &client,
        "Hello world",
        "Puck",
        &SynthesizeOptions::default()
    );

    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].method, "POST");
    assert_eq!(
        reqs[0].path,
        "/v1beta/models/gemini-2.5-flash-preview-tts:generateContent"
    );
    assert_eq!(
        reqs[0].headers.get("x-goog-api-key"),
        Some(&"test-key".to_string())
    );
    assert!(
        reqs[0]
            .headers
            .get("content-type")
            .is_some_and(|v| v.contains("application/json")),
        "{:?}",
        reqs[0].headers.get("content-type")
    );
    assert!(!reqs[0].headers.contains_key("authorization"));

    let body = serde_json::from_slice::<serde_json::Value>(&reqs[0].body).expect("json body");
    assert_eq!(body["contents"][0]["parts"][0]["text"], "Hello world");
    assert_eq!(
        body["generationConfig"]["responseModalities"],
        serde_json::json!(["AUDIO"])
    );
    assert_eq!(voice_name(&body), "Puck");
    assert!(body["generationConfig"].get("temperature").is_none());

    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(wav.len(), 44 + pcm.len());
    assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 24_000);
    assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
    assert_eq!(&wav[44..], &pcm);
}

#[tokio::test]
async fn voice_resolution_param_blank_client_blank_defaults_to_kore() {
    let server = MockServer::start(vec![ScriptedResponse {
        status: 200,
        content_type: "application/json".into(),
        body: audio_payload(&[0, 0]).into_bytes(),
    }])
    .await;
    let client = gemini_client!(server.base_url());
    let _ = collect_wav!(&client, "hi", "  ", &SynthesizeOptions::default());
    assert_eq!(voice_name(&server.requests()[0].body_json()), "Kore");
}

#[tokio::test]
async fn voice_resolution_client_voice_trimmed_when_param_blank() {
    let server = MockServer::start(vec![ScriptedResponse {
        status: 200,
        content_type: "application/json".into(),
        body: audio_payload(&[0, 0]).into_bytes(),
    }])
    .await;
    let client = gemini_client_with_voice!(server.base_url(), "  Zephyr  ");
    let _ = collect_wav!(&client, "hi", "", &SynthesizeOptions::default());
    assert_eq!(voice_name(&server.requests()[0].body_json()), "Zephyr");
}

#[tokio::test]
async fn explicit_param_voice_trimmed_and_beats_client_voice() {
    let server = MockServer::start(vec![ScriptedResponse {
        status: 200,
        content_type: "application/json".into(),
        body: audio_payload(&[0, 0]).into_bytes(),
    }])
    .await;
    let client = gemini_client_with_voice!(server.base_url(), "Zephyr");
    let _ = collect_wav!(&client, "hi", "  Aoede ", &SynthesizeOptions::default());
    assert_eq!(voice_name(&server.requests()[0].body_json()), "Aoede");
}

#[tokio::test]
async fn options_model_override_trimmed_blank_falls_back() {
    let server = MockServer::start(vec![
        ScriptedResponse {
            status: 200,
            content_type: "application/json".into(),
            body: audio_payload(&[0, 0]).into_bytes(),
        },
        ScriptedResponse {
            status: 200,
            content_type: "application/json".into(),
            body: audio_payload(&[0, 0]).into_bytes(),
        },
        ScriptedResponse {
            status: 200,
            content_type: "application/json".into(),
            body: audio_payload(&[0, 0]).into_bytes(),
        },
    ])
    .await;
    let client = gemini_client!(server.base_url());

    let opts = SynthesizeOptions {
        model: Some("  custom-model ".into()),
        ..Default::default()
    };
    let _ = collect_wav!(&client, "hi", "Kore", &opts);
    let opts_blank = SynthesizeOptions {
        model: Some("   ".into()),
        ..Default::default()
    };
    let _ = collect_wav!(&client, "hi", "Kore", &opts_blank);
    let _ = collect_wav!(&client, "hi", "Kore", &SynthesizeOptions::default());

    let reqs = server.requests();
    assert_eq!(reqs.len(), 3);
    assert_eq!(reqs[0].path, "/models/custom-model:generateContent");
    assert_eq!(
        reqs[1].path,
        "/models/gemini-2.5-flash-preview-tts:generateContent"
    );
    assert_eq!(reqs[2].path, reqs[1].path);
}

#[tokio::test]
async fn temperature_client_extra_then_options_override_non_numeric_omitted() {
    let server = MockServer::start(vec![
        ScriptedResponse {
            status: 200,
            content_type: "application/json".into(),
            body: audio_payload(&[0, 0]).into_bytes(),
        },
        ScriptedResponse {
            status: 200,
            content_type: "application/json".into(),
            body: audio_payload(&[0, 0]).into_bytes(),
        },
        ScriptedResponse {
            status: 200,
            content_type: "application/json".into(),
            body: audio_payload(&[0, 0]).into_bytes(),
        },
    ])
    .await;

    // client extra temperature
    let mut extra = serde_json::Map::new();
    extra.insert("temperature".into(), json!(0.7));
    let client = gemini_client_with_extra!(server.base_url(), extra);
    let _ = collect_wav!(&client, "hi", "Kore", &SynthesizeOptions::default());
    let temp = server.requests()[0]
        .body_json()
        .get("generationConfig")
        .and_then(|g| g.get("temperature"))
        .cloned()
        .expect("temperature present");
    assert_eq!(
        serde_json::from_value::<f64>(temp).expect("temperature is number"),
        0.7
    );

    // options temperature overrides client extra
    let mut extra = serde_json::Map::new();
    extra.insert("temperature".into(), json!(0.7));
    let client = gemini_client_with_extra!(server.base_url(), extra);
    let mut opts = SynthesizeOptions::default();
    opts.extra.insert("temperature".into(), json!(1.25));
    let _ = collect_wav!(&client, "hi", "Kore", &opts);
    let temp = server.requests()[1]
        .body_json()
        .get("generationConfig")
        .and_then(|g| g.get("temperature"))
        .cloned()
        .expect("temperature present");
    assert_eq!(
        serde_json::from_value::<f64>(temp).expect("temperature is number"),
        1.25
    );

    // non-numeric temperatures are omitted
    let mut extra = serde_json::Map::new();
    extra.insert("temperature".into(), json!("warm"));
    let client = gemini_client_with_extra!(server.base_url(), extra);
    let mut opts = SynthesizeOptions::default();
    opts.extra.insert("temperature".into(), json!(true));
    let _ = collect_wav!(&client, "hi", "Kore", &opts);
    let body = server.requests()[2].body_json();
    assert!(body["generationConfig"].get("temperature").is_none());
}

#[tokio::test]
async fn text_is_sent_verbatim_untrimmed() {
    let server = MockServer::start(vec![ScriptedResponse {
        status: 200,
        content_type: "application/json".into(),
        body: audio_payload(&[0, 0]).into_bytes(),
    }])
    .await;
    let client = gemini_client!(server.base_url());
    let _ = collect_wav!(&client, "  spaced text  ", "Kore", &SynthesizeOptions::default());
    let body = server.requests()[0].body_json();
    assert_eq!(body["contents"][0]["parts"][0]["text"], "  spaced text  ");
}

#[tokio::test]
async fn snake_case_inline_data_and_later_part_are_found() {
    let pcm = [9u8, 0];
    let b64 = B64.encode(pcm);
    let payload = json!({
        "candidates": [{ "content": { "parts": [
            { "text": "not audio" },
            { "inline_data": { "data": b64 } }
        ] } }]
    })
    .to_string();
    let server = MockServer::start(vec![ScriptedResponse {
        status: 200,
        content_type: "application/json".into(),
        body: payload.into_bytes(),
    }])
    .await;
    let client = gemini_client!(server.base_url());
    let wav = collect_wav!(&client, "hi", "Kore", &SynthesizeOptions::default());
    assert_eq!(&wav[44..], &pcm);
}

#[tokio::test]
async fn missing_inline_data_is_provider_error() {
    let payloads = [
        json!({}).to_string(),
        json!({ "candidates": [] }).to_string(),
        json!({ "candidates": [{ "content": { "parts": [{ "text": "x" }] } }] }).to_string(),
        json!({ "candidates": [{ "content": { "parts": [{ "inlineData": { "mimeType": "audio/x" } }] } }] }).to_string(),
        json!({ "candidates": [{ "content": { "parts": [{ "inlineData": { "data": 42 } }] } }] }).to_string(),
    ];
    for payload in payloads {
        let server = MockServer::start(vec![ScriptedResponse {
            status: 200,
            content_type: "application/json".into(),
            body: payload.into_bytes(),
        }])
        .await;
        let client = gemini_client!(server.base_url());
        let err = client
            .synthesize("hi", "Kore", &SynthesizeOptions::default())
            .await
            .err().expect("expected error");
        let msg = err.to_string();
        assert!(
            msg.contains("missing candidates[0].content.parts[].inlineData.data")
                && msg.contains("google-gemini-audio-speech"),
            "{msg}"
        );
        assert_eq!(server.requests().len(), 1);
    }
}

#[tokio::test]
async fn invalid_base64_is_provider_error() {
    let payload = json!({
        "candidates": [{ "content": { "parts": [{ "inlineData": { "data": "!!!not-base64!!!" } }] } }]
    })
    .to_string();
    let server = MockServer::start(vec![ScriptedResponse {
        status: 200,
        content_type: "application/json".into(),
        body: payload.into_bytes(),
    }])
    .await;
    let client = gemini_client!(server.base_url());
    let err = client
        .synthesize("hi", "Kore", &SynthesizeOptions::default())
        .await
        .err().expect("expected error");
    let msg = err.to_string();
    assert!(msg.contains("not valid base64"), "{msg}");
}

#[tokio::test]
async fn non_json_success_body_is_provider_error() {
    let server = MockServer::start(vec![ScriptedResponse {
        status: 200,
        content_type: "text/plain".into(),
        body: b"<html>oops</html>".to_vec(),
    }])
    .await;
    let client = gemini_client!(server.base_url());
    let err = client
        .synthesize("hi", "Kore", &SynthesizeOptions::default())
        .await
        .err().expect("expected error");
    let msg = err.to_string();
    assert!(msg.contains("non-JSON") && msg.contains("google-gemini-audio-speech"), "{msg}");
}

#[tokio::test]
async fn http_error_status_includes_status_body_and_id() {
    for (status, body_text) in [
        (404u16, "model not found"),
        (500, "internal boom"),
        (429, "quota"),
    ] {
        let server = MockServer::start(vec![ScriptedResponse {
            status,
            content_type: "text/plain".into(),
            body: body_text.as_bytes().to_vec(),
        }])
        .await;
        let client = gemini_client!(server.base_url());
        let err = client
            .synthesize("hi", "Kore", &SynthesizeOptions::default())
            .await
            .err().expect("expected error");
        let msg = err.to_string();
        assert!(
            msg.contains("google-gemini-audio-speech")
                && msg.contains(&status.to_string())
                && msg.contains(body_text)
                && msg.contains("generateContent"),
            "{msg}"
        );
        assert_eq!(server.requests().len(), 1);
    }
}

#[tokio::test]
async fn dropped_connection_is_transport_error() {
    // Bind a listener then immediately close it without ever accepting, so the
    // client's connect is refused → transport error (deterministic, no hang).
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind drop-connection mock");
    let addr = listener.local_addr().expect("addr");
    drop(listener);
    let client = gemini_client!(&format!("http://{addr}"));
    let err = client
        .synthesize("hi", "Kore", &SynthesizeOptions::default())
        .await
        .err().expect("expected error");
    assert!(err.to_string().contains("transport error"), "{err}");
}

// ---------------------------------------------------------------------------
// Test helper extensions on CapturedRequest
// ---------------------------------------------------------------------------

impl CapturedRequest {
    fn body_json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|err| {
                panic!(
                    "captured request body is not valid JSON ({err}): {:?}",
                    String::from_utf8_lossy(&self.body)
                )
            })
    }
}
