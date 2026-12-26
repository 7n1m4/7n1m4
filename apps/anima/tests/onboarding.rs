// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, test_app, test_app_with_runtime};
use anima_core::settings::{
    CardsSettings, ChatProviderSettings, HearingSettings, OnboardingSettings, SpeechSettings,
    UserProfileSettings,
};
use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
use anima_runtime::downloads::{DownloadState, ModelId, ModelSnapshot};
use anima_runtime::{ProfilePaths, Runtime as Profile};
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SIZE: (f32, f32) = (960.0, 800.0);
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

fn text_present(tree: &Value, needle: &str) -> bool {
    ["name", "value"].iter().any(|field| {
        tree.get(field)
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains(needle))
    }) || tree
        .get("children")
        .and_then(Value::as_array)
        .is_some_and(|children| children.iter().any(|child| text_present(child, needle)))
}

fn press(rt: &mut Runtime<State>, key: &str) {
    let target = key.to_owned();
    rt.update(move |_, tx| tx.scroll_into_view(target));
    rt.frame(DT);
    rt.click(key);
}

fn jump_keys(tree: &Value, keys: &mut Vec<String>) {
    if let Some(key) = tree
        .get("key")
        .and_then(Value::as_str)
        .filter(|key| key.starts_with("setup-jump-"))
    {
        keys.push(key.to_owned());
    }
    if let Some(children) = tree.get("children").and_then(Value::as_array) {
        for child in children {
            jump_keys(child, keys);
        }
    }
}

fn wait_for(rt: &mut Runtime<State>, key: &str) {
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), key).is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("setup did not expose {key}");
}

fn setup() -> Runtime<State> {
    let mut rt =
        test_app("onboarding", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    rt
}

fn jump(rt: &mut Runtime<State>, step: &str) {
    press(rt, "setup-all-steps");
    press(rt, &format!("setup-jump-{step}"));
    wait_for(rt, &format!("setup-step-{step}"));
    wait_for(
        rt,
        if step == "finale" {
            "setup-launch"
        } else {
            "setup-next"
        },
    );
}

fn type_text(rt: &mut Runtime<State>, key: &str, text: &str) {
    press(rt, key);
    for ch in text.chars() {
        rt.key(KeyEvent::from(Key::Text(ch.to_string())));
    }
    rt.frame(DT);
}

fn replace_text(rt: &mut Runtime<State>, key: &str, text: &str) {
    press(rt, key);
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    rt.key(KeyEvent::from(Key::Backspace));
    rt.key(KeyEvent::from(Key::Text(text.into())));
    rt.frame(DT);
}

// Only the external provider is controlled. The wizard, account projections,
// session admission, terminal events and history all use the profile runtime.
struct StudioProvider {
    replies: Mutex<VecDeque<(&'static str, bool)>>,
}

#[async_trait::async_trait]
impl ChatProvider for StudioProvider {
    fn id(&self) -> &str {
        "openai-compatible"
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        Ok(vec![ModelInfo {
            id: "gpt-4o-mini".into(),
            owned_by: None,
        }])
    }

    async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
        use futures_util::{StreamExt, stream};
        if request.model != "gpt-4o-mini" {
            return Err(LlmError::Provider("Wrong model selected".into()));
        }
        let (text, complete) = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| LlmError::Provider("Unexpected extra turn".into()))?;
        let first = stream::iter([Ok(ChatChunk::text(text))]);
        if complete {
            Ok(Box::pin(
                first.chain(stream::iter([Ok(ChatChunk::finish("stop"))])),
            ))
        } else {
            Ok(Box::pin(first.chain(stream::pending())))
        }
    }
}

fn studio(paths: ProfilePaths, account: &str, replies: VecDeque<(&'static str, bool)>) -> Profile {
    let provider: Arc<dyn ChatProvider> = Arc::new(StudioProvider {
        replies: Mutex::new(replies),
    });
    Profile::open_with_providers(paths, HashMap::from([(account.into(), provider)])).unwrap()
}

fn wait_until(rt: &mut Runtime<State>, ready: impl Fn(&Value) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(DT);
        if ready(&rt.accessibility_json()) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "account or conversation did not settle"
        );
        std::thread::yield_now();
    }
}

fn send(rt: &mut Runtime<State>, message: &str) {
    wait_until(rt, |tree| {
        node(tree, "composer").is_some() && node(tree, "chat-loading").is_none()
    });
    type_text(rt, "composer", message);
    press(rt, "send");
}

