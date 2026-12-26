// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app};
use anima_runtime::integrations::{
    AcpEdit, DiscordEdit, McpEdit, McpTransport, PeerState, SecretUpdate,
};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Runtime};

const SIZE: (f32, f32) = (960.0, 2200.0);
const DT: f64 = 1.0 / 60.0;

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn until(rt: &mut Runtime<State>, predicate: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !predicate(rt) {
        assert!(
            Instant::now() < deadline,
            "integration operation did not settle"
        );
        std::thread::yield_now();
        rt.frame(DT);
    }
}

fn app() -> Runtime<State> {
    let mut rt =
        test_app("integrations", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    until(&mut rt, |rt| {
        rt.state.runtime_handle().is_some()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    rt
}

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn type_into(rt: &mut Runtime<State>, key: &str, value: &str) {
    rt.update(|_, tx| tx.focus(key, true));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Command('a')));
    rt.key(KeyEvent::from(Key::Text(value.to_owned())));
    rt.frame(DT);
}

fn value(rt: &Runtime<State>, key: &str) -> String {
    fn walk(tree: &Value) -> Option<String> {
        if let Some(v) = tree.get("value").and_then(Value::as_str) {
            return Some(v.to_owned());
        }
        tree.get("children")?.as_array()?.iter().find_map(walk)
    }
    node(&rt.accessibility_json(), key)
        .and_then(walk)
        .unwrap_or_default()
}

fn reload(rt: &mut Runtime<State>) {
    rt.click("integrations-refresh");
    until(rt, |rt| {
        node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
}

#[test]
fn saved_peers_never_start_on_refresh_or_cancelled_confirmation_and_targets_stay_private() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.save_mcp(McpEdit {
        name: "filesystem".into(),
        enabled: true,
        command: SecretUpdate::Set("private-command-canary".into()),
        args: Some(vec!["private-argument-canary".into()]),
        env: Some([("API_KEY".into(), "private-env-canary".into())].into()),
        token: SecretUpdate::Set("private-token-canary".into()),
        ..McpEdit::default()
    }))
    .unwrap();
    run(handle.save_acp(AcpEdit {
        name: "writer".into(),
        enabled: true,
        command: SecretUpdate::Set("private-agent-canary".into()),
        ..AcpEdit::default()
    }))
    .unwrap();
    reload(&mut rt);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("filesystem"));
    for secret in [
        "private-command-canary",
        "private-argument-canary",
        "private-env-canary",
        "private-token-canary",
    ] {
        assert!(!tree.contains(secret));
    }
    rt.click("mcp-start-filesystem");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_some());
    rt.click("integration-confirm-cancel");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
    assert!(matches!(
        run(handle.mcp_peers()).unwrap()[0].state,
        PeerState::Stopped
    ));
    rt.click("integrations-acp");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private-agent-canary")
    );
    rt.click("acp-start-writer");
    rt.click("integration-confirm-cancel");
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
    assert!(matches!(
        run(handle.acp_peers()).unwrap()[0].state,
        PeerState::Stopped
    ));
}

#[test]
fn cancelled_mcp_editor_leaves_configuration_unchanged_and_never_echoes_typed_targets() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    assert!(node(&rt.accessibility_json(), "mcp-empty").is_some());
    let empty = rt.accessibility_json().to_string();
    assert!(!empty.contains("Edit settings"));
    assert!(!empty.contains("Browse tools"));
    rt.click("mcp-add");
    type_into(&mut rt, "integration-name", "discard-me");
    type_into(&mut rt, "integration-command", "private-draft-command");
    type_into(&mut rt, "integration-token", "private-draft-token");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private-draft-command")
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private-draft-token")
    );
    rt.click("integration-editor-cancel");
    assert!(run(handle.mcp_peers()).unwrap().is_empty());
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-empty").is_some()
    });
    rt.click("mcp-add");
    assert!(node(&rt.accessibility_json(), "integration-editor").is_some());
    assert_eq!(value(&rt, "integration-command"), "");
    assert_eq!(value(&rt, "integration-token"), "");
}

