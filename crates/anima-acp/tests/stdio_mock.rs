// SPDX-License-Identifier: GPL-3.0-or-later

//! The test executable doubles as a newline-delimited JSON-RPC mock ACP agent.

use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::time::Duration;

use anima_acp::{
    AcpAgentClient, AcpAgentSpec, AcpClientRegistry, AcpError, CloseSessionResult,
    DeleteSessionResult, PermissionPolicy, PromptDecision, SessionConfigValue, SessionUpdate,
    StopReason,
};

use serde_json::{json, Value};

const MODE: &str = "ANIMA_ACP_STDIO_MOCK_MODE";
const SUFFIX: &str = "ANIMA_ACP_STDIO_MOCK_SUFFIX";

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

fn mock_agent(mode: &str) {
    // Separate libtest's preamble from the first JSON record.
    println!();
    let session_id = format!("sess-mock-{}", std::env::var(SUFFIX).unwrap());
    let sessions = mode == "sessions";
    let mut messages = io::stdin()
        .lock()
        .lines()
        .map(|line| serde_json::from_str::<Value>(&line.unwrap()).unwrap());
    while let Some(msg) = messages.next() {
        let id = &msg["id"];
        let sid = &msg["params"]["sessionId"];
        let result = match msg["method"].as_str().unwrap_or_default() {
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
                if mode.starts_with("perm_") {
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
                    chunk(sid, choice.unwrap_or("cancelled"));
                } else {
                    chunk(sid, "Hello ");
                    chunk(sid, "world");
                }
                json!({"stopReason": "end_turn"})
            }
            "session/cancel" => continue,
            "session/close" => json!({}),
            "session/load" | "session/resume" | "session/delete"
                if sessions && sid == "sess-missing" =>
            {
                send(json!({"jsonrpc": "2.0", "id": id, "error": {
                    "code": -32002, "message": "Resource not found: sess-missing",
                }}));
                continue;
            }
            "session/load" if sessions => {
                chunk(sid, "Loaded ");
                chunk(sid, "history");
                json!({
                    "modes": {"currentModeId": "default", "availableModes": [
                        {"id": "default", "name": "Default"},
                        {"id": "plan", "name": "Plan", "description": "Planning mode"},
                    ]},
                    "configOptions": [{
                        "id": "model", "name": "Model", "type": "select", "currentValue": "fast",
                        "options": [{"value": "fast", "name": "Fast"}],
                    }],
                })
            }
            "session/resume" if sessions => json!({
                "modes": {"currentModeId": "default", "availableModes": [
                    {"id": "default", "name": "Default"},
                ]},
                "configOptions": [],
            }),
            "session/list" if sessions && msg["params"]["cursor"] == "page2" => json!({
                "sessions": [{"sessionId": "sess-mock-2", "cwd": "/work",
                              "additionalDirectories": ["/work/extra"]}],
            }),
            "session/list" if sessions => json!({
                "nextCursor": "page2", "sessions": [{
                    "sessionId": "sess-mock-1", "cwd": "/tmp", "title": "Mock session one",
                    "updatedAt": "2026-11-01T00:00:00Z",
                }],
            }),
            "session/delete" | "session/set_mode" if sessions => json!({}),
            "session/set_config_option" if sessions => json!({"configOptions": [{
                "id": "model", "name": "Model", "type": "select", "currentValue": "thorough",
                "options": [{"value": "thorough", "name": "Thorough"}],
            }]}),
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
            "initialize_handshake_returns_agent_capabilities".into(),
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
    let init = client.initialize().expect("initialize failed");
    assert_eq!(init.protocol_version, 1);
    client.new_session(None).expect("session/new failed")
}

#[test]
fn initialize_handshake_returns_agent_capabilities() {
    if let Ok(mode) = std::env::var(MODE) {
        return mock_agent(&mode);
    }
    let client = spawn_mock("basic", PermissionPolicy::Prompt);
    let init = client.initialize().expect("initialize failed");
    assert_eq!(init.protocol_version, 1);
    assert_eq!(init.agent_capabilities.load_session, Some(true));
    assert_eq!(
        init.agent_capabilities.prompt.as_ref().unwrap().image,
        Some(false)
    );
    assert_eq!(
        init.agent_capabilities.mcp.as_ref().unwrap().http,
        Some(true)
    );
    assert!(init.agent_capabilities.session.as_ref().unwrap().close);
    let info = init.agent_info.as_ref().expect("agentInfo missing");
    assert_eq!(info.name, "mock-agent");
    assert_eq!(info.version, "0.0.1");
}

#[test]
fn new_session_returns_parseable_session_id() {
    let client = spawn_mock("basic", PermissionPolicy::Prompt);
    client.initialize().expect("initialize failed");
    let session = client
        .new_session(Some(std::path::Path::new("/tmp")))
        .unwrap();
    assert_eq!(session, "sess-mock-1");
}

#[test]
fn prompt_accumulates_updates_and_reports_stop_reason() {
    let client = spawn_mock("basic", PermissionPolicy::Prompt);
    let session = initialize_and_session(&client);

    let result = client.prompt(&session, "hi there").expect("prompt failed");
    assert_eq!(result.stop_reason, StopReason::EndTurn);
    assert_eq!(result.final_text, "Hello world");
    assert_eq!(result.updates.len(), 2);
    assert!(result
        .updates
        .iter()
        .all(|u| matches!(u, SessionUpdate::AgentMessageChunk(_))));
    let text: String = result
        .updates
        .iter()
        .filter_map(SessionUpdate::agent_text)
        .collect();
    assert_eq!(text, "Hello world");
}

/// A second concurrent prompt on the same session must fail fast with the
/// typed `PromptInProgress` error while the first turn is still blocked
/// awaiting a permission answer, and must not disturb that first turn.
#[test]
fn second_prompt_same_session_while_first_in_flight_fails_prompt_in_progress() {
    let client = Arc::new(spawn_mock("perm_read", PermissionPolicy::Prompt));
    let session = initialize_and_session(&client);

    // Run the first prompt on a background thread; it blocks awaiting a
    // permission answer. Receiving that request on this thread proves the
    // first turn's subscription is already registered (registration happens
    // before the prompt RPC is written), so the second prompt below is
    // deterministically concurrent.
    let holder = {
        let client = Arc::clone(&client);
        let session = session.clone();
        std::thread::spawn(move || client.prompt(&session, "please read"))
    };
    let request = {
        let requests = client.permission_requests();
        let receiver = requests.lock().expect("permission receiver lock poisoned");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("timed out waiting for first prompt's permission request")
    };

    let second = client.prompt(&session, "concurrent");

    client
        .answer_permission(&request.request_id, PromptDecision::AllowOnce)
        .expect("failed to answer first prompt's permission request");
    let first_text = holder
        .join()
        .expect("holder thread panicked")
        .expect("first prompt failed")
        .final_text;

    assert!(
        matches!(&second, Err(AcpError::PromptInProgress(id)) if id == &session),
        "second concurrent prompt must fail with PromptInProgress({session}), got {second:?}"
    );
    assert_eq!(
        first_text, "allow-1",
        "first turn must complete undisturbed after the rejected second prompt"
    );
}

#[test]
fn auto_read_policy_allows_read_tool() {
    let client = spawn_mock("perm_read", PermissionPolicy::AutoRead);
    let session = initialize_and_session(&client);

    let result = client
        .prompt(&session, "please read")
        .expect("prompt failed");
    assert_eq!(result.stop_reason, StopReason::EndTurn);
    assert_eq!(
        result.final_text, "allow-1",
        "auto-read must allow read-like tools"
    );
}

#[test]
fn auto_read_policy_denies_write_tool() {
    let client = spawn_mock("perm_write", PermissionPolicy::AutoRead);
    let session = initialize_and_session(&client);

    let result = client
        .prompt(&session, "please edit")
        .expect("prompt failed");
    assert_eq!(
        result.final_text, "reject-1",
        "auto-read must reject write-like tools"
    );
}

/// Answers the next enqueued permission request on a background thread.
/// Returns a join handle yielding the request that was answered.
fn answer_next_permission(
    client: &Arc<AcpAgentClient>,
    decision: PromptDecision,
) -> std::thread::JoinHandle<anima_acp::PermissionRequest> {
    let client = Arc::clone(client);
    let requests = client.permission_requests();
    std::thread::spawn(move || {
        let request = {
            let receiver = requests.lock().expect("permission receiver lock poisoned");
            receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for the permission request to be enqueued")
        };
        client
            .answer_permission(&request.request_id, decision)
            .expect("failed to answer the permission request");
        request
    })
}

#[test]
fn prompt_policy_enqueues_permission_request_and_reject_is_delivered() {
    let client = Arc::new(spawn_mock("perm_read", PermissionPolicy::Prompt));
    let session = initialize_and_session(&client);

    let answering = answer_next_permission(&client, PromptDecision::Reject);
    let result = client
        .prompt(&session, "please read")
        .expect("prompt failed");
    let request = answering.join().expect("answering thread panicked");

    assert_eq!(request.session_id, "sess-mock-1");
    assert_eq!(request.options.len(), 2);
    assert!(
        !request.request_id.is_empty() && request.request_id.parse::<u64>().is_err(),
        "delivery request_id must be the opaque minted id, never the raw numeric wire id: {}",
        request.request_id
    );
    assert_eq!(request.tool_call["toolCallId"], "tc-1");
    assert_eq!(
        result.final_text, "reject-1",
        "a human reject must be delivered to the agent as the reject-style option"
    );
}

#[test]
fn prompt_policy_allow_once_delivers_allow_option() {
    let client = Arc::new(spawn_mock("perm_write", PermissionPolicy::Prompt));
    let session = initialize_and_session(&client);

    let answering = answer_next_permission(&client, PromptDecision::AllowOnce);
    let result = client
        .prompt(&session, "please edit")
        .expect("prompt failed");
    answering.join().expect("answering thread panicked");

    assert_eq!(result.final_text, "allow-1");
}

#[test]
fn prompt_policy_allow_session_auto_allows_subsequent_requests() {
    let client = Arc::new(spawn_mock("perm_read", PermissionPolicy::Prompt));
    let session = initialize_and_session(&client);

    // First turn: answer AllowSession — the allowlist is recorded.
    let answering = answer_next_permission(&client, PromptDecision::AllowSession);
    let first = client
        .prompt(&session, "please read")
        .expect("first prompt failed");
    answering.join().expect("answering thread panicked");
    assert_eq!(first.final_text, "allow-1");

    // Second turn: nobody answers. The session allowlist must short-circuit
    // the enqueue and allow the re-asked request automatically.
    let second = client
        .prompt(&session, "please read again")
        .expect("second prompt failed");
    assert_eq!(
        second.final_text, "allow-1",
        "an allow-for-session answer must auto-allow the next request from that session"
    );
}

#[test]
fn registry_reuses_spawned_client_and_answers_permissions() {
    let registry = AcpClientRegistry::new();
    let spec = mock_spec("perm_read", "1");
    let session = registry
        .create_session(&spec, None)
        .expect("registry create_session failed");
    assert_eq!(session, "sess-mock-1");

    // Unknown session handles fail typed, without touching an agent.
    assert!(matches!(
        registry.prompt("no-such-session", "hi"),
        Err(anima_acp::RegistryErrorOrAcp::UnknownSession(id)) if id == "no-such-session"
    ));

    // Permission request arrives on the registry fan-out receiver; answering
    // through the registry delivers the decision to the same live agent.
    let events = registry
        .take_permission_events()
        .expect("registry permission receiver");
    let registry = Arc::new(registry);
    let answering = {
        let registry = Arc::clone(&registry);
        std::thread::spawn(move || {
            let request = events
                .recv_timeout(Duration::from_secs(5))
                .expect("timed out waiting for registry permission event");
            registry
                .answer_permission(&request.request_id, PromptDecision::AllowOnce)
                .expect("registry answer_permission failed");
            request
        })
    };
    let result = registry
        .prompt(&session, "please read")
        .expect("registry prompt failed");
    let request = answering.join().expect("answering thread panicked");
    assert_eq!(request.session_id, session);
    assert_eq!(result.final_text, "allow-1");
    registry.clear();
}

/// Registry collision regression: two agents (distinct sessions) both
/// use raw JSON-RPC id 9001, agent A reuses 9001 on turn 2. Decisions
/// are keyed by the delivered request's session_id, so misrouting to
/// the wrong agent fails per-agent assertions. Delivered ids are
/// consumed opaquely (never parsed). A stale replay of A's answered
/// turn-1 id must fail unknown and not consume turn 2.
#[test]
fn registry_permission_ids_never_collide_or_replay() {
    let registry = Arc::new(AcpClientRegistry::new());
    let spec_for = |suffix: &str| mock_spec("perm_read", suffix);
    let events = registry
        .take_permission_events()
        .expect("eager receiver before spawn");
    assert!(registry.take_permission_events().is_none());
    let session_a = registry
        .create_session(&spec_for("a"), None)
        .expect("create A");
    let session_b = registry
        .create_session(&spec_for("b"), None)
        .expect("create B");
    assert_ne!(session_a, session_b);
    let answerer_a = session_a.clone();
    let answerer_b = session_b.clone();

    // Answerer: decide by session — A turns AllowOnce, B Reject.
    // Before answering A's second delivery, replay A's stale turn-1 id.
    let answerer = {
        let registry = Arc::clone(&registry);
        std::thread::spawn(move || {
            let mut a_turns = 0usize;
            let mut a1_id: Option<String> = None;
            let mut stale: Option<anima_acp::AcpError> = None;
            let mut seen: Vec<String> = Vec::new();
            for _ in 0..3 {
                let request = events
                    .recv_timeout(Duration::from_secs(5))
                    .expect("timed out waiting for registry permission event");
                let decision = if request.session_id == answerer_a {
                    a_turns += 1;
                    if a_turns == 1 {
                        a1_id = Some(request.request_id.clone());
                        PromptDecision::AllowOnce
                    } else {
                        let stale_id = a1_id.take().expect("A turn1 recorded");
                        stale = Some(
                            registry
                                .answer_permission(&stale_id, PromptDecision::AllowOnce)
                                .expect_err("stale forwarded id must be rejected"),
                        );
                        PromptDecision::Reject
                    }
                } else {
                    assert_eq!(request.session_id, answerer_b);
                    PromptDecision::Reject
                };
                registry
                    .answer_permission(&request.request_id, decision)
                    .expect("registry answer_permission failed");
                seen.push(request.request_id);
            }
            (seen, stale)
        })
    };
    let prompt_on = |registry: &Arc<AcpClientRegistry>, session: &str, text: &str| {
        let registry = Arc::clone(registry);
        let session = session.to_string();
        let text = text.to_string();
        std::thread::spawn(move || registry.prompt(&session, &text))
    };
    let pa = prompt_on(&registry, &session_a, "read A1");
    let pb = prompt_on(&registry, &session_b, "read B1");
    let ra = pa
        .join()
        .expect("prompt A panicked")
        .expect("prompt A failed");
    let rb = pb
        .join()
        .expect("prompt B panicked")
        .expect("prompt B failed");
    let pa2 = prompt_on(&registry, &session_a, "read A2");
    let ra2 = pa2
        .join()
        .expect("prompt A2 panicked")
        .expect("prompt A2 failed");
    let (seen, stale) = answerer.join().expect("answerer panicked");

    // Per-agent outcomes by session, no set comparison.
    assert_eq!(ra.final_text, "allow-1", "agent A turn1 allowed");
    assert_eq!(rb.final_text, "reject-1", "agent B rejected");
    assert_eq!(
        ra2.final_text, "reject-1",
        "agent A turn2 rejected (stale replay did not apply)"
    );
    assert_eq!(seen.len(), 3);
    assert!(
        seen[0] != seen[1] && seen[0] != seen[2] && seen[1] != seen[2],
        "delivered ids distinct: {seen:?}"
    );
    let stale = stale.expect("stale answer attempted");
    assert!(
        matches!(&stale, anima_acp::AcpError::UnknownPermissionRequest(id) if seen.contains(id)),
        "stale reports a delivered id verbatim: {stale:?}"
    );
    registry.clear();
}

#[test]
fn answer_permission_with_unknown_request_id_fails() {
    let client = spawn_mock("basic", PermissionPolicy::Prompt);
    let error = client
        .answer_permission("no-such-request", PromptDecision::Reject)
        .expect_err("answering an unknown request id must fail");
    assert!(matches!(
        error,
        anima_acp::AcpError::UnknownPermissionRequest(id) if id == "no-such-request"
    ));
}

#[test]
fn prompt_stream_delivers_updates_incrementally_and_finishes() {
    let client = Arc::new(spawn_mock("basic", PermissionPolicy::Prompt));
    let session = initialize_and_session(&client);

    let events = client
        .prompt_stream(&session, "hi there")
        .expect("prompt_stream failed");
    let mut text = String::new();
    let mut saw_agent_chunk = false;
    let mut stop_reason = None;
    for event in events {
        match event {
            anima_acp::SessionEvent::Update(update) => {
                if let Some(chunk) = anima_acp::SessionUpdate::agent_text(&update) {
                    saw_agent_chunk = true;
                    text.push_str(chunk);
                }
            }
            anima_acp::SessionEvent::Finished(Ok(result)) => {
                stop_reason = result
                    .get("stopReason")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                break;
            }
            anima_acp::SessionEvent::Finished(Err(error)) => panic!("turn failed: {error}"),
        }
    }

    assert!(saw_agent_chunk, "expected at least one agent_message_chunk");
    assert_eq!(text, "Hello world");
    assert_eq!(stop_reason.as_deref(), Some("end_turn"));
}

#[test]
fn auto_all_policy_allows_write_tool() {
    let client = spawn_mock("perm_write", PermissionPolicy::AutoAll);
    let session = initialize_and_session(&client);

    let result = client
        .prompt(&session, "please edit")
        .expect("prompt failed");
    assert_eq!(
        result.final_text, "allow-1",
        "auto-all must allow everything"
    );
}

#[test]
fn cancel_and_close_session_round_trip() {
    let client = spawn_mock("basic", PermissionPolicy::Prompt);
    let session = initialize_and_session(&client);

    client.cancel(&session).expect("cancel failed");
    let closed = client
        .close_session(&session)
        .expect("close_session failed");
    assert_eq!(closed, CloseSessionResult::AgentAcknowledged);
}

#[test]
fn prompt_after_same_session_cancel() {
    let client = spawn_mock("basic", PermissionPolicy::Prompt);
    let session = initialize_and_session(&client);

    client.cancel(&session).expect("cancel failed");

    let result = client
        .prompt(&session, "hi again")
        .expect("prompt after cancel failed");
    assert_eq!(result.stop_reason, StopReason::EndTurn);
    assert_eq!(result.final_text, "Hello world");
    assert_eq!(result.updates.len(), 2);
}

#[test]
fn load_session_accumulates_replayed_updates() {
    let client = spawn_mock("sessions", PermissionPolicy::Prompt);
    client.initialize().expect("initialize failed");

    let result = client
        .load_session("sess-mock-1", Some(std::path::Path::new("/tmp")))
        .expect("load_session failed");
    assert_eq!(result.session_id, "sess-mock-1");
    assert_eq!(result.updates.len(), 2);
    let text: String = result
        .updates
        .iter()
        .filter_map(SessionUpdate::agent_text)
        .collect();
    assert_eq!(text, "Loaded history");
    assert!(result
        .updates
        .iter()
        .all(|u| matches!(u, SessionUpdate::AgentMessageChunk(_))));
    let modes = result
        .modes
        .as_ref()
        .expect("modes missing from load result");
    assert_eq!(modes.current_mode_id, "default");
    assert_eq!(modes.available_modes.len(), 2);
    assert_eq!(modes.available_modes[1].id, "plan");
    assert_eq!(modes.available_modes[1].name, "Plan");
    assert_eq!(
        modes.available_modes[1].description.as_deref(),
        Some("Planning mode")
    );
    let config_options = result
        .config_options
        .as_ref()
        .expect("configOptions missing from load result");
    assert_eq!(config_options.len(), 1);
    assert_eq!(config_options[0]["id"], "model");
}

#[test]
fn load_session_reports_missing_session_as_typed_not_found() {
    let client = spawn_mock("sessions", PermissionPolicy::Prompt);
    client.initialize().expect("initialize failed");

    let error = client
        .load_session("sess-missing", Some(std::path::Path::new("/tmp")))
        .expect_err("loading a missing session must fail");
    assert!(matches!(error, AcpError::SessionNotFound(id) if id == "sess-missing"));
}

#[test]
fn resume_session_returns_setup_state_without_replay() {
    let client = spawn_mock("sessions", PermissionPolicy::Prompt);
    client.initialize().expect("initialize failed");

    let result = client
        .resume_session("sess-mock-1", Some(std::path::Path::new("/tmp")))
        .expect("resume_session failed");
    assert_eq!(result.session_id, "sess-mock-1");
    assert!(result.updates.is_empty(), "resume does not replay history");
    let modes = result
        .modes
        .as_ref()
        .expect("modes missing from resume result");
    assert_eq!(modes.current_mode_id, "default");
    assert_eq!(modes.available_modes.len(), 1);
}

#[test]
fn list_sessions_parses_and_follows_pagination() {
    let client = spawn_mock("sessions", PermissionPolicy::Prompt);
    client.initialize().expect("initialize failed");

    let sessions = client.list_sessions().expect("list_sessions failed");
    assert_eq!(sessions.len(), 2, "expected both pages of canned sessions");
    assert_eq!(sessions[0].session_id, "sess-mock-1");
    assert_eq!(sessions[0].cwd, "/tmp");
    assert_eq!(sessions[0].title.as_deref(), Some("Mock session one"));
    assert_eq!(
        sessions[0].updated_at.as_deref(),
        Some("2026-11-01T00:00:00Z")
    );
    assert!(sessions[0].additional_directories.is_empty());
    assert_eq!(sessions[1].session_id, "sess-mock-2");
    assert_eq!(sessions[1].cwd, "/work");
    assert_eq!(sessions[1].title, None);
    assert_eq!(sessions[1].updated_at, None);
    assert_eq!(sessions[1].additional_directories, ["/work/extra"]);
}

#[test]
fn delete_session_acknowledges() {
    let client = spawn_mock("sessions", PermissionPolicy::Prompt);
    client.initialize().expect("initialize failed");

    let outcome = client
        .delete_session("sess-mock-1")
        .expect("delete_session failed");
    assert_eq!(outcome, DeleteSessionResult::AgentAcknowledged);
}

#[test]
fn delete_session_reports_missing_session_as_typed_not_found() {
    let client = spawn_mock("sessions", PermissionPolicy::Prompt);
    client.initialize().expect("initialize failed");

    let error = client
        .delete_session("sess-missing")
        .expect_err("deleting a missing session must fail");
    assert!(matches!(error, AcpError::SessionNotFound(id) if id == "sess-missing"));
}

#[test]
fn set_mode_and_set_config_option_round_trip() {
    let client = spawn_mock("sessions", PermissionPolicy::Prompt);
    client.initialize().expect("initialize failed");

    client
        .set_mode("sess-mock-1", "plan")
        .expect("set_mode failed");

    let result = client
        .set_config_option(
            "sess-mock-1",
            "model",
            &SessionConfigValue::ValueId("thorough".to_string()),
        )
        .expect("set_config_option failed");
    assert_eq!(result.config_options.len(), 1);
    assert_eq!(result.config_options[0]["currentValue"], "thorough");

    let result = client
        .set_config_option("sess-mock-1", "fast", &SessionConfigValue::Boolean(true))
        .expect("set_config_option (boolean) failed");
    assert_eq!(result.config_options.len(), 1);
}

#[test]
fn unsupported_agent_fails_with_typed_error_no_hang() {
    // The `basic` mock has a catch-all that answers -32601 for anything it
    // does not implement.
    let client = spawn_mock("basic", PermissionPolicy::Prompt);
    client.initialize().expect("initialize failed");

    let error = client
        .load_session("sess-mock-1", Some(std::path::Path::new("/tmp")))
        .expect_err("load_session must fail on an agent without the capability");
    assert!(matches!(error, AcpError::Unsupported { ref method } if method == "session/load"));

    let error = client
        .resume_session("sess-mock-1", Some(std::path::Path::new("/tmp")))
        .expect_err("resume_session must fail on an agent without the capability");
    assert!(matches!(error, AcpError::Unsupported { ref method } if method == "session/resume"));

    let error = client
        .list_sessions()
        .expect_err("list_sessions must fail on an agent without the capability");
    assert!(matches!(error, AcpError::Unsupported { ref method } if method == "session/list"));

    let error = client
        .delete_session("sess-mock-1")
        .expect_err("delete_session must fail on an agent without the capability");
    assert!(matches!(error, AcpError::Unsupported { ref method } if method == "session/delete"));

    let error = client
        .set_mode("sess-mock-1", "plan")
        .expect_err("set_mode must fail on an agent without the capability");
    assert!(matches!(error, AcpError::Unsupported { ref method } if method == "session/set_mode"));

    let error = client
        .set_config_option(
            "sess-mock-1",
            "model",
            &SessionConfigValue::ValueId("fast".to_string()),
        )
        .expect_err("set_config_option must fail on an agent without the capability");
    assert!(
        matches!(error, AcpError::Unsupported { ref method } if method == "session/set_config_option")
    );
}
