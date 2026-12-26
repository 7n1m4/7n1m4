// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anima_app::{State, test_app_with_runtime};
use anima_llm::{ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::providers::ProviderEdit;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, ProviderKind, ProviderRepo, SettingsRepo, StoredProvider};
use rune::rune_json::Value as Node;
use rune::{Env, Key, KeyEvent, Mods, Runtime as Ui};
use serde_json::json;
use tokio::sync::oneshot;

const SIZE: (f32, f32) = (960.0, 1100.0);
const DT: f64 = 1.0 / 60.0;
const SECRET: &str = "sk-private-setup-canary";
const STATUS: &str = "setup-connection-status";
const TEST: &str = "setup-test-connection";
const READY: &str = "Saved account found. Connection not tested.";
const FAILED: &str =
    "Connection failed: Validation failed; check the provider settings and try again";
const VERIFIED: &str = "Connection verified. The saved account responded to model discovery.";

enum Reply {
    Reject,
    Accept,
    Hold(oneshot::Receiver<()>),
}

struct Account {
    calls: AtomicUsize,
    replies: Mutex<VecDeque<Reply>>,
}

#[async_trait::async_trait]
impl ChatProvider for Account {
    fn id(&self) -> &str {
        "openai"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected probe");
        self.calls.fetch_add(1, Ordering::SeqCst);
        match reply {
            Reply::Reject => {
                return Err(LlmError::Provider(format!(
                    "https://private.invalid/{SECRET}"
                )));
            }
            Reply::Hold(release) => release.await.unwrap(),
            Reply::Accept => {}
        }
        Ok(vec![ModelInfo {
            id: "private-returned-model".into(),
            owned_by: None,
        }])
    }

    async fn stream(&self, _: ChatRequest) -> Result<ChatStream, LlmError> {
        panic!("testing a saved account must not send a chat request")
    }
}

fn account(replies: Vec<Reply>) -> Arc<Account> {
    Arc::new(Account {
        calls: AtomicUsize::new(0),
        replies: Mutex::new(replies.into()),
    })
}

fn setup(step: &str, replies: Vec<Reply>) -> (tempfile::TempDir, Ui<State>, Arc<Account>) {
    let work = account(replies);
    let (root, ui) = with_accounts(step, &[("work", &work)]);
    (root, ui, work)
}

fn with_accounts(step: &str, accounts: &[(&str, &Arc<Account>)]) -> (tempfile::TempDir, Ui<State>) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(db.clone())
        .set(
            "settings/onboarding",
            &json!({"onboarding/v3-draft": {
                "currentStep":step, "experienceArchetype":"swiss-army",
                "modules":{
                    "hearing":true,"speech":true,"thinking":true,"emotions":true,"vision":true,
                    "screen":true,"proactivity":true,"artistry":true,"memory":true,"tools":true
                },
                "llmProvider":"openai:work", "llmModel":"custom-model"
            }}),
        )
        .unwrap();
    let repo = ProviderRepo::new(db);
    let mut providers = HashMap::<String, Arc<dyn ChatProvider>>::new();
    for &(instance, client) in accounts {
        repo.upsert_instance(&StoredProvider {
            id: "openai".into(),
            kind: ProviderKind::OpenAiCompatible,
            config: json!({"apiKey":SECRET,"model":"saved-model"}),
            enabled: true,
            updated_at: 0,
            instance_id: instance.into(),
            label: instance.into(),
            is_primary: instance == "work",
        })
        .unwrap();
        providers.insert(format!("openai:{instance}"), client.clone());
    }
    repo.upsert_instance(&StoredProvider {
        id: "ollama".into(),
        kind: ProviderKind::OpenAiCompatible,
        config: json!({"model":"local"}),
        enabled: true,
        updated_at: 0,
        instance_id: String::new(),
        label: "Local".into(),
        is_primary: true,
    })
    .unwrap();
    let runtime = Runtime::open_with_providers(paths, providers).unwrap();
    let mut ui = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    ui.frame(0.0);
    until(&mut ui, |tree| node(tree, "setup-next").is_some());
    (root, ui)
}

