// SPDX-License-Identifier: MIT
//! Legacy onboarding starter-commit, preference and card-export behavior.
#![cfg(feature = "ui-test")]

use anima_app::{Screen, State, test_app_with_runtime};
use anima_core::cards::{CharacterCard, parse_card_json};
use anima_core::settings::{CardsSettings, GeneralSettings, OnboardingSettings, ThemeSettings};
use anima_runtime::cards::CardError;
use anima_runtime::onboarding::OnboardingError;
use anima_runtime::transfer::TransferError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{CardRepo, Database, SettingsRepo};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    (directory, paths)
}

fn seed(paths: &ProfilePaths, draft: Value) {
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(database)
        .set(
            "settings/onboarding",
            &json!({"onboarding/v3-draft": draft}),
        )
        .unwrap();
}

fn seed_section(paths: &ProfilePaths, key: &str, value: Value) {
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    SettingsRepo::new(database).set(key, &value).unwrap();
}

fn register_provider(paths: &ProfilePaths, id: &str) {
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    database
        .with_connection(|connection| {
            connection.execute(
                "INSERT INTO providers (id, kind, config, enabled, updated_at, instance_id, label, is_primary) VALUES (?1, 'open-ai-compatible', '{}', 1, 1, '', '', 0)",
                params![id],
            )?;
            Ok(())
        })
        .unwrap();
}

fn section(paths: &ProfilePaths, key: &str) -> Option<Value> {
    let connection = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .unwrap()
        .map(|text| serde_json::from_str(&text).unwrap())
}

fn card_count(paths: &ProfilePaths) -> i64 {
    let connection = Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .query_row("SELECT count(*) FROM cards", [], |row| row.get(0))
        .unwrap()
}

fn stored_card(paths: &ProfilePaths, id: &str) -> (CharacterCard, Value) {
    let connection = Connection::open(paths.data.join("airi.sqlite")).unwrap();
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

fn airi(document: &Value) -> &Value {
    &document["data"]["extensions"]["airi"]
}

#[tokio::test]
async fn whitespace_companion_name_falls_back_to_starter_name() {
    for (starter, name) in [("aria", "Dr. Aria"), ("lupin", "Lupin")] {
        let (_directory, paths) = profile();
        let runtime = Runtime::open(paths.clone()).unwrap();
        let id = runtime
            .handle()
            .commit_starter(starter, " \t ")
            .await
            .unwrap();
        let listing = runtime.handle().card(&id).await.unwrap().unwrap();
        assert_eq!(listing.id, id);
        assert_eq!(listing.name, name);
        runtime.shutdown().await.unwrap();
        assert!(!id.is_empty());
        assert_eq!(
            section(&paths, "settings/cards").unwrap()["activeCardId"],
            id
        );
        let (card, document) = stored_card(&paths, &id);
        assert_eq!(card.name(), name);
        assert_eq!(card.nickname(), Some(name));
        assert_eq!(document["data"]["name"], name);
        assert_eq!(document["data"]["nickname"], name);
    }
}

#[tokio::test]
async fn unknown_persona_with_blank_name_uses_head_starter() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime
        .handle()
        .commit_starter("no-such-starter", " ")
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    let (card, document) = stored_card(&paths, &id);
    assert_eq!(card.name(), "ReLU");
    assert_eq!(document["data"]["tags"], json!(["starter", "default"]));
}

#[tokio::test]
async fn explicit_companion_name_is_trimmed() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime
        .handle()
        .commit_starter("aria", "  Aria-chan  ")
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    let (card, document) = stored_card(&paths, &id);
    assert_eq!(card.name(), "Aria-chan");
    assert_eq!(document["data"]["name"], "Aria-chan");
}

