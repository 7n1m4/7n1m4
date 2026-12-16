// SPDX-License-Identifier: MIT

//! Integration tests for Deepgram streaming and Groq/OpenAI-compatible
//! transcription clients against local 127.0.0.1:0 mock servers.
//!
//! No external network calls. The Deepgram WebSocket mock performs the
//! handshake (SHA-1 Sec-WebSocket-Accept) and framing manually; the Groq
//! mock reuses the shared raw-TCP `common` server.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::Duration;

use anima_stt::stt::{
    DeepgramStreamingClient, OpenAiTranscribeClient, SttClient, SttError, SttEvent, SttRequest,
};
use anima_stt::SAMPLE_RATE_HZ;

use common::serve_once;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

// ---------------------------------------------------------------------------
// SHA-1 (for the WebSocket Sec-WebSocket-Accept handshake)
// ---------------------------------------------------------------------------

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let mut a = h0;
        let mut b = h1;
        let mut c = h2;
        let mut d = h3;
        let mut e = h4;
        for (i, &wi) in w.iter().enumerate().take(80) {
            let (f, k) = if i < 20 {
                ((b & c) | ((!b) & d), 0x5A82_7999)
            } else if i < 40 {
                (b ^ c ^ d, 0x6ED9_EBA1)
            } else if i < 60 {
                ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC)
            } else {
                (b ^ c ^ d, 0xCA62_C1D6)
            };
            let temp = a.rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

// ---------------------------------------------------------------------------
// Standard base64 (RFC 4648) with padding
// ---------------------------------------------------------------------------

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let triple = (b0 as u32) << 16 | (b1 as u32) << 8 | b2 as u32;
        out.push(TABLE[((triple >> 18) & 63) as usize] as char);
        out.push(TABLE[((triple >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

// ---------------------------------------------------------------------------
// WebSocket frame helpers (server side). Client->server frames are masked;
// server->client frames are not masked.
// ---------------------------------------------------------------------------

fn ws_read_frame(stream: &mut TcpStream) -> std::io::Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0u8; 2];
    if stream.read_exact(&mut header).is_err() {
        return Ok(None);
    }
    let opcode = header[0] & 0x0f;
    let masked = header[1] & 0x80 != 0;
    if !masked {
        // Client frames must be masked; an unmasked client frame ends the session.
        return Ok(None);
    }
    let mut len = (header[1] & 0x7f) as usize;
    if len == 126 {
        let mut ext = [0u8; 2];
        stream.read_exact(&mut ext)?;
        len = u16::from_be_bytes(ext) as usize;
    } else if len == 127 {
        let mut ext = [0u8; 8];
        stream.read_exact(&mut ext)?;
        len = u64::from_be_bytes(ext) as usize;
    }
    let mut mask = [0u8; 4];
    stream.read_exact(&mut mask)?;
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload)?;
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i % 4];
    }
    Ok(Some((opcode, payload)))
}

fn ws_write_text(stream: &mut TcpStream, payload: &str) -> std::io::Result<()> {
    let bytes = payload.as_bytes();
    let len = bytes.len();
    let mut header = Vec::with_capacity(10);
    header.push(0x80 | 0x1); // FIN + text
    if len < 126 {
        header.push(len as u8);
    } else if len <= 65535 {
        header.push(126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    stream.write_all(&header)?;
    stream.write_all(bytes)?;
    Ok(())
}

fn ws_write_close(stream: &mut TcpStream) -> std::io::Result<()> {
    stream.write_all(&[0x88, 0x00]) // FIN + close, empty payload
}

// ---------------------------------------------------------------------------
// Deepgram-compatible WebSocket mock server (one session, one thread)
// ---------------------------------------------------------------------------

/// `on_frame` is called for each non-close client frame; returning `Some`
/// sends the given text frames back to the client.
fn serve_deepgram<F>(listener: TcpListener, mut on_frame: F) -> mpsc::Receiver<()>
where
    F: FnMut(&[u8], u8) -> Option<Vec<String>> + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("deepgram mock accept");
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));

        // --- HTTP handshake ---
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
            match stream.read(&mut chunk) {
                Ok(0) => return,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(_) => return,
            }
        }
        let req = String::from_utf8_lossy(&buf);
        let key = req
            .lines()
            .find(|l| l.to_lowercase().starts_with("sec-websocket-key:"))
            .and_then(|l| l.split_once(':'))
            .map(|(_, v)| v.trim())
            .expect("sec-websocket-key header");
        let accept = base64_encode(&sha1_digest(format!("{key}{WS_GUID}").as_bytes()));
        let response = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        let _ = stream.write_all(response.as_bytes());

        // --- frame loop ---
        loop {
            match ws_read_frame(&mut stream) {
                Ok(Some((0x8, _))) => {
                    let _ = ws_write_close(&mut stream);
                    break;
                }
                Ok(Some((opcode, payload))) => {
                    if let Some(messages) = on_frame(&payload, opcode) {
                        for msg in messages {
                            let _ = ws_write_text(&mut stream, &msg);
                        }
                    }
                }
                Ok(None) | Err(_) => break,
            }
        }
        let _ = tx.send(());
    });
    rx
}

