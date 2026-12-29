// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anima_app::{State, test_app, test_app_with_runtime};
use anima_core::settings::{CardsSettings, ChatProviderSettings, ConsciousnessSettings};
use anima_llm::{ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::providers::ProviderEdit;
use anima_runtime::settings::{ModelFavoritesSettings, VoiceDesignsSettings};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

const SIZE: (f32, f32) = (960.0, 1300.0);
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

fn pump_until(rt: &mut Runtime<State>, predicate: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !predicate(rt) {
        assert!(
            Instant::now() < deadline,
            "provider operation did not settle"
        );
        std::thread::yield_now();
        rt.frame(DT);
    }
}

fn app() -> Runtime<State> {
    let mut rt =
        test_app("providers", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    pump_until(&mut rt, |rt| rt.state.runtime_handle().is_some());
    rt
}

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn click(rt: &mut Runtime<State>, key: &str) {
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view(key);
    });
    rt.frame(DT);
    rt.click(key);
}

fn type_into(rt: &mut Runtime<State>, key: &str, value: &str) {
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view(key);
        tx.focus(key, true);
    });
    rt.frame(DT);
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ctrl: !cfg!(any(target_os = "macos", target_os = "ios")),
            ..Mods::default()
        },
    });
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

fn refresh(rt: &mut Runtime<State>) {
    click(rt, "providers-reload");
    pump_until(rt, |rt| {
        node(&rt.accessibility_json(), "providers-loading").is_none()
    });
}

fn wait_for_accounts(rt: &mut Runtime<State>) {
    pump_until(rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "provider-editor").is_none() && node(&tree, "providers-loading").is_none()
    });
}

fn seed(rt: &mut Runtime<State>, instance: &str, label: &str, model: &str, key: Option<&str>) {
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.save_provider(ProviderEdit {
        id: "openai".into(),
        instance_id: instance.into(),
        label: label.into(),
        model: model.into(),
        api_key: key.map(str::to_owned),
        enabled: true,
        ..ProviderEdit::default()
    }))
    .unwrap();
}

fn observe_settings_writes(db: &rusqlite::Connection) {
    db.execute_batch("CREATE TABLE selection_writes (key TEXT);
        CREATE TRIGGER record_insert AFTER INSERT ON settings BEGIN INSERT INTO selection_writes VALUES (NEW.key); END;
        CREATE TRIGGER record_update AFTER UPDATE ON settings BEGIN INSERT INTO selection_writes VALUES (NEW.key); END;").unwrap();
}

fn database(directory: &tempfile::TempDir) -> rusqlite::Connection {
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap()
}

fn expect_error(rt: &Runtime<State>, message: &str) {
    let tree = rt.accessibility_json();
    assert!(node(&tree, "provider-error").is_some_and(|error| error.to_string().contains(message)));
    assert!(node(&tree, "provider-status").is_none());
}

fn wait_for_error(rt: &mut Runtime<State>, message: &str) {
    pump_until(rt, |rt| {
        node(&rt.accessibility_json(), "provider-error").is_some()
    });
    expect_error(rt, message);
}

struct ModelCatalog {
    id: &'static str,
    responses: Mutex<VecDeque<Result<Vec<ModelInfo>, LlmError>>>,
}

#[async_trait::async_trait]
impl ChatProvider for ModelCatalog {
    fn id(&self) -> &str {
        self.id
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .expect("an explicit model lookup was scripted")
    }

    async fn stream(&self, _: ChatRequest) -> Result<ChatStream, LlmError> {
        Err(LlmError::UnsupportedProvider(
            "This fixture provides model discovery only".into(),
        ))
    }
}

fn injected_app(
    responses: Vec<Result<Vec<ModelInfo>, LlmError>>,
) -> (tempfile::TempDir, Runtime<State>) {
    injected_accounts(HashMap::from([(
        "openai:work".into(),
        catalog("openai", responses),
    )]))
}

fn catalog(
    id: &'static str,
    responses: Vec<Result<Vec<ModelInfo>, LlmError>>,
) -> Arc<dyn ChatProvider> {
    Arc::new(ModelCatalog {
        id,
        responses: Mutex::new(responses.into()),
    })
}

fn injected_accounts(
    providers: HashMap<String, Arc<dyn ChatProvider>>,
) -> (tempfile::TempDir, Runtime<State>) {
    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    let runtime = anima_runtime::Runtime::open_with_providers(paths, providers).unwrap();
    let mut rt = test_app_with_runtime("providers", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    pump_until(&mut rt, |rt| rt.state.runtime_handle().is_some());
    (directory, rt)
}

#[test]
fn actual_model_discovery_keeps_saved_choice_renders_owners_and_recovers_from_failure_and_empty_result()
 {
    let (_directory, mut rt) = injected_app(vec![
        Ok(vec![
            ModelInfo {
                id: "gpt-4o".into(),
                owned_by: Some("openai".into()),
            },
            ModelInfo {
                id: "gpt-4o-mini".into(),
                owned_by: None,
            },
        ]),
        Err(LlmError::Provider(
            "failed /etc/anima/config.toml https://private.invalid key sk-discovery-canary".into(),
        )),
        Ok(Vec::new()),
    ]);
    let handle = rt.state.runtime_handle().unwrap();
    seed(
        &mut rt,
        "work",
        "Work",
        "default-model",
        Some("sk-stored-canary"),
    );
    run(handle.select_provider("openai:work", "saved-unlisted-model")).unwrap();
    refresh(&mut rt);
    rt.click("provider-load-models");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-model-choice-gpt-4o").is_some()
    });
    assert_eq!(value(&rt, "provider-chat-model"), "saved-unlisted-model");
    assert!(
        node(
            &rt.accessibility_json(),
            "provider-model-choice-gpt-4o-mini"
        )
        .is_some()
    );
    let model_tree = rt.accessibility_json();
    let owner = node(&model_tree, "provider-model-owner-gpt-4o")
        .expect("the model owner is associated with that model");
    assert!(owner.to_string().contains("openai"));
    assert!(!model_tree.to_string().contains("sk-stored-canary"));
    rt.click("provider-model-choice-gpt-4o");
    rt.click("provider-use-chat");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-selection-saving").is_none()
    });
    assert_eq!(
        run(handle.settings::<ChatProviderSettings>())
            .unwrap()
            .active_model,
        "gpt-4o"
    );

    rt.click("provider-load-models");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-models-error").is_some()
    });
    assert!(node(&rt.accessibility_json(), "provider-model-choice-gpt-4o").is_some());
    let failed = rt.accessibility_json().to_string();
    assert!(!failed.contains("sk-discovery-canary"));
    assert!(!failed.contains("private.invalid"));
    assert!(!failed.contains("/etc/anima"));
    assert_eq!(value(&rt, "provider-chat-model"), "gpt-4o");

    rt.click("provider-model-choice-gpt-4o-mini");
    assert_eq!(value(&rt, "provider-chat-model"), "gpt-4o-mini");
    assert!(node(&rt.accessibility_json(), "provider-status").is_none());
    assert_eq!(
        run(handle.settings::<ChatProviderSettings>())
            .unwrap()
            .active_model,
        "gpt-4o"
    );
    rt.click("provider-model-choice-gpt-4o");
    rt.click("provider-load-models");
    pump_until(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "provider-models-loading").is_none()
            && node(&tree, "provider-models-error").is_none()
    });
    assert!(node(&rt.accessibility_json(), "provider-model-choice-gpt-4o").is_none());
    assert!(node(&rt.accessibility_json(), "provider-load-models").is_some());
    assert_eq!(value(&rt, "provider-chat-model"), "gpt-4o");
}

#[test]
fn live_selection_and_favorite_updates_keep_discovery_only_on_its_account() {
    let (_directory, mut rt) = injected_app(vec![Ok(vec![ModelInfo {
        id: "work-only".into(),
        owned_by: None,
    }])]);
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "work-default", None);
    seed(&mut rt, "home", "Home", "home-default", None);
    run(handle.select_provider("openai:work", "first-model")).unwrap();
    refresh(&mut rt);
    click(&mut rt, "provider-load-models");
    let discovered = |rt: &Runtime<State>| {
        node(&rt.accessibility_json(), "provider-model-choice-work-only").is_some()
    };
    pump_until(&mut rt, discovered);

    run(handle.update::<ModelFavoritesSettings>(|settings| {
        settings.favorites.push(serde_json::json!({
            "provider":"openai:home", "model":"home-favorite"
        }));
    }))
    .unwrap();
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-favorite-0").is_some()
    });
    assert!(discovered(&rt));
    run(handle.select_provider("openai:work", "second-model")).unwrap();
    pump_until(&mut rt, |rt| {
        value(rt, "provider-chat-model") == "second-model"
    });
    assert!(discovered(&rt));

    run(handle.select_provider("openai:home", "outside-choice")).unwrap();
    pump_until(&mut rt, |rt| {
        value(rt, "provider-chat-model") == "outside-choice"
    });
    assert!(!discovered(&rt));
    // Deliver account and selection changes together, without an intervening frame.
    seed(&mut rt, "travel", "Travel", "travel-default", None);
    run(handle.select_provider("openai:travel", "travel-choice")).unwrap();
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-choose-openai:travel").is_some()
            && value(rt, "provider-chat-model") == "travel-choice"
    });
}

