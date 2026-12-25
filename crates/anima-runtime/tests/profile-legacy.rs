// SPDX-License-Identifier: MIT
//! User-profile section behavior carried over from the Flutter value helpers.

use anima_core::settings::{SettingsSection, UserProfileSettings};
use anima_core::CoreEvent;
use anima_runtime::settings::SettingsError;
use anima_runtime::{AppEvent, ProfilePaths, Runtime};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::time::Duration;
use tempfile::TempDir;

const DEFAULT_NAME: &str = "Richy";
const DEFAULT_DESCRIPTION: &str = "A hands-on, down-to-earth creator who loves building things from scratch. Prefers honest, direct conversation and cozy downtime after a long day of work.";

fn profile() -> (TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

async fn open(paths: &ProfilePaths) -> Runtime {
    let paths = paths.clone();
    tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap()
}

fn seed(paths: &ProfilePaths, key: &str, value: &str, timestamp: i64) {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, ?3)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![key, value, timestamp],
        )
        .unwrap();
}

fn raw(paths: &ProfilePaths, key: &str) -> Option<String> {
    rusqlite::Connection::open(paths.data.join("airi.sqlite"))
        .unwrap()
        .query_row("select value from settings where key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()
        .unwrap()
}

fn stored(paths: &ProfilePaths, key: &str) -> Value {
    serde_json::from_str(&raw(paths, key).expect("persisted section")).unwrap()
}

async fn next_setting(receiver: &mut tokio::sync::broadcast::Receiver<AppEvent>) -> String {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let AppEvent::Core(CoreEvent::SettingsChanged { key }) =
                receiver.recv().await.unwrap()
            {
                return key;
            }
        }
    })
    .await
    .expect("committed setting invalidates observers")
}