#[tokio::test]
async fn blank_or_missing_companion_name_uses_default_starter_name() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime
        .handle()
        .commit_starter("default", "")
        .await
        .unwrap();
    let listing = runtime.handle().card(&id).await.unwrap().unwrap();
    assert_eq!(listing.id, id);
    assert_eq!(listing.name, "ReLU");
    runtime.shutdown().await.unwrap();
    assert!(!id.is_empty());
    assert_eq!(
        section(&paths, "settings/cards").unwrap()["activeCardId"],
        id
    );
    let (card, _) = stored_card(&paths, &id);
    assert_eq!(card.name(), "ReLU");
    assert_eq!(card.nickname(), Some("ReLU"));

    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime.handle().commit_starter("relu", "").await.unwrap();
    runtime.shutdown().await.unwrap();
    let (card, document) = stored_card(&paths, &id);
    assert_eq!(card.name(), "ReLU");
    assert_eq!(document["data"]["tags"], json!(["starter", "default"]));
}

#[tokio::test]
async fn non_string_companion_name_falls_back_to_starter_name() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"personaCardId": "aria", "companionName": 123}),
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let settings = handle.settings::<OnboardingSettings>().await.unwrap();
    let name = settings.draft["companionName"].as_str();
    assert_eq!(name, None);
    let id = handle
        .commit_starter(
            settings.draft["personaCardId"].as_str().unwrap(),
            name.unwrap_or_default(),
        )
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    let (card, _) = stored_card(&paths, &id);
    assert_eq!(card.name(), "Dr. Aria");
}

#[tokio::test]
async fn draft_persona_card_id_edge_cases_resolve_to_head_starter() {
    for draft in [
        json!({}),
        json!({"personaCardId":42}),
        json!({"personaCardId":""}),
        json!({"personaCardId":null}),
    ] {
        let (_directory, paths) = profile();
        seed(&paths, draft);
        let runtime = Runtime::open(paths.clone()).unwrap();
        let settings = runtime
            .handle()
            .settings::<OnboardingSettings>()
            .await
            .unwrap();
        assert_eq!(settings.draft["personaCardId"], "relu");
        let id = runtime
            .handle()
            .commit_starter(settings.draft["personaCardId"].as_str().unwrap(), "")
            .await
            .unwrap();
        runtime.shutdown().await.unwrap();
        let (card, document) = stored_card(&paths, &id);
        assert_eq!(card.name(), "ReLU");
        assert_eq!(document["data"]["tags"], json!(["starter", "default"]));
    }
}

#[tokio::test]
async fn starter_documents_carry_matching_vessel_tags_and_spec() {
    for (starter, name, vessel) in [
        ("aria", "Dr. Aria", "preset-vrm-1"),
        ("lupin", "Lupin", "preset-vrm-2"),
    ] {
        let (_directory, paths) = profile();
        let runtime = Runtime::open(paths.clone()).unwrap();
        let id = runtime.handle().commit_starter(starter, "").await.unwrap();
        runtime.shutdown().await.unwrap();
        let (card, document) = stored_card(&paths, &id);
        assert_eq!(card.name(), name);
        assert_eq!(document["spec"], "chara_card_v3");
        assert_eq!(document["spec_version"], "3.0");
        assert_eq!(document["data"]["tags"], json!(["starter", starter]));
        assert_eq!(airi(&document)["modules"]["displayModelId"], vessel);
        assert_eq!(airi(&document)["active_state"]["displayModelId"], vessel);
    }
}

