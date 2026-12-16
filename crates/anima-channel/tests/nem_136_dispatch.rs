// SPDX-License-Identifier: MIT

//! Deterministic integration tests for the public `dispatch` surface.
//!
//! Only public crate exports are exercised — no `#[cfg(test)]` internals and
//! no `pub(crate)` items.

use std::sync::Arc;

use anima_channel::{RpcContext, RpcRegistry, RendererHandlers, Session, SessionOutcome};
use serde_json::{json, Value};

fn ctx() -> RpcContext {
    RpcContext::new("127.0.0.1", 6121)
}

fn empty_handlers() -> Arc<RendererHandlers> {
    Arc::new(RendererHandlers::new())
}

fn reply_of(out: &SessionOutcome) -> Value {
    assert_eq!(out.replies.len(), 1, "expected exactly one reply");
    serde_json::from_str(&out.replies[0]).expect("reply is valid JSON")
}

#[test]
fn unknown_action_returns_rpc_unknown_method() {
    let err = RpcRegistry::dispatch(&ctx(), "stage.move", &json!({}), &empty_handlers())
        .unwrap_err();
    assert_eq!(err.code(), "rpc_unknown_method");
    assert!(err.message().contains("stage.move"));
}

#[test]
fn unknown_action_echoes_id_verbatim() {
    let mut s = Session::new("test-token-123".to_string());
    s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
    let out = s.handle_text(
        r#"{"type":"rpc","action":"stage.move","payload":{"x":1},"id":7}"#,
    );
    let reply = reply_of(&out);
    assert_eq!(reply["ok"], json!(false));
    assert_eq!(reply["error"]["code"], json!("rpc_unknown_method"));
    assert_eq!(reply["id"], json!(7));
}

#[test]
fn disabled_actions_gate_maps_to_actions_disabled() {
    let mut handlers = RendererHandlers::new();
    handlers.insert(
        "notify".to_string(),
        Box::new(|_method: &str, _payload: &Value| {
            Err("actions-disabled: gateway actions are off".to_string())
        }),
    );
    let handlers = Arc::new(handlers);
    let err = RpcRegistry::dispatch(&ctx(), "renderer.notify", &json!({}), &handlers)
        .unwrap_err();
    assert_eq!(err.code(), "rpc_actions_disabled");
    assert_eq!(
        err.message(),
        "gateway actions are disabled (set allowActions=true to enable)"
    );
}

#[test]
fn allowlist_enforcement_matches_methods_table() {
    assert_eq!(
        RpcRegistry::METHODS,
        &[
            "runtime.ping",
            "runtime.status",
            "gateway.config",
            "gateway.auth",
            "event.subscribe",
            "event.unsubscribe",
        ]
    );
    // A non-allowlisted, non-renderer action is rejected as unknown.
    let err = RpcRegistry::dispatch(&ctx(), "core.status", &json!({}), &empty_handlers())
        .unwrap_err();
    assert_eq!(err.code(), "rpc_unknown_method");
    assert!(err.message().contains("core.status"));
}

#[test]
fn correlation_id_echoed_verbatim_on_success() {
    let mut s = Session::new("test-token-123".to_string());
    s.handle_text(r#"{"type":"auth","authToken":"test-token-123"}"#);
    let out = s.handle_text(r#"{"type":"rpc","action":"runtime.ping","payload":{},"id":"req-42"}"#);
    let reply = reply_of(&out);
    assert_eq!(reply["ok"], json!(true));
    assert_eq!(reply["id"], json!("req-42"));
    assert_eq!(reply["data"]["pong"], json!(true));
}

#[test]
fn unregistered_renderer_method_is_not_implemented() {
    let err = RpcRegistry::dispatch(
        &ctx(),
        "renderer.getModels",
        &json!({}),
        &empty_handlers(),
    )
    .unwrap_err();
    assert_eq!(err.code(), "rpc_not_implemented");
}