#[tokio::test]
async fn user_profile_defaults_match_the_persisted_daemon_shape() {
    let default = UserProfileSettings::default();
    assert_eq!(UserProfileSettings::KEY, "settings/user-profile");
    assert_eq!(default.name, DEFAULT_NAME);
    assert_eq!(default.description, DEFAULT_DESCRIPTION);
    assert_eq!(default.prompt, "");
    assert_eq!(default.voice_profile_id, "");

    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    assert_eq!(
        handle.settings::<UserProfileSettings>().await.unwrap(),
        default
    );
    assert!(handle
        .saved_settings::<UserProfileSettings>()
        .await
        .unwrap()
        .is_none());
    assert!(raw(&paths, UserProfileSettings::KEY).is_none());

    let saved = handle.update::<UserProfileSettings>(|_| {}).await.unwrap();
    assert_eq!(saved, default);
    let mut keys: Vec<String> = stored(&paths, UserProfileSettings::KEY)
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        ["description", "name", "prompt", "voiceProfileId"],
        "the persisted section keeps only the four daemon keys"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn user_profile_absent_fields_take_defaults_and_valid_strings_round_trip() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    seed(&paths, UserProfileSettings::KEY, r#"{"name":"Ada"}"#, 0);
    let profile = handle.settings::<UserProfileSettings>().await.unwrap();
    assert_eq!(profile.name, "Ada");
    assert_eq!(profile.description, DEFAULT_DESCRIPTION);
    assert_eq!(profile.prompt, "");
    assert_eq!(profile.voice_profile_id, "");

    let full = handle
        .update::<UserProfileSettings>(|profile| {
            profile.name = "Ada".into();
            profile.description = "desc".into();
            profile.prompt = "system: be helpful".into();
            profile.voice_profile_id = "prof-1".into();
        })
        .await
        .unwrap();
    assert_eq!(full.name, "Ada");
    assert_eq!(full.description, "desc");
    assert_eq!(full.prompt, "system: be helpful");
    assert_eq!(full.voice_profile_id, "prof-1");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn user_profile_edit_changes_only_name_preserves_siblings_and_unknown_keys_once() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    seed(
        &paths,
        UserProfileSettings::KEY,
        &json!({
            "name": "Ada",
            "description": "Systems programmer",
            "prompt": "Be concise.",
            "voiceProfileId": "voice-42",
            "futureKey": "keep-me",
        })
        .to_string(),
        0,
    );
    let mut events = handle.subscribe();
    let saved = handle
        .update::<UserProfileSettings>(|profile| profile.name = "Grace".into())
        .await
        .unwrap();
    assert_eq!(saved.name, "Grace");
    assert_eq!(saved.description, "Systems programmer");
    assert_eq!(saved.prompt, "Be concise.");
    assert_eq!(saved.voice_profile_id, "voice-42");
    assert_eq!(next_setting(&mut events).await, UserProfileSettings::KEY);
    let written = stored(&paths, UserProfileSettings::KEY);
    assert_eq!(written["name"], "Grace");
    assert_eq!(written["description"], "Systems programmer");
    assert_eq!(written["prompt"], "Be concise.");
    assert_eq!(written["voiceProfileId"], "voice-42");
    assert_eq!(written["futureKey"], "keep-me");
    runtime.shutdown().await.unwrap();
    let reopened = open(&paths).await;
    assert_eq!(
        reopened
            .handle()
            .settings::<UserProfileSettings>()
            .await
            .unwrap()
            .name,
        "Grace"
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn user_profile_malformed_persisted_values_fail_closed_without_echoing_values() {
    let poison = "tenant:voice-42";
    for (key, bad) in [
        ("description", json!({"nested": true})),
        ("name", json!(42)),
        ("prompt", json!(true)),
        ("voiceProfileId", json!("tenant:voice-42")),
        ("voiceProfileId", json!(["a", "b"])),
        ("name", Value::Null),
    ] {
        let (_directory, paths) = profile();
        let runtime = open(&paths).await;
        let handle = runtime.handle();
        let mut document = json!({
            "name": "Ada",
            "description": "Systems programmer",
            "prompt": "Be concise.",
            "voiceProfileId": "voice-42",
            "futureKey": "keep-me",
        });
        document[key] = bad.clone();
        let original = document.to_string();
        seed(&paths, UserProfileSettings::KEY, &original, 0);
        let read_error = handle.settings::<UserProfileSettings>().await.unwrap_err();
        assert!(matches!(read_error, SettingsError::Storage), "{key}: {bad}");
        let saved_error = handle
            .saved_settings::<UserProfileSettings>()
            .await
            .unwrap_err();
        assert!(
            matches!(saved_error, SettingsError::Storage),
            "{key}: {bad}"
        );
        let update_error = handle
            .update::<UserProfileSettings>(|profile| profile.name = "Edited".into())
            .await
            .unwrap_err();
        assert!(
            matches!(update_error, SettingsError::Storage),
            "{key}: {bad}"
        );
        for error in [&read_error, &saved_error, &update_error] {
            let text = format!("{error:?}: {error}");
            assert!(!text.contains(poison));
            assert!(!text.contains("42"));
        }
        assert_eq!(
            raw(&paths, UserProfileSettings::KEY).as_deref(),
            Some(original.as_str())
        );
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn user_profile_present_empty_and_whitespace_strings_survive_updates() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let saved = handle
        .update::<UserProfileSettings>(|profile| {
            profile.name = " ".into();
            profile.description = String::new();
            profile.prompt = " \n ".into();
            profile.voice_profile_id = String::new();
        })
        .await
        .unwrap();
    assert_eq!(saved.name, " ");
    assert_eq!(saved.description, "");
    assert_eq!(saved.prompt, " \n ");
    assert_eq!(saved.voice_profile_id, "");
    let written = stored(&paths, UserProfileSettings::KEY);
    assert_eq!(written["name"], " ");
    assert_eq!(written["description"], "");
    assert_eq!(written["prompt"], " \n ");
    assert_eq!(written["voiceProfileId"], "");

    let padded = handle
        .update::<UserProfileSettings>(|profile| profile.name = " Ada ".into())
        .await
        .unwrap();
    assert_eq!(padded.name, " Ada ");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn user_profile_voice_profile_id_is_stored_as_an_opaque_string() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    for id in ["Az09._-", "v-1_x.y", "voice-99", ""] {
        let saved = handle
            .update::<UserProfileSettings>(|profile| profile.voice_profile_id = id.into())
            .await
            .unwrap();
        assert_eq!(saved.voice_profile_id, id);
        assert_eq!(
            stored(&paths, UserProfileSettings::KEY)["voiceProfileId"],
            id
        );
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn user_profile_empty_profile_normalizes_to_defaults_and_preserves_present_values() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    seed(&paths, UserProfileSettings::KEY, "{}", 0);
    let defaults = handle.settings::<UserProfileSettings>().await.unwrap();
    assert_eq!(defaults, UserProfileSettings::default());
    assert_eq!(
        serde_json::to_value(&defaults).unwrap(),
        json!({
            "name": DEFAULT_NAME,
            "description": DEFAULT_DESCRIPTION,
            "prompt": "",
            "voiceProfileId": "",
        })
    );

    seed(
        &paths,
        UserProfileSettings::KEY,
        &json!({
            "name": "Ada",
            "future": 7,
        })
        .to_string(),
        0,
    );
    let profile = handle.settings::<UserProfileSettings>().await.unwrap();
    assert_eq!(profile.name, "Ada");
    assert_eq!(profile.description, DEFAULT_DESCRIPTION);
    assert_eq!(profile.prompt, "");
    assert_eq!(profile.voice_profile_id, "");

    let saved = handle
        .update::<UserProfileSettings>(|profile| profile.prompt = "Be concise.".into())
        .await
        .unwrap();
    assert_eq!(saved.name, "Ada");
    let written = stored(&paths, UserProfileSettings::KEY);
    assert_eq!(written["name"], "Ada");
    assert_eq!(written["future"], 7);
    assert_eq!(written["description"], DEFAULT_DESCRIPTION);
    assert_eq!(written["prompt"], "Be concise.");
    assert_eq!(written["voiceProfileId"], "");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn user_profiles_from_distinct_roots_do_not_share_persisted_state() {
    let (_first_dir, first_paths) = profile();
    let (_second_dir, second_paths) = profile();
    assert_ne!(first_paths.data, second_paths.data);
    let first = open(&first_paths).await;
    let second = open(&second_paths).await;
    seed(
        &first_paths,
        UserProfileSettings::KEY,
        &json!({
            "name": "Ada",
            "futureKey": "first-only",
        })
        .to_string(),
        0,
    );
    seed(
        &second_paths,
        UserProfileSettings::KEY,
        &json!({
            "name": "Grace",
            "futureKey": "second-only",
        })
        .to_string(),
        0,
    );

    let first_saved = first
        .handle()
        .update::<UserProfileSettings>(|profile| profile.name = "Ada Edited".into())
        .await
        .unwrap();
    let second_saved = second
        .handle()
        .update::<UserProfileSettings>(|profile| profile.name = "Grace Edited".into())
        .await
        .unwrap();
    assert_eq!(first_saved.name, "Ada Edited");
    assert_eq!(second_saved.name, "Grace Edited");
    assert_eq!(
        second
            .handle()
            .settings::<UserProfileSettings>()
            .await
            .unwrap()
            .name,
        "Grace Edited"
    );
    assert_eq!(
        first
            .handle()
            .settings::<UserProfileSettings>()
            .await
            .unwrap()
            .name,
        "Ada Edited"
    );
    let first_written = stored(&first_paths, UserProfileSettings::KEY);
    let second_written = stored(&second_paths, UserProfileSettings::KEY);
    assert_eq!(first_written["futureKey"], "first-only");
    assert_eq!(second_written["futureKey"], "second-only");
    assert!(!first_written.to_string().contains("second-only"));
    assert!(!second_written.to_string().contains("first-only"));
    first.shutdown().await.unwrap();
    second.shutdown().await.unwrap();
    let first_reopened = open(&first_paths).await;
    let second_reopened = open(&second_paths).await;
    assert_eq!(
        first_reopened
            .handle()
            .settings::<UserProfileSettings>()
            .await
            .unwrap()
            .name,
        "Ada Edited"
    );
    assert_eq!(
        second_reopened
            .handle()
            .settings::<UserProfileSettings>()
            .await
            .unwrap()
            .name,
        "Grace Edited"
    );
    first_reopened.shutdown().await.unwrap();
    second_reopened.shutdown().await.unwrap();
}