#[test]
fn adding_a_duplicate_name_cannot_retarget_a_saved_peer_or_reuse_its_credentials() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.save_mcp(McpEdit {
        name: "existing".into(),
        enabled: true,
        command: SecretUpdate::Set("private-original-program".into()),
        token: SecretUpdate::Set("private-original-token".into()),
        ..Default::default()
    }))
    .unwrap();
    reload(&mut rt);
    rt.click("mcp-add");
    type_into(&mut rt, "integration-name", " existing ");
    rt.click("integration-http");
    type_into(
        &mut rt,
        "integration-url",
        "https://replacement.invalid/private-target",
    );
    rt.click("integration-save");
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("already exists"));
    assert!(!tree.contains("private-target"));
    assert!(!tree.contains("private-original-token"));
    let peers = run(handle.mcp_peers()).unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].transport, Some(McpTransport::Stdio));
    assert!(peers[0].enabled);
    type_into(&mut rt, "integration-name", "new-server");
    rt.click("integration-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "mcp-peer-new-server").is_some()
    });
    let peers = run(handle.mcp_peers()).unwrap();
    assert_eq!(peers[1].transport, Some(McpTransport::Http));
    assert_eq!(peers[1].state, PeerState::Stopped);
}

#[test]
fn stale_add_cannot_replace_a_peer_saved_while_the_editor_was_open() {
    for kind in ["mcp", "acp"] {
        let mut rt = app();
        let handle = rt.state.runtime_handle().unwrap();
        if kind == "acp" {
            rt.click("integrations-acp");
            until(&mut rt, |rt| {
                node(&rt.accessibility_json(), "acp-empty").is_some()
            });
        }
        rt.click(&format!("{kind}-add"));
        type_into(&mut rt, "integration-name", "shared");
        type_into(
            &mut rt,
            "integration-command",
            "private-replacement-command",
        );
        let command = SecretUpdate::Set("private-original-command".into());
        let env = Some([("KEY".into(), "private-original-key".into())].into());
        if kind == "mcp" {
            run(handle.save_mcp(McpEdit {
                name: "shared".into(),
                enabled: true,
                command,
                env,
                ..Default::default()
            }))
            .unwrap();
        } else {
            run(handle.save_acp(AcpEdit {
                name: "shared".into(),
                enabled: true,
                command,
                env,
                ..Default::default()
            }))
            .unwrap();
        }
        rt.click("integration-save");
        until(&mut rt, |rt| {
            let tree = rt.accessibility_json();
            node(&tree, "integration-error").is_some()
                || node(&tree, "integration-editor").is_none()
        });
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("already exists"));
        assert!(!tree.contains("private-original") && !tree.contains("private-replacement"));
        rt.click("integration-editor-cancel");
        until(&mut rt, |rt| {
            node(&rt.accessibility_json(), &format!("{kind}-peer-shared")).is_some()
        });
        let peers = if kind == "mcp" {
            run(handle.mcp_peers())
        } else {
            run(handle.acp_peers())
        }
        .unwrap();
        assert_eq!(peers.len(), 1);
        assert!(peers[0].enabled && peers[0].has_secrets);
        assert_eq!(peers[0].state, PeerState::Stopped);
    }
}

#[test]
fn remote_plaintext_mcp_save_explains_https_without_echoing_the_target() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("mcp-add");
    type_into(&mut rt, "integration-name", "remote");
    rt.click("integration-http");
    type_into(
        &mut rt,
        "integration-url",
        "http://remote.invalid/?token=private-endpoint",
    );
    rt.click("integration-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "integration-error").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "integration-error")
            .unwrap()
            .to_string()
            .contains("HTTPS")
    );
    assert!(node(&tree, "integration-editor").is_some());
    assert!(!tree.to_string().contains("private-endpoint"));
    assert!(run(handle.mcp_peers()).unwrap().is_empty());
}

#[test]
fn mcp_save_updates_only_the_selected_peer_and_reopens_with_write_only_fields_empty() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    for name in ["alpha", "beta"] {
        run(handle.save_mcp(McpEdit {
            name: name.into(),
            enabled: true,
            command: SecretUpdate::Set(format!("private-{name}-target")),
            ..McpEdit::default()
        }))
        .unwrap();
    }
    reload(&mut rt);
    rt.click("mcp-edit-alpha");
    assert_eq!(value(&rt, "integration-command"), "");
    type_into(&mut rt, "integration-command", "private-replacement-target");
    rt.click("integration-enabled");
    rt.click("integration-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "integration-editor").is_none()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    let peers = run(handle.mcp_peers()).unwrap();
    assert_eq!(peers.len(), 2);
    assert!(
        !peers
            .iter()
            .find(|peer| peer.name == "alpha")
            .unwrap()
            .enabled
    );
    assert!(
        peers
            .iter()
            .find(|peer| peer.name == "beta")
            .unwrap()
            .enabled
    );
    assert!(
        peers
            .iter()
            .all(|peer| matches!(peer.state, PeerState::Stopped))
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private-replacement-target")
    );
    rt.click("mcp-edit-alpha");
    assert_eq!(value(&rt, "integration-command"), "");
    assert_eq!(value(&rt, "integration-token"), "");
}

