// SPDX-License-Identifier: MIT

//! Integration tests for `anima_channel`'s WebSocket server with multiple
//! concurrent clients on a single loopback port.
//!
//! Every test spins a real `ChannelServer` on ephemeral loopback port `0` and
//! drives 2-3 raw-TCP WebSocket clients through the full auth handshake.
//! Covers:
//! - RPC id correlation across interleaved clients (responses never cross)
//! - Auth rejection of a bad token without disrupting other clients
//! - Event subscription broadcast fan-out to all subscribers
//! - Per-client unsubscribe and clean disconnect without disrupting others
//!
//! Not marked `#[ignore]` — fully deterministic (ephemeral port, 5 s socket
//! timeouts, no shared state between tests).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use anima_channel::ws::{encode_frame, FrameDecoder, MAX_WS_PAYLOAD_BYTES, OP_CLOSE, OP_TEXT};
use anima_channel::{
    ChannelConfig, ChannelServer, EmotionTagData, EventBus, EventPayload, EventTopic, Frame,
    GatewayEvent, LipSyncRmsData,
};
use anima_types::CueKind;

const TOKEN: &str = "int-019-multi-client-test-token";
const WRONG_TOKEN: &str = "definitely-wrong-token";
const SOCK_TIMEOUT: Duration = Duration::from_secs(5);