#[test]
fn quiet_launch_activates_the_named_companion_for_chat() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = studio(
        paths,
        "openai-compatible",
        VecDeque::from([("Welcome aboard, Alice!", true)]),
    );
    let h = profile.handle();
    let mut rt = test_app_with_runtime("onboarding", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::default());
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let advance = |rt: &mut Runtime<State>, action: &str, step: &str| {
        press(rt, action);
        wait_for(rt, &format!("setup-step-{step}"));
        wait_for(
            rt,
            if step == "finale" {
                "setup-launch"
            } else {
                "setup-next"
            },
        );
        let tree = rt.accessibility_json();
        assert!(node(&tree, "stage-chat").is_none() && node(&tree, "composer").is_none());
    };
    wait_for(&mut rt, "setup-step-welcome");
    assert!(
        !executor
            .block_on(h.settings::<OnboardingSettings>())
            .unwrap()
            .completed
    );
    advance(&mut rt, "setup-next", "triage");
    advance(&mut rt, "setup-next", "appearance");
    press(&mut rt, "setup-theme-dark");
    advance(&mut rt, "setup-next", "experience");
    advance(&mut rt, "setup-archetype-quiet", "profile");
    replace_text(&mut rt, "setup-user-name", "Alice");
    advance(&mut rt, "setup-next", "consciousness");
    assert!(node(&rt.accessibility_json(), "setup-step-vessel").is_none());
    replace_text(&mut rt, "setup-llm-provider", "openai-compatible");
    replace_text(&mut rt, "setup-llm-model", "gpt-4o-mini");
    advance(&mut rt, "setup-next", "persona");
    replace_text(&mut rt, "setup-companion-name", "Airi Star");
    for step in ["memory", "tools", "finale"] {
        advance(&mut rt, "setup-next", step);
    }
    assert!(executor.block_on(h.cards()).unwrap().is_empty());
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "stage-chat");
    assert!(node(&rt.accessibility_json(), "setup-root").is_none());
    let saved = executor
        .block_on(h.settings::<OnboardingSettings>())
        .unwrap();
    assert!(saved.completed && !saved.skipped);
    assert_eq!(saved.draft["userName"], "Alice");
    let cards = executor.block_on(h.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].name, "Airi Star");
    let doc: serde_json::Value = serde_json::from_str(&cards[0].document).unwrap();
    assert_eq!(doc["data"]["name"], "Airi Star");
    assert_eq!(
        doc["data"]["extensions"]["airi"]["modules"]["displayModelId"],
        ""
    );
    assert_eq!(
        executor
            .block_on(h.settings::<CardsSettings>())
            .unwrap()
            .active_card_id,
        cards[0].id
    );
    press(&mut rt, "stage-chat");
    wait_for(&mut rt, "composer");
    let tree = rt.accessibility_json();
    assert!(text_present(
        node(&tree, "chat-header").unwrap(),
        "Airi Star"
    ));
    assert!(node(&tree, &format!("chat-character-{}", cards[0].id)).is_some());
    send(&mut rt, "Hi Airi Star!");
    wait_until(&mut rt, |tree| {
        text_present(tree, "Welcome aboard, Alice!") && node(tree, "send").is_some()
    });
    assert!(text_present(&rt.accessibility_json(), "Hi Airi Star!"));
    let sessions = executor.block_on(h.sessions()).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].metadata["characterId"], cards[0].id);
    let rows = executor.block_on(h.history(&sessions[0].id)).unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| (row.role.as_str(), row.content.as_str()))
            .collect::<Vec<_>>(),
        [
            ("user", "Hi Airi Star!"),
            ("assistant", "Welcome aboard, Alice!")
        ]
    );
}

