// SPDX-License-Identifier: MIT

use anima_core::settings::{
    AudioDeviceSettings, CaptionsSettings, CardsSettings, ChatProviderSettings, ChatSendMode,
    ChatSettings, ChatSuggestMode, ConsciousnessSettings, ControlStripSettings, GeneralSettings,
    HearingSettings, OnboardingSettings, SettingsSection, SpeechSettings, ThemeSettings,
    UserProfileSettings, VisionSettings,
};
use anima_core::CoreEvent;
#[cfg(target_os = "linux")]
use anima_runtime::login::LoginRegistration;
use anima_runtime::login::{LoginError, LoginState};
use anima_runtime::providers::ProviderEdit;
use anima_runtime::settings::{
    ChatWindowMode, ChatWindowPlacement, ChatWindowSettings, HearingDevicePreset,
    HearingDevicePresets, ModelFavoritesSettings, SettingsError, ThemeRead, VisionTemperature,
    VoiceDesignsSettings, VoiceProfileError,
};
use anima_runtime::voice::{apply_ust, UstOptions};
use anima_runtime::{AppEvent, ProfilePaths, Runtime};
use anima_store::{Database, ProviderKind, ProviderRepo, SettingsRepo, StoredProvider};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

const POISON: &str = "MT-PRIVATE-SETTINGS-POISON-9427";