#[tokio::test]
async fn build_document_provider_model_defaults_and_overrides() {
    // No chosen provider or model: the local first-run default is openai/default.
    {
        let (_directory, paths) = profile();
        seed(&paths, json!({"personaCardId": "aria"}));
        let runtime = Runtime::open(paths.clone()).unwrap();
        let id = runtime.handle().commit_starter("aria", "").await.unwrap();
        runtime.shutdown().await.unwrap();
        let (_, document) = stored_card(&paths, &id);
        let generation = &airi(&document)["generation"];
        let expected = if cfg!(target_os = "ios") {
            "apple-core-ai"
        } else {
            "openai"
        };
        assert_eq!(generation["provider"], expected);
        assert_eq!(generation["model"], "default");
        assert_eq!(generation["enabled"], true);
    }
    // Explicit provider and model reach generation and consciousness.
    {
        let (_directory, paths) = profile();
        seed(
            &paths,
            json!({
                "personaCardId": "lupin",
                "llmProvider": "openai-compatible:work",
                "llmModel": "org/reasoner"
            }),
        );
        let runtime = Runtime::open(paths.clone()).unwrap();
        let id = runtime.handle().commit_starter("lupin", "").await.unwrap();
        runtime.shutdown().await.unwrap();
        let (_, document) = stored_card(&paths, &id);
        let airi = airi(&document);
        assert_eq!(airi["generation"]["provider"], "openai-compatible:work");
        assert_eq!(airi["generation"]["model"], "org/reasoner");
        assert_eq!(
            airi["modules"]["consciousness"]["provider"],
            "openai-compatible:work"
        );
        assert_eq!(airi["modules"]["consciousness"]["model"], "org/reasoner");
    }
    // Empty strings are kept verbatim; only absent values fall back.
    {
        let (_directory, paths) = profile();
        seed(
            &paths,
            json!({"personaCardId": "default", "llmProvider": "", "llmModel": ""}),
        );
        let runtime = Runtime::open(paths.clone()).unwrap();
        let id = runtime
            .handle()
            .commit_starter("default", "")
            .await
            .unwrap();
        runtime.shutdown().await.unwrap();
        let (_, document) = stored_card(&paths, &id);
        assert_eq!(airi(&document)["generation"]["provider"], "");
        assert_eq!(airi(&document)["generation"]["model"], "");
    }
    // Non-string provider and model values fall back instead of leaking types.
    {
        let (_directory, paths) = profile();
        seed(
            &paths,
            json!({"personaCardId": "default", "llmProvider": 7, "llmModel": true}),
        );
        let runtime = Runtime::open(paths.clone()).unwrap();
        let id = runtime
            .handle()
            .commit_starter("default", "")
            .await
            .unwrap();
        runtime.shutdown().await.unwrap();
        let (_, document) = stored_card(&paths, &id);
        let expected = if cfg!(target_os = "ios") {
            "apple-core-ai"
        } else {
            "openai"
        };
        assert_eq!(airi(&document)["generation"]["provider"], expected);
        assert_eq!(airi(&document)["generation"]["model"], "default");
    }
}

#[tokio::test]
async fn commit_returns_generated_card_identity_and_resolved_name() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime.handle().commit_starter("aria", "").await.unwrap();
    assert!(!id.is_empty());
    let stored = runtime.handle().card(&id).await.unwrap().unwrap();
    assert_eq!(stored.id, id);
    assert_eq!(stored.name, "Dr. Aria");
    runtime.shutdown().await.unwrap();
    assert_eq!(card_count(&paths), 1);
    let (card, _) = stored_card(&paths, &id);
    assert_eq!(card.name(), "Dr. Aria");
    assert_eq!(card.nickname(), Some("Dr. Aria"));
    assert_eq!(
        section(&paths, "settings/cards").unwrap()["activeCardId"],
        id
    );
}