#[test]
fn reopened_private_account_validates_and_routes_chat_with_honest_stopped_prefixes() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let profile = Profile::open(paths.clone()).unwrap();
    let executor = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let h = profile.handle();
    executor.block_on(async {
        h.skip_onboarding().await.unwrap();
        let card = h
            .create_card("Mira", r#"{"name":"Mira"}"#.into())
            .await
            .unwrap();
        h.update::<CardsSettings>(move |s| s.active_card_id = card.id)
            .await
            .unwrap();
        h.update::<SpeechSettings>(|s| s.enabled = false)
            .await
            .unwrap();
    });
    let size = (960., 1350.);
    let mut rt = test_app_with_runtime("settings", size, profile)
        .headless_runtime_with_on_ready(size, Env::default());
    wait_for(&mut rt, "settings-route-area-providers");
    press(&mut rt, "settings-route-area-providers");
    wait_for(&mut rt, "providers-new");
    press(&mut rt, "providers-new");
    replace_text(&mut rt, "provider-definition-search", "openai");
    wait_for(&mut rt, "provider-definition-openai");
    press(&mut rt, "provider-definition-openai");
    let secret = "sk-test-write-only-account-canary";
    replace_text(&mut rt, "provider-id", "acme-llm");
    replace_text(&mut rt, "provider-label", "Acme Studio");
    replace_text(&mut rt, "provider-model", "gpt-4o-mini");
    replace_text(
        &mut rt,
        "provider-base-url",
        "https://acme.example.invalid/v1",
    );
    replace_text(&mut rt, "provider-key", secret);
    assert!(!rt.accessibility_json().to_string().contains(secret));
    press(&mut rt, "provider-save");
    wait_until(&mut rt, |tree| {
        node(tree, "provider-editor").is_none() && text_present(tree, "Acme Studio")
    });
    let rows = executor.block_on(h.providers()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "acme-llm");
    let instance = rows[0].instance_id.as_deref().unwrap();
    let account = format!("acme-llm:{instance}");
    quit_and_release(&mut rt, &paths);
    let reopened = studio(
        paths,
        &account,
        VecDeque::from([
            (
                "Sunlight fills the studio!<|ACT:emotion=calm|> Ready to build.",
                true,
            ),
            ("Partial stream in progress...", false),
            ("Aborted fragment", false),
        ]),
    );
    drop(rt);
    let h = reopened.handle();
    let mut rt = test_app_with_runtime("providers", size, reopened)
        .headless_runtime_with_on_ready(size, Env::default());
    let edit_key = format!("provider-edit-{account}");
    wait_for(&mut rt, &edit_key);
    let public = executor.block_on(h.providers()).unwrap();
    assert_eq!(public.len(), 1);
    for key in ["apiKey", "api_key"] {
        assert!(public[0].config.get(key).is_none());
    }
    assert!(!serde_json::to_string(&public).unwrap().contains(secret));
    assert!(!rt.accessibility_json().to_string().contains(secret));
    assert!(
        executor
            .block_on(h.provider_validation("acme-llm", instance))
            .unwrap()
            .has_credentials
    );
    press(&mut rt, &edit_key);
    assert!(!rt.accessibility_json().to_string().contains(secret));
    press(&mut rt, "provider-advanced");
    wait_for(&mut rt, "provider-validate");
    press(&mut rt, "provider-validate");
    wait_for(&mut rt, "provider-validation-result");
    assert!(text_present(&rt.accessibility_json(), "passed validation"));
    press(&mut rt, "provider-editor-back");
    press(&mut rt, &format!("provider-choose-{account}"));
    press(&mut rt, "provider-load-models");
    wait_for(&mut rt, "provider-model-choice-gpt-4o-mini");
    press(&mut rt, "provider-model-choice-gpt-4o-mini");
    press(&mut rt, "provider-use-chat");
    wait_until(&mut rt, |tree| text_present(tree, "Chat provider saved."));
    let selected = executor
        .block_on(h.settings::<ChatProviderSettings>())
        .unwrap();
    assert_eq!(selected.active_provider, account);
    assert_eq!(selected.active_model, "gpt-4o-mini");
    press(&mut rt, "providers-reload");
    wait_until(&mut rt, |tree| {
        node(tree, "providers-loading").is_none() && node(tree, "provider-chat-model").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(text_present(
        node(&tree, "provider-chat-model").unwrap(),
        "gpt-4o-mini"
    ));
    assert!(!tree.to_string().contains(secret));
    press(&mut rt, "back");
    wait_for(&mut rt, "stage-chat");
    press(&mut rt, "stage-chat");
    send(&mut rt, "How is the studio today?");
    wait_until(&mut rt, |tree| {
        text_present(tree, "Sunlight fills the studio! Ready to build.")
            && node(tree, "send").is_some()
    });
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "How is the studio today?"));
    assert!(!tree.to_string().contains("<|ACT:"));
    let sessions = executor.block_on(h.sessions()).unwrap();
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0].id;
    let history = executor.block_on(h.history(session)).unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].role, "user");
    assert_eq!(history[0].content, "How is the studio today?");
    assert_eq!(history[1].role, "assistant");
    assert!(history[1].content.contains("Sunlight fills the studio!"));
    for (question, partial, from_ui) in [
        (
            "Tell me an endless tale",
            "Partial stream in progress...",
            true,
        ),
        ("Will abort on daemon side", "Aborted fragment", false),
    ] {
        send(&mut rt, question);
        wait_until(&mut rt, |tree| {
            text_present(tree, partial) && node(tree, "stop").is_some()
        });
        if from_ui {
            press(&mut rt, "stop");
        } else {
            let turn = executor.block_on(h.turn(session)).unwrap().unwrap();
            assert!(
                executor
                    .block_on(h.stop(session, &turn.message_id))
                    .unwrap()
            );
        }
        wait_until(&mut rt, |tree| {
            node(tree, "chat-stopped").is_some() && node(tree, "send").is_some()
        });
        let tree = rt.accessibility_json();
        assert!(node(&tree, "stop").is_none());
        assert!(text_present(&tree, question) && text_present(&tree, partial));
        let history = executor.block_on(h.history(session)).unwrap();
        let last = history.last().unwrap();
        assert_eq!(last.content, partial);
        assert_eq!(last.metadata["turnOutcome"], "cancelled");
    }
    assert_eq!(rt.state.screen, Screen::Chat);
}

#[test]
fn quiet_selection_prunes_body_and_voice_but_keeps_profile_when_revisited() {
    let mut rt = setup();
    assert!(text_present(&rt.accessibility_json(), "Welcome to Anima"));
    assert!(node(&rt.accessibility_json(), "setup-back").is_none());
    press(&mut rt, "setup-all-steps");
    assert!(node(&rt.accessibility_json(), "setup-jump-vessel").is_some());
    press(&mut rt, "setup-jump-welcome");
    wait_for(&mut rt, "setup-next");
    for step in ["triage", "appearance", "experience"] {
        press(&mut rt, "setup-next");
        wait_for(&mut rt, &format!("setup-step-{step}"));
        wait_for(&mut rt, "setup-next");
    }
    press(&mut rt, "setup-archetype-quiet");
    wait_for(&mut rt, "setup-user-name");
    let executor = tokio::runtime::Runtime::new().unwrap();
    let saved = executor
        .block_on(
            rt.state
                .runtime_handle()
                .unwrap()
                .settings::<OnboardingSettings>(),
        )
        .unwrap();
    assert_eq!(saved.draft["experienceArchetype"], "quiet");
    assert_eq!(saved.draft["modules"]["hearing"], false);
    assert_eq!(saved.draft["modules"]["speech"], false);
    assert_eq!(saved.draft["modules"]["memory"], true);
    assert_eq!(saved.draft["modules"]["tools"], true);
    assert_eq!(saved.draft["vesselDisplayModelId"], "");
    assert_eq!(saved.draft["screenWatcherEnabled"], false);
    assert_eq!(saved.draft["heartbeatsEnabled"], false);
    type_text(&mut rt, "setup-user-name", " Ada");
    press(&mut rt, "setup-back");
    wait_for(&mut rt, "setup-archetype-quiet");
    press(&mut rt, "setup-all-steps");
    let steps = rt.accessibility_json();
    assert!(node(&steps, "setup-jump-vessel").is_none());
    assert!(node(&steps, "setup-jump-speech").is_none());
    assert!(node(&steps, "setup-jump-hearing").is_none());
    assert!(node(&steps, "setup-jump-memory").is_some());
    assert!(node(&steps, "setup-jump-tools").is_some());
    press(&mut rt, "setup-jump-profile");
    wait_for(&mut rt, "setup-user-name");
    assert!(text_present(&rt.accessibility_json(), "Ada"));
}

