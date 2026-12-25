// SPDX-License-Identifier: MIT

//! Rust leg of the shared chat streaming trace fixture.
//!
//! ```sh
//! cargo test -p anima-channel interaction_chat_trace
//! ```
//!
//! The same JSON envelope is replayed by
//! `apps/flutter/test/chat_golden_trace_test.dart`, so both codecs must derive
//! identical values from the same bytes: request -> ack -> two text token
//! deltas followed by a distinct empty-delta terminal frame.

use anima_channel::wire::{
    ChatSendRequest, EventPayload, EventTopic, GatewayClientFrame, GatewayServerFrame,
    TokenDeltaData,
};
use anima_types::ChatSendReply;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/golden/trace.chat.send.token_delta.json")
}

fn load_fixture() -> Value {
    let path = fixture_path();
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", path.display()))
}

#[test]
fn interaction_chat_trace_matches_shared_fixture() {
    let fixture = load_fixture();
    assert_eq!(fixture["schema"], "airi-channel-trace-v1");
    assert_eq!(fixture["path"], "chat.send");

    let frames = fixture["frames"]
        .as_array()
        .expect("trace fixture: `frames` must be an array");
    assert_eq!(frames.len(), 5, "trace fixture must hold exactly 5 frames");

    // Frame 0: client -> server `chat.send` request, echo id `t1`.
    let request_frame: GatewayClientFrame =
        serde_json::from_value(frames[0].clone()).expect("frame 0 is not a client frame");
    let GatewayClientFrame::Rpc {
        action,
        payload,
        id,
    } = request_frame
    else {
        panic!("frame 0 must be a client rpc request");
    };
    assert_eq!(action, "chat.send");
    assert_eq!(id, Some(Value::String("t1".to_string())));
    let request: ChatSendRequest =
        serde_json::from_value(payload.expect("frame 0 has no payload")).unwrap();
    assert_eq!(request.session_id, "sess-abc");
    assert_eq!(request.content, "Hello, Anima!");

    // Frame 1: server -> client ack, echoing the same id and declaring msg-1.
    let reply_frame: GatewayServerFrame =
        serde_json::from_value(frames[1].clone()).expect("frame 1 is not a server frame");
    let GatewayServerFrame::Rpc {
        action,
        ok,
        data,
        id,
        ..
    } = reply_frame
    else {
        panic!("frame 1 must be a server rpc reply");
    };
    assert_eq!(action, "chat.send");
    assert!(ok, "frame 1 must be a successful reply");
    assert_eq!(
        id,
        Some(Value::String("t1".to_string())),
        "rpc id must pass through verbatim"
    );
    let reply: ChatSendReply = serde_json::from_value(data.expect("frame 1 has no data")).unwrap();
    assert_eq!(reply.session_id, request.session_id);
    assert_eq!(reply.message_id, "msg-1");
    assert!(reply.accepted);

    // Frames 2/3/4: token.delta events on the message declared by the ack.
    // The real daemon emits a distinct EMPTY-delta terminal frame, so the
    // terminal is frame 4 — not the last text delta at frame 3.
    let mut deltas = Vec::new();
    for (i, frame) in frames.iter().enumerate().skip(2) {
        let event_frame: GatewayServerFrame =
            serde_json::from_value(frame.clone()).unwrap_or_else(|e| panic!("frame {i}: {e}"));
        let GatewayServerFrame::Event { topic, data, .. } = event_frame else {
            panic!("frame {i} must be a server event frame");
        };
        assert_eq!(topic, EventTopic::TokenDelta, "frame {i}");
        assert_eq!(data.topic(), EventTopic::TokenDelta, "frame {i}");
        let EventPayload::TokenDelta(delta) = data else {
            panic!("frame {i} must carry a TokenDelta payload");
        };
        deltas.push(delta);
    }
    assert_eq!(deltas.len(), 3);

    let (partial, middle, terminal) = (&deltas[0], &deltas[1], &deltas[2]);
    for (i, delta) in deltas.iter().enumerate() {
        assert_eq!(delta.session_id, request.session_id, "delta {i}");
        assert_eq!(delta.message_id, reply.message_id, "delta {i}");
    }
    assert_eq!(
        deltas.iter().filter(|d| d.final_).count(),
        1,
        "exactly one terminal token.delta frame"
    );
    for delta in &deltas[..2] {
        assert!(!delta.delta.is_empty(), "text deltas must carry text");
    }
    assert!(terminal.delta.is_empty(), "terminal delta must be empty");

    assert_eq!(partial.delta, "Hello");
    assert_eq!(partial.index, 0);
    assert_eq!(partial.seq, 5);
    assert_eq!(partial.ts_ms, 1700000000900);
    assert!(!partial.final_);
    assert_eq!(partial.reason, None);

    assert_eq!(middle.delta, " world");
    assert_eq!(middle.index, 1);
    assert_eq!(middle.seq, 6);
    assert_eq!(middle.ts_ms, 1700000000950);
    assert!(!middle.final_, "the middle frame must not be final");
    assert_eq!(middle.reason, None);

    assert_eq!(terminal.delta, "");
    assert_eq!(terminal.index, 2);
    assert_eq!(terminal.seq, 7);
    assert_eq!(terminal.ts_ms, 1700000001000);
    assert!(terminal.final_, "the terminal frame must be last");
    assert_eq!(terminal.reason.as_deref(), Some("complete"));

    // Re-serialize through the real wire type: the terminal payload keeps
    // byte-identical field names (including `final` and `reason`).
    assert_eq!(
        serde_json::to_value(terminal).unwrap(),
        frames[4]["data"],
        "terminal token.delta must round-trip unchanged"
    );
}

