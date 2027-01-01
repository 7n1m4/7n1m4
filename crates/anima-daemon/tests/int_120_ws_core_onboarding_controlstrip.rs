// SPDX-License-Identifier: MIT
//! Live-daemon WebSocket integration tests for core status, onboarding
//! starter commit, control-strip dispatch, and event subscribe/unsubscribe.
//!
//! Verbs exercised: `core.status`, `runtime.ping`, `onboarding.commit_starter`,
//! `control_strip.dispatch`, `event.subscribe`, `event.unsubscribe`.
//! Topics: `presence.changed`, `settings.changed`.

mod common;

use std::time::Duration;

use common::TestDaemon;
use serde_json::{json, Value};

/// Minimal valid CCv2 card document for onboarding starter commits.
fn starter_card_doc(name: &str) -> Value {
    json!({
        "spec": "chara_card_v2",
        "spec_version": "2.0",
        "data": {
            "name": name,
            "description": "Test companion",
            "personality": "",
            "scenario": "",
            "mes_example": "",
            "alternate_greetings": [],
            "first_message": "",
            "tier": "normal",
            "system_prompt": "",
            "group_only_chats": false,
            "background_images": [],
            "position": {}
        }
    })
}

/// 1. `core.status` and `runtime.ping` return correct shapes with no secrets.
#[tokio::test]
async fn core_status_and_runtime_ping_shapes() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    // runtime.ping: pong, time, uptimeSeconds present.
    let ping = client.rpc_expect_ok("runtime.ping", json!({})).await;
    assert_eq!(ping["pong"], true);
    assert!(ping["time"].as_u64().unwrap_or(0) > 0);
    assert!(ping["uptimeSeconds"].is_u64());

    // core.status: all expected fields, no secret leakage.
    let status = client.rpc_expect_ok("core.status", json!({})).await;
    assert_eq!(status["coreAvailable"], true);
    assert_eq!(status["storeAvailable"], true);
    assert_eq!(status["storeHealth"], "ok");
    assert_eq!(status["protocol"], "airi-channel/1");
    assert!(status["app"].as_str().unwrap_or("").contains("anima"));
    assert!(!status["version"].as_str().unwrap_or("").is_empty());
    assert!(status["sessionCount"].is_u64());
    assert!(status["messageCount"].is_u64());

    // No secret-bearing fields in the reply.
    let raw = status.to_string();
    assert!(
        !raw.contains(daemon.auth_token()),
        "core.status must not leak auth token"
    );
    assert!(status.get("authToken").is_none());
    assert!(status.get("token").is_none());

    // Second identical call must not emit a spurious status.changed event.
    let _ = client.rpc_expect_ok("core.status", json!({})).await;
    assert!(
        client.recv_frame(Duration::from_millis(150)).await.is_err(),
        "unchanged core.status must be deduplicated (no status.changed frame)"
    );

    client.close().await;
}

/// 2. `event.subscribe` / `event.unsubscribe` for `presence.changed` and
///    `settings.changed`: valid topics, error paths, and topic set tracking.
#[tokio::test]
async fn event_subscribe_unsubscribe_topics_and_errors() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    // Subscribe to both target topics.
    let sub = client
        .subscribe(&["presence.changed", "settings.changed"])
        .await;
    let topics: Vec<&str> = sub["topics"]
        .as_array()
        .expect("topics array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        topics.contains(&"presence.changed"),
        "presence.changed must be in subscribed set"
    );
    assert!(
        topics.contains(&"settings.changed"),
        "settings.changed must be in subscribed set"
    );

    // Unsubscribe from presence.changed only.
    let unsub = client.unsubscribe(&["presence.changed"]).await;
    let remaining: Vec<&str> = unsub["topics"]
        .as_array()
        .expect("remaining topics")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(remaining.contains(&"settings.changed"));
    assert!(!remaining.contains(&"presence.changed"));

    // Error: unknown topic.
    client
        .rpc_expect_err(
            "event.subscribe",
            json!({ "topics": ["not.a.real.topic"] }),
            "rpc_bad_topic",
        )
        .await;

    // Error: empty topics array.
    client
        .rpc_expect_err("event.subscribe", json!({ "topics": [] }), "rpc_bad_topics")
        .await;

    // Error: topics field is not an array.
    client
        .rpc_expect_err(
            "event.unsubscribe",
            json!({ "topics": 123 }),
            "rpc_bad_topics",
        )
        .await;

    client.close().await;
}

