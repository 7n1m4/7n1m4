// SPDX-License-Identifier: MIT

//! Deterministic edge-case integration tests for `anima_channel::ws`.
//!
//! Tests only the exact public exports: `accept_key`, `encode_frame`, `Frame`,
//! `FrameDecoder`, `DecodeError`, `UpgradeError`, `UpgradeRequest`,
//! `upgrade_request_complete`, `parse_upgrade_request`, `upgrade_response`,
//! `MAX_HTTP_HEADER_BYTES`, `MAX_WS_PAYLOAD_BYTES`, the `OP_*` opcodes and
//! `WS_GUID`. No private symbols are referenced.

use anima_channel::ws::*;

#[test]
fn ws_accept_key_deterministic_and_rfc6455() {
    // RFC 6455 §1.3 worked example.
    assert_eq!(
        accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );
    // Same key -> same output (deterministic); distinct keys -> distinct outputs.
    assert_eq!(accept_key("fixed-key"), accept_key("fixed-key"));
    assert_ne!(accept_key("key-one"), accept_key("key-two"));
    // Output is non-empty base64 for any non-empty input.
    let accept = accept_key("a");
    assert!(!accept.is_empty());
    assert_eq!(
        accept
            .chars()
            .filter(|c| !c.is_ascii_alphanumeric() && *c != '+' && *c != '/' && *c != '=')
            .count(),
        0
    );
}

#[test]
fn ws_frame_round_trip_masked_unmasked_and_control_opcodes() {
    // Unmasked text frame (server -> client): no mask bit.
    let unmasked = encode_frame(OP_TEXT, b"hello", None);
    assert_eq!(unmasked[0], 0x80 | OP_TEXT);
    assert_eq!(unmasked[1] & 0x80, 0x00);
    let mut d = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
    d.push(&unmasked);
    let f = d.next_frame().unwrap().unwrap();
    assert!(f.fin && f.opcode == OP_TEXT && f.payload == b"hello");

    // Masked text frame (client -> server): mask bit set, payload unmasked on decode.
    let masked = encode_frame(OP_TEXT, b"masked hello", Some([1, 2, 3, 4]));
    assert_eq!(masked[1] & 0x80, 0x80);
    let mut d = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
    d.push(&masked);
    let f = d.next_frame().unwrap().unwrap();
    assert_eq!(f.payload, b"masked hello");

    // Control frames: close, ping, pong (all FIN, payloads <= 125).
    for (opcode, payload) in [
        (OP_CLOSE, b"bye" as &[u8]),
        (OP_PING, b"ping"),
        (OP_PONG, b"pong"),
    ] {
        let wire = encode_frame(opcode, payload, None);
        let mut d = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
        d.push(&wire);
        let f = d.next_frame().unwrap().unwrap();
        assert!(f.fin);
        assert_eq!(f.opcode, opcode);
        assert_eq!(f.payload, payload);
    }
}

#[test]
fn ws_control_frame_rejections() {
    // RSV1 set on a text frame -> ReservedBits.
    let mut d = FrameDecoder::new(1024);
    d.push(&[0xC1, 0x00]);
    assert_eq!(d.next_frame(), Err(DecodeError::ReservedBits));

    // Fragmented ping (FIN clear) -> InvalidControlFrame.
    let mut d = FrameDecoder::new(1024);
    d.push(&[OP_PING, 0x00]);
    assert_eq!(d.next_frame(), Err(DecodeError::InvalidControlFrame));

    // Ping / pong / close payloads over 125 bytes -> InvalidControlFrame.
    for opcode in [OP_PING, OP_PONG, OP_CLOSE] {
        let mut d = FrameDecoder::new(1024);
        d.push(&encode_frame(opcode, &[0u8; 126], None));
        assert_eq!(d.next_frame(), Err(DecodeError::InvalidControlFrame));
    }
}

#[test]
fn ws_oversized_and_invalid_64bit_length_rejection() {
    // Declared payload exceeds the cap -> FrameTooLarge.
    let mut d = FrameDecoder::new(16);
    d.push(&encode_frame(OP_TEXT, &[0u8; 32], None));
    assert_eq!(
        d.next_frame(),
        Err(DecodeError::FrameTooLarge { len: 32, max: 16 })
    );

    // 64-bit length field with MSB set -> InvalidLength (checked before cap).
    let mut bad = vec![0x81, 127];
    bad.extend_from_slice(&[0x80, 0, 0, 0, 0, 0, 0, 0]);
    let mut d = FrameDecoder::new(1024);
    d.push(&bad);
    assert_eq!(d.next_frame(), Err(DecodeError::InvalidLength));
}

