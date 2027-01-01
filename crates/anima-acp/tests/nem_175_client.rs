// SPDX-License-Identifier: MIT

//! Deterministic edge-case integration tests for [`anima_acp::AcpAgentClient`].
//!
//! Covers spawn errors (missing binary), EOF/malformed stdio lines, and stale
//! session / cancel edge cases, using only the crate's public exports.
//!
//! The test binary doubles as a mock ACP agent: when the
//! `NEM_175_ACP_MOCK_MODE` env var is set, the `nem_175_mock_agent` test runs
//! a stdio JSON-RPC loop instead of asserting. Each edge test spawns that mock
//! with a mode selecting the failure mode to exercise.

use std::io::{BufRead, Write};
use std::time::Duration;

use anima_acp::{AcpAgentClient, AcpAgentSpec, AcpError, PermissionPolicy};
use serde_json::{json, Value};

const MODE_ENV: &str = "NEM_175_ACP_MOCK_MODE";
const SUFFIX_ENV: &str = "NEM_175_ACP_MOCK_SUFFIX";

fn write_response(w: &mut impl Write, id: &Value, result: Value) {
    let _ = writeln!(
        w,
        "{}",
        json!({ "jsonrpc": "2.0", "id": id, "result": result })
    );
    let _ = w.flush();
}

fn write_error(w: &mut impl Write, id: &Value, code: i64, message: &str) {
    let _ = writeln!(
        w,
        "{}",
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
    );
    let _ = w.flush();
}

/// Mock ACP agent stdio loop. Reads JSON-RPC requests from stdin and writes
/// responses to stdout according to `NEM_175_ACP_MOCK_MODE`.
///
/// Modes:
/// * `eof` — reads one request then exits without responding (stdout EOF).
/// * `eof_prompt` — answers `initialize` and `session/new`, then exits on
///   `session/prompt` (EOF mid-turn).
/// * `malformed` — writes a non-JSON line, then a valid `initialize` response.
/// * `unsupported` — answers every request with JSON-RPC `-32601`.
/// * `stale` — answers `initialize`/`session/new`, but `session/load`,
///   `session/delete` and `session/set_mode` for the issued session answer
///   `-32002` (resource not found), simulating a cancelled/stale session.
fn mock_entry() {
    let mode = std::env::var(MODE_ENV).expect("mock mode requires NEM_175_ACP_MOCK_MODE");
    let suffix = std::env::var(SUFFIX_ENV).unwrap_or_default();
    // Separate libtest's preamble from the first JSON record.
    println!();
    let session_id = format!("sess-stale-{suffix}");
    let stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => break,
        };
        let msg: Value = match serde_json::from_str(&line) {
            Ok(msg) => msg,
            Err(_) => continue,
        };
        let id = msg["id"].clone();
        let method = msg["method"].as_str().unwrap_or("");
        let sid = msg["params"]["sessionId"].as_str().unwrap_or("");

        match mode.as_str() {
            "eof" => break, // read one request, then exit -> EOF, no response
            "eof_prompt" => match method {
                "initialize" => write_response(
                    &mut stdout,
                    &id,
                    json!({ "protocolVersion": 1, "agentCapabilities": {}, "sessionCapabilities": {}, "agentInfo": { "name": "eof-mock" } }),
                ),
                "session/new" => {
                    write_response(&mut stdout, &id, json!({ "sessionId": session_id }))
                }
                "session/prompt" => break, // EOF mid-turn
                _ => {}
            },
            "malformed" => {
                let _ = writeln!(stdout, "this is not json at all");
                let _ = stdout.flush();
                write_response(&mut stdout, &id, json!({ "protocolVersion": 1 }));
            }
            "unsupported" => {
                write_error(&mut stdout, &id, -32601, "method not found");
            }
            "stale" => match method {
                "initialize" => write_response(
                    &mut stdout,
                    &id,
                    json!({ "protocolVersion": 1, "agentCapabilities": {}, "sessionCapabilities": { "close": {} }, "agentInfo": { "name": "stale-mock" } }),
                ),
                "session/new" => {
                    write_response(&mut stdout, &id, json!({ "sessionId": session_id }))
                }
                "session/load" | "session/delete" | "session/set_mode" if sid == session_id => {
                    write_error(&mut stdout, &id, -32002, "Resource not found");
                }
                "session/cancel" => {}
                _ => write_error(&mut stdout, &id, -32601, "method not found"),
            },
            _ => unreachable!("unexpected mock mode: {mode}"),
        }
    }
}

#[test]
fn nem_175_mock_agent() {
    if std::env::var(MODE_ENV).is_ok() {
        mock_entry();
    }
    // No mock mode set: nothing to assert in the harness entry point.
}