#[test]
fn saved_account_validation_and_bypass_are_explicit_and_remote_engines_have_no_prepare_action() {
    let (_directory, mut rt) = injected_app(vec![
        Ok(vec![ModelInfo {
            id: "gpt-4o".into(),
            owned_by: None,
        }]),
        Err(LlmError::Provider(
            r#"{"config":{"apiKey":"sk-validation-canary"},"path":"/etc/anima","url":"https://private.invalid"}"#.into(),
        )),
    ]);
    seed(
        &mut rt,
        "work",
        "Work",
        "gpt-4o",
        Some("sk-credential-canary"),
    );
    refresh(&mut rt);
    rt.click("provider-edit-openai:work");
    rt.click("provider-advanced");
    pump_until(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "provider-engine-loading").is_none()
            && node(&tree, "provider-validate").is_some()
    });
    assert!(node(&rt.accessibility_json(), "provider-engine-prepare").is_none());
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("there is no local engine to prepare")
    );
    click(&mut rt, "provider-validate");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-validation-result").is_some()
    });
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("passed validation")
    );
    click(&mut rt, "provider-validation-bypass");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Validation was bypassed")
    });
    click(&mut rt, "provider-validation-bypass");
    pump_until(&mut rt, |rt| {
        let tree = rt.accessibility_json();
        node(&tree, "provider-validation-result").is_some()
            && !tree.to_string().contains("Validation was bypassed")
    });
    click(&mut rt, "provider-validate-force");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("did not pass validation")
    });
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Validation failed; check the provider settings and try again"));
    assert!(!tree.contains("/etc/anima"));
    assert!(!tree.contains("apiKey"));
    assert!(!tree.contains("sk-validation-canary"));
    assert!(!tree.contains("sk-credential-canary"));
    assert!(!tree.contains("private.invalid"));
    assert_eq!(value(&rt, "provider-model"), "gpt-4o");
}

#[test]
fn new_account_password_is_masked_and_saved_without_becoming_metadata() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    assert!(node(&rt.accessibility_json(), "provider-definition-search").is_none());
    rt.click("providers-new");
    pump_until(&mut rt, |rt| {
        rt.find("provider-definition-openai").is_some()
    });
    let choices = rt.accessibility_json();
    for id in [
        "elevenlabs",
        "kokoro-local",
        "whisper-local",
        "amazon-bedrock",
    ] {
        assert!(node(&choices, &format!("provider-definition-{id}")).is_none());
    }
    type_into(&mut rt, "provider-definition-search", "openai");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-definition-openai").is_some()
    });
    click(&mut rt, "provider-definition-openai");
    let fields = rt.accessibility_json();
    assert_eq!(value(&rt, "provider-id"), "openai");
    assert_eq!(value(&rt, "provider-base-url"), "https://api.openai.com/v1");
    let required = node(&fields, "provider-required-fields")
        .unwrap()
        .to_string();
    assert!(required.contains("API Key") && required.contains("Model"));
    type_into(&mut rt, "provider-label", "  Personal account  ");
    type_into(&mut rt, "provider-model", "gpt-4o");
    type_into(&mut rt, "provider-key", "sk-private-account-canary");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("sk-private-account-canary")
    );

    rt.click("provider-save");
    wait_for_accounts(&mut rt);
    let rows = run(handle.providers()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "openai");
    assert_eq!(rows[0].kind, "open-ai-compatible");
    assert!(rows[0].enabled);
    assert_eq!(rows[0].base_url, "https://api.openai.com/v1");
    let instance = rows[0]
        .instance_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .unwrap();
    let account = format!("openai:{instance}");
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, &format!("provider-account-{account}"))
            .unwrap()
            .to_string()
            .contains(&account)
    );
    assert!(
        node(&tree, "provider-status")
            .unwrap()
            .to_string()
            .contains("account saved")
    );
    assert_eq!(rows[0].label.as_deref(), Some("Personal account"));
    assert_eq!(rows[0].model, "gpt-4o");
    assert!(
        run(handle.provider_validation("openai", rows[0].instance_id.as_deref().unwrap_or("")))
            .unwrap()
            .has_credentials
    );
    assert!(
        !serde_json::to_string(&rows)
            .unwrap()
            .contains("sk-private-account-canary")
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("sk-private-account-canary")
    );
}

#[test]
fn editing_one_account_keeps_credentials_and_moves_primary_without_touching_its_sibling() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    seed(
        &mut rt,
        "work",
        "Work",
        "old-model",
        Some("sk-retained-canary"),
    );
    seed(&mut rt, "personal", "Personal", "personal-model", None);
    refresh(&mut rt);
    let listed = rt.accessibility_json().to_string();
    assert!(listed.contains("openai"));
    assert!(!listed.contains("sk-retained-canary"));
    assert!(
        !serde_json::to_string(&run(handle.providers()).unwrap())
            .unwrap()
            .contains("sk-retained-canary")
    );
    rt.click("provider-edit-openai:work");
    assert_eq!(value(&rt, "provider-key"), "");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("sk-retained-canary")
    );
    type_into(&mut rt, "provider-label", "Research");
    type_into(&mut rt, "provider-model", "new-model");
    rt.click("provider-primary");
    rt.click("provider-save");
    wait_for_accounts(&mut rt);

    let rows = run(handle.providers()).unwrap();
    let work = rows
        .iter()
        .find(|row| row.instance_id.as_deref() == Some("work"))
        .unwrap();
    let personal = rows
        .iter()
        .find(|row| row.instance_id.as_deref() == Some("personal"))
        .unwrap();
    assert_eq!(work.label.as_deref(), Some("Research"));
    assert_eq!(work.model, "new-model");
    assert!(work.is_primary);
    assert_eq!(personal.label.as_deref(), Some("Personal"));
    assert_eq!(personal.model, "personal-model");
    assert!(!personal.is_primary);
    assert!(
        run(handle.provider_validation("openai", "work"))
            .unwrap()
            .has_credentials
    );
}

#[test]
fn disabling_an_account_preserves_its_model_and_key_and_removes_it_from_chat_choices() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    seed(
        &mut rt,
        "work",
        "Work",
        "work-model",
        Some("sk-toggle-canary"),
    );
    run(handle.select_provider("openai:work", "work-model")).unwrap();
    refresh(&mut rt);
    rt.click("provider-edit-openai:work");
    rt.click("provider-enabled");
    rt.click("provider-save");
    wait_for_accounts(&mut rt);
    let rows = run(handle.providers()).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].enabled);
    assert_eq!(rows[0].model, "work-model");
    assert!(
        run(handle.provider_validation("openai", "work"))
            .unwrap()
            .has_credentials
    );
    assert!(node(&rt.accessibility_json(), "provider-choose-openai:work").is_none());
    let selected = run(handle.settings::<ChatProviderSettings>()).unwrap();
    assert_eq!(selected.active_provider, "openai:work");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("sk-toggle-canary")
    );
}

#[test]
fn cancelling_delete_keeps_unsaved_fields_and_confirmation_deletes_only_that_instance() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "old-model", None);
    seed(&mut rt, "personal", "Personal", "personal-model", None);
    refresh(&mut rt);
    rt.click("provider-edit-openai:work");
    type_into(&mut rt, "provider-label", "Unsaved label");
    type_into(&mut rt, "provider-model", "unsaved-model");
    rt.click("provider-delete");
    assert!(node(&rt.accessibility_json(), "provider-delete-dialog").is_some());
    rt.click("provider-delete-cancel");
    assert!(node(&rt.accessibility_json(), "provider-delete-dialog").is_none());
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Provider account deleted.")
    );
    assert_eq!(value(&rt, "provider-label"), "Unsaved label");
    assert_eq!(value(&rt, "provider-model"), "unsaved-model");
    let before = run(handle.providers()).unwrap();
    assert_eq!(
        before
            .iter()
            .find(|row| row.instance_id.as_deref() == Some("work"))
            .unwrap()
            .model,
        "old-model"
    );

    rt.click("provider-delete");
    rt.click("provider-delete-confirm");
    wait_for_accounts(&mut rt);
    let after = run(handle.providers()).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].instance_id.as_deref(), Some("personal"));
    assert_eq!(after[0].model, "personal-model");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "provider-account-openai:work").is_none());
    assert!(node(&tree, "provider-account-openai:personal").is_some());
    assert!(
        node(&tree, "provider-status")
            .unwrap()
            .to_string()
            .contains("Provider account deleted.")
    );
}

#[test]
fn non_chat_accounts_remain_editable_but_cannot_be_chosen_even_from_favorites() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "chat-model", None);
    run(handle.select_provider("openai:work", "chosen-model")).unwrap();
    for family in [
        "openai-audio-speech",
        "openai-audio-transcription",
        "whisper-local",
        "custom-endpoint",
    ] {
        run(handle.save_provider(ProviderEdit {
            id: family.into(),
            instance_id: "named".into(),
            label: family.into(),
            model: "other-model".into(),
            enabled: true,
            ..ProviderEdit::default()
        }))
        .unwrap();
    }
    run(handle.update::<ModelFavoritesSettings>(|settings| {
        settings.favorites.push(serde_json::json!({
            "provider":"openai-audio-speech:named", "model":"not-chat"
        }));
    }))
    .unwrap();
    refresh(&mut rt);
    let tree = rt.accessibility_json();
    for family in [
        "openai-audio-speech",
        "openai-audio-transcription",
        "whisper-local",
    ] {
        assert!(node(&tree, &format!("provider-edit-{family}:named")).is_some());
        assert!(node(&tree, &format!("provider-choose-{family}:named")).is_none());
    }
    assert!(node(&tree, "provider-choose-custom-endpoint:named").is_some());
    assert!(node(&tree, "provider-choose-openai:work").is_some());
    assert!(node(&tree, "provider-favorite-0").is_none());
    assert!(node(&tree, "provider-favorite-remove-0").is_some());
    assert_eq!(value(&rt, "provider-chat-model"), "chosen-model");
    assert_eq!(
        run(handle.settings::<ChatProviderSettings>())
            .unwrap()
            .active_provider,
        "openai:work"
    );
}

