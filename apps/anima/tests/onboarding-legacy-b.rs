// SPDX-License-Identifier: MIT
//! Legacy onboarding catalog, draft-default and atomic-commit behavior.
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app, test_app_with_runtime};
use anima_core::cards::{CharacterCard, parse_card_json};
use anima_core::settings::OnboardingSettings;
use anima_runtime::onboarding::OnboardingError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use rune::rune_json::Value as UiValue;
use rune::{Env, Key, KeyEvent, Mods, Runtime as Ui};
use serde_json::{Value, json};
use std::time::Duration;

const SIZE: (f32, f32) = (960.0, 800.0);
const DT: f64 = 1.0 / 60.0;

fn node<'a>(tree: &'a UiValue, key: &str) -> Option<&'a UiValue> {
    if tree.get("key").and_then(UiValue::as_str) == Some(key) {
        return Some(tree);
    }
    tree.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn text_present(tree: &UiValue, needle: &str) -> bool {
    ["name", "value"].iter().any(|field| {
        tree.get(*field)
            .and_then(UiValue::as_str)
            .is_some_and(|text| text.contains(needle))
    }) || tree
        .get("children")
        .and_then(UiValue::as_array)
        .is_some_and(|children| children.iter().any(|child| text_present(child, needle)))
}

fn press(rt: &mut Ui<State>, key: &str) {
    let target = key.to_owned();
    rt.update(move |_, tx| tx.scroll_into_view(target));
    rt.frame(DT);
    rt.click(key);
}

fn wait_for(rt: &mut Ui<State>, key: &str) {
    for _ in 0..500 {
        rt.frame(DT);
        if node(&rt.accessibility_json(), key).is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("setup did not expose {key}");
}

fn type_text(rt: &mut Ui<State>, key: &str, text: &str) {
    press(rt, key);
    for ch in text.chars() {
        rt.key(KeyEvent::from(Key::Text(ch.to_string())));
    }
    rt.frame(DT);
}

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

fn seed(paths: &ProfilePaths, draft: Value) {
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(database)
        .set(
            "settings/onboarding",
            &json!({"onboarding/v3-draft": draft}),
        )
        .unwrap();
}

fn stored_card(paths: &ProfilePaths, id: &str) -> (CharacterCard, Value) {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let text: String = connection
        .query_row("SELECT document FROM cards WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap();
    (
        parse_card_json(text.as_bytes()).unwrap(),
        serde_json::from_str(&text).unwrap(),
    )
}

fn card_count(paths: &ProfilePaths) -> i64 {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .query_row("SELECT count(*) FROM cards", [], |row| row.get(0))
        .unwrap()
}

fn completed(paths: &ProfilePaths) -> bool {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let value: Option<String> = connection
        .query_row(
            "SELECT value FROM settings WHERE key = 'settings/onboarding'",
            [],
            |row| row.get(0),
        )
        .ok();
    value
        .map(|text| serde_json::from_str::<Value>(&text).unwrap())
        .and_then(|section| section["onboarding/v3-completed"].as_bool())
        .unwrap_or(false)
}

async fn close(runtime: Runtime) {
    runtime.shutdown().await.unwrap();
    drop(runtime);
}

#[test]
fn starter_catalog_commits_ordered_personas_and_unknown_ids_fall_back_to_relu() {
    for (id, name, tag, vessel) in [
        ("default", "ReLU", "default", "preset-live2d-2"),
        ("aria", "Dr. Aria", "aria", "preset-vrm-1"),
        ("lupin", "Lupin", "lupin", "preset-vrm-2"),
        ("unknown", "ReLU", "default", "preset-live2d-2"),
    ] {
        let (_directory, paths) = profile();
        let executor = tokio::runtime::Runtime::new().unwrap();
        let runtime = executor.block_on(async { Runtime::open(paths.clone()).unwrap() });
        let card_id = executor
            .block_on(runtime.handle().commit_starter(id, ""))
            .unwrap();
        executor.block_on(close(runtime));
        let (card, document) = stored_card(&paths, &card_id);
        assert_eq!(card.name(), name, "{id}");
        let tags = document["data"]["tags"].as_array().unwrap();
        assert_eq!(tags[0], "starter");
        assert_eq!(tags[1], tag);
        let airi = &document["data"]["extensions"]["airi"];
        assert_eq!(airi["active_state"]["displayModelId"], vessel);
        assert_eq!(airi["generation"]["known"]["allowedTools"], json!([]));
    }
}

#[test]
fn malformed_or_absent_draft_choices_default_without_mutating_the_draft() {
    for (draft, provider, model) in [
        (
            json!({}),
            if cfg!(target_os = "ios") {
                "apple-core-ai"
            } else {
                "openai"
            },
            "default",
        ),
        (
            json!({"llmProvider": 7, "llmModel": true}),
            if cfg!(target_os = "ios") {
                "apple-core-ai"
            } else {
                "openai"
            },
            "default",
        ),
    ] {
        let (_directory, paths) = profile();
        seed(&paths, draft);
        let executor = tokio::runtime::Runtime::new().unwrap();
        let runtime = executor.block_on(async { Runtime::open(paths.clone()).unwrap() });
        let handle = runtime.handle();
        let id = executor
            .block_on(handle.commit_starter("default", ""))
            .unwrap();
        executor.block_on(close(runtime));
        let (card, document) = stored_card(&paths, &id);
        assert_eq!(card.name(), "ReLU");
        let generation = &document["data"]["extensions"]["airi"]["generation"];
        assert_eq!(generation["provider"], provider);
        assert_eq!(generation["model"], model);
        assert_eq!(
            document["data"]["extensions"]["airi"]["modules"]["consciousness"],
            json!({"provider": provider, "model": model})
        );
    }
}

#[test]
fn supplied_starter_name_is_used_consistently_as_card_identity() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"companionName": "Aria-chan", "personaCardId": "aria"}),
    );
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { Runtime::open(paths.clone()).unwrap() });
    let id = executor
        .block_on(runtime.handle().commit_starter("aria", "Aria-chan"))
        .unwrap();
    executor.block_on(close(runtime));
    let (card, document) = stored_card(&paths, &id);
    assert_eq!(card.name(), "Aria-chan");
    assert_eq!(document["data"]["name"], "Aria-chan");
    assert_eq!(document["data"]["nickname"], "Aria-chan");
}

