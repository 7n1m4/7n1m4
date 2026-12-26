// SPDX-License-Identifier: MIT
//! Legacy onboarding daemon/channel behaviors against the local runtime API.

use anima_core::settings::{
    ChatProviderSettings, ControlStripSettings, OnboardingSettings, SettingsSection,
};
use anima_runtime::cards::CardError;
use anima_runtime::onboarding::{OnboardingError, OnboardingState};
use anima_runtime::{AppEvent, ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

fn database(paths: &ProfilePaths) -> Database {
    std::fs::create_dir_all(&paths.data).unwrap();
    Database::open(&paths.data.join("airi.sqlite")).unwrap()
}

fn seed(paths: &ProfilePaths, onboarding: Value) {
    SettingsRepo::new(database(paths))
        .set("settings/onboarding", &onboarding)
        .unwrap();
}

fn connection(paths: &ProfilePaths) -> Connection {
    Connection::open(paths.data.join("airi.sqlite")).unwrap()
}

fn section(connection: &Connection, key: &str) -> Option<Value> {
    connection
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get::<_, String>(0)
        })
        .optional()
        .unwrap()
        .map(|text| serde_json::from_str(&text).unwrap())
}

fn card_count(connection: &Connection) -> i64 {
    connection
        .query_row("SELECT count(*) FROM cards", [], |row| row.get(0))
        .unwrap()
}

fn updated_at(connection: &Connection, key: &str) -> i64 {
    connection
        .query_row(
            "SELECT updated_at FROM settings WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .unwrap()
}

async fn close(runtime: Runtime) {
    runtime.shutdown().await.unwrap();
    drop(runtime);
}

#[tokio::test]
async fn starter_commit_persists_draft_flags_and_one_settings_notification() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({
            "onboarding/v3-draft": {
                "userName": "Ada",
                "experienceArchetype": "copilot",
                "modules": {"speech": false, "hearing": true}
            },
            "onboarding/v3-skipped": true,
            "customUnknownKey": "keep-me"
        }),
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let mut events = runtime.handle().subscribe();
    let id = runtime
        .handle()
        .commit_starter("aria", "  Aria  ")
        .await
        .unwrap();
    // Commit also mutates cards, so drain the burst and require exactly one
    // SettingsChanged for the onboarding key; no re-save bumps the stamp.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut onboarding_changes = 0usize;
    while std::time::Instant::now() < deadline {
        let Ok(event) =
            tokio::time::timeout(deadline - std::time::Instant::now(), events.recv()).await
        else {
            break;
        };
        match event.unwrap() {
            AppEvent::Core(anima_core::CoreEvent::SettingsChanged { key })
                if key == OnboardingSettings::KEY =>
            {
                onboarding_changes += 1;
            }
            _ => {}
        }
    }
    assert_eq!(
        onboarding_changes, 1,
        "commit_starter must notify onboarding settings exactly once"
    );
    close(runtime).await;

    let first_connection = connection(&paths);
    assert_eq!(card_count(&first_connection), 1);
    assert_eq!(
        first_connection
            .query_row("SELECT name FROM cards WHERE id = ?1", [&id], |row| row
                .get::<_, String>(
                0
            ))
            .unwrap(),
        "Aria"
    );
    let document: String = first_connection
        .query_row("SELECT document FROM cards WHERE id=?1", [&id], |row| {
            row.get(0)
        })
        .unwrap();
    let document: Value = serde_json::from_str(&document).unwrap();
    assert_eq!(document["spec"], "chara_card_v3");
    assert_eq!(document["data"]["name"], "Aria");
    assert_eq!(document["data"]["nickname"], "Aria");
    assert_eq!(document["data"]["tags"], json!(["starter", "aria"]));
    assert_eq!(
        section(&first_connection, "settings/cards").unwrap()["activeCardId"],
        id
    );
    let stored = section(&first_connection, OnboardingSettings::KEY).unwrap();
    assert_eq!(stored["onboarding/v3-completed"], true);
    assert_eq!(stored["onboarding/v3-skipped"], false);
    assert_eq!(stored["customUnknownKey"], "keep-me");
    let draft = &stored["onboarding/v3-draft"];
    assert_eq!(draft["userName"], "Ada");
    assert_eq!(draft["modules"]["speech"], false);
    assert_eq!(draft["modules"]["hearing"], true);
    let committed_at = updated_at(&first_connection, OnboardingSettings::KEY);

    drop(first_connection);
    let reopened = Runtime::open(paths.clone()).unwrap();
    let mut reopened_events = reopened.handle().subscribe();
    reopened
        .handle()
        .commit_starter("aria", "Aria")
        .await
        .unwrap();
    close(reopened).await;
    let reopened_connection = connection(&paths);
    assert_eq!(card_count(&reopened_connection), 1);
    assert_eq!(
        updated_at(&reopened_connection, OnboardingSettings::KEY),
        committed_at
    );
    assert!(reopened_events.try_recv().is_err());
}

