// SPDX-License-Identifier: MIT
//! Live-daemon WebSocket E2E tests for dating-sim and awareness/vision flow.
//! Exercises `dating_sim.*`, `vision.describe`, `core.status`, and settings
//! round-trips against a real `anima-daemon` binary over WebSocket.

mod common;

use common::{MockOpenAiServer, TestDaemon, WsClient};
use serde_json::{json, Value};

async fn save_provider(client: &mut WsClient, mock: &MockOpenAiServer, id: &str, model: &str) {
    client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": id,
                "kind": "open-ai-compatible",
                "baseUrl": mock.base_url(),
                "apiKey": "sk-isolated-int-112",
                "model": model,
                "enabled": true
            }),
        )
        .await;
}

#[tokio::test]
async fn dating_sim_get_returns_empty_state_for_unknown_character() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    let reply = client
        .rpc_expect_ok(
            "dating_sim.get",
            json!({"character_id": "no-such-character"}),
        )
        .await;
    assert_eq!(reply["state_json"], "");
}

#[tokio::test]
async fn dating_sim_set_and_get_roundtrip() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    let state = r#"{"enabled":true,"variables":{"intimacy":7.0,"tension":30.0,"mood":50.0}}"#;
    client
        .rpc_expect_ok(
            "dating_sim.set",
            json!({"character_id": "aria", "state_json": state}),
        )
        .await;
    let reply = client
        .rpc_expect_ok(
            "dating_sim.get",
            json!({"character_id": "aria"}),
        )
        .await;
    assert_eq!(reply["state_json"], state);
}

#[tokio::test]
async fn dating_sim_evaluate_intimacy_gating_off() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client
        .rpc_expect_ok(
            "settings.set",
            json!({"section": "dating-sim", "settings": {"intimacyGating": false}}),
        )
        .await;
    let input = json!({
        "input": "{\"intimacyChange\":9,\"tensionChange\":-2,\"mood\":\"calm\"}",
        "intimacy": 12.0,
        "tension": 40.0,
    });
    let reply = client.rpc_expect_ok("dating_sim.evaluate", input).await;
    assert_eq!(reply["intimacy"], 12.0);
    assert_eq!(reply["tension"], 38.0);
    assert_eq!(reply["mood"], "calm");
}

#[tokio::test]
async fn dating_sim_evaluate_intimacy_gating_on() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client
        .rpc_expect_ok(
            "settings.set",
            json!({"section": "dating-sim", "settings": {"intimacyGating": true}}),
        )
        .await;
    let input = json!({
        "input": "{\"intimacyChange\":9,\"tensionChange\":-2,\"mood\":\"calm\"}",
        "intimacy": 12.0,
        "tension": 40.0,
    });
    let reply = client.rpc_expect_ok("dating_sim.evaluate", input).await;
    assert_eq!(reply["intimacy"], 21.0);
    assert_eq!(reply["tension"], 38.0);
    assert_eq!(reply["mood"], "calm");
}

#[tokio::test]
async fn dating_sim_generate_narrative_uses_saved_provider() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;
    save_provider(&mut client, &mock, "openai", "narrative-model").await;
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "chat-provider",
                "settings": {"activeProvider": "openai", "activeModel": "narrative-model"}
            }),
        )
        .await;
    let narrative = r#"{"subtitle":"A quiet smile.","topics":["Look at Orion","Share tea"]}"#;
    mock.set_chat_response(narrative);
    mock.set_chat_chunks(vec![narrative.to_string()]);
    let reply = client
        .rpc_expect_ok(
            "dating_sim.generate_narrative",
            json!({
                "context": "Recent conversation\nNewest conversation",
                "mood": 42.0,
                "intimacy": 12.0
            }),
        )
        .await;
    assert_eq!(reply["subtitle"], "A quiet smile.");
    assert_eq!(reply["providerId"], "openai");
    assert_eq!(reply["model"], "narrative-model");
}

#[tokio::test]
async fn vision_describe_uses_saved_provider_settings() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;
    save_provider(&mut client, &mock, "openai-compatible", "vision-row-model").await;
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "vision",
                "settings": {
                    "activeProvider": "openai-compatible",
                    "activeModel": "vision-model",
                    "strategy": "forward",
                    "promptShim": "React to the picture in character.",
                    "promptShimForward": "Find the chart labels for the main character.",
                    "witnessEnabled": false,
                    "contextWindow": 0
                }
            }),
        )
        .await;
    let image = json!({"imageB64": "aGVsbG8=", "mimeType": "image/png"});
    let reply = client.rpc_expect_ok("vision.describe", image.clone()).await;
    assert_eq!(reply["providerId"], "openai-compatible");
    assert_eq!(reply["model"], "vision-model");
}

#[tokio::test]
async fn vision_describe_explicit_provider_override() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;
    save_provider(&mut client, &mock, "openai", "row-model").await;
    save_provider(&mut client, &mock, "openai-compatible", "vision-row-model").await;
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "vision",
                "settings": {
                    "activeProvider": "openai-compatible",
                    "activeModel": "vision-model",
                    "strategy": "direct",
                    "promptShim": "React to the picture in character."
                }
            }),
        )
        .await;
    let _image = json!({"imageB64": "aGVsbG8=", "mimeType": "image/png"});
    let reply = client
        .rpc_expect_ok(
            "vision.describe",
            json!({
                "imageB64": "aGVsbG8=", "mimeType": "image/png",
                "providerId": "openai", "model": "request-model", "prompt": "Read the title."
            }),
        )
        .await;
    assert_eq!(reply["providerId"], "openai");
    assert_eq!(reply["model"], "request-model");
}

#[tokio::test]
async fn core_status_reports_daemon_health() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    let reply = client.rpc_expect_ok("core.status", json!({})).await;
    assert_eq!(reply["app"], "anima-daemon");
    assert_eq!(reply["coreAvailable"], true);
    assert_eq!(reply["storeAvailable"], true);
    assert_eq!(reply["storeHealth"], "ok");
    assert_eq!(reply["protocol"], "airi-channel/1");
    assert!(reply.get("sessionCount").and_then(Value::as_u64).is_some());
    assert!(reply.get("messageCount").and_then(Value::as_u64).is_some());
}