#[tokio::test]
async fn replay_uses_the_canonical_saved_identity_not_the_stale_request_name() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"personaCardId":"aria", "companionName":"Aria-chan"}),
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let id = handle.commit_starter("aria", "Aria-chan").await.unwrap();
    let mut document: Value =
        serde_json::from_str(&handle.export_card(&id).await.unwrap()).unwrap();
    assert_eq!(document["data"]["name"], "Aria-chan");
    let renamed = "Aria-chan (edited)";
    document["data"]["name"] = json!(renamed);
    document["data"]["nickname"] = json!(renamed);
    handle
        .update_card(&id, Some(renamed), document.to_string())
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();

    let reopened = Runtime::open(paths).unwrap();
    let handle = reopened.handle();
    let replayed = handle.commit_starter("aria", "Aria-chan").await.unwrap();
    let selected = handle.settings::<CardsSettings>().await.unwrap();
    let actual = handle.card(&replayed).await.unwrap().unwrap();
    assert_eq!(replayed, id);
    assert_eq!(selected.active_card_id, id);
    assert_eq!(actual.id, id);
    assert_eq!(actual.name, renamed);
    assert_eq!(actual.document, document.to_string());
    assert_eq!(handle.cards().await.unwrap().len(), 1);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn repeated_commit_returns_the_same_card_without_rewriting() {
    let (_directory, paths) = profile();
    seed(&paths, json!({"personaCardId": "aria"}));
    let runtime = Runtime::open(paths.clone()).unwrap();
    let first = runtime.handle().commit_starter("aria", "").await.unwrap();
    let original = runtime.handle().card(&first).await.unwrap().unwrap();
    let second = runtime.handle().commit_starter("aria", "").await.unwrap();
    let replayed = runtime.handle().card(&second).await.unwrap().unwrap();
    assert_eq!(original.name, "Dr. Aria");
    assert_eq!(original.name, replayed.name);
    assert_eq!(original.document, replayed.document);
    let draft = runtime
        .handle()
        .settings::<OnboardingSettings>()
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    assert_eq!(first, second);
    assert_eq!(card_count(&paths), 1);
    assert_eq!(draft.draft["personaCardId"], "aria");
    assert!(draft.draft.get("companionName").is_none());
}

#[tokio::test]
async fn failed_commit_is_recoverable_and_retry_creates_one_companion() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"personaCardId": "lupin", "companionName": " "}),
    );
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    database
        .with_connection(|connection| {
            connection.execute_batch(
                "CREATE TRIGGER reject_setup BEFORE INSERT ON cards BEGIN SELECT RAISE(ABORT, 'fixture card failure'); END",
            )?;
            Ok(())
        })
        .unwrap();
    drop(database);
    let before = section(&paths, "settings/onboarding");
    let runtime = Runtime::open(paths.clone()).unwrap();
    let mut events = runtime.handle().subscribe();
    let error = runtime
        .handle()
        .commit_starter("lupin", " ")
        .await
        .unwrap_err();
    assert!(matches!(error, OnboardingError::Store));
    assert_eq!(
        error.to_string(),
        "Could not save your setup. Please try again."
    );
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    runtime.shutdown().await.unwrap();
    assert_eq!(card_count(&paths), 0);
    assert_eq!(section(&paths, "settings/onboarding"), before);
    assert!(section(&paths, "settings/cards").is_none());
    {
        let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        database
            .with_connection(|connection| {
                connection.execute_batch("DROP TRIGGER reject_setup")?;
                Ok(())
            })
            .unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime.handle().commit_starter("lupin", " ").await.unwrap();
    runtime.shutdown().await.unwrap();
    assert_eq!(card_count(&paths), 1);
    assert_eq!(stored_card(&paths, &id).0.name(), "Lupin");
}