#[test]
fn module_controls_change_real_step_navigation_and_screen_is_independent() {
    let mut rt = setup();
    jump(&mut rt, "experience");
    press(&mut rt, "setup-module-speech");
    press(&mut rt, "setup-module-screen");
    press(&mut rt, "setup-all-steps");
    let steps = rt.accessibility_json();
    assert!(node(&steps, "setup-jump-speech").is_none());
    assert!(node(&steps, "setup-jump-screen").is_some());
    assert!(node(&steps, "setup-jump-vision").is_some());
    assert!(node(&steps, "setup-jump-proactivity").is_none());
    press(&mut rt, "setup-jump-screen");
    wait_for(&mut rt, "setup-screen-enabled");
}

fn whisper_receipt(rt: &mut Runtime<State>, revision: u64, state: DownloadState) {
    rt.update(move |s, _| {
        s.preview_model_snapshot(ModelSnapshot {
            id: ModelId::Whisper,
            revision,
            verified: false,
            state,
        });
    });
    rt.frame(DT);
}

#[test]
fn stale_download_consent_cannot_start_a_replacement_transfer() {
    let mut rt = test_app("onboarding-hearing", SIZE)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "model-whisper-review");
    press(&mut rt, "model-whisper-review");
    wait_for(&mut rt, "model-whisper-start");
    let tree = rt.accessibility_json();
    let panel = node(&tree, "model-whisper").unwrap();
    let info = ModelId::Whisper.info();
    assert!(text_present(panel, info.source));
    assert!(text_present(panel, info.license));
    assert!(text_present(panel, &format!("{} bytes", info.bytes)));
    assert!(text_present(panel, "does not start the engine"));
    assert!(node(panel, "model-whisper-cancel").is_none());

    // A replacement can look identical to the reviewed, missing file after
    // an intervening transfer and removal. Consent belongs to one revision.
    whisper_receipt(&mut rt, u64::MAX, DownloadState::Idle);
    let tree = rt.accessibility_json();
    assert!(node(&tree, "model-whisper-review").is_some());
    assert!(node(&tree, "model-whisper-start").is_none());
    assert!(node(&tree, "model-whisper-verified").is_none());
    assert!(node(&tree, "model-whisper-cancel").is_none());
}

#[test]
fn confirmed_start_reports_an_offline_admission_rejection_and_allows_review_again() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    let blocked = paths.cache.join("managed-models");
    let profile = Profile::open(paths).unwrap();
    // Two independent barriers before transport: the managed directory is a
    // regular file for this profile's whole lifetime, and the reviewed revision
    // cannot match the real store. Never give Start a usable download target.
    std::fs::write(&blocked, b"occupied").unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    executor
        .block_on(profile.handle().update::<OnboardingSettings>(|settings| {
            settings.draft["currentStep"] = "hearing".into();
            settings.draft["modules"]["hearing"] = true.into();
            settings.draft["sttProvider"] = "whisper-local".into();
        }))
        .unwrap();
    let mut rt = test_app_with_runtime("onboarding", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "model-whisper-retry");
    whisper_receipt(&mut rt, u64::MAX, DownloadState::Idle);
    press(&mut rt, "model-whisper-review");
    wait_for(&mut rt, "model-whisper-start");
    assert!(node(&rt.accessibility_json(), "model-whisper-error").is_none());
    press(&mut rt, "model-whisper-start");
    wait_for(&mut rt, "model-whisper-error");
    let tree = rt.accessibility_json();
    assert!(text_present(
        node(&tree, "model-whisper-error").unwrap(),
        "The download changed. Check its current status before trying again."
    ));
    assert!(node(&tree, "model-whisper-start").is_none());
    assert!(node(&tree, "model-whisper-verified").is_none());
    assert!(node(&tree, "model-whisper-cancel").is_none());
    assert_eq!(std::fs::read(blocked).unwrap(), b"occupied");
    press(&mut rt, "model-whisper-review");
    wait_for(&mut rt, "model-whisper-decline");
    press(&mut rt, "model-whisper-decline");
    wait_for(&mut rt, "model-whisper-review");
    assert!(node(&rt.accessibility_json(), "model-whisper-start").is_none());
}

