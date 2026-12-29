// SPDX-License-Identifier: MIT

use anima_core::settings::{
    AudioDeviceSettings, CaptionsSettings, CardsSettings, ChatProviderSettings, ChatSettings,
    ConsciousnessSettings, ControlStripSettings, DatingSimSettings, FactorioSettings,
    GeneralSettings, HearingSettings, Live2dSettings, MmdSettings, OnboardingSettings,
    PositioningSettings, SettingsSection, SpeechSettings, SpineSettings, StageModelSettings,
    StageWindowSettings, ThemeSettings, UserProfileSettings, VisionSettings,
};
use anima_core::CoreEvent;
use anima_runtime::settings::{
    ChatWindowSettings, ModelFavoritesSettings, PublicSection, SettingsError, VoiceDesignsSettings,
};
use anima_runtime::transfer::{ImportDecision, TransferError};
use anima_runtime::{AppEvent, ProfilePaths, Runtime, RuntimeHandle};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fmt::Debug;
use tempfile::TempDir;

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

fn seed(paths: &ProfilePaths, key: &str, value: &str) {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, 0)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![key, value],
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

#[tokio::test]
async fn settings_change_event_names_section_without_embedding_values() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    handle
        .update::<CaptionsSettings>(|captions| captions.enabled = !captions.enabled)
        .await
        .unwrap();
    let key = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if let AppEvent::Core(CoreEvent::SettingsChanged { key }) = events.recv().await.unwrap()
            {
                return key;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(key, CaptionsSettings::KEY);
    let value = serde_json::to_value(CoreEvent::SettingsChanged { key }).unwrap();
    assert_eq!(value["type"], "settings-changed");
    assert_eq!(value["key"], "settings/captions");
    assert!(value.get("settings").is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn typed_general_update_drops_unknown_incoming_fields() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let incoming = json!({
        "language": "ja",
        "futureField": "must-not-be-persisted"
    });
    let typed: GeneralSettings = serde_json::from_value(incoming).unwrap();
    assert!(!serde_json::to_string(&typed)
        .unwrap()
        .contains("futureField"));
    handle
        .update::<GeneralSettings>(move |general| general.language = typed.language)
        .await
        .unwrap();
    let persisted = stored(&paths, GeneralSettings::KEY);
    assert_eq!(persisted["language"], "ja");
    assert!(persisted.get("futureField").is_none());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn control_strip_favorites_survive_partial_updates() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    handle
        .update::<ControlStripSettings>(|strip| {
            strip
                .avatar_favorites_by_char
                .insert("card-a".into(), vec!["model-1".into(), "model-2".into()]);
            strip.voice_favorites = vec![
                "provider:voice-1".into(),
                "provider:voice-2".into(),
                "provider:voice-3".into(),
            ];
            strip.character_favorites_global =
                vec!["card-a".into(), "card-b".into(), "card-c".into()];
        })
        .await
        .unwrap();
    handle
        .update::<ControlStripSettings>(|strip| strip.collapsed = true)
        .await
        .unwrap();
    let strip = handle.settings::<ControlStripSettings>().await.unwrap();
    assert_eq!(
        strip.avatar_favorites_by_char.get("card-a").unwrap(),
        &vec!["model-1".to_string(), "model-2".to_string()]
    );
    assert_eq!(
        strip.voice_favorites,
        vec!["provider:voice-1", "provider:voice-2", "provider:voice-3"]
    );
    assert_eq!(
        strip.character_favorites_global,
        vec!["card-a", "card-b", "card-c"]
    );
    assert!(strip.collapsed);
    runtime.shutdown().await.unwrap();
}

async fn assert_public_round_trip<S: PublicSection + PartialEq + Debug>(handle: &RuntimeHandle) {
    let _ = handle.settings::<S>().await.unwrap();
    let saved = handle.update::<S>(|_| {}).await.unwrap();
    assert_eq!(handle.settings::<S>().await.unwrap(), saved);
    assert!(handle.saved_settings::<S>().await.unwrap().is_some());
}

#[tokio::test]
async fn registered_public_sections_are_unique_and_each_round_trips() {
    fn assert_public<S: PublicSection>() {}
    assert_public::<GeneralSettings>();
    assert_public::<ChatSettings>();
    assert_public::<ThemeSettings>();
    assert_public::<ControlStripSettings>();
    assert_public::<CardsSettings>();
    assert_public::<StageModelSettings>();
    assert_public::<CaptionsSettings>();
    assert_public::<StageWindowSettings>();
    assert_public::<PositioningSettings>();
    assert_public::<SpineSettings>();
    assert_public::<MmdSettings>();
    assert_public::<Live2dSettings>();
    assert_public::<AudioDeviceSettings>();
    assert_public::<UserProfileSettings>();
    assert_public::<ConsciousnessSettings>();
    assert_public::<ChatProviderSettings>();
    assert_public::<DatingSimSettings>();
    assert_public::<FactorioSettings>();
    assert_public::<ChatWindowSettings>();
    assert_public::<SpeechSettings>();
    assert_public::<HearingSettings>();
    assert_public::<VisionSettings>();
    assert_public::<OnboardingSettings>();
    assert_public::<VoiceDesignsSettings>();
    assert_public::<ModelFavoritesSettings>();

    let keys = [
        GeneralSettings::KEY,
        ChatSettings::KEY,
        ThemeSettings::KEY,
        ControlStripSettings::KEY,
        CardsSettings::KEY,
        StageModelSettings::KEY,
        CaptionsSettings::KEY,
        StageWindowSettings::KEY,
        PositioningSettings::KEY,
        SpineSettings::KEY,
        MmdSettings::KEY,
        Live2dSettings::KEY,
        AudioDeviceSettings::KEY,
        UserProfileSettings::KEY,
        ConsciousnessSettings::KEY,
        ChatProviderSettings::KEY,
        DatingSimSettings::KEY,
        FactorioSettings::KEY,
        ChatWindowSettings::KEY,
        SpeechSettings::KEY,
        HearingSettings::KEY,
        VisionSettings::KEY,
        OnboardingSettings::KEY,
        VoiceDesignsSettings::KEY,
        ModelFavoritesSettings::KEY,
    ];
    let unique: BTreeSet<&&str> = keys.iter().collect();
    assert_eq!(unique.len(), keys.len());
    assert!(!keys.contains(&"local-llm"));
    assert!(!keys.contains(&""));

    let (_directory, paths) = profile();
    let stale = [
        "settings/active-provider",
        "settings/active-chat",
        "settings/activeProvider",
        "settings/faculties",
        "settings/backup",
    ];
    let retired = json!({"activeProvider":"wrong-account", "activeModel":"wrong-model"});
    let repo = anima_store::SettingsRepo::new(
        anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
    );
    for key in stale {
        repo.set(key, &retired).unwrap();
    }
    repo.set(
        "settings/chat-provider",
        &json!({"activeProvider":"chosen", "activeModel":"original"}),
    )
    .unwrap();
    const PRIVATE: &str = "private-unprojected-preference";
    repo.set(
        "settings/discord",
        &json!({"enabled":true, "token":PRIVATE}),
    )
    .unwrap();
    repo.set(
        "settings/mcp",
        &json!({"demo":{
            "command":"echo", "enabled":true, "args":["--token", PRIVATE],
            "env":{"API_KEY":PRIVATE}, "headers":{"Authorization":PRIVATE}
        }}),
    )
    .unwrap();
    drop(repo);
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let selected = handle.settings::<ChatProviderSettings>().await.unwrap();
    assert_eq!(selected.active_provider, "chosen");
    assert_eq!(selected.active_model, "original");
    assert_public_round_trip::<GeneralSettings>(&handle).await;
    assert_public_round_trip::<ChatSettings>(&handle).await;
    assert_public_round_trip::<ThemeSettings>(&handle).await;
    assert_public_round_trip::<ControlStripSettings>(&handle).await;
    assert_public_round_trip::<CardsSettings>(&handle).await;
    assert_public_round_trip::<StageModelSettings>(&handle).await;
    assert_public_round_trip::<CaptionsSettings>(&handle).await;
    assert_public_round_trip::<StageWindowSettings>(&handle).await;
    assert_public_round_trip::<PositioningSettings>(&handle).await;
    assert_public_round_trip::<SpineSettings>(&handle).await;
    assert_public_round_trip::<MmdSettings>(&handle).await;
    assert_public_round_trip::<Live2dSettings>(&handle).await;
    assert_public_round_trip::<AudioDeviceSettings>(&handle).await;
    assert_public_round_trip::<UserProfileSettings>(&handle).await;
    assert_public_round_trip::<ConsciousnessSettings>(&handle).await;
    assert_public_round_trip::<ChatProviderSettings>(&handle).await;
    assert_public_round_trip::<DatingSimSettings>(&handle).await;
    assert_public_round_trip::<FactorioSettings>(&handle).await;
    assert_public_round_trip::<ChatWindowSettings>(&handle).await;
    assert_public_round_trip::<SpeechSettings>(&handle).await;
    assert_public_round_trip::<HearingSettings>(&handle).await;
    assert_public_round_trip::<VisionSettings>(&handle).await;
    assert_public_round_trip::<OnboardingSettings>(&handle).await;
    assert_public_round_trip::<VoiceDesignsSettings>(&handle).await;
    assert_public_round_trip::<ModelFavoritesSettings>(&handle).await;
    handle
        .update::<ChatProviderSettings>(|chat| {
            chat.active_provider = "work".into();
            chat.active_model = "current".into();
        })
        .await
        .unwrap();
    let discord = handle.discord_settings().await.unwrap();
    let peers = handle.mcp_peers().await.unwrap();
    assert!(discord.enabled && discord.has_token);
    assert!(
        matches!(peers.as_slice(), [peer] if peer.name == "demo" && peer.enabled && peer.has_secrets)
    );
    assert!(!format!("{discord:?} {peers:?}").contains(PRIVATE));
    runtime.shutdown().await.unwrap();
    for key in ["settings/chat-provider", "settings/consciousness"] {
        let row = stored(&paths, key);
        assert_eq!(row["activeProvider"], "work");
        assert_eq!(row["activeModel"], "current");
    }
    for key in stale {
        assert_eq!(stored(&paths, key), retired);
    }
    assert!(stored(&paths, "settings/discord")["token"] == PRIVATE);
    assert!(stored(&paths, "settings/mcp")["demo"]["env"]["API_KEY"] == PRIVATE);
}

#[tokio::test]
async fn module_settings_round_trip_and_omit_ephemeral_fields() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let speech = handle
        .update::<SpeechSettings>(|speech| {
            speech.active_provider = "piper".into();
            speech.voice = "aria".into();
            speech.pitch = 1.5;
            speech.rate = 0.8;
            speech.language = "ja-JP".into();
        })
        .await
        .unwrap();
    assert_eq!(speech.active_provider, "piper");
    assert_eq!(speech.voice, "aria");
    assert_eq!(speech.pitch, 1.5);
    assert_eq!(speech.rate, 0.8);
    assert_eq!(speech.language, "ja-JP");
    let persisted = stored(&paths, SpeechSettings::KEY);
    assert_eq!(persisted["activeProvider"], "piper");
    assert_eq!(persisted["voice"], "aria");
    assert!(persisted.get("lastHeartbeat").is_none());
    assert!(persisted.get("micOwner").is_none());

    let consciousness = handle
        .update::<ConsciousnessSettings>(|selection| {
            selection.active_provider = "openai-compatible".into();
            selection.active_model = "chat-x".into();
            selection.active_custom_model = "custom-llm".into();
        })
        .await
        .unwrap();
    assert_eq!(consciousness.active_provider, "openai-compatible");
    assert_eq!(consciousness.active_model, "chat-x");
    assert_eq!(consciousness.active_custom_model, "custom-llm");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn fresh_hearing_and_vision_modules_materialize_empty_object_options() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let hearing = handle.settings::<HearingSettings>().await.unwrap();
    assert_eq!(hearing.speech_provider_settings, json!({}));
    assert_eq!(hearing.transcription_provider_settings, json!({}));
    let vision = handle.settings::<VisionSettings>().await.unwrap();
    assert_eq!(vision.active_advanced, json!({}));

    let hearing = handle
        .update::<HearingSettings>(|hearing| hearing.vad_threshold = 0.8)
        .await
        .unwrap();
    let vision = handle
        .update::<VisionSettings>(|vision| vision.context_window = 3)
        .await
        .unwrap();
    assert_eq!(hearing.speech_provider_settings, json!({}));
    assert_eq!(hearing.transcription_provider_settings, json!({}));
    assert_eq!(hearing.vad_threshold, 0.8);
    assert_eq!(vision.active_advanced, json!({}));
    assert_eq!(vision.context_window, 3);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn hearing_and_vision_normalize_null_objects_without_touching_other_sections() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    handle
        .update::<ChatSettings>(|chat| chat.stream_idle_timeout_ms = 123_456)
        .await
        .unwrap();
    seed(
        &paths,
        HearingSettings::KEY,
        &json!({
            "speechProviderSettings": null,
            "transcriptionProviderSettings": {"engine": "whisper"},
            "activeAdvanced": "keep",
            "other": null
        })
        .to_string(),
    );
    seed(&paths, VisionSettings::KEY, &json!({}).to_string());
    let hearing = handle.settings::<HearingSettings>().await.unwrap();
    assert_eq!(hearing.speech_provider_settings, json!({}));
    assert_eq!(
        hearing.transcription_provider_settings,
        json!({"engine": "whisper"})
    );
    let vision = handle.settings::<VisionSettings>().await.unwrap();
    assert_eq!(vision.active_advanced, json!({}));
    let chat = handle.settings::<ChatSettings>().await.unwrap();
    assert_eq!(chat.stream_idle_timeout_ms, 123_456);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn typed_module_settings_reject_invalid_values_and_leave_storage_unchanged() {
    assert!(serde_json::from_value::<SpeechSettings>(json!({"rate": "fast"})).is_err());
    assert!(serde_json::from_value::<HearingSettings>(json!({"autoSendDelay": "soon"})).is_err());
    assert!(serde_json::from_value::<VisionSettings>(json!({"contextWindow": "many"})).is_err());
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    // The typed editors cannot submit string-valued numbers. A user-confirmed
    // restore is the real boundary where such values can enter the profile.
    let archive = |rows: &Value| {
        let manifest = br#"{"format":"airi-vault","version":1,"includes_secrets":false,"domains":["settings"]}"#;
        let body = serde_json::to_vec(rows).unwrap();
        anima_core::vault::zip_stored(&[
            ("manifest.json", manifest),
            ("settings/settings.json", &body),
        ])
        .unwrap()
    };
    let modules = json!([
        {"key":"settings/consciousness", "value":{"activeModel":"reviewed"}},
        {"key":"settings/speech", "value":{"rate":1.25}},
        {"key":"settings/hearing", "value":{"autoSendDelay":1250}},
        {"key":"settings/vision", "value":{"contextWindow":4}},
    ]);
    let assert_absent = || {
        for key in [
            ConsciousnessSettings::KEY,
            SpeechSettings::KEY,
            HearingSettings::KEY,
            VisionSettings::KEY,
        ] {
            assert!(
                raw(&paths, key).is_none(),
                "unapproved or invalid restore wrote {key}"
            );
        }
    };
    let route = handle.voice_route().unwrap();
    let inspection = handle.inspect_vault(archive(&modules)).await.unwrap();
    assert_absent();
    assert!(handle
        .apply_vault(inspection, ImportDecision::Cancel)
        .await
        .unwrap()
        .is_none());
    assert_absent();
    for (index, field, invalid) in [
        (1_usize, "rate", "fast"),
        (2, "autoSendDelay", "soon"),
        (3, "contextWindow", "many"),
    ] {
        let mut rows = modules.clone();
        rows[index]["value"][field] = json!(invalid);
        let review = handle.inspect_vault(archive(&rows)).await.unwrap();
        assert!(matches!(
            handle.apply_vault(review, ImportDecision::Confirm).await,
            Err(TransferError::InvalidArchive)
        ));
        assert_absent();
        assert!(!route.output_changed());
    }
    let inspection = handle.inspect_vault(archive(&modules)).await.unwrap();
    handle
        .apply_vault(inspection, ImportDecision::Confirm)
        .await
        .unwrap()
        .unwrap();
    assert!(route.output_changed());
    assert_eq!(
        handle
            .settings::<ConsciousnessSettings>()
            .await
            .unwrap()
            .active_model,
        "reviewed"
    );
    assert_eq!(
        handle.settings::<SpeechSettings>().await.unwrap().rate,
        1.25
    );
    assert_eq!(
        handle
            .settings::<HearingSettings>()
            .await
            .unwrap()
            .auto_send_delay,
        1250
    );
    assert_eq!(
        handle
            .settings::<VisionSettings>()
            .await
            .unwrap()
            .context_window,
        4
    );
    handle
        .update::<SpeechSettings>(|speech| speech.rate = 0.8)
        .await
        .unwrap();
    let original = raw(&paths, SpeechSettings::KEY);
    let error = handle
        .update::<SpeechSettings>(|speech| speech.rate = f64::NAN)
        .await
        .unwrap_err();
    assert!(matches!(error, SettingsError::Invalid));
    assert_eq!(raw(&paths, SpeechSettings::KEY), original);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn settings_writes_before_observation_are_visible_when_observation_starts() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    handle
        .update::<GeneralSettings>(|general| {
            general.language = "ja".into();
            general.disable_transitions = false;
        })
        .await
        .unwrap();
    let _session = handle.create_session("other").await.unwrap();
    let mut events = handle.subscribe();
    let initial = handle.settings::<GeneralSettings>().await.unwrap();
    assert_eq!(initial.language, "ja");
    assert!(!initial.disable_transitions);
    handle
        .update::<GeneralSettings>(|general| general.autostart = true)
        .await
        .unwrap();
    let independent = handle.settings::<GeneralSettings>().await.unwrap();
    assert_eq!(independent.language, "ja");
    assert!(!independent.disable_transitions);
    assert!(independent.autostart);
    handle
        .update::<GeneralSettings>(|general| general.disable_transitions = true)
        .await
        .unwrap();
    for _ in 0..2 {
        let key = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let AppEvent::Core(CoreEvent::SettingsChanged { key }) =
                    events.recv().await.unwrap()
                {
                    return key;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(key, GeneralSettings::KEY);
    }
    let after = handle.settings::<GeneralSettings>().await.unwrap();
    assert_eq!(after.language, "ja");
    assert!(after.disable_transitions);
    assert!(after.autostart);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn lagged_settings_subscribers_signal_resync_and_reread_authority() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();
    let mut events = handle.subscribe();
    for _ in 0..300 {
        handle
            .update::<ThemeSettings>(|theme| theme.dark = !theme.dark)
            .await
            .unwrap();
    }
    let lagged = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            match events.recv().await {
                Ok(AppEvent::CoreResyncRequired) => return true,
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => return true,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return false,
            }
        }
    })
    .await
    .unwrap();
    assert!(
        lagged,
        "overflowing settings notifications must signal resync"
    );
    let theme = handle.settings::<ThemeSettings>().await.unwrap();
    assert!(theme.dark);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn cards_setting_round_trips_active_card_id_without_touching_client_profile() {
    let (_directory, paths) = profile();
    let (client_directory, client_paths) = profile();
    let client = open(&client_paths).await;
    client
        .handle()
        .update::<CardsSettings>(|cards| cards.active_card_id = "client-hero".into())
        .await
        .unwrap();
    client.shutdown().await.unwrap();
    drop(client);

    let runtime = open(&paths).await;
    let handle = runtime.handle();
    handle
        .update::<CardsSettings>(|cards| cards.active_card_id = "hero".into())
        .await
        .unwrap();
    assert_eq!(stored(&paths, CardsSettings::KEY)["activeCardId"], "hero");
    assert_eq!(
        stored(&client_paths, CardsSettings::KEY)["activeCardId"],
        "client-hero"
    );
    runtime.shutdown().await.unwrap();
    drop(runtime);

    let reopened = open(&paths).await;
    assert_eq!(
        reopened
            .handle()
            .settings::<CardsSettings>()
            .await
            .unwrap()
            .active_card_id,
        "hero"
    );
    reopened
        .handle()
        .update::<CardsSettings>(|cards| cards.active_card_id = "daemon-hero".into())
        .await
        .unwrap();
    assert_eq!(
        stored(&paths, CardsSettings::KEY)["activeCardId"],
        "daemon-hero"
    );
    assert_eq!(
        stored(&client_paths, CardsSettings::KEY)["activeCardId"],
        "client-hero"
    );
    reopened.shutdown().await.unwrap();
    drop(reopened);

    let reopened_again = open(&paths).await;
    assert_eq!(
        reopened_again
            .handle()
            .settings::<CardsSettings>()
            .await
            .unwrap()
            .active_card_id,
        "daemon-hero"
    );
    assert_eq!(
        stored(&client_paths, CardsSettings::KEY)["activeCardId"],
        "client-hero"
    );
    reopened_again.shutdown().await.unwrap();
    drop(client_directory);
}