#[tokio::test]
async fn preference_patches_trim_aliases_and_omit_invalid_choices() {
    let (_directory, paths) = profile();
    seed_section(
        &paths,
        "settings/theme",
        json!({"dark": false, "futureTheme": 7}),
    );
    seed_section(&paths, "settings/general", json!({"language": "en"}));
    seed(
        &paths,
        json!({
            "themeMode": 42,
            "language": false,
            "ttsProvider": " ",
            "speechProvider": " pocket-tts-local ",
            "ttsModel": " q4 ",
            "ttsVoiceId": " aria ",
            "sttProvider": " ",
            "hearingProvider": " whisper-local:work ",
            "sttModel": " tiny ",
        }),
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime
        .handle()
        .commit_starter("default", "")
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    let speech = section(&paths, "settings/speech").unwrap();
    assert_eq!(speech["activeProvider"], "pocket-tts-local");
    assert_eq!(speech["activeModel"], "q4");
    assert_eq!(speech["voice"], "aria");
    let hearing = section(&paths, "settings/hearing").unwrap();
    assert_eq!(hearing["activeProvider"], "whisper-local:work");
    assert_eq!(hearing["activeModel"], "tiny");
    let theme = section(&paths, "settings/theme").unwrap();
    assert_eq!(theme["dark"], false);
    assert_eq!(theme["futureTheme"], 7);
    assert_eq!(
        section(&paths, "settings/general").unwrap()["language"],
        "en"
    );
}

#[tokio::test]
async fn unknown_pacing_uses_balanced_profile_and_registered_provider() {
    let (_directory, paths) = profile();
    register_provider(&paths, "kilo");
    seed(
        &paths,
        json!({"pacingPreset": "unknown", "experienceArchetype": "quiet"}),
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime
        .handle()
        .commit_starter("default", "")
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    let (_, document) = stored_card(&paths, &id);
    let airi = airi(&document);
    let expected = if cfg!(target_os = "ios") {
        "apple-core-ai"
    } else {
        "kilo"
    };
    assert_eq!(airi["generation"]["provider"], expected);
    assert_eq!(
        airi["acting"],
        json!({"pacing": {"enabled": false, "pacingProfile": "balanced", "dynamicAsidesEnabled": false}})
    );
}

#[tokio::test]
async fn selected_preferences_are_applied_with_the_atomic_commit() {
    let (_directory, paths) = profile();
    register_provider(&paths, "kilo");
    seed(
        &paths,
        json!({
            "themeMode": "dark",
            "language": "ja",
            "pacingPreset": "deep",
            "ttsProvider": "pocket-tts-local",
            "ttsModel": "pocket-model",
            "ttsVoiceId": "aria",
            "sttProvider": "whisper-local",
            "sttModel": "whisper-tiny",
        }),
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime
        .handle()
        .commit_starter("default", "")
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    let settings = section(&paths, "settings/onboarding").unwrap();
    assert_eq!(settings["onboarding/v3-completed"], true);
    assert_eq!(section(&paths, "settings/theme").unwrap()["dark"], true);
    assert_eq!(
        section(&paths, "settings/general").unwrap()["language"],
        "ja"
    );
    let speech = section(&paths, "settings/speech").unwrap();
    assert_eq!(speech["activeProvider"], "pocket-tts-local");
    assert_eq!(speech["activeModel"], "pocket-model");
    assert_eq!(speech["voice"], "aria");
    let hearing = section(&paths, "settings/hearing").unwrap();
    assert_eq!(hearing["activeProvider"], "whisper-local");
    assert_eq!(hearing["activeModel"], "whisper-tiny");
    let (_, document) = stored_card(&paths, &id);
    let expected = if cfg!(target_os = "ios") {
        "apple-core-ai"
    } else {
        "kilo"
    };
    assert_eq!(airi(&document)["generation"]["provider"], expected);
    assert_eq!(
        airi(&document)["acting"]["pacing"]["pacingProfile"],
        "deep_cot"
    );
}

#[tokio::test]
async fn system_theme_and_blank_preferences_do_not_overwrite_settings() {
    let (_directory, paths) = profile();
    seed_section(
        &paths,
        "settings/theme",
        json!({"dark": true, "futureTheme": 3}),
    );
    seed_section(&paths, "settings/general", json!({"language": "fr"}));
    seed_section(
        &paths,
        "settings/speech",
        json!({"activeProvider": "saved-speech", "outputVolume": 0.4}),
    );
    seed_section(
        &paths,
        "settings/hearing",
        json!({"activeProvider": "saved-hearing"}),
    );
    let before = [
        section(&paths, "settings/theme").unwrap(),
        section(&paths, "settings/general").unwrap(),
        section(&paths, "settings/speech").unwrap(),
        section(&paths, "settings/hearing").unwrap(),
    ];
    seed(
        &paths,
        json!({
            "themeMode": "system",
            "language": " ",
            "ttsProvider": " ",
            "ttsModel": " ",
            "ttsVoiceId": " ",
            "sttProvider": " ",
            "sttModel": " ",
        }),
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime
        .handle()
        .commit_starter("default", "")
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    let after = [
        section(&paths, "settings/theme").unwrap(),
        section(&paths, "settings/general").unwrap(),
        section(&paths, "settings/speech").unwrap(),
        section(&paths, "settings/hearing").unwrap(),
    ];
    assert_eq!(after, before);
}

#[tokio::test]
async fn failed_atomic_commit_applies_no_preferences_then_retry_completes() {
    let (_directory, paths) = profile();
    seed_section(
        &paths,
        "settings/theme",
        json!({"dark": false, "futureTheme": 5}),
    );
    seed(
        &paths,
        json!({
            "themeMode": "dark",
            "language": "ja",
            "ttsProvider": "kokoro-local",
        }),
    );
    let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
    database
        .with_connection(|connection| {
            connection.execute_batch(
                "CREATE TRIGGER reject_setup BEFORE INSERT ON cards BEGIN SELECT RAISE(ABORT, 'fixture failure'); END",
            )?;
            Ok(())
        })
        .unwrap();
    drop(database);
    let settings_snapshot = || {
        let connection = Connection::open(paths.data.join("airi.sqlite")).unwrap();
        let mut statement = connection
            .prepare("SELECT key, value, updated_at FROM settings ORDER BY key")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<(String, String, i64)>>>()
            .unwrap()
    };
    let runtime = Runtime::open(paths.clone()).unwrap();
    let before = settings_snapshot();
    assert!(matches!(
        runtime.handle().commit_starter("aria", "Aria").await,
        Err(OnboardingError::Store)
    ));
    let state = runtime.handle().onboarding_state().await.unwrap();
    runtime.shutdown().await.unwrap();
    assert_eq!(state, anima_runtime::onboarding::OnboardingState::Required);
    assert_eq!(settings_snapshot(), before);
    assert_eq!(card_count(&paths), 0);
    {
        let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        database
            .with_connection(|connection| {
                connection.execute_batch("DROP TRIGGER reject_setup")?;
                Ok(())
            })
            .unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime
        .handle()
        .commit_starter("aria", "Aria")
        .await
        .unwrap();
    let committed = settings_snapshot();
    assert_eq!(
        runtime
            .handle()
            .commit_starter("aria", "Aria")
            .await
            .unwrap(),
        id
    );
    assert_eq!(
        runtime.handle().onboarding_state().await.unwrap(),
        anima_runtime::onboarding::OnboardingState::Completed
    );
    runtime.shutdown().await.unwrap();
    assert_eq!(settings_snapshot(), committed);
    assert_eq!(card_count(&paths), 1);
    assert_eq!(stored_card(&paths, &id).0.name(), "Aria");
    assert_eq!(
        section(&paths, "settings/cards").unwrap()["activeCardId"],
        id
    );
    let theme = section(&paths, "settings/theme").unwrap();
    assert_eq!(theme["dark"], true);
    assert_eq!(theme["futureTheme"], 5);
    assert_eq!(
        section(&paths, "settings/general").unwrap()["language"],
        "ja"
    );
    let speech = section(&paths, "settings/speech").unwrap();
    assert_eq!(speech["activeProvider"], "kokoro-local");
    assert_eq!(speech["activeModel"], "");
    assert_eq!(speech["voice"], "af_sarah");
    let hearing = section(&paths, "settings/hearing").unwrap();
    assert_eq!(hearing["activeProvider"], "whisper-local");
    assert_eq!(hearing["activeModel"], "");
}

#[test]
fn launch_after_setup_unmount_keeps_the_new_screen_and_commits_once() {
    use rune::{Env, Key, KeyEvent, Runtime as Ui};
    use std::sync::mpsc;

    fn has(node: &rune::rune_json::Value, key: &str) -> bool {
        node.get("key").and_then(|v| v.as_str()) == Some(key)
            || node
                .get("children")
                .and_then(|v| v.as_array())
                .is_some_and(|nodes| nodes.iter().any(|node| has(node, key)))
    }
    fn wait_for(rt: &mut Ui<State>, key: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            rt.frame(1.0 / 60.0);
            if has(&rt.accessibility_json(), key) {
                return;
            }
            assert!(Instant::now() < deadline, "missing {key}");
            std::thread::yield_now();
        }
    }

    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"currentStep":"finale", "themeMode":"dark", "personaCardId":"relu", "companionName":"Momo"}),
    );
    seed_section(&paths, "settings/theme", json!({"dark":false}));
    let executor = tokio::runtime::Runtime::new().unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let size = (960., 800.);
    let mut ui = test_app_with_runtime("onboarding", size, runtime)
        .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
    wait_for(&mut ui, "setup-launch");

    // Hold the actual profile write gate until the new screen has presented
    // its initial empty list. Reads remain available throughout the delay.
    let (entered, pending) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let writer = handle.clone();
    let held = executor.spawn(async move {
        writer
            .update::<GeneralSettings>(move |_| {
                entered.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(10)).unwrap();
            })
            .await
    });
    pending.recv_timeout(Duration::from_secs(5)).unwrap();
    ui.update(|_, tx| tx.scroll_into_view("setup-launch"));
    ui.frame(1.0 / 60.0);
    ui.click("setup-launch");
    wait_for(&mut ui, "setup-saving");
    ui.update(|s, _| s.navigate(Screen::Cards));
    wait_for(&mut ui, "library-empty");
    assert!(!has(&ui.accessibility_json(), "setup-root"));
    assert!(
        !executor
            .block_on(handle.settings::<ThemeSettings>())
            .unwrap()
            .dark
    );
    let mut events = handle.subscribe();
    release.send(()).unwrap();
    executor.block_on(held).unwrap().unwrap();
    executor.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !matches!(
                events.recv().await.unwrap(),
                anima_runtime::AppEvent::CardsChanged
            ) {}
        })
        .await
        .expect("accepted launch never committed");
    });
    let cards = executor.block_on(handle.cards()).unwrap();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].name, "Momo");
    assert!(
        executor
            .block_on(handle.settings::<ThemeSettings>())
            .unwrap()
            .dark
    );
    assert!(
        executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap()
            .completed
    );
    // Only the post-commit snapshot can replace the empty list. The late
    // finish must neither redirect it nor leave the wizard on the Back stack.
    wait_for(&mut ui, &format!("card-{}", cards[0].id));
    assert_eq!(ui.state.screen, Screen::Cards);
    ui.key(KeyEvent::from(Key::BrowserBack));
    wait_for(&mut ui, "stage-chat");
    assert_eq!(ui.state.screen, Screen::Stage);
    assert!(!has(&ui.accessibility_json(), "setup-root"));
}

