// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anima_app::{State, test_app, test_app_with_runtime};
use anima_core::settings::{ChatProviderSettings, ConsciousnessSettings};
use anima_llm::{ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::providers::ProviderEdit;
use anima_runtime::settings::ModelFavoritesSettings;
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
    rt.click("providers-reload");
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

struct ModelCatalog {
    responses: Mutex<VecDeque<Result<Vec<ModelInfo>, LlmError>>>,
}

#[async_trait::async_trait]
impl ChatProvider for ModelCatalog {
    fn id(&self) -> &str {
        "openai"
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
    let directory = tempfile::tempdir().unwrap();
    let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
    let provider = Arc::new(ModelCatalog {
        responses: Mutex::new(responses.into()),
    });
    let providers: HashMap<String, Arc<dyn ChatProvider>> =
        HashMap::from([("openai:work".into(), provider as Arc<dyn ChatProvider>)]);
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
            "sk-validation-canary https://private.invalid".into(),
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
    assert!(!tree.contains("sk-validation-canary"));
    assert!(!tree.contains("sk-credential-canary"));
    assert!(!tree.contains("private.invalid"));
    assert_eq!(value(&rt, "provider-model"), "gpt-4o");
}

#[test]
fn new_account_password_is_masked_and_saved_without_becoming_metadata() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    rt.click("providers-new");
    type_into(&mut rt, "provider-definition-search", "openai");
    pump_until(&mut rt, |rt| {
        node(&rt.accessibility_json(), "provider-definition-openai").is_some()
    });
    click(&mut rt, "provider-definition-openai");
    let fields = rt.accessibility_json();
    let required = node(&fields, "provider-required-fields")
        .unwrap()
        .to_string();
    assert!(required.contains("API Key") && required.contains("Model"));
    type_into(&mut rt, "provider-label", "Personal account");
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
}

#[test]
fn non_chat_accounts_remain_editable_but_cannot_be_chosen_even_from_favorites() {
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "chat-model", None);
    run(handle.select_provider("openai:work", "chosen-model")).unwrap();
    for family in [
        "openai-audio-speech",
        "deepgram-transcription",
        "amazon-bedrock",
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
        "deepgram-transcription",
        "amazon-bedrock",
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
    let mut rt = app();
    let handle = rt.state.runtime_handle().unwrap();
    seed(&mut rt, "work", "Work", "", None);
    refresh(&mut rt);
    click(&mut rt, "provider-favorite-save");
    assert!(node(&rt.accessibility_json(), "provider-error").is_some());
    click(&mut rt, "provider-choose-openai:work");
    click(&mut rt, "provider-favorite-save");
    assert!(node(&rt.accessibility_json(), "provider-error").is_some());
    type_into(&mut rt, "provider-chat-model", "  *  ");
    click(&mut rt, "provider-favorite-save");
    assert!(node(&rt.accessibility_json(), "provider-error").is_some());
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
    rt.click("provider-save");
    assert!(node(&rt.accessibility_json(), "provider-error").is_some());
    assert_eq!(value(&rt, "provider-label"), "Keep this draft");
    assert!(run(handle.providers()).unwrap().is_empty());
}
