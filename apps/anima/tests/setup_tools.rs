// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_core::settings::OnboardingSettings;
use anima_runtime::integrations::{McpEdit, PeerState, SecretUpdate};
use anima_runtime::providers::ProviderEdit;
use anima_runtime::{ProfilePaths, Runtime};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Runtime as Ui};
use serde_json::json;

const SIZE: (f32, f32) = (390., 844.);
const DT: f64 = 1. / 60.;
const RESULT: &str = "setup-capability-result";

fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree.get("key").and_then(Value::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn wait(ui: &mut Ui<State>, key: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(DT);
        if ui.find(key).is_some() {
            return;
        }
        assert!(Instant::now() < deadline, "missing {key}");
        std::thread::yield_now();
    }
}

fn press(ui: &mut Ui<State>, key: &str) {
    ui.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view(key);
    });
    ui.frame(DT);
    ui.click(key);
    ui.frame(DT);
}

fn inspect(ui: &mut Ui<State>) -> String {
    assert!(node(&ui.accessibility_json(), RESULT).is_none());
    press(ui, "setup-capability-check");
    wait(ui, RESULT);
    let tree = ui.accessibility_json();
    assert!(!tree.to_string().contains("private-canary"));
    node(&tree, RESULT).unwrap().to_string()
}

fn setup(
    executor: &tokio::runtime::Runtime,
    draft: serde_json::Value,
) -> (tempfile::TempDir, Ui<State>) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = executor.block_on(async {
        let runtime = Runtime::open(paths).unwrap();
        let handle = runtime.handle();
        handle
            .update::<OnboardingSettings>(move |settings| settings.draft = draft)
            .await
            .unwrap();
        for (id, instance, enabled, primary) in [
            ("google-generative-ai", "", false, false),
            ("google-generative-ai", "work", true, true),
            ("ollama", "", true, false),
        ] {
            handle
                .save_provider(ProviderEdit {
                    id: id.into(),
                    instance_id: instance.into(),
                    enabled,
                    primary,
                    label: "private-canary-label".into(),
                    api_key: Some("private-canary-key".into()),
                    ..ProviderEdit::default()
                })
                .await
                .unwrap();
        }
        runtime
    });
    let mut ui = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
    ui.frame(0.0);
    wait(&mut ui, "setup-next");
    (directory, ui)
}

#[test]
fn server_status_is_neither_a_tool_count_nor_a_grant() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_directory, mut ui) = setup(
        &executor,
        json!({
            "currentStep":"tools", "modules":{"tools":true},
            "llmProvider":"google-generative-ai", "llmModel":"gemma-4-31b-it"
        }),
    );
    let handle = ui.state.runtime_handle().unwrap();
    for enabled in [false, true] {
        executor
            .block_on(handle.save_mcp(McpEdit {
                name: format!("private-canary-{enabled}"),
                command: SecretUpdate::Set("private-canary-command".into()),
                enabled,
                ..McpEdit::default()
            }))
            .unwrap();
    }
    let first = inspect(&mut ui);
    assert!(
        first.contains(
            "adapter supports tool calls, but the catalog marks the model as unsupported"
        )
    );
    assert!(first.contains("MCP servers: 2 saved, 1 enabled for manual start, 0 running"));
    for key in [
        "setup-tools-search",
        "setup-tools-files",
        "setup-tools-motion",
    ] {
        press(&mut ui, key);
    }
    let tree = ui.accessibility_json();
    assert!(
        node(&tree, "setup-tool-count")
            .unwrap()
            .to_string()
            .contains("3 of 3 selected. No permissions granted.")
    );
    let second = inspect(&mut ui);
    assert!(second.contains("MCP servers: 2 saved, 1 enabled for manual start, 0 running"));
    assert!(second.contains("These are not tool permissions"));
    let peers = executor.block_on(handle.mcp_peers()).unwrap();
    assert!(peers.iter().all(|peer| peer.state == PeerState::Stopped));
    assert_eq!(peers.iter().filter(|peer| peer.enabled).count(), 1);
}

#[test]
fn image_preferences_keep_the_named_account_separate_from_chat() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_directory, mut ui) = setup(
        &executor,
        json!({
            "currentStep":"vision", "modules":{"tools":true,"vision":true},
            "llmProvider":"google-generative-ai:*", "llmModel":"gemini-3.5-flash",
            "visionProvider":"google-generative-ai:work", "visionModel":"gemini-3.5-flash"
        }),
    );
    let tree = ui.accessibility_json();
    let local = node(&tree, "setup-vision-local-guide").unwrap().to_string();
    let cloud = node(&tree, "setup-vision-cloud-guide").unwrap().to_string();
    assert!(
        local.contains("Local server · Ollama")
            && local.contains("does not guarantee offline chat")
    );
    assert!(cloud.contains("Cloud · Google") && cloud.contains("can receive your pictures"));
    assert!(
        tree.to_string()
            .contains("attach a non-sensitive sample in chat")
    );
    press(&mut ui, "setup-vision-cloud");
    assert!(
        node(&ui.accessibility_json(), "setup-vision-provider")
            .unwrap()
            .to_string()
            .contains("google-generative-ai:work")
    );
    let status = inspect(&mut ui);
    assert!(status.contains("Conversation: The selected account is disabled"));
    assert!(status.contains("Image preference only: Enabled chat account"));
    assert!(status.contains("bundled catalog lists image input for this model"));
    press(&mut ui, "setup-vision-local");
    let changed = inspect(&mut ui);
    assert!(changed.contains("Conversation: The selected account is disabled"));
    assert!(changed.contains("Image support is unknown"));
    press(&mut ui, "setup-all-steps");
    press(&mut ui, "setup-jump-tools");
    wait(&mut ui, "setup-step-tools");
    let draft = executor
        .block_on(
            ui.state
                .runtime_handle()
                .unwrap()
                .settings::<OnboardingSettings>(),
        )
        .unwrap()
        .draft;
    assert_eq!(draft["visionProvider"], "ollama");
    assert_eq!(draft["visionModel"], "");
    assert_eq!(draft["llmProvider"], "google-generative-ai:*");
    assert!(inspect(&mut ui).contains("MCP servers: 0 saved"));
}

#[test]
fn model_names_do_not_borrow_another_platforms_image_support() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let (_directory, mut ui) = setup(
        &executor,
        json!({
            "currentStep":"vision", "modules":{"vision":true},
            "llmProvider":"ollama", "llmModel":"gemini-3.5-flash",
            "visionProvider":"google-generative-ai:missing", "visionModel":"gemini-3.5-flash"
        }),
    );
    let status = inspect(&mut ui);
    assert!(status.contains("Conversation: Enabled chat account. Image support is unknown"));
    assert!(status.contains("Image preference only: No matching saved account"));
    press(&mut ui, "setup-vision-model");
    ui.key(KeyEvent::from(Key::Text("x".into())));
    ui.frame(DT);
    assert!(node(&ui.accessibility_json(), RESULT).is_none());
}
