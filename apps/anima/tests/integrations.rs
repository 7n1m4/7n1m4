// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{DiscordSettings, SettingsSection};
use anima_runtime::integrations::{
    AcpEdit, DiscordEdit, IntegrationError, IntegrationKind, McpEdit, McpTransport, PeerState,
    SecretUpdate,
};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Runtime};
use rusqlite::Connection;
use serde_json::{Value as Json, json};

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

fn seeded_discord(source: &Json) -> (tempfile::TempDir, Connection, Runtime<State>) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let file = paths.data.join("airi.sqlite");
    SettingsRepo::new(Database::open(&file).unwrap())
        .set(DiscordSettings::KEY, source)
        .unwrap();
    let profile = Profile::open(paths).unwrap();
    run(profile.handle().skip_onboarding()).unwrap();
    let mut rt = test_app_with_runtime("integrations", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    rt.frame(0.);
    until(&mut rt, |rt| {
        rt.find("integrations-discord").is_some() && rt.find("integrations-loading").is_none()
    });
    (root, Connection::open(file).unwrap(), rt)
}

fn discord_row(db: &Connection) -> Json {
    let text: String = db
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [DiscordSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn replace_discord_row(db: &Connection, row: &Json) {
    db.execute(
        "UPDATE settings SET value=?1 WHERE key=?2",
        [row.to_string(), DiscordSettings::KEY.to_owned()],
    )
    .unwrap();
}

fn discord_flag(tree: &Value, key: &str, state: &str) -> bool {
    node(tree, key)
        .unwrap_or_else(|| panic!("missing {key}"))
        .get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|flag| flag.as_str() == Some(state)))
}

fn open_discord(rt: &mut Runtime<State>) {
    rt.click("integrations-discord");
    until(rt, |rt| rt.find("discord-save").is_some());
}

fn save_discord(rt: &mut Runtime<State>) {
    rt.click("discord-save");
    until(rt, |rt| rt.find("discord-saved").is_some());
    assert!(rt.find("discord-dirty").is_none());
}

#[test]
fn discord_loads_on_selection_and_offers_the_exact_ordered_local_choices() {
    fn choices<'a>(node: &'a Value, radios: &mut Vec<(&'a str, &'a str)>) {
        if node.get("role").and_then(Value::as_str) == Some("radio-button") {
            radios.push((
                node.get("key").and_then(Value::as_str).unwrap(),
                node.get("name").and_then(Value::as_str).unwrap(),
            ));
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            for child in children {
                choices(child, radios);
            }
        }
    }

    let (_root, _, mut rt) = seeded_discord(&json!({
        "enabled": false, "token": "stored-bot-token", "executionMode": "remote"
    }));
    let before = rt.accessibility_json();
    assert!(node(&before, "integrations-discord").is_some());
    for key in ["discord-execution-remote", "discord-token", "discord-save"] {
        assert!(node(&before, key).is_none());
    }
    assert!(!before.to_string().contains("Bot token configured."));
    open_discord(&mut rt);
    let tree = rt.accessibility_json();
    assert!(tree.to_string().contains("Bot token configured."));
    assert!(!tree.to_string().contains("stored-bot-token"));
    assert!(!discord_flag(&tree, "discord-enabled", "checked"));
    for key in [
        "discord-execution-remote",
        "discord-chat-followup",
        "discord-voice-puppet",
        "discord-call-off",
    ] {
        assert!(discord_flag(&tree, key, "checked"));
    }
    let mut radios = Vec::new();
    choices(&tree, &mut radios);
    assert_eq!(
        radios,
        [
            ("discord-execution-local", "local"),
            ("discord-execution-remote", "remote"),
            ("discord-chat-followup", "followup"),
            ("discord-chat-steer", "steer"),
            ("discord-chat-collect", "collect"),
            ("discord-voice-puppet", "puppet"),
            ("discord-voice-voicenote", "voicenote"),
            ("discord-voice-none", "none"),
            ("discord-call-classic", "classic"),
            ("discord-call-off", "off"),
        ]
    );
}