#[test]
fn picker_restores_saved_model_and_persists_an_explicit_replacement() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "account-default", None);
    seed(&mut rt, "personal", "Personal", "personal-default", None);
    run(handle.select_provider("openai:work", "previously-selected-model")).unwrap();
    refresh(&mut rt);
    assert_eq!(
        value(&rt, "provider-chat-model"),
        "previously-selected-model"
    );
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Selected account: Work")
    );

    rt.click("provider-choose-openai:personal");
    assert_eq!(value(&rt, "provider-chat-model"), "personal-default");
    type_into(&mut rt, "provider-chat-model", "explicit-model");
    rt.click("provider-use-chat");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-selection-saving").is_none()
    });
    let settings = run(handle.settings::<ChatProviderSettings>()).unwrap();
    assert_eq!(settings.active_provider, "openai:personal");
    assert_eq!(settings.active_model, "explicit-model");
    refresh(&mut rt);
    assert_eq!(value(&rt, "provider-chat-model"), "explicit-model");
}

#[test]
fn chat_confirmation_tracks_only_the_committed_consciousness_selection() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    for (id, instance, model) in [
        ("a", "", "original"),
        ("b", "", "chosen"),
        ("b", "work", "different-primary"),
    ] {
        run(handle.save_provider(ProviderEdit {
            id: id.into(),
            instance_id: instance.into(),
            model: model.into(),
            enabled: true,
            primary: instance == "work",
            ..ProviderEdit::default()
        }))
        .unwrap();
    }
    let previous = run(handle.update::<ConsciousnessSettings>(|s| {
        s.active_provider = "a".into();
        s.active_model = "original".into();
        s.active_custom_model = "old-override".into();
    }))
    .unwrap();
    refresh(&mut rt);
    click(&mut rt, "provider-choose-b:*");
    assert_eq!(value(&rt, "provider-chat-model"), "chosen");
    assert!(node(&rt.accessibility_json(), "provider-status").is_none());
    assert_eq!(
        run(handle.settings::<ConsciousnessSettings>()).unwrap(),
        previous
    );

    click(&mut rt, "provider-use-chat");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-status")
            .is_some_and(|status| status.to_string().contains("Chat provider saved."))
    });
    let saved = run(handle.saved_settings::<ConsciousnessSettings>())
        .unwrap()
        .unwrap();
    let chat = run(handle.saved_settings::<ChatProviderSettings>())
        .unwrap()
        .unwrap();
    // Bare b would pick the named primary instead of the chosen default account.
    assert_eq!(saved.active_provider, "b:*");
    assert_eq!(saved.active_model, "chosen");
    assert!(saved.active_custom_model.is_empty());
    assert_eq!(chat.active_provider, saved.active_provider);
    assert_eq!(chat.active_model, saved.active_model);
    refresh(&mut rt);
    assert_eq!(value(&rt, "provider-chat-model"), "chosen");

    type_into(&mut rt, "provider-chat-model", "   ");
    assert!(node(&rt.accessibility_json(), "provider-status").is_none());
    click(&mut rt, "provider-use-chat");
    assert!(
        node(&rt.accessibility_json(), "provider-error")
            .is_some_and(|error| error.to_string().contains("Enter the model"))
    );
    type_into(&mut rt, "provider-chat-model", "next-draft");
    assert!(node(&rt.accessibility_json(), "provider-error").is_none());
    refresh(&mut rt);
    assert_eq!(value(&rt, "provider-chat-model"), "next-draft");
    assert_eq!(
        run(handle.settings::<ConsciousnessSettings>()).unwrap(),
        saved
    );
    assert_eq!(
        run(handle.settings::<ChatProviderSettings>()).unwrap(),
        chat
    );
}

#[test]
fn renaming_an_account_preserves_private_endpoint_parts_and_the_matching_validation() {
    let (_directory, mut rt) = injected_app(vec![Ok(vec![ModelInfo {
        id: "m".into(),
        owned_by: None,
    }])]);
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.save_provider(ProviderEdit {
        id: "openai".into(),
        instance_id: "work".into(),
        label: "Work".into(),
        model: "m".into(),
        base_url: Some("https://user:endpoint-canary@host.invalid/v1?token=query-canary".into()),
        api_key: Some("sk-opaque-canary".into()),
        enabled: true,
        ..ProviderEdit::default()
    }))
    .unwrap();
    assert!(
        run(handle.validate_provider("openai", "work", true))
            .unwrap()
            .validated
    );
    refresh(&mut rt);
    rt.click("provider-edit-openai:work");
    assert_eq!(value(&rt, "provider-base-url"), "https://host.invalid/v1");
    let tree = rt.accessibility_json().to_string();
    assert!(!tree.contains("endpoint-canary") && !tree.contains("query-canary"));
    type_into(&mut rt, "provider-label", "Renamed");
    rt.click("provider-save");
    wait_for_accounts(&mut rt);
    assert_eq!(
        run(handle.providers()).unwrap()[0].label.as_deref(),
        Some("Renamed")
    );
    assert!(
        run(handle.provider_validation("openai", "work"))
            .unwrap()
            .validation
            .unwrap()
            .validated
    );
}

#[test]
fn favorite_actions_stage_without_sending_and_preserve_options_and_sibling_accounts() {
    let (_directory, mut rt) = injected_app(vec![]);
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "default", None);
    seed(&mut rt, "home", "Home", "home-model", None);
    run(handle.select_provider("openai:home", "home-model")).unwrap();
    run(handle.update::<ModelFavoritesSettings>(|settings| {
        settings.favorites = vec![
            serde_json::json!({"id":"stable", "name":"Old", "provider":"openai:work", "model":"acme/gpt", "serverWebSearch":true, "options":{"temperature":0.4}}),
            serde_json::json!({"id":"other", "provider":"openai:home", "model":"acme/gpt"}),
        ];
        settings.deleted_keys = vec!["openai:work::acme/gpt".into(), "other::old".into()];
    })).unwrap();
    refresh(&mut rt);
    click(&mut rt, "provider-favorite-0");
    assert_eq!(value(&rt, "provider-chat-model"), "acme/gpt");
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Selected account: Work")
    );
    click(&mut rt, "provider-favorite-save");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Favorite saved.")
    });
    let saved = run(handle.settings::<ModelFavoritesSettings>()).unwrap();
    assert_eq!(saved.favorites.len(), 2);
    assert_eq!(saved.favorites[0]["id"], "stable");
    assert_eq!(saved.favorites[0]["name"], "openai:work (gpt)");
    assert_eq!(saved.favorites[0]["serverWebSearch"], true);
    assert_eq!(saved.favorites[0]["options"]["temperature"], 0.4);
    assert_eq!(saved.deleted_keys, ["other::old"]);
    click(&mut rt, "provider-favorite-remove-0");
    click(&mut rt, "provider-favorite-cancel");
    assert_eq!(
        run(handle.settings::<ModelFavoritesSettings>()).unwrap(),
        saved
    );
    click(&mut rt, "provider-favorite-remove-0");
    click(&mut rt, "provider-favorite-confirm");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Favorite removed.")
    });
    let removed = run(handle.settings::<ModelFavoritesSettings>()).unwrap();
    assert_eq!(removed.favorites, [saved.favorites[1].clone()]);
    assert_eq!(
        removed.deleted_keys,
        [
            "other::old",
            "openai:work::acme/gpt",
            "openai:work:acme/gpt"
        ]
    );
    click(&mut rt, "provider-favorite-save");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Favorite saved.")
    });
    let restored = run(handle.settings::<ModelFavoritesSettings>()).unwrap();
    assert_eq!(restored.favorites[1]["provider"], "openai:work");
    assert_eq!(restored.favorites[1]["model"], "acme/gpt");
    assert!(restored.favorites[1].get("serverWebSearch").is_none());
    assert_eq!(restored.deleted_keys, ["other::old"]);
    assert_eq!(
        run(handle.settings::<ChatProviderSettings>())
            .unwrap()
            .active_provider,
        "openai:home"
    );
}

#[test]
fn a_favorite_requires_an_enabled_account_and_a_concrete_model() {
    let (directory, mut rt) = injected_app(vec![]);
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "", None);
    refresh(&mut rt);
    let db = database(&directory);
    observe_settings_writes(&db);
    click(&mut rt, "provider-favorite-save");
    assert!(node(&rt.accessibility_json(), "provider-error").is_some());
    expect_error(&rt, "Choose an enabled account and a specific model first.");
    assert!(
        run(handle.saved_settings::<ModelFavoritesSettings>())
            .unwrap()
            .is_none()
    );
    click(&mut rt, "provider-choose-openai:work");
    click(&mut rt, "provider-favorite-save");
    assert!(node(&rt.accessibility_json(), "provider-error").is_some());
    expect_error(&rt, "Choose an enabled account and a specific model first.");
    assert!(
        run(handle.saved_settings::<ModelFavoritesSettings>())
            .unwrap()
            .is_none()
    );
    type_into(&mut rt, "provider-chat-model", "  *  ");
    click(&mut rt, "provider-favorite-save");
    assert!(node(&rt.accessibility_json(), "provider-error").is_some());
    expect_error(&rt, "Choose an enabled account and a specific model first.");
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM selection_writes WHERE key IN
        ('settings/model-favorites','settings/chat-provider','settings/consciousness')",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert!(
        run(handle.saved_settings::<ModelFavoritesSettings>())
            .unwrap()
            .is_none()
    );
}

#[test]
fn empty_provider_id_is_rejected_without_discarding_the_rest_of_the_form() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("providers-new");
    rt.click("provider-custom");
    type_into(&mut rt, "provider-label", "Keep this draft");
    type_into(&mut rt, "provider-id", "   ");
    assert!(node(&rt.accessibility_json(), "provider-delete").is_none());
    rt.click("provider-save");
    expect_error(&rt, "Enter a provider ID without a colon.");
    assert!(node(&rt.accessibility_json(), "provider-error").is_some());
    assert_eq!(value(&rt, "provider-label"), "Keep this draft");
    assert!(run(handle.providers()).unwrap().is_empty());
}