async fn recv_event(
    events: &mut tokio::sync::broadcast::Receiver<SttEvent>,
) -> SttEvent {
    tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("timed out waiting for STT event")
        .expect("event channel closed")
}

fn stt_request() -> SttRequest {
    SttRequest {
        pcm_s16le: vec![0, 100, -100],
        sample_rate: SAMPLE_RATE_HZ,
        language: None,
        model: None,
        prompt: None,
    }
}

// ---------------------------------------------------------------------------
// Deepgram streaming tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn deepgram_interim_then_final() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let mut frame_count = 0usize;
    let _done = serve_deepgram(listener, move |_payload, _opcode| {
        frame_count += 1;
        match frame_count {
            1 => Some(vec![
                r#"{"type":"Results","channel":{"alternatives":[{"transcript":"he"}]},"is_final":false}"#
                    .to_string(),
            ]),
            2 => Some(vec![
                r#"{"type":"Results","channel":{"alternatives":[{"transcript":"hello"}]},"is_final":true}"#
                    .to_string(),
            ]),
            _ => None,
        }
    });

    let client = DeepgramStreamingClient::new(Some("dg-key".into()))
        .unwrap()
        .with_base_url(format!("ws://{addr}"));
    let mut stream = client.connect().await.expect("deepgram connect");

    stream.send_pcm(&[1, 2, 3, 4]).await.expect("send pcm 1");
    let event = recv_event(&mut stream.events).await;
    assert_eq!(
        event,
        SttEvent::Interim {
            text: "he".into()
        }
    );

    stream.send_pcm(&[5, 6, 7, 8]).await.expect("send pcm 2");
    let event = recv_event(&mut stream.events).await;
    assert_eq!(
        event,
        SttEvent::Final {
            text: "hello".into()
        }
    );

    stream.finish().await.expect("finish");
    let _ = _done.recv_timeout(Duration::from_secs(5));
}

#[tokio::test]
async fn deepgram_error_forwarded() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let _done = serve_deepgram(listener, |_payload, _opcode| {
        Some(vec![r#"{"type":"Error","message":"invalid audio"}"#.to_string()])
    });

    let client = DeepgramStreamingClient::new(Some("dg-key".into()))
        .unwrap()
        .with_base_url(format!("ws://{addr}"));
    let mut stream = client.connect().await.expect("deepgram connect");

    stream.send_pcm(&[1, 2, 3]).await.expect("send pcm");
    let event = recv_event(&mut stream.events).await;
    assert_eq!(
        event,
        SttEvent::Error {
            message: "invalid audio".into()
        }
    );

    stream.finish().await.expect("finish");
    let _ = _done.recv_timeout(Duration::from_secs(5));
}

#[tokio::test]
async fn deepgram_ignores_non_results_then_final() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let _done = serve_deepgram(listener, |_payload, _opcode| {
        Some(vec![
            r#"{"type":"Metadata","request_id":"abc"}"#.to_string(),
            r#"{"type":"KeepAlive"}"#.to_string(),
            r#"{"type":"Results","channel":{"alternatives":[{"transcript":"done"}]},"is_final":true}"#
                .to_string(),
        ])
    });

    let client = DeepgramStreamingClient::new(Some("dg-key".into()))
        .unwrap()
        .with_base_url(format!("ws://{addr}"));
    let mut stream = client.connect().await.expect("deepgram connect");

    stream.send_pcm(&[1, 2, 3]).await.expect("send pcm");
    // Metadata and KeepAlive are ignored; only the final Results is surfaced.
    let event = recv_event(&mut stream.events).await;
    assert_eq!(
        event,
        SttEvent::Final {
            text: "done".into()
        }
    );

    stream.finish().await.expect("finish");
    let _ = _done.recv_timeout(Duration::from_secs(5));
}

#[tokio::test]
async fn deepgram_connect_refused_maps_to_websocket_error() {
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap();
    drop(probe); // nothing listening -> connection refused

    let client = DeepgramStreamingClient::new(Some("key".into()))
        .unwrap()
        .with_base_url(format!("ws://{addr}"));
    let err = client.connect().await.expect_err("connect to dead port must fail");
    assert!(
        matches!(err, SttError::WebSocket(_)),
        "expected SttError::WebSocket, got {err:?}"
    );
}

