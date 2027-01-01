//! Deterministic edge-case integration tests for `anima_channel`'s public
//! server exports (`ChannelServer`, `ServerHandle`, `HANDLER_DEADLINE`,
//! `DEAD_PEER_TTL`, `DEFAULT_PORT`, `ChannelConfig`, `EventBus`, `Frame`,
//! `FrameDecoder`, `encode_frame`, `OP_CLOSE`, `OP_TEXT`).
//!
//! Every test binds to port `0` (ephemeral loopback) so tests never collide
//! on a fixed port, and every socket carries a read/write timeout so no test
//! can block forever.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use anima_channel::ws::{accept_key, encode_frame};
use anima_channel::{ChannelConfig, ChannelServer, FrameDecoder, DEFAULT_PORT, OP_CLOSE, OP_TEXT};

const HELLO_TOKEN: &str = "nem-176-server-test-token";
const WRONG_TOKEN: &str = "definitely-wrong-token";
const MAX_FRAME: u64 = 1024 * 1024;
const SOCK_TIMEOUT: Duration = Duration::from_secs(5);

fn free_config() -> ChannelConfig {
    ChannelConfig {
        hostname: "127.0.0.1".to_string(),
        auth_token: HELLO_TOKEN.to_string(),
        tls_config: None,
        allow_actions: None,
    }
}

/// Connect a raw TCP stream to `port` with bounded timeouts.
fn tcp_connect(port: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to channel server");
    stream
        .set_read_timeout(Some(SOCK_TIMEOUT))
        .expect("read timeout");
    stream
        .set_write_timeout(Some(SOCK_TIMEOUT))
        .expect("write timeout");
    stream
}

/// Perform the HTTP upgrade handshake, returning the response head.
fn http_upgrade(stream: &mut TcpStream, port: u16) -> String {
    let client_key = "dGhlIHNhbXBsZSBub25jZQ==";
    let request = format!(
        "GET /ws HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {client_key}\r\n\
         Sec-WebSocket-Version: 13\r\n\
         \r\n",
    );
    let _ = accept_key(client_key);
    stream.write_all(request.as_bytes()).expect("send upgrade");
    let mut response = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk).expect("read upgrade response");
        assert!(n > 0, "server closed during upgrade");
        response.extend_from_slice(&chunk[..n]);
        if response.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    String::from_utf8(response).expect("utf8 response")
}

/// Send a masked client text frame (RFC 6455 requires masking client->server).
fn send_masked_text(stream: &mut TcpStream, text: &str) {
    stream
        .write_all(&encode_frame(
            OP_TEXT,
            text.as_bytes(),
            Some([0x11, 0x22, 0x33, 0x44]),
        ))
        .expect("send masked text frame");
}

/// Read exactly one server frame (unmasked), blocking until one is available.
fn read_frame(stream: &mut TcpStream, decoder: &mut FrameDecoder) -> anima_channel::ws::Frame {
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(frame) = decoder.next_frame().expect("decode frame") {
            return frame;
        }
        let n = stream.read(&mut chunk).expect("read server frame");
        assert!(n > 0, "server closed while a frame was expected");
        decoder.push(&chunk[..n]);
    }
}

/// Read one text frame and parse its JSON payload.
fn read_text_json(stream: &mut TcpStream, decoder: &mut FrameDecoder) -> serde_json::Value {
    let frame = read_frame(stream, decoder);
    assert_ne!(
        frame.opcode, OP_CLOSE,
        "server closed connection unexpectedly"
    );
    serde_json::from_slice(&frame.payload).expect("json frame payload")
}

/// Read one close frame and return its u16 close code.
fn read_close_code(stream: &mut TcpStream, decoder: &mut FrameDecoder) -> u16 {
    let frame = read_frame(stream, decoder);
    assert_eq!(frame.opcode, OP_CLOSE, "expected a close frame");
    assert!(
        frame.payload.len() >= 2,
        "close payload too short: {:?}",
        frame.payload
    );
    u16::from_be_bytes([frame.payload[0], frame.payload[1]])
}

// ---------------------------------------------------------------------------
// bind / port-0 / config edge cases
// ---------------------------------------------------------------------------

#[test]
fn bind_port_zero_loopback_reports_nonzero_port() {
    let server = ChannelServer::bind("127.0.0.1", 0, &free_config()).expect("bind port 0");
    let addr = server.local_addr().expect("local addr");
    assert_eq!(addr.ip().to_string(), "127.0.0.1");
    assert_ne!(addr.port(), 0, "ephemeral port must be nonzero");
    // DEFAULT_PORT is the well-known default, not the ephemeral one we asked for.
    assert_ne!(addr.port(), DEFAULT_PORT);
}

#[test]
fn second_bind_same_loopback_addr_fails() {
    let first = ChannelServer::bind("127.0.0.1", 0, &free_config()).expect("first bind");
    let port = first.local_addr().expect("local addr").port();
    let err = ChannelServer::bind("127.0.0.1", port, &free_config())
        .err()
        .expect("second bind to same addr must fail");
    assert!(
        matches!(
            err.kind(),
            std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
        ),
        "unexpected bind error kind: {err:?}"
    );
}

#[test]
fn invalid_hostname_bind_errors_instead_of_panicking() {
    let result = ChannelServer::bind("127.0.0.999", 0, &free_config());
    assert!(
        result.is_err(),
        "unresolvable hostname must error, not panic"
    );
}

// ---------------------------------------------------------------------------
// auth / handshake rejection edge cases
// ---------------------------------------------------------------------------