fn node<'a>(tree: &'a Node, key: &str) -> Option<&'a Node> {
    if tree.get("key").and_then(Node::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn text(tree: &Node, expected: &str) -> bool {
    ["name", "value"]
        .into_iter()
        .any(|key| tree.get(key).and_then(Node::as_str) == Some(expected))
        || tree
            .get("children")
            .and_then(Node::as_array)
            .is_some_and(|children| children.iter().any(|child| text(child, expected)))
}

fn shows(tree: &Node, key: &str, expected: &str) -> bool {
    node(tree, key).is_some_and(|item| text(item, expected))
}

fn disabled(tree: &Node) -> bool {
    node(tree, TEST)
        .expect("connection action")
        .get("states")
        .and_then(Node::as_array)
        .is_some_and(|states| {
            states
                .iter()
                .any(|state| state.as_str() == Some("disabled"))
        })
}

#[track_caller]
fn until(ui: &mut Ui<State>, ready: impl Fn(&Node) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        ui.frame(DT);
        if ready(&ui.accessibility_json()) {
            return;
        }
        assert!(Instant::now() < deadline, "setup action did not settle");
        std::thread::yield_now();
    }
}

fn press(ui: &mut Ui<State>, key: &str) {
    ui.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view(key);
    });
    ui.frame(DT);
    if key == TEST {
        // The previous check can still be reconciling its own provider event.
        until(ui, |tree| !disabled(tree));
    }
    ui.click(key);
    ui.frame(DT);
}

#[track_caller]
fn status(ui: &mut Ui<State>, expected: &str) {
    until(ui, |tree| shows(tree, STATUS, expected));
}