#[test]
fn a_retired_custom_id_cannot_carry_its_key_into_a_compatible_account() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    click(&mut rt, "providers-new");
    click(&mut rt, "provider-custom");
    type_into(&mut rt, "provider-id", "Google-Gemini");
    type_into(&mut rt, "provider-label", "Studio");
    type_into(&mut rt, "provider-key", "sk-rejected-marker");
    click(&mut rt, "provider-save");
    expect_error(&rt, "This provider is no longer supported.");
    assert!(run(handle.providers()).unwrap().is_empty());
    assert_eq!(value(&rt, "provider-key"), "");
    type_into(&mut rt, "provider-id", "openai-compatible");
    click(&mut rt, "provider-save");
    wait_for_accounts(&mut rt);
    let rows = run(handle.providers()).unwrap();
    let [row] = rows.as_slice() else {
        panic!("expected one replacement")
    };
    assert_eq!(row.id, "openai-compatible");
    assert_eq!(row.label.as_deref(), Some("Studio"));
    assert!(
        !run(handle.provider_validation(&row.id, row.instance_id.as_deref().unwrap()))
            .unwrap()
            .has_credentials
    );
}

#[test]
fn add_account_cancel_and_whitespace_never_create_an_instance_or_rotate_a_key() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    for label in ["Work", "   "] {
        click(&mut rt, "providers-new");
        click(&mut rt, "provider-custom");
        type_into(&mut rt, "provider-id", "openai");
        type_into(&mut rt, "provider-label", label);
        type_into(&mut rt, "provider-key", "sk-unsent");
        if label.trim().is_empty() {
            click(&mut rt, "provider-save");
            expect_error(&rt, "Give this account a label");
            assert_eq!(value(&rt, "provider-id"), "openai");
        }
        click(&mut rt, "provider-editor-back");
        let tree = rt.accessibility_json();
        assert!(node(&tree, "providers-new").is_some());
        assert!(node(&tree, "provider-editor").is_none());
        assert!(node(&tree, "provider-status").is_none());
        assert!(run(handle.providers()).unwrap().is_empty());
        assert!(!tree.to_string().contains("sk-unsent"));
    }
    click(&mut rt, "providers-new");
    click(&mut rt, "provider-custom");
    type_into(&mut rt, "provider-id", "p-openai");
    type_into(&mut rt, "provider-label", "  Work  ");
    click(&mut rt, "provider-save");
    wait_for_accounts(&mut rt);
    let rows = run(handle.providers()).unwrap();
    assert_eq!(rows.len(), 1);
    let work = &rows[0];
    assert_eq!(work.id, "p-openai");
    assert_eq!(work.label.as_deref(), Some("Work"));
    assert!(work.enabled);
    assert_eq!(work.kind, "open-ai-compatible");
    let instance = work
        .instance_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap();
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, &format!("provider-account-p-openai:{instance}"))
            .unwrap()
            .to_string()
            .contains("Work")
    );
    assert!(
        node(&tree, "provider-status")
            .unwrap()
            .to_string()
            .contains("account saved")
    );
    assert!(
        !run(handle.provider_validation("p-openai", instance))
            .unwrap()
            .has_credentials
    );
}

#[test]
fn retired_accounts_and_a_hidden_primary_never_become_chat_choices() {
    use anima_core::settings::SettingsSection;
    use anima_store::{Database, ProviderKind, ProviderRepo, SettingsRepo, StoredProvider};
    use serde_json::json;

    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let model = "google/gemini-2.5-flash";
    let family = json!({"id":"legacy", "provider":"openai", "model":model, "name":"Keep me"});
    let favorites = json!({
        "favorites":[family, {"id":"default", "provider":"openai:*", "model":"explicit"},
            {"id":"named", "provider":"openai:old", "model":"other"}],
        "deletedKeys":[format!("openai::{model}")]
    });
    {
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        let repo = ProviderRepo::new(db.clone());
        for (id, instance, kind, label, primary) in [
            (
                "amazon-bedrock",
                "studio",
                ProviderKind::OpenAiCompatible,
                "Retired family",
                true,
            ),
            (
                "openai",
                "old",
                ProviderKind::Anthropic,
                "Retired primary",
                true,
            ),
            (
                "openai",
                "",
                ProviderKind::OpenAiCompatible,
                "Visible sibling",
                false,
            ),
        ] {
            repo.upsert_instance(&StoredProvider {
                id: id.into(),
                instance_id: instance.into(),
                kind,
                label: label.into(),
                config: json!({"model":"default-model", "apiKey":"sk-secret-marker"}),
                enabled: true,
                updated_at: 1,
                is_primary: primary,
            })
            .unwrap();
        }
        let settings = SettingsRepo::new(db);
        settings
            .set(
                ChatProviderSettings::KEY,
                &json!({
                    "activeProvider":"openai", "activeModel":"legacy-choice"
                }),
            )
            .unwrap();
        settings
            .set(ModelFavoritesSettings::KEY, &favorites)
            .unwrap();
    }
    let profile = anima_runtime::Runtime::open(paths).unwrap();
    let handle = profile.handle();
    run(handle.skip_onboarding()).unwrap();
    let mut rt = test_app_with_runtime("providers", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    pump_until(&mut rt, |rt| rt.find("provider-choose-openai:*").is_some());
    let tree = rt.accessibility_json();
    for account in ["amazon-bedrock:studio", "openai:old"] {
        for action in ["account", "edit", "toggle", "choose"] {
            assert!(node(&tree, &format!("provider-{action}-{account}")).is_none());
        }
    }
    let text = tree.to_string();
    for hidden in [
        "Retired family",
        "Retired primary",
        "sk-secret-marker",
        "Selected account:",
        "Selected for chat",
    ] {
        assert!(!text.contains(hidden));
    }
    assert!(node(&tree, "provider-chat-unavailable").is_some());
    assert!(node(&tree, "provider-use-chat").is_none());
    assert!(node(&tree, "provider-load-models").is_none());
    for index in [0, 2] {
        assert!(node(&tree, &format!("provider-favorite-{index}")).is_none());
        assert!(node(&tree, &format!("provider-favorite-remove-{index}")).is_some());
    }
    assert!(node(&tree, "provider-favorite-1").is_some());
    click(&mut rt, "provider-edit-openai:*");
    let editor = rt.accessibility_json();
    assert!(
        node(&editor, "provider-primary")
            .unwrap()
            .get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| states
                .iter()
                .any(|state| state.as_str() == Some("disabled")))
    );
    click(&mut rt, "provider-editor-back");
    click(&mut rt, "providers-new");
    pump_until(&mut rt, |rt| {
        rt.find("provider-definition-openai").is_some()
    });
    let tree = rt.accessibility_json();
    for id in ["amazon-bedrock", "elevenlabs", "anthropic", "google-gemini"] {
        assert!(node(&tree, &format!("provider-definition-{id}")).is_none());
    }
    click(&mut rt, "provider-editor-back");
    click(&mut rt, "provider-favorite-1");
    assert_eq!(value(&rt, "provider-chat-model"), "explicit");
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Selected account: Visible sibling")
    );
    let before = run(handle.settings::<ChatProviderSettings>()).unwrap();
    assert_eq!(before.active_provider, "openai");
    assert_eq!(before.active_model, "legacy-choice");

    // Saving the explicit sibling cannot rename the unresolved favorite or
    // clear its family tombstone, even for the very same model.
    type_into(&mut rt, "provider-chat-model", model);
    click(&mut rt, "provider-favorite-save");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Favorite saved.")
    });
    let saved = run(handle.settings::<ModelFavoritesSettings>()).unwrap();
    assert_eq!(saved.favorites[0], family);
    assert_eq!(saved.favorites[3]["provider"], "openai:*");
    assert_eq!(saved.favorites[3]["model"], model);
    assert_eq!(saved.deleted_keys, [format!("openai::{model}")]);
    assert_eq!(
        run(handle.settings::<ChatProviderSettings>()).unwrap(),
        before
    );
    click(&mut rt, "provider-use-chat");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Chat provider saved.")
    });
    refresh(&mut rt);
    assert_eq!(value(&rt, "provider-chat-model"), model);
    assert!(rt.find("provider-favorite-0").is_none());
    let after = run(handle.settings::<ChatProviderSettings>()).unwrap();
    assert_eq!(after.active_provider, "openai:*");
    assert_eq!(after.active_model, model);
    let db = database(&directory);
    let retained: usize = db
        .query_row(
            "SELECT COUNT(*) FROM providers WHERE is_primary = 1 AND enabled = 1 AND
            ((id='openai' AND instance_id='old' AND label='Retired primary') OR
             (id='amazon-bedrock' AND instance_id='studio' AND label='Retired family'))",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(retained, 2);
}