#[test]
fn ws_decoder_partial_and_truncated_feeds() {
    let full = encode_frame(OP_TEXT, b"partial feed", Some([9, 8, 7, 6]));
    let mut d = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
    // Byte-wise feed: nothing complete until the final byte lands.
    for &b in &full[..full.len() - 1] {
        d.push(&[b]);
        assert!(
            d.next_frame().unwrap().is_none(),
            "frame complete too early"
        );
    }
    d.push(&[full[full.len() - 1]]);
    let f = d.next_frame().unwrap().unwrap();
    assert_eq!(f.payload, b"partial feed");

    // Truncated 2-byte header, completed on the next push.
    let full2 = encode_frame(OP_TEXT, b"truncated", None);
    let mut d = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
    d.push(&full2[..2]);
    assert!(d.next_frame().unwrap().is_none());
    d.push(&full2[2..]);
    let f = d.next_frame().unwrap().unwrap();
    assert_eq!(f.payload, b"truncated");

    // Truncated frame: header + partial payload, then the remainder completes it.
    let long = encode_frame(OP_TEXT, &[0x41u8; 1000], None);
    let mut d = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
    d.push(&long[..20]);
    assert!(d.next_frame().unwrap().is_none());
    d.push(&long[20..]);
    let f = d.next_frame().unwrap().unwrap();
    assert_eq!(f.payload, &[0x41u8; 1000]);
    assert!(d.next_frame().unwrap().is_none());
}

#[test]
fn ws_upgrade_request_parse_and_response() {
    let valid = b"GET /ws HTTP/1.1\r\nHost: 127.0.0.1:6121\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n";
    assert!(upgrade_request_complete(valid));
    let req = parse_upgrade_request(valid).unwrap();
    assert_eq!(req.path, "/ws");
    assert_eq!(req.websocket_key(), Some("dGhlIHNhbXBsZSBub25jZQ=="));
    assert_eq!(req.header("host"), Some("127.0.0.1:6121"));
    assert_eq!(req.header("missing"), None);

    // Case-insensitive header names and lookup.
    let ci = b"GET /chat HTTP/1.1\r\nhOsT: example\r\nUPGRADE: WebSocket\r\nConnection: keep-alive, UPGRADE\r\nSec-WebSocket-Key: abc\r\nsec-websocket-version: 13\r\n\r\n";
    let req = parse_upgrade_request(ci).unwrap();
    assert_eq!(req.path, "/chat");
    assert_eq!(req.header("HOST"), Some("example"));
    assert_eq!(req.header("Upgrade"), Some("WebSocket"));
    assert_eq!(req.websocket_key(), Some("abc"));

    // Rejection cases.
    assert_eq!(
        parse_upgrade_request(b"POST /ws HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: x\r\nSec-WebSocket-Version: 13\r\n\r\n"),
        Err(UpgradeError::MethodNotGet),
    );
    assert_eq!(
        parse_upgrade_request(b"GET /ws HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: x\r\nSec-WebSocket-Version: 12\r\n\r\n"),
        Err(UpgradeError::UnsupportedVersion("12".to_string())),
    );
    assert_eq!(
        parse_upgrade_request(b"GET /ws HTTP/1.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n\r\n"),
        Err(UpgradeError::BadHeader("sec-websocket-key")),
    );
    assert_eq!(
        parse_upgrade_request(b"GET /ws HTTP/1.1\r\nUpgrade: websocket\r\nConnection: keep-alive\r\nSec-WebSocket-Key: x\r\nSec-WebSocket-Version: 13\r\n\r\n"),
        Err(UpgradeError::BadHeader("connection")),
    );
    assert_eq!(
        parse_upgrade_request(b"GET /ws HTTP/1.1\r\nBadLine\r\n\r\n"),
        Err(UpgradeError::MalformedRequest),
    );
    assert_eq!(
        parse_upgrade_request(&[0xff, 0xfe]),
        Err(UpgradeError::MalformedRequest),
    );

    // upgrade_response shape.
    let resp = upgrade_response("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    let text = std::str::from_utf8(&resp).unwrap();
    assert!(text.starts_with("HTTP/1.1 101 Switching Protocols\r\n"));
    assert!(text.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"));
    assert!(text.ends_with("\r\n\r\n"));

    // upgrade_request_complete boundary.
    assert!(!upgrade_request_complete(b"GET / HTTP/1.1\r\n"));
    assert!(upgrade_request_complete(b"GET / HTTP/1.1\r\n\r\n"));

    // Limits are stable constants.
    assert_eq!(MAX_HTTP_HEADER_BYTES, 16 * 1024);
    assert_eq!(MAX_WS_PAYLOAD_BYTES, 1024 * 1024);
}
