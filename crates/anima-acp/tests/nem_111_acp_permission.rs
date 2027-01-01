// SPDX-License-Identifier: MIT

//! Integration tests covering edge cases of `crates/anima-acp/src/permission.rs`,
//! exercised through the public `AcpAgentClient` API against a mock ACP agent.
//!
//! Covers: permission queue enqueue contents, allow/reject resolution through
//! `PromptDecision` mapping, duplicate/unknown request id errors, and
//! cancellation/timeout cleanup of pending permission requests.

use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use anima_acp::{AcpAgentClient, AcpAgentSpec, AcpError, PermissionPolicy, PromptDecision};
use serde_json::{json, Value};

const MODE: &str = "ANIMA_ACP_NEM111_MODE";
const SUFFIX: &str = "ANIMA_ACP_NEM111_SUFFIX";

fn send(message: Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{message}").unwrap();
    out.flush().unwrap();
}

fn mock_agent(mode: &str) {
    // Separate libtest's preamble from the first JSON record.
    println!();
    let session_id = format!("sess-mock-{}", std::env::var(SUFFIX).unwrap());
    let mut messages = io::stdin()
        .lock()
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap());
    while let Some(msg) = messages.next() {
        let id = &msg["id"];
        let sid = &msg["params"]["sessionId"];
        let result = match msg["method"].as_str().unwrap_or_default() {
            "initialize" => {
                json!({
                    "protocolVersion": 1,
                    "agentCapabilities": {
                        "loadSession": true,
                        "promptCapabilities": {"image": false, "audio": false, "embeddedContext": false},
                        "mcpCapabilities": {"http": true, "sse": false},
                        "sessionCapabilities": {"close": {}},
                    },
                    "authMethods": [],
                    "agentInfo": {"name": "mock-agent", "version": "0.0.1"},
                })
            }
            "session/new" => json!({"sessionId": session_id}),
            "session/prompt" => {
                let (tool_id, title, kind) = if mode == "perm_read" {
                    ("tc-1", "Read file", "read")
                } else {
                    ("tc-2", "Edit file", "edit")
                };
                send(json!({
                    "jsonrpc": "2.0", "id": 9001, "method": "session/request_permission",
                    "params": {
                        "sessionId": sid,
                        "toolCall": {"toolCallId": tool_id, "title": title, "kind": kind, "status": "pending"},
                        "options": [
                            {"optionId": "allow-1", "name": "Allow once", "kind": "allow_once"},
                            {"optionId": "reject-1", "name": "Reject once", "kind": "reject_once"},
                        ],
                    },
                }));
                let Some(reply) = messages.next() else {
                    return;
                };
                let choice = reply["result"]["outcome"]["optionId"].as_str();
                send(json!({
                    "jsonrpc": "2.0", "method": "session/update",
                    "params": {"sessionId": sid, "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": choice.unwrap_or("cancelled")},
                    }},
                }));
                json!({"stopReason": "end_turn"})
            }
            "session/cancel" => continue,
            "session/close" => json!({}),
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