#[test]
fn rejected_account_save_retires_the_password_and_retries_the_corrected_fields_once() {
    let (directory, mut rt) = injected_app(vec![]);
    let handle = rt.state.runtime_handle().unwrap();
    let db = database(&directory);
    db.execute_batch(
        "CREATE TRIGGER deny_save BEFORE INSERT ON providers
        WHEN NEW.label = 'Work' AND json_extract(NEW.config, '$.model') = 'wrong-model'
        BEGIN SELECT RAISE(ABORT, 'sk-LEAKED sk-private-upstream https://private.invalid'); END;",
    )
    .unwrap();
    click(&mut rt, "providers-new");
    click(&mut rt, "provider-custom");
    type_into(&mut rt, "provider-id", "groq");
    type_into(&mut rt, "provider-label", "Work");
    type_into(&mut rt, "provider-model", "wrong-model");
    type_into(&mut rt, "provider-base-url", "http://localhost:11434/v1");
    type_into(&mut rt, "provider-key", "sk-once-only-key");
    click(&mut rt, "provider-save");
    wait_for_error(&mut rt, "Could not save this provider account");
    let failed = rt.accessibility_json().to_string();
    for private in [
        "sk-once-only-key",
        "sk-LEAKED",
        "sk-private-upstream",
        "private.invalid",
    ] {
        assert!(!failed.contains(private));
    }
    assert_eq!(value(&rt, "provider-label"), "Work");
    assert_eq!(value(&rt, "provider-model"), "wrong-model");
    assert_eq!(value(&rt, "provider-key"), "");
    assert!(run(handle.providers()).unwrap().is_empty());
    type_into(&mut rt, "provider-model", "qwen");
    type_into(&mut rt, "provider-key", "sk-new-key");
    click(&mut rt, "provider-save");
    wait_for_accounts(&mut rt);
    let rows = run(handle.providers()).unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.id, "groq");
    assert_eq!(row.model, "qwen");
    assert_eq!(row.base_url, "http://localhost:11434/v1");
    let instance = row.instance_id.as_deref().unwrap();
    let tree = rt.accessibility_json();
    assert!(node(&tree, "provider-error").is_none());
    assert!(
        node(&tree, "provider-status")
            .unwrap()
            .to_string()
            .contains("account saved")
    );
    let card = node(&tree, &format!("provider-account-groq:{instance}"))
        .unwrap()
        .to_string();
    assert!(card.contains(&format!("groq:{instance}")) && card.contains("qwen"));
    assert_eq!(
        tree.to_string().matches("provider-account-groq:").count(),
        1
    );
    assert!(!tree.to_string().contains("sk-new-key"));
    assert!(db.query_row("SELECT json_extract(config, '$.api_key') = 'sk-new-key' FROM providers WHERE id = 'groq' AND instance_id = ?1", [instance], |row| row.get::<_, bool>(0)).unwrap());
    assert!(
        run(handle.provider_validation("groq", instance))
            .unwrap()
            .validation
            .is_none()
    );
    click(&mut rt, &format!("provider-edit-groq:{instance}"));
    assert_eq!(value(&rt, "provider-key"), "");
    type_into(&mut rt, "provider-key", "TOP-SECRET");
    assert!(!rt.accessibility_json().to_string().contains("TOP-SECRET"));
    click(&mut rt, "provider-save");
    wait_for_accounts(&mut rt);
    let rows = run(handle.providers()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].instance_id.as_deref(), Some(instance));
    assert_eq!(rows[0].kind, "open-ai-compatible");
    assert!(rows[0].enabled);
    assert_eq!(rows[0].model, "qwen");
    assert_eq!(rows[0].base_url, "http://localhost:11434/v1");
    assert!(db.query_row("SELECT json_extract(config, '$.api_key') = 'TOP-SECRET' FROM providers WHERE id = 'groq' AND instance_id = ?1", [instance], |row| row.get::<_, bool>(0)).unwrap());
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains(&format!("groq:{instance}")));
    for secret in ["sk-new-key", "TOP-SECRET"] {
        assert!(!tree.contains(secret));
        assert!(!serde_json::to_string(&rows).unwrap().contains(secret));
    }
}

#[test]
fn rejected_delete_and_missing_default_never_claim_success_or_remove_the_named_sibling() {
    let (directory, mut rt) = injected_app(vec![]);
    let handle = rt.state.runtime_handle().unwrap();
    let db = database(&directory);
    seed(&mut rt, "", "Default", "default-model", None);
    seed(&mut rt, "work", "Work", "work-model", Some("sk-kept"));
    refresh(&mut rt);
    db.execute_batch("CREATE TRIGGER deny_delete BEFORE DELETE ON providers
        WHEN OLD.instance_id = 'work' BEGIN SELECT RAISE(ABORT, 'sk-LEAKED https://private.invalid'); END;").unwrap();
    click(&mut rt, "provider-edit-openai:work");
    type_into(&mut rt, "provider-label", "Unsaved sibling name");
    click(&mut rt, "provider-delete");
    let dialog = node(&rt.accessibility_json(), "provider-delete-dialog")
        .unwrap()
        .to_string();
    assert!(dialog.contains("openai:work"));
    assert!(!dialog.contains("Unsaved sibling name"));
    click(&mut rt, "provider-delete-confirm");
    wait_for_error(&mut rt, "Could not delete this provider account");
    let error = rt.accessibility_json().to_string();
    for private in ["sk-LEAKED", "private.invalid", "sk-kept"] {
        assert!(!error.contains(private));
    }
    assert_eq!(run(handle.providers()).unwrap().len(), 2);
    assert!(
        run(handle.provider_validation("openai", "work"))
            .unwrap()
            .has_credentials
    );
    db.execute_batch(
        "DROP TRIGGER deny_delete;
        CREATE TRIGGER reject_delete BEFORE DELETE ON providers
        WHEN OLD.instance_id = 'work' BEGIN SELECT RAISE(ABORT, 'token=SECRETLEAK'); END;",
    )
    .unwrap();
    click(&mut rt, "provider-delete");
    click(&mut rt, "provider-delete-confirm");
    wait_for_error(&mut rt, "Could not delete this provider account");
    assert!(!rt.accessibility_json().to_string().contains("SECRETLEAK"));
    assert_eq!(run(handle.providers()).unwrap().len(), 2);
    click(&mut rt, "provider-editor-back");
    click(&mut rt, "provider-edit-openai:*");
    click(&mut rt, "provider-delete");
    db.execute(
        "DELETE FROM providers WHERE id = 'openai' AND instance_id = ''",
        [],
    )
    .unwrap();
    click(&mut rt, "provider-delete-confirm");
    wait_for_error(&mut rt, "account");
    let rows = run(handle.providers()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].instance_id.as_deref(), Some("work"));
    assert_eq!(rows[0].label.as_deref(), Some("Work"));
}

#[test]
fn refreshed_replacement_retires_confirmation_and_validation_without_overwriting_the_draft() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "old", Some("sk-initial"));
    refresh(&mut rt);
    click(&mut rt, "provider-edit-openai:work");
    type_into(&mut rt, "provider-model", "unsaved");
    type_into(&mut rt, "provider-key", "sk-old-draft");
    click(&mut rt, "provider-advanced");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-validate").is_some()
    });
    click(&mut rt, "provider-delete");
    seed(&mut rt, "work", "Successor", "replacement", None);
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-stale").is_some()
    });
    let tree = rt.accessibility_json();
    for key in [
        "provider-delete-dialog",
        "provider-save",
        "provider-validate",
        "provider-delete",
        "provider-key",
        "provider-enabled",
    ] {
        assert!(node(&tree, key).is_none());
    }
    assert_eq!(value(&rt, "provider-model"), "unsaved");
    assert_eq!(run(handle.providers()).unwrap()[0].model, "replacement");
    click(&mut rt, "provider-editor-back");
    click(&mut rt, "provider-edit-openai:work");
    assert_eq!(value(&rt, "provider-label"), "Successor");
    assert_eq!(value(&rt, "provider-key"), "");
    assert_eq!(value(&rt, "provider-model"), "replacement");
}

#[test]
fn bare_primary_draft_does_not_move_to_a_promoted_sibling_on_refresh() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    let promote = |instance: &str| {
        run(handle.save_provider(ProviderEdit {
            id: "openai".into(),
            instance_id: instance.into(),
            model: format!("{instance}-default"),
            label: instance.into(),
            enabled: true,
            primary: true,
            ..Default::default()
        }))
        .unwrap()
    };
    promote("work");
    run(handle.update::<ChatProviderSettings>(|settings| {
        settings.active_provider = "openai".into();
        settings.active_model = "saved-work-model".into();
    }))
    .unwrap();
    refresh(&mut rt);
    type_into(&mut rt, "provider-chat-model", "private-draft");
    promote("home");
    refresh(&mut rt);
    assert_eq!(value(&rt, "provider-chat-model"), "private-draft");
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("Selected account: work")
    );
    click(&mut rt, "provider-use-chat");
    expect_error(&rt, "Choose an enabled account");
    assert_eq!(
        run(handle.settings::<ChatProviderSettings>())
            .unwrap()
            .active_model,
        "saved-work-model"
    );
    click(&mut rt, "provider-choose-openai:home");
    assert_eq!(value(&rt, "provider-chat-model"), "home-default");
}

