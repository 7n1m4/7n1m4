// SPDX-License-Identifier: MIT

//! Integration tests for edge cases of [`crate::registry`].
//!
//! Covers agent registration/lookup, stale-handle detection, duplicate/missing
//! session IDs, and registry teardown. Mock agents are spawned from the test
//! binary itself (fake subprocesses), never real agent processes.

use std::io::{self, BufRead, Write};
use std::time::Duration;

use anima_acp::{
    AcpAgentSpec, AcpClientRegistry, AcpError, CloseSessionResult, DeleteSessionResult,
    PromptDecision, RegistryErrorOrAcp, SessionConfigValue, StopReason,
};
use serde_json::{json, Value};

const MODE: &str = "ANIMA_ACP_REGISTRY_NEM112_MODE";
const SUFFIX: &str = "ANIMA_ACP_REGISTRY_NEM112_SUFFIX";

fn send(message: Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{message}").unwrap();
    out.flush().unwrap();
}

fn mock_agent(mode: &str) {
    // Separate libtest's preamble from the first JSON record.
    println!();
    let session_id = format!("sess-{}", std::env::var(SUFFIX).unwrap());
    let sessions = mode == "sessions";
    for msg in io::stdin()
        .lock()
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap())
    {
        let id = &msg["id"];
        let sid = &msg["params"]["sessionId"];
        let method = msg["method"].as_str().unwrap_or_default();
        let result = match method {
            "initialize" => {
                let caps = if sessions {
                    json!({"list": {}, "delete": {}, "resume": {}, "close": {}, "additionalDirectories": {}})
                } else {
                    json!({"close": {}})
                };
                json!({
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "loadSession": true,
                        "promptCapabilities": {"image": false, "audio": false, "embeddedContext": false},
                        "mcpCapabilities": {"http": true, "sse": false},
                        "sessionCapabilities": caps,
                    },
                    "authMethods": [],
                    "agentInfo": {"name": "mock-agent", "version": "0.0.1"},
                })
            }
            "session/new" => json!({"sessionId": session_id}),
            "session/prompt" => {
                send(json!({
                    "jsonrpc": "2.0", "method": "session/update",
                    "params": {"sessionId": sid, "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "hello"},
                    }},
                }));
                json!({"stopReason": "end_turn"})
            }
            "session/cancel" => continue,
            "session/close" => json!({}),
            "session/delete" => json!({}),
            "session/load" if sessions => {
                send(json!({
                    "jsonrpc": "2.0", "method": "session/update",
                    "params": {"sessionId": sid, "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "replayed"},
                    }},
                }));
                json!({
                    "modes": {"currentModeId": "default", "availableModes": [{"id": "default", "name": "Default"}]},
                    "configOptions": [],
                })
            }
            "session/resume" if sessions => json!({
                "modes": {"currentModeId": "default", "availableModes": [{"id": "default", "name": "Default"}]},
                "configOptions": [],
            }),
            "session/set_mode" if sessions => json!({}),
            "session/set_config_option" if sessions => json!({"configOptions": []}),
            _ => {
                if !id.is_null() {
                    send(
                        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "mock: unsupported"}}),
                    );
                }
                continue;
            }
        };
        send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }
}

fn mock_spec(mode: &str, suffix: &str) -> AcpAgentSpec {
    let mut spec = AcpAgentSpec::new(
        std::env::current_exe().unwrap().to_str().unwrap(),
        vec![
            "--exact".into(),
            "nem_112_acp_registry_mock_agent_entry".into(),
            "--quiet".into(),
            "--nocapture".into(),
        ],
    );
    spec.env = Some(vec![
        (MODE.into(), mode.into()),
        (SUFFIX.into(), suffix.into()),
    ]);
    spec.request_timeout = Duration::from_secs(5);
    spec.prompt_timeout = Duration::from_secs(5);
    spec
}

/// Mock agent entry point: when `ANIMA_ACP_REGISTRY_NEM112_MODE` is set, this
/// test function runs the mock agent loop instead of test assertions.
#[test]
fn nem_112_acp_registry_mock_agent_entry() {
    if let Ok(mode) = std::env::var(MODE) {
        mock_agent(&mode);
    }
}

fn expect_unknown(err: &RegistryErrorOrAcp, session_id: &str) {
    assert!(
        matches!(err, RegistryErrorOrAcp::UnknownSession(id) if id == session_id),
        "expected UnknownSession(`{session_id}`), got {err:?}"
    );
}

fn expect_registry_err<T>(result: Result<T, RegistryErrorOrAcp>, session_id: &str) {
    let err = result.err().expect("expected a registry error");
    expect_unknown(&err, session_id);
}

#[test]
fn create_session_registers_and_routes_prompt_through_registry() {
    let registry = AcpClientRegistry::new();
    let session = registry
        .create_session(&mock_spec("basic", "a"), None)
        .expect("create_session must succeed");
    assert_eq!(session, "sess-a");

    // Lookup returns the owning live client.
    let _client = registry
        .client_for(&session)
        .expect("client_for must find the registered session");

    // Prompt routes to the owning client's agent.
    let result = registry
        .prompt(&session, "say hello")
        .expect("prompt must route to the registered client");
    assert_eq!(result.session_id, session);
    assert_eq!(result.final_text, "hello");
    assert_eq!(result.stop_reason, StopReason::EndTurn);

    // Close drops the handle.
    let close = registry
        .close_session(&session)
        .expect("close_session must succeed");
    assert_eq!(close, CloseSessionResult::AgentAcknowledged);

    // Handle is now stale: lookup and prompt fail.
    expect_unknown(
        &registry
            .client_for(&session)
            .err()
            .expect("client_for must fail after close"),
        &session,
    );
    expect_registry_err(registry.prompt(&session, "hi"), &session);

    registry.clear();
}