#[tokio::test]
async fn card_export_writes_exact_json_and_refuses_invalid_destinations() {
    let document = "{\n  \"name\": \"雪 café\", \"unknown\": {\"nested\": [true, null, 42]}\n}\n";
    let (_directory, paths) = profile();
    {
        let database = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        CardRepo::new(database)
            .insert("card-1", document, "雪 café")
            .unwrap();
    }
    let destination_dir = tempfile::tempdir().unwrap();
    let destination = destination_dir.path().join("card-1.json");
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_eq!(handle.export_card("card-1").await.unwrap(), document);
    assert_eq!(
        handle
            .save_card("card-1", destination.clone())
            .await
            .unwrap(),
        document.len()
    );
    assert_eq!(std::fs::read(&destination).unwrap(), document.as_bytes());
    assert!(matches!(
        handle.export_card("missing").await,
        Err(CardError::NotFound)
    ));
    let missing = destination_dir.path().join("missing.json");
    assert!(handle.save_card("missing", missing.clone()).await.is_err());
    assert!(!missing.exists());
    assert!(matches!(
        handle
            .save_card("card-1", destination_dir.path().to_path_buf())
            .await,
        Err(TransferError::Save)
    ));
    let protected = paths.data.join("protected.json");
    assert!(matches!(
        handle.save_card("card-1", protected.clone()).await,
        Err(TransferError::Save)
    ));
    assert!(!protected.exists());
    runtime.shutdown().await.unwrap();
}