#[test]
fn discord_retired_call_mode_is_preserved_until_an_explicit_choice() {
    let legacy = json!({"voiceCall":"gemini", "extra":{"keep":true}});
    let (_root, db, mut rt) = seeded_discord(&legacy);
    open_discord(&mut rt);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "discord-call-invalid").is_some());
    assert!(node(&tree, "discord-call-gemini").is_none());
    for key in ["discord-call-off", "discord-call-classic"] {
        assert!(!discord_flag(&tree, key, "checked"));
    }
    assert!(discord_flag(&tree, "discord-save", "disabled"));
    assert_eq!(discord_row(&db), legacy);
    rt.click("discord-call-off");
    assert_eq!(discord_row(&db), legacy);
    save_discord(&mut rt);
    let saved = discord_row(&db);
    assert_eq!(saved["voiceCall"], "off");
    assert_eq!(saved["extra"], legacy["extra"]);
}

#[test]
fn discord_blank_keeps_the_local_token_then_replacement_clears_the_private_editor() {
    let initial = json!({"enabled": false, "executionMode": "local", "token": "stored-bot-token"});
    let (_root, db, mut rt) = seeded_discord(&initial);
    open_discord(&mut rt);
    save_discord(&mut rt);
    assert_eq!(discord_row(&db), initial);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Bot token configured.")
    );
    type_into(&mut rt, "discord-token", "new-bot-token-123");
    assert!(rt.find("discord-saved").is_none());
    assert!(discord_flag(
        &rt.accessibility_json(),
        "discord-clear-token",
        "disabled"
    ));
    save_discord(&mut rt);
    assert!(discord_row(&db)["token"] == "new-bot-token-123");
    let tree = rt.accessibility_json();
    assert!(!tree.to_string().contains("new-bot-token-123"));
    assert!(tree.to_string().contains("Bot token configured."));
    assert!(node(&tree, "discord-token").is_some());
    assert_eq!(value(&rt, "discord-token"), "");
    rt.click("discord-execution-remote");
    rt.click("discord-call-classic");
    save_discord(&mut rt);
    let saved = run(rt.state.runtime_handle().unwrap().discord_settings()).unwrap();
    assert_eq!(saved.execution_mode, "remote");
    assert_eq!(saved.voice_call, "classic");
    assert_eq!(saved.chat_mode, "followup");
    assert_eq!(saved.voice_mode, "puppet");
}

#[test]
fn discord_edits_preserve_extensions_without_replaying_a_projected_credential() {
    let original = json!({
        "enabled": true, "ownerUsername": "alice", "token": "MT-READ-ECHO-LEAK",
        "customOptions": {
            "announceChannel": {"mention": true, "targets": ["general", "bots"], "threshold": 3},
            "legacyFlag": "keep-me"
        }
    });
    let (_root, db, mut rt) = seeded_discord(&original);
    open_discord(&mut rt);
    let handle = rt.state.runtime_handle().unwrap();
    let view = run(handle.discord_settings()).unwrap();
    assert!(view.has_token && view.enabled);
    assert_eq!(view.owner_username, "alice");
    let projection = serde_json::to_value(&view).unwrap();
    assert!(projection.get("token").is_none());
    assert!(!projection.to_string().contains("MT-READ-ECHO-LEAK"));
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("MT-READ-ECHO-LEAK")
    );
    save_discord(&mut rt);
    assert_eq!(discord_row(&db), original);
    rt.click("discord-enabled");
    type_into(&mut rt, "discord-owner-name", "bob");
    assert_eq!(discord_row(&db), original);
    run(handle.save_discord(DiscordEdit {
        settings: view,
        token: SecretUpdate::Set("MT-REPLACEMENT".into()),
    }))
    .unwrap();
    reload(&mut rt);
    save_discord(&mut rt);
    let saved = discord_row(&db);
    assert_eq!(saved["enabled"], false);
    assert_eq!(saved["ownerUsername"], "bob");
    assert_eq!(saved["customOptions"], original["customOptions"]);
    assert!(saved["token"] == "MT-REPLACEMENT");
    assert!(!saved.to_string().contains("MT-READ-ECHO-LEAK"));
    assert!(saved.get("hasToken").is_none());
}