/// Two interleaved chat turns on the same connection: A (`sess-a`) streams
/// deltas 0..=1 plus its empty terminal, while an unrelated chat.send B
/// (`sess-b`, rpc id `tB`) acks and streams its own frames between A's deltas.
/// Filtering by A's `session_id`/`message_id` (from its own request/reply)
/// must still yield exactly A's deltas with terminal matching A's request,
/// and B's reply/deltas remain separate.
#[test]
fn deltas_match_terminal_request_interleaved_chats() {
    fn delta(
        session: &str,
        message: &str,
        text: &str,
        index: u64,
        final_: bool,
        seq: u64,
    ) -> TokenDeltaData {
        TokenDeltaData {
            session_id: session.to_string(),
            message_id: message.to_string(),
            delta: text.to_string(),
            index,
            final_,
            seq,
            ts_ms: 1_700_000_000_000 + seq,
            reason: final_.then(|| "complete".to_string()),
        }
    }
    fn event_frame(d: TokenDeltaData) -> GatewayServerFrame {
        GatewayServerFrame::Event {
            topic: EventTopic::TokenDelta,
            data: EventPayload::TokenDelta(d),
            id: None,
        }
    }
    fn reply_frame(session: &str, message: &str, rpc_id: &str) -> GatewayServerFrame {
        GatewayServerFrame::Rpc {
            action: "chat.send".to_string(),
            ok: true,
            data: Some(
                serde_json::to_value(ChatSendReply {
                    session_id: session.to_string(),
                    message_id: message.to_string(),
                    accepted: true,
                })
                .unwrap(),
            ),
            error: None,
            id: Some(Value::String(rpc_id.to_string())),
        }
    }

    // Interleaved wire order (as JSON round-tripped frames):
    // A req -> B req -> A ack(msg-a) -> A delta0 -> B ack(msg-b) -> B delta0 -> A delta1 -> B terminal -> A terminal
    let frames: Vec<Value> = vec![
        serde_json::to_value(GatewayClientFrame::Rpc {
            action: "chat.send".to_string(),
            payload: Some(serde_json::json!({"sessionId":"sess-a","content":"question a"})),
            id: Some(Value::String("tA".to_string())),
        })
        .unwrap(),
        serde_json::to_value(GatewayClientFrame::Rpc {
            action: "chat.send".to_string(),
            payload: Some(serde_json::json!({"sessionId":"sess-b","content":"question b"})),
            id: Some(Value::String("tB".to_string())),
        })
        .unwrap(),
        serde_json::to_value(reply_frame("sess-a", "msg-a", "tA")).unwrap(),
        serde_json::to_value(event_frame(delta("sess-a", "msg-a", "Hello", 0, false, 10))).unwrap(),
        serde_json::to_value(reply_frame("sess-b", "msg-b", "tB")).unwrap(),
        serde_json::to_value(event_frame(delta(
            "sess-b",
            "msg-b",
            "Unrelated",
            0,
            false,
            11,
        )))
        .unwrap(),
        serde_json::to_value(event_frame(delta(
            "sess-a", "msg-a", " world", 1, false, 12,
        )))
        .unwrap(),
        serde_json::to_value(event_frame(delta("sess-b", "msg-b", "", 1, true, 13))).unwrap(),
        serde_json::to_value(event_frame(delta("sess-a", "msg-a", "", 2, true, 14))).unwrap(),
    ];

    // Resolve A and B strictly from their own request + ack pairs (by rpc id).
    fn resolve(frames: &[Value], rpc_id: &str) -> (String, String) {
        let mut session = None;
        let mut message = None;
        for f in frames {
            if f["id"] != rpc_id {
                continue;
            }
            if let Some(s) = f["payload"]["sessionId"].as_str() {
                let req: ChatSendRequest = serde_json::from_value(f["payload"].clone()).unwrap();
                assert_eq!(req.session_id, s);
                session = Some(s.to_string());
            }
            if let Some(m) = f["data"]["messageId"].as_str() {
                let reply: ChatSendReply = serde_json::from_value(f["data"].clone()).unwrap();
                assert_eq!(reply.message_id, m);
                message = Some(m.to_string());
            }
        }
        (
            session.expect("request session"),
            message.expect("ack message"),
        )
    }
    let (a_session, a_message) = resolve(&frames, "tA");
    let (b_session, b_message) = resolve(&frames, "tB");
    assert_eq!(
        (a_session.as_str(), a_message.as_str()),
        ("sess-a", "msg-a")
    );
    assert_eq!(
        (b_session.as_str(), b_message.as_str()),
        ("sess-b", "msg-b")
    );
    assert_ne!(a_session, b_session);

    // Collect token deltas per turn by session+message, preserving wire order.
    let collect = |session: &str, message: &str| -> Vec<TokenDeltaData> {
        frames
            .iter()
            .filter_map(|f| {
                let Ok(GatewayServerFrame::Event {
                    data: EventPayload::TokenDelta(d),
                    ..
                }) = serde_json::from_value::<GatewayServerFrame>(f.clone())
                else {
                    return None;
                };
                (d.session_id == session && d.message_id == message).then_some(d)
            })
            .collect()
    };
    let a_deltas = collect(&a_session, &a_message);
    let b_deltas = collect(&b_session, &b_message);

    assert_eq!(
        a_deltas.len(),
        3,
        "A keeps exactly its two text deltas + terminal"
    );
    assert_eq!(b_deltas.len(), 2, "B reply/deltas stay separate from A");

    // Terminal belongs to A: exactly one final, empty, last, matching A ids.
    assert_eq!(a_deltas.iter().filter(|d| d.final_).count(), 1);
    let a_terminal = a_deltas.last().unwrap();
    assert!(a_terminal.final_ && a_terminal.delta.is_empty());
    assert_eq!(a_terminal.session_id, a_session);
    assert_eq!(a_terminal.message_id, a_message);
    assert_eq!(a_terminal.reason.as_deref(), Some("complete"));
    assert_eq!(a_terminal.index, 2);
    assert!(a_deltas[..2]
        .iter()
        .all(|d| !d.final_ && !d.delta.is_empty()));
    assert_eq!(a_deltas[0].delta, "Hello");
    assert_eq!(a_deltas[1].delta, " world");

    // B untouched by A filtering, and A's terminal is not B's.
    assert!(b_deltas
        .iter()
        .all(|d| d.session_id == b_session && d.message_id == b_message));
    assert_eq!(b_deltas.iter().filter(|d| d.final_).count(), 1);
    assert_eq!(b_deltas.last().unwrap().message_id, b_message);
    assert_ne!(a_terminal.message_id, b_deltas.last().unwrap().message_id);
}