#[test]
fn held_cancel_stays_with_one_transfer_across_progress_and_replacement() {
    let mut rt = test_app("onboarding-hearing", SIZE)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "model-whisper-review");
    let bytes = ModelId::Whisper.info().bytes;
    let downloading = |received| DownloadState::Downloading { received };
    let cancel = "model-whisper-cancel";
    whisper_receipt(&mut rt, u64::MAX - 1, downloading(bytes / 4));
    rt.update(move |_, tx| tx.scroll_into_view(cancel));
    rt.frame(DT);
    let (x, y) = rt.find(cancel).unwrap();
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    whisper_receipt(&mut rt, u64::MAX, downloading(bytes / 4));
    assert_eq!(rt.find(cancel), Some((x, y)));
    rt.pointer_up(x, y);
    rt.frame(DT);
    assert!(rt.find(cancel).is_some());
    assert!(node(&rt.accessibility_json(), "model-whisper-error").is_none());

    // A byte update to this same attempt must *not* retire a deliberate press.
    // Its cancel reaches the real runtime, which has no such active attempt.
    rt.pointer_down(x, y);
    rt.frame(DT);
    assert!(rt.pressing());
    whisper_receipt(&mut rt, u64::MAX, downloading(bytes / 2 + 1));
    assert!(text_present(&rt.accessibility_json(), "Downloading · 50%"));
    rt.pointer_up(x, y);
    wait_for(&mut rt, "model-whisper-error");
    assert!(text_present(
        &rt.accessibility_json(),
        "The download changed."
    ));
    assert!(!text_present(
        &rt.accessibility_json(),
        "Download cancelled."
    ));
    whisper_receipt(&mut rt, u64::MAX, downloading(bytes));
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "Verifying the file…"));
    assert!(node(&tree, "model-whisper-verified").is_none());
}

#[test]
fn corrupt_model_recovery_needs_fresh_consent_after_leaving() {
    let mut rt = test_app("onboarding-hearing-recovery", SIZE)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "model-whisper-retry");
    let tree = rt.accessibility_json();
    assert!(text_present(
        node(&tree, "model-whisper-error").unwrap(),
        "Verification failed. The file size or checksum didn’t match."
    ));
    assert!(node(&tree, "model-whisper-verified").is_none());
    press(&mut rt, "model-whisper-retry");
    wait_for(&mut rt, "model-whisper-start");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-picker");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "model-whisper-retry");
    let tree = rt.accessibility_json();
    assert!(text_present(&tree, "Retry the download."));
    assert!(node(&tree, "model-whisper-start").is_none());
    assert!(node(&tree, "model-whisper-cancel").is_none());
}

#[test]
fn reopening_hearing_refreshes_the_unedited_account_without_inheriting_private_paths() {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    // Preserve the distinction between an implicit local default and a saved
    // explicit provider or model, including an intentional empty string.
    let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(db)
        .set(
            "settings/onboarding",
            &serde_json::json!({"onboarding/v3-draft": {
                "currentStep": "hearing", "modules": {"hearing": true}
            }}),
        )
        .unwrap();
    let profile = Profile::open(paths).unwrap();
    let handle = profile.handle();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut rt = test_app_with_runtime("onboarding", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "setup-stt-selected");
    assert!(text_present(
        node(&rt.accessibility_json(), "setup-stt-selected").unwrap(),
        "Local Whisper (local configuration)"
    ));
    let reopen = |rt: &mut Runtime<State>, provider: &'static str| {
        rt.update(|s, _| s.navigate(Screen::Settings));
        rt.frame(DT);
        executor
            .block_on(handle.update::<HearingSettings>(move |hearing| {
                hearing.active_provider = provider.into();
                hearing.active_model = "/private/saved-model.ggml".into();
            }))
            .unwrap();
        rt.update(|s, _| s.navigate(Screen::Onboarding));
        wait_for(rt, "setup-stt-selected");
        let tree = rt.accessibility_json();
        assert!(text_present(
            node(&tree, "setup-stt-selected").unwrap(),
            "Local Whisper (saved account)"
        ));
        assert!(!text_present(&tree, "private-instance"));
        assert!(!text_present(&tree, "saved-model.ggml"));
    };
    reopen(&mut rt, "whisper-local:private-instance");
    replace_text(&mut rt, "setup-stt-model", "my-choice.ggml");
    reopen(&mut rt, "whisper-local");
    assert!(text_present(
        node(&rt.accessibility_json(), "setup-stt-model").unwrap(),
        "my-choice.ggml"
    ));
    jump(&mut rt, "finale");
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["sttProvider"], "whisper-local:private-instance");
    assert_eq!(saved.draft["sttModel"], "my-choice.ggml");
    // After the save there are no dirty fields to protect. The persisted pair
    // must still win over the ordinary local default when setup is reopened.
    jump(&mut rt, "hearing");
    reopen(&mut rt, "whisper-local");
    assert!(text_present(
        node(&rt.accessibility_json(), "setup-stt-model").unwrap(),
        "my-choice.ggml"
    ));
    jump(&mut rt, "finale");
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "stage-chat");
    let hearing = executor
        .block_on(handle.settings::<HearingSettings>())
        .unwrap();
    assert_eq!(hearing.active_provider, "whisper-local:private-instance");
    assert_eq!(hearing.active_model, "my-choice.ggml");
}

#[test]
fn companion_choices_and_review_keep_user_edits_without_secret_controls() {
    let mut rt = setup();
    jump(&mut rt, "persona");
    assert!(node(&rt.accessibility_json(), "setup-companion-default").is_some());
    assert!(node(&rt.accessibility_json(), "setup-companion-aria").is_some());
    assert!(node(&rt.accessibility_json(), "setup-companion-lupin").is_some());
    press(&mut rt, "setup-companion-aria");
    type_text(&mut rt, "setup-companion-name", "Our Aria");
    jump(&mut rt, "consciousness");
    assert!(text_present(&rt.accessibility_json(), "Provider settings"));
    assert!(!text_present(&rt.accessibility_json(), "API key"));
    jump(&mut rt, "finale");
    let review = rt.accessibility_json();
    assert!(text_present(&review, "Our Aria"));
    assert!(node(&review, "setup-launch").is_some());
    press(&mut rt, "setup-edit-persona");
    wait_for(&mut rt, "setup-companion-name");
    assert!(text_present(&rt.accessibility_json(), "Our Aria"));
}