#[test]
fn empty_acp_registry_is_not_an_agent_and_blank_prompts_do_not_start_a_session() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("integrations-acp");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "acp-empty").is_some()
    });
    type_into(&mut rt, "acp-session-id", "sess-9");
    rt.click("acp-prompt");
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Enter a prompt first.")
    );
    rt.update(|_, tx| tx.focus("acp-session-id", true));
    rt.frame(DT);
    rt.key(KeyEvent::from(Key::Command('a')));
    rt.key(KeyEvent {
        key: Key::Backspace,
        mods: Default::default(),
    });
    rt.frame(DT);
    type_into(&mut rt, "acp-prompt-text", "hello session");
    rt.click("acp-prompt");
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Enter a session id first.")
    );
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
}

const REPLY_FIXTURE: &str = "ANIMA_RUNE_ACP_REPLY_FIXTURE";

// Re-executed only by the selection test. Hold the reply until the test answers
// the permission so a second start attempt occurs during a real prompt.
#[test]
fn session_selection_agent() {
    use serde_json::{Value as Json, json};
    use std::io::{BufRead, Write};

    if std::env::var_os(REPLY_FIXTURE).is_none() {
        return;
    }
    let mut out = std::io::stdout().lock();
    writeln!(out).unwrap();
    let mut lines = std::io::stdin().lock().lines();
    while let Some(Ok(line)) = lines.next() {
        let request: Json = serde_json::from_str(&line).unwrap();
        let result = match request["method"].as_str() {
            Some("initialize") => json!({"protocolVersion": 1}),
            Some("session/new") => json!({"sessionId": "external-id"}),
            Some("session/prompt") => {
                let ask = json!({"jsonrpc":"2.0", "id":409, "method":"session/request_permission", "params":{
                    "sessionId":"external-id", "toolCall":{"title":"Edit"},
                    "options":[{"optionId":"no", "kind":"reject_once"}]
                }});
                writeln!(out, "{ask}").unwrap();
                out.flush().unwrap();
                let Some(Ok(answer)) = lines.next() else {
                    return;
                };
                let choice: Json = serde_json::from_str(&answer).unwrap();
                assert_eq!(choice["result"]["outcome"]["optionId"], "no");
                let update = json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                    "sessionId":"external-id", "update":{"sessionUpdate":"agent_message_chunk",
                        "content":{"type":"text", "text":"Private reply for the first agent only."}}
                }});
                writeln!(out, "{update}").unwrap();
                json!({"stopReason":"end_turn"})
            }
            _ => continue,
        };
        let reply = json!({"jsonrpc":"2.0", "id":request["id"], "result":result});
        writeln!(out, "{reply}").unwrap();
        out.flush().unwrap();
    }
}

#[test]
fn agent_start_and_manual_selection_never_relabel_another_sessions_reply() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    for name in ["first", "second"] {
        run(handle.save_acp(AcpEdit {
            name: name.into(),
            enabled: true,
            command: SecretUpdate::Set(std::env::current_exe().unwrap().to_str().unwrap().into()),
            args: Some(vec![
                "--exact".into(),
                "session_selection_agent".into(),
                "--nocapture".into(),
                "--quiet".into(),
            ]),
            env: Some([(REPLY_FIXTURE.into(), "active".into())].into()),
            ..AcpEdit::default()
        }))
        .unwrap();
    }
    rt.click("integrations-acp");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "acp-start-first").is_some()
    });
    rt.click("acp-start-first");
    rt.click("integration-confirm-accept");
    until(&mut rt, |rt| {
        !value(rt, "acp-session-id").is_empty()
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    let first = value(&rt, "acp-session-id");
    type_into(&mut rt, "acp-prompt-text", "Please check this.");
    rt.click("acp-prompt");
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Permission requests")
    });
    rt.click("acp-start-second");
    assert!(node(&rt.accessibility_json(), "integration-confirmation").is_none());
    assert_eq!(value(&rt, "acp-session-id"), first);
    let permission = run(handle.acp_permissions()).unwrap().remove(0);
    rt.click(&format!("permission-reject-{}", permission.id));
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Private reply for the first agent only.")
    });
    rt.click("acp-start-second");
    rt.click("integration-confirm-accept");
    until(&mut rt, |rt| {
        value(rt, "acp-session-id") != first
            && node(&rt.accessibility_json(), "integrations-loading").is_none()
    });
    let second = value(&rt, "acp-session-id");
    assert!(!second.is_empty());
    assert!(node(&rt.accessibility_json(), "acp-answer").is_none());
    rt.click("acp-prompt");
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Permission requests")
    });
    let permission = run(handle.acp_permissions()).unwrap().remove(0);
    rt.click(&format!("permission-reject-{}", permission.id));
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "acp-answer").is_some()
    });
    type_into(&mut rt, "acp-session-id", &first);
    assert!(node(&rt.accessibility_json(), "acp-answer").is_none());
    run(handle.acp_stop(&first)).unwrap();
    run(handle.acp_stop(&second)).unwrap();
}