#[test]
fn discord_replacements_preserve_significant_spaces_and_blank_input_keeps_the_whole_row() {
    let mut expected = json!({
        "enabled": true, "ownerUsername": "alice", "ownerUserId": "12345",
        "executionMode": "local", "chatMode": "followup", "voiceMode": "puppet",
        "voiceCall": "off", "token": "fixture-original"
    });
    let (_root, db, mut rt) = seeded_discord(&expected);
    open_discord(&mut rt);
    type_into(&mut rt, "discord-token", "abc123");
    save_discord(&mut rt);
    expected["token"] = json!("abc123");
    assert!(discord_row(&db) == expected);
    assert!(!rt.accessibility_json().to_string().contains("abc123"));
    for blank in ["", " ", "   ", "\t", "\n", " \t\n ", "********"] {
        type_into(&mut rt, "discord-token", blank);
        save_discord(&mut rt);
        assert!(
            discord_row(&db) == expected,
            "blank or masked input changed the row"
        );
    }
    replace_discord_row(&db, &json!({}));
    reload(&mut rt);
    type_into(&mut rt, "discord-token", "  tok  ");
    save_discord(&mut rt);
    assert!(discord_row(&db) == json!({"token": "  tok  "}));
}

#[test]
fn discord_external_changes_rebase_clean_fields_without_losing_a_token_draft() {
    let (_root, db, mut rt) = seeded_discord(&json!({"token": "fixture-old"}));
    open_discord(&mut rt);
    let handle = rt.state.runtime_handle().unwrap();
    let tree = rt.accessibility_json();
    assert!(discord_flag(&tree, "discord-execution-local", "checked"));
    assert!(discord_flag(&tree, "discord-chat-followup", "checked"));
    let mut edit = DiscordEdit::default();
    edit.settings.execution_mode = "remote".into();
    edit.settings.chat_mode = "collect".into();
    edit.token = SecretUpdate::Clear;
    run(handle.save_discord(edit)).unwrap();
    until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("No bot token configured.")
    });
    let tree = rt.accessibility_json();
    assert!(discord_flag(&tree, "discord-execution-remote", "checked"));
    assert!(discord_flag(&tree, "discord-chat-collect", "checked"));
    let clean = discord_row(&db);
    assert!(clean["token"] == "" && clean.get("hasToken").is_none());
    assert_eq!(clean["executionMode"], "remote");
    assert_eq!(clean["chatMode"], "collect");
    save_discord(&mut rt);
    assert_eq!(discord_row(&db), clean);

    type_into(&mut rt, "discord-token", "MT-LOCAL-DRAFT");
    let mut next = DiscordEdit::default();
    next.settings.owner_username = "external owner".into();
    next.settings.enabled = true;
    next.settings.last_registered_version = 41;
    next.settings.voice_mode = "voicenote".into();
    run(handle.save_discord(next)).unwrap();
    until(&mut rt, |rt| {
        value(rt, "discord-owner-name") == "external owner"
    });
    let tree = rt.accessibility_json();
    assert!(discord_flag(&tree, "discord-enabled", "checked"));
    assert!(discord_flag(&tree, "discord-voice-voicenote", "checked"));
    assert!(!tree.to_string().contains("MT-LOCAL-DRAFT"));
    save_discord(&mut rt);
    let saved = discord_row(&db);
    assert!(saved["token"] == "MT-LOCAL-DRAFT");
    assert_eq!(saved["ownerUsername"], "external owner");
    assert_eq!(saved["lastRegisteredVersion"], 41);
    assert_eq!(saved["chatMode"], "followup");
    assert_eq!(saved["enabled"], true);
}