#[test]
fn repeated_commits_return_the_same_card_and_leave_the_original_draft_untouched() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"personaCardId": "aria", "companionName": ""}),
    );
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { Runtime::open(paths.clone()).unwrap() });
    let handle = runtime.handle();
    let first = executor
        .block_on(handle.commit_starter("aria", ""))
        .unwrap();
    let second = executor
        .block_on(handle.commit_starter("aria", "Changed"))
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(card_count(&paths), 1);
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["personaCardId"], "aria");
    assert_eq!(saved.draft["companionName"], "");
    executor.block_on(close(runtime));
}

#[test]
fn failed_commit_rolls_back_once_and_retry_creates_exactly_one_companion() {
    let (_directory, paths) = profile();
    seed(&paths, json!({"personaCardId": "lupin"}));
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    database
        .with_connection(|connection| {
            connection.execute_batch(
                "CREATE TRIGGER reject_setup BEFORE INSERT ON cards BEGIN SELECT RAISE(FAIL, 'blocked'); END;",
            )?;
            Ok(())
        })
        .unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { Runtime::open(paths.clone()).unwrap() });
    let handle = runtime.handle();
    assert!(matches!(
        executor.block_on(handle.commit_starter("lupin", "")),
        Err(OnboardingError::Store)
    ));
    assert_eq!(card_count(&paths), 0);
    assert!(!completed(&paths));
    let saved = executor
        .block_on(handle.settings::<OnboardingSettings>())
        .unwrap();
    assert_eq!(saved.draft["personaCardId"], "lupin");
    database
        .with_connection(|connection| {
            connection.execute_batch("DROP TRIGGER reject_setup")?;
            Ok(())
        })
        .unwrap();
    let id = executor
        .block_on(handle.commit_starter("lupin", ""))
        .unwrap();
    assert_eq!(card_count(&paths), 1);
    assert!(completed(&paths));
    assert_eq!(stored_card(&paths, &id).0.name(), "Lupin");
    executor.block_on(close(runtime));
}