#[test]
fn stale_agent_session_fails_without_respawn_and_keeps_the_prompt_retryable() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("integrations-acp");
    type_into(&mut rt, "acp-session-id", "not-running");
    type_into(&mut rt, "acp-prompt-text", "Keep this unsent message");
    rt.click("acp-prompt");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "integration-error").is_some()
    });
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("no longer available")
    );
    assert_eq!(value(&rt, "acp-prompt-text"), "Keep this unsent message");
    let tree = rt.accessibility_json();
    let button = node(&tree, "acp-prompt").unwrap();
    assert!(
        !button
            .get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| states
                .iter()
                .any(|state| state.as_str() == Some("disabled")))
    );
    assert!(run(handle.acp_sessions()).unwrap().is_empty());
}

#[test]
fn discord_refreshes_local_changes_without_discarding_an_unsaved_edit() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("integrations-discord");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-owner-name").is_some()
    });
    let mut edit = DiscordEdit::default();
    edit.settings.owner_username = "new owner".into();
    run(handle.save_discord(edit)).unwrap();
    until(&mut rt, |rt| value(rt, "discord-owner-name") == "new owner");
    type_into(&mut rt, "discord-owner-name", "my unsaved edit");
    let mut edit = DiscordEdit::default();
    edit.settings.owner_username = "external change".into();
    edit.token = SecretUpdate::Set("private-discord-replacement".into());
    run(handle.save_discord(edit)).unwrap();
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Bot token configured.")
    });
    assert_eq!(value(&rt, "discord-owner-name"), "my unsaved edit");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("private-discord-replacement")
    );
    rt.click("discord-execution-remote");
    rt.click("discord-call-gemini");
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saved").is_some()
    });
    let saved = run(handle.discord_settings()).unwrap();
    assert_eq!(saved.owner_username, "my unsaved edit");
    assert_eq!(saved.execution_mode, "remote");
    assert_eq!(saved.voice_call, "gemini");
    assert!(saved.has_token);
    assert!(!run(handle.discord_status()).unwrap().running);
}

#[test]
fn discord_credentials_are_write_only_blank_keeps_them_and_unavailable_is_not_connected() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("integrations-discord");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-token").is_some()
    });
    type_into(&mut rt, "discord-token", "********");
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saved").is_some()
    });
    assert!(!run(handle.discord_settings()).unwrap().has_token);
    rt.click("discord-enabled");
    type_into(&mut rt, "discord-owner-name", "alice");
    type_into(&mut rt, "discord-owner-id", "123456");
    type_into(&mut rt, "discord-token", "MT-private-discord-canary");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("MT-private-discord-canary")
    );
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saved").is_some()
    });
    let saved = run(handle.discord_settings()).unwrap();
    assert_eq!(saved.owner_username, "alice");
    assert_eq!(saved.owner_user_id, "123456");
    assert!(saved.has_token);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Bot token configured.")
    );
    assert_eq!(value(&rt, "discord-token"), "");
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saving").is_none()
    });
    let unchanged = run(handle.discord_settings()).unwrap();
    assert!(unchanged.has_token);
    assert_eq!(unchanged.owner_username, "alice");
    assert_eq!(unchanged.owner_user_id, "123456");
    assert_eq!(unchanged.execution_mode, saved.execution_mode);
    assert!(unchanged.enabled);
    type_into(&mut rt, "discord-token", "********");
    rt.click("discord-enabled");
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saved").is_some()
    });
    let masked = run(handle.discord_settings()).unwrap();
    assert!(!masked.enabled && masked.has_token);
    assert_eq!(masked.owner_username, "alice");
    assert_eq!(masked.execution_mode, "local");
    rt.click("discord-clear-token");
    assert!(run(handle.discord_status()).unwrap().has_token);
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saved").is_some()
    });
    let status = run(handle.discord_status()).unwrap();
    assert!(!status.has_token);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("No bot token configured.")
    );
    assert!(!status.available);
    assert!(!status.running);
    assert!(node(&rt.accessibility_json(), "discord-unavailable").is_some());
    assert!(node(&rt.accessibility_json(), "discord-start").is_none());
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("MT-private-discord-canary")
    );
}
