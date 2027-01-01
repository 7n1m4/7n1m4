// SPDX-License-Identifier: MIT

//! Integration tests for `crates/anima-channel/src/session.rs`, targeting only
//! the exact public exports: [`Session`], [`SessionState`], [`SessionOutcome`],
//! [`CloseInfo`], [`CLOSE_POLICY_VIOLATION`] and the public methods on
//! [`Session`] (`new`, `with_context`, `state`, `is_authenticated`,
//! `drain_events`, `poll_replies`, `poll_outcome`, `handle_text`).
//!
//! Covers: auth handshake gating, unauthenticated RPC rejection, duplicate /
//! stale token rejection, and clean session teardown.

use anima_channel::session::{
    CloseInfo, Session, SessionOutcome, SessionState, CLOSE_POLICY_VIOLATION,
};

const TOKEN: &str = "nem-138-session-token";

fn fresh_session() -> Session {
    Session::new(TOKEN.to_string())
}

fn authenticated_session() -> Session {
    let mut s = fresh_session();
    let out = s.handle_text(r#"{"type":"auth","authToken":"nem-138-session-token"}"#);
    assert!(out.close.is_none());
    assert!(s.is_authenticated());
    assert_eq!(s.state(), SessionState::Authenticated);
    let v: serde_json::Value = serde_json::from_str(&out.replies[0]).unwrap();
    assert_eq!(v["type"], "auth");
    assert_eq!(v["ok"], true);
    s
}

fn parse_replies(out: &SessionOutcome) -> Vec<serde_json::Value> {
    out.replies
        .iter()
        .map(|r| serde_json::from_str(r).unwrap())
        .collect()
}

/// Auth handshake gating: only an auth message is accepted as the first frame;
/// anything else closes with 1008 and nothing else is sent.
#[test]
fn auth_gate_rejects_non_auth_first_messages_with_close_1008() {
    let non_auth = [
        r#"{"type":"ping"}"#,
        r#"{"type":"rpc","action":"runtime.ping","payload":{}}"#,
        r#"{"type":"transport:connection:heartbeat","data":{"kind":"ping"}}"#,
        r#"{"type":"module:authenticate","data":{"token":"wrong"}}"#,
        r#"{"type":"bad_type"}"#,
        r#"[]"#,
        r#"42"#,
        r#"null"#,
    ];
    for raw in non_auth {
        let mut s = fresh_session();
        let out = s.handle_text(raw);
        assert!(!s.is_authenticated(), "raw={raw}");
        assert_eq!(s.state(), SessionState::AwaitingAuth, "raw={raw}");
        let close = out.close.as_ref().expect("pre-auth failure must close");
        assert_eq!(close.code, CLOSE_POLICY_VIOLATION, "raw={raw}");
        assert_eq!(close.reason, "authentication failed", "raw={raw}");
        let v = &parse_replies(&out)[0];
        let code = v["error"]["code"].as_str().unwrap();
        assert!(
            code == "bad_message"
                || code == "bad_auth_message"
                || code == "auth_required"
                || code == "invalid_token",
            "raw={raw} code={code}"
        );
        // Nothing else is ever sent to an unauthenticated peer: exactly one
        // reply frame plus the close.
        assert_eq!(out.replies.len(), 1, "raw={raw}");
        assert!(out.events.is_empty(), "raw={raw}");
    }
}

/// Unauthenticated RPC rejection: an `rpc` as the first message is gated by the
/// handshake and closed with 1008 — no RPC dispatch happens pre-auth.
#[test]
fn unauthenticated_rpc_is_rejected_before_dispatch() {
    let mut s = fresh_session();
    let out =
        s.handle_text(r#"{"type":"rpc","action":"runtime.ping","payload":{},"id":"abc-123"}"#);
    assert!(!s.is_authenticated());
    let close = out.close.as_ref().expect("unauthenticated rpc must close");
    assert_eq!(close.code, CLOSE_POLICY_VIOLATION);
    let v = &parse_replies(&out)[0];
    assert_eq!(v["error"]["code"], "auth_required");
    // The client-supplied id is never echoed pre-auth (no dispatch occurred).
    assert!(!v.to_string().contains("abc-123"));
}

/// Duplicate token: re-sending auth after the handshake completed is treated as
/// an unsupported message type and the session stays open and authenticated.
#[test]
fn duplicate_auth_after_handshake_stays_open_and_authenticated() {
    let mut s = authenticated_session();
    let out = s.handle_text(r#"{"type":"auth","authToken":"nem-138-session-token"}"#);
    assert!(s.is_authenticated());
    assert_eq!(s.state(), SessionState::Authenticated);
    assert!(out.close.is_none(), "duplicate auth must not close");
    assert!(out.events.is_empty());
    let v = &parse_replies(&out)[0];
    assert_eq!(v["error"]["code"], "unsupported_type");
    assert!(v["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unsupported message type"));
}

/// Stale / wrong token rejection: any token mismatch closes with 1008,
/// regardless of token length, and the session never authenticates.
#[test]
fn stale_wrong_token_rejected_close_1008_never_authenticates() {
    let bad_tokens = [
        "wrong-token",
        "nem-138-session-tokeX", // same length, one char off
        "nem-138-session-token-extra",
        "",
        "a",
    ];
    for bad in bad_tokens {
        let mut s = fresh_session();
        let out = s.handle_text(&format!(r#"{{"type":"auth","authToken":"{bad}"}}"#));
        assert!(!s.is_authenticated(), "token={bad}");
        assert_eq!(s.state(), SessionState::AwaitingAuth, "token={bad}");
        let close = out.close.as_ref().expect("wrong token must close");
        assert_eq!(close.code, CLOSE_POLICY_VIOLATION, "token={bad}");
        let v = &parse_replies(&out)[0];
        assert_eq!(v["error"]["code"], "invalid_token", "token={bad}");
        // Exactly one reply + close, no events.
        assert_eq!(out.replies.len(), 1, "token={bad}");
        assert!(out.events.is_empty(), "token={bad}");
    }
}

/// Wrong token via the server-runtime mirror shape is also rejected.
#[test]
fn wrong_token_server_runtime_shape_rejected() {
    let mut s = fresh_session();
    let out = s.handle_text(r#"{"type":"module:authenticate","data":{"token":"stale-token"}}"#);
    assert!(!s.is_authenticated());
    let close = out
        .close
        .as_ref()
        .expect("server-runtime wrong token must close");
    assert_eq!(close.code, CLOSE_POLICY_VIOLATION);
    let v = &parse_replies(&out)[0];
    assert_eq!(v["error"]["code"], "invalid_token");
}

/// Clean session teardown: after successful auth the session stays open for
/// well-formed messages, and a pre-auth failure leaves the connection in a
/// fully closed state with a deterministic close frame and no leaked frames.
#[test]
fn clean_session_teardown_deterministic_close_and_no_frame_leak() {
    // Successful auth: no close, authenticated, one reply.
    let mut s = fresh_session();
    let out = s.handle_text(r#"{"type":"auth","authToken":"nem-138-session-token"}"#);
    assert!(out.close.is_none());
    assert!(out.events.is_empty());
    assert_eq!(out.replies.len(), 1);
    assert!(s.is_authenticated());

    // Post-auth malformed JSON stays open with a typed error (no close).
    let out = s.handle_text("{not json");
    assert!(out.close.is_none());
    assert!(s.is_authenticated());
    assert_eq!(parse_replies(&out)[0]["error"]["code"], "bad_message");

    // A fresh session that fails auth closes exactly once with 1008 and drains
    // nothing on a subsequent poll.
    let mut s2 = fresh_session();
    let out2 = s2.handle_text(r#"{"type":"auth","authToken":"nope"}"#);
    let close = out2.close.expect("teardown must close");
    assert_eq!(
        close,
        CloseInfo {
            code: 1008,
            reason: "authentication failed".to_string()
        }
    );
    assert!(!s2.is_authenticated());
    let polled = s2.poll_outcome();
    assert!(polled.replies.is_empty() && polled.events.is_empty() && polled.close.is_none());
    assert!(s2.drain_events().is_empty());
}