#[test]
fn local_device_guidance_has_real_import_route_and_no_account_requirement() {
    let mut rt = setup();
    jump(&mut rt, "triage");
    let guidance = rt.accessibility_json();
    assert!(text_present(&guidance, "this device"));
    assert!(text_present(&guidance, "No account"));
    press(&mut rt, "setup-import");
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), "setup-import").is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("import did not leave onboarding");
}

#[test]
fn skip_saves_current_draft_without_completing_or_creating_a_companion() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut rt = setup();
    let handle = rt.state.runtime_handle().unwrap();
    executor
        .block_on(handle.update::<OnboardingSettings>(|settings| {
            settings.draft["futurePreference"] = serde_json::json!("preserved");
        }))
        .unwrap();
    jump(&mut rt, "profile");
    type_text(&mut rt, "setup-user-name", " Ada");
    rt.click("setup-skip");
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), "setup-root").is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(node(&rt.accessibility_json(), "setup-root").is_none());
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert!(saved.skipped);
    assert!(!saved.completed);
    assert!(saved.draft["userName"].as_str().unwrap().contains("Ada"));
    assert_eq!(saved.draft["futurePreference"], "preserved");
    assert!(executor.block_on(handle.cards()).unwrap().is_empty());
}

#[test]
fn failed_launch_retains_review_and_retry_creates_exactly_one_companion() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    database.with_connection(|connection| {
        connection.execute_batch("CREATE TRIGGER reject_setup BEFORE INSERT ON cards BEGIN SELECT RAISE(FAIL, 'private-fixture-detail'); END;")?;
        Ok(())
    }).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { anima_runtime::Runtime::open(paths).unwrap() });
    let handle = runtime.handle();
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    jump(&mut rt, "persona");
    press(&mut rt, "setup-companion-lupin");
    type_text(&mut rt, "setup-companion-name", "Our Lupin");
    jump(&mut rt, "finale");
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "setup-error");
    let failed = rt.accessibility_json();
    assert!(text_present(&failed, "Our Lupin"));
    assert!(!text_present(&failed, "private-fixture-detail"));
    assert!(node(&failed, "setup-launch").is_some());
    assert!(executor.block_on(handle.cards()).unwrap().is_empty());
    assert!(
        !executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap()
            .completed
    );
    database
        .with_connection(|connection| {
            connection.execute_batch("DROP TRIGGER reject_setup")?;
            Ok(())
        })
        .unwrap();
    press(&mut rt, "setup-launch");
    for _ in 0..500 {
        rt.frame(DT);
        if executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap()
            .completed
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), "setup-root").is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap()
            .completed
    );
    let cards = executor.block_on(handle.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].name, "Our Lupin");
    assert!(node(&rt.accessibility_json(), "setup-root").is_none());
}

#[test]
fn disabling_every_module_keeps_the_canonical_always_visible_steps() {
    let mut rt = setup();
    jump(&mut rt, "experience");
    for module in [
        "hearing", "speech", "thinking", "emotions", "vision", "memory",
    ] {
        press(&mut rt, &format!("setup-module-{module}"));
    }
    press(&mut rt, "setup-all-steps");
    let mut keys = Vec::new();
    jump_keys(&rt.accessibility_json(), &mut keys);
    assert_eq!(
        keys,
        [
            "welcome",
            "triage",
            "appearance",
            "experience",
            "profile",
            "vessel",
            "consciousness",
            "persona",
            "finale"
        ]
        .map(|step| format!("setup-jump-{step}"))
    );
}

#[test]
fn quick_start_provider_voice_and_aside_edits_resume_in_the_same_real_form() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut rt = setup();
    let handle = rt.state.runtime_handle().unwrap();
    press(&mut rt, "setup-quick-start");
    wait_for(&mut rt, "setup-llm-provider");
    type_text(&mut rt, "setup-llm-provider", "openai");
    type_text(&mut rt, "setup-llm-model", "gpt-4o-mini");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-companion-name");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-tts-voice");
    replace_text(&mut rt, "setup-tts-voice", "kokoro-female");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-asides");
    press(&mut rt, "setup-asides");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-launch");
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["llmProvider"], "openai");
    assert_eq!(saved.draft["llmModel"], "gpt-4o-mini");
    assert_eq!(saved.draft["ttsVoiceId"], "kokoro-female");
    assert_eq!(saved.draft["subconsciousAsides"], false);
    assert!(!saved.completed);
    assert!(!saved.skipped);
    let runtime = executor.block_on(async {
        let directory = tempfile::tempdir().unwrap();
        let runtime =
            anima_runtime::Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        runtime
            .handle()
            .update::<OnboardingSettings>(move |settings| settings.draft = saved.draft)
            .await
            .unwrap();
        (directory, runtime)
    });
    let (_directory, runtime) = runtime;
    let mut resumed = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut resumed, "setup-launch");
    press(&mut resumed, "setup-edit-provider");
    wait_for(&mut resumed, "setup-llm-model");
    assert!(text_present(&resumed.accessibility_json(), "gpt-4o-mini"));
}