#[test]
fn discord_forget_does_not_follow_a_token_that_was_rotated_elsewhere() {
    let (_root, db, mut rt) = seeded_discord(&json!({"token": "fixture-first"}));
    open_discord(&mut rt);
    rt.click("discord-clear-token");
    assert!(discord_flag(
        &rt.accessibility_json(),
        "discord-clear-token",
        "checked"
    ));
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.save_discord(DiscordEdit {
        token: SecretUpdate::Set("fixture-replacement".into()),
        ..Default::default()
    }))
    .unwrap();
    until(&mut rt, |rt| rt.find("discord-token-choice").is_some());
    let tree = rt.accessibility_json();
    assert!(!discord_flag(&tree, "discord-clear-token", "checked"));
    assert!(discord_flag(&tree, "discord-save", "disabled"));
    rt.click("discord-keep-token");
    save_discord(&mut rt);
    assert!(discord_row(&db)["token"] == "fixture-replacement");
    rt.click("discord-clear-token");
    save_discord(&mut rt);
    assert!(discord_row(&db)["token"] == "");
}

#[test]
fn discord_a_stale_save_requires_review_and_discard_returns_to_the_new_snapshot() {
    let (_root, db, mut rt) = seeded_discord(&json!({"ownerUsername": "alice"}));
    open_discord(&mut rt);
    type_into(&mut rt, "discord-owner-name", "bob");
    rt.click("discord-vision");
    rt.click("discord-dms");
    type_into(&mut rt, "discord-token", "fixture-not-applied");
    let imported = json!({
        "ownerUsername": "fresh owner", "executionMode": "remote", "token": "fixture-imported"
    });
    replace_discord_row(&db, &imported);
    rt.click("discord-save");
    until(&mut rt, |rt| {
        rt.find("discord-save-error").is_some() && rt.find("integrations-loading").is_none()
    });
    let tree = rt.accessibility_json();
    assert!(
        tree.to_string()
            .contains("Discord preferences changed elsewhere")
    );
    assert_eq!(value(&rt, "discord-owner-name"), "bob");
    assert!(discord_flag(&tree, "discord-execution-remote", "checked"));
    assert!(!discord_flag(&tree, "discord-vision", "checked"));
    assert!(discord_flag(&tree, "discord-dms", "checked"));
    assert!(node(&tree, "discord-token-choice").is_some());
    assert!(discord_row(&db) == imported);
    rt.click("discord-discard");
    let tree = rt.accessibility_json();
    assert_eq!(value(&rt, "discord-owner-name"), "fresh owner");
    assert!(discord_flag(&tree, "discord-vision", "checked"));
    assert!(!discord_flag(&tree, "discord-dms", "checked"));
    assert!(node(&tree, "discord-save-error").is_none() && node(&tree, "discord-dirty").is_none());
    assert!(!discord_flag(&tree, "integrations-mcp", "disabled"));
    assert!(!discord_flag(&tree, "discord-save", "disabled"));
    assert!(discord_row(&db) == imported);
}

fn assert_local_discord_notice(tree: &Value) {
    let notice = node(tree, "discord-unavailable").unwrap().to_string();
    assert!(notice.contains("messaging and voice are not available"));
    assert!(notice.contains("stored locally; saving does not sign in or connect"));
    assert!(node(tree, "discord-start").is_none() && node(tree, "discord-stop").is_none());
}

#[test]
fn discord_unavailable_start_refreshes_stopped_status_and_stop_revokes_consent() {
    let (_root, _, mut rt) = seeded_discord(&json!({"enabled": true, "token": "fixture-token"}));
    open_discord(&mut rt);
    let handle = rt.state.runtime_handle().unwrap();
    let status = run(handle.discord_status()).unwrap();
    assert!(status.has_token && !status.available && !status.running);
    let consent = handle
        .confirm_integration_start(IntegrationKind::Discord, "discord")
        .unwrap();
    assert!(matches!(
        run(handle.discord_start(consent)),
        Err(IntegrationError::Unavailable)
    ));
    reload(&mut rt);
    let tree = rt.accessibility_json();
    assert_local_discord_notice(&tree);
    assert!(!tree.to_string().contains("Discord flag on"));
    assert!(!run(handle.discord_status()).unwrap().running);
    let pending = handle
        .confirm_integration_start(IntegrationKind::Discord, "discord")
        .unwrap();
    run(handle.discord_stop()).unwrap();
    assert!(matches!(
        run(handle.discord_start(pending)),
        Err(IntegrationError::ConsentExpired)
    ));
    assert!(!run(handle.discord_status()).unwrap().running);
    assert!(run(handle.discord_settings()).unwrap().enabled);
}