#[test]
fn malformed_chat_selection_keeps_accounts_editable_but_cannot_be_overwritten() {
    let (directory, mut rt) = injected_app(vec![]);
    let db = database(&directory);
    seed(&mut rt, "work", "Work", "gpt", None);
    db.execute("INSERT OR REPLACE INTO settings (key, value, updated_at) VALUES ('settings/chat-provider', ?1, 0)", [r#"{"activeProvider":["sk-LEAKED"]}"#]).unwrap();
    refresh(&mut rt);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "providers-selection-error").is_some());
    assert!(node(&tree, "providers-load-error").is_none());
    assert!(node(&tree, "provider-use-chat").is_none());
    assert!(!tree.to_string().contains("sk-LEAKED"));
    click(&mut rt, "provider-edit-openai:work");
    assert_eq!(value(&rt, "provider-model"), "gpt");
    click(&mut rt, "provider-editor-back");
    db.execute(
        "UPDATE settings SET value = ?1 WHERE key = 'settings/chat-provider'",
        [r#"{"activeProvider":"openai:work","activeModel":"restored"}"#],
    )
    .unwrap();
    refresh(&mut rt);
    assert!(node(&rt.accessibility_json(), "providers-selection-error").is_none());
    assert_eq!(value(&rt, "provider-chat-model"), "restored");
}

#[test]
fn use_for_chat_persists_the_profile_pair_without_rewriting_an_active_character() {
    let (directory, mut rt) = injected_app(vec![]);
    let db = database(&directory);
    let handle = rt.state.runtime_handle().unwrap();
    let document = serde_json::json!({
        "name": "Mira",
        "extensions": {"airi":{"modules": {
            "displayModelId": "vrm-1",
            "consciousness": {"provider":"old", "model":"old-model", "moduleConfigs":{"temperature":0.7}}
        }}}
    });
    let card = run(handle.create_card("Mira", document.to_string())).unwrap();
    let id = card.id.clone();
    run(handle.update::<CardsSettings>(move |settings| settings.active_card_id = id)).unwrap();
    run(handle.save_provider(ProviderEdit {
        id: "groq".into(),
        instance_id: "work".into(),
        label: "Work".into(),
        enabled: true,
        ..Default::default()
    }))
    .unwrap();
    db.execute_batch(
        "CREATE TRIGGER deny_card_update BEFORE UPDATE ON cards
        BEGIN SELECT RAISE(ABORT, 'the card is read-only'); END;",
    )
    .unwrap();
    refresh(&mut rt);
    click(&mut rt, "provider-choose-groq:work");
    click(&mut rt, "provider-use-chat");
    expect_error(&rt, "Enter the model you want to use for chat.");
    assert!(
        run(handle.settings::<ChatProviderSettings>())
            .unwrap()
            .active_provider
            .is_empty()
    );
    type_into(&mut rt, "provider-chat-model", "llama");
    click(&mut rt, "provider-use-chat");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Chat provider saved.")
    });
    refresh(&mut rt);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "provider-error").is_none());
    assert!(
        tree.to_string()
            .contains("It does not edit your character cards.")
    );
    assert_eq!(value(&rt, "provider-chat-model"), "llama");
    let chat = run(handle.settings::<ChatProviderSettings>()).unwrap();
    assert_eq!(chat.active_provider, "groq:work");
    assert_eq!(chat.active_model, "llama");
    let mirror = run(handle.settings::<ConsciousnessSettings>()).unwrap();
    assert_eq!(mirror.active_provider, chat.active_provider);
    assert_eq!(mirror.active_model, chat.active_model);
    assert_eq!(
        run(handle.settings::<CardsSettings>())
            .unwrap()
            .active_card_id,
        card.id
    );
    assert_eq!(run(handle.card(&card.id)).unwrap().unwrap(), card);
}

#[test]
fn rejected_selection_or_mirror_writes_roll_back_both_and_allow_retry() {
    let (directory, mut rt) = injected_app(vec![]);
    let db = database(&directory);
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "picked-model", None);
    seed(&mut rt, "home", "Home", "safe", None);
    run(handle.select_provider("openai:home", "original")).unwrap();
    refresh(&mut rt);
    click(&mut rt, "provider-choose-openai:work");
    for (section, sensitive) in [
        ("chat-provider", "sk-LEAKED"),
        ("consciousness", "token=SECRETLEAK"),
    ] {
        db.execute_batch(&format!("CREATE TRIGGER deny_select BEFORE INSERT ON settings
            WHEN NEW.key = 'settings/{section}' AND json_extract(NEW.value, '$.activeProvider') = 'openai:work'
            BEGIN SELECT RAISE(ABORT, '{sensitive}'); END;")).unwrap();
        click(&mut rt, "provider-use-chat");
        wait_for_error(&mut rt, "Could not save the chat provider");
        let tree = rt.accessibility_json();
        assert!(!tree.to_string().contains(sensitive));
        assert!(!tree.to_string().contains("SECRETLEAK"));
        assert!(node(&tree, "provider-selection-saving").is_none());
        assert_eq!(value(&rt, "provider-chat-model"), "picked-model");
        let chat = run(handle.settings::<ChatProviderSettings>()).unwrap();
        let mirror = run(handle.settings::<ConsciousnessSettings>()).unwrap();
        assert_eq!(chat.active_provider, "openai:home");
        assert_eq!(chat.active_model, "original");
        assert_eq!(mirror.active_provider, chat.active_provider);
        assert_eq!(mirror.active_model, chat.active_model);
        db.execute_batch("DROP TRIGGER deny_select").unwrap();
    }
    click(&mut rt, "provider-use-chat");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Chat provider saved.")
    });
    assert!(node(&rt.accessibility_json(), "provider-error").is_none());
    assert_eq!(
        run(handle.settings::<ConsciousnessSettings>())
            .unwrap()
            .active_provider,
        "openai:work"
    );
}

#[test]
fn unobserved_account_replacement_cannot_be_selected_or_reuse_sibling_credentials() {
    let (directory, mut rt) = injected_app(vec![]);
    let db = database(&directory);
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "old", Some("sk-work"));
    seed(&mut rt, "home", "Home", "safe", None);
    run(handle.select_provider("openai:home", "safe")).unwrap();
    refresh(&mut rt);
    click(&mut rt, "provider-choose-openai:work");
    db.execute("UPDATE providers SET updated_at = updated_at + 1, config = ?1 WHERE id = 'openai' AND instance_id = 'work'",
        [r#"{"model":"replacement","api_key":"sk-replacement"}"#]).unwrap();
    click(&mut rt, "provider-use-chat");
    wait_for_error(&mut rt, "Could not save the chat provider");
    assert_eq!(
        run(handle.settings::<ChatProviderSettings>())
            .unwrap()
            .active_provider,
        "openai:home"
    );
    assert_eq!(
        run(handle.settings::<ConsciousnessSettings>())
            .unwrap()
            .active_provider,
        "openai:home"
    );
    assert_eq!(value(&rt, "provider-chat-model"), "old");
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("sk-replacement")
    );
    refresh(&mut rt);
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("This account changed.")
    );
    click(&mut rt, "provider-choose-openai:work");
    assert_eq!(value(&rt, "provider-chat-model"), "replacement");
}

#[test]
fn held_use_cannot_commit_a_replaced_saved_selection() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "first", None);
    seed(&mut rt, "home", "Home", "other", None);
    run(handle.select_provider("openai:work", "first")).unwrap();
    refresh(&mut rt);
    let key = "provider-use-chat";
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_into_view(key);
    });
    rt.frame(DT);
    let (x, y) = rt.find(key).unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    run(handle.select_provider("openai:home", "other")).unwrap();
    pump_until(&mut rt, |rt| value(rt, "provider-chat-model") == "other");
    assert_eq!(rt.find(key), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    let released = rt.accessibility_json();
    assert!(node(&released, "provider-selection-saving").is_none());
    assert!(node(&released, "provider-status").is_none());
    assert!(node(&released, "provider-error").is_none());
    click(&mut rt, key);
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Chat provider saved.")
    });
    assert_eq!(
        run(handle.settings::<ChatProviderSettings>())
            .unwrap()
            .active_provider,
        "openai:home"
    );
}

#[test]
fn in_flight_save_suppresses_repeat_and_returns_to_the_one_changed_account() {
    let (directory, mut rt) = injected_app(vec![]);
    let handle = rt.state.runtime_handle().unwrap();
    let db = database(&directory);
    seed(&mut rt, "work", "Work", "before", None);
    refresh(&mut rt);
    click(&mut rt, "provider-edit-openai:work");
    type_into(&mut rt, "provider-model", "after");
    db.execute_batch("CREATE TABLE edits (instance TEXT);
        CREATE TRIGGER observe_update AFTER UPDATE ON providers BEGIN INSERT INTO edits VALUES (NEW.instance_id); END;
        CREATE TRIGGER observe_insert AFTER INSERT ON providers BEGIN INSERT INTO edits VALUES (NEW.instance_id); END;").unwrap();
    let (entered, ready) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let parked = handle.clone();
    let writer = std::thread::spawn(move || {
        run(
            parked.update::<anima_core::settings::ChatSettings>(move |_| {
                entered.send(()).unwrap();
                let _ = resume.recv_timeout(Duration::from_secs(8));
            }),
        )
        .unwrap()
    });
    ready.recv_timeout(Duration::from_secs(8)).unwrap();
    let (x, y) = rt.find("provider-save").unwrap();
    click(&mut rt, "provider-save");
    assert!(node(&rt.accessibility_json(), "provider-saving").is_some());
    assert!(rt.find("provider-save").is_none());
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(DT);
    release.send(()).unwrap();
    writer.join().unwrap();
    wait_for_accounts(&mut rt);
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM edits WHERE instance='work'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert!(
        node(&rt.accessibility_json(), "provider-status")
            .unwrap()
            .to_string()
            .contains("account saved")
    );
    click(&mut rt, "provider-edit-openai:work");
    assert_eq!(value(&rt, "provider-model"), "after");
    assert!(node(&rt.accessibility_json(), "provider-save").is_some());
}

#[test]
fn direct_toggle_preserves_private_configuration_and_reopens_the_correct_disabled_detail() {
    let (directory, mut rt) = injected_app(vec![]);
    let handle = rt.state.runtime_handle().unwrap();
    let db = database(&directory);
    seed(&mut rt, "work", "Work", "work-model", None);
    seed(&mut rt, "home", "Home", "home-model", None);
    let stored = serde_json::json!({"model":"work-model", "apiKey":"sk-LEAKED",
        "base_url":"https://user:private@host.invalid/v1?token=url-canary",
        "metadata":{"accessToken":"tok-LEAKED"}, "validation":"bad key", "isValid":false});
    db.execute("UPDATE providers SET updated_at=1700000000000, config=?1 WHERE id='openai' AND instance_id='work'", [stored.to_string()]).unwrap();
    refresh(&mut rt);
    let tree = rt.accessibility_json();
    let work = node(&tree, "provider-account-openai:work")
        .unwrap()
        .to_string();
    assert!(work.contains("Updated Nov 14, 2023 22:13 UTC"));
    assert!(work.contains("Enabled") && work.contains("Disable account"));
    let assert_safe = |tree: &Value| {
        let text = tree.to_string();
        for private in [
            "sk-LEAKED",
            "tok-LEAKED",
            "apiKey",
            "url-canary",
            "bad key",
            "isValid",
        ] {
            assert!(!text.contains(private));
        }
    };
    assert_safe(&tree);
    click(&mut rt, "provider-edit-openai:work");
    assert_eq!(value(&rt, "provider-key"), "");
    assert_eq!(value(&rt, "provider-base-url"), "https://host.invalid/v1");
    click(&mut rt, "provider-advanced");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-validate").is_some()
    });
    let details = rt.accessibility_json();
    assert!(
        details
            .to_string()
            .contains("Enabled · Saved fields: Base URL, model")
    );
    assert!(node(&details, "provider-validation-result").is_none());
    assert_safe(&details);
    click(&mut rt, "provider-editor-back");
    click(&mut rt, "provider-toggle-openai:work");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-toggle-openai:work")
            .is_some_and(|n| n.to_string().contains("Enable account"))
    });
    let list = rt.accessibility_json();
    assert!(node(&list, "provider-choose-openai:work").is_none());
    assert!(node(&list, "provider-choose-openai:home").is_some());
    assert!(node(&list, "provider-editor").is_none());
    assert_safe(&list);
    click(&mut rt, "provider-edit-openai:home");
    assert_eq!(value(&rt, "provider-model"), "home-model");
    assert!(value(&rt, "provider-base-url").is_empty());
    click(&mut rt, "provider-editor-back");
    click(&mut rt, "provider-edit-openai:work");
    click(&mut rt, "provider-advanced");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-validation-refresh").is_some()
    });
    let detail = rt.accessibility_json();
    let text = detail.to_string();
    assert!(
        text.contains("Provider: openai:work")
            && text.contains("Disabled · Saved fields: Base URL, model")
    );
    assert!(node(&detail, "provider-validate").is_none());
    assert!(!text.contains("home-model"));
    assert_safe(&detail);
    assert_eq!(value(&rt, "provider-model"), "work-model");
    type_into(&mut rt, "provider-key", "********");
    click(&mut rt, "provider-save");
    wait_for_accounts(&mut rt);
    let rows = run(handle.providers()).unwrap();
    let work = rows
        .iter()
        .find(|r| r.instance_id.as_deref() == Some("work"))
        .unwrap();
    assert!(!work.enabled);
    assert_eq!(work.kind, "open-ai-compatible");
    assert!(
        run(handle.provider_validation("openai", "work"))
            .unwrap()
            .has_credentials
    );
    let config: String = db
        .query_row(
            "SELECT config FROM providers WHERE id='openai' AND instance_id='work'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&config).unwrap(),
        stored
    );
    click(&mut rt, "provider-toggle-openai:work");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-choose-openai:work").is_some()
    });
    assert!(
        run(handle.providers())
            .unwrap()
            .iter()
            .all(|row| row.enabled)
    );
}

