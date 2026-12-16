// SPDX-License-Identifier: MIT
//! Saved module settings must reach the real daemon's inference consumers.

mod common;

use std::time::Duration;

use common::{MockOpenAiServer, TestDaemon, WsClient};
use serde_json::{json, Value};

async fn save_settings(client: &mut WsClient, section: &str, settings: Value) {
    client
        .rpc_expect_ok(
            "settings.set",
            json!({"section": section, "settings": settings}),
        )
        .await;
}

async fn save_provider(client: &mut WsClient, mock: &MockOpenAiServer, id: &str, model: &str) {
    client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": id,
                "kind": "open-ai-compatible",
                "baseUrl": mock.base_url(),
                "apiKey": "sk-isolated-a20-test",
                "model": model,
                "enabled": true
            }),
        )
        .await;
}

fn completion_request(mock: &MockOpenAiServer) -> Value {
    let requests = mock.requests();
    let request = requests
        .iter()
        .find(|r| r.path.ends_with("/chat/completions"))
        .expect("inference must reach the configured loopback provider");
    serde_json::from_slice(&request.body).unwrap()
}

fn system_text(request: &Value) -> String {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "system")
        .filter_map(|message| message["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn chat_prompt(client: &mut WsClient, mock: &MockOpenAiServer) -> String {
    let session = client
        .rpc_expect_ok("sessions.create", json!({"title": "Settings regression"}))
        .await;
    mock.clear_requests();
    let ack = client
        .rpc_expect_ok(
            "chat.send",
            json!({
                "sessionId": session["sessionId"],
                "content": "Tell me about the stars.",
                "persona": {"systemPrompt": "You are an astronomer."}
            }),
        )
        .await;
    let terminal = client
        .next_event_matching(
            "token.delta",
            |event| {
                event["data"]["session_id"] == ack["sessionId"] && event["data"]["final"] == true
            },
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(terminal["data"]["reason"], "complete");
    system_text(&completion_request(mock))
}

#[tokio::test]
async fn vision_uses_its_saved_provider_model_and_strategy_prompt_before_chat_defaults() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;
    save_provider(&mut client, &mock, "openai", "row-model").await;
    save_settings(
        &mut client,
        "chat-provider",
        json!({"activeProvider": "openai", "activeModel": "chat-model"}),
    )
    .await;
    save_provider(&mut client, &mock, "openai-compatible", "vision-row-model").await;
    save_settings(
        &mut client,
        "vision",
        json!({
            "activeProvider": "openai-compatible",
            "activeModel": "vision-model",
            "strategy": "forward",
            "promptShim": "React to the picture in character.",
            "promptShimForward": "Find the chart labels for the main character.",
            "witnessEnabled": false,
            "contextWindow": 0
        }),
    )
    .await;
    let image = json!({"imageB64": "aGVsbG8=", "mimeType": "image/png"});
    let reply = client.rpc_expect_ok("vision.describe", image.clone()).await;
    assert_eq!(reply["providerId"], "openai-compatible");
    assert_eq!(reply["model"], "vision-model");
    let request = completion_request(&mock);
    assert!(request
        .to_string()
        .contains("Find the chart labels for the main character."));
    assert_eq!(request["max_tokens"], 1024);

    mock.clear_requests();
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
    let request = completion_request(&mock).to_string();
    assert!(request.contains("Read the title."));
    assert!(!request.contains("Find the chart labels"));

    save_settings(&mut client, "vision", json!({"strategy": "direct"})).await;
    mock.clear_requests();
    client.rpc_expect_ok("vision.describe", image.clone()).await;
    assert!(completion_request(&mock)
        .to_string()
        .contains("React to the picture in character."));

    save_settings(
        &mut client,
        "vision",
        json!({"promptShim": "x".repeat(2049)}),
    )
    .await;
    mock.clear_requests();
    let (_, error) = client
        .rpc_expect_err("vision.describe", image, "rpc_handler_error")
        .await;
    assert!(error.contains("prompt too large"), "{error}");
    assert!(
        mock.requests().is_empty(),
        "saved prompts cannot bypass the RPC cap"
    );
}

#[tokio::test]
async fn dating_evaluation_can_disable_intimacy_changes_without_disabling_mood_or_tension() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    save_settings(&mut client, "dating-sim", json!({"intimacyGating": false})).await;
    let input = json!({
        "input": "{\"intimacyChange\":9,\"tensionChange\":-2,\"mood\":\"calm\"}",
        "intimacy": 12.0, "tension": 40.0
    });
    let reply = client
        .rpc_expect_ok("dating_sim.evaluate", input.clone())
        .await;
    assert_eq!(reply["intimacy"], 12.0);
    assert_eq!(reply["tension"], 38.0);
    assert_eq!(reply["mood"], "calm");
    save_settings(&mut client, "dating-sim", json!({"intimacyGating": true})).await;
    let reply = client.rpc_expect_ok("dating_sim.evaluate", input).await;
    assert_eq!(reply["intimacy"], 21.0);
}