#[tokio::test]
async fn deepgram_close_stream_terminal_final() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let _done = serve_deepgram(listener, |payload, _opcode| {
        let text = String::from_utf8_lossy(payload);
        if text.contains("CloseStream") {
            Some(vec![
                r#"{"type":"Results","channel":{"alternatives":[{"transcript":"goodbye"}]},"is_final":true}"#
                    .to_string(),
            ])
        } else {
            None
        }
    });

    let client = DeepgramStreamingClient::new(Some("dg-key".into()))
        .unwrap()
        .with_base_url(format!("ws://{addr}"));
    let mut stream = client.connect().await.expect("deepgram connect");

    stream.send_pcm(&[1, 2, 3]).await.expect("send pcm");
    // finish() sends CloseStream; the mock replies with a terminal final.
    stream.finish().await.expect("finish");
    let event = recv_event(&mut stream.events).await;
    assert_eq!(
        event,
        SttEvent::Final {
            text: "goodbye".into()
        }
    );

    let _ = _done.recv_timeout(Duration::from_secs(5));
}

// ---------------------------------------------------------------------------
// Groq / OpenAI-compatible whole-blob tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn groq_transcribe_success_returns_text() {
    let (base_url, captured) = serve_once(r#"{"text":"transcription from groq"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, Some("gsk-test-key".to_string()))
        .with_model("whisper-large-v3-turbo");

    let text = client
        .transcribe_pcm(stt_request())
        .await
        .expect("successful transcription must return text");
    assert_eq!(text, "transcription from groq");

    let cap = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert_eq!(cap.method, "POST");
    assert_eq!(cap.path, "/audio/transcriptions");
    assert_eq!(cap.header("authorization"), Some("Bearer gsk-test-key"));
    assert!(cap.body_contains(b"whisper-large-v3-turbo"));
}

#[tokio::test]
async fn groq_bearer_auth_and_model_forwarded() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, Some("sekrit".to_string()))
        .with_model("client-model");
    let mut req = stt_request();
    req.model = Some("request-model".to_string());
    let _ = client.transcribe_pcm(req).await.expect("transcription must succeed");

    let cap = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert_eq!(cap.header("authorization"), Some("Bearer sekrit"));
    assert!(cap.body_contains(b"name=\"model\""));
    assert!(cap.body_contains(b"request-model"));
    assert!(!cap.body_contains(b"client-model"));
    assert!(cap.body_contains(b"name=\"response_format\""));
    assert!(cap.body_contains(b"name=\"file\"; filename=\"audio.wav\""));
    assert!(cap.body_contains(b"Content-Type: audio/wav"));
}

#[tokio::test]
async fn groq_no_key_no_authorization_header() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None);
    let _ = client.transcribe_pcm(stt_request()).await.expect("keyless transcription must succeed");

    let cap = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert_eq!(cap.header("authorization"), None);
    assert!(
        !cap
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("authorization"))
    );
}

#[tokio::test]
async fn groq_http_error_maps_to_provider_error() {
    let (base_url, _captured) = common::serve_once_with(
        401,
        "Unauthorized",
        r#"{"error":"invalid API key"}"#,
    );
    let client = OpenAiTranscribeClient::new(&base_url, Some("k".to_string()));
    let err = client
        .transcribe_pcm(stt_request())
        .await
        .expect_err("401 must map to a provider error");
    match err {
        SttError::Provider { status, body } => {
            assert_eq!(status, 401);
            assert_eq!(body, r#"{"error":"invalid API key"}"#);
        }
        other => panic!("expected SttError::Provider, got {other:?}"),
    }
}

#[tokio::test]
async fn groq_multipart_contains_wav_file_part() {
    let (base_url, captured) = serve_once(r#"{"text":"ok"}"#);
    let client = OpenAiTranscribeClient::new(&base_url, None);
    let mut req = stt_request();
    req.pcm_s16le = vec![-32768, 32767];
    req.sample_rate = SAMPLE_RATE_HZ;
    let _ = client.transcribe_pcm(req).await.expect("transcription must succeed");

    let cap = captured
        .recv_timeout(Duration::from_secs(10))
        .expect("mock server must receive the request");
    assert_eq!(cap.method, "POST");
    assert_eq!(cap.path, "/audio/transcriptions");
    assert!(cap.body_contains(b"name=\"file\"; filename=\"audio.wav\""));
    assert!(cap.body_contains(b"Content-Type: audio/wav"));
    // The WAV RIFF header must be embedded in the multipart body.
    let riff_pos = cap
        .body
        .windows(4)
        .position(|w| w == b"RIFF")
        .expect("multipart body must contain a RIFF/WAV file part");
    let wav = &cap.body[riff_pos..];
    assert!(wav.len() >= 44);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), SAMPLE_RATE_HZ);
}
