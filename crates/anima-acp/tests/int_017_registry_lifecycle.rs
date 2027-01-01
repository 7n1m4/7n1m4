// SPDX-License-Identifier: MIT

//! Integration tests covering the ACP client registry lifecycle:
//! multi-session registration, permission allow/reject/timeout resolution,
//! stale/unknown session handle rejection, concurrent permission queues,
//! and clean shutdown/removal.

use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::time::Duration;

use anima_acp::{
    AcpAgentSpec, AcpClientRegistry, AcpError, CloseSessionResult, DeleteSessionResult,
    PromptDecision, RegistryErrorOrAcp,
};

use serde_json::{json, Value};

const MODE: &str = "ANIMA_ACP_INT_017_MODE";
const SUFFIX: &str = "ANIMA_ACP_INT_017_SUFFIX";

fn send(message: Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{message}").unwrap();
    out.flush().unwrap();
}

fn chunk(session: &Value, text: &str) {
    send(json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": session, "update": {
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": text},
        }},
    }));
}

fn permission_request(session: &Value) {
    send(json!({
        "jsonrpc": "2.0", "id": 9001, "method": "session/request_permission",
        "params": {
            "sessionId": session,
            "toolCall": {"toolCallId": "tc-1", "title": "Edit file", "kind": "write", "status": "pending"},
            "options": [
                {"optionId": "allow-1", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "reject-1", "name": "Reject once", "kind": "reject_once"},
            ],
        },
    }));
}

/// Child-process mock ACP agent. When `MODE` is set, the test binary acts as
/// a stdio JSON-RPC agent for the child process spawned by a test.
fn mock_agent(mode: &str, suffix: &str) {
    // Separate libtest's preamble from the first JSON record.
    println!();
    let session_id = format!("sess-{suffix}");
    let mut messages = io::stdin()
        .lock()
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap());
    while let Some(msg) = messages.next() {
        let id = &msg["id"];
        let sid = &msg["params"]["sessionId"];
        let result = match msg["method"].as_str().unwrap_or_default() {
            "initialize" => json!({
                "protocolVersion": 1,
                "agentCapabilities": {},
                "authMethods": [],
            }),
            "session/new" => json!({"sessionId": session_id}),
            "session/prompt" => {
                if mode == "perm_read" || mode == "perm_write" {
                    permission_request(sid);
                    let Some(reply) = messages.next() else {
                        return;
                    };
                    let choice = reply["result"]["outcome"]["optionId"].as_str();
                    chunk(sid, choice.unwrap_or("cancelled"));
                } else {
                    chunk(sid, "Hello ");
                    chunk(sid, "world");
                }
                json!({"stopReason": "end_turn"})
            }
            "session/cancel" => continue,
            "session/close" => json!({}),
            "session/delete" => json!({}),
            _ => {
                if !id.is_null() {
                    send(json!({"jsonrpc": "2.0", "id": id, "error": {
                        "code": -32601, "message": "mock: unsupported method",
                    }}));
                }
                continue;
            }
        };
        send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }
}

#[test]
fn int_017_mock_agent_entry() {
    // Mock agent entry point for child processes spawned with --exact.
    // Runs the stdio mock when MODE is set; otherwise a no-op pass.
    if let Ok(mode) = std::env::var(MODE) {
        let suffix = std::env::var(SUFFIX).unwrap_or_else(|_| "1".into());
        mock_agent(&mode, &suffix);
    }
}