#[tokio::test]
async fn dating_narrative_uses_saved_context_depth_and_gameplay_hints() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;
    save_provider(&mut client, &mock, "openai", "row-model").await;
    save_settings(
        &mut client,
        "dating-sim",
        json!({
            "contextDepth": 2,
            "intimacyGating": false,
            "branchingChoices": false,
            "gameMode": "open_ended",
            "maxScore": 23,
            "maxTurns": 31,
            "lightningRounds": true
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
                "context": "Old discarded turn\nRecent conversation\nNewest conversation",
                "mood": 42.0, "intimacy": 12.0
            }),
        )
        .await;
    assert_eq!(reply["subtitle"], "A quiet smile.");
    let request = completion_request(&mock);
    let prompt = system_text(&request);
    assert!(prompt.contains("Game mode: open_ended"), "{prompt}");
    assert!(prompt.contains("Maximum score: 23"), "{prompt}");
    assert!(prompt.contains("Maximum turns: 31"), "{prompt}");
    assert!(prompt.contains("Branching choices: disabled"), "{prompt}");
    assert!(prompt.contains("Lightning rounds: enabled"), "{prompt}");
    assert!(!prompt.contains("Current intimacy:"), "{prompt}");
    let context = request["messages"][1]["content"].as_str().unwrap();
    assert!(!context.contains("Old discarded turn"), "{context}");
    assert!(
        context.contains("Recent conversation\nNewest conversation"),
        "{context}"
    );
}

#[tokio::test]
async fn chat_injects_only_an_explicitly_saved_nonempty_user_profile() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;
    save_provider(&mut client, &mock, "openai", "row-model").await;
    client.subscribe(&["token.delta"]).await;
    let original = chat_prompt(&mut client, &mock).await;
    assert!(!original.contains("[User Profile]"));
    assert!(!original.contains("Richy"));
    save_settings(
        &mut client,
        "user-profile",
        json!({
            "name": "Ada", "description": "Builds telescopes.",
            "prompt": "Prefer direct explanations.", "voiceProfileId": "voice-only-not-a-prompt"
        }),
    )
    .await;
    let prompt = chat_prompt(&mut client, &mock).await;
    assert!(
        prompt.starts_with("You are an astronomer.\n\n[User Profile]\n"),
        "{prompt}"
    );
    assert!(
        prompt.contains(
            "Name: Ada\nDescription: Builds telescopes.\nPrompt: Prefer direct explanations."
        ),
        "{prompt}"
    );
    assert!(!prompt.contains("voice-only-not-a-prompt"));
    save_settings(
        &mut client,
        "user-profile",
        json!({"name": "  ", "description": "", "prompt": "\n"}),
    )
    .await;
    let empty = chat_prompt(&mut client, &mock).await;
    assert!(!empty.contains("[User Profile]"), "{empty}");
    assert!(empty.starts_with("You are an astronomer.\n"));
}

#[tokio::test]
async fn consciousness_custom_model_reaches_inference_and_clearing_it_restores_catalog_model() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;
    save_provider(&mut client, &mock, "openai", "row-model").await;
    save_settings(
        &mut client,
        "consciousness",
        json!({"activeProvider": "openai", "activeModel": "catalog-model", "activeCustomModel": "private-model"}),
    )
    .await;
    let payload = json!({"messages": [{"role": "user", "content": "hello"}]});
    let reply = client.rpc_expect_ok("llm.complete", payload.clone()).await;
    assert_eq!(reply["model"], "private-model");
    assert_eq!(completion_request(&mock)["model"], "private-model");

    client.subscribe(&["token.delta"]).await;
    chat_prompt(&mut client, &mock).await;
    assert_eq!(completion_request(&mock)["model"], "private-model");

    save_settings(
        &mut client,
        "consciousness",
        json!({"activeCustomModel": ""}),
    )
    .await;
    mock.clear_requests();
    let reply = client.rpc_expect_ok("llm.complete", payload).await;
    assert_eq!(reply["model"], "catalog-model");

    save_settings(
        &mut client,
        "consciousness",
        json!({"activeProvider": "", "activeModel": "", "activeCustomModel": "fallback-custom-model"}),
    )
    .await;
    chat_prompt(&mut client, &mock).await;
    assert_eq!(completion_request(&mock)["model"], "fallback-custom-model");
}