fn test_port() -> u16 {
    std::env::var("CHANNEL_TEST_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn start_server() -> anima_channel::ServerHandle {
    let config = ChannelConfig {
        hostname: "127.0.0.1".to_string(),
        auth_token: TOKEN.to_string(),
        tls_config: None,
        allow_actions: None,
    };
    let server =
        ChannelServer::bind("127.0.0.1", test_port(), &config).expect("bind channel server");
    server.spawn().expect("spawn channel server")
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
    let request = format!(
        "GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
    );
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
fn read_frame(stream: &mut TcpStream, decoder: &mut FrameDecoder) -> Frame {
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

/// Complete HTTP upgrade + token auth; return the connected stream and decoder.
fn connect_authenticated(port: u16) -> (TcpStream, FrameDecoder) {
    let mut stream = tcp_connect(port);
    let mut decoder = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
    let _ = http_upgrade(&mut stream, port);
    send_masked_text(
        &mut stream,
        &serde_json::json!({"type":"auth","authToken":TOKEN}).to_string(),
    );
    let auth = read_text_json(&mut stream, &mut decoder);
    assert_eq!(auth, serde_json::json!({"type":"auth","ok":true}));
    (stream, decoder)
}

/// Send an `rpc` request with the given action and id.
fn send_rpc(stream: &mut TcpStream, action: &str, id: &str) {
    send_masked_text(
        stream,
        &serde_json::json!({"type":"rpc","action":action,"payload":{},"id":id}).to_string(),
    );
}

/// Read one `rpc` reply and assert its `id` matches `expected_id`.
fn read_rpc_reply(stream: &mut TcpStream, decoder: &mut FrameDecoder, expected_id: &str) {
    let reply = read_text_json(stream, decoder);
    assert_eq!(reply["type"], "rpc");
    assert_eq!(
        reply["id"], expected_id,
        "rpc id correlation crossed clients"
    );
}

/// Subscribe the client to `lip_sync.rms` with the given request id.
fn subscribe_lip_sync(stream: &mut TcpStream, decoder: &mut FrameDecoder, id: &str) {
    send_masked_text(
        stream,
        &serde_json::json!({
            "type":"rpc",
            "action":"event.subscribe",
            "payload":{"topics":["lip_sync.rms"]},
            "id":id
        })
        .to_string(),
    );
    let reply = read_text_json(stream, decoder);
    assert_eq!(reply["type"], "rpc");
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["id"], id);
}

/// Publish a `lip_sync.rms` event through the server's event bus.
fn publish_lip_sync(bus: &EventBus, actor_id: &str) {
    bus.publish(GatewayEvent::new(
        EventTopic::LipSyncRms,
        EventPayload::LipSyncRms(LipSyncRmsData {
            actor_id: actor_id.to_string(),
            level: 0.6,
            seq: 0,
            ts_ms: 0,
        }),
    ));
}

/// Send a masked close frame (code 1000) from the client.
fn stream_write_close(stream: &mut TcpStream) {
    stream
        .write_all(&encode_frame(
            OP_CLOSE,
            &1000u16.to_be_bytes(),
            Some([1, 2, 3, 4]),
        ))
        .expect("send close frame");
}

// ---------------------------------------------------------------------------
// RPC id correlation across interleaved clients
// ---------------------------------------------------------------------------

#[test]
fn two_clients_rpc_ids_never_cross() {
    let handle = start_server();
    let port = handle.port();

    let (mut a, mut a_dec) = connect_authenticated(port);
    let (mut b, mut b_dec) = connect_authenticated(port);

    // Interleave requests across the two clients.
    send_rpc(&mut a, "runtime.ping", "a-1");
    send_rpc(&mut b, "runtime.ping", "b-1");
    send_rpc(&mut a, "runtime.ping", "a-2");
    send_rpc(&mut b, "runtime.ping", "b-2");

    // Each client receives only its own replies, in order.
    read_rpc_reply(&mut a, &mut a_dec, "a-1");
    read_rpc_reply(&mut b, &mut b_dec, "b-1");
    read_rpc_reply(&mut a, &mut a_dec, "a-2");
    read_rpc_reply(&mut b, &mut b_dec, "b-2");

    // Both connections are still usable with one more round trip each.
    send_rpc(&mut a, "runtime.ping", "a-final");
    send_rpc(&mut b, "runtime.ping", "b-final");
    read_rpc_reply(&mut a, &mut a_dec, "a-final");
    read_rpc_reply(&mut b, &mut b_dec, "b-final");

    handle.stop();
}

#[test]
fn interleaved_rpc_across_three_clients() {
    let handle = start_server();
    let port = handle.port();

    let (mut a, mut a_dec) = connect_authenticated(port);
    let (mut b, mut b_dec) = connect_authenticated(port);
    let (mut c, mut c_dec) = connect_authenticated(port);

    // Round-robin requests from all three clients.
    send_rpc(&mut a, "runtime.ping", "a1");
    send_rpc(&mut b, "runtime.ping", "b1");
    send_rpc(&mut c, "runtime.ping", "c1");
    send_rpc(&mut a, "runtime.ping", "a2");
    send_rpc(&mut b, "runtime.ping", "b2");
    send_rpc(&mut c, "runtime.ping", "c2");

    read_rpc_reply(&mut a, &mut a_dec, "a1");
    read_rpc_reply(&mut b, &mut b_dec, "b1");
    read_rpc_reply(&mut c, &mut c_dec, "c1");
    read_rpc_reply(&mut a, &mut a_dec, "a2");
    read_rpc_reply(&mut b, &mut b_dec, "b2");
    read_rpc_reply(&mut c, &mut c_dec, "c2");

    handle.stop();
}

// ---------------------------------------------------------------------------
// Auth rejection does not disrupt other clients
// ---------------------------------------------------------------------------

#[test]
fn bad_token_rejected_others_unaffected() {
    let handle = start_server();
    let port = handle.port();

    // Client A authenticates with a bad token: error frame then close 1008.
    let mut stream = tcp_connect(port);
    let mut decoder = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
    let _ = http_upgrade(&mut stream, port);
    send_masked_text(
        &mut stream,
        &serde_json::json!({"type":"auth","authToken":WRONG_TOKEN}).to_string(),
    );
    let error = read_text_json(&mut stream, &mut decoder);
    assert_eq!(error["type"], "error");
    assert_eq!(error["error"]["code"], "invalid_token");
    let code = read_close_code(&mut stream, &mut decoder);
    assert_eq!(code, 1008);

    // Client B authenticates with the good token and keeps working.
    let (mut b, mut b_dec) = connect_authenticated(port);
    send_rpc(&mut b, "runtime.ping", "b-ok");
    read_rpc_reply(&mut b, &mut b_dec, "b-ok");

    handle.stop();
}

#[test]
fn non_auth_first_message_rejected_others_unaffected() {
    let handle = start_server();
    let port = handle.port();

    // Client A sends a non-auth first message: error + close, no state leaked.
    let mut stream = tcp_connect(port);
    let mut decoder = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
    let _ = http_upgrade(&mut stream, port);
    send_masked_text(&mut stream, r#"{"type":"ping"}"#);
    let error = read_text_json(&mut stream, &mut decoder);
    assert_eq!(error["error"]["code"], "auth_required");
    let _ = read_close_code(&mut stream, &mut decoder);

    // Client B is unaffected.
    let (mut b, mut b_dec) = connect_authenticated(port);
    send_rpc(&mut b, "runtime.ping", "b-ok");
    read_rpc_reply(&mut b, &mut b_dec, "b-ok");

    handle.stop();
}

// ---------------------------------------------------------------------------
// Event subscription broadcast fan-out
// ---------------------------------------------------------------------------

#[test]
fn event_broadcast_fan_out_to_three_subscribers() {
    let config = ChannelConfig {
        hostname: "127.0.0.1".to_string(),
        auth_token: TOKEN.to_string(),
        tls_config: None,
        allow_actions: None,
    };
    let server =
        ChannelServer::bind("127.0.0.1", test_port(), &config).expect("bind channel server");
    let bus = server.event_bus();
    let handle = server.spawn().expect("spawn channel server");
    let port = handle.port();

    let (mut a, mut a_dec) = connect_authenticated(port);
    let (mut b, mut b_dec) = connect_authenticated(port);
    let (mut c, mut c_dec) = connect_authenticated(port);

    // All three subscribe to lip_sync.rms.
    subscribe_lip_sync(&mut a, &mut a_dec, "a-sub");
    subscribe_lip_sync(&mut b, &mut b_dec, "b-sub");
    subscribe_lip_sync(&mut c, &mut c_dec, "c-sub");

    // Publish: all three subscribers receive the event.
    publish_lip_sync(&bus, "fanout-actor");
    for (stream, decoder, label) in [
        (&mut a, &mut a_dec, "a"),
        (&mut b, &mut b_dec, "b"),
        (&mut c, &mut c_dec, "c"),
    ] {
        let event = read_text_json(stream, decoder);
        assert_eq!(event["type"], "event", "{label} should receive an event");
        assert_eq!(event["topic"], "lip_sync.rms", "{label} topic");
        assert_eq!(event["data"]["actor_id"], "fanout-actor", "{label} actor");
        assert!(
            event["data"]["seq"].as_u64().is_some(),
            "{label} seq stamped"
        );
    }

    handle.stop();
}

#[test]
fn event_unsubscribe_stops_only_that_client() {
    let config = ChannelConfig {
        hostname: "127.0.0.1".to_string(),
        auth_token: TOKEN.to_string(),
        tls_config: None,
        allow_actions: None,
    };
    let server =
        ChannelServer::bind("127.0.0.1", test_port(), &config).expect("bind channel server");
    let bus = server.event_bus();
    let handle = server.spawn().expect("spawn channel server");
    let port = handle.port();

    let (mut a, mut a_dec) = connect_authenticated(port);
    let (mut b, mut b_dec) = connect_authenticated(port);
    let (mut c, mut c_dec) = connect_authenticated(port);

    // All three subscribe.
    subscribe_lip_sync(&mut a, &mut a_dec, "a-sub");
    subscribe_lip_sync(&mut b, &mut b_dec, "b-sub");
    subscribe_lip_sync(&mut c, &mut c_dec, "c-sub");

    // A unsubscribes.
    send_masked_text(
        &mut a,
        r#"{"type":"rpc","action":"event.unsubscribe","payload":{"topics":["lip_sync.rms"]},"id":"a-unsub"}"#,
    );
    let unsub = read_text_json(&mut a, &mut a_dec);
    assert_eq!(unsub["ok"], true);
    assert_eq!(unsub["id"], "a-unsub");

    // Publish: B and C receive it; A must not.
    publish_lip_sync(&bus, "after-unsub");
    for (stream, decoder, label) in [(&mut b, &mut b_dec, "b"), (&mut c, &mut c_dec, "c")] {
        let event = read_text_json(stream, decoder);
        assert_eq!(event["type"], "event", "{label} should receive event");
        assert_eq!(event["data"]["actor_id"], "after-unsub");
    }

    // A is still connected and functional, and did not receive the event: its
    // next frame is the reply to a fresh RPC, not the broadcast event.
    send_rpc(&mut a, "runtime.ping", "a-ping-after");
    read_rpc_reply(&mut a, &mut a_dec, "a-ping-after");

    handle.stop();
}

#[test]
fn subscription_isolation_per_topic() {
    let config = ChannelConfig {
        hostname: "127.0.0.1".to_string(),
        auth_token: TOKEN.to_string(),
        tls_config: None,
        allow_actions: None,
    };
    let server =
        ChannelServer::bind("127.0.0.1", test_port(), &config).expect("bind channel server");
    let bus = server.event_bus();
    let handle = server.spawn().expect("spawn channel server");
    let port = handle.port();

    let (mut a, mut a_dec) = connect_authenticated(port);
    let (mut b, mut b_dec) = connect_authenticated(port);

    // A subscribes to emotion.tag, B to lip_sync.rms.
    send_masked_text(
        &mut a,
        &serde_json::json!({
            "type":"rpc","action":"event.subscribe",
            "payload":{"topics":["emotion.tag"]},"id":"a-sub-emotion"
        })
        .to_string(),
    );
    let reply = read_text_json(&mut a, &mut a_dec);
    assert_eq!(reply["ok"], true);

    subscribe_lip_sync(&mut b, &mut b_dec, "b-sub-lipsync");

    // Publish emotion.tag: only A receives it.
    bus.publish(GatewayEvent::new(
        EventTopic::EmotionTag,
        EventPayload::EmotionTag(EmotionTagData {
            session_id: Some("s1".to_string()),
            actor_id: "actor-1".to_string(),
            tag: "joy".to_string(),
            kind: CueKind::Emotion,
            intensity: 0.9,
            duration_ms: None,
            seq: 0,
            ts_ms: 0,
        }),
    ));
    let event = read_text_json(&mut a, &mut a_dec);
    assert_eq!(event["type"], "event");
    assert_eq!(event["topic"], "emotion.tag");

    // B must not have received the emotion tag: its next frame is the reply to
    // a fresh RPC, not the broadcast event.
    send_rpc(&mut b, "runtime.ping", "b-ping");
    read_rpc_reply(&mut b, &mut b_dec, "b-ping");

    handle.stop();
}

// ---------------------------------------------------------------------------
// Clean disconnect of one client without disrupting others
// ---------------------------------------------------------------------------

#[test]
fn clean_disconnect_one_client_others_keep_rpc() {
    let handle = start_server();
    let port = handle.port();

    let (mut a, mut a_dec) = connect_authenticated(port);
    let (mut b, mut b_dec) = connect_authenticated(port);
    let (mut c, mut c_dec) = connect_authenticated(port);

    // Client A closes cleanly.
    stream_write_close(&mut a);
    let code = read_close_code(&mut a, &mut a_dec);
    assert_eq!(code, 1000);

    // B and C continue to work normally.
    send_rpc(&mut b, "runtime.ping", "b-after");
    send_rpc(&mut c, "runtime.ping", "c-after");
    read_rpc_reply(&mut b, &mut b_dec, "b-after");
    read_rpc_reply(&mut c, &mut c_dec, "c-after");

    handle.stop();
}