#[test]
fn saving_blank_optional_fields_keeps_the_account_unverified_until_an_explicit_check() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    click(&mut rt, "providers-new");
    click(&mut rt, "provider-custom");
    type_into(&mut rt, "provider-id", "openai");
    type_into(&mut rt, "provider-label", "No key yet");
    click(&mut rt, "provider-save");
    wait_for_accounts(&mut rt);
    let rows = run(handle.providers()).unwrap();
    let row = &rows[0];
    assert!(row.model.is_empty() && row.base_url.is_empty() && row.enabled);
    let instance = row.instance_id.as_deref().unwrap();
    let state = run(handle.provider_validation("openai", instance)).unwrap();
    assert!(!state.has_credentials && state.validation.is_none());
    let tree = rt.accessibility_json();
    assert!(node(&tree, "provider-validation-result").is_none());
    assert!(
        node(&tree, "provider-status")
            .unwrap()
            .to_string()
            .contains("Use Find models to check availability")
    );
    click(&mut rt, &format!("provider-edit-openai:{instance}"));
    click(&mut rt, "provider-advanced");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-validate").is_some()
    });
    click(&mut rt, "provider-validate");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-validation-result").is_some()
    });
    let result = node(&rt.accessibility_json(), "provider-validation-result")
        .unwrap()
        .to_string();
    assert!(
        result.contains("did not pass validation")
            && result.contains("Missing required credentials")
    );
}

#[test]
fn explicit_discovery_switches_from_openai_to_groq_without_reusing_the_old_choice() {
    let models = |id: &str| {
        vec![Ok(vec![ModelInfo {
            id: id.into(),
            owned_by: None,
        }])]
    };
    let (_directory, mut rt) = injected_accounts(HashMap::from([
        ("openai:work".into(), catalog("openai", models("model-a"))),
        ("groq:work".into(), catalog("groq", models("picked-model"))),
    ]));
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "AI", "", Some("sk-openai-canary"));
    run(handle.save_provider(ProviderEdit {
        id: "groq".into(),
        instance_id: "work".into(),
        label: "Groq".into(),
        api_key: Some("sk-groq-canary".into()),
        enabled: true,
        ..Default::default()
    }))
    .unwrap();
    refresh(&mut rt);
    click(&mut rt, "provider-choose-openai:work");
    click(&mut rt, "provider-load-models");
    pump_until(&mut rt, |rt| {
        rt.find("provider-model-choice-model-a").is_some()
    });
    click(&mut rt, "provider-model-choice-model-a");
    assert_eq!(value(&rt, "provider-chat-model"), "model-a");
    click(&mut rt, "provider-choose-groq:work");
    assert_eq!(value(&rt, "provider-chat-model"), "");
    let switched = rt.accessibility_json();
    for key in [
        "provider-model-choice-model-a",
        "provider-model-choice-picked-model",
        "provider-models-loading",
    ] {
        assert!(node(&switched, key).is_none());
    }
    click(&mut rt, "provider-load-models");
    pump_until(&mut rt, |rt| {
        rt.find("provider-model-choice-picked-model").is_some()
    });
    assert_eq!(value(&rt, "provider-chat-model"), "");
    click(&mut rt, "provider-model-choice-picked-model");
    assert_eq!(value(&rt, "provider-chat-model"), "picked-model");
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Selected account: Groq"));
    for stale in ["model-a", "sk-openai-canary", "sk-groq-canary"] {
        assert!(!tree.contains(stale));
    }
    assert!(
        run(handle.settings::<ChatProviderSettings>())
            .unwrap()
            .active_provider
            .is_empty()
    );
}

#[test]
fn malformed_discovery_and_a_secret_in_the_owner_reject_the_entire_reply_but_keep_good_models() {
    let model = |id: &str, owner: Option<&str>| ModelInfo {
        id: id.into(),
        owned_by: owner.map(str::to_owned),
    };
    let (_directory, mut rt) = injected_app(vec![
        Ok(vec![model("gpt-4o", None)]),
        Ok(vec![model("injected-model", None), model("   ", None)]),
        Ok(vec![model(
            "injected-model",
            Some("apiKey=sk-model-SECRET"),
        )]),
        Ok(vec![model("picked-model", None)]),
    ]);
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "", Some("sk-model-SECRET"));
    refresh(&mut rt);
    click(&mut rt, "provider-choose-openai:work");
    click(&mut rt, "provider-load-models");
    pump_until(&mut rt, |rt| {
        rt.find("provider-model-choice-gpt-4o").is_some()
    });
    click(&mut rt, "provider-model-choice-gpt-4o");
    for _ in 0..2 {
        click(&mut rt, "provider-load-models");
        pump_until(&mut rt, |rt| {
            node(&rt.accessibility_json(), "provider-models-error").is_some()
        });
        let tree = rt.accessibility_json();
        assert!(
            node(&tree, "provider-models-error")
                .unwrap()
                .to_string()
                .contains("Could not find models")
        );
        assert!(node(&tree, "provider-model-choice-gpt-4o").is_some());
        assert!(node(&tree, "provider-load-models").is_some());
        assert_eq!(value(&rt, "provider-chat-model"), "gpt-4o");
        for leak in ["injected-model", "apiKey", "SECRET"] {
            assert!(!tree.to_string().contains(leak));
        }
    }
    click(&mut rt, "provider-load-models");
    pump_until(&mut rt, |rt| {
        rt.find("provider-model-choice-picked-model").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(node(&tree, "provider-models-error").is_none());
    assert!(node(&tree, "provider-model-choice-gpt-4o").is_none());
    assert_eq!(value(&rt, "provider-chat-model"), "gpt-4o");
    assert!(
        run(handle.settings::<ChatProviderSettings>())
            .unwrap()
            .active_model
            .is_empty()
    );
}

#[test]
fn saving_does_not_discover_models_and_an_unknown_provider_failure_replaces_save_feedback() {
    let (_directory, mut rt) = injected_app(vec![
        Err(LlmError::UnsupportedProvider(
            "provider not found: sk-LEAKED".into(),
        )),
        Ok(vec![ModelInfo {
            id: "picked-model".into(),
            owned_by: None,
        }]),
    ]);
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "", Some("sk-preserved"));
    refresh(&mut rt);
    click(&mut rt, "provider-edit-openai:work");
    type_into(&mut rt, "provider-model", "bad-model");
    click(&mut rt, "provider-save");
    wait_for_accounts(&mut rt);
    let saved = rt.accessibility_json();
    assert!(
        node(&saved, "provider-status")
            .unwrap()
            .to_string()
            .contains("account saved")
    );
    assert!(node(&saved, "provider-models-error").is_none());
    assert_eq!(run(handle.providers()).unwrap()[0].model, "bad-model");
    click(&mut rt, "provider-choose-openai:work");
    click(&mut rt, "provider-load-models");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-models-error").is_some()
    });
    let failed = rt.accessibility_json();
    assert!(node(&failed, "provider-status").is_none());
    assert!(
        node(&failed, "provider-models-error")
            .unwrap()
            .to_string()
            .contains("Could not find models")
    );
    for item in [
        "sk-LEAKED",
        "sk-preserved",
        "gpt-4o",
        "picked-model",
        "account saved",
    ] {
        assert!(!failed.to_string().contains(item));
    }
    assert_eq!(value(&rt, "provider-chat-model"), "bad-model");
    click(&mut rt, "provider-load-models");
    pump_until(&mut rt, |rt| {
        rt.find("provider-model-choice-picked-model").is_some()
    });
    assert!(node(&rt.accessibility_json(), "provider-models-error").is_none());
}