fn mock_spec(mode: &str, suffix: &str) -> AcpAgentSpec {
    let mut spec = AcpAgentSpec::new(
        std::env::current_exe().unwrap().to_str().unwrap(),
        vec![
            "--exact".into(),
            "int_017_mock_agent_entry".into(),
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

fn create_session(registry: &AcpClientRegistry, mode: &str, suffix: &str) -> String {
    let spec = mock_spec(mode, suffix);
    registry
        .create_session(&spec, None)
        .expect("create_session failed")
}

#[test]
fn multi_session_registration_routes_to_owning_clients() {
    let registry = AcpClientRegistry::new();
    let s1 = create_session(&registry, "basic", "one");
    let s2 = create_session(&registry, "basic", "two");
    let s3 = create_session(&registry, "basic", "three");

    assert_ne!(s1, s2);
    assert_ne!(s2, s3);
    assert_ne!(s1, s3);

    assert!(registry.client_for(&s1).is_ok());
    assert!(registry.client_for(&s2).is_ok());
    assert!(registry.client_for(&s3).is_ok());

    let r1 = registry.prompt(&s1, "hi").expect("prompt s1");
    let r2 = registry.prompt(&s2, "hi").expect("prompt s2");
    let r3 = registry.prompt(&s3, "hi").expect("prompt s3");
    assert_eq!(r1.final_text, "Hello world");
    assert_eq!(r2.final_text, "Hello world");
    assert_eq!(r3.final_text, "Hello world");

    assert!(registry.close_session(&s1).is_ok());
    assert!(registry.client_for(&s1).is_err());
    assert!(registry.client_for(&s2).is_ok());
    assert!(registry.client_for(&s3).is_ok());

    registry.clear();
}

#[test]
fn permission_allow_once_delivered_via_registry() {
    let registry = Arc::new(AcpClientRegistry::new());
    let session = create_session(&registry, "perm_write", "allow");
    let events = registry
        .take_permission_events()
        .expect("permission receiver");

    let answering = {
        let registry = Arc::clone(&registry);
        std::thread::spawn(move || {
            let request = events
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for permission event");
            registry
                .answer_permission(&request.request_id, PromptDecision::AllowOnce)
                .expect("answer_permission failed");
            request
        })
    };

    let result = registry
        .prompt(&session, "please edit")
        .expect("prompt failed");
    let _request = answering.join().expect("answering thread panicked");

    assert_eq!(result.final_text, "allow-1");
    registry.clear();
}

#[test]
fn permission_reject_delivered_via_registry() {
    let registry = Arc::new(AcpClientRegistry::new());
    let session = create_session(&registry, "perm_write", "reject");
    let events = registry
        .take_permission_events()
        .expect("permission receiver");

    let answering = {
        let registry = Arc::clone(&registry);
        std::thread::spawn(move || {
            let request = events
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for permission event");
            registry
                .answer_permission(&request.request_id, PromptDecision::Reject)
                .expect("answer_permission failed");
            request
        })
    };

    let result = registry
        .prompt(&session, "please edit")
        .expect("prompt failed");
    let _request = answering.join().expect("answering thread panicked");

    assert_eq!(result.final_text, "reject-1");
    registry.clear();
}

#[test]
fn unknown_session_handle_rejected() {
    let registry = AcpClientRegistry::new();

    assert!(matches!(
        registry.prompt("no-such-session", "hi"),
        Err(RegistryErrorOrAcp::UnknownSession(id)) if id == "no-such-session"
    ));
    assert!(matches!(
        registry.cancel("no-such-session"),
        Err(RegistryErrorOrAcp::UnknownSession(id)) if id == "no-such-session"
    ));
    assert!(matches!(
        registry.close_session("no-such-session"),
        Err(RegistryErrorOrAcp::UnknownSession(id)) if id == "no-such-session"
    ));
    assert!(matches!(
        registry.delete_session("no-such-session"),
        Err(RegistryErrorOrAcp::UnknownSession(id)) if id == "no-such-session"
    ));
    assert!(matches!(
        registry.client_for("no-such-session"),
        Err(RegistryErrorOrAcp::UnknownSession(id)) if id == "no-such-session"
    ));

    for reported in [
        "9001",
        "acp-agentx:acp-perm-7",
        "acp-agent1:",
        "acp-agent999:opaque",
    ] {
        let err = registry
            .answer_permission(reported, PromptDecision::Reject)
            .expect_err("unknown forwarded id must be rejected");
        assert!(
            matches!(&err, AcpError::UnknownPermissionRequest(id) if id == reported),
            "reported={reported} err={err:?}"
        );
    }
}

#[test]
fn stale_forwarded_permission_id_rejected() {
    let registry = Arc::new(AcpClientRegistry::new());
    let session = create_session(&registry, "perm_write", "stale");
    let events = registry
        .take_permission_events()
        .expect("permission receiver");

    let answering = {
        let registry = Arc::clone(&registry);
        std::thread::spawn(move || {
            let request = events
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for permission event");
            registry
                .answer_permission(&request.request_id, PromptDecision::AllowOnce)
                .expect("first answer failed");
            request.request_id
        })
    };

    let result = registry
        .prompt(&session, "please edit")
        .expect("prompt failed");
    let first_id = answering.join().expect("answering thread panicked");
    assert_eq!(result.final_text, "allow-1");

    let err = registry
        .answer_permission(&first_id, PromptDecision::Reject)
        .expect_err("stale forwarded id must be rejected");
    assert!(
        matches!(&err, AcpError::UnknownPermissionRequest(id) if id == &first_id),
        "stale id {first_id} err={err:?}"
    );

    registry.clear();
}

#[test]
fn concurrent_permission_queues_different_sessions() {
    let registry = Arc::new(AcpClientRegistry::new());
    let session_a = create_session(&registry, "perm_write", "conc-a");
    let session_b = create_session(&registry, "perm_write", "conc-b");
    let events = registry
        .take_permission_events()
        .expect("permission receiver");

    let prompt_on = |registry: &Arc<AcpClientRegistry>, session: &str, text: &str| {
        let registry = Arc::clone(registry);
        let session = session.to_string();
        let text = text.to_string();
        std::thread::spawn(move || registry.prompt(&session, &text))
    };
    let pa = prompt_on(&registry, &session_a, "edit A");
    let pb = prompt_on(&registry, &session_b, "edit B");

    let mut forwarded = Vec::new();
    for _ in 0..2 {
        forwarded.push(
            events
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for forwarded permission request"),
        );
    }
    assert_ne!(forwarded[0].request_id, forwarded[1].request_id);
    assert!(
        forwarded.iter().any(|r| r.session_id == session_a)
            && forwarded.iter().any(|r| r.session_id == session_b)
    );

    for request in forwarded.iter().rev() {
        let decision = if request.session_id == session_a {
            PromptDecision::AllowOnce
        } else {
            PromptDecision::Reject
        };
        registry
            .answer_permission(&request.request_id, decision)
            .expect("answer_permission failed");
    }

    let ra = pa
        .join()
        .expect("prompt A panicked")
        .expect("prompt A failed");
    let rb = pb
        .join()
        .expect("prompt B panicked")
        .expect("prompt B failed");
    assert_eq!(ra.final_text, "allow-1", "A got its own decision");
    assert_eq!(rb.final_text, "reject-1", "B got its own decision");

    registry.clear();
}

#[test]
fn permission_timeout_resolution() {
    let mut spec = mock_spec("perm_write", "timeout");
    spec.prompt_timeout = Duration::from_secs(2);
    let registry = Arc::new(AcpClientRegistry::new());
    let session = registry
        .create_session(&spec, None)
        .expect("create_session failed");

    let registry_holder = Arc::clone(&registry);
    let session_clone = session.clone();
    let holder = std::thread::spawn(move || registry_holder.prompt(&session_clone, "please edit"));

    let events = registry
        .take_permission_events()
        .expect("permission receiver");
    let _request = events
        .recv_timeout(Duration::from_secs(5))
        .expect("timed out waiting for permission event");

    let result = holder.join().expect("prompt thread panicked");
    assert!(
        matches!(
            &result,
            Err(RegistryErrorOrAcp::Acp(AcpError::Timeout { .. }))
        ),
        "prompt must time out waiting for permission answer, got {result:?}"
    );

    assert!(registry.client_for(&session).is_ok());
    registry.clear();
}

#[test]
fn clean_close_removes_handle() {
    let registry = AcpClientRegistry::new();
    let session = create_session(&registry, "basic", "close");

    assert!(registry.client_for(&session).is_ok());
    let closed = registry
        .close_session(&session)
        .expect("close_session failed");
    assert_eq!(closed, CloseSessionResult::AgentAcknowledged);

    assert!(registry.client_for(&session).is_err());
    assert!(matches!(
        registry.prompt(&session, "hi"),
        Err(RegistryErrorOrAcp::UnknownSession(_))
    ));
    assert!(matches!(
        registry.cancel(&session),
        Err(RegistryErrorOrAcp::UnknownSession(_))
    ));
    assert!(matches!(
        registry.close_session(&session),
        Err(RegistryErrorOrAcp::UnknownSession(_))
    ));
    assert!(matches!(
        registry.delete_session(&session),
        Err(RegistryErrorOrAcp::UnknownSession(_))
    ));

    registry.clear();
}

#[test]
fn clean_delete_removes_handle() {
    let registry = AcpClientRegistry::new();
    let session = create_session(&registry, "basic", "delete");

    assert!(registry.client_for(&session).is_ok());
    let outcome = registry
        .delete_session(&session)
        .expect("delete_session failed");
    assert_eq!(outcome, DeleteSessionResult::AgentAcknowledged);

    assert!(registry.client_for(&session).is_err());
    assert!(matches!(
        registry.prompt(&session, "hi"),
        Err(RegistryErrorOrAcp::UnknownSession(_))
    ));

    registry.clear();
}

#[test]
fn clear_removes_all_sessions() {
    let registry = AcpClientRegistry::new();
    let s1 = create_session(&registry, "basic", "clear1");
    let s2 = create_session(&registry, "basic", "clear2");

    assert!(registry.client_for(&s1).is_ok());
    assert!(registry.client_for(&s2).is_ok());

    registry.clear();

    assert!(registry.client_for(&s1).is_err());
    assert!(registry.client_for(&s2).is_err());

    let err = registry
        .answer_permission("acp-agent1:opaque", PromptDecision::Reject)
        .expect_err("post-clear seq 1 must be unknown");
    assert!(matches!(&err, AcpError::UnknownPermissionRequest(id) if id == "acp-agent1:opaque"));
}

#[test]
fn malformed_forwarded_ids_rejected_verbatim() {
    let registry = AcpClientRegistry::new();
    for reported in [
        "",
        "9001",
        "acp-perm-7",
        "1",
        "1:acp-perm-7",
        ":acp-perm-7",
        "acp-agent0:acp-perm-7",
        "acp-agentx:acp-perm-7",
        "acp-agent999:acp-perm-7",
        "acp-agent1:",
        "acp-agent:opaque",
        "acp-agent-1:opaque",
        "acp-agent+1:opaque",
        "acp-agent 1:opaque",
        "acp-agent1",
    ] {
        let err = registry
            .answer_permission(reported, PromptDecision::AllowOnce)
            .expect_err("malformed forwarded id must be rejected");
        assert!(
            matches!(&err, AcpError::UnknownPermissionRequest(id) if id == reported),
            "reported={reported:?} err={err:?}"
        );
    }
}