#[tokio::test]
async fn invalid_card_identity_is_rejected_but_a_blank_starter_alias_is_optional() {
    // Caller-supplied documents enter only through the library. An optional
    // setup alias must never become permission to insert an unnamed card.
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    for name in ["Aria", "X"] {
        let document = json!({"spec":"chara_card_v3", "data":{"name":name}});
        assert!(matches!(
            handle.create_card("   ", document.to_string()).await,
            Err(CardError::MissingName)
        ));
    }
    assert!(matches!(
        handle.create_card("Aria", String::new()).await,
        Err(CardError::MissingDocument)
    ));
    assert!(handle.cards().await.unwrap().is_empty());
    assert!(handle
        .saved_settings::<OnboardingSettings>()
        .await
        .unwrap()
        .is_none());
    let flags = handle.settings::<OnboardingSettings>().await.unwrap();
    assert!(!flags.completed && !flags.skipped);
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    close(runtime).await;
    {
        let db = connection(&paths);
        assert_eq!(card_count(&db), 0);
        assert!(section(&db, OnboardingSettings::KEY).is_none());
        assert!(section(&db, "settings/cards").is_none());
        // Reject even a trusted, resolved starter identity at storage. The
        // wizard must still retain both flags and avoid a dangling selection.
        db.execute_batch("CREATE TRIGGER reject_identity BEFORE INSERT ON cards WHEN NEW.name = 'ReLU' BEGIN SELECT RAISE(IGNORE); END").unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert!(matches!(
        handle.commit_starter("default", "   ").await,
        Err(OnboardingError::Store)
    ));
    assert_eq!(
        handle.onboarding_state().await.unwrap(),
        OnboardingState::Required
    );
    close(runtime).await;
    {
        let db = connection(&paths);
        assert_eq!(card_count(&db), 0);
        assert!(section(&db, OnboardingSettings::KEY).is_none());
        assert!(section(&db, "settings/cards").is_none());
        db.execute_batch("DROP TRIGGER reject_identity").unwrap();
    }
    let retry = Runtime::open(paths.clone()).unwrap();
    let id = retry
        .handle()
        .commit_starter("default", "   ")
        .await
        .unwrap();
    let record = retry.handle().card(&id).await.unwrap().unwrap();
    assert_eq!(record.name, "ReLU");
    let doc: Value = serde_json::from_str(&record.document).unwrap();
    assert_eq!(doc["spec"], "chara_card_v3");
    assert_eq!(doc["data"]["name"], "ReLU");
    assert_eq!(doc["data"]["nickname"], "ReLU");
    close(retry).await;
    let db = connection(&paths);
    assert_eq!(card_count(&db), 1);
    assert_eq!(section(&db, "settings/cards").unwrap()["activeCardId"], id);
    let flags = section(&db, OnboardingSettings::KEY).unwrap();
    assert_eq!(flags["onboarding/v3-completed"], true);
    assert_eq!(flags["onboarding/v3-skipped"], false);
}

#[tokio::test]
async fn named_relu_rejects_a_failed_completion_without_an_independent_fallback() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"onboarding/v3-draft":{"personaCardId":"relu", "companionName":"Aria"}}),
    );
    let before = {
        let db = connection(&paths);
        db.execute_batch("CREATE TRIGGER reject_completion BEFORE INSERT ON settings WHEN NEW.key='settings/onboarding' BEGIN SELECT RAISE(ABORT, 'private fixture'); END").unwrap();
        section(&db, OnboardingSettings::KEY)
    };
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    assert!(matches!(
        handle.commit_starter("relu", "Aria").await,
        Err(OnboardingError::Store)
    ));
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    assert!(handle.cards().await.unwrap().is_empty());
    assert_eq!(
        handle.onboarding_state().await.unwrap(),
        OnboardingState::Required
    );
    close(runtime).await;
    {
        let db = connection(&paths);
        assert_eq!(section(&db, OnboardingSettings::KEY), before);
        assert!(section(&db, "settings/cards").is_none());
        assert!(section(&db, "settings/chat-provider").is_none());
        db.execute_batch("DROP TRIGGER reject_completion").unwrap();
    }
    let retry = Runtime::open(paths.clone()).unwrap();
    let id = retry.handle().commit_starter("relu", "Aria").await.unwrap();
    assert_eq!(
        retry.handle().commit_starter("relu", "Aria").await.unwrap(),
        id
    );
    close(retry).await;
    let db = connection(&paths);
    let (name, document): (String, String) = db
        .query_row(
            "SELECT name, document FROM cards WHERE id=?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let document: Value = serde_json::from_str(&document).unwrap();
    assert_eq!(name, "Aria");
    assert_eq!(document["data"]["name"], "Aria");
    assert_eq!(document["data"]["nickname"], "Aria");
    assert_eq!(document["data"]["tags"], json!(["starter", "default"]));
    assert_eq!(card_count(&db), 1);
    assert_eq!(section(&db, "settings/cards").unwrap()["activeCardId"], id);
    assert_eq!(
        section(&db, OnboardingSettings::KEY).unwrap()["onboarding/v3-completed"],
        true
    );
}

