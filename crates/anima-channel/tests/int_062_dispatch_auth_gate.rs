// SPDX-License-Identifier: MIT

//! Deterministic integration tests for `anima_channel`'s RPC dispatcher:
//! auth gating (pre-auth rejection, post-auth acceptance), trust tiers
//! (authenticated vs unauthenticated session state; both auth handshake
//! shapes reach the authenticated tier), unknown-verb error codes, and id
//! correlation through replies.
//!
//! Only the public API is exercised.

use anima_channel::dispatch::{RpcContext, RpcError, RpcRegistry};
use anima_channel::session::{CloseInfo, Session, SessionOutcome, CLOSE_POLICY_VIOLATION};
use anima_channel::wire::{GatewayAuthReply, GatewayConfigReply};
use serde_json::json;

const TOKEN: &str = "dispatch-auth-gate-test-token-123";

fn new_session() -> Session {
    Session::new(TOKEN.to_string())
}

/// Authenticate with the simple handshake shape and return the session in
/// the authenticated trust tier.
fn authenticated_session() -> Session {
    let mut s = new_session();
    let out = s.handle_text(r#"{"type":"auth","authToken":"dispatch-auth-gate-test-token-123"}"#);
    assert!(out.close.is_none());
    assert!(s.is_authenticated());
    s
}

fn outcome_replies(outcome: &SessionOutcome) -> Vec<serde_json::Value> {
    outcome
        .replies
        .iter()
        .map(|r| serde_json::from_str(r).unwrap())
        .collect::<Vec<_>>()
}

#[test]
fn pre_auth_rpc_is_rejected_with_auth_required_and_close_1008() {
    let mut s = new_session();
    let out = s.handle_text(r#"{"type":"rpc","action":"runtime.ping","payload":{}}"#);
    assert!(!s.is_authenticated());
    assert_eq!(
        out.close,
        Some(CloseInfo {
            code: CLOSE_POLICY_VIOLATION,
            reason: "authentication failed".to_string(),
        })
    );
    let replies = outcome_replies(&out);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["error"]["code"], "auth_required");
}

#[test]
fn post_auth_runtime_ping_succeeds_with_pong_and_uptime() {
    let mut s = authenticated_session();
    let out = s.handle_text(r#"{"type":"rpc","action":"runtime.ping","payload":{}}"#);
    assert!(out.close.is_none());
    let replies = outcome_replies(&out);
    assert_eq!(replies.len(), 1);
    let data = &replies[0]["data"];
    assert_eq!(data["pong"], json!(true));
    assert!(data["time"].as_u64().unwrap() > 0);
    assert!(data["uptimeSeconds"].as_u64().unwrap() < 60);
}

#[test]
fn both_auth_shapes_reach_authenticated_trust_tier() {
    // Simple shape.
    let mut s = new_session();
    let out = s.handle_text(r#"{"type":"auth","authToken":"dispatch-auth-gate-test-token-123"}"#);
    assert!(out.close.is_none());
    assert!(s.is_authenticated());

    // Server-runtime mirror shape also reaches the authenticated tier.
    let mut s2 = new_session();
    let out2 = s2.handle_text(
        r#"{"type":"module:authenticate","data":{"token":"dispatch-auth-gate-test-token-123"}}"#,
    );
    assert!(out2.close.is_none());
    assert!(s2.is_authenticated());

    // Both tiers accept RPCs.
    for sess in [&mut s, &mut s2] {
        let out = sess.handle_text(r#"{"type":"rpc","action":"gateway.auth","payload":{}}"#);
        let replies = outcome_replies(&out);
        assert_eq!(replies[0]["ok"], json!(true));
        assert_eq!(replies[0]["data"]["authenticated"], json!(true));
    }
}

#[test]
fn unknown_method_returns_typed_rpc_unknown_method() {
    let ctx = RpcContext::new("127.0.0.1", 6121);
    let handlers = std::sync::Arc::new(anima_channel::dispatch::RendererHandlers::new());
    let err = RpcRegistry::dispatch(&ctx, "stage.move", &json!({}), &handlers).unwrap_err();
    assert_eq!(err.code(), "rpc_unknown_method");
    assert!(err.message().contains("stage.move"));
    assert_eq!(
        RpcError::unknown_method("nope.such.method").code(),
        "rpc_unknown_method"
    );
}

#[test]
fn unregistered_renderer_method_returns_rpc_not_implemented() {
    let ctx = RpcContext::new("127.0.0.1", 6121);
    let handlers = std::sync::Arc::new(anima_channel::dispatch::RendererHandlers::new());
    for action in [
        "renderer.getModels",
        "renderer.dispatch",
        "renderer.whatever",
    ] {
        let err = RpcRegistry::dispatch(&ctx, action, &json!({}), &handlers).unwrap_err();
        assert_eq!(err.code(), "rpc_not_implemented", "action {action}");
        assert!(err.message().contains(action));
    }
    // Bare "renderer." with an empty sub-method is also not implemented.
    let err = RpcRegistry::dispatch(&ctx, "renderer.", &json!({}), &handlers).unwrap_err();
    assert_eq!(err.code(), "rpc_not_implemented");
}

#[test]
fn rpc_id_echoed_verbatim_string_through_session_reply() {
    let mut s = authenticated_session();
    let out = s
        .handle_text(r#"{"type":"rpc","action":"runtime.ping","payload":{},"id":"client-msg-42"}"#);
    let replies = outcome_replies(&out);
    assert_eq!(replies[0]["ok"], json!(true));
    assert_eq!(replies[0]["id"], json!("client-msg-42"));
}

#[test]
fn rpc_id_echoed_verbatim_number_through_session_reply() {
    let mut s = authenticated_session();
    let out = s.handle_text(r#"{"type":"rpc","action":"runtime.status","id":7}"#);
    let replies = outcome_replies(&out);
    assert_eq!(replies[0]["ok"], json!(true));
    assert_eq!(replies[0]["id"], json!(7));
}

#[test]
fn rpc_id_echoed_verbatim_object_through_session_reply() {
    let mut s = authenticated_session();
    let out =
        s.handle_text(r#"{"type":"rpc","action":"gateway.auth","id":{"turn":3,"actor":"daemon"}}"#);
    let replies = outcome_replies(&out);
    assert_eq!(replies[0]["ok"], json!(true));
    assert_eq!(replies[0]["id"], json!({"turn": 3, "actor": "daemon"}));
}

#[test]
fn rpc_id_omitted_when_client_sends_none() {
    let mut s = authenticated_session();
    let out = s.handle_text(r#"{"type":"rpc","action":"gateway.auth","payload":{}}"#);
    let replies = outcome_replies(&out);
    assert_eq!(replies[0]["ok"], json!(true));
    assert!(replies[0].get("id").is_none() || replies[0]["id"].is_null());
}

#[test]
fn gateway_config_reply_never_leaks_auth_token() {
    let ctx = RpcContext::new("127.0.0.1", 6121);
    let handlers = std::sync::Arc::new(anima_channel::dispatch::RendererHandlers::new());
    let out = RpcRegistry::dispatch(&ctx, "gateway.config", &json!({}), &handlers).unwrap();
    let reply: GatewayConfigReply = serde_json::from_value(out).unwrap();
    assert_eq!(reply.hostname, "127.0.0.1");
    assert_eq!(reply.port, 6121);
    let raw = serde_json::to_value(&reply).unwrap();
    let obj = raw.as_object().unwrap();
    assert!(!obj.contains_key("authToken"));
    assert!(!obj.contains_key("auth_token"));
    assert_eq!(obj.len(), 2);
}

#[test]
fn gateway_auth_reply_shape() {
    let ctx = RpcContext::new("127.0.0.1", 6121);
    let handlers = std::sync::Arc::new(anima_channel::dispatch::RendererHandlers::new());
    let out = RpcRegistry::dispatch(&ctx, "gateway.auth", &json!({}), &handlers).unwrap();
    let reply: GatewayAuthReply = serde_json::from_value(out).unwrap();
    assert!(reply.authenticated);
    assert!(reply.session_started_ms > 0);
    let raw = serde_json::to_value(&reply).unwrap();
    assert_eq!(raw["authenticated"], json!(true));
    assert!(raw["sessionStartedMs"].as_u64().unwrap() > 0);
}

#[test]
fn non_object_payload_returns_rpc_bad_payload_before_handler_runs() {
    let ctx = RpcContext::new("127.0.0.1", 6121);
    let handlers = std::sync::Arc::new(anima_channel::dispatch::RendererHandlers::new());
    for payload in [json!(5), json!("text"), json!(true), json!([1, 2])] {
        let err = RpcRegistry::dispatch(&ctx, "runtime.ping", &payload, &handlers).unwrap_err();
        assert_eq!(err.code(), "rpc_bad_payload", "payload {payload}");
    }
    // Null and object payloads are accepted.
    for payload in [serde_json::Value::Null, json!({}), json!({"verbose": true})] {
        assert!(
            RpcRegistry::dispatch(&ctx, "runtime.ping", &payload, &handlers).is_ok(),
            "payload {payload}"
        );
    }
}