fn mock_spec(mode: &str, suffix: &str) -> AcpAgentSpec {
    let mut spec = AcpAgentSpec::new(
        std::env::current_exe().unwrap().to_str().unwrap(),
        vec![
            "--exact".into(),
            "nem_111_mock_agent_entry".into(),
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

fn spawn_mock(mode: &str, policy: PermissionPolicy) -> AcpAgentClient {
    let spec = mock_spec(mode, "1");
    let args: Vec<_> = spec.args.iter().map(String::as_str).collect();
    let mut client = AcpAgentClient::spawn(&spec.command, &args, spec.env.as_deref())
        .expect("failed to spawn mock ACP agent");
    client.set_permission_policy(policy);
    client.set_timeout(spec.request_timeout);
    client.set_prompt_timeout(spec.prompt_timeout);
    client
}

fn initialize_and_session(client: &AcpAgentClient) -> anima_acp::SessionId {
    client.initialize().expect("initialize failed");
    client.new_session(None).expect("session/new failed")
}

/// Mock agent entry point: when `ANIMA_ACP_NEM111_MODE` is set, this test
/// function runs the mock agent loop instead of test assertions.
#[test]
fn nem_111_mock_agent_entry() {
    if let Ok(mode) = std::env::var(MODE) {
        mock_agent(&mode);
    }
}

/// The enqueued `PermissionRequest` carries the session id, raw tool call,
/// and offered options exactly as the agent sent them.
#[test]
fn nem_111_enqueue_carries_session_tool_call_and_options() {
    let client = Arc::new(spawn_mock("perm_read", PermissionPolicy::Prompt));
    let session = initialize_and_session(&client);

    let answering = {
        let client = Arc::clone(&client);
        thread::spawn(move || {
            let requests = client.permission_requests();
            let receiver = requests.lock().expect("permission receiver lock poisoned");
            let request = receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for the permission request to be enqueued");
            client
                .answer_permission(&request.request_id, PromptDecision::Reject)
                .expect("failed to answer the permission request");
            request
        })
    };
    let result = client
        .prompt(&session, "please read")
        .expect("prompt failed");
    let request = answering.join().expect("answering thread panicked");

    assert_eq!(request.session_id, session);
    assert_eq!(request.tool_call["toolCallId"], "tc-1");
    assert_eq!(request.tool_call["kind"], "read");
    assert_eq!(request.tool_call["title"], "Read file");
    assert_eq!(request.options.len(), 2);
    assert_eq!(request.options[0].option_id, "allow-1");
    assert_eq!(request.options[0].kind, "allow_once");
    assert_eq!(request.options[1].option_id, "reject-1");
    assert_eq!(request.options[1].kind, "reject_once");
    assert!(!request.request_id.is_empty());
    assert_eq!(result.final_text, "reject-1");
}

/// A human `Reject` decision through the prompt policy resolves to the
/// `reject_once` option and is delivered to the agent.
#[test]
fn nem_111_prompt_reject_delivers_reject_option() {
    let client = Arc::new(spawn_mock("perm_write", PermissionPolicy::Prompt));
    let session = initialize_and_session(&client);

    let answering = {
        let client = Arc::clone(&client);
        thread::spawn(move || {
            let requests = client.permission_requests();
            let receiver = requests.lock().expect("permission receiver lock poisoned");
            let request = receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for the permission request to be enqueued");
            client
                .answer_permission(&request.request_id, PromptDecision::Reject)
                .expect("failed to answer the permission request");
            request
        })
    };
    let result = client
        .prompt(&session, "please edit")
        .expect("prompt failed");
    answering.join().expect("answering thread panicked");

    assert_eq!(
        result.final_text, "reject-1",
        "a human reject must be delivered to the agent as the reject_once option"
    );
}

/// Answering an unknown request id fails, and answering an already-consumed
/// id (duplicate) also fails with `UnknownPermissionRequest`.
#[test]
fn nem_111_answer_permission_unknown_and_duplicate_id_fail() {
    let client = Arc::new(spawn_mock("perm_read", PermissionPolicy::Prompt));
    let session = initialize_and_session(&client);

    // Unknown request id must fail.
    let error = client
        .answer_permission("no-such-request", PromptDecision::Reject)
        .expect_err("answering an unknown request id must fail");
    assert!(
        matches!(&error, AcpError::UnknownPermissionRequest(id) if id == "no-such-request"),
        "expected UnknownPermissionRequest, got {error:?}"
    );

    // Enqueue a real request, answer it, then re-answer the same id.
    let answering = {
        let client = Arc::clone(&client);
        thread::spawn(move || {
            let requests = client.permission_requests();
            let receiver = requests.lock().expect("permission receiver lock poisoned");
            let request = receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for the permission request to be enqueued");
            client
                .answer_permission(&request.request_id, PromptDecision::AllowOnce)
                .expect("first answer failed");
            request.request_id
        })
    };
    let result = client
        .prompt(&session, "please read")
        .expect("prompt failed");
    let request_id = answering.join().expect("answering thread panicked");
    assert_eq!(result.final_text, "allow-1");

    // Duplicate answer of the consumed id must fail.
    let error = client
        .answer_permission(&request_id, PromptDecision::Reject)
        .expect_err("a duplicate answer must fail");
    assert!(
        matches!(&error, AcpError::UnknownPermissionRequest(id) if *id == request_id),
        "expected UnknownPermissionRequest, got {error:?}"
    );
}

/// When a prompt turn times out while blocked on a permission answer, the
/// pending permission is removed from the client and can no longer be answered.
#[test]
fn nem_111_prompt_timeout_cleans_up_pending_permission() {
    let mut client = spawn_mock("perm_read", PermissionPolicy::Prompt);
    let session = initialize_and_session(&client);
    client.set_prompt_timeout(Duration::from_secs(1));
    let client = Arc::new(client);

    // Start the prompt: it enqueues a permission request and blocks.
    let holder = {
        let client = Arc::clone(&client);
        let session = session.clone();
        thread::spawn(move || client.prompt(&session, "please read"))
    };

    // Receive the enqueued permission request.
    let request = {
        let requests = client.permission_requests();
        let receiver = requests.lock().expect("permission receiver lock poisoned");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("timed out waiting for the permission request to be enqueued")
    };

    // The prompt must time out after 1 second.
    let result = holder.join().expect("prompt thread panicked");
    assert!(
        matches!(result, Err(AcpError::Timeout { .. })),
        "expected a timeout error, got {result:?}"
    );

    // After the timeout the pending permission was cleaned up: answering it
    // must fail with `UnknownPermissionRequest`.
    let error = client
        .answer_permission(&request.request_id, PromptDecision::AllowOnce)
        .expect_err("a timed-out permission request must not be answerable");
    assert!(
        matches!(&error, AcpError::UnknownPermissionRequest(id) if *id == request.request_id),
        "expected UnknownPermissionRequest, got {error:?}"
    );
}

/// `AllowSession` records the session in the allowlist, so the next request
/// from that session is auto-allowed without re-enqueueing a permission request.
#[test]
fn nem_111_allow_session_auto_allows_without_re_enqueue() {
    let client = Arc::new(spawn_mock("perm_read", PermissionPolicy::Prompt));
    let session = initialize_and_session(&client);

    // First turn: answer AllowSession — the allowlist is recorded.
    let answering = {
        let client = Arc::clone(&client);
        thread::spawn(move || {
            let requests = client.permission_requests();
            let receiver = requests.lock().expect("permission receiver lock poisoned");
            let request = receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for the permission request to be enqueued");
            client
                .answer_permission(&request.request_id, PromptDecision::AllowSession)
                .expect("failed to answer the permission request");
            request
        })
    };
    let first = client
        .prompt(&session, "please read")
        .expect("first prompt failed");
    answering.join().expect("answering thread panicked");
    assert_eq!(
        first.final_text, "allow-1",
        "first turn must be allowed via the allow_once option"
    );

    // Second turn: nobody answers. The session allowlist must short-circuit,
    // so no new permission request is enqueued and the turn auto-allows.
    let requests = client.permission_requests();
    let receiver = requests.lock().expect("permission receiver lock poisoned");
    let second = client
        .prompt(&session, "please read again")
        .expect("second prompt failed");
    assert_eq!(
        second.final_text, "allow-1",
        "an allow-for-session grant must auto-allow the next request without re-enqueueing"
    );
    assert!(
        receiver.try_recv().is_err(),
        "no new permission request should be enqueued for an auto-allowed session"
    );
}

/// `close_session` clears the session allowlist grant, so the next request
/// from that session is re-enqueued for a human decision instead of auto-allowed.
#[test]
fn nem_111_close_session_clears_allow_list() {
    let client = Arc::new(spawn_mock("perm_read", PermissionPolicy::Prompt));
    let session = initialize_and_session(&client);

    // First turn: answer AllowSession — the allowlist is recorded.
    let answering = {
        let client = Arc::clone(&client);
        thread::spawn(move || {
            let requests = client.permission_requests();
            let receiver = requests.lock().expect("permission receiver lock poisoned");
            let request = receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for the permission request to be enqueued");
            client
                .answer_permission(&request.request_id, PromptDecision::AllowSession)
                .expect("failed to answer the permission request");
            request
        })
    };
    let first = client
        .prompt(&session, "please read")
        .expect("first prompt failed");
    answering.join().expect("answering thread panicked");
    assert_eq!(first.final_text, "allow-1");

    // Close the session: this removes the session allowlist grant.
    client
        .close_session(&session)
        .expect("close_session failed");

    // Second turn: nobody answers. The allowlist is cleared, so the request
    // must be re-enqueued for a human decision.
    let answering2 = {
        let client = Arc::clone(&client);
        thread::spawn(move || {
            let requests = client.permission_requests();
            let receiver = requests.lock().expect("permission receiver lock poisoned");
            let request = receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for the permission request to be enqueued");
            client
                .answer_permission(&request.request_id, PromptDecision::Reject)
                .expect("failed to answer the permission request");
            request
        })
    };
    let second = client
        .prompt(&session, "please read again")
        .expect("second prompt failed");
    let _request = answering2.join().expect("answering thread panicked");
    assert_eq!(
        second.final_text, "reject-1",
        "a cleared allowlist must re-enqueue the request for a human decision"
    );
}