#[tokio::test]
async fn blank_starter_name_falls_back_to_starter_name() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime
        .handle()
        .commit_starter("default", "   ")
        .await
        .unwrap();
    close(runtime).await;
    let connection = connection(&paths);
    let name: String = connection
        .query_row("SELECT name FROM cards WHERE id = ?1", [&id], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(name, "ReLU");
}

#[tokio::test]
async fn absent_starter_identifier_commits_only_the_trusted_catalog_default() {
    // The runtime takes a trusted starter id, never a caller-supplied document.
    // An unknown or absent starter still commits the trusted default only.
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    assert_eq!(
        runtime.handle().onboarding_state().await.unwrap(),
        OnboardingState::Required
    );
    let id = runtime.handle().commit_starter("", "").await.unwrap();
    let trusted = runtime.handle().card_document(&id).await.unwrap().unwrap();
    assert_eq!(trusted.name(), "ReLU");
    assert_eq!(trusted.data.tags, ["starter", "default"]);
    close(runtime).await;
    let opened = connection(&paths);
    assert_eq!(card_count(&opened), 1);
    let stored = section(&opened, OnboardingSettings::KEY).unwrap();
    assert_eq!(stored["onboarding/v3-skipped"], false);
    assert_eq!(stored["onboarding/v3-completed"], true);
    assert!(
        section(&opened, "settings/cards").unwrap()["activeCardId"].as_str() == Some(id.as_str())
    );
    drop(opened);

    let reopened = Runtime::open(paths.clone()).unwrap();
    assert_eq!(
        reopened.handle().onboarding_state().await.unwrap(),
        OnboardingState::Completed
    );
    close(reopened).await;
    assert_eq!(card_count(&connection(&paths)), 1);
}