/// 3. `settings.changed` event is delivered with correct section on
///    `settings.set` and on `control_strip.dispatch`.
#[tokio::test]
async fn settings_changed_event_delivered_with_section() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    // settings.set triggers settings.changed with section "general".
    client
        .rpc_expect_ok(
            "settings.set",
            json!({ "section": "general", "settings": { "language": "ja" } }),
        )
        .await;
    let ev = client
        .next_event_matching(
            "settings.changed",
            |e| e["data"]["section"].as_str() == Some("general"),
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(ev["topic"], "settings.changed");
    assert!(ev["data"]["section"].as_str().is_some());
    assert!(ev["data"]["ts_ms"].as_u64().unwrap_or(0) > 0);

    // control_strip.dispatch "stage" triggers settings.changed with section "stage-window".
    client
        .rpc_expect_ok("control_strip.dispatch", json!({ "action": "stage" }))
        .await;
    let ev2 = client
        .next_event_matching(
            "settings.changed",
            |e| e["data"]["section"].as_str() == Some("stage-window"),
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(ev2["data"]["section"], "stage-window");

    // control_strip.dispatch "caption" triggers settings.changed with section "control-strip".
    client
        .rpc_expect_ok("control_strip.dispatch", json!({ "action": "caption" }))
        .await;
    let ev3 = client
        .next_event_matching(
            "settings.changed",
            |e| e["data"]["section"].as_str() == Some("control-strip"),
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(ev3["data"]["section"], "control-strip");

    client.close().await;
}

/// 4. `onboarding.commit_starter` creates a card and sets onboarding flags
///    atomically; reply carries id and name.
#[tokio::test]
async fn onboarding_commit_starter_creates_card_and_flags() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    let doc = starter_card_doc("Aria");
    let reply = client
        .rpc_expect_ok(
            "onboarding.commit_starter",
            json!({ "name": "Aria", "document": doc }),
        )
        .await;

    let card_id = reply["id"].as_str().expect("card id in reply");
    assert!(!card_id.is_empty());
    assert_eq!(reply["name"], "Aria");

    // Card is retrievable via cards.get; reply is {card: {...}}.
    let fetched = client
        .rpc_expect_ok("cards.get", json!({ "id": card_id }))
        .await;
    let card_doc = fetched["card"]
        .as_object()
        .expect("card object in cards.get reply");
    assert_eq!(card_doc["data"]["name"], "Aria");

    // Onboarding settings now reflect completed=true, skipped=false.
    let onboard_settings = client
        .rpc_expect_ok("settings.get", json!({ "section": "onboarding" }))
        .await;
    let stored: Value = serde_json::from_str(
        onboard_settings["settings"]
            .as_str()
            .expect("settings string"),
    )
    .expect("onboarding settings valid json");
    assert_eq!(stored["onboarding/v3-completed"], true);
    assert_eq!(stored["onboarding/v3-skipped"], false);

    // settings.changed for onboarding section was emitted.
    let _ = client
        .next_event_matching(
            "settings.changed",
            |e| e["data"]["section"].as_str() == Some("onboarding"),
            Duration::from_secs(5),
        )
        .await;

    client.close().await;
}

/// 5. `onboarding.commit_starter` rejects blank name without writing.
#[tokio::test]
async fn onboarding_commit_starter_rejects_blank_name() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    client
        .rpc_expect_err(
            "onboarding.commit_starter",
            json!({ "name": "   ", "document": starter_card_doc("X") }),
            "rpc_handler_error",
        )
        .await;

    // No card was created: cards.list is empty.
    let list = client.rpc_expect_ok("cards.list", json!({})).await;
    assert_eq!(list["cards"].as_array().map(|a| a.len()), Some(0));

    client.close().await;
}

/// 6. `control_strip.dispatch` toggles correctly and rejects unknown actions.
#[tokio::test]
async fn control_strip_dispatch_toggle_and_unknown_action() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    // Explicit set: stage visible=true.
    let r1 = client
        .rpc_expect_ok(
            "control_strip.dispatch",
            json!({ "action": "stage", "visible": true }),
        )
        .await;
    assert_eq!(r1["action"], "stage");
    assert_eq!(r1["visible"], true);
    let _ = client
        .next_event_matching(
            "settings.changed",
            |e| e["data"]["section"].as_str() == Some("stage-window"),
            Duration::from_secs(5),
        )
        .await;

    // Toggle without explicit visible: flips to false.
    let r2 = client
        .rpc_expect_ok("control_strip.dispatch", json!({ "action": "stage" }))
        .await;
    assert_eq!(r2["visible"], false);
    let _ = client
        .next_event_matching(
            "settings.changed",
            |e| e["data"]["section"].as_str() == Some("stage-window"),
            Duration::from_secs(5),
        )
        .await;

    // Caption explicit set.
    let r3 = client
        .rpc_expect_ok(
            "control_strip.dispatch",
            json!({ "action": "caption", "visible": true }),
        )
        .await;
    assert_eq!(r3["action"], "caption");
    assert_eq!(r3["visible"], true);
    let _ = client
        .next_event_matching(
            "settings.changed",
            |e| e["data"]["section"].as_str() == Some("control-strip"),
            Duration::from_secs(5),
        )
        .await;

    // Unknown action: typed error, not rpc_unknown_method.
    client
        .rpc_expect_err(
            "control_strip.dispatch",
            json!({ "action": "bogus_button" }),
            "rpc_handler_error",
        )
        .await;

    client.close().await;
}

/// 7. Gated verbs return `rpc_actions_disabled` when `allowActions` is false.
#[tokio::test]
async fn gated_verbs_blocked_when_allow_actions_false() {
    let daemon = TestDaemon::start_with_actions(false);
    let mut client = daemon.connect().await;

    for (action, payload) in [
        (
            "control_strip.dispatch",
            json!({ "action": "stage", "visible": true }),
        ),
        (
            "onboarding.commit_starter",
            json!({ "name": "X", "document": starter_card_doc("X") }),
        ),
    ] {
        client
            .rpc_expect_err(action, payload, "rpc_actions_disabled")
            .await;
    }

    // Non-gated verbs still work.
    client.rpc_expect_ok("core.status", json!({})).await;
    client.rpc_expect_ok("runtime.ping", json!({})).await;

    client.close().await;
}