#[test]
fn close_session_drops_handle_making_it_stale() {
    let registry = AcpClientRegistry::new();
    let session = registry
        .create_session(&mock_spec("basic", "b"), None)
        .expect("create_session must succeed");

    // Close succeeds and removes the handle mapping.
    let close = registry
        .close_session(&session)
        .expect("close_session must succeed");
    assert_eq!(close, CloseSessionResult::AgentAcknowledged);

    // Every registry verb on the closed session reports UnknownSession.
    expect_registry_err(registry.client_for(&session), &session);
    expect_registry_err(registry.prompt(&session, "hi"), &session);
    expect_registry_err(registry.cancel(&session), &session);
    expect_registry_err(registry.set_mode(&session, "plan"), &session);
    expect_registry_err(
        registry.set_config_option(
            &session,
            "model",
            &SessionConfigValue::ValueId("fast".into()),
        ),
        &session,
    );

    // close/delete on an already-closed session fail too (handle is gone).
    expect_registry_err(registry.close_session(&session), &session);
    expect_registry_err(registry.delete_session(&session), &session);

    registry.clear();
}

#[test]
fn delete_session_drops_handle_making_it_stale() {
    let registry = AcpClientRegistry::new();
    let session = registry
        .create_session(&mock_spec("sessions", "c"), None)
        .expect("create_session must succeed");

    // Delete succeeds and removes the handle mapping.
    let del = registry
        .delete_session(&session)
        .expect("delete_session must succeed");
    assert_eq!(del, DeleteSessionResult::AgentAcknowledged);

    // Handle is now stale.
    expect_registry_err(registry.client_for(&session), &session);
    expect_registry_err(registry.prompt(&session, "hi"), &session);

    registry.clear();
}

#[test]
fn unknown_session_rejected_by_every_registry_verb() {
    let registry = AcpClientRegistry::new();

    // No sessions are registered; every verb reports UnknownSession with the
    // requested handle preserved verbatim.
    expect_registry_err(registry.client_for("no-such-session"), "no-such-session");
    expect_registry_err(registry.prompt("no-such-session", "hi"), "no-such-session");
    expect_registry_err(registry.cancel("no-such-session"), "no-such-session");
    expect_registry_err(
        registry.load_session("no-such-session", None),
        "no-such-session",
    );
    expect_registry_err(
        registry.resume_session("no-such-session", None),
        "no-such-session",
    );
    expect_registry_err(registry.close_session("no-such-session"), "no-such-session");
    expect_registry_err(
        registry.delete_session("no-such-session"),
        "no-such-session",
    );
    expect_registry_err(
        registry.set_mode("no-such-session", "plan"),
        "no-such-session",
    );
    expect_registry_err(
        registry.set_config_option(
            "no-such-session",
            "model",
            &SessionConfigValue::ValueId("fast".into()),
        ),
        "no-such-session",
    );

    // Display format includes the handle.
    let err = registry
        .client_for("no-such-session")
        .err()
        .expect("client_for must fail");
    assert_eq!(
        err.to_string(),
        "no live ACP client owns session `no-such-session`"
    );

    // Error implements std::error::Error with no source.
    let err = registry
        .client_for("no-such-session")
        .err()
        .expect("client_for must fail");
    assert!(std::error::Error::source(&err).is_none());
}

#[test]
fn clear_drops_all_session_and_agent_mappings_preserves_sequence() {
    let registry = AcpClientRegistry::new();

    // Register two agents, each with a session.
    let session_a = registry
        .create_session(&mock_spec("basic", "d1"), None)
        .expect("create A");
    let session_b = registry
        .create_session(&mock_spec("basic", "d2"), None)
        .expect("create B");
    assert_ne!(session_a, session_b);

    // Both sessions are live before clear.
    registry.client_for(&session_a).expect("A is live");
    registry.client_for(&session_b).expect("B is live");

    // Clear drops every mapping. The sequence counter is kept (not reset).
    registry.clear();

    // All sessions are now unknown.
    expect_registry_err(registry.client_for(&session_a), &session_a);
    expect_registry_err(registry.client_for(&session_b), &session_b);

    // Sequence counter is not reset: seq 1 and 2 were consumed, so a
    // forwarded id for seq 1 targets a no-longer-registered agent.
    let err = registry
        .answer_permission("acp-agent1:opaque", PromptDecision::Reject)
        .expect_err("seq 1 unknown after clear");
    assert!(
        matches!(&err, AcpError::UnknownPermissionRequest(id) if id == "acp-agent1:opaque"),
        "err={err:?}"
    );

    // A fresh agent can still be registered after clear (seq keeps advancing).
    let session_c = registry
        .create_session(&mock_spec("basic", "d3"), None)
        .expect("create C after clear");
    registry.client_for(&session_c).expect("C is live");
    registry.close_session(&session_c).expect("close C");

    registry.clear();
}

#[test]
fn take_permission_events_can_only_be_taken_once() {
    let registry = AcpClientRegistry::new();

    // The receiver exists from new() even before any agent is registered.
    let events = registry
        .take_permission_events()
        .expect("receiver exists before any spawn");

    // Second take returns None: the embedder owns it from then on.
    assert!(registry.take_permission_events().is_none());

    // Dropping the receiver does not revive it.
    drop(events);
    assert!(registry.take_permission_events().is_none());

    // Spawning agents does not create a new receiver.
    let _client = registry
        .spawn(&mock_spec("basic", "e"))
        .expect("spawn must succeed");
    assert!(registry.take_permission_events().is_none());

    registry.clear();
}