fn profile() -> (TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

fn seeded_profile(rows: &[(&str, &str, i64)]) -> (TempDir, ProfilePaths) {
    let (directory, paths) = profile();
    drop(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    for &(key, value, stamp) in rows {
        seed(&paths, key, value, stamp);
    }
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
async fn defaults_are_not_saved_until_an_explicit_update() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    let chat = handle.settings::<ChatSettings>().await.unwrap();
    assert_eq!(chat.send_mode, ChatSendMode::Enter);
    assert_eq!(chat.suggest_mode, ChatSuggestMode::DoubleEnter);
    assert_eq!(chat.stream_idle_timeout_ms, 600_000);
    let theme = handle.settings::<ThemeSettings>().await.unwrap();
    assert_eq!(theme.hue, 220.44);
    assert_eq!(theme.chroma_multiplier, 1.0);
    assert!(theme.dark);
    assert!(!theme.hue_dynamic);
    assert!(handle
        .saved_settings::<ChatSettings>()
        .await
        .unwrap()
        .is_none());
    assert!(handle
        .saved_settings::<ThemeSettings>()
        .await
        .unwrap()
        .is_none());
    assert!(raw(&paths, ChatSettings::KEY).is_none());
    assert!(raw(&paths, ThemeSettings::KEY).is_none());

    handle.update::<ThemeSettings>(|_| {}).await.unwrap();
    assert_eq!(
        handle.saved_settings::<ThemeSettings>().await.unwrap(),
        Some(theme.clone())
    );
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = open(&paths).await;
    assert_eq!(
        reopened
            .handle()
            .saved_settings::<ThemeSettings>()
            .await
            .unwrap(),
        Some(theme)
    );
    assert!(reopened
        .handle()
        .saved_settings::<ChatSettings>()
        .await
        .unwrap()
        .is_none());
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn selected_speech_voice_changes_the_spoken_copy_and_survives_reopen() {
    let source = json!({
        "activeProvider":"openai-audio-speech:work", "activeModel":"studio", "voice":"alloy",
        "futureSetting":{"keep":true},
        "voiceProfiles":[
            {"id":"home", "baseProvider":"openai-audio-speech:home", "baseVoice":"alloy"},
            {"id":"narrator", "baseProvider":"openai-audio-speech:work", "baseVoice":"alloy",
             "ust":{"enabled":true,"asterisks":"flatten"}, "options":{"token":POISON}},
            {"id":"guide", "baseProvider":"openai-audio-speech:work", "baseVoice":"nova",
             "ust":{"enabled":true,"asterisks":"mute"}}
        ]
    });
    let (_directory, paths) = seeded_profile(&[("settings/speech", &source.to_string(), 0)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let (speech, profiles) = handle
        .voice_profile_settings()
        .await
        .unwrap()
        .into_current()
        .unwrap()
        .unwrap();
    assert_eq!(speech.voice, "alloy");
    assert_eq!(profiles.unwrap().selected_id.as_deref(), Some("narrator"));
    assert!(!serde_json::to_string(&speech).unwrap().contains(POISON));
    let spoken =
        |s: &SpeechSettings| apply_ust("*softly* Hello", Some(&UstOptions::from_settings(s)));
    assert_eq!(spoken(&speech), "softly Hello");
    assert!(stored(&paths, SpeechSettings::KEY) == source);

    let route = handle.voice_route().unwrap();
    let updated = handle
        .update_speech(
            Some((speech.active_provider, speech.active_model, speech.voice)),
            |speech| speech.voice = "nova".into(),
        )
        .await
        .unwrap();
    assert!(route.output_changed());
    assert_eq!(updated.voice, "nova");
    assert_eq!(
        handle.settings::<SpeechSettings>().await.unwrap().voice,
        "nova"
    );
    runtime.shutdown().await.unwrap();
    let row = stored(&paths, SpeechSettings::KEY);
    assert_eq!(row["voice"], "nova");
    assert_eq!(row["futureSetting"], source["futureSetting"]);
    assert!(row["voiceProfiles"] == source["voiceProfiles"]);
    let reopened = open(&paths).await;
    let handle = reopened.handle();
    let saved = handle
        .saved_settings::<SpeechSettings>()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.voice, "nova");
    assert_eq!(
        handle
            .voice_profiles()
            .await
            .unwrap()
            .selected_id
            .as_deref(),
        Some("guide")
    );
    assert_eq!(spoken(&saved), "Hello");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn settings_prefix_filter_and_structured_replacement_survive_unrelated_deletion() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    handle
        .update::<ThemeSettings>(|theme| theme.dark = false)
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();

    let repo = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    assert!(
        !repo
            .get::<ThemeSettings>("settings/theme")
            .unwrap()
            .unwrap()
            .dark
    );
    assert!(repo.get::<String>("ui.theme").unwrap().is_none());
    assert!(!repo.delete("ui.theme").unwrap());
    for polarity in ["dark", "light"] {
        repo.set("ui.theme", &polarity).unwrap();
        assert_eq!(
            repo.get::<String>("ui.theme").unwrap().as_deref(),
            Some(polarity)
        );
    }
    for voice in [
        json!({"profile":"old","rate":2,"obsolete":true}),
        json!({"profile":"kokoro","rate":1}),
    ] {
        repo.set("voice/kokoro", &voice).unwrap();
        assert_eq!(repo.get::<Value>("voice/kokoro").unwrap(), Some(voice));
    }
    let keys = repo.list_keys(None).unwrap();
    assert!(keys.iter().any(|key| key == "ui.theme"));
    assert!(keys.iter().any(|key| key == "voice/kokoro"));
    assert_eq!(repo.list_keys(Some("voice")).unwrap(), ["voice/kokoro"]);
    assert!(repo.delete("ui.theme").unwrap());
    assert!(repo.get::<String>("ui.theme").unwrap().is_none());
    assert!(!repo.delete("ui.theme").unwrap());
    assert_eq!(repo.list_keys(Some("voice")).unwrap(), ["voice/kokoro"]);
    drop(repo);
    let reopened = open(&paths).await;
    assert!(
        !reopened
            .handle()
            .settings::<ThemeSettings>()
            .await
            .unwrap()
            .dark
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn optional_display_reads_separate_invalid_data_from_storage_failure_without_rewriting() {
    let theme = r#"{"hue":12.5,"chromaMultiplier":"invalid","dark":false,"future":3}"#;
    let (_directory, paths) = seeded_profile(&[
        (ThemeSettings::KEY, theme, 0),
        (GeneralSettings::KEY, r#"{"language":17}"#, 0),
        (
            ControlStripSettings::KEY,
            r#"{"chatOpen":"yes","voiceFavorites":42}"#,
            0,
        ),
    ]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let ThemeRead::Recovered(palette) = handle.theme_for_display().await.unwrap() else {
        panic!("a malformed swatch must not become an editable palette")
    };
    assert_eq!(palette.hue, 12.5);
    assert!(!palette.dark);
    assert_eq!(palette.chroma_multiplier, 1.0);
    assert!(matches!(
        handle.general_for_display().await,
        Err(SettingsError::Invalid)
    ));
    assert!(matches!(
        handle.strip_for_display().await,
        Err(SettingsError::Invalid)
    ));
    assert!(matches!(
        handle
            .update::<ThemeSettings>(|theme| theme.dark = true)
            .await,
        Err(SettingsError::Storage)
    ));
    assert!(matches!(
        handle
            .update::<GeneralSettings>(|s| s.language = "ja".into())
            .await,
        Err(SettingsError::Storage)
    ));
    runtime.shutdown().await.unwrap();
    assert_eq!(raw(&paths, ThemeSettings::KEY).as_deref(), Some(theme));
    assert_eq!(stored(&paths, GeneralSettings::KEY), json!({"language":17}));

    seed(&paths, ThemeSettings::KEY, "[]", 0);
    seed(&paths, GeneralSettings::KEY, "{broken", 0);
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "UPDATE settings SET value = X'FF' WHERE key = ?1",
            [ControlStripSettings::KEY],
        )
        .unwrap();
    drop(connection);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    assert!(matches!(
        handle.theme_for_display().await,
        Err(SettingsError::Invalid)
    ));
    assert!(matches!(
        handle.general_for_display().await,
        Err(SettingsError::Invalid)
    ));
    assert!(matches!(
        handle.strip_for_display().await,
        Err(SettingsError::Storage)
    ));
    runtime.shutdown().await.unwrap();
    assert_eq!(raw(&paths, ThemeSettings::KEY).as_deref(), Some("[]"));
    assert_eq!(
        raw(&paths, GeneralSettings::KEY).as_deref(),
        Some("{broken")
    );
}

#[tokio::test]
async fn partial_saved_values_fill_defaults_without_rewriting_storage() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    seed(&paths, ChatSettings::KEY, r#"{"sendMode":"ctrl-enter"}"#, 0);
    let original = raw(&paths, ChatSettings::KEY);

    let chat = runtime.handle().settings::<ChatSettings>().await.unwrap();
    assert_eq!(chat.send_mode, ChatSendMode::CtrlEnter);
    assert_eq!(chat.suggest_mode, ChatSuggestMode::DoubleEnter);
    assert_eq!(chat.stream_idle_timeout_ms, 600_000);
    assert_eq!(
        runtime
            .handle()
            .saved_settings::<ChatSettings>()
            .await
            .unwrap(),
        Some(chat)
    );
    assert_eq!(raw(&paths, ChatSettings::KEY), original);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn chat_defaults_and_partial_choices_materialize_only_on_save() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let defaults = handle.chat_preferences().await.unwrap();
    assert_eq!(
        serde_json::to_string(&defaults).unwrap(),
        r#"{"sendMode":"enter","suggestMode":"double-enter","streamIdleTimeoutMs":600000}"#
    );
    assert!(raw(&paths, ChatSettings::KEY).is_none());

    for (mut input, send, suggest, timeout) in [
        (json!({}), "enter", "double-enter", 600_000),
        (
            json!({"sendMode":"enter"}),
            "enter",
            "double-enter",
            600_000,
        ),
        (
            json!({"sendMode":"ctrl-enter"}),
            "ctrl-enter",
            "double-enter",
            600_000,
        ),
        (
            json!({"sendMode":"double-enter"}),
            "double-enter",
            "double-enter",
            600_000,
        ),
        (json!({"suggestMode":"enter"}), "enter", "enter", 600_000),
        (
            json!({"suggestMode":"ctrl-enter"}),
            "enter",
            "ctrl-enter",
            600_000,
        ),
        (
            json!({"suggestMode":"double-enter"}),
            "enter",
            "double-enter",
            600_000,
        ),
        (
            json!({"suggestMode":"disabled"}),
            "enter",
            "disabled",
            600_000,
        ),
        (
            json!({"streamIdleTimeoutMs":5000}),
            "enter",
            "double-enter",
            5000,
        ),
        (json!({"unknown":42}), "enter", "double-enter", 600_000),
        (
            json!({"sendMode":"ctrl-enter", "suggestMode":"disabled", "streamIdleTimeoutMs":120000}),
            "ctrl-enter",
            "disabled",
            120_000,
        ),
        (
            json!({"sendMode":"double-enter", "suggestMode":"disabled", "streamIdleTimeoutMs":0}),
            "double-enter",
            "disabled",
            0,
        ),
        (
            json!({"sendMode":"ctrl-enter", "futureKey":"keep-me"}),
            "ctrl-enter",
            "double-enter",
            600_000,
        ),
        (
            json!({"sendMode":"enter", "extraKey":"extraValue", "another":123}),
            "enter",
            "double-enter",
            600_000,
        ),
        (
            json!({"sendMode":"enter", "unknown":42, "extra":"keep"}),
            "enter",
            "double-enter",
            600_000,
        ),
        (
            json!({"futureKey":"keep-me", "nested":{"a":1}}),
            "enter",
            "double-enter",
            600_000,
        ),
        (
            json!({"sendMode":"enter", "suggestMode":"double-enter", "streamIdleTimeoutMs":600000, "futureKey":"keep-me"}),
            "enter",
            "double-enter",
            600_000,
        ),
    ] {
        let original = input.to_string();
        seed(&paths, ChatSettings::KEY, &original, 0);
        let read = handle.chat_preferences().await.unwrap();
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            json!({"sendMode":send, "suggestMode":suggest, "streamIdleTimeoutMs":timeout}),
            "{original}"
        );
        assert_eq!(raw(&paths, ChatSettings::KEY).unwrap(), original);
        let saved = handle
            .save_chat_preferences(read.clone(), read.clone())
            .await
            .unwrap();
        assert_eq!(saved, read);
        input["sendMode"] = send.into();
        input["suggestMode"] = suggest.into();
        input["streamIdleTimeoutMs"] = timeout.into();
        assert_eq!(stored(&paths, ChatSettings::KEY), input);
        assert_eq!(handle.chat_preferences().await.unwrap(), saved);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn chat_timeout_migration_is_exact_read_only_until_save_and_returns_effective_policy() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    for (mut input, expected) in [
        (json!({"streamIdleTimeoutMs":30000}), 600_000),
        (json!({"streamIdleTimeoutMs":30000, "x":1}), 600_000),
        (
            json!({"streamIdleTimeoutMs":30000, "futureKey":"keep-me"}),
            600_000,
        ),
        (json!({"streamIdleTimeoutMs":30001}), 30_001),
        (json!({"streamIdleTimeoutMs":0}), 0),
        (json!({"streamIdleTimeoutMs":600000}), 600_000),
        (json!({"streamIdleTimeoutMs":86400000}), 86_400_000),
        (json!({"streamIdleTimeoutMs":u64::MAX}), u64::MAX),
    ] {
        let original = input.to_string();
        seed(&paths, ChatSettings::KEY, &original, 0);
        let read = handle.chat_preferences().await.unwrap();
        assert_eq!(read.send_mode, ChatSendMode::Enter);
        assert_eq!(read.suggest_mode, ChatSuggestMode::DoubleEnter);
        assert_eq!(read.stream_idle_timeout_ms, expected);
        let raw_read = handle.settings::<ChatSettings>().await.unwrap();
        assert_eq!(
            input["streamIdleTimeoutMs"],
            raw_read.stream_idle_timeout_ms
        );
        assert_eq!(raw(&paths, ChatSettings::KEY).unwrap(), original);
        let saved = handle
            .save_chat_preferences(read.clone(), read)
            .await
            .unwrap();
        assert_eq!(saved.stream_idle_timeout_ms, expected);
        input["sendMode"] = "enter".into();
        input["suggestMode"] = "double-enter".into();
        input["streamIdleTimeoutMs"] = expected.into();
        assert_eq!(stored(&paths, ChatSettings::KEY), input);
    }
    let mut draft = handle.chat_preferences().await.unwrap();
    let base = draft.clone();
    draft.stream_idle_timeout_ms = 30_000;
    let saved = handle.save_chat_preferences(base, draft).await.unwrap();
    assert_eq!(saved.stream_idle_timeout_ms, 600_000);
    assert_eq!(
        stored(&paths, ChatSettings::KEY)["streamIdleTimeoutMs"],
        600_000
    );
    assert_eq!(handle.chat_preferences().await.unwrap(), saved);
    for invalid in [
        r#"{"streamIdleTimeoutMs":-1}"#,
        r#"{"sendMode":42,"streamIdleTimeoutMs":"soon"}"#,
    ] {
        seed(&paths, ChatSettings::KEY, invalid, 0);
        assert!(matches!(
            handle.chat_preferences().await,
            Err(SettingsError::Invalid)
        ));
        assert_eq!(raw(&paths, ChatSettings::KEY).as_deref(), Some(invalid));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_chat_values_block_edits_without_disclosure_coercion_or_repair() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let base = handle.chat_preferences().await.unwrap();
    let draft = ChatSettings {
        send_mode: ChatSendMode::CtrlEnter,
        ..base.clone()
    };
    for broken in [
        "{",
        "null",
        "[]",
        r#"{"sendMode":1}"#,
        r#"{"sendMode":42}"#,
        r#"{"sendMode":null}"#,
        r#"{"sendMode":"disabled"}"#,
        r#"{"sendMode":"shift-enter"}"#,
        r#"{"sendMode":"space-bar"}"#,
        r#"{"sendMode":{"enter":null}}"#,
        r#"{"suggestMode":true}"#,
        r#"{"suggestMode":1}"#,
        r#"{"suggestMode":null}"#,
        r#"{"suggestMode":"never"}"#,
        r#"{"suggestMode":"sometimes"}"#,
        r#"{"suggestMode":{"disabled":null}}"#,
        r#"{"streamIdleTimeoutMs":null}"#,
        r#"{"streamIdleTimeoutMs":-1}"#,
        r#"{"streamIdleTimeoutMs":1.5}"#,
        r#"{"streamIdleTimeoutMs":30000.0}"#,
        r#"{"streamIdleTimeoutMs":600000.0}"#,
        r#"{"streamIdleTimeoutMs":"600000"}"#,
        r#"{"streamIdleTimeoutMs":18446744073709551616}"#,
        r#"{"sendMode":"not-a-mode","streamIdleTimeoutMs":-5}"#,
        r#"{"sendMode":"enter","suggestMode":"disabled","streamIdleTimeoutMs":-5}"#,
        r#"{"sendMode":"bogus","suggestMode":42,"streamIdleTimeoutMs":-5}"#,
        r#"{"sendMode":"shift-enter","futureKey":"keep-me"}"#,
        r#"{"streamIdleTimeoutMs":30000.0,"futureKey":"keep-me"}"#,
        &json!({"sendMode":POISON, "apiKey":POISON}).to_string(),
    ] {
        seed(&paths, ChatSettings::KEY, broken, 0);
        for error in [
            handle.chat_preferences().await.unwrap_err(),
            handle
                .save_chat_preferences(base.clone(), draft.clone())
                .await
                .unwrap_err(),
        ] {
            assert!(matches!(error, SettingsError::Invalid), "{broken}");
            assert!(!format!("{error:?}: {error}").contains(POISON));
        }
        assert_eq!(raw(&paths, ChatSettings::KEY).as_deref(), Some(broken));
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn oversized_chat_extension_is_readable_but_neither_editor_can_round_it() {
    let chat = r#"{"sendMode":"ctrl-enter","streamIdleTimeoutMs":30000,"vendor":{"uid":18446744073709551617}}"#;
    let (_directory, paths) = seeded_profile(&[(ChatSettings::KEY, chat, 1)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    let base = handle.chat_preferences().await.unwrap();
    assert_eq!(base.send_mode, ChatSendMode::CtrlEnter);
    assert_eq!(base.stream_idle_timeout_ms, 600_000);
    let mut draft = base.clone();
    draft.stream_idle_timeout_ms = 0;
    assert!(matches!(
        handle
            .save_chat_preferences(base.clone(), draft.clone())
            .await,
        Err(SettingsError::Invalid)
    ));
    assert!(matches!(
        handle
            .update::<ChatSettings>(|s| s.send_mode = ChatSendMode::Enter)
            .await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(raw(&paths, ChatSettings::KEY).as_deref(), Some(chat));
    handle
        .update::<ThemeSettings>(|s| s.dark = false)
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, ThemeSettings::KEY);

    let corrected = chat.replace("18446744073709551617", "18446744073709551615");
    seed(&paths, ChatSettings::KEY, &corrected, 2);
    handle.save_chat_preferences(base, draft).await.unwrap();
    assert_eq!(next_setting(&mut events).await, ChatSettings::KEY);
    let row = stored(&paths, ChatSettings::KEY);
    assert_eq!(row["vendor"]["uid"], u64::MAX);
    assert_eq!(row["streamIdleTimeoutMs"], 0);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn device_edit_preserves_opaque_ids_and_never_commits_a_rounded_one() {
    let audio = r#"{"selectedInputDevice":"mic-1","vendor":[{"uid":18446744073709551617}]}"#;
    let (_directory, paths) = seeded_profile(&[(AudioDeviceSettings::KEY, audio, 1)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    let read = handle.settings::<AudioDeviceSettings>().await.unwrap();
    assert_eq!(read.selected_input_device, "mic-1");
    let edit = |s: &mut AudioDeviceSettings| s.selected_output_device = "spk-2".into();
    assert!(matches!(
        handle.update(edit).await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(
        raw(&paths, AudioDeviceSettings::KEY).as_deref(),
        Some(audio)
    );
    handle
        .update::<ThemeSettings>(|s| s.dark = false)
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, ThemeSettings::KEY);

    let corrected = audio.replace("18446744073709551617", "42");
    seed(&paths, AudioDeviceSettings::KEY, &corrected, 2);
    handle.update(edit).await.unwrap();
    assert_eq!(next_setting(&mut events).await, AudioDeviceSettings::KEY);
    let row = stored(&paths, AudioDeviceSettings::KEY);
    assert_eq!(row["vendor"][0]["uid"], 42);
    assert_eq!(row["selectedInputDevice"], "mic-1");
    assert_eq!(row["selectedOutputDevice"], "spk-2");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn chat_edits_merge_unrelated_changes_but_reject_a_stale_field_atomically() {
    let original = json!({"streamIdleTimeoutMs":30000, "nested":{"token":POISON}});
    let (_directory, paths) = seeded_profile(&[(ChatSettings::KEY, &original.to_string(), 0)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    let base = handle.chat_preferences().await.unwrap();
    let mut keys = base.clone();
    keys.send_mode = ChatSendMode::CtrlEnter;
    let saved = handle
        .save_chat_preferences(base.clone(), keys)
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, ChatSettings::KEY);
    assert_eq!(saved.stream_idle_timeout_ms, 600_000);
    assert_eq!(
        stored(&paths, ChatSettings::KEY)["streamIdleTimeoutMs"],
        600_000
    );

    let mut timeout = base.clone();
    timeout.stream_idle_timeout_ms = 0;
    let merged = handle
        .save_chat_preferences(base.clone(), timeout)
        .await
        .unwrap();
    assert_eq!(merged.send_mode, ChatSendMode::CtrlEnter);
    assert_eq!(merged.stream_idle_timeout_ms, 0);
    assert!(!serde_json::to_string(&merged).unwrap().contains(POISON));
    let committed = raw(&paths, ChatSettings::KEY).unwrap();
    assert_eq!(
        stored(&paths, ChatSettings::KEY)["nested"],
        original["nested"]
    );

    let mut stale = base.clone();
    stale.suggest_mode = ChatSuggestMode::Disabled;
    stale.stream_idle_timeout_ms = 5000;
    assert!(matches!(
        handle.save_chat_preferences(base, stale).await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(raw(&paths, ChatSettings::KEY).unwrap(), committed);
    runtime.shutdown().await.unwrap();
    let reopened = open(&paths).await;
    assert_eq!(reopened.handle().chat_preferences().await.unwrap(), merged);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn caption_size_alias_migrates_only_on_commit_and_current_spelling_wins() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    for (sizes, expected) in [
        (json!({"font_size": 150}), 150.0),
        (json!({"font_size": 120, "fontSize": 80}), 80.0),
    ] {
        let mut source = sizes;
        source["futureKey"] = json!({"nested": 7});
        source["headTetheredCaptionOffset"] = json!({"x": 5, "y": -8, "futureAnchor": "left"});
        seed(&paths, CaptionsSettings::KEY, &source.to_string(), 0);
        let loaded = handle.settings::<CaptionsSettings>().await.unwrap();
        assert_eq!(loaded.font_size, expected);
        assert_eq!(stored(&paths, CaptionsSettings::KEY), source);
        let saved = handle
            .update::<CaptionsSettings>(|c| c.follow_stage_visibility = false)
            .await
            .unwrap();
        assert_eq!(saved.font_size, expected);
        assert!(!saved.follow_stage_visibility);
        let row = stored(&paths, CaptionsSettings::KEY);
        assert_eq!(row["fontSize"], expected);
        assert!(row.get("font_size").is_none());
        assert_eq!(row["futureKey"], source["futureKey"]);
        assert_eq!(row["headTetheredCaptionOffset"]["futureAnchor"], "left");
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_latest_caption_values_block_partial_writes_but_allow_correction() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    for invalid in [
        json!({"font_size": 999}),
        json!({"fontSize": 49.9}),
        json!({"opacity": -0.1}),
        json!({"opacity": 101}),
        json!({"headTetheredCaptionFollowStrength": 101}),
        json!({"docking": POISON}),
    ] {
        let original = invalid.to_string();
        seed(&paths, CaptionsSettings::KEY, &original, 0);
        let error = handle
            .update::<CaptionsSettings>(|c| c.enabled = false)
            .await
            .unwrap_err();
        assert!(matches!(error, SettingsError::Invalid));
        assert!(!error.to_string().contains(POISON));
        assert_eq!(raw(&paths, CaptionsSettings::KEY), Some(original));
    }
    // Order the rejection check behind a real commit on the same relay.
    handle
        .update::<GeneralSettings>(|g| g.language = "ja".into())
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, GeneralSettings::KEY);
    seed(
        &paths,
        CaptionsSettings::KEY,
        r#"{"font_size":250,"opacity":70}"#,
        0,
    );
    assert_eq!(
        handle
            .settings::<CaptionsSettings>()
            .await
            .unwrap()
            .font_size,
        250.0
    );
    let corrected = handle
        .update::<CaptionsSettings>(|c| c.font_size = 200.0)
        .await
        .unwrap();
    assert_eq!(corrected.opacity, 70.0);
    assert_eq!(corrected.font_size, 200.0);
    assert_eq!(next_setting(&mut events).await, CaptionsSettings::KEY);
    let before = raw(&paths, CaptionsSettings::KEY);
    for bad in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        assert!(matches!(
            handle
                .update::<CaptionsSettings>(move |c| c.head_tethered_caption_offset.x = bad)
                .await,
            Err(SettingsError::Invalid)
        ));
    }
    assert_eq!(raw(&paths, CaptionsSettings::KEY), before);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn caption_edits_preserve_untouched_nested_siblings_and_stored_extensions() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    seed(
        &paths,
        CaptionsSettings::KEY,
        &json!({
            "enabled": false, "fontSize": 150.0, "opacity": 70.0, "docking": "head",
            "headTetheredCaptionOffset": {"x": 12.0, "y": -32.0, "futureAnchor": "left"},
            "legacyFlag": 7
        })
        .to_string(),
        0,
    );

    handle
        .update::<CaptionsSettings>(|captions| captions.opacity = 55.0)
        .await
        .unwrap();
    let captions = handle.settings::<CaptionsSettings>().await.unwrap();
    assert!(!captions.enabled);
    assert_eq!(captions.font_size, 150.0);
    assert_eq!(captions.opacity, 55.0);
    assert_eq!(captions.docking, "head");
    assert_eq!(captions.head_tethered_caption_offset.x, 12.0);
    assert_eq!(captions.head_tethered_caption_offset.y, -32.0);

    handle
        .update::<CaptionsSettings>(|captions| {
            captions.head_tethered_caption_offset.x = 25.0;
        })
        .await
        .unwrap();
    let persisted = stored(&paths, CaptionsSettings::KEY);
    assert_eq!(
        persisted["headTetheredCaptionOffset"],
        json!({
            "x": 25.0, "y": -32.0, "futureAnchor": "left"
        })
    );
    assert_eq!(persisted["legacyFlag"], 7);
    assert_eq!(persisted["opacity"], 55.0);

    handle
        .update::<CaptionsSettings>(|captions| {
            captions.enabled = true;
            captions.font_size = 140.0;
            captions.opacity = 55.0;
            captions.docking = "bottom".into();
        })
        .await
        .unwrap();
    handle
        .update::<CaptionsSettings>(|captions| captions.opacity = 20.0)
        .await
        .unwrap();
    let captions = handle.settings::<CaptionsSettings>().await.unwrap();
    assert!(captions.enabled);
    assert_eq!(captions.font_size, 140.0);
    assert_eq!(captions.opacity, 20.0);
    assert_eq!(captions.docking, "bottom");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn caption_visibility_rolls_back_both_sections_when_either_write_is_denied() {
    let captions = r#"{"enabled":false,"docking":"none","font_size":125,"futureHint":7}"#;
    let strip = r#"{"captionOpen":false,"buttons":[{"id":"caption","enabled":true,"future":42}],"collapsed":true}"#;
    for denied in [CaptionsSettings::KEY, ControlStripSettings::KEY] {
        let stamp = |key| if key == denied { i64::MAX / 2 } else { 0 };
        let (_directory, paths) = seeded_profile(&[
            (
                CaptionsSettings::KEY,
                captions,
                stamp(CaptionsSettings::KEY),
            ),
            (
                ControlStripSettings::KEY,
                strip,
                stamp(ControlStripSettings::KEY),
            ),
        ]);
        let runtime = open(&paths).await;
        let handle = runtime.handle();
        let mut events = handle.subscribe();
        assert!(matches!(
            handle.set_caption_visibility(true).await,
            Err(SettingsError::Storage)
        ));
        handle
            .update::<GeneralSettings>(|s| s.language = "ja".into())
            .await
            .unwrap();
        assert_eq!(next_setting(&mut events).await, GeneralSettings::KEY);
        runtime.shutdown().await.unwrap();
        assert_eq!(
            raw(&paths, CaptionsSettings::KEY).as_deref(),
            Some(captions)
        );
        assert_eq!(
            raw(&paths, ControlStripSettings::KEY).as_deref(),
            Some(strip)
        );
    }

    let (_directory, paths) = seeded_profile(&[
        (CaptionsSettings::KEY, captions, 0),
        (ControlStripSettings::KEY, strip, 0),
    ]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    let shown = handle.set_caption_visibility(true).await.unwrap();
    assert!(shown.enabled);
    assert_eq!(shown.docking, "bottom");
    assert_eq!(shown.font_size, 125.0);
    assert_eq!(next_setting(&mut events).await, CaptionsSettings::KEY);
    assert_eq!(next_setting(&mut events).await, ControlStripSettings::KEY);
    assert!(handle.control_strip_for_edit().await.unwrap().caption_open);
    runtime.shutdown().await.unwrap();
    let mut expected: Value = serde_json::from_str(strip).unwrap();
    expected["captionOpen"] = json!(true);
    assert_eq!(stored(&paths, ControlStripSettings::KEY), expected);
    assert_eq!(stored(&paths, CaptionsSettings::KEY)["futureHint"], 7);
}

#[tokio::test]
async fn deleted_active_card_cannot_commit_any_part_of_a_pending_strip_edit() {
    let sparse = r#"{"buttons":[{"id":"actor","extra":17}],"characterFavoritesGlobal":["a","b","c"],"future":9}"#;
    let (_directory, paths) = seeded_profile(&[(ControlStripSettings::KEY, sparse, 0)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let card = handle
        .create_card(
            "D",
            r#"{"spec":"chara_card_v2","data":{"name":"D"}}"#.into(),
        )
        .await
        .unwrap();
    let mut events = handle.subscribe();
    let id = card.id.clone();
    handle
        .update::<CardsSettings>(move |s| s.active_card_id = id)
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, CardsSettings::KEY);
    let pending = handle.control_strip_for_edit().await.unwrap();
    assert!(pending.buttons[0].enabled);
    assert!(handle.delete_card(&card.id).await.unwrap());
    let edit = handle
        .update_control_strip(Some((card.id, true)), |strip| strip.collapsed = true)
        .await;
    assert!(matches!(edit, Err(SettingsError::Invalid)));
    assert_eq!(
        raw(&paths, ControlStripSettings::KEY).as_deref(),
        Some(sparse)
    );
    handle
        .update::<GeneralSettings>(|s| s.language = "ja".into())
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, GeneralSettings::KEY);
    handle
        .update_control_strip(None, |strip| strip.collapsed = true)
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, ControlStripSettings::KEY);
    runtime.shutdown().await.unwrap();
    let stored_strip = stored(&paths, ControlStripSettings::KEY);
    assert_eq!(stored_strip["collapsed"], true);
    assert_eq!(stored_strip["buttons"], json!([{"id":"actor","extra":17}]));
    assert_eq!(
        stored_strip["characterFavoritesGlobal"],
        json!(["a", "b", "c"])
    );
    assert_eq!(stored_strip["future"], 9);
}

#[tokio::test]
async fn strip_button_extensions_follow_id_across_reorder_without_reviving_removed_buttons() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let buttons = json!([
        {"id":"chat", "label":"Talk", "icon":"chat", "enabled":true, "extra":{"color":"blue"}},
        {"id":"retired", "label":"Old", "icon":"old", "enabled":false, "extra":"removed"},
        {"id":"mic", "label":"Speak", "icon":"mic", "enabled":false, "extra":{"color":"red"}}
    ]);
    seed(
        &paths,
        ControlStripSettings::KEY,
        &json!({"buttons":buttons}).to_string(),
        0,
    );
    let opened = handle
        .update::<ControlStripSettings>(|strip| strip.chat_open = true)
        .await
        .unwrap();
    assert_eq!(
        stored(&paths, ControlStripSettings::KEY)["buttons"],
        buttons
    );
    assert!(serde_json::to_value(&opened.buttons).unwrap()[0]
        .get("extra")
        .is_none());

    handle
        .update::<ControlStripSettings>(|strip| {
            strip.buttons.remove(1);
            strip.buttons.reverse();
            strip.buttons[0].enabled = true;
        })
        .await
        .unwrap();
    let persisted = stored(&paths, ControlStripSettings::KEY);
    let mut mic = buttons[2].clone();
    mic["enabled"] = json!(true);
    assert_eq!(persisted["buttons"], json!([mic, buttons[0]]));
    assert_eq!(persisted["chatOpen"], true);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn sparse_duplicate_buttons_keep_their_own_extensions_during_completion_and_reordering() {
    let sparse = json!({"buttons":[
        {"id":"future","label":"One","vendor":{"slot":1}},
        {"id":"future","label":"Two","vendor":{"slot":2}},
        {"id":"actor","vendor":{"slot":3}}
    ]});
    let (_directory, paths) =
        seeded_profile(&[(ControlStripSettings::KEY, &sparse.to_string(), 0)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    handle
        .update_control_strip(None, |strip| {
            strip.docked_edge = anima_core::settings::ControlStripDockedEdge::Left;
            strip
                .buttons
                .push(anima_core::settings::ControlStripButton {
                    id: "mic".into(),
                    label: "Microphone".into(),
                    enabled: false,
                    icon: String::new(),
                });
        })
        .await
        .unwrap();
    let saved = stored(&paths, ControlStripSettings::KEY);
    assert_eq!(saved["buttons"][0]["vendor"], json!({"slot":1}));
    assert_eq!(saved["buttons"][1]["vendor"], json!({"slot":2}));
    assert!(saved["buttons"][3].get("vendor").is_none());
    handle
        .update_control_strip(None, |strip| {
            strip.buttons.reverse();
            strip.buttons[2].enabled = false;
        })
        .await
        .unwrap();
    let saved = stored(&paths, ControlStripSettings::KEY);
    let rows = &saved["buttons"];
    assert!(rows[0].get("vendor").is_none());
    assert_eq!(rows[1]["id"], "actor");
    assert_eq!(rows[1]["vendor"], json!({"slot":3}));
    assert_eq!(rows[2]["label"], "Two");
    assert_eq!(rows[2]["enabled"], false);
    assert_eq!(rows[2]["vendor"], json!({"slot":2}));
    assert_eq!(rows[3]["label"], "One");
    assert_eq!(rows[3]["vendor"], json!({"slot":1}));
    let result = handle
        .update_control_strip(None, |strip| strip.buttons[2].label = "One".into())
        .await;
    assert!(matches!(result, Err(SettingsError::Invalid)));
    runtime.shutdown().await.unwrap();
    assert_eq!(stored(&paths, ControlStripSettings::KEY), saved);
}

#[tokio::test]
async fn ambiguous_button_removal_cannot_reassign_a_siblings_hidden_metadata() {
    let source = json!({"buttons":[
        {"id":"future","label":"Shared","icon":"", "enabled":true,"vendor":{"slot":1}},
        {"id":"future","label":"Shared","icon":"", "enabled":false,"vendor":{"slot":2}}
    ]});
    let (_directory, paths) =
        seeded_profile(&[(ControlStripSettings::KEY, &source.to_string(), 0)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let result = handle
        .update::<ControlStripSettings>(|strip| {
            strip.buttons.remove(0);
            strip.buttons[0].enabled = true;
            strip.collapsed = true;
        })
        .await;
    assert!(matches!(result, Err(SettingsError::Invalid)));
    runtime.shutdown().await.unwrap();
    assert_eq!(stored(&paths, ControlStripSettings::KEY), source);
}

#[tokio::test]
async fn general_edits_preserve_legacy_choices_and_refuse_to_round_opaque_identifiers() {
    let original = r#"{"language":"fr","autostart":true,"remoteSyncEnabled":true,"websocketSecureEnabled":true,"future":{"id":18446744073709551617}}"#;
    let (_directory, paths) = seeded_profile(&[(GeneralSettings::KEY, original, 1)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    assert_eq!(handle.general_for_display().await.unwrap().language, "fr");
    assert_eq!(handle.login_state().await.unwrap(), LoginState::Unavailable);
    for enabled in [true, false] {
        assert!(matches!(
            handle.set_login_enabled(enabled).await,
            Err(LoginError::Unavailable)
        ));
    }
    let edit = |general: &mut GeneralSettings| general.disable_transitions = false;
    assert!(matches!(
        handle.update(edit).await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(raw(&paths, GeneralSettings::KEY).as_deref(), Some(original));
    handle
        .update::<ThemeSettings>(|theme| theme.dark = false)
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, ThemeSettings::KEY);

    let exact = original.replace("18446744073709551617", "18446744073709551615");
    seed(&paths, GeneralSettings::KEY, &exact, 2);
    handle.update(edit).await.unwrap();
    assert_eq!(next_setting(&mut events).await, GeneralSettings::KEY);
    let row = stored(&paths, GeneralSettings::KEY);
    assert_eq!(row["disableTransitions"], false);
    assert_eq!(row["language"], "fr");
    assert_eq!(row["future"]["id"], u64::MAX);
    for key in ["autostart", "remoteSyncEnabled", "websocketSecureEnabled"] {
        assert_eq!(row[key], true);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn oversized_theme_extension_is_readable_but_rejects_edits_without_writes_or_notifications() {
    let original = r#"{"hue":12.5,"hueDynamic":false,"chromaMultiplier":1.25,"dark":true,"future":{"nested":[{"id":18446744073709551617,"label":"keep"}],"enabled":true},"futureSibling":"untouched"}"#;
    let (_directory, paths) = seeded_profile(&[(ThemeSettings::KEY, original, 1)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let before = handle.settings::<ThemeSettings>().await.unwrap();
    assert_eq!(before.hue, 12.5);
    assert_eq!(before.chroma_multiplier, 1.25);
    assert_eq!(raw(&paths, ThemeSettings::KEY).as_deref(), Some(original));
    let mut events = handle.subscribe();

    let result = handle
        .update::<ThemeSettings>(|theme| theme.dark = false)
        .await;
    assert!(matches!(result, Err(SettingsError::Invalid)));
    assert_eq!(raw(&paths, ThemeSettings::KEY).as_deref(), Some(original));
    assert_eq!(handle.settings::<ThemeSettings>().await.unwrap(), before);

    handle
        .update::<GeneralSettings>(|general| general.language = "ja".into())
        .await
        .unwrap();
    // This later committed write is an ordered notification barrier: a theme
    // invalidation from the rejected edit would arrive before General's.
    assert_eq!(next_setting(&mut events).await, GeneralSettings::KEY);
    assert_eq!(
        handle.settings::<GeneralSettings>().await.unwrap().language,
        "ja"
    );
    assert_eq!(raw(&paths, ThemeSettings::KEY).as_deref(), Some(original));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn theme_edits_preserve_exact_opaque_integers_and_fractional_fields_after_reopen() {
    let original = r#"{"hue":12.5,"hueDynamic":false,"chromaMultiplier":1.25,"dark":true,"future":{"nested":[{"id":18446744073709551615,"label":"keep"}],"enabled":true},"futureSibling":"untouched"}"#;
    let (_directory, paths) = seeded_profile(&[(ThemeSettings::KEY, original, 1)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    assert_eq!(handle.settings::<ThemeSettings>().await.unwrap().hue, 12.5);
    assert_eq!(raw(&paths, ThemeSettings::KEY).as_deref(), Some(original));
    let mut events = handle.subscribe();
    let saved = handle
        .update::<ThemeSettings>(|theme| {
            theme.hue = 17.58;
            theme.chroma_multiplier = 0.75;
            theme.dark = false;
        })
        .await
        .unwrap();
    assert_eq!(saved.hue, 17.58);
    assert_eq!(saved.chroma_multiplier, 0.75);
    assert!(!saved.dark);
    assert!(!saved.hue_dynamic);
    assert_eq!(next_setting(&mut events).await, ThemeSettings::KEY);
    drop(handle);
    runtime.shutdown().await.unwrap();

    let reopened = open(&paths).await;
    assert_eq!(
        reopened.handle().settings::<ThemeSettings>().await.unwrap(),
        saved
    );
    let persisted = stored(&paths, ThemeSettings::KEY);
    assert_eq!(persisted["hue"], 17.58);
    assert_eq!(persisted["chromaMultiplier"], 0.75);
    assert_eq!(persisted["dark"], false);
    assert_eq!(persisted["hueDynamic"], false);
    assert_eq!(
        persisted["future"]["nested"][0]["id"].as_u64(),
        Some(u64::MAX)
    );
    assert_eq!(persisted["future"]["nested"][0]["label"], "keep");
    assert_eq!(persisted["future"]["enabled"], true);
    assert_eq!(persisted["futureSibling"], "untouched");
    reopened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
async fn open_registered(paths: &ProfilePaths, config: &std::path::Path) -> Runtime {
    let paths = paths.clone();
    let config = config.to_owned();
    tokio::task::spawn_blocking(move || {
        let login = LoginRegistration::isolated(paths.data.parent().unwrap(), &config);
        Runtime::open_with_login(paths, login)
    })
    .await
    .unwrap()
    .unwrap()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn login_registration_survives_restart_without_following_general() {
    use std::os::unix::fs::MetadataExt;
    let general = r#"{"language":"fr","autostart":true,"future":{"id":18446744073709551615}}"#;
    let (_root, paths) = seeded_profile(&[(GeneralSettings::KEY, general, 1)]);
    let root = paths.data.parent().unwrap();
    let config = root.join("login-config");
    let entry = config.join("autostart/anima-rune.desktop");
    let runtime = open_registered(&paths, &config).await;
    let handle = runtime.handle();
    assert_eq!(handle.login_state().await.unwrap(), LoginState::Disabled);
    assert_eq!(
        handle.set_login_enabled(false).await.unwrap(),
        LoginState::Disabled
    );
    handle
        .update::<GeneralSettings>(|general| general.language = "ja".into())
        .await
        .unwrap();
    let saved = raw(&paths, GeneralSettings::KEY).unwrap();
    assert_eq!(stored(&paths, GeneralSettings::KEY)["autostart"], true);
    assert!(!config.exists());

    assert_eq!(
        handle.set_login_enabled(true).await.unwrap(),
        LoginState::Enabled
    );
    let file = std::fs::metadata(&entry).unwrap();
    assert_eq!(file.mode() & 0o777, 0o600);
    let content = std::fs::read_to_string(&entry).unwrap();
    let exec = content
        .lines()
        .find(|line| line.starts_with("Exec="))
        .unwrap();
    assert!(exec.contains("\" --profile \""));
    assert!(exec.ends_with(&format!(
        "/{}\"",
        root.file_name().unwrap().to_str().unwrap()
    )));
    assert_eq!(
        handle.set_login_enabled(true).await.unwrap(),
        LoginState::Enabled
    );
    assert_eq!(std::fs::metadata(&entry).unwrap().ino(), file.ino());
    runtime.shutdown().await.unwrap();
    assert!(matches!(
        handle.set_login_enabled(false).await,
        Err(LoginError::Runtime(anima_runtime::RuntimeError::Closed))
    ));

    let reopened = open_registered(&paths, &config).await;
    let handle = reopened.handle();
    assert_eq!(handle.login_state().await.unwrap(), LoginState::Enabled);
    assert_eq!(
        handle.set_login_enabled(false).await.unwrap(),
        LoginState::Disabled
    );
    assert!(!entry.exists());
    assert_eq!(
        handle.set_login_enabled(false).await.unwrap(),
        LoginState::Disabled
    );
    reopened.shutdown().await.unwrap();
    let disabled = open_registered(&paths, &config).await;
    assert_eq!(
        disabled.handle().login_state().await.unwrap(),
        LoginState::Disabled
    );
    assert_eq!(raw(&paths, GeneralSettings::KEY).unwrap(), saved);
    disabled.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn login_conflicts_never_overwrite_or_remove_the_other_entry() {
    use std::fs;
    use std::os::unix::fs::symlink;
    async fn conflict(handle: &anima_runtime::RuntimeHandle) {
        assert_eq!(handle.login_state().await.unwrap(), LoginState::Conflict);
        for enabled in [false, true] {
            assert!(matches!(
                handle.set_login_enabled(enabled).await,
                Err(LoginError::Conflict)
            ));
        }
    }
    let (_root, paths) = profile();
    let root = paths.data.parent().unwrap();
    // The isolated config must be inside both profiles. The two runtimes
    // share only the desktop entry, never their databases or profile locks.
    let alternate = root.join("alternate");
    let other_paths = ProfilePaths::preview(&alternate).unwrap();
    let config = alternate.join("login-config");
    let entry = config.join("autostart/anima-rune.desktop");
    let runtime = open_registered(&paths, &config).await;
    let handle = runtime.handle();
    handle.set_login_enabled(true).await.unwrap();
    let managed = fs::read_to_string(&entry).unwrap();
    let other_runtime = open_registered(&other_paths, &config).await;
    conflict(&other_runtime.handle()).await;
    assert_eq!(handle.login_state().await.unwrap(), LoginState::Enabled);
    assert_eq!(fs::read_to_string(&entry).unwrap(), managed);
    other_runtime.shutdown().await.unwrap();
    for foreign in [
        managed.replace(" --profile \"/", " --profile \"/other/"),
        managed.replace("Exec=\"/", "Exec=\"/other/"),
        format!("{managed}Hidden=true\n"),
        format!("[Desktop Entry]\nName={POISON}\n"),
    ] {
        fs::write(&entry, &foreign).unwrap();
        conflict(&handle).await;
        assert_eq!(fs::read_to_string(&entry).unwrap(), foreign);
    }
    fs::write(&entry, &managed).unwrap();
    let other = root.join("other-entry");
    fs::rename(&entry, &other).unwrap();
    symlink(&other, &entry).unwrap();
    conflict(&handle).await;
    assert_eq!(fs::read_link(&entry).unwrap(), other);
    fs::remove_file(&entry).unwrap();
    fs::hard_link(&other, &entry).unwrap();
    conflict(&handle).await;
    assert_eq!(fs::read_to_string(&entry).unwrap(), managed);
    fs::remove_file(&entry).unwrap();
    assert_eq!(handle.login_state().await.unwrap(), LoginState::Disabled);
    fs::rename(&other, &entry).unwrap();
    let relocated = root.join("unrelated");
    fs::rename(&config, &relocated).unwrap();
    symlink(&relocated, &config).unwrap();
    conflict(&handle).await;
    assert_eq!(fs::read_to_string(&entry).unwrap(), managed);
    runtime.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn login_filesystem_failure_does_not_change_the_reported_choice() {
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let general = r#"{"autostart":false,"future":{"id":18446744073709551617}}"#;
    let (_root, paths) = seeded_profile(&[(GeneralSettings::KEY, general, 1)]);
    let config = paths.data.parent().unwrap().join("login-config");
    let dir = config.join("autostart");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .unwrap();
    let runtime = open_registered(&paths, &config).await;
    let handle = runtime.handle();
    for (enabled, before, after) in [
        (true, LoginState::Disabled, LoginState::Enabled),
        (false, LoginState::Enabled, LoginState::Disabled),
    ] {
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
        assert!(matches!(
            handle.set_login_enabled(enabled).await,
            Err(LoginError::Failed)
        ));
        assert_eq!(handle.login_state().await.unwrap(), before);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(handle.set_login_enabled(enabled).await.unwrap(), after);
        assert_eq!(raw(&paths, GeneralSettings::KEY).as_deref(), Some(general));
    }
    runtime.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn login_authority_cannot_move_to_another_open_profile_or_escape_its_fixture() {
    let (_root, paths) = profile();
    let (_other, other_paths) = profile();
    let root = paths.data.parent().unwrap();
    let other = other_paths.data.parent().unwrap();
    let outside = other.join("login-config");
    for login in [
        LoginRegistration::isolated(other, &outside),
        LoginRegistration::isolated(root, &outside),
        LoginRegistration::isolated(root, &root.join("child/../login-config")),
    ] {
        let paths = paths.clone();
        let runtime = tokio::task::spawn_blocking(move || Runtime::open_with_login(paths, login))
            .await
            .unwrap()
            .unwrap();
        let handle = runtime.handle();
        assert_eq!(handle.login_state().await.unwrap(), LoginState::Unavailable);
        assert!(matches!(
            handle.set_login_enabled(true).await,
            Err(LoginError::Unavailable)
        ));
        runtime.shutdown().await.unwrap();
    }
    assert!(!outside.exists());
    assert!(!root.join("login-config").exists());
}

#[tokio::test]
async fn concurrent_window_edits_use_latest_values_and_notify_both_observers() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let alice = runtime.handle();
    let bob = runtime.handle();
    let mut alice_events = alice.subscribe();
    let mut bob_events = bob.subscribe();
    alice
        .update::<GeneralSettings>(|general| {
            general.language = "de".into();
            general.disable_transitions = false;
        })
        .await
        .unwrap();
    assert_eq!(next_setting(&mut alice_events).await, GeneralSettings::KEY);
    assert_eq!(next_setting(&mut bob_events).await, GeneralSettings::KEY);
    let initial = bob.settings::<GeneralSettings>().await.unwrap();
    assert_eq!(initial.language, "de");
    assert!(!initial.disable_transitions);

    let (language, motion) = tokio::join!(
        alice.update::<GeneralSettings>(|general| general.language = "pt".into()),
        bob.update::<GeneralSettings>(|general| general.disable_transitions = true),
    );
    language.unwrap();
    motion.unwrap();
    for receiver in [&mut alice_events, &mut bob_events] {
        assert_eq!(next_setting(receiver).await, GeneralSettings::KEY);
        assert_eq!(next_setting(receiver).await, GeneralSettings::KEY);
    }
    for handle in [alice, bob] {
        let general = handle.settings::<GeneralSettings>().await.unwrap();
        assert_eq!(general.language, "pt");
        assert!(general.disable_transitions);
    }
    assert_eq!(stored(&paths, GeneralSettings::KEY)["language"], "pt");
    assert_eq!(
        stored(&paths, GeneralSettings::KEY)["disableTransitions"],
        true
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_voice_profile_edit_preserves_saved_identity_and_emits_no_success() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let initial = r#"{"name":"Ada","voiceProfileId":"work.1","futureFlag":true}"#;
    seed(&paths, UserProfileSettings::KEY, initial, 0);
    let mut events = handle.subscribe();
    let result = handle
        .update::<UserProfileSettings>(|profile| {
            profile.name = "Changed".into();
            profile.voice_profile_id = "tenant:voice".into();
        })
        .await;
    assert!(matches!(result, Err(SettingsError::Invalid)));
    assert_eq!(
        raw(&paths, UserProfileSettings::KEY).as_deref(),
        Some(initial)
    );
    handle
        .update::<GeneralSettings>(|general| general.language = "de".into())
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, GeneralSettings::KEY);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn stale_direct_model_edit_cannot_undo_a_deleted_account_pin_but_volume_still_merges() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let h = runtime.handle();
    let family = "openai-audio-speech";
    for instance in ["", "work"] {
        h.save_provider(ProviderEdit {
            id: family.into(),
            instance_id: instance.into(),
            primary: instance == "work",
            enabled: true,
            ..Default::default()
        })
        .await
        .unwrap();
    }
    let mut events = h.subscribe();
    let saved = h
        .update::<SpeechSettings>(move |speech| {
            speech.active_provider = family.into();
            speech.active_model = "original".into();
            speech.voice = "alloy".into();
            speech.enabled = false;
        })
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, SpeechSettings::KEY);
    let draft_base = (saved.active_provider, saved.active_model, saved.voice);
    assert!(h.delete_provider(family, "work").await.unwrap());
    assert_eq!(next_setting(&mut events).await, SpeechSettings::KEY);
    let route = h.voice_route().unwrap();
    let rejected = h
        .update_speech(Some(draft_base), move |speech| {
            speech.active_provider = family.into();
            speech.active_model = "stale edit".into();
            speech.output_volume = 0.1;
        })
        .await;
    assert!(matches!(rejected, Err(SettingsError::Invalid)));
    assert!(matches!(
        h.update_speech(None, |speech| speech.voice = "stale".into())
            .await,
        Err(SettingsError::Invalid)
    ));
    assert!(!route.output_changed());
    h.update::<GeneralSettings>(|general| general.language = "de".into())
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, GeneralSettings::KEY);
    let latest = h.settings::<SpeechSettings>().await.unwrap();
    assert_eq!(latest.active_provider, "openai-audio-speech:work");
    assert_eq!(latest.active_model, "original");
    assert_eq!(latest.output_volume, saved.output_volume);
    let base = (latest.active_provider, latest.active_model, latest.voice);
    h.update_speech(None, |speech| speech.output_volume = 0.47)
        .await
        .unwrap();
    let saved = h
        .update_speech(Some(base.clone()), |speech| {
            speech.active_model = "reviewed".into();
        })
        .await
        .unwrap();
    assert!(matches!(
        h.update_speech(Some(base), |speech| speech.voice = "late".into())
            .await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(saved.output_volume, 0.47);
    assert!(!saved.enabled);
    assert_eq!(saved.active_provider, "openai-audio-speech:work");
    assert_eq!(saved.active_model, "reviewed");
    assert_eq!(saved.voice, "alloy");
    runtime.shutdown().await.unwrap();
    let reopened = open(&paths).await;
    assert_eq!(
        reopened
            .handle()
            .settings::<SpeechSettings>()
            .await
            .unwrap(),
        saved
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn listening_presets_merge_only_edited_leaves_with_latest_options_and_selection() {
    let key = HearingSettings::KEY;
    let mut section = json!({
        "activeProvider":"whisper-local", "activeModel":"old", "vadThreshold":0.2,
        "speechProviderSettings":{
            "speaker":{"deviceId":"mic-1","sampleRate":16000,"vendor":{"token":POISON}},
            "a\u{2028}b":{"deviceId":"legacy-a", "apiKey":POISON},
            "a\u{2029}b":{"sampleRate":48000},
            "broken":{"deviceId":{"password":POISON}}, "language":"ja"
        },
        "transcriptionProviderSettings":{
            "speaker":{"language":"en", "apiKey":POISON},
            "other":{"deviceId":"old"}
        }
    });
    let (_dir, paths) = seeded_profile(&[(key, &section.to_string(), 1)]);
    let runtime = open(&paths).await;
    let h = runtime.handle();
    let read = h.settings::<HearingSettings>().await.unwrap();
    assert!(!serde_json::to_string(&read).unwrap().contains(POISON));
    let original = HearingDevicePresets::read(&read);
    assert_eq!(original.speech.len(), 1);
    assert_eq!(original.speech[0].provider, "speaker");
    assert_eq!(original.transcription.len(), 1);
    assert_eq!(original.transcription[0].provider, "other");
    let mut edited = original.clone();
    edited.speech[0].device_id = Some("mic-9".into());
    edited.transcription.push(HearingDevicePreset {
        provider: "speaker".into(),
        device_id: None,
        sample_rate: Some(22050.into()),
    });

    section["activeProvider"] = json!("whisper-local:work");
    section["activeModel"] = json!("custom");
    section["activeCustomModel"] = json!("new-model");
    section["vadThreshold"] = json!(0.72);
    section["speechProviderSettings"]["speaker"]["sampleRate"] = json!(44100);
    section["speechProviderSettings"]["speaker"]["vendor"]["quality"] = json!(3);
    section["transcriptionProviderSettings"]["other"] = json!({"deviceId":"new"});
    section["transcriptionProviderSettings"]["speaker"]["language"] = json!("fr");
    seed(&paths, key, &section.to_string(), 2);
    let saved = h
        .update_hearing_with_presets(None, original, edited, |s| {
            assert!(!serde_json::to_string(s).unwrap().contains(POISON));
            s.auto_send_delay = 837;
        })
        .await
        .unwrap();
    assert!(!serde_json::to_string(&saved).unwrap().contains(POISON));
    assert_eq!(saved.active_provider, "whisper-local:work");
    assert_eq!(saved.active_model, "custom");
    assert_eq!(saved.active_custom_model, "new-model");
    assert_eq!(saved.vad_threshold, 0.72);
    assert_eq!(saved.auto_send_delay, 837);
    section["speechProviderSettings"]["speaker"]["deviceId"] = json!("mic-9");
    section["transcriptionProviderSettings"]["speaker"]["sampleRate"] = json!(22050);
    let row = stored(&paths, key);
    assert_eq!(
        row["speechProviderSettings"],
        section["speechProviderSettings"]
    );
    assert_eq!(
        row["transcriptionProviderSettings"],
        section["transcriptionProviderSettings"]
    );
    runtime.shutdown().await.unwrap();
    let reopened = open(&paths).await;
    assert_eq!(
        reopened
            .handle()
            .settings::<HearingSettings>()
            .await
            .unwrap(),
        saved
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn listening_preset_rename_and_removal_never_move_or_delete_private_options() {
    let key = HearingSettings::KEY;
    let row = json!({"speechProviderSettings":{
        "from":{"deviceId":"mic", "sampleRate":16000, "vendor":[{"password":POISON}]},
        "to":{"language":"ja", "apiKey":"destination-only"},
        "remove":{"deviceId":"spk"}
    }});
    let (_dir, paths) = seeded_profile(&[(key, &row.to_string(), 1)]);
    let runtime = open(&paths).await;
    let h = runtime.handle();
    let original = HearingDevicePresets::read(&h.settings().await.unwrap());
    let mut renamed = original.clone();
    renamed.speech.retain(|r| r.provider == "from");
    renamed.speech[0].provider = "to".into();
    let route = h.voice_route().unwrap();
    let receipt = h
        .update_hearing_with_presets(None, original, renamed, |_| {})
        .await
        .unwrap();
    assert!(
        route.input_changed(),
        "a preset-only save invalidates previous input consent"
    );
    assert_eq!(
        stored(&paths, key)["speechProviderSettings"],
        json!({
            "from":{"vendor":[{"password":POISON}]},
            "to":{"language":"ja", "apiKey":"destination-only", "deviceId":"mic", "sampleRate":16000}
        })
    );
    let renamed = HearingDevicePresets::read(&receipt);
    assert_eq!(renamed.speech[0].provider, "to");
    let removed = h
        .update_hearing_with_presets(None, renamed, Default::default(), |_| {})
        .await
        .unwrap();
    assert!(HearingDevicePresets::read(&removed).speech.is_empty());
    assert_eq!(
        stored(&paths, key)["speechProviderSettings"],
        json!({
            "from":{"vendor":[{"password":POISON}]},
            "to":{"language":"ja", "apiKey":"destination-only"}
        })
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn stale_or_invalid_listening_presets_reject_the_whole_edit_before_invalidation() {
    let key = HearingSettings::KEY;
    let mut row = json!({
        "activeProvider":"old", "speechProviderSettings":{"speaker":{"sampleRate":16000}},
        "transcriptionProviderSettings":{
            "mic":{"deviceId":"old", "apiKey":POISON}, "language":"ja",
            "malformed":{"sampleRate":{"password":POISON}}
        }
    });
    let (_dir, paths) = seeded_profile(&[(key, &row.to_string(), 1)]);
    let runtime = open(&paths).await;
    let h = runtime.handle();
    let original = HearingDevicePresets::read(&h.settings().await.unwrap());
    let mut draft = original.clone();
    draft.speech[0].sample_rate = Some(48000.into());
    row["transcriptionProviderSettings"]["mic"]["deviceId"] = json!("concurrent");
    row["transcriptionProviderSettings"]["new"] = json!({"deviceId":"taken"});
    let latest = row.to_string();
    seed(&paths, key, &latest, 2);
    let route = h.voice_route().unwrap();
    let mut stale = draft.clone();
    stale.transcription[0].device_id = Some("replacement".into());
    let mut removed = draft.clone();
    removed.transcription.clear();
    let mut invalid = vec![stale, removed];
    for id in [
        "",
        "   ",
        "mic",
        " mic ",
        "a\u{2028}b",
        "a\u{2029}b",
        "apiKey",
        "new",
        "malformed",
        "language",
    ] {
        let mut next = draft.clone();
        next.transcription.push(HearingDevicePreset {
            provider: id.into(),
            device_id: Some("input".into()),
            sample_rate: None,
        });
        invalid.push(next);
    }
    let mut bad_rate = draft.clone();
    bad_rate.speech[0].sample_rate = Some(0.into());
    invalid.push(bad_rate);
    for next in invalid {
        let result = h
            .update_hearing_with_presets(
                Some(("old".into(), String::new(), String::new())),
                original.clone(),
                next,
                |s| s.active_provider = "changed".into(),
            )
            .await;
        assert!(matches!(result, Err(SettingsError::Invalid)));
    }
    assert!(matches!(
        h.update_hearing_with_presets(
            Some(("stale".into(), String::new(), String::new())),
            original.clone(),
            draft.clone(),
            |_| {}
        )
        .await,
        Err(SettingsError::Invalid)
    ));
    let replace = |s: &mut HearingSettings| s.transcription_provider_settings = json!({});
    assert!(matches!(
        h.update_hearing_with_presets(None, original, draft, replace)
            .await,
        Err(SettingsError::Invalid)
    ));
    assert!(matches!(
        h.update::<HearingSettings>(replace).await,
        Err(SettingsError::Invalid)
    ));
    assert!(!route.input_changed());
    assert_eq!(raw(&paths, key).as_deref(), Some(latest.as_str()));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn oversized_hearing_extensions_are_readable_but_block_all_listening_writers() {
    let key = HearingSettings::KEY;
    let row = r#"{"speechProviderSettings":{"a":{"deviceId":"mic","token":{"uid":18446744073709551617}}}}"#;
    let (_dir, paths) = seeded_profile(&[(key, row, 1)]);
    let runtime = open(&paths).await;
    let h = runtime.handle();
    let mut events = h.subscribe();
    let original = HearingDevicePresets::read(&h.settings().await.unwrap());
    let mut draft = original.clone();
    draft.speech[0].sample_rate = Some(48000.into());
    let edit = |s: &mut HearingSettings| s.vad_threshold = 0.73;
    assert!(matches!(h.update(edit).await, Err(SettingsError::Invalid)));
    assert!(matches!(
        h.update_hearing(None, edit).await,
        Err(SettingsError::Invalid)
    ));
    assert!(matches!(
        h.update_hearing_with_presets(None, original.clone(), draft.clone(), edit)
            .await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(raw(&paths, key).as_deref(), Some(row));
    h.update::<ThemeSettings>(|s| s.dark = false).await.unwrap();
    assert_eq!(next_setting(&mut events).await, ThemeSettings::KEY);
    let exact = row.replace("18446744073709551617", "18446744073709551615");
    seed(&paths, key, &exact, 2);
    h.update_hearing_with_presets(None, original, draft, edit)
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, key);
    let saved = stored(&paths, key);
    assert_eq!(
        saved["speechProviderSettings"]["a"]["token"]["uid"],
        u64::MAX
    );
    assert_eq!(saved["speechProviderSettings"]["a"]["sampleRate"], 48000);
    assert_eq!(saved["vadThreshold"], 0.73);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn listening_edits_respect_deleted_provider_pins_and_concurrent_custom_model_changes() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let h = runtime.handle();
    let family = "openai-audio-transcription";
    h.save_provider(ProviderEdit {
        id: family.into(),
        instance_id: "work".into(),
        enabled: true,
        primary: true,
        ..Default::default()
    })
    .await
    .unwrap();
    let original = h
        .update::<HearingSettings>(move |hearing| {
            hearing.active_provider = family.into();
            hearing.active_model = "custom".into();
            hearing.active_custom_model = "reader".into();
            hearing.tap_to_talk = false;
        })
        .await
        .unwrap();
    let selector = |s: &HearingSettings| {
        (
            s.active_provider.clone(),
            s.active_model.clone(),
            s.active_custom_model.clone(),
        )
    };
    assert!(h.delete_provider(family, "work").await.unwrap());
    let route = h.voice_route().unwrap();
    let stale = h
        .update_hearing(Some(selector(&original)), move |hearing| {
            hearing.active_provider = family.into();
            hearing.active_model = "other".into();
            hearing.active_custom_model.clear();
            hearing.tap_to_talk = true;
        })
        .await;
    assert!(matches!(stale, Err(SettingsError::Invalid)));
    assert!(matches!(
        h.update_hearing(None, |hearing| hearing.active_custom_model.clear())
            .await,
        Err(SettingsError::Invalid)
    ));
    assert!(!route.input_changed());
    let pinned = h
        .update_hearing(None, |hearing| hearing.vad_threshold = 0.73)
        .await
        .unwrap();
    assert!(route.input_changed());
    assert_eq!(pinned.active_provider, "openai-audio-transcription:work");
    assert_eq!(pinned.active_model, "custom");
    assert_eq!(pinned.active_custom_model, "reader");
    assert!(!pinned.tap_to_talk);
    let latest = h
        .update_hearing(Some(selector(&pinned)), |hearing| {
            hearing.active_custom_model = "new reader".into();
        })
        .await
        .unwrap();
    assert!(matches!(
        h.update_hearing(Some(selector(&pinned)), |hearing| {
            hearing.active_custom_model = "stale reader".into();
        })
        .await,
        Err(SettingsError::Invalid)
    ));
    runtime.shutdown().await.unwrap();
    let reopened = open(&paths).await;
    assert_eq!(latest.vad_threshold, 0.73);
    assert_eq!(latest.active_custom_model, "new reader");
    assert_eq!(
        reopened
            .handle()
            .settings::<HearingSettings>()
            .await
            .unwrap(),
        latest
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_voice_profile_selection_keeps_the_old_route_and_emits_no_success() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let original = json!({
        "activeProvider":"piper", "voice":"before",
        "voiceProfiles":[{"id":"after", "baseProvider":"piper", "baseVoice":"guest"}]
    })
    .to_string();
    seed(&paths, SpeechSettings::KEY, &original, i64::MAX / 2);
    let mut events = handle.subscribe();
    let route = handle.voice_route().unwrap();
    let saved = handle.voice_profiles().await.unwrap();
    assert_eq!(
        handle
            .select_voice_profile(saved.profiles[0].clone())
            .await
            .unwrap_err(),
        VoiceProfileError::Storage
    );
    assert!(!route.output_changed());
    assert_eq!(handle.voice_profiles().await.unwrap(), saved);
    assert_eq!(raw(&paths, SpeechSettings::KEY), Some(original));
    handle
        .update::<GeneralSettings>(|value| value.language = "de".into())
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, GeneralSettings::KEY);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn generic_speech_edits_cannot_drop_private_options_or_reassign_referenced_ids() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let h = runtime.handle();
    h.update::<UserProfileSettings>(|user| user.voice_profile_id = "linked".into())
        .await
        .unwrap();
    let mut original = json!({
        "activeProvider":"virtual-audio-studio", "voice":"Pet",
        "voiceProfiles":[{"id":"Pet"}, {"id":"other", "name":"Pet"}, {"id":"linked"}]
    });
    seed(&paths, SpeechSettings::KEY, &original.to_string(), 0);
    let route = h.voice_route().unwrap();
    for index in [0, 2] {
        let result = h
            .update::<SpeechSettings>(move |speech| {
                speech.voice_profiles.remove(index);
            })
            .await;
        assert!(matches!(result, Err(SettingsError::Invalid)));
    }
    assert_eq!(stored(&paths, SpeechSettings::KEY), original);
    original["voiceProfiles"][1]["options"] = json!({"apiKey": POISON});
    seed(&paths, SpeechSettings::KEY, &original.to_string(), 0);
    let result = h
        .update::<SpeechSettings>(|speech| {
            assert!(!format!("{speech:?}").contains(POISON));
            speech.voice_profiles[1]["name"] = json!("Renamed");
        })
        .await;
    assert!(matches!(result, Err(SettingsError::Invalid)));
    assert_eq!(stored(&paths, SpeechSettings::KEY), original);
    assert!(!route.output_changed());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn private_storage_poison_never_enters_public_reads_updates_or_events() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    seed(
        &paths,
        ChatSettings::KEY,
        &json!({
            "sendMode": "ctrl-enter", "activeSessionId": "kept-session", "legacyFlag": 7,
            "apiKey": POISON
        })
        .to_string(),
        0,
    );
    for (key, value) in [
        (
            "settings/mcp",
            json!({"private": {"token": POISON, "args": [POISON], "env": {"KEY": POISON}}}),
        ),
        (
            "settings/discord",
            json!({"enabled": true, "token": POISON}),
        ),
        (
            "settings/twitter",
            json!({"apiKey": POISON, "apiSecret": POISON, "accessToken": POISON}),
        ),
    ] {
        seed(&paths, key, &value.to_string(), 0);
    }
    let mut events = handle.subscribe();
    let initial = handle.settings::<ChatSettings>().await.unwrap();
    let saved = handle
        .saved_settings::<ChatSettings>()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(initial.send_mode, ChatSendMode::CtrlEnter);
    assert_eq!(saved.send_mode, ChatSendMode::CtrlEnter);
    assert!(!serde_json::to_string(&initial).unwrap().contains(POISON));
    assert!(!serde_json::to_string(&saved).unwrap().contains(POISON));
    let edited = handle
        .update::<ChatSettings>(|chat| {
            assert!(!serde_json::to_string(chat).unwrap().contains(POISON));
            chat.send_mode = ChatSendMode::Enter;
            chat.suggest_mode = ChatSuggestMode::CtrlEnter;
            chat.stream_idle_timeout_ms = 123_456;
        })
        .await
        .unwrap();
    assert_eq!(edited.send_mode, ChatSendMode::Enter);
    assert_eq!(edited.suggest_mode, ChatSuggestMode::CtrlEnter);
    assert!(!serde_json::to_string(&edited).unwrap().contains(POISON));
    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(&event, AppEvent::Core(CoreEvent::SettingsChanged { key }) if key == ChatSettings::KEY)
    );
    assert!(!format!("{event:?}").contains(POISON));
    let persisted = stored(&paths, ChatSettings::KEY);
    assert_eq!(persisted["sendMode"], "enter");
    assert_eq!(persisted["activeSessionId"], "kept-session");
    assert_eq!(persisted["legacyFlag"], 7);
    assert_eq!(
        persisted["apiKey"], POISON,
        "the negative assertion must not use an empty fixture"
    );
    assert_eq!(stored(&paths, "settings/discord")["token"], POISON);
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = open(&paths).await;
    let chat = reopened.handle().settings::<ChatSettings>().await.unwrap();
    assert_eq!(chat.send_mode, ChatSendMode::Enter);
    assert_eq!(chat.suggest_mode, ChatSuggestMode::CtrlEnter);
    assert_eq!(chat.stream_idle_timeout_ms, 123_456);
    assert!(!serde_json::to_string(&chat).unwrap().contains(POISON));
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_storage_is_not_a_default_and_is_never_overwritten() {
    for broken in [
        format!("{{broken-{POISON}"),
        "null".into(),
        "[]".into(),
        json!({"streamIdleTimeoutMs": POISON}).to_string(),
    ] {
        let (_directory, paths) = profile();
        let runtime = open(&paths).await;
        let handle = runtime.handle();
        seed(&paths, ChatSettings::KEY, &broken, 0);
        let changed = Arc::new(AtomicBool::new(false));
        let called = Arc::clone(&changed);
        for error in [
            handle.settings::<ChatSettings>().await.unwrap_err(),
            handle.saved_settings::<ChatSettings>().await.unwrap_err(),
            handle
                .update::<ChatSettings>(move |chat| {
                    called.store(true, Ordering::SeqCst);
                    chat.send_mode = ChatSendMode::Enter;
                })
                .await
                .unwrap_err(),
        ] {
            assert!(matches!(error, SettingsError::Storage));
            assert!(!format!("{error:?}: {error}").contains(POISON));
        }
        assert!(!changed.load(Ordering::SeqCst));
        assert_eq!(
            raw(&paths, ChatSettings::KEY).as_deref(),
            Some(broken.as_str())
        );
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn rejected_save_keeps_the_old_value_and_emits_no_success_notification() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let original = json!({"sendMode": "ctrl-enter", "legacyFlag": 7}).to_string();
    seed(&paths, ChatSettings::KEY, &original, i64::MAX / 2);
    let mut events = handle.subscribe();
    let error = handle
        .update::<ChatSettings>(|chat| chat.send_mode = ChatSendMode::Enter)
        .await
        .unwrap_err();
    assert!(matches!(error, SettingsError::Storage));
    assert_eq!(
        raw(&paths, ChatSettings::KEY).as_deref(),
        Some(original.as_str())
    );
    assert_eq!(
        handle.settings::<ChatSettings>().await.unwrap().send_mode,
        ChatSendMode::CtrlEnter
    );
    handle
        .update::<ThemeSettings>(|theme| theme.dark = false)
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, ThemeSettings::KEY);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn retired_routes_preserve_legacy_data_but_cannot_be_reselected_or_retargeted() {
    let hearing = r#"{
        "activeProvider":"deepgram-transcription:work", "activeModel":"old",
        "future":{"keep":true}
    }"#;
    let speech = r#"{
        "activeProvider":"virtual-audio-studio", "voice":"local",
        "voiceProfiles":[
            {"id":"local", "baseProvider":"piper", "baseVoice":"one"},
            {"id":"old", "baseProvider":"elevenlabs-native:work", "baseVoice":"two"}
        ]
    }"#;
    let (_directory, paths) = seeded_profile(&[
        (HearingSettings::KEY, hearing, 1),
        (SpeechSettings::KEY, speech, 1),
    ]);
    let runtime = open(&paths).await;
    let h = runtime.handle();
    let saved = h
        .update_hearing(None, |s| s.vad_threshold = 0.73)
        .await
        .unwrap();
    assert_eq!(saved.active_provider, "deepgram-transcription:work");
    let row = stored(&paths, HearingSettings::KEY);
    assert_eq!(row["future"]["keep"], true);
    assert_eq!(row["vadThreshold"], 0.73);
    let route = h.voice_route().unwrap();
    let expected = (
        saved.active_provider,
        saved.active_model,
        saved.active_custom_model,
    );
    assert!(matches!(
        h.update_hearing(Some(expected), |s| {
            s.active_custom_model = "new".into();
            s.vad_threshold = 0.1;
        })
        .await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(stored(&paths, HearingSettings::KEY), row);
    assert!(matches!(
        h.update::<SpeechSettings>(|s| s.voice = "old".into()).await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(raw(&paths, SpeechSettings::KEY).as_deref(), Some(speech));
    assert!(!route.input_changed() && !route.output_changed());
    let repaired = h
        .update::<HearingSettings>(|s| s.active_provider = "whisper-local".into())
        .await
        .unwrap();
    assert_eq!(repaired.active_provider, "whisper-local");
    assert_eq!(repaired.vad_threshold, 0.73);
    assert_eq!(stored(&paths, HearingSettings::KEY)["future"]["keep"], true);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn legacy_speech_can_be_muted_but_not_reenabled_or_revoiced_until_repaired() {
    let original = r#"{
        "activeProvider":"elevenlabs:studio", "enabled":true, "voice":"original",
        "vendor":{"untouched":true}
    }"#;
    let (_directory, paths) = seeded_profile(&[(SpeechSettings::KEY, original, 1)]);
    let runtime = open(&paths).await;
    let h = runtime.handle();
    let muted = h
        .update_speech(None, |speech| speech.enabled = false)
        .await
        .unwrap();
    let row = stored(&paths, SpeechSettings::KEY);
    assert_eq!(row["enabled"], false);
    assert_eq!(row["activeProvider"], "elevenlabs:studio");
    assert_eq!(row["vendor"]["untouched"], true);
    let route = h.voice_route().unwrap();
    assert!(matches!(
        h.update_speech(None, |speech| speech.enabled = true).await,
        Err(SettingsError::Invalid)
    ));
    assert!(matches!(
        h.update_speech(
            Some((muted.active_provider, muted.active_model, muted.voice)),
            |speech| speech.voice = "other".into(),
        )
        .await,
        Err(SettingsError::Invalid)
    ));
    assert!(!route.output_changed());
    assert_eq!(stored(&paths, SpeechSettings::KEY), row);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn generic_selectors_reject_retired_families_and_exact_protocols_before_mirroring() {
    let (_directory, paths) = seeded_profile(&[]);
    let repo = ProviderRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    for (instance, kind) in [
        ("", ProviderKind::OpenAiCompatible),
        ("work", ProviderKind::Anthropic),
    ] {
        repo.upsert_instance(&StoredProvider {
            id: "custom".into(),
            instance_id: instance.into(),
            kind,
            config: json!({}),
            enabled: true,
            is_primary: instance == "work",
            label: String::new(),
            updated_at: 1,
        })
        .unwrap();
    }
    drop(repo);
    let runtime = open(&paths).await;
    let h = runtime.handle();
    h.update::<ChatProviderSettings>(|s| {
        s.active_provider = "custom:*".into();
        s.active_model = "claude-x".into();
    })
    .await
    .unwrap();
    let chat = stored(&paths, ChatProviderSettings::KEY);
    let consciousness = stored(&paths, ConsciousnessSettings::KEY);
    assert_eq!(chat["activeProvider"], "custom:*");
    assert_eq!(consciousness["activeModel"], "claude-x");
    for provider in [" ANTHROPIC:work ", "custom", "custom:work"] {
        assert!(matches!(
            h.update::<ConsciousnessSettings>(move |s| {
                s.active_provider = provider.into();
                s.active_model = "other".into();
            })
            .await,
            Err(SettingsError::Invalid)
        ));
        assert_eq!(stored(&paths, ChatProviderSettings::KEY), chat);
        assert_eq!(stored(&paths, ConsciousnessSettings::KEY), consciousness);
    }
    assert!(matches!(
        h.update::<VisionSettings>(|s| s.active_provider = "google-generative-ai".into())
            .await,
        Err(SettingsError::Invalid)
    ));
    assert!(raw(&paths, VisionSettings::KEY).is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn provider_and_consciousness_edits_mirror_only_the_shared_selection() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    handle
        .update::<ConsciousnessSettings>(|selection| {
            selection.active_provider = "openai-compatible".into();
            selection.active_model = "chat-x".into();
            selection.active_custom_model = " custom-model ".into();
        })
        .await
        .unwrap();
    let chat = handle.settings::<ChatProviderSettings>().await.unwrap();
    assert_eq!(chat.active_provider, "openai-compatible");
    assert_eq!(chat.active_model, "chat-x");
    handle
        .update::<ChatProviderSettings>(|selection| selection.active_provider = "openai".into())
        .await
        .unwrap();
    handle
        .update::<ChatProviderSettings>(|selection| selection.active_model = "gpt-x".into())
        .await
        .unwrap();
    let consciousness = handle.settings::<ConsciousnessSettings>().await.unwrap();
    assert_eq!(consciousness.active_provider, "openai");
    assert_eq!(consciousness.active_model, "gpt-x");
    assert_eq!(consciousness.active_custom_model, " custom-model ");
    handle
        .update::<SpeechSettings>(|speech| speech.active_provider = "piper".into())
        .await
        .unwrap();
    assert_eq!(
        handle
            .settings::<ChatProviderSettings>()
            .await
            .unwrap()
            .active_provider,
        "openai"
    );
    assert_eq!(
        stored(&paths, ConsciousnessSettings::KEY)["activeModel"],
        "gpt-x"
    );
    assert_eq!(
        stored(&paths, ChatProviderSettings::KEY)["activeModel"],
        "gpt-x"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn rejected_mirror_rolls_back_the_primary_in_both_directions() {
    for primary_is_chat in [true, false] {
        let (_directory, paths) = profile();
        let runtime = open(&paths).await;
        let handle = runtime.handle();
        let mut events = handle.subscribe();
        handle
            .update::<ChatProviderSettings>(|selection| {
                selection.active_provider = "before".into();
                selection.active_model = "before-model".into();
            })
            .await
            .unwrap();
        assert_eq!(next_setting(&mut events).await, ChatProviderSettings::KEY);
        assert_eq!(next_setting(&mut events).await, ConsciousnessSettings::KEY);
        let primary = if primary_is_chat {
            ChatProviderSettings::KEY
        } else {
            ConsciousnessSettings::KEY
        };
        let mirror = if primary_is_chat {
            ConsciousnessSettings::KEY
        } else {
            ChatProviderSettings::KEY
        };
        let old_primary = raw(&paths, primary).unwrap();
        let old_mirror = raw(&paths, mirror).unwrap();
        seed(&paths, mirror, &old_mirror, i64::MAX / 2);
        let result = if primary_is_chat {
            handle
                .update::<ChatProviderSettings>(|selection| {
                    selection.active_provider = "after".into();
                    selection.active_model = "after-model".into();
                })
                .await
                .map(|_| ())
        } else {
            handle
                .update::<ConsciousnessSettings>(|selection| {
                    selection.active_provider = "after".into();
                    selection.active_model = "after-model".into();
                })
                .await
                .map(|_| ())
        };
        assert!(matches!(result, Err(SettingsError::Storage)));
        assert_eq!(raw(&paths, primary).as_deref(), Some(old_primary.as_str()));
        assert_eq!(raw(&paths, mirror).as_deref(), Some(old_mirror.as_str()));
        let chat = handle.settings::<ChatProviderSettings>().await.unwrap();
        let consciousness = handle.settings::<ConsciousnessSettings>().await.unwrap();
        assert_eq!(chat.active_provider, "before");
        assert_eq!(chat.active_model, "before-model");
        assert_eq!(consciousness.active_provider, "before");
        assert_eq!(consciousness.active_model, "before-model");
        handle
            .update::<ThemeSettings>(|theme| theme.dark = false)
            .await
            .unwrap();
        assert_eq!(next_setting(&mut events).await, ThemeSettings::KEY);
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn oversized_selector_extension_blocks_both_mirror_directions_before_either_write() {
    let safe = r#"{"activeModel":"old","vendor":{"uid":42}}"#;
    let oversized = r#"{"activeModel":"old","vendor":{"uid":18446744073709551617}}"#;
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    for (provider, consciousness) in [(safe, oversized), (oversized, safe)] {
        seed(&paths, ChatProviderSettings::KEY, provider, 1);
        seed(&paths, ConsciousnessSettings::KEY, consciousness, 1);
        assert!(matches!(
            handle
                .update::<ChatProviderSettings>(|s| s.active_model = "new".into())
                .await,
            Err(SettingsError::Invalid)
        ));
        assert!(matches!(
            handle
                .update::<ConsciousnessSettings>(|s| s.active_model = "new".into())
                .await,
            Err(SettingsError::Invalid)
        ));
        assert_eq!(
            raw(&paths, ChatProviderSettings::KEY).as_deref(),
            Some(provider)
        );
        assert_eq!(
            raw(&paths, ConsciousnessSettings::KEY).as_deref(),
            Some(consciousness)
        );
    }
    handle
        .update::<ThemeSettings>(|s| s.dark = false)
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, ThemeSettings::KEY);
    seed(&paths, ChatProviderSettings::KEY, safe, 2);
    handle
        .update::<ChatProviderSettings>(|s| s.active_model = "new".into())
        .await
        .unwrap();
    for key in [ChatProviderSettings::KEY, ConsciousnessSettings::KEY] {
        let row = stored(&paths, key);
        assert_eq!(row["activeModel"], "new");
        assert_eq!(row["vendor"]["uid"], 42);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_mirror_prevents_any_primary_write() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    handle
        .update::<ChatProviderSettings>(|selection| selection.active_provider = "before".into())
        .await
        .unwrap();
    let original = raw(&paths, ChatProviderSettings::KEY);
    seed(
        &paths,
        ConsciousnessSettings::KEY,
        &json!({"activeModel": [POISON]}).to_string(),
        0,
    );
    let broken = raw(&paths, ConsciousnessSettings::KEY);
    assert!(handle
        .update::<ChatProviderSettings>(|selection| selection.active_provider = "after".into())
        .await
        .is_err());
    assert_eq!(raw(&paths, ChatProviderSettings::KEY), original);
    assert_eq!(raw(&paths, ConsciousnessSettings::KEY), broken);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn vision_temperature_rejects_nonfinite_and_stale_edits_without_replacing_options() {
    let mut row = json!({
        "activeAdvanced": {"temperature": 0.3, "nested": [{"token": POISON, "mode": 7}]},
        "future": {"apiKey": POISON}
    });
    let key = VisionSettings::KEY;
    let (_directory, paths) = seeded_profile(&[(key, &row.to_string(), 0)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let before = handle.vision_preference().await.unwrap();
    assert_eq!(before.temperature, VisionTemperature::Number(0.3));
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(matches!(
            handle
                .update_vision_temperature(before, Some(invalid))
                .await,
            Err(SettingsError::Invalid)
        ));
    }
    assert_eq!(stored(&paths, key), row);

    // A neighboring option written after this editor loaded is not its property.
    row["activeAdvanced"]["detail"] = json!("high");
    seed(&paths, key, &row.to_string(), 1);
    let mut events = handle.subscribe();
    handle
        .update_vision_temperature(before, None)
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, key);
    row["activeAdvanced"]
        .as_object_mut()
        .unwrap()
        .remove("temperature");
    assert_eq!(stored(&paths, key), row);
    assert!(matches!(
        handle.update_vision_temperature(before, Some(0.8)).await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(stored(&paths, key), row);

    for invalid in [json!([POISON]), json!({"temperature": {"token": POISON}})] {
        row["activeAdvanced"] = invalid;
        seed(&paths, key, &row.to_string(), 2);
        assert!(matches!(
            handle.vision_preference().await,
            Err(SettingsError::Invalid)
        ));
        assert_eq!(stored(&paths, key), row);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn vision_temperature_cannot_follow_a_new_primary_account_or_rotated_instance() {
    let key = VisionSettings::KEY;
    let mut row = json!({
        "activeProvider": "openai", "activeModel": "one",
        "activeAdvanced": {"temperature": 0.2, "token": POISON}
    });
    let (_directory, paths) = seeded_profile(&[(key, &row.to_string(), 0)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let account = |instance: &str, api_key: &str| ProviderEdit {
        id: "openai".into(),
        instance_id: instance.into(),
        api_key: Some(api_key.into()),
        enabled: true,
        primary: true,
        ..Default::default()
    };
    handle.save_provider(account("work", POISON)).await.unwrap();
    let bare = handle.vision_preference().await.unwrap();
    handle.save_provider(account("home", POISON)).await.unwrap();
    assert!(matches!(
        handle.update_vision_temperature(bare, Some(0.7)).await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(stored(&paths, key), row);

    row["activeProvider"] = json!("openai:home");
    seed(&paths, key, &row.to_string(), 1);
    let pinned = handle.vision_preference().await.unwrap();
    handle
        .save_provider(account("home", "rotated"))
        .await
        .unwrap();
    assert!(matches!(
        handle.update_vision_temperature(pinned, None).await,
        Err(SettingsError::Invalid)
    ));
    let before_model = handle.vision_preference().await.unwrap();
    row["activeModel"] = json!("two");
    seed(&paths, key, &row.to_string(), 2);
    assert!(matches!(
        handle
            .update_vision_temperature(before_model, Some(0.7))
            .await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(stored(&paths, key), row);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn opaque_public_options_keep_useful_fields_but_never_credential_fields() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    seed(
        &paths,
        HearingSettings::KEY,
        &json!({
            "activeProvider": "whisper-local", "speechProviderSettings": null,
            "transcriptionProviderSettings": {"engine": "whisper", "apiKey": POISON}
        })
        .to_string(),
        0,
    );
    seed(
        &paths,
        VisionSettings::KEY,
        &json!({
            "activeAdvanced": {"detail": "high", "nested": {"token": POISON, "quality": 3}}
        })
        .to_string(),
        0,
    );
    seed(
        &paths,
        SpeechSettings::KEY,
        &json!({
            "voiceProfiles": [{"id": "voice-a", "api_key": POISON}]
        })
        .to_string(),
        0,
    );
    seed(
        &paths,
        OnboardingSettings::KEY,
        &json!({
            "onboarding/v3-draft": {
                "userName": "Ada", "sttTriggerKey": "Ctrl+Space", "apiKey": POISON,
                "extra": {"password": POISON}
            }
        })
        .to_string(),
        0,
    );
    let hearing = handle.settings::<HearingSettings>().await.unwrap();
    assert_eq!(hearing.speech_provider_settings, json!({}));
    assert_eq!(
        hearing.transcription_provider_settings,
        json!({"engine": "whisper"})
    );
    let vision = handle
        .saved_settings::<VisionSettings>()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        vision.active_advanced,
        json!({"detail": "high", "nested": {"quality": 3}})
    );
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert_eq!(speech.voice_profiles, vec![json!({"id": "voice-a"})]);
    let onboarding = handle.settings::<OnboardingSettings>().await.unwrap();
    assert_eq!(onboarding.draft["sttTriggerKey"], "Ctrl+Space");
    assert_eq!(onboarding.draft["userName"], "Ada");
    assert!(!serde_json::to_string(&onboarding).unwrap().contains(POISON));
    let hearing = handle
        .update::<HearingSettings>(|hearing| {
            assert!(!serde_json::to_string(hearing).unwrap().contains(POISON));
            hearing.vad_threshold = 0.8;
        })
        .await
        .unwrap();
    assert_eq!(hearing.vad_threshold, 0.8);
    assert_eq!(
        hearing.transcription_provider_settings,
        json!({"engine": "whisper"})
    );
    let vision = handle
        .update::<VisionSettings>(|vision| vision.context_window = 3)
        .await
        .unwrap();
    assert_eq!(vision.context_window, 3);
    assert_eq!(vision.active_advanced["detail"], "high");
    let original = raw(&paths, SpeechSettings::KEY);
    assert!(matches!(
        handle
            .update::<SpeechSettings>(|speech| speech.rate = f64::NAN)
            .await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(raw(&paths, SpeechSettings::KEY), original);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn favorite_edits_keep_private_options_only_for_the_same_surviving_identity() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    seed(
        &paths,
        ModelFavoritesSettings::KEY,
        &json!({
            "favorites": [
                {"id":"stable", "provider":"openai:work", "model":"acme/gpt", "name":"Old",
                 "options":{"apiKey":POISON, "temperature":0.4, "filters":[{"token":POISON}]}},
                {"id":"other", "provider":"openai:home", "model":"acme/gpt"},
                {"provider":"legacy", "model":"chat", "options":{"password":POISON}}
            ]
        })
        .to_string(),
        0,
    );
    let saved = handle
        .update::<ModelFavoritesSettings>(|settings| {
            assert!(!serde_json::to_string(settings).unwrap().contains(POISON));
            settings.favorites.swap(0, 1);
            settings.favorites[1]["name"] = json!("Renamed");
            settings.favorites[1]["options"]["temperature"] = json!(0.8);
            settings.favorites[1]["options"]["apiKey"] = json!("not-an-authorized-replacement");
            settings.favorites[2]["name"] = json!("Legacy");
        })
        .await
        .unwrap();
    assert_eq!(saved.favorites[1]["name"], "Renamed");
    assert_eq!(saved.favorites[1]["options"]["temperature"], 0.8);
    assert!(saved.favorites[1]["options"].get("apiKey").is_none());
    assert!(!serde_json::to_string(&saved).unwrap().contains(POISON));
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    let retained: bool = db
        .query_row(
            "select json_extract(value, '$.favorites[1].options.apiKey') is ?1
            and json_extract(value, '$.favorites[1].options.filters[0].token') is ?1
            and json_extract(value, '$.favorites[2].options.password') is ?1
            and json_extract(value, '$.favorites[0].options') is null
         from settings where key = ?2",
            rusqlite::params![POISON, ModelFavoritesSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        retained,
        "a rename must preserve private fields in storage only"
    );
    let reread = handle.settings::<ModelFavoritesSettings>().await.unwrap();
    assert!(!serde_json::to_string(&reread).unwrap().contains(POISON));

    handle
        .update::<ModelFavoritesSettings>(|settings| {
            settings.favorites.remove(1);
            settings.favorites.remove(1);
            settings
                .favorites
                .push(json!({"id":"new", "provider":"openai:work", "model":"acme/gpt"}));
            settings
                .favorites
                .push(json!({"id":"stable", "provider":"openai:other", "model":"acme/gpt"}));
        })
        .await
        .unwrap();
    let removed: bool = db
        .query_row(
            "select instr(value, ?1) = 0 from settings where key = ?2",
            rusqlite::params![POISON, ModelFavoritesSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        removed,
        "a new account or a new record must not inherit deleted options"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn ambiguous_favorite_identity_rejects_writes_without_losing_private_options() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    for originals in [
        json!([{"provider":"same", "model":"chat", "options":{"apiKey":POISON}},
               {"provider":"same", "model":"chat"}]),
        json!([{"id":"one", "provider":"same", "model":"chat", "options":{"apiKey":POISON}}]),
        json!([{"options":{"apiKey":POISON}}]),
        json!([{"id":"one", "provider":"same", "model":"chat",
                "options":{"filters":[{"token":POISON}, {"mode":"local"}]}}]),
    ] {
        let initial = json!({"favorites":originals}).to_string();
        seed(&paths, ModelFavoritesSettings::KEY, &initial, 0);
        let result = handle
            .update::<ModelFavoritesSettings>(|settings| {
                settings.favorites[0]["name"] = json!("New name");
                if let Some(filters) = settings.favorites[0]["options"]["filters"].as_array_mut() {
                    filters.reverse();
                } else if settings.favorites[0].get("id").is_some() {
                    settings.favorites.push(settings.favorites[0].clone());
                }
            })
            .await;
        assert!(matches!(result, Err(SettingsError::Invalid)));
        let untouched: bool = db
            .query_row(
                "select value is ?1 from settings where key = ?2",
                rusqlite::params![initial, ModelFavoritesSettings::KEY],
                |row| row.get(0),
            )
            .unwrap();
        assert!(untouched);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn voice_designs_and_favorite_tombstones_survive_independent_edits_and_reopen() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    handle
        .update::<ModelFavoritesSettings>(|models| {
            models
                .favorites
                .push(json!({"id": "1", "provider": "openai", "model": "gpt-4o"}));
            models.deleted_keys.push("old::gone".into());
        })
        .await
        .unwrap();
    handle
        .update::<VoiceDesignsSettings>(|voices| {
            voices
                .designs
                .insert("ming3".into(), vec![json!({"id": "v1", "name": "Soft"})]);
        })
        .await
        .unwrap();
    handle
        .update::<ModelFavoritesSettings>(|models| models.deleted_keys.push("old2::gone".into()))
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = open(&paths).await;
    let favorites = reopened
        .handle()
        .settings::<ModelFavoritesSettings>()
        .await
        .unwrap();
    let voices = reopened
        .handle()
        .settings::<VoiceDesignsSettings>()
        .await
        .unwrap();
    assert_eq!(favorites.deleted_keys, ["old::gone", "old2::gone"]);
    assert_eq!(favorites.favorites[0]["model"], "gpt-4o");
    assert_eq!(voices.designs["ming3"][0]["id"], "v1");
    assert_eq!(voices.designs["ming3"][0]["name"], "Soft");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn sparse_vessel_edit_cannot_round_an_unrelated_draft_id() {
    let setup = r#"{"onboarding/v3-draft":{"vesselDisplayModelId":"before","vendor":{"uid":18446744073709551617}}}"#;
    let (_directory, paths) = seeded_profile(&[(OnboardingSettings::KEY, setup, 1)]);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    let read = handle.settings::<OnboardingSettings>().await.unwrap();
    assert_eq!(read.draft["vesselDisplayModelId"], "before");
    let choice = serde_json::Map::from_iter([
        ("vesselDisplayModelId".into(), json!("picked")),
        ("vesselDisplayModelRevision".into(), json!("revision")),
    ]);
    assert!(matches!(
        handle.save_onboarding_draft(choice.clone()).await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(raw(&paths, OnboardingSettings::KEY).as_deref(), Some(setup));
    handle
        .update::<ThemeSettings>(|s| s.dark = false)
        .await
        .unwrap();
    assert_eq!(next_setting(&mut events).await, ThemeSettings::KEY);
    let corrected = setup.replace("18446744073709551617", "42");
    seed(&paths, OnboardingSettings::KEY, &corrected, 2);
    handle.save_onboarding_draft(choice).await.unwrap();
    assert_eq!(next_setting(&mut events).await, OnboardingSettings::KEY);
    assert_eq!(
        stored(&paths, OnboardingSettings::KEY)["onboarding/v3-draft"],
        json!({"vesselDisplayModelId":"picked", "vesselDisplayModelRevision":"revision", "vendor":{"uid":42}})
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn invalid_setup_hue_cannot_commit_an_unrelated_name_change() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let choices = |name: &str, hue: Value| {
        serde_json::Map::from_iter([("userName".into(), json!(name)), ("themeHue".into(), hue)])
    };
    handle
        .save_onboarding_draft(choices("Ada", json!(262.88)))
        .await
        .unwrap();
    for invalid in [json!(-0.1), json!(360.0), json!("12.5")] {
        assert!(matches!(
            handle
                .save_onboarding_draft(choices("Other", invalid))
                .await,
            Err(SettingsError::Invalid)
        ));
    }
    runtime.shutdown().await.unwrap();
    assert_eq!(
        stored(&paths, OnboardingSettings::KEY)["onboarding/v3-draft"],
        json!({"themeHue":262.88, "userName":"Ada"})
    );
}

#[tokio::test]
async fn nested_onboarding_edits_keep_other_choices_and_reset_removed_fields() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    handle
        .update::<OnboardingSettings>(|onboarding| {
            onboarding.draft["userName"] = json!("Ada");
            onboarding.draft["modules"]["vision"] = json!(false);
            onboarding.draft["modules"]["speech"] = json!(false);
        })
        .await
        .unwrap();
    handle
        .update::<OnboardingSettings>(|onboarding| {
            onboarding.draft["modules"]["speech"] = json!(true);
            onboarding.draft.as_object_mut().unwrap().remove("userName");
        })
        .await
        .unwrap();
    let saved = handle
        .saved_settings::<OnboardingSettings>()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.draft["userName"], "Richy");
    assert_eq!(saved.draft["modules"]["vision"], false);
    assert_eq!(saved.draft["modules"]["speech"], true);
    let raw = stored(&paths, OnboardingSettings::KEY);
    assert_eq!(raw["onboarding/v3-draft"]["userName"], "Richy");
    assert_eq!(
        raw["onboarding/v3-draft"]["modules"],
        json!({"vision":false, "speech":true})
    );
    assert!(raw["onboarding/v3-draft"].get("ttsVoiceId").is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn resetting_a_voice_and_modules_follows_the_current_starter_and_preset() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    handle
        .update::<OnboardingSettings>(|settings| {
            settings.draft["experienceArchetype"] = json!("quiet");
            settings.draft["personaCardId"] = json!("aria");
            settings.draft["ttsProvider"] = json!("pocket-tts-local");
            settings.draft["ttsVoiceId"] = json!("prior-voice");
            settings.draft["ttsModel"] = json!("prior-speech");
            settings.draft["sttModel"] = json!("prior-listening");
            settings.draft["modules"]["memory"] = json!(false);
        })
        .await
        .unwrap();
    let removed = ["ttsVoiceId", "ttsModel", "sttModel", "modules"];
    let reset = handle
        .update::<OnboardingSettings>(move |settings| {
            let draft = settings.draft.as_object_mut().unwrap();
            for key in removed {
                assert!(draft.remove(key).is_some());
            }
        })
        .await
        .unwrap();
    assert_eq!(
        reset.draft["modules"],
        anima_core::settings::onboarding_module_preset("quiet")
    );
    assert!(reset.draft.get("ttsVoiceId").is_none());
    handle.commit_starter("aria", "").await.unwrap();
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert!(!speech.enabled);
    assert_eq!(speech.voice, "airi_aria");
    assert!(speech.active_model.is_empty());
    assert!(handle
        .settings::<HearingSettings>()
        .await
        .unwrap()
        .active_model
        .is_empty());
    runtime.shutdown().await.unwrap();
    let raw = stored(&paths, OnboardingSettings::KEY);
    for key in removed {
        assert!(raw["onboarding/v3-draft"].get(key).is_none(), "{key}");
    }
}

#[tokio::test]
async fn approved_chat_window_settings_use_the_profile_database_without_inventing_coordinates() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let fresh = handle.settings::<ChatWindowSettings>().await.unwrap();
    assert_eq!(fresh.mode, ChatWindowMode::Floating);
    assert_eq!(fresh.placement, ChatWindowPlacement::Attached);
    assert!(fresh.pinned);
    assert!(!fresh.danmaku);
    assert_eq!(
        (fresh.floating.width, fresh.floating.height),
        (520.0, 640.0)
    );
    assert_eq!((fresh.floating.x, fresh.floating.y), (None, None));
    assert!(fresh.floating.attached_offset.is_none());
    assert!(handle
        .saved_settings::<ChatWindowSettings>()
        .await
        .unwrap()
        .is_none());
    seed(
        &paths,
        ChatWindowSettings::KEY,
        &json!({
            "floating": {"width": 540.0, "height": 650.0, "futurePlacement": "safe"},
            "futureWindowOption": 9
        })
        .to_string(),
        0,
    );
    handle
        .update::<ChatWindowSettings>(|window| {
            window.mode = ChatWindowMode::Legacy;
            window.placement = ChatWindowPlacement::Free;
            window.floating.width = 620.0;
            window.danmaku = true;
        })
        .await
        .unwrap();
    let persisted = stored(&paths, ChatWindowSettings::KEY);
    assert_eq!(persisted["mode"], "legacy");
    assert_eq!(persisted["floating"]["width"], 620.0);
    assert_eq!(persisted["floating"]["height"], 650.0);
    assert_eq!(persisted["floating"]["futurePlacement"], "safe");
    assert_eq!(persisted["futureWindowOption"], 9);
    assert!(persisted["floating"].get("x").is_none());
    assert!(persisted["floating"].get("y").is_none());
    assert!(raw(&paths, ControlStripSettings::KEY).is_none());
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = open(&paths).await;
    let saved = reopened
        .handle()
        .saved_settings::<ChatWindowSettings>()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.mode, ChatWindowMode::Legacy);
    assert_eq!(saved.placement, ChatWindowPlacement::Free);
    assert!(saved.danmaku);
    assert_eq!(
        (saved.floating.width, saved.floating.height),
        (620.0, 650.0)
    );
    assert_eq!((saved.floating.x, saved.floating.y), (None, None));
    reopened.shutdown().await.unwrap();
}
