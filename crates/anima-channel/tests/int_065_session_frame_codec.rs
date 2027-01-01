// SPDX-License-Identifier: MIT

//! Deterministic integration tests for `anima_channel`'s WebSocket frame
//! codec (`ws.rs`) and pure protocol session (`session.rs`).
//! Covers masking, fragmentation, ping/pong, close frames/payloads,
//! oversized-frame rejection, invalid control frames, invalid 64-bit
//! lengths, incremental byte feeds, and the session auth/ping/pong surface.
//! Only the public API is exercised.

use anima_channel::session::*;
use anima_channel::ws::*;

fn decode_all(bytes: &[u8], max: u64) -> Result<Vec<Frame>, DecodeError> {
    let mut d = FrameDecoder::new(max);
    d.push(bytes);
    let mut out = Vec::new();
    while let Some(f) = d.next_frame()? {
        out.push(f);
    }
    Ok(out)
}

#[test]
fn frame_codec_round_trip_masked_client_to_server() {
    // Client -> server: mask bit set; decoder unmasks the payload.
    let masked = encode_frame(
        OP_TEXT,
        b"hello masked world",
        Some([0xde, 0xad, 0xbe, 0xef]),
    );
    assert_eq!(masked[0], 0x80 | OP_TEXT);
    assert_eq!(masked[1] & 0x80, 0x80);
    let frames = decode_all(&masked, MAX_WS_PAYLOAD_BYTES).expect("decode masked");
    assert_eq!(frames.len(), 1);
    assert!(frames[0].fin);
    assert_eq!(frames[0].opcode, OP_TEXT);
    assert_eq!(frames[0].payload, b"hello masked world");
}

#[test]
fn frame_codec_round_trip_unmasked_server_to_client() {
    // Server -> client: no mask bit.
    let unmasked = encode_frame(OP_TEXT, b"hello unmasked", None);
    assert_eq!(unmasked[1] & 0x80, 0x00);
    let frames = decode_all(&unmasked, MAX_WS_PAYLOAD_BYTES).expect("decode unmasked");
    assert_eq!(frames.len(), 1);
    assert!(frames[0].fin);
    assert_eq!(frames[0].opcode, OP_TEXT);
    assert_eq!(frames[0].payload, b"hello unmasked");
}

#[test]
fn frame_codec_fragmented_text_assembles_in_order() {
    // Non-FIN text "he" then FIN continuation "llo".
    let mut wire = encode_frame(OP_TEXT, b"he", None);
    wire[0] = OP_TEXT; // clear FIN
    wire.extend_from_slice(&encode_frame(OP_CONTINUATION, b"llo", None));
    let frames = decode_all(&wire, MAX_WS_PAYLOAD_BYTES).expect("decode fragments");
    assert_eq!(frames.len(), 2);
    assert!(!frames[0].fin && frames[0].opcode == OP_TEXT && frames[0].payload == b"he");
    assert!(frames[1].fin && frames[1].opcode == OP_CONTINUATION && frames[1].payload == b"llo");
}

#[test]
fn frame_codec_ping_pong_and_close_control_frames() {
    for (opcode, payload) in [
        (OP_PING, &b"ping data"[..]),
        (OP_PONG, &b"pong data"[..]),
        (
            OP_CLOSE,
            &[0x03, 0xe8, b'b', b'y', b'e'][..], // code 1000 + reason "bye"
        ),
    ] {
        let wire = encode_frame(opcode, payload, None);
        let frames = decode_all(&wire, MAX_WS_PAYLOAD_BYTES).expect("decode control");
        assert_eq!(frames.len(), 1);
        assert!(frames[0].fin);
        assert_eq!(frames[0].opcode, opcode);
        assert_eq!(frames[0].payload, payload);
    }
}

#[test]
fn frame_codec_close_payload_code_and_reason() {
    let wire = encode_frame(OP_CLOSE, &[0x03, 0xe8, b'b', b'y', b'e'], None);
    let frames = decode_all(&wire, MAX_WS_PAYLOAD_BYTES).expect("decode close");
    let f = &frames[0];
    assert_eq!(f.payload.len(), 5);
    let code = u16::from_be_bytes([f.payload[0], f.payload[1]]);
    assert_eq!(code, 1000);
    assert_eq!(std::str::from_utf8(&f.payload[2..]), Ok("bye"));
}

#[test]
fn frame_codec_oversized_frame_rejected() {
    let wire = encode_frame(OP_TEXT, &[1u8; 100], None);
    let err = decode_all(&wire, 50).expect_err("oversized should error");
    assert_eq!(err, DecodeError::FrameTooLarge { len: 100, max: 50 });
}

#[test]
fn frame_codec_invalid_control_frames_rejected() {
    // Fragmented ping (FIN=0).
    assert_eq!(
        decode_all(&[0x09, 0x00], MAX_WS_PAYLOAD_BYTES),
        Err(DecodeError::InvalidControlFrame)
    );
    // Ping with 126-byte payload exceeds the 125-byte control limit.
    let ping = encode_frame(OP_PING, &[0u8; 126], None);
    assert_eq!(
        decode_all(&ping, MAX_WS_PAYLOAD_BYTES),
        Err(DecodeError::InvalidControlFrame)
    );
}

#[test]
fn frame_codec_invalid_64bit_length_rejected() {
    // 127-length form with MSB set.
    let mut bad = vec![0x81, 127];
    bad.extend_from_slice(&[0x80, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        decode_all(&bad, MAX_WS_PAYLOAD_BYTES),
        Err(DecodeError::InvalidLength)
    );
}

#[test]
fn frame_codec_partial_feed_delivers_only_when_complete() {
    let mut d = FrameDecoder::new(MAX_WS_PAYLOAD_BYTES);
    let wire = encode_frame(OP_TEXT, b"partial", None);
    // Feed one byte at a time; nothing complete until the last byte.
    for (index, &b) in wire.iter().enumerate() {
        d.push(&[b]);
        let result = d.next_frame().expect("no decode error");
        if index + 1 < wire.len() {
            assert!(
                result.is_none(),
                "frame must not be complete before byte {index}"
            );
        } else {
            let f = result.expect("frame complete on final byte");
            assert!(f.fin && f.opcode == OP_TEXT && f.payload == b"partial");
        }
    }
    assert!(d.next_frame().expect("no error").is_none());
}

#[test]
fn session_auth_ping_pong_and_close_code_constants() {
    let mut s = Session::new("test-token".to_string());
    assert_eq!(s.state(), SessionState::AwaitingAuth);
    assert!(!s.is_authenticated());

    // Auth succeeds.
    let out = s.handle_text(r#"{"type":"auth","authToken":"test-token"}"#);
    assert!(out.close.is_none());
    assert_eq!(out.replies.len(), 1);
    assert_eq!(out.replies[0], r#"{"type":"auth","ok":true}"#);
    assert!(s.is_authenticated());

    // Ping -> pong.
    let out = s.handle_text(r#"{"type":"ping"}"#);
    assert_eq!(out.replies.len(), 1);
    assert_eq!(out.replies[0], r#"{"type":"pong"}"#);

    // Close code constants carry their RFC wire values.
    assert_eq!(CLOSE_POLICY_VIOLATION, 1008);
    assert_eq!(CLOSE_GOING_AWAY, 1001);
    assert_eq!(CLOSE_PROTOCOL_ERROR, 1002);
    assert_eq!(CLOSE_UNSUPPORTED_DATA, 1003);
    assert_eq!(CLOSE_MESSAGE_TOO_BIG, 1009);
}