#[tokio::test]
async fn starter_commit_state_preserves_siblings_and_flags_across_runtime_edits() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({
            "onboarding/v3-draft": {
                "userName": "Richy",
                "experienceArchetype": "casual",
                "llmApiKey": "synthetic-legacy-key",
                "modules": {"speech": false}
            },
            "onboarding/v3-completed": false
        }),
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let saved = handle
        .saved_settings::<OnboardingSettings>()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.draft["userName"], "Richy");
    assert_eq!(saved.draft["experienceArchetype"], "casual");
    assert!(!saved.completed);
    assert!(saved.draft.get("llmApiKey").is_none());

    let id = handle.commit_starter("aria", "").await.unwrap();
    let completed = handle
        .saved_settings::<OnboardingSettings>()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(completed.draft["userName"], "Richy");
    assert_eq!(completed.draft["experienceArchetype"], "casual");
    assert_eq!(completed.draft["modules"]["speech"], false);
    assert!(completed.completed);
    assert!(!completed.skipped);
    let committed = section(&connection(&paths), OnboardingSettings::KEY).unwrap();
    assert_eq!(committed["onboarding/v3-completed"], true);
    assert_eq!(committed["onboarding/v3-skipped"], false);
    assert!(committed["onboarding/v3-draft"].get("llmApiKey").is_none());

    handle
        .update::<OnboardingSettings>(|settings| {
            settings.draft["experienceArchetype"] = json!("copilot");
            settings.skipped = true;
        })
        .await
        .unwrap();
    handle
        .update::<OnboardingSettings>(|settings| {
            settings.draft["userName"] = json!("Ada");
            settings.draft["llmApiKey"] = json!("synthetic-edited-key");
        })
        .await
        .unwrap();
    close(runtime).await;

    let connection = connection(&paths);
    let stored = section(&connection, OnboardingSettings::KEY).unwrap();
    assert_eq!(stored["onboarding/v3-completed"], true);
    assert_eq!(stored["onboarding/v3-skipped"], true);
    let draft = &stored["onboarding/v3-draft"];
    assert_eq!(draft["experienceArchetype"], "copilot");
    assert_eq!(draft["userName"], "Ada");
    assert_eq!(draft["modules"]["speech"], false);
    assert!(draft.get("llmApiKey").is_none());
    assert_eq!(
        section(&connection, "settings/cards").unwrap()["activeCardId"],
        id
    );
}

#[tokio::test]
async fn starter_commit_creates_card_and_flags_atomically_for_local_ui() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({
            "onboarding/v3-draft": {
                "userName": "Ada",
                "modules": {"speech": false}
            },
            "onboarding/v3-skipped": true
        }),
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let id = handle.commit_starter("aria", "").await.unwrap();
    let onboarding = handle
        .saved_settings::<OnboardingSettings>()
        .await
        .unwrap()
        .unwrap();
    assert!(onboarding.completed);
    assert!(!onboarding.skipped);
    assert_eq!(onboarding.draft["userName"], "Ada");
    assert_eq!(onboarding.draft["modules"]["speech"], false);
    assert_eq!(
        handle.onboarding_state().await.unwrap(),
        OnboardingState::Completed
    );
    let chat = handle.settings::<ChatProviderSettings>().await.unwrap();
    let connection = connection(&paths);
    let airi: String = connection
        .query_row("SELECT document FROM cards WHERE id = ?1", [&id], |row| {
            row.get(0)
        })
        .unwrap();
    let document: Value = serde_json::from_str(&airi).unwrap();
    assert_eq!(document["data"]["name"], "Dr. Aria");
    assert_eq!(
        document["data"]["extensions"]["airi"]["generation"]["provider"],
        chat.active_provider
    );
    close(runtime).await;
}

#[tokio::test]
async fn onboarding_actions_require_explicit_settings_write_never_call_authority() {
    // No allowActions gate exists: every onboarding mutation is an explicit local
    // typed call; reading settings never commits or creates a card.
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_eq!(
        handle.onboarding_state().await.unwrap(),
        OnboardingState::Required
    );
    let onboarding = handle.settings::<OnboardingSettings>().await.unwrap();
    assert!(!onboarding.completed && !onboarding.skipped);
    close(runtime).await;
    assert_eq!(card_count(&connection(&paths)), 0);
    assert!(section(&connection(&paths), OnboardingSettings::KEY).is_none());
}

#[tokio::test]
async fn settings_changed_events_identify_changed_sections() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    handle
        .update::<OnboardingSettings>(|onboarding| onboarding.skipped = true)
        .await
        .unwrap();
    let event = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    match event {
        AppEvent::Core(anima_core::CoreEvent::SettingsChanged { key }) => {
            assert_eq!(key, OnboardingSettings::KEY)
        }
        other => panic!("expected SettingsChanged for onboarding, got {other:?}"),
    }
    handle
        .update::<ControlStripSettings>(|strip| strip.chat_open = !strip.chat_open)
        .await
        .unwrap();
    let event = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    match event {
        AppEvent::Core(anima_core::CoreEvent::SettingsChanged { key }) => {
            assert_eq!(key, ControlStripSettings::KEY)
        }
        other => panic!("expected SettingsChanged for control-strip, got {other:?}"),
    }
    close(runtime).await;
}