fn watch_discord_writes(db: &Connection) {
    db.execute_batch(
        "CREATE TABLE discord_writes (owner TEXT);
         CREATE TRIGGER count_discord AFTER UPDATE ON settings WHEN NEW.key='settings/discord'
         BEGIN INSERT INTO discord_writes VALUES(json_extract(NEW.value,'$.ownerUsername')); END;",
    )
    .unwrap();
}

fn reject_discord_writes(db: &Connection) {
    db.execute_batch(
        "CREATE TRIGGER refuse_discord BEFORE UPDATE ON settings WHEN NEW.key='settings/discord'
         BEGIN SELECT RAISE(ABORT, 'private write diagnostic: token=MT-SECRET-IN-ERROR'); END;
         BEGIN IMMEDIATE;",
    )
    .unwrap();
}

fn assert_discord_locked(rt: &Runtime<State>, pending: bool) {
    let tree = rt.accessibility_json();
    for key in ["discord-save", "discord-token", "discord-execution-remote"] {
        assert_eq!(discord_flag(&tree, key, "disabled"), pending, "{key}");
    }
    assert_eq!(node(&tree, "discord-saving").is_some(), pending);
    if pending {
        assert!(node(&tree, "discord-saved").is_none());
    }
}

#[test]
fn discord_pending_save_locks_edits_and_double_activation_commits_only_once() {
    let (_root, db, mut rt) = seeded_discord(&json!({"ownerUsername":"alice"}));
    open_discord(&mut rt);
    type_into(&mut rt, "discord-owner-name", "bob");
    watch_discord_writes(&db);
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    rt.click("discord-save");
    assert_discord_locked(&rt, true);
    rt.click("discord-save");
    rt.click("discord-execution-remote");
    assert_discord_locked(&rt, true);
    assert_eq!(discord_row(&db)["ownerUsername"], "alice");
    db.execute_batch("COMMIT").unwrap();
    until(&mut rt, |rt| rt.find("discord-saved").is_some());
    assert_discord_locked(&rt, false);
    let owners: String = db
        .query_row(
            "SELECT group_concat(owner) FROM discord_writes",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(owners, "bob");
    let saved = run(rt.state.runtime_handle().unwrap().discord_settings()).unwrap();
    assert_eq!(saved.owner_username, "bob");
    assert_eq!(saved.execution_mode, "local");
}

#[test]
fn discord_denied_save_unlocks_the_draft_without_leaking_storage_errors() {
    let initial = json!({"ownerUsername":"alice", "token":"fixture-original"});
    let (_root, db, mut rt) = seeded_discord(&initial);
    open_discord(&mut rt);
    type_into(&mut rt, "discord-owner-name", "bob");
    reject_discord_writes(&db);
    rt.click("discord-save");
    assert_discord_locked(&rt, true);
    db.execute_batch("COMMIT").unwrap();
    until(&mut rt, |rt| rt.find("discord-save-error").is_some());
    assert_discord_locked(&rt, false);
    let tree = rt.accessibility_json();
    assert!(
        tree.to_string()
            .contains("Couldn’t save Discord preferences")
    );
    assert!(!tree.to_string().contains("private write diagnostic"));
    assert!(node(&tree, "discord-saved").is_none());
    assert_eq!(value(&rt, "discord-owner-name"), "bob");
    assert_eq!(discord_row(&db), initial);
    assert!(discord_flag(&tree, "integrations-mcp", "disabled"));
    assert!(discord_flag(&tree, "integrations-acp", "disabled"));
    type_into(&mut rt, "discord-owner-name", "carol");
    db.execute_batch("DROP TRIGGER refuse_discord").unwrap();
    save_discord(&mut rt);
    assert!(rt.find("discord-save-error").is_none());
    assert_eq!(discord_row(&db)["ownerUsername"], "carol");
    assert!(discord_row(&db)["token"] == "fixture-original");
}

#[test]
fn discord_rejected_private_save_survives_back_and_quit_and_requires_a_new_token_choice() {
    let initial = json!({"ownerUsername":"alice", "token":"fixture-original"});
    let (_root, db, mut rt) = seeded_discord(&initial);
    open_discord(&mut rt);
    type_into(&mut rt, "discord-owner-name", "bob");
    type_into(&mut rt, "discord-token", "MT-SECRET-IN-ERROR");
    reject_discord_writes(&db);
    rt.click("discord-save");
    assert_discord_locked(&rt, true);
    rt.click("back");
    assert_ne!(rt.state.screen, Screen::Integrations);
    rt.request_quit(rune::QuitReason::User);
    rt.frame(0.);
    assert!(rt.state.runtime_handle().is_some());
    db.execute_batch("COMMIT").unwrap();
    until(&mut rt, |rt| {
        rt.state.screen == Screen::Integrations && rt.find("discord-save-error").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(discord_flag(&tree, "integrations-discord", "selected"));
    assert!(
        tree.to_string()
            .contains("Couldn’t save Discord preferences")
    );
    assert!(!tree.to_string().contains("MT-SECRET-IN-ERROR"));
    assert!(!tree.to_string().contains("private write diagnostic"));
    assert!(node(&tree, "discord-token-choice").is_some());
    assert!(node(&tree, "discord-saved").is_none());
    assert_eq!(value(&rt, "discord-owner-name"), "bob");
    assert_eq!(value(&rt, "discord-token"), "");
    assert!(!discord_flag(&tree, "discord-token", "disabled"));
    assert!(discord_flag(&tree, "discord-save", "disabled"));
    assert_eq!(discord_row(&db), initial);
    db.execute_batch("DROP TRIGGER refuse_discord").unwrap();
    type_into(&mut rt, "discord-token", "  ");
    assert!(discord_flag(
        &rt.accessibility_json(),
        "discord-save",
        "disabled"
    ));
    type_into(&mut rt, "discord-token", "fixture-retry");
    save_discord(&mut rt);
    assert!(rt.find("discord-save-error").is_none());
    let saved = discord_row(&db);
    assert!(saved["token"] == "fixture-retry");
    assert_eq!(saved["ownerUsername"], "bob");
}

#[test]
fn discord_unreadable_rows_and_invalid_saved_choices_require_explicit_repair() {
    let malformed = json!({"ownerUsername":false, "token":"fixture-private"});
    let (_root, db, mut rt) = seeded_discord(&malformed);
    rt.click("integrations-discord");
    until(&mut rt, |rt| rt.find("discord-read-error").is_some());
    assert!(rt.find("discord-save").is_none());
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("fixture-private")
    );
    assert_eq!(discord_row(&db), malformed);
    let choices = json!({
        "executionMode":"future-private-mode", "chatMode":"", "voiceMode":"unknown",
        "voiceCall":"OFF", "token":"fixture-private", "extra":{"custom":1}
    });
    replace_discord_row(&db, &choices);
    rt.click("discord-retry");
    until(&mut rt, |rt| rt.find("discord-execution-invalid").is_some());
    assert!(rt.find("discord-read-error").is_none());
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("future-private-mode")
    );
    for (key, choice) in [
        ("execution", "local"),
        ("chat", "steer"),
        ("voice", "none"),
        ("call", "classic"),
    ] {
        assert!(rt.find(&format!("discord-{key}-invalid")).is_some());
        assert!(discord_flag(
            &rt.accessibility_json(),
            "discord-save",
            "disabled"
        ));
        rt.click(&format!("discord-{key}-{choice}"));
    }
    assert_eq!(discord_row(&db), choices);
    save_discord(&mut rt);
    let saved = discord_row(&db);
    assert_eq!(saved["executionMode"], "local");
    assert_eq!(saved["chatMode"], "steer");
    assert_eq!(saved["voiceMode"], "none");
    assert_eq!(saved["voiceCall"], "classic");
    assert_eq!(saved["extra"], choices["extra"]);
    assert!(saved["token"] == "fixture-private");
}

#[test]
fn discord_does_not_show_a_success_receipt_on_a_superseding_saved_value() {
    let (_root, db, mut rt) = seeded_discord(&json!({"ownerUsername":"alice"}));
    open_discord(&mut rt);
    type_into(&mut rt, "discord-owner-name", "bob");
    db.execute_batch(
        "CREATE TRIGGER replace_discord AFTER UPDATE ON settings
         WHEN NEW.key='settings/discord' AND json_extract(NEW.value,'$.ownerUsername')='bob'
         BEGIN UPDATE settings SET value=json_set(NEW.value,'$.ownerUsername','carol')
         WHERE key=NEW.key; END;",
    )
    .unwrap();
    rt.click("discord-save");
    until(&mut rt, |rt| value(rt, "discord-owner-name") == "carol");
    assert_eq!(discord_row(&db)["ownerUsername"], "carol");
    assert!(rt.find("discord-saved").is_none() && rt.find("discord-save-error").is_none());
    assert!(!discord_flag(
        &rt.accessibility_json(),
        "discord-save",
        "disabled"
    ));
}

#[test]
fn discord_retry_after_a_committed_clear_reads_only_and_cannot_erase_a_later_token() {
    let (_root, db, mut rt) = seeded_discord(&json!({"token":"fixture-first"}));
    open_discord(&mut rt);
    db.execute_batch(
        "CREATE TRIGGER unreadable_discord AFTER UPDATE ON settings
         WHEN NEW.key='settings/discord' AND json_type(NEW.value)='object'
         BEGIN UPDATE settings SET value='[]' WHERE key=NEW.key; END;",
    )
    .unwrap();
    rt.click("discord-clear-token");
    rt.click("discord-save");
    until(&mut rt, |rt| rt.find("discord-read-error").is_some());
    let tree = rt.accessibility_json();
    assert!(tree.to_string().contains("Your changes were written"));
    assert!(node(&tree, "discord-save-error").is_none());
    assert!(node(&tree, "discord-saved").is_none());
    assert!(node(&tree, "discord-save").is_none());
    db.execute_batch("DROP TRIGGER unreadable_discord").unwrap();
    let repaired = json!({"token":"fixture-replacement", "ownerUsername":"new owner"});
    replace_discord_row(&db, &repaired);
    rt.click("discord-retry");
    until(&mut rt, |rt| value(rt, "discord-owner-name") == "new owner");
    let tree = rt.accessibility_json();
    assert!(!discord_flag(&tree, "discord-clear-token", "checked"));
    assert!(tree.to_string().contains("Bot token configured."));
    assert!(node(&tree, "discord-saved").is_none());
    assert_eq!(discord_row(&db), repaired);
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
    rt.click("discord-call-classic");
    rt.click("discord-save");
    until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "discord-saved").is_some()
    });
    let saved = run(handle.discord_settings()).unwrap();
    assert_eq!(saved.owner_username, "my unsaved edit");
    assert_eq!(saved.execution_mode, "remote");
    assert_eq!(saved.voice_call, "classic");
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
    assert!(saved.enabled && saved.has_token);
    let status = run(handle.discord_status()).unwrap();
    assert!(status.has_token && !status.available && !status.running);
    let tree = rt.accessibility_json();
    assert!(discord_flag(&tree, "discord-enabled", "checked"));
    assert_local_discord_notice(&tree);
    let visible = tree.to_string();
    assert!(visible.contains("Bot token configured."));
    assert!(!visible.contains("MT-private-discord-canary"));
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