fn mock_spec(mode: &str) -> AcpAgentSpec {
    let mut spec = AcpAgentSpec::new(
        std::env::current_exe().unwrap().to_str().unwrap(),
        vec![
            "--exact".into(),
            "nem_175_mock_agent".into(),
            "--quiet".into(),
            "--nocapture".into(),
        ],
    );
    spec.env = Some(vec![
        (MODE_ENV.into(), mode.into()),
        (SUFFIX_ENV.into(), "1".into()),
    ]);
    spec.request_timeout = Duration::from_secs(3);
    spec.prompt_timeout = Duration::from_secs(3);
    spec
}

fn spawn_mock(mode: &str, policy: PermissionPolicy) -> AcpAgentClient {
    let spec = mock_spec(mode);
    let args: Vec<_> = spec.args.iter().map(String::as_str).collect();
    let mut client = AcpAgentClient::spawn(&spec.command, &args, spec.env.as_deref())
        .expect("failed to spawn mock ACP agent");
    client.set_permission_policy(policy);
    client.set_timeout(spec.request_timeout);
    client.set_prompt_timeout(spec.prompt_timeout);
    client
}

fn init_and_session(client: &AcpAgentClient) -> String {
    let init = client.initialize().expect("initialize failed");
    assert_eq!(init.protocol_version, 1);
    client.new_session(None).expect("session/new failed")
}

#[test]
fn spawn_missing_binary_returns_typed_spawn_error() {
    match AcpAgentClient::spawn("no-such-nem-175-binary", &[], None) {
        Err(AcpError::Spawn(_)) => {}
        Ok(_) => panic!("expected spawn of missing binary to fail"),
        _ => panic!("expected AcpError::Spawn for missing binary"),
    }
}

#[test]
fn agent_eof_before_initialize_yields_closed() {
    let client = spawn_mock("eof", PermissionPolicy::Prompt);
    match client.initialize() {
        Err(AcpError::Closed) => {}
        Ok(_) => panic!("expected initialize over EOF to fail with Closed"),
        _ => panic!("expected AcpError::Closed for EOF before initialize"),
    }
}

#[test]
fn malformed_stdout_lines_are_skipped_until_valid_response() {
    let client = spawn_mock("malformed", PermissionPolicy::Prompt);
    let init = client
        .initialize()
        .expect("initialize must succeed past junk lines");
    assert_eq!(init.protocol_version, 1);
}

#[test]
fn eof_during_inflight_prompt_yields_closed() {
    let client = spawn_mock("eof_prompt", PermissionPolicy::Prompt);
    let session = init_and_session(&client);
    match client.prompt(&session, "hello") {
        Err(AcpError::Closed) => {}
        Ok(_) => panic!("expected prompt over EOF to fail with Closed"),
        _ => panic!("expected AcpError::Closed for EOF mid-prompt"),
    }
}

#[test]
fn cancel_then_load_stale_session_is_session_not_found() {
    let client = spawn_mock("stale", PermissionPolicy::Prompt);
    let session = init_and_session(&client);
    client.cancel(&session).expect("cancel must deliver");
    match client.load_session(&session, None) {
        Err(AcpError::SessionNotFound(id)) if id == session => {}
        Ok(_) => panic!("expected load on stale session to fail with SessionNotFound"),
        _ => panic!("expected AcpError::SessionNotFound for stale load"),
    }
}

#[test]
fn cancel_then_delete_stale_session_is_session_not_found() {
    let client = spawn_mock("stale", PermissionPolicy::Prompt);
    let session = init_and_session(&client);
    client.cancel(&session).expect("cancel must deliver");
    match client.delete_session(&session) {
        Err(AcpError::SessionNotFound(id)) if id == session => {}
        Ok(_) => panic!("expected delete on stale session to fail with SessionNotFound"),
        _ => panic!("expected AcpError::SessionNotFound for stale delete"),
    }
}

#[test]
fn set_mode_on_stale_session_is_session_not_found() {
    let client = spawn_mock("stale", PermissionPolicy::Prompt);
    let session = init_and_session(&client);
    match client.set_mode(&session, "plan") {
        Err(AcpError::SessionNotFound(id)) if id == session => {}
        Ok(_) => panic!("expected set_mode on stale session to fail with SessionNotFound"),
        _ => panic!("expected AcpError::SessionNotFound for stale set_mode"),
    }
}

#[test]
fn unsupported_agent_returns_typed_unsupported_no_hang() {
    let client = spawn_mock("unsupported", PermissionPolicy::Prompt);
    match client.initialize() {
        Err(AcpError::Unsupported { method }) if method == "initialize" => {}
        Ok(_) => panic!("expected initialize against unsupported agent to fail with Unsupported"),
        _ => panic!("expected AcpError::Unsupported for unsupported agent"),
    }
}