#[test]
fn guided_counts_selected_vessel_and_connection_error_show_distinct_values() {
    let (_root, mut ui, account) = setup("experience", vec![Reply::Reject]);
    assert!(text(
        &ui.accessibility_json(),
        "10 modules included · 19 guided steps available (of 19)"
    ));
    press(&mut ui, "setup-module-screen");
    assert!(text(
        &ui.accessibility_json(),
        "9 modules included · 18 guided steps available (of 19)"
    ));
    press(&mut ui, "setup-all-steps");
    assert!(shows(
        &ui.accessibility_json(),
        "setup-picker",
        "All Onboarding Steps (18)"
    ));
    press(&mut ui, "setup-jump-vessel");
    until(&mut ui, |tree| {
        shows(tree, "setup-progress", "Step 6 of 18 · Physical vessel")
    });
    press(&mut ui, "setup-model-aria");
    assert!(shows(
        &ui.accessibility_json(),
        "setup-selected-model",
        "Selected model: Dr. Aria · VRM"
    ));
    press(&mut ui, "setup-next");
    status(&mut ui, READY);
    assert!(shows(
        &ui.accessibility_json(),
        "setup-progress",
        "Step 7 of 18 · Reasoning engine"
    ));
    assert_eq!(account.calls.load(Ordering::SeqCst), 0);
    press(&mut ui, TEST);
    status(&mut ui, FAILED);
    assert_eq!(account.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn saved_account_test_shows_safe_failure_then_verified_retry_and_keeps_keys_in_settings() {
    let (_root, mut ui, account) = setup("consciousness", vec![Reply::Reject, Reply::Accept]);
    status(&mut ui, READY);
    let tree = ui.accessibility_json();
    assert!(shows(&tree, "setup-llm-model", "Model ID (optional)"));
    assert!(shows(&tree, "setup-llm-model", "custom-model"));
    assert!(shows(&tree, TEST, "Test connection"));
    assert!(!tree.to_string().contains("API key"));
    assert_eq!(account.calls.load(Ordering::SeqCst), 0);
    press(&mut ui, TEST);
    status(&mut ui, FAILED);
    let failed = ui.accessibility_json();
    assert!(!failed.to_string().contains("private.invalid"));
    assert!(!failed.to_string().contains(SECRET));
    assert!(!disabled(&failed));
    press(&mut ui, TEST);
    status(&mut ui, VERIFIED);
    let verified = ui.accessibility_json();
    assert!(!verified.to_string().contains("private-returned-model"));
    assert!(shows(&verified, "setup-llm-model", "custom-model"));
    assert_eq!(account.calls.load(Ordering::SeqCst), 2);
    press(&mut ui, "setup-provider-settings");
    until(&mut ui, |tree| {
        node(tree, "provider-edit-openai:work").is_some()
    });
    press(&mut ui, "provider-edit-openai:work");
    until(&mut ui, |tree| node(tree, "provider-key").is_some());
    let editor = ui.accessibility_json();
    assert!(shows(&editor, "provider-key", "API key (write-only)"));
    assert!(shows(&editor, "provider-model", "Default model"));
    assert!(shows(&editor, "provider-base-url", "Base URL"));
    assert!(!editor.to_string().contains(SECRET));
}

#[test]
fn held_test_connection_cannot_probe_a_newly_selected_ready_account() {
    let work = account(vec![Reply::Reject]);
    let home = account(vec![Reply::Accept]);
    let (_root, mut ui) = with_accounts("consciousness", &[("work", &work), ("home", &home)]);
    status(&mut ui, READY);
    ui.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view(TEST);
    });
    ui.frame(DT);
    assert!(!disabled(&ui.accessibility_json()));
    let (x, y) = ui.find(TEST).unwrap();
    ui.pointer_move(x, y);
    ui.pointer_down(x, y);
    ui.frame(DT);
    assert!(ui.pressing());

    // Replace in a single edit, with no intervening blank or second pointer press.
    ui.update(|_, tx| tx.focus("setup-llm-provider", true));
    ui.frame(DT);
    ui.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Default::default()
        },
    });
    ui.key(KeyEvent::from(Key::Text("openai:home".into())));
    until(&mut ui, |tree| {
        shows(tree, "setup-llm-provider", "openai:home")
            && shows(tree, STATUS, READY)
            && !disabled(tree)
    });
    assert_eq!(ui.find(TEST), Some((x, y)));
    ui.pointer_up(x, y);
    ui.frame(DT);
    let released = ui.accessibility_json();
    assert!(shows(&released, STATUS, READY));
    assert!(!disabled(&released));
    assert_eq!(home.calls.load(Ordering::SeqCst), 0);

    press(&mut ui, TEST);
    status(&mut ui, VERIFIED);
    assert_eq!(work.calls.load(Ordering::SeqCst), 0);
    assert_eq!(home.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn edits_and_step_reentry_cancel_held_checks_and_disabled_accounts_cannot_probe() {
    let (model, first) = oneshot::channel();
    let (step, second) = oneshot::channel();
    let (selection, third) = oneshot::channel();
    let (_root, mut ui, account) = setup(
        "consciousness",
        vec![
            Reply::Hold(first),
            Reply::Hold(second),
            Reply::Hold(third),
            Reply::Accept,
        ],
    );
    status(&mut ui, READY);
    press(&mut ui, TEST);
    until(&mut ui, |tree| {
        account.calls.load(Ordering::SeqCst) == 1 && disabled(tree)
    });
    press(&mut ui, "setup-llm-model");
    ui.key(KeyEvent::from(Key::Text("-edited".into())));
    until(&mut ui, |tree| {
        model.is_closed() && shows(tree, STATUS, READY)
    });
    press(&mut ui, TEST);
    until(&mut ui, |tree| {
        account.calls.load(Ordering::SeqCst) == 2 && disabled(tree)
    });
    press(&mut ui, "setup-next");
    until(&mut ui, |tree| {
        step.is_closed() && node(tree, "setup-step-persona").is_some()
    });
    press(&mut ui, "setup-back");
    status(&mut ui, READY);
    press(&mut ui, TEST);
    until(&mut ui, |tree| {
        account.calls.load(Ordering::SeqCst) == 3 && disabled(tree)
    });
    press(&mut ui, "setup-provider-anthropic");
    until(&mut ui, |tree| {
        selection.is_closed()
            && shows(
                tree,
                STATUS,
                "No matching saved account. Add one in Provider settings.",
            )
    });
    assert!(disabled(&ui.accessibility_json()));
    press(&mut ui, "setup-provider-openai");
    status(&mut ui, READY);
    let handle = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert!(
        executor
            .block_on(handle.provider_validation("openai", "work"))
            .unwrap()
            .validation
            .is_none()
    );
    press(&mut ui, TEST);
    status(&mut ui, VERIFIED);
    executor
        .block_on(handle.save_provider(ProviderEdit {
            id: "openai".into(),
            instance_id: "work".into(),
            model: "saved-model".into(),
            label: "Work".into(),
            enabled: false,
            primary: true,
            ..ProviderEdit::default()
        }))
        .unwrap();
    status(
        &mut ui,
        "This saved account is disabled. Enable it in Provider settings.",
    );
    assert!(disabled(&ui.accessibility_json()));
    press(&mut ui, "setup-provider-ollama");
    status(
        &mut ui,
        "Connection testing is unavailable for this provider. No check was made.",
    );
    assert!(disabled(&ui.accessibility_json()));
    assert_eq!(account.calls.load(Ordering::SeqCst), 4);
}