#[test]
fn switching_a_restored_virtual_voice_to_kokoro_uses_the_starter_or_a_new_explicit_voice() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (previous, edit, expected) in [
        ("virtual-audio-studio", "", "af_sarah"),
        (" virtual-audio-studio:* ", "af_nicole", "af_nicole"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let profile = anima_runtime::Runtime::open(paths).unwrap();
        let handle = profile.handle();
        executor
            .block_on(handle.update::<OnboardingSettings>(move |settings| {
                settings.draft["currentStep"] = "speech".into();
                settings.draft["personaCardId"] = "aria".into();
                settings.draft["ttsProvider"] = previous.into();
                settings.draft["ttsVoiceId"] = "private-local-id".into();
                settings.draft["ttsModel"] = "private-model".into();
            }))
            .unwrap();
        let mut rt = test_app_with_runtime("onboarding", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
        wait_for(&mut rt, "setup-tts-voice");
        assert!(text_present(&rt.accessibility_json(), "private-local-id"));
        press(&mut rt, "setup-tts-kokoro");
        rt.frame(DT);
        let tree = rt.accessibility_json();
        assert!(!text_present(&tree, "private-local-id"));
        assert!(!text_present(&tree, "private-model"));
        if !edit.is_empty() {
            replace_text(&mut rt, "setup-tts-voice", edit);
        }
        jump(&mut rt, "finale");
        let saved = executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap();
        assert_eq!(saved.draft["ttsVoiceId"], edit);
        press(&mut rt, "setup-launch");
        wait_for(&mut rt, "stage-chat");
        let speech = executor
            .block_on(handle.settings::<SpeechSettings>())
            .unwrap();
        assert_eq!(speech.active_provider, "kokoro-local");
        assert!(speech.active_model.is_empty());
        assert_eq!(speech.voice, expected);
    }
}

#[test]
fn quick_start_keeps_the_starter_vessel_and_voice_without_browser_model_hints() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    let mut rt = setup();
    let handle = rt.state.runtime_handle().unwrap();
    press(&mut rt, "setup-quick-start");
    wait_for(&mut rt, "setup-llm-provider");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-companion-aria");
    press(&mut rt, "setup-companion-aria");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-tts-model");
    assert!(!text_present(&rt.accessibility_json(), "q4"));
    jump(&mut rt, "hearing");
    replace_text(&mut rt, "setup-stt-model", "/models/whisper.bin");
    press(&mut rt, "setup-stt-openai");
    jump(&mut rt, "thinking");
    press(&mut rt, "setup-pacing-deep");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-launch");
    press(&mut rt, "setup-launch");
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), "setup-root").is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let speech = executor
        .block_on(handle.settings::<SpeechSettings>())
        .unwrap();
    assert_eq!(speech.active_provider, "kokoro-local");
    assert_eq!(speech.active_model, "");
    assert_eq!(speech.voice, "af_sarah");
    let hearing = executor
        .block_on(handle.settings::<HearingSettings>())
        .unwrap();
    assert_eq!(hearing.active_provider, "openai-audio-transcription");
    assert_eq!(hearing.active_model, "");
    let cards = executor.block_on(handle.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    let document: serde_json::Value = serde_json::from_str(&cards[0].document).unwrap();
    let airi = &document["data"]["extensions"]["airi"];
    assert_eq!(airi["active_state"]["displayModelId"], "preset-vrm-1");
    assert_eq!(airi["acting"]["pacing"]["pacingProfile"], "deep_cot");
}

#[test]
fn clearing_about_you_survives_continue_restart_and_launch() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let profile = anima_runtime::Runtime::open(paths.clone()).unwrap();
    let handle = profile.handle();
    executor
        .block_on(handle.update::<UserProfileSettings>(|profile| {
            profile.description = "Old profile".into();
        }))
        .unwrap();
    let mut rt = test_app_with_runtime("onboarding", SIZE, profile)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "setup-next");
    jump(&mut rt, "profile");
    replace_text(&mut rt, "setup-user-bio", "");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-vessel");
    assert_eq!(
        executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap()
            .draft["userDescription"],
        ""
    );
    assert_eq!(
        executor
            .block_on(handle.settings::<UserProfileSettings>())
            .unwrap()
            .description,
        "Old profile"
    );
    quit_and_release(&mut rt, &paths);
    let reopened = Profile::open(paths).unwrap();
    drop(rt);
    let handle = reopened.handle();
    let mut rt = test_app_with_runtime("onboarding", SIZE, reopened)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "setup-step-vessel");
    jump(&mut rt, "finale");
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "stage-chat");
    assert_eq!(
        executor
            .block_on(handle.settings::<UserProfileSettings>())
            .unwrap()
            .description,
        ""
    );
    assert_eq!(executor.block_on(handle.cards()).unwrap().len(), 1);
}

fn quit_and_release(rt: &mut Runtime<State>, paths: &ProfilePaths) {
    let lock = std::fs::File::options()
        .read(true)
        .write(true)
        .open(paths.data.join("anima.lock"))
        .unwrap();
    rt.request_quit(rune::QuitReason::User);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(DT);
        assert!(rt.find("retry-close").is_none(), "profile shutdown failed");
        if rt.state.runtime_handle().is_none() {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {}
                Err(std::fs::TryLockError::Error(error)) => panic!("profile lock: {error}"),
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the preview profile did not close"
        );
        std::thread::yield_now();
    }
}