#[test]
fn an_unreadable_validation_store_clears_the_old_pass_and_the_same_account_can_retry() {
    let model = || {
        Ok(vec![ModelInfo {
            id: "gpt-4o".into(),
            owned_by: None,
        }])
    };
    let (directory, mut rt) = injected_app(vec![model(), model()]);
    let db = database(&directory);
    seed(&mut rt, "work", "Work", "gpt-4o", Some("sk-validation"));
    refresh(&mut rt);
    click(&mut rt, "provider-edit-openai:work");
    click(&mut rt, "provider-advanced");
    pump_until(&mut rt, |rt| rt.find("provider-validate").is_some());
    click(&mut rt, "provider-validate");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("passed validation")
    });
    db.execute(
        "UPDATE settings SET value = ?1 WHERE key = 'settings/provider-validation'",
        [r#"["sk-LEAKED", "/etc/anima/config", {"apiKey":"nested-canary"}]"#],
    )
    .unwrap();
    click(&mut rt, "provider-validate-force");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-validation-error").is_some()
    });
    let failed = rt.accessibility_json();
    assert!(
        node(&failed, "provider-validation-error")
            .unwrap()
            .to_string()
            .contains("Could not validate the saved account")
    );
    assert!(node(&failed, "provider-validate-force").is_some());
    assert!(node(&failed, "provider-validation-result").is_none());
    assert!(node(&failed, "provider-validation-bypass").is_none());
    for value in [
        "sk-validation",
        "sk-LEAKED",
        "/etc/anima",
        "nested-canary",
        "apiKey",
        "passed validation",
        "Checking provider status",
    ] {
        assert!(!failed.to_string().contains(value));
    }
    click(&mut rt, "provider-validation-refresh");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Could not read the saved credential status")
    });
    db.execute(
        "UPDATE settings SET value = '{}' WHERE key = 'settings/provider-validation'",
        [],
    )
    .unwrap();
    click(&mut rt, "provider-validate-force");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("passed validation")
    });
    assert!(node(&rt.accessibility_json(), "provider-validation-error").is_none());
}

#[test]
fn catalog_search_shows_the_bundled_platform_model_and_version_without_changing_accounts() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    let catalog = run(handle.provider_catalog()).unwrap();
    let model = catalog
        .models
        .iter()
        .find(|model| model.platform == "groq" && model.enabled)
        .unwrap();
    let platform = catalog
        .platforms
        .iter()
        .find(|p| p.id == model.platform)
        .unwrap();
    click(&mut rt, "providers-catalog");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-catalog-version").is_some()
    });
    type_into(&mut rt, "provider-catalog-search", &model.model_id);
    let tree = rt.accessibility_json();
    assert!(
        node(&tree, "provider-catalog-version")
            .unwrap()
            .to_string()
            .contains(&format!("Catalog {}", catalog.version))
    );
    let row = node(
        &tree,
        &format!(
            "provider-catalog-model-{}:{}",
            model.platform, model.model_id
        ),
    )
    .unwrap()
    .to_string();
    assert!(row.contains(&format!("{} · {}", platform.name, model.model_id)));
    assert!(
        tree.to_string()
            .contains("A reference catalog, not a check")
    );
    assert!(run(handle.providers()).unwrap().is_empty());
}

#[test]
fn on_device_speech_details_report_actual_availability_and_only_public_voice_metadata() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.save_provider(ProviderEdit {
        id: "kokoro-local".into(),
        instance_id: "studio".into(),
        label: "Studio".into(),
        model: "local-voice".into(),
        base_url: Some("https://example.invalid/v1".into()),
        enabled: true,
        api_key: Some("sk-LEAKED".into()),
        ..Default::default()
    }))
    .unwrap();
    run(handle.update::<VoiceDesignsSettings>(|voices| {
        voices.designs.insert(
            "kokoro-local".into(),
            vec![serde_json::json!({
                "id":"soft-local", "name":"Soft voice", "designPrompt":"tok-LEAKED",
            })],
        );
    }))
    .unwrap();
    refresh(&mut rt);
    click(&mut rt, "provider-edit-kokoro-local:studio");
    click(&mut rt, "provider-advanced");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json().to_string().contains("Soft voice")
    });
    let detail = rt.accessibility_json();
    let text = detail.to_string();
    for public in [
        "Provider: kokoro-local:studio",
        "Saved fields: Base URL, model",
        "Client supports:",
        "Bella · af_bella",
        "Soft voice · soft-local",
    ] {
        assert!(text.contains(public), "missing {public}");
    }
    for private in [
        "sk-LEAKED",
        "tok-LEAKED",
        "designPrompt",
        "Engine prepared",
        "loaded in the renderer",
    ] {
        assert!(!text.contains(private));
    }
    assert!(node(&detail, "provider-engine-dispose").is_none());
    assert!(!run(handle.engine_prepared("kokoro-local", "studio")).unwrap());
    if cfg!(feature = "kokoro") {
        assert!(node(&detail, "provider-engine-prepare").is_some());
    } else {
        assert!(text.contains("This build does not include the local engine."));
        assert!(node(&detail, "provider-engine-prepare").is_none());
    }
}

#[test]
fn whisper_details_keep_downloads_separate_from_preparation_and_backend_availability() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    run(handle.save_provider(ProviderEdit {
        id: "whisper-local".into(),
        instance_id: "studio".into(),
        enabled: true,
        ..Default::default()
    }))
    .unwrap();
    refresh(&mut rt);
    click(&mut rt, "provider-edit-whisper-local:studio");
    click(&mut rt, "provider-advanced");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-engine-refresh").is_some()
    });
    let tree = rt.accessibility_json();
    let hint = node(&tree, "provider-whisper-downloads")
        .unwrap()
        .to_string();
    assert!(hint.contains("Settings → Local inference"));
    assert!(hint.contains("Voice → Listening"));
    assert!(!run(handle.engine_prepared("whisper-local", "studio")).unwrap());
    assert!(node(&tree, "provider-engine-dispose").is_none());
    if cfg!(feature = "whisper-local") {
        assert!(node(&tree, "provider-engine-prepare").is_some());
    } else {
        assert!(
            tree.to_string()
                .contains("This build does not include the local engine.")
        );
        assert!(node(&tree, "provider-engine-prepare").is_none());
    }
}

#[test]
fn stale_advanced_refresh_cannot_present_a_replacement_accounts_engine_or_credentials() {
    let (directory, mut rt) = injected_app(vec![]);
    seed(&mut rt, "work", "Work", "old", None);
    refresh(&mut rt);
    click(&mut rt, "provider-edit-openai:work");
    click(&mut rt, "provider-advanced");
    pump_until(&mut rt, |rt| {
        let view = rt.accessibility_json().to_string();
        view.contains("there is no local engine to prepare")
            && view.contains("No stored credential was detected")
    });
    let db = database(&directory);
    db.execute("UPDATE providers SET updated_at = updated_at + 1, config = ?1 WHERE id = 'openai' AND instance_id = 'work'",
        [r#"{"model":"replacement","api_key":"sk-successor"}"#]).unwrap();
    click(&mut rt, "provider-engine-refresh");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Could not update the provider engine")
    });
    click(&mut rt, "provider-validation-refresh");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-validation-error").is_some()
    });
    let tree = rt.accessibility_json();
    let text = tree.to_string();
    for leaked in [
        "there is no local engine to prepare",
        "A credential is stored",
        "sk-successor",
        "replacement",
    ] {
        assert!(!text.contains(leaked));
    }
    assert_eq!(value(&rt, "provider-model"), "old");
    assert!(node(&tree, "provider-engine-prepare").is_none());
    assert!(node(&tree, "provider-engine-dispose").is_none());
}

#[test]
fn a_replaced_favorite_cannot_be_removed_using_the_same_id_and_model() {
    let (directory, mut rt) = injected_app(vec![]);
    let handle = rt.state.runtime_handle().unwrap();
    let db = database(&directory);
    run(handle.update::<ModelFavoritesSettings>(|s| {
        s.favorites.push(serde_json::json!({"id":"first", "provider":"openai:work", "model":"m", "name":"Original"}));
    })).unwrap();
    refresh(&mut rt);
    click(&mut rt, "provider-favorite-remove-0");
    db.execute("UPDATE settings SET value = json_set(value, '$.favorites[0].name', 'Replacement'), updated_at = 0 WHERE key = 'settings/model-favorites'", []).unwrap();
    observe_settings_writes(&db);
    let favorite_writes = || {
        db.query_row(
            "SELECT COUNT(*) FROM selection_writes WHERE key = 'settings/model-favorites'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
    };
    click(&mut rt, "provider-favorite-confirm");
    wait_for_error(&mut rt, "Could not update favorites");
    let restored = run(handle.settings::<ModelFavoritesSettings>()).unwrap();
    assert_eq!(restored.favorites[0]["name"], "Replacement");
    assert!(restored.deleted_keys.is_empty());
    assert_eq!(favorite_writes(), 0);
    assert_eq!(
        db.query_row(
            "SELECT updated_at FROM settings WHERE key = 'settings/model-favorites'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("Favorite removed.")
    );

    refresh(&mut rt);
    click(&mut rt, "provider-favorite-remove-0");
    click(&mut rt, "provider-favorite-confirm");
    pump_until(&mut rt, |rt| {
        rt.accessibility_json()
            .to_string()
            .contains("Favorite removed.")
    });
    let removed = run(handle.settings::<ModelFavoritesSettings>()).unwrap();
    assert!(removed.favorites.is_empty());
    assert_eq!(removed.deleted_keys, ["openai:work::m", "openai:work:m"]);
    assert_eq!(favorite_writes(), 1);
}