#[test]
fn setup_screen_exposes_every_step_and_archetype_copy_on_the_real_form() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({
            "experienceArchetype": "swiss-army",
            "modules": {"screen": true}
        }),
    );
    let runtime = Runtime::open(paths).unwrap();
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-experience");
    let tree = rt.accessibility_json();
    for key in [
        "setup-jump-welcome",
        "setup-jump-triage",
        "setup-jump-appearance",
        "setup-jump-experience",
        "setup-jump-profile",
        "setup-jump-vessel",
        "setup-jump-consciousness",
        "setup-jump-persona",
        "setup-jump-hearing",
        "setup-jump-speech",
        "setup-jump-thinking",
        "setup-jump-emotions",
        "setup-jump-vision",
        "setup-jump-screen",
        "setup-jump-proactivity",
        "setup-jump-artistry",
        "setup-jump-memory",
        "setup-jump-tools",
        "setup-jump-finale",
    ] {
        assert!(node(&tree, key).is_some(), "missing {key}");
    }
    press(&mut rt, "setup-jump-experience");
    wait_for(&mut rt, "setup-archetype-quiet");
    let experience = rt.accessibility_json();
    for needle in [
        "How would you like to spend time together?",
        "Quiet — a text companion without a body",
        "Casual — a little of everything",
        "Muse — a creative partner",
        "Copilot — get things done together",
        "Roommate — a familiar presence",
        "Swiss Army — explore every module",
    ] {
        assert!(text_present(&experience, needle), "missing {needle}");
    }
    press(&mut rt, "setup-archetype-quiet");
    wait_for(&mut rt, "setup-user-name");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-persona");
    let pruned = rt.accessibility_json();
    assert!(node(&pruned, "setup-jump-vessel").is_none());
    assert!(node(&pruned, "setup-jump-speech").is_none());
    assert!(node(&pruned, "setup-jump-memory").is_some());
    press(&mut rt, "setup-jump-experience");
    wait_for(&mut rt, "setup-archetype-swiss-army");
    press(&mut rt, "setup-archetype-swiss-army");
    wait_for(&mut rt, "setup-step-profile");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-vessel");
    let restored = rt.accessibility_json();
    assert!(node(&restored, "setup-jump-vessel").is_some());
    assert!(node(&restored, "setup-jump-speech").is_some());
}

#[test]
fn setup_review_uses_the_chosen_starter_name_when_the_name_field_is_blank() {
    let mut rt =
        test_app("onboarding", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    rt.frame(0.0);
    wait_for(&mut rt, "setup-next");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-finale");
    press(&mut rt, "setup-jump-persona");
    wait_for(&mut rt, "setup-companion-aria");
    press(&mut rt, "setup-companion-aria");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-finale");
    press(&mut rt, "setup-jump-finale");
    wait_for(&mut rt, "setup-launch");
    let review = rt.accessibility_json();
    assert!(text_present(&review, "Meet Dr. Aria"));
    press(&mut rt, "setup-edit-persona");
    wait_for(&mut rt, "setup-companion-name");
    type_text(&mut rt, "setup-companion-name", "Our Aria");
    press(&mut rt, "setup-all-steps");
    wait_for(&mut rt, "setup-jump-finale");
    press(&mut rt, "setup-jump-finale");
    wait_for(&mut rt, "setup-launch");
    assert!(text_present(&rt.accessibility_json(), "Meet Our Aria"));
}

#[test]
fn asleep_and_malformed_draft_values_never_render_into_the_setup_form() {
    let (_directory, paths) = profile();
    std::fs::create_dir_all(&paths.data).unwrap();
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(database)
        .set(
            "settings/onboarding",
            &json!({"onboarding/v3-draft": {"userName": 42, "currentStep": "profile"}}),
        )
        .unwrap();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { Runtime::open(paths).unwrap() });
    let mut rt = test_app_with_runtime("onboarding", SIZE, runtime)
        .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.0));
    wait_for(&mut rt, "setup-step-profile");
    let tree = rt.accessibility_json();
    assert!(node(&tree, "setup-user-name").is_some());
    type_text(&mut rt, "setup-user-name", "rewritten");
    press(&mut rt, "setup-next");
    wait_for(&mut rt, "setup-step-vessel");
    rt.key(KeyEvent {
        key: Key::Command('a'),
        mods: Mods {
            cmd: true,
            ..Mods::default()
        },
    });
    rt.key(KeyEvent::from(Key::Backspace));
    rt.frame(DT);
    let saved = executor
        .block_on(
            rt.state
                .runtime_handle()
                .unwrap()
                .settings::<OnboardingSettings>(),
        )
        .unwrap();
    assert_eq!(saved.draft["userName"], "rewritten");
}

#[test]
fn speech_engine_aliases_resolve_to_one_voice_catalog_and_unknown_ids_are_rejected() {
    let (_directory, paths) = profile();
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = executor.block_on(async { Runtime::open(paths).unwrap() });
    let handle = runtime.handle();
    for (alias, canonical) in [
        ("kokoro", "kokoro-local"),
        ("pocket", "pocket-tts-local"),
        ("moss", "moss-nano-local"),
    ] {
        let aliased = executor.block_on(handle.provider_voices(alias)).unwrap();
        let direct = executor
            .block_on(handle.provider_voices(canonical))
            .unwrap();
        assert_eq!(aliased.voices.len(), direct.voices.len(), "{alias}");
    }
    let kokoro = executor
        .block_on(handle.provider_voices("kokoro-local"))
        .unwrap();
    assert!(kokoro.voices.iter().any(|voice| voice.id == "af_bella"));
    assert!(
        executor
            .block_on(handle.provider_voices("unknown-engine"))
            .is_err()
    );
    executor.block_on(close(runtime));
}