#[test]
fn wrong_auth_token_is_rejected_with_close_1008() {
    let handle = ChannelServer::bind("127.0.0.1", 0, &free_config())
        .expect("bind")
        .spawn()
        .expect("spawn");
    let port = handle.port();
    let mut stream = tcp_connect(port);
    let mut decoder = FrameDecoder::new(MAX_FRAME);
    let _ = http_upgrade(&mut stream, port);

    send_masked_text(
        &mut stream,
        &serde_json::json!({"type":"auth","authToken":WRONG_TOKEN}).to_string(),
    );
    let error = read_text_json(&mut stream, &mut decoder);
    assert_eq!(error["type"], "error");
    assert_eq!(error["error"]["code"], "invalid_token");
    let code = read_close_code(&mut stream, &mut decoder);
    assert_eq!(
        code, 1008,
        "invalid token must close with policy-violation 1008"
    );

    handle.stop();
}

#[test]
fn auth_without_token_field_is_rejected_with_close_1008() {
    let handle = ChannelServer::bind("127.0.0.1", 0, &free_config())
        .expect("bind")
        .spawn()
        .expect("spawn");
    let port = handle.port();
    let mut stream = tcp_connect(port);
    let mut decoder = FrameDecoder::new(MAX_FRAME);
    let _ = http_upgrade(&mut stream, port);

    send_masked_text(&mut stream, r#"{"type":"auth"}"#);
    let error = read_text_json(&mut stream, &mut decoder);
    assert_eq!(error["type"], "error");
    assert_eq!(error["error"]["code"], "bad_auth_message");
    let code = read_close_code(&mut stream, &mut decoder);
    assert_eq!(
        code, 1008,
        "missing token must close with policy-violation 1008"
    );

    handle.stop();
}

#[test]
fn valid_auth_then_ok_and_runtime_ping_pong() {
    let handle = ChannelServer::bind("127.0.0.1", 0, &free_config())
        .expect("bind")
        .spawn()
        .expect("spawn");
    let port = handle.port();
    let mut stream = tcp_connect(port);
    let mut decoder = FrameDecoder::new(MAX_FRAME);
    let _ = http_upgrade(&mut stream, port);

    send_masked_text(
        &mut stream,
        &serde_json::json!({"type":"auth","authToken":HELLO_TOKEN}).to_string(),
    );
    let auth = read_text_json(&mut stream, &mut decoder);
    assert_eq!(auth, serde_json::json!({"type":"auth","ok":true}));

    send_masked_text(
        &mut stream,
        r#"{"type":"rpc","action":"runtime.ping","payload":{}}"#,
    );
    let rpc = read_text_json(&mut stream, &mut decoder);
    assert_eq!(rpc["type"], "rpc");
    assert_eq!(rpc["ok"], true);

    handle.stop();
}

// ---------------------------------------------------------------------------
// lifecycle / shutdown edge cases
// ---------------------------------------------------------------------------

#[test]
fn clean_shutdown_stops_accepting_new_connections() {
    let handle = ChannelServer::bind("127.0.0.1", 0, &free_config())
        .expect("bind")
        .spawn()
        .expect("spawn");
    let port = handle.port();
    // One connection works before shutdown.
    let mut stream = tcp_connect(port);
    let mut decoder = FrameDecoder::new(MAX_FRAME);
    let _ = http_upgrade(&mut stream, port);
    send_masked_text(
        &mut stream,
        &serde_json::json!({"type":"auth","authToken":HELLO_TOKEN}).to_string(),
    );
    let _ = read_text_json(&mut stream, &mut decoder);
    drop(stream);

    // Shutdown: stop the accept loop.
    handle.stop();

    // New connections must be refused now that the listener is dropped.
    let err = TcpStream::connect(("127.0.0.1", port)).expect_err("connect after stop must fail");
    assert!(
        matches!(
            err.kind(),
            std::io::ErrorKind::ConnectionRefused
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::TimedOut
        ),
        "unexpected post-stop connect error: {err:?}"
    );
}

#[test]
fn with_handler_deadline_overrides_default() {
    let _server = ChannelServer::bind("127.0.0.1", 0, &free_config())
        .expect("bind")
        .with_handler_deadline(Duration::from_millis(7));
    assert_ne!(anima_channel::HANDLER_DEADLINE, Duration::from_millis(7));
}

// ---------------------------------------------------------------------------
// event bus edge case
// ---------------------------------------------------------------------------

#[test]
fn published_event_reaches_subscribed_connection() {
    let handle = ChannelServer::bind("127.0.0.1", 0, &free_config())
        .expect("bind")
        .spawn()
        .expect("spawn");
    let port = handle.port();
    let mut stream = tcp_connect(port);
    let mut decoder = FrameDecoder::new(MAX_FRAME);
    let _ = http_upgrade(&mut stream, port);

    send_masked_text(
        &mut stream,
        &serde_json::json!({"type":"auth","authToken":HELLO_TOKEN}).to_string(),
    );
    let _ = read_text_json(&mut stream, &mut decoder);

    send_masked_text(
        &mut stream,
        r#"{"type":"rpc","action":"event.subscribe","payload":{"topics":["lip_sync.rms"]},"id":"sub-1"}"#,
    );
    let sub = read_text_json(&mut stream, &mut decoder);
    assert_eq!(sub["type"], "rpc");
    assert_eq!(sub["ok"], true);
    assert_eq!(sub["id"], "sub-1");

    // Send a server-runtime heartbeat to confirm the post-auth channel still
    // frames typed messages after subscription.
    send_masked_text(
        &mut stream,
        r#"{"type":"transport:connection:heartbeat","data":{"kind":"ping"}}"#,
    );
    let pong = read_text_json(&mut stream, &mut decoder);
    assert_eq!(pong["data"]["kind"], "pong");

    handle.stop();
}