#[test]
fn vessel_path_is_rejected_before_launch_and_a_catalog_id_can_be_corrected() {
    let mut rt = setup();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let handle = rt.state.runtime_handle().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("example.vrm");
    let file = path.clone();
    executor
        .block_on(
            handle.update::<anima_core::settings::StageModelSettings>(move |models| {
                models.catalog = serde_json::from_value(serde_json::json!([{
                    "id": "custom-avatar", "name": "Avatar", "format": "vrm", "source": "file",
                    "file": file, "url": ""
                }]))
                .unwrap();
            }),
        )
        .unwrap();
    jump(&mut rt, "vessel");
    replace_text(&mut rt, "setup-vessel", path.to_str().unwrap());
    jump(&mut rt, "finale");
    press(&mut rt, "setup-launch");
    wait_for(&mut rt, "setup-error");
    let rejected = rt.accessibility_json();
    let alert = node(&rejected, "setup-error").unwrap();
    assert!(text_present(alert, "Choose a model file"));
    assert!(text_present(alert, "Enter a known catalog ID"));
    assert!(!text_present(alert, "example.vrm"));
    assert!(executor.block_on(handle.cards()).unwrap().is_empty());
    wait_for(&mut rt, "setup-step-vessel");
    let vessel = rt.accessibility_json();
    assert!(text_present(
        node(&vessel, "setup-vessel-import").unwrap(),
        "Import local model"
    ));
    assert!(rt.file_dialog().is_none());
    replace_text(&mut rt, "setup-vessel", " custom-avatar ");
    jump(&mut rt, "finale");
    press(&mut rt, "setup-launch");
    // A known descriptor with a missing asset must reach the local file
    // resolver, not fail as an unknown catalog ID or no selected model.
    wait_for(&mut rt, "stage-model-error");
    assert!(text_present(
        &rt.accessibility_json(),
        "does not exist on this device"
    ));
    let cards = executor.block_on(handle.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    let document: serde_json::Value = serde_json::from_str(&cards[0].document).unwrap();
    let airi = &document["data"]["extensions"]["airi"];
    assert_eq!(airi["active_state"]["displayModelId"], "custom-avatar");
    assert_eq!(airi["modules"]["displayModelId"], "custom-avatar");
    assert!(!cards[0].document.contains("example.vrm"));
}

#[test]
fn raw_legacy_speech_provider_survives_restore_without_borrowing_kokoro_hints() {
    let executor = tokio::runtime::Runtime::new().unwrap();
    for (mut draft, restored_provider, switch_to_kokoro) in [
        (
            serde_json::json!({"speechProvider":"virtual-audio-studio", "ttsVoiceId":"private-local-id"}),
            "virtual-audio-studio",
            true,
        ),
        (
            serde_json::json!({"ttsProvider":"  ", "speechProvider":" openai-audio-speech:work "}),
            "openai-audio-speech:work",
            false,
        ),
        (
            serde_json::json!({"ttsProvider":"piper-local:reader", "speechProvider":"virtual-audio-studio"}),
            "piper-local:reader",
            false,
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        std::fs::create_dir_all(&paths.data).unwrap();
        draft["currentStep"] = "speech".into();
        draft["personaCardId"] = "aria".into();
        // Seed the pre-normalization row, not a typed update with factory keys.
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        SettingsRepo::new(db)
            .set(
                "settings/onboarding",
                &serde_json::json!({"onboarding/v3-draft":draft}),
            )
            .unwrap();
        let profile = anima_runtime::Runtime::open(paths).unwrap();
        let handle = profile.handle();
        let restored = executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap();
        assert_eq!(restored.draft["ttsProvider"], restored_provider);
        assert!(restored.draft.get("ttsModel").is_none());
        let mut rt = test_app_with_runtime("onboarding", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
        wait_for(&mut rt, "setup-tts-voice");
        if switch_to_kokoro {
            assert!(text_present(&rt.accessibility_json(), "private-local-id"));
            press(&mut rt, "setup-tts-kokoro");
        } else {
            assert!(restored.draft.get("ttsVoiceId").is_none());
        }
        jump(&mut rt, "finale");
        press(&mut rt, "setup-launch");
        wait_for(&mut rt, "stage-chat");
        let speech = executor
            .block_on(handle.settings::<SpeechSettings>())
            .unwrap();
        assert!(speech.active_model.is_empty());
        if switch_to_kokoro {
            assert_eq!(speech.active_provider, "kokoro-local");
            assert_eq!(speech.voice, "af_sarah");
        } else {
            assert_eq!(speech.active_provider, restored_provider);
            assert!(speech.voice.is_empty());
        }
    }
}

#[test]
fn resumed_quiet_draft_reconciles_a_pruned_step_without_echoing_credentials() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(database).set("settings/onboarding", &serde_json::json!({
        "onboarding/v3-draft": {
            "experienceArchetype": "quiet", "currentStep": "speech",
            "userName": "Ada", "companionName": "Mira", "llmApiKey": "private-fixture-secret"
        }
    })).unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { anima_runtime::Runtime::open(paths).unwrap() });
    let handle = runtime.handle();
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "setup-archetype-quiet");
    press(&mut rt, "setup-all-steps");
    let steps = rt.accessibility_json();
    assert!(node(&steps, "setup-jump-speech").is_none());
    assert!(node(&steps, "setup-jump-vessel").is_none());
    assert!(!text_present(&steps, "private-fixture-secret"));
    press(&mut rt, "setup-jump-persona");
    wait_for(&mut rt, "setup-companion-name");
    assert!(text_present(&rt.accessibility_json(), "Mira"));
    assert!(executor.block_on(handle.cards()).unwrap().is_empty());
}
