// SPDX-License-Identifier: MIT
//! Durable first-run commits against disposable, real SQLite profiles.

use anima_core::cards::{
    parse_card_json, AiriScreenWatchingDeliveryMode, AiriScreenWatchingVlmTier, CardSpec,
    CharacterCard,
};
use anima_core::settings::{
    HearingSettings, SpeechSettings, UserProfileSettings, VisionSettings, VisionStrategy,
};
use anima_runtime::engines::MANAGED_WHISPER_MODEL;
use anima_runtime::onboarding::{
    starter_without_body, OnboardingError, OnboardingState, StarterReview,
};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use rusqlite::{params, Connection, OptionalExtension};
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

fn settings_snapshot(connection: &Connection) -> Vec<(String, String, i64)> {
    connection
        .prepare("SELECT key, value, updated_at FROM settings ORDER BY key")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn card_count(connection: &Connection) -> i64 {
    connection
        .query_row("SELECT count(*) FROM cards", [], |row| row.get(0))
        .unwrap()
}

fn stored_card(connection: &Connection, id: &str) -> (CharacterCard, Value) {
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

async fn close(runtime: Runtime) {
    runtime.shutdown().await.unwrap();
    drop(runtime);
}

#[tokio::test]
async fn selected_personas_preferences_and_active_identity_survive_reopen() {
    let personas = [
        (
            "default",
            "ReLU",
            "preset-live2d-2",
            "playful, energetic, and slightly clumsy kitten-girl",
            "Good morning, Ada! Nya~ I've been waiting for the screen to light up. Did you sleep well?",
        ),
        (
            "aria",
            "Dr. Aria",
            "preset-vrm-1",
            "Analytical, eccentric, and fiercely intelligent",
            "Monitoring signal drift... Ah, you've returned. Ready for another session of intellectual entropy?",
        ),
        (
            "lupin",
            "Lupin",
            "preset-vrm-2",
            "Stoic, instinctual, and deeply loyal",
            "[nods] I've been watching the perimeter. All is secure, Ada.",
        ),
    ];
    for (starter, name, vessel, personality, greeting) in personas {
        let (_directory, paths) = profile();
        seed(
            &paths,
            json!({
                "onboarding/v3-draft": {
                    "userName": " Ada ",
                    "llmProvider": "chosen-provider",
                    "llmModel": "chosen-model",
                    "llmApiKey": "fixture-only-write-only-secret",
                    "themeMode": " light ",
                    "themeHue": 178.25,
                    "language": " fr ",
                    "ttsProvider": "explicit-speech",
                    "ttsModel": "speech-model",
                    "ttsVoiceId": "chosen-voice",
                    "sttProvider": "explicit-hearing",
                    "sttModel": "hearing-model",
                    "pacingPreset": "deep",
                    "modules": {"thinking": true, "speech": false, "tools": true},
                    "toolTerminalEnabled": true,
                    "allowedTools": ["untrusted-tool"],
                    "document": {"system_prompt": "untrusted-tool", "allowedTools": ["untrusted-tool"]}
                },
                "onboarding/v3-skipped": true,
                "futureSibling": {"retain": 7}
            }),
        );
        {
            let repo = SettingsRepo::new(database(&paths));
            repo.set("settings/theme", &json!({"dark": true, "hue": 45, "hueDynamic": true, "chromaMultiplier": 0.7, "futureTheme": 19}))
                .unwrap();
            repo.set(
                "settings/general",
                &json!({"language": "en", "disableTransitions": false}),
            )
            .unwrap();
            repo.set("settings/speech", &json!({"outputVolume": 0.23}))
                .unwrap();
            repo.set(
                "settings/consciousness",
                &json!({"activeCustomModel": "obsolete-custom-model"}),
            )
            .unwrap();
        }
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        assert_eq!(
            handle.onboarding_state().await.unwrap(),
            OnboardingState::Skipped
        );
        let id = handle.commit_starter(starter, "").await.unwrap();
        assert_eq!(
            handle.onboarding_state().await.unwrap(),
            OnboardingState::Completed
        );
        assert_eq!(handle.commit_starter(starter, "").await.unwrap(), id);
        close(runtime).await;

        {
            let connection = connection(&paths);
            assert_eq!(card_count(&connection), 1);
            let (card, document) = stored_card(&connection, &id);
            assert_eq!(card.spec, CardSpec::V3);
            assert_eq!(card.spec_version.as_deref(), Some("3.0"));
            assert_eq!(card.name(), name);
            assert_eq!(card.nickname(), Some(name));
            assert!(card.data.personality.contains(personality));
            assert_eq!(card.data.first_mes, greeting);
            assert_eq!(card.data.alternate_greetings.len(), 2);
            assert!(!card.data.description.is_empty());
            assert!(!card.data.system_prompt.is_empty());
            assert!(!card.data.mes_example.is_empty());
            assert_eq!(card.data.creator, "Anima Onboarding");
            assert_eq!(card.data.tags, ["starter", starter]);
            let airi = &document["data"]["extensions"]["airi"];
            assert_eq!(airi["modules"]["displayModelId"], vessel);
            assert_eq!(airi["active_state"]["displayModelId"], vessel);
            assert_eq!(
                airi["modules"]["consciousness"],
                json!({"provider": "chosen-provider", "model": "chosen-model"})
            );
            assert_eq!(airi["generation"]["provider"], "chosen-provider");
            assert_eq!(airi["generation"]["model"], "chosen-model");
            assert_eq!(airi["generation"]["enabled"], true);
            assert_eq!(airi["generation"]["known"], json!({"allowedTools": []}));
            assert_eq!(
                airi["acting"]["pacing"],
                json!({"enabled": true, "pacingProfile": "deep_cot", "dynamicAsidesEnabled": true})
            );
            assert!(!document.to_string().contains("untrusted-tool"));
            assert!(!document
                .to_string()
                .contains("fixture-only-write-only-secret"));
            let onboarding = section(&connection, "settings/onboarding").unwrap();
            assert_eq!(onboarding["onboarding/v3-completed"], true);
            assert_eq!(onboarding["onboarding/v3-skipped"], false);
            assert_eq!(onboarding["futureSibling"]["retain"], 7);
            assert_eq!(
                onboarding["onboarding/v3-draft"]["modules"]["speech"],
                false
            );
            assert!(onboarding["onboarding/v3-draft"].get("llmApiKey").is_none());
            assert_eq!(
                section(&connection, "settings/cards").unwrap()["activeCardId"],
                id
            );
            let selection = section(&connection, "settings/chat-provider").unwrap();
            assert_eq!(selection["activeProvider"], "chosen-provider");
            assert_eq!(selection["activeModel"], "chosen-model");
            let consciousness = section(&connection, "settings/consciousness").unwrap();
            assert_eq!(consciousness["activeProvider"], "chosen-provider");
            assert_eq!(consciousness["activeModel"], "chosen-model");
            assert_eq!(consciousness["activeCustomModel"], "");
            let theme = section(&connection, "settings/theme").unwrap();
            assert_eq!(theme["dark"], false);
            assert_eq!(theme["hue"], 178.25);
            assert_eq!(theme["hueDynamic"], false);
            assert_eq!(theme["chromaMultiplier"], 0.7);
            assert_eq!(theme["futureTheme"], 19);
            let general = section(&connection, "settings/general").unwrap();
            assert_eq!(general["language"], "fr");
            assert_eq!(general["disableTransitions"], false);
            let speech = section(&connection, "settings/speech").unwrap();
            assert_eq!(speech["activeProvider"], "explicit-speech");
            assert_eq!(speech["activeModel"], "speech-model");
            assert_eq!(speech["voice"], "chosen-voice");
            assert_eq!(speech["outputVolume"], 0.23);
            assert_eq!(
                speech["enabled"], false,
                "a disabled speech module cannot start automatic playback"
            );
            let hearing = section(&connection, "settings/hearing").unwrap();
            assert_eq!(hearing["activeProvider"], "explicit-hearing");
            assert_eq!(hearing["activeModel"], "hearing-model");
            assert!(section(&connection, "settings/mcp").is_none());
        }
        let reopened = Runtime::open(paths.clone()).unwrap();
        assert_eq!(
            reopened.handle().onboarding_state().await.unwrap(),
            OnboardingState::Completed
        );
        assert_eq!(
            reopened
                .handle()
                .commit_starter(starter, name)
                .await
                .unwrap(),
            id
        );
        close(reopened).await;
        assert_eq!(card_count(&connection(&paths)), 1);
    }
}

#[tokio::test]
async fn absent_or_invalid_setup_hue_keeps_the_saved_dynamic_palette() {
    for draft in [
        json!({}),
        json!({"themeHue": -0.01}),
        json!({"themeHue": 360}),
        json!({"themeHue": "125"}),
    ] {
        let (_directory, paths) = profile();
        seed(&paths, json!({"onboarding/v3-draft": draft}));
        let saved = json!({"hue": 42.125, "hueDynamic": true, "future": 9});
        SettingsRepo::new(database(&paths))
            .set("settings/theme", &saved)
            .unwrap();
        let runtime = Runtime::open(paths.clone()).unwrap();
        runtime
            .handle()
            .commit_starter("default", "")
            .await
            .unwrap();
        close(runtime).await;
        assert_eq!(
            section(&connection(&paths), "settings/theme").unwrap(),
            saved
        );
    }
}

#[tokio::test]
async fn restored_accent_cannot_repair_a_malformed_theme_by_overwriting_it() {
    let (_directory, paths) = profile();
    let invalid = json!({"hue": "invalid", "hueDynamic": true, "dark": false, "future": 9});
    SettingsRepo::new(database(&paths))
        .set("settings/theme", &invalid)
        .unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime
        .handle()
        .save_onboarding_draft(serde_json::Map::from_iter([
            ("currentStep".into(), json!("finale")),
            ("themeHue".into(), json!(192.625)),
        ]))
        .await
        .unwrap();
    close(runtime).await;
    let before = settings_snapshot(&connection(&paths));
    let reopened = Runtime::open(paths.clone()).unwrap();
    let handle = reopened.handle();
    assert_eq!(
        handle.onboarding_for_setup().await.unwrap().draft["themeHue"],
        192.625
    );
    assert!(matches!(
        handle.commit_starter("lupin", "").await,
        Err(OnboardingError::Store)
    ));
    assert_eq!(
        handle.onboarding_state().await.unwrap(),
        OnboardingState::Required
    );
    close(reopened).await;
    let db = connection(&paths);
    assert_eq!(section(&db, "settings/theme").unwrap(), invalid);
    assert_eq!(settings_snapshot(&db), before);
    assert_eq!(card_count(&db), 0);
}

#[tokio::test]
async fn launch_never_inherits_a_virtual_selector_as_a_provider_voice_after_reopen() {
    let virtual_provider = "virtual-audio-studio";
    let direct = "openai-audio-speech";
    for (previous, voice, draft, provider, expected) in [
        (
            virtual_provider,
            "private-id",
            json!({"ttsProvider":direct, "ttsVoiceId":""}),
            direct,
            "",
        ),
        (
            virtual_provider,
            "private-id",
            json!({"ttsProvider":direct}),
            direct,
            "",
        ),
        (
            " virtual-audio-studio:* ",
            "private-id",
            json!({"speechProvider":"openai-audio-speech:work"}),
            "openai-audio-speech:work",
            "",
        ),
        (
            virtual_provider,
            "private-id",
            json!({"ttsProvider":direct, "ttsVoiceId":" alloy "}),
            direct,
            "alloy",
        ),
        (
            virtual_provider,
            "private-id",
            json!({"ttsProvider":"kokoro-local", "ttsVoiceId":""}),
            "kokoro-local",
            "af_sarah",
        ),
        (
            virtual_provider,
            "private-id",
            json!({"ttsProvider":virtual_provider}),
            virtual_provider,
            "private-id",
        ),
        (
            direct,
            "alloy",
            json!({"ttsProvider":direct, "ttsVoiceId":""}),
            direct,
            "alloy",
        ),
        (
            "openai-audio-speech:private",
            "previous-account-voice",
            json!({"ttsProvider":"openai-audio-speech:work"}),
            "openai-audio-speech:work",
            "",
        ),
        (
            "kokoro-local",
            "af_nicole",
            json!({"ttsProvider":direct}),
            direct,
            "",
        ),
    ] {
        let (_directory, paths) = profile();
        seed(&paths, json!({"onboarding/v3-draft":draft}));
        let profiles = json!([{"id":"private-id", "name":"Pet", "baseProvider":"piper-local:reader",
            "baseVoice":"local-voice", "effects":{"preserved":true}}]);
        SettingsRepo::new(database(&paths)).set("settings/speech", &json!({
            "activeProvider":previous, "voice":voice, "voiceProfiles":profiles, "enabled":false
        })).unwrap();
        let runtime = Runtime::open(paths.clone()).unwrap();
        let old = runtime.handle().voice_route().unwrap();
        runtime.handle().commit_starter("aria", "").await.unwrap();
        assert!(old.output_changed());
        close(runtime).await;

        let reopened = Runtime::open(paths).unwrap();
        let speech = reopened
            .handle()
            .settings::<SpeechSettings>()
            .await
            .unwrap();
        assert_eq!(speech.active_provider, provider);
        assert_eq!(
            speech.voice, expected,
            "launch from {previous} to {provider}"
        );
        assert_eq!(Value::Array(speech.voice_profiles), profiles);
        assert!(
            !speech.enabled,
            "setup must not force automatic playback on"
        );
        close(reopened).await;
    }
}

#[tokio::test]
async fn malformed_hearing_allows_profile_display_but_launch_cannot_replace_it() {
    let (_directory, paths) = profile();
    let broken = json!({
        "activeProvider":"whisper-local:private", "activeModel":"/private/mine.bin",
        "vadThreshold":"invalid"
    });
    let repo = SettingsRepo::new(database(&paths));
    repo.set("settings/hearing", &broken).unwrap();
    repo.set("settings/user-profile", &json!({"name":"Ada"}))
        .unwrap();
    drop(repo);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let setup = handle.onboarding_for_setup().await.unwrap();
    assert_eq!(setup.draft["userName"], "Ada");
    assert_eq!(setup.draft["sttProvider"], "whisper-local");
    assert!(setup.draft.get("sttModel").is_none());
    assert!(matches!(
        handle.commit_starter("default", "").await,
        Err(OnboardingError::Store)
    ));
    close(runtime).await;
    let db = connection(&paths);
    assert_eq!(section(&db, "settings/hearing"), Some(broken));
    assert_eq!(card_count(&db), 0);
}

#[tokio::test]
async fn untouched_setup_keeps_the_local_hearing_route_after_settings_and_reopen() {
    for (draft, provider, model, custom) in [
        (json!({}), "whisper-local", MANAGED_WHISPER_MODEL, ""),
        (json!({}), "whisper-local:work", "/private/mine.bin", ""),
        (
            json!({"sttProvider":" ", "hearingProvider":" whisper-local:* "}),
            "whisper-local:*",
            "custom",
            "/private/selected.bin",
        ),
    ] {
        let (_directory, paths) = profile();
        seed(&paths, json!({"onboarding/v3-draft":draft}));
        SettingsRepo::new(database(&paths))
            .set(
                "settings/hearing",
                &json!({"autoSendEnabled":false, "vadThreshold":0.37, "future":{"order":73}}),
            )
            .unwrap();
        let runtime = Runtime::open(paths.clone()).unwrap();
        runtime.handle().skip_onboarding().await.unwrap();
        let chosen = runtime
            .handle()
            .update_hearing(Some(Default::default()), move |hearing| {
                hearing.active_provider = provider.into();
                hearing.active_model = model.into();
                hearing.active_custom_model = custom.into();
            })
            .await
            .unwrap();
        close(runtime).await;

        let resumed = Runtime::open(paths.clone()).unwrap();
        let handle = resumed.handle();
        let shown = handle.onboarding_for_setup().await.unwrap();
        assert_eq!(shown.draft["sttProvider"], provider);
        assert!(shown.draft.get("sttModel").is_none());
        assert!(!shown.draft.to_string().contains("/private/"));
        let review = StarterReview::new(&shown.draft, "", None);
        handle
            .save_onboarding_draft(serde_json::Map::from_iter([(
                "currentStep".into(),
                json!("finale"),
            )]))
            .await
            .unwrap();
        let route = handle.voice_route().unwrap();
        handle
            .commit_reviewed_starter("default", "", review)
            .await
            .unwrap();
        assert!(!route.input_changed());
        drop(route);
        drop(handle);
        close(resumed).await;

        let reopened = Runtime::open(paths.clone()).unwrap();
        assert_eq!(
            reopened
                .handle()
                .settings::<HearingSettings>()
                .await
                .unwrap(),
            chosen
        );
        close(reopened).await;
        let db = connection(&paths);
        let hearing = section(&db, "settings/hearing").unwrap();
        assert_eq!(hearing["future"]["order"], 73);
        let setup = section(&db, "settings/onboarding").unwrap();
        let stored = &setup["onboarding/v3-draft"];
        assert_eq!(stored.get("sttProvider"), draft.get("sttProvider"));
        assert!(stored.get("sttModel").is_none());
    }
}

#[tokio::test]
async fn stale_hearing_review_cannot_switch_a_qualified_account_or_replace_an_inherited_model() {
    let (_directory, paths) = profile();
    SettingsRepo::new(database(&paths))
        .set(
            "settings/hearing",
            &json!({"activeProvider":"whisper-local:work", "activeModel":"/private/mine.bin"}),
        )
        .unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let shown = handle.onboarding_for_setup().await.unwrap();
    let review = StarterReview::new(&shown.draft, "", None);
    let route = handle.voice_route().unwrap();
    let replacement = handle
        .update_hearing(
            Some((
                "whisper-local:work".into(),
                "/private/mine.bin".into(),
                String::new(),
            )),
            |hearing| hearing.active_provider = "whisper-local:*".into(),
        )
        .await
        .unwrap();
    assert!(route.input_changed());
    assert!(matches!(
        handle.commit_reviewed_starter("default", "", review).await,
        Err(OnboardingError::ReviewChanged)
    ));
    let latest = handle.onboarding_for_setup().await.unwrap();
    let review = StarterReview::new(&latest.draft, "", None);
    handle
        .save_onboarding_draft(serde_json::Map::from_iter([(
            "sttModel".into(),
            json!(MANAGED_WHISPER_MODEL),
        )]))
        .await
        .unwrap();
    assert!(matches!(
        handle.commit_reviewed_starter("default", "", review).await,
        Err(OnboardingError::ReviewChanged)
    ));
    assert_eq!(
        handle.settings::<HearingSettings>().await.unwrap(),
        replacement
    );
    assert_eq!(card_count(&connection(&paths)), 0);
    let current = handle.onboarding_for_setup().await.unwrap();
    let review = StarterReview::new(&current.draft, "", None);
    handle
        .commit_reviewed_starter("default", "", review)
        .await
        .unwrap();
    let hearing = handle.settings::<HearingSettings>().await.unwrap();
    assert_eq!(hearing.active_provider, "whisper-local:*");
    assert_eq!(hearing.active_model, MANAGED_WHISPER_MODEL);
    close(runtime).await;
}

#[tokio::test]
async fn profile_vision_and_module_choices_are_effective_without_sensor_or_tool_grants() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"onboarding/v3-draft": {
            "userName": " Ada ",
            "userDescription": "Builds audio tools.\nPrefers quiet mornings.",
            "userPrompt": "A person in a blue jacket",
            "subconsciousAsides": false,
            "modules": {"thinking": true, "vision": true, "memory": true, "screen": true, "proactivity": true, "tools": true},
            "visionProvider": "chosen-vlm",
            "visionModel": "vision-model",
            "visionStrategy": "forward",
            "screenWatcherEnabled": true,
            "screenWatcherMode": "bubble-only",
            "screenWatcherTier": "moondream",
            "screenWatcherInterval": 3500,
            "heartbeatsEnabled": true,
            "heartbeatsInterval": 7,
            "operatingScheduleEnabled": true,
            "bedTime": "23:15",
            "wakeUpTime": "08:30",
            "pauseOnAfk": false,
            "heartbeatsContextWindowHistory": true,
            "heartbeatsContextSystemLoad": true,
            "heartbeatsContextUsageMetrics": true,
            "sensorGroundingEnabled": true,
            "memoryShortTermEnabled": false,
            "memoryShortTermWindowSize": 9,
            "memoryShortTermTokenBudget": 1700,
            "memoryLongTermJournalEnabled": true,
            "memoryLifetimeEnabled": false,
            "memoryDreamStateEnabled": false,
            "mcpWebSearchEnabled": true,
            "mcpFilesystemEnabled": true,
            "toolMotionGeneratorEnabled": true
        }}),
    );
    {
        let repo = SettingsRepo::new(database(&paths));
        repo.set(
            "settings/user-profile",
            &json!({"name": "Previous", "voiceProfileId": "keep-voice", "futureProfile": 17}),
        )
        .unwrap();
        repo.set(
            "settings/vision",
            &json!({"contextWindow": 3, "witnessEnabled": false}),
        )
        .unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime
        .handle()
        .commit_starter("aria", "Analyst")
        .await
        .unwrap();
    close(runtime).await;
    let reopened = Runtime::open(paths.clone()).unwrap();
    let handle = reopened.handle();
    let user = handle.settings::<UserProfileSettings>().await.unwrap();
    assert_eq!(user.name, "Ada");
    assert_eq!(
        user.description,
        "Builds audio tools.\nPrefers quiet mornings."
    );
    assert_eq!(user.prompt, "A person in a blue jacket");
    assert_eq!(user.voice_profile_id, "keep-voice");
    let vision = handle.settings::<VisionSettings>().await.unwrap();
    assert_eq!(vision.active_provider, "chosen-vlm");
    assert_eq!(vision.active_model, "vision-model");
    assert_eq!(vision.strategy, VisionStrategy::Forward);
    assert_eq!(vision.context_window, 3);
    assert!(!vision.witness_enabled);
    handle
        .update::<UserProfileSettings>(|profile| profile.name = "Edited after setup".to_owned())
        .await
        .unwrap();
    assert_eq!(
        handle
            .commit_starter("lupin", "Do not replace")
            .await
            .unwrap(),
        id
    );
    assert_eq!(
        handle.settings::<UserProfileSettings>().await.unwrap().name,
        "Edited after setup"
    );
    close(reopened).await;
    let connection = connection(&paths);
    assert_eq!(card_count(&connection), 1);
    assert_eq!(
        section(&connection, "settings/user-profile").unwrap()["futureProfile"],
        17
    );
    let (card, _) = stored_card(&connection, &id);
    let airi = card.airi_extension().unwrap();
    let pacing = airi.acting.as_ref().unwrap().pacing.as_ref().unwrap();
    assert!(pacing.enabled);
    assert_eq!(pacing.dynamic_asides_enabled, Some(false));
    let short_term = airi.short_term_memory.as_ref().unwrap();
    assert!(!short_term.enabled);
    assert_eq!(short_term.window_size, 9.0);
    assert_eq!(short_term.token_budget_per_day, 1700.0);
    assert_eq!(
        airi.text_journal.as_ref().unwrap().inject_journal_context,
        Some(true)
    );
    assert!(!airi.lifetime_memory.as_ref().unwrap().enabled);
    assert!(!airi.dream_state.as_ref().unwrap().enabled);
    assert_eq!(
        airi.dream_state.as_ref().unwrap().inject_dream_context,
        Some(false)
    );
    let heartbeat = airi.heartbeats.as_ref().unwrap();
    assert!(heartbeat.enabled);
    assert_eq!(heartbeat.interval_minutes, 7.0);
    assert_eq!(heartbeat.schedule.start, "08:30");
    assert_eq!(heartbeat.schedule.end, "23:15");
    assert_eq!(heartbeat.pause_when_afk, Some(false));
    let context = heartbeat.context_options.as_ref().unwrap();
    assert!(context.window_history);
    assert!(!context.system_load);
    assert!(!context.usage_metrics);
    let screen = airi.screen_watching.as_ref().unwrap();
    assert!(!screen.enabled);
    assert_eq!(
        screen.delivery_mode,
        Some(AiriScreenWatchingDeliveryMode::BubbleOnly)
    );
    assert_eq!(screen.capture_interval_ms, Some(3500.0));
    assert_eq!(screen.vlm_tier, Some(AiriScreenWatchingVlmTier::Moondream));
    assert_eq!(screen.enable_vlm, Some(false));
    assert!(screen.source_type.is_none());
    assert!(screen.source_id.is_none());
    assert_eq!(
        airi.generation
            .as_ref()
            .unwrap()
            .known
            .as_ref()
            .unwrap()
            .allowed_tools,
        Some(vec![])
    );
    assert!(section(&connection, "settings/audio-device").is_none());
    assert!(section(&connection, "settings/mcp").is_none());
}

#[tokio::test]
async fn disabled_modules_cannot_activate_stale_preferences_or_overwrite_unchosen_profile() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"onboarding/v3-draft": {
            "modules": {"thinking": false, "vision": false, "memory": false, "screen": false, "proactivity": false},
            "subconsciousAsides": true,
            "visionProvider": "stale-vlm",
            "visionModel": "stale-model",
            "visionStrategy": "forward",
            "screenWatcherEnabled": true,
            "screenWatcherMode": "muted",
            "heartbeatsEnabled": true,
            "operatingScheduleEnabled": false,
            "memoryShortTermEnabled": true,
            "memoryLongTermJournalEnabled": true,
            "memoryLifetimeEnabled": true,
            "memoryDreamStateEnabled": true
        }}),
    );
    {
        let repo = SettingsRepo::new(database(&paths));
        repo.set("settings/user-profile", &json!({"name": "Saved person", "description": "Saved bio", "prompt": "Saved prompt", "voiceProfileId": "saved-voice"})).unwrap();
        repo.set("settings/vision", &json!({"activeProvider": "saved-vlm", "activeModel": "saved-model", "strategy": "direct", "witnessEnabled": false})).unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    let setup = runtime.handle().onboarding_for_setup().await.unwrap();
    assert_eq!(setup.draft["userName"], "Saved person");
    assert_eq!(setup.draft["userDescription"], "Saved bio");
    assert_eq!(setup.draft["userPrompt"], "Saved prompt");
    assert!(setup.draft.get("voiceProfileId").is_none());
    let preview = anima_runtime::onboarding::starter_greeting(
        "default",
        setup.draft["userName"].as_str().unwrap(),
    );
    let id = runtime
        .handle()
        .commit_starter("default", "")
        .await
        .unwrap();
    let user = runtime
        .handle()
        .settings::<UserProfileSettings>()
        .await
        .unwrap();
    assert_eq!(user.name, "Saved person");
    assert_eq!(user.description, "Saved bio");
    assert_eq!(user.prompt, "Saved prompt");
    let vision = runtime.handle().settings::<VisionSettings>().await.unwrap();
    assert_eq!(vision.active_provider, "saved-vlm");
    assert_eq!(vision.active_model, "saved-model");
    assert_eq!(vision.strategy, VisionStrategy::Direct);
    assert!(!vision.witness_enabled);
    close(runtime).await;
    let connection = connection(&paths);
    let (card, _) = stored_card(&connection, &id);
    assert!(card
        .data
        .first_mes
        .starts_with("Good morning, Saved person!"));
    assert_eq!(card.data.first_mes, preview);
    let saved = section(&connection, "settings/onboarding").unwrap();
    for key in ["userName", "userDescription", "userPrompt"] {
        assert!(saved["onboarding/v3-draft"].get(key).is_none());
    }
    let airi = card.airi_extension().unwrap();
    let pacing = airi.acting.as_ref().unwrap().pacing.as_ref().unwrap();
    assert!(!pacing.enabled);
    assert_eq!(pacing.dynamic_asides_enabled, Some(false));
    assert!(!airi.short_term_memory.as_ref().unwrap().enabled);
    assert_eq!(
        airi.text_journal.as_ref().unwrap().inject_journal_context,
        Some(false)
    );
    assert!(!airi.lifetime_memory.as_ref().unwrap().enabled);
    assert!(!airi.dream_state.as_ref().unwrap().enabled);
    assert!(!airi.heartbeats.as_ref().unwrap().enabled);
    assert_eq!(airi.heartbeats.as_ref().unwrap().schedule.start, "");
    assert_eq!(airi.heartbeats.as_ref().unwrap().schedule.end, "");
    assert!(!airi.screen_watching.as_ref().unwrap().enabled);
    assert_eq!(
        airi.screen_watching.as_ref().unwrap().delivery_mode,
        Some(AiriScreenWatchingDeliveryMode::Off)
    );
}

#[tokio::test]
async fn migrated_profile_and_greeting_use_the_same_person_after_launch() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"onboarding/v3-draft": {
            "userName":"User", "userDescription":"An observer/manager of this stage."
        }}),
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime
        .handle()
        .commit_starter("default", "")
        .await
        .unwrap();
    close(runtime).await;
    let db = connection(&paths);
    let profile = section(&db, "settings/user-profile").unwrap();
    assert_eq!(profile["name"], "Richy");
    assert!(profile["description"]
        .as_str()
        .unwrap()
        .starts_with("A hands-on, down-to-earth creator"));
    assert!(stored_card(&db, &id)
        .0
        .data
        .first_mes
        .starts_with("Good morning, Richy!"));
}

#[tokio::test]
async fn explicit_empty_profile_bio_and_prompt_clear_only_those_choices() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"onboarding/v3-draft": {"userName": "Ada", "userDescription": "", "userPrompt": ""}}),
    );
    SettingsRepo::new(database(&paths)).set("settings/user-profile", &json!({"name": "Old", "description": "Old bio", "prompt": "Old prompt", "voiceProfileId": "keep-voice"})).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let setup = runtime.handle().onboarding_for_setup().await.unwrap();
    assert_eq!(setup.draft["userName"], "Ada");
    assert_eq!(setup.draft["userDescription"], "");
    assert_eq!(setup.draft["userPrompt"], "");
    runtime
        .handle()
        .commit_starter("default", "")
        .await
        .unwrap();
    close(runtime).await;
    let reopened = Runtime::open(paths).unwrap();
    let user = reopened
        .handle()
        .settings::<UserProfileSettings>()
        .await
        .unwrap();
    assert_eq!(user.name, "Ada");
    assert_eq!(user.description, "");
    assert_eq!(user.prompt, "");
    assert_eq!(user.voice_profile_id, "keep-voice");
    close(reopened).await;
}

#[tokio::test]
async fn launch_cannot_downgrade_a_reviewed_catalog_revision_to_a_same_id_preset() {
    let (_directory, paths) = profile();
    let id = "preset-vrm-1";
    SettingsRepo::new(database(&paths))
        .set(
            "settings/stage-model",
            &json!({"catalog":[{
                "id":id, "name":"Local model", "format":"vrm", "source":"file",
                "file":"/uninstalled/model.vrm", "url":""
            }]}),
        )
        .unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let inventory = handle.model_inventory().await.unwrap();
    let revision = inventory
        .entries
        .iter()
        .find(|entry| entry.id == id)
        .unwrap()
        .target
        .revision();
    handle
        .save_onboarding_draft(serde_json::Map::from_iter([
            ("vesselDisplayModelId".into(), json!(id)),
            ("vesselDisplayModelRevision".into(), json!(revision)),
        ]))
        .await
        .unwrap();
    let shown = handle.onboarding_for_setup().await.unwrap();
    let review = StarterReview::new(&shown.draft, "", Some(id));
    handle
        .save_onboarding_draft(serde_json::Map::from_iter([(
            "vesselDisplayModelRevision".into(),
            Value::Null,
        )]))
        .await
        .unwrap();
    let db = connection(&paths);
    let before = settings_snapshot(&db);
    assert!(matches!(
        handle.commit_reviewed_starter("default", "", review).await,
        Err(OnboardingError::ReviewChanged)
    ));
    assert_eq!(settings_snapshot(&db), before);
    assert_eq!(card_count(&db), 0);
    let latest = handle.onboarding_for_setup().await.unwrap();
    let reviewed = StarterReview::new(&latest.draft, "", Some(id));
    let card = handle
        .commit_reviewed_starter("default", "", reviewed)
        .await
        .unwrap();
    let (_, document) = stored_card(&db, &card);
    assert_eq!(
        document["data"]["extensions"]["airi"]["active_state"]["displayModelId"],
        id
    );
    close(runtime).await;
}

#[tokio::test]
async fn factory_defaults_custom_names_and_quiet_no_vessel_are_effective() {
    for (starter, custom_name, draft, expected_name, expected_greeting, expected_vessel) in [
        (
            "default",
            "  Nova  ",
            json!({"userName": "Ada"}),
            "Nova",
            "Good morning, Ada!",
            "preset-live2d-2",
        ),
        (
            "default",
            "",
            json!({}),
            "ReLU",
            "Good morning, Richy!",
            "preset-live2d-2",
        ),
        (
            "default",
            "   ",
            json!({}),
            "ReLU",
            "Good morning, Richy!",
            "preset-live2d-2",
        ),
        (
            "aria",
            " \t ",
            json!({"userName": "Ada"}),
            "Dr. Aria",
            "Monitoring signal drift",
            "preset-vrm-1",
        ),
        (
            "lupin",
            "",
            json!({"experienceArchetype": "quiet", "vesselDisplayModelId": ""}),
            "Lupin",
            "[nods] I've been watching the perimeter",
            "",
        ),
        (
            "unknown",
            "",
            json!({}),
            "ReLU",
            "Good morning, Richy!",
            "preset-live2d-2",
        ),
        (
            "",
            "",
            json!({}),
            "ReLU",
            "Good morning, Richy!",
            "preset-live2d-2",
        ),
    ] {
        let (_directory, paths) = profile();
        seed(&paths, json!({"onboarding/v3-draft": draft}));
        let runtime = Runtime::open(paths.clone()).unwrap();
        assert_eq!(
            runtime.handle().onboarding_state().await.unwrap(),
            OnboardingState::Required
        );
        let id = runtime
            .handle()
            .commit_starter(starter, custom_name)
            .await
            .unwrap();
        close(runtime).await;
        let connection = connection(&paths);
        let (card, document) = stored_card(&connection, &id);
        assert_eq!(card.spec, CardSpec::V3);
        assert_eq!(card.spec_version.as_deref(), Some("3.0"));
        assert_eq!(card.data.creator, "Anima Onboarding");
        assert_eq!(card.name(), expected_name);
        assert_eq!(card.nickname(), Some(expected_name));
        assert!(card.data.first_mes.starts_with(expected_greeting));
        assert_eq!(card.data.tags[0], "starter");
        assert_eq!(
            card.data.tags[1],
            if matches!(starter, "unknown" | "") {
                "default"
            } else {
                starter
            }
        );
        let airi = &document["data"]["extensions"]["airi"];
        assert_eq!(
            airi["generation"]["provider"],
            if cfg!(target_os = "ios") {
                "apple-core-ai"
            } else {
                "openai"
            }
        );
        assert_eq!(airi["generation"]["model"], "default");
        assert_eq!(airi["acting"]["pacing"]["pacingProfile"], "balanced");
        assert_eq!(airi["modules"]["displayModelId"], expected_vessel);
        assert_eq!(airi["active_state"]["displayModelId"], expected_vessel);
        assert_eq!(starter_without_body(&document), expected_vessel.is_empty());
        let preferences = card.airi_extension().unwrap();
        let short_term = preferences.short_term_memory.as_ref().unwrap();
        assert!(short_term.enabled);
        assert_eq!(short_term.window_size, 3.0);
        assert_eq!(short_term.token_budget_per_day, 1000.0);
        assert_eq!(
            preferences
                .text_journal
                .as_ref()
                .unwrap()
                .inject_journal_context,
            Some(true)
        );
        let dream = preferences.dream_state.as_ref().unwrap();
        assert!(dream.enabled);
        assert_eq!(dream.max_sessions_per_day, 4.0);
        assert_eq!(dream.session_timeout_minutes, 60.0);
        assert_eq!(dream.min_conversation_turns, 4.0);
        assert!(!preferences.heartbeats.as_ref().unwrap().enabled);
        assert!(!preferences.screen_watching.as_ref().unwrap().enabled);
        assert_eq!(card_count(&connection), 1);
    }
}

#[tokio::test]
async fn pacing_choices_are_persisted_with_the_thinking_toggle() {
    for (preset, expected) in [
        ("snappy", "snappy"),
        ("deep", "deep_cot"),
        ("balanced", "balanced"),
        ("future-preset", "balanced"),
    ] {
        for thinking in [false, true] {
            let (_directory, paths) = profile();
            seed(
                &paths,
                json!({"onboarding/v3-draft": {"pacingPreset": preset, "modules": {"thinking": thinking}}}),
            );
            let runtime = Runtime::open(paths.clone()).unwrap();
            let id = runtime.handle().commit_starter("lupin", "").await.unwrap();
            close(runtime).await;
            let (_, document) = stored_card(&connection(&paths), &id);
            assert_eq!(
                document["data"]["extensions"]["airi"]["acting"]["pacing"],
                json!({"enabled": thinking, "pacingProfile": expected, "dynamicAsidesEnabled": thinking})
            );
        }
    }
}

#[tokio::test]
async fn provider_fallback_respects_saved_order_aliases_and_explicit_values() {
    type ProviderCase<'a> = (
        &'a [&'a str],
        Option<&'a str>,
        Option<&'a str>,
        &'a str,
        &'a str,
    );
    let cases: &[ProviderCase<'_>] = &[
        (&[], None, None, "openai", "default"),
        (&["groq", "kilo"], None, None, "kilo", "default"),
        (
            &["webllm", "ollama", "kilo"],
            Some("ollama:work"),
            Some("local-model"),
            "ollama:work",
            "local-model",
        ),
        (
            &["web-llm", "lm-studio"],
            None,
            None,
            "lm-studio",
            "default",
        ),
        (&["groq", "WEB-LLM"], None, None, "groq", "default"),
        (&["", "later"], None, None, "later", "default"),
        (&[" padded "], None, None, " padded ", "default"),
        (
            &["groq"],
            Some("chosen"),
            Some("model-x"),
            "chosen",
            "model-x",
        ),
        (&["groq"], Some(""), Some(""), "", ""),
    ];
    for &(available, explicit, model, fallback, expected_model) in cases {
        let (_directory, paths) = profile();
        let mut draft = json!({});
        if let Some(provider) = explicit {
            draft["llmProvider"] = json!(provider);
        }
        if let Some(model) = model {
            draft["llmModel"] = json!(model);
        }
        seed(&paths, json!({"onboarding/v3-draft": draft}));
        {
            let database = database(&paths);
            database.with_connection(|connection| {
                for (index, id) in available.iter().enumerate() {
                    connection.execute(
                        "INSERT INTO providers (id, kind, config, enabled, updated_at, instance_id, label, is_primary) VALUES (?1, 'open-ai-compatible', '{}', 1, ?2, '', '', 0)",
                        params![id, 1000 - index as i64],
                    )?;
                }
                Ok(())
            }).unwrap();
        }
        let runtime = Runtime::open(paths.clone()).unwrap();
        let id = runtime.handle().commit_starter("aria", "").await.unwrap();
        close(runtime).await;
        let connection = connection(&paths);
        let (card, document) = stored_card(&connection, &id);
        assert_eq!(card.name(), "Dr. Aria");
        let expected = if explicit.is_none() && cfg!(target_os = "ios") {
            "apple-core-ai"
        } else {
            fallback
        };
        let airi = &document["data"]["extensions"]["airi"];
        assert_eq!(airi["generation"]["provider"], expected);
        assert_eq!(airi["generation"]["model"], expected_model);
        assert_eq!(
            airi["modules"]["consciousness"],
            json!({"provider": expected, "model": expected_model})
        );
        assert_eq!(
            section(&connection, "settings/chat-provider").unwrap()["activeProvider"],
            expected
        );
        assert_eq!(
            section(&connection, "settings/consciousness").unwrap()["activeModel"],
            expected_model
        );
    }
}

#[tokio::test]
async fn every_transaction_write_failure_rolls_back_then_retry_creates_one_companion() {
    for target in [
        "cards",
        "settings/cards",
        "settings/chat-provider",
        "settings/consciousness",
        "settings/theme",
        "settings/general",
        "settings/speech",
        "settings/hearing",
        "settings/user-profile",
        "settings/vision",
        "settings/onboarding",
    ] {
        let (_directory, paths) = profile();
        seed(
            &paths,
            json!({
                "onboarding/v3-draft": {"userName": "Ada", "themeMode": "dark", "language": "ja", "ttsVoiceId": "chosen-voice", "visionProvider": "chosen-vlm", "visionModel": "vision-model", "visionStrategy": "forward"},
                "onboarding/v3-completed": false,
                "onboarding/v3-skipped": false,
                "futureSibling": "retain-on-failure"
            }),
        );
        let before = {
            let connection = connection(&paths);
            let statement = if target == "cards" {
                "CREATE TRIGGER fail_onboarding BEFORE INSERT ON cards BEGIN SELECT RAISE(ABORT, 'fixture card write failure'); END".to_string()
            } else {
                format!("CREATE TRIGGER fail_onboarding BEFORE INSERT ON settings WHEN NEW.key = '{target}' BEGIN SELECT RAISE(ABORT, 'fixture settings write failure'); END")
            };
            connection.execute_batch(&statement).unwrap();
            settings_snapshot(&connection)
        };
        let runtime = Runtime::open(paths.clone()).unwrap();
        let mut events = runtime.handle().subscribe();
        assert!(
            matches!(
                runtime.handle().commit_starter("aria", "Aria").await,
                Err(OnboardingError::Store)
            ),
            "{target}"
        );
        assert_eq!(
            runtime.handle().onboarding_state().await.unwrap(),
            OnboardingState::Required
        );
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        close(runtime).await;
        {
            let connection = connection(&paths);
            assert_eq!(card_count(&connection), 0, "{target}");
            assert_eq!(settings_snapshot(&connection), before, "{target}");
            connection
                .execute_batch("DROP TRIGGER fail_onboarding")
                .unwrap();
        }
        let runtime = Runtime::open(paths.clone()).unwrap();
        let id = runtime
            .handle()
            .commit_starter("aria", "Aria")
            .await
            .unwrap();
        close(runtime).await;
        let reopened = Runtime::open(paths.clone()).unwrap();
        assert_eq!(
            reopened
                .handle()
                .commit_starter("aria", "Aria")
                .await
                .unwrap(),
            id
        );
        close(reopened).await;
        let connection = connection(&paths);
        assert_eq!(card_count(&connection), 1, "{target}");
        assert_eq!(
            section(&connection, "settings/cards").unwrap()["activeCardId"],
            id
        );
        let onboarding = section(&connection, "settings/onboarding").unwrap();
        assert_eq!(onboarding["onboarding/v3-completed"], true);
        assert_eq!(onboarding["onboarding/v3-skipped"], false);
        assert_eq!(stored_card(&connection, &id).0.name(), "Aria");
    }
}

#[tokio::test]
async fn ignored_starter_or_completion_write_retains_the_draft_until_explicit_retry() {
    for ignored in ["cards", "settings WHEN NEW.key = 'settings/onboarding'"] {
        let (_directory, paths) = profile();
        let draft = json!({"personaCardId":"default", "currentStep":"finale", "themeMode":"light"});
        seed(&paths, json!({"onboarding/v3-draft":draft}));
        SettingsRepo::new(database(&paths)).set("settings/user-profile", &json!({
            "name":"Pia", "description":"Private biography", "prompt":"Private prompt", "voiceProfileId":"voice-7"
        })).unwrap();
        let before = {
            let db = connection(&paths);
            db.execute_batch(&format!(
                "CREATE TRIGGER ignore_setup BEFORE INSERT ON {ignored} BEGIN SELECT RAISE(IGNORE); END"
            )).unwrap();
            settings_snapshot(&db)
        };
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        let mut events = handle.subscribe();
        let error = handle.commit_starter("default", "").await.unwrap_err();
        assert!(matches!(error, OnboardingError::Store));
        assert_eq!(
            error.to_string(),
            "Could not save your setup. Please try again."
        );
        assert_eq!(
            handle.onboarding_state().await.unwrap(),
            OnboardingState::Required
        );
        assert!(handle.cards().await.unwrap().is_empty());
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        close(runtime).await;
        {
            let db = connection(&paths);
            assert_eq!(settings_snapshot(&db), before);
            db.execute_batch("DROP TRIGGER ignore_setup").unwrap();
        }
        let retry = Runtime::open(paths.clone()).unwrap();
        let id = retry.handle().commit_starter("default", "").await.unwrap();
        assert!(!id.trim().is_empty());
        close(retry).await;
        let db = connection(&paths);
        assert_eq!(card_count(&db), 1);
        assert_eq!(section(&db, "settings/cards").unwrap()["activeCardId"], id);
        let onboarding = section(&db, "settings/onboarding").unwrap();
        assert_eq!(onboarding["onboarding/v3-completed"], true);
        assert_eq!(onboarding["onboarding/v3-skipped"], false);
        assert_eq!(onboarding["onboarding/v3-draft"]["currentStep"], "finale");
        assert!(onboarding["onboarding/v3-draft"].get("userName").is_none());
        let (card, _) = stored_card(&db, &id);
        assert_eq!(card.name(), "ReLU");
        assert!(card.data.first_mes.starts_with("Good morning, Pia!"));
    }
}

#[tokio::test]
async fn rejected_speech_preference_defers_every_choice_until_one_successful_launch() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"onboarding/v3-draft":{
            "themeMode":"light", "language":"en", "ttsProvider":"kokoro-local",
            "sttProvider":"openai-compatible-audio-transcription:work"
        }}),
    );
    SettingsRepo::new(database(&paths))
        .set("settings/theme", &json!({"dark":true}))
        .unwrap();
    let before = {
        let db = connection(&paths);
        db.execute_batch("CREATE TRIGGER reject_speech BEFORE INSERT ON settings WHEN NEW.key = 'settings/speech' BEGIN SELECT RAISE(ABORT, 'private fixture detail'); END").unwrap();
        settings_snapshot(&db)
    };
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert!(matches!(
        handle.commit_starter("default", "").await,
        Err(OnboardingError::Store)
    ));
    assert_eq!(
        handle.onboarding_state().await.unwrap(),
        OnboardingState::Required
    );
    close(runtime).await;
    {
        let db = connection(&paths);
        assert_eq!(settings_snapshot(&db), before);
        assert_eq!(card_count(&db), 0);
        db.execute_batch("DROP TRIGGER reject_speech").unwrap();
    }
    let retry = Runtime::open(paths.clone()).unwrap();
    let id = retry.handle().commit_starter("default", "").await.unwrap();
    close(retry).await;
    let db = connection(&paths);
    assert_eq!(card_count(&db), 1);
    assert_eq!(section(&db, "settings/cards").unwrap()["activeCardId"], id);
    assert_eq!(section(&db, "settings/theme").unwrap()["dark"], false);
    assert_eq!(section(&db, "settings/general").unwrap()["language"], "en");
    assert_eq!(
        section(&db, "settings/speech").unwrap()["activeProvider"],
        "kokoro-local"
    );
    assert_eq!(
        section(&db, "settings/hearing").unwrap()["activeProvider"],
        "openai-compatible-audio-transcription:work"
    );
    assert_eq!(
        section(&db, "settings/onboarding").unwrap()["onboarding/v3-completed"],
        true
    );
}

#[tokio::test]
async fn stale_settings_guard_rolls_back_card_and_selection_before_retry() {
    let (_directory, paths) = profile();
    seed(&paths, json!({"onboarding/v3-draft": {"userName": "Ada"}}));
    {
        let connection = connection(&paths);
        connection
            .execute(
                "UPDATE settings SET updated_at = ?1 WHERE key = 'settings/onboarding'",
                [i64::MAX],
            )
            .unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    assert!(matches!(
        runtime.handle().commit_starter("default", "").await,
        Err(OnboardingError::Store)
    ));
    close(runtime).await;
    {
        let connection = connection(&paths);
        assert_eq!(card_count(&connection), 0);
        assert!(section(&connection, "settings/cards").is_none());
        assert!(section(&connection, "settings/chat-provider").is_none());
        assert_ne!(
            section(&connection, "settings/onboarding").unwrap()["onboarding/v3-completed"],
            true
        );
        connection
            .execute(
                "UPDATE settings SET updated_at = 1 WHERE key = 'settings/onboarding'",
                [],
            )
            .unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    let id = runtime
        .handle()
        .commit_starter("default", "")
        .await
        .unwrap();
    close(runtime).await;
    let connection = connection(&paths);
    assert_eq!(card_count(&connection), 1);
    assert_eq!(
        section(&connection, "settings/cards").unwrap()["activeCardId"],
        id
    );
    assert_eq!(
        section(&connection, "settings/onboarding").unwrap()["onboarding/v3-completed"],
        true
    );
}

#[tokio::test]
async fn skip_is_durable_idempotent_and_never_creates_or_completes_a_card() {
    for completed in [false, true] {
        let (_directory, paths) = profile();
        seed(
            &paths,
            json!({"onboarding/v3-completed": completed, "onboarding/v3-draft": {"userName": "Ada", "modules": {"speech": false}}, "futureSibling": 12}),
        );
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        let (first, second) = tokio::join!(handle.skip_onboarding(), handle.skip_onboarding());
        first.unwrap();
        second.unwrap();
        close(runtime).await;
        {
            let connection = connection(&paths);
            assert_eq!(card_count(&connection), 0);
            let onboarding = section(&connection, "settings/onboarding").unwrap();
            assert_eq!(onboarding["onboarding/v3-completed"], completed);
            assert_eq!(onboarding["onboarding/v3-skipped"], true);
            assert_eq!(onboarding["onboarding/v3-draft"]["userName"], "Ada");
            assert_eq!(
                onboarding["onboarding/v3-draft"]["modules"]["speech"],
                false
            );
            assert_eq!(onboarding["futureSibling"], 12);
            assert!(section(&connection, "settings/cards").is_none());
        }
        let reopened = Runtime::open(paths).unwrap();
        assert_eq!(
            reopened.handle().onboarding_state().await.unwrap(),
            if completed {
                OnboardingState::Completed
            } else {
                OnboardingState::Skipped
            }
        );
        close(reopened).await;
    }
}

#[tokio::test]
async fn failed_skip_preserves_the_draft_and_can_be_retried_after_reopen() {
    let (_directory, paths) = profile();
    seed(
        &paths,
        json!({"onboarding/v3-draft": {"userName": "Ada"}, "onboarding/v3-completed": false}),
    );
    let before = {
        let connection = connection(&paths);
        connection.execute_batch("CREATE TRIGGER fail_skip BEFORE INSERT ON settings WHEN NEW.key = 'settings/onboarding' BEGIN SELECT RAISE(ABORT, 'fixture skip failure'); END").unwrap();
        settings_snapshot(&connection)
    };
    let runtime = Runtime::open(paths.clone()).unwrap();
    assert!(matches!(
        runtime.handle().skip_onboarding().await,
        Err(OnboardingError::Store)
    ));
    assert_eq!(
        runtime.handle().onboarding_state().await.unwrap(),
        OnboardingState::Required
    );
    close(runtime).await;
    {
        let connection = connection(&paths);
        assert_eq!(settings_snapshot(&connection), before);
        assert_eq!(card_count(&connection), 0);
        connection.execute_batch("DROP TRIGGER fail_skip").unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime.handle().skip_onboarding().await.unwrap();
    close(runtime).await;
    let connection = connection(&paths);
    let onboarding = section(&connection, "settings/onboarding").unwrap();
    assert_eq!(onboarding["onboarding/v3-completed"], false);
    assert_eq!(onboarding["onboarding/v3-skipped"], true);
    assert_eq!(card_count(&connection), 0);
}

#[tokio::test]
async fn corrupt_onboarding_is_an_error_not_a_new_first_run() {
    for raw in [
        "not json",
        "[]",
        "null",
        r#"{"onboarding/v3-completed":"true"}"#,
        r#"{"onboarding/v3-skipped":1}"#,
        r#"{"onboarding/v3-completed":null,"onboarding/v3-skipped":null}"#,
    ] {
        let (_directory, paths) = profile();
        let database = database(&paths);
        database.with_connection(|connection| {
            connection.execute("INSERT INTO settings (key, value, updated_at) VALUES ('settings/onboarding', ?1, 1)", [raw])?;
            Ok(())
        }).unwrap();
        drop(database);
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        assert!(
            matches!(handle.onboarding_state().await, Err(OnboardingError::Store)),
            "{raw}"
        );
        assert!(
            matches!(
                handle.commit_starter("aria", "").await,
                Err(OnboardingError::Store)
            ),
            "{raw}"
        );
        assert!(
            matches!(handle.skip_onboarding().await, Err(OnboardingError::Store)),
            "{raw}"
        );
        close(runtime).await;
        let connection = connection(&paths);
        assert_eq!(card_count(&connection), 0);
        let unchanged: String = connection
            .query_row(
                "SELECT value FROM settings WHERE key = 'settings/onboarding'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(unchanged, raw);
    }
}

#[tokio::test]
async fn corrupt_selected_preferences_cannot_partially_complete_setup() {
    for key in [
        "settings/cards",
        "settings/chat-provider",
        "settings/consciousness",
        "settings/theme",
        "settings/general",
        "settings/speech",
        "settings/hearing",
        "settings/user-profile",
        "settings/vision",
    ] {
        let (_directory, paths) = profile();
        seed(
            &paths,
            json!({"onboarding/v3-draft": {"themeMode": "dark", "language": "fr", "userName": "Ada", "visionProvider": "chosen-vlm", "visionStrategy": "forward"}}),
        );
        let before = {
            let connection = connection(&paths);
            connection
                .execute(
                    "INSERT INTO settings (key, value, updated_at) VALUES (?1, 'broken json', 1)",
                    [key],
                )
                .unwrap();
            settings_snapshot(&connection)
        };
        let runtime = Runtime::open(paths.clone()).unwrap();
        assert!(
            matches!(
                runtime.handle().commit_starter("aria", "").await,
                Err(OnboardingError::Store)
            ),
            "{key}"
        );
        close(runtime).await;
        let connection = connection(&paths);
        assert_eq!(settings_snapshot(&connection), before, "{key}");
        assert_eq!(card_count(&connection), 0);
    }
}

#[tokio::test]
async fn completed_setup_without_its_active_card_is_not_silently_recreated() {
    let (_directory, paths) = profile();
    seed(&paths, json!({"onboarding/v3-completed": true}));
    SettingsRepo::new(database(&paths))
        .set("settings/cards", &json!({"activeCardId": "missing-card"}))
        .unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    assert_eq!(
        runtime.handle().onboarding_state().await.unwrap(),
        OnboardingState::Completed
    );
    assert!(matches!(
        runtime.handle().commit_starter("aria", "").await,
        Err(OnboardingError::MissingActiveCard)
    ));
    close(runtime).await;
    assert_eq!(card_count(&connection(&paths)), 0);
}

#[tokio::test]
async fn a_blank_active_id_never_counts_as_a_completed_launch_identity() {
    let (_directory, paths) = profile();
    seed(&paths, json!({"onboarding/v3-completed":true}));
    let before = {
        let db = connection(&paths);
        db.execute("INSERT INTO cards(id,name,document,created_at,updated_at) VALUES ('','Unselectable','{}',1,1)", []).unwrap();
        settings_snapshot(&db)
    };
    let runtime = Runtime::open(paths.clone()).unwrap();
    assert!(matches!(
        runtime.handle().commit_starter("aria", "").await,
        Err(OnboardingError::MissingActiveCard)
    ));
    close(runtime).await;
    let db = connection(&paths);
    assert_eq!(settings_snapshot(&db), before);
    assert_eq!(card_count(&db), 1);
}

#[tokio::test]
async fn concurrent_launch_requests_share_one_durable_identity() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_eq!(
        handle.onboarding_state().await.unwrap(),
        OnboardingState::Required
    );
    let (first, second) = tokio::join!(
        handle.commit_starter("aria", "Analyst"),
        handle.commit_starter("lupin", "Guardian")
    );
    let id = first.unwrap();
    assert_eq!(second.unwrap(), id);
    close(runtime).await;
    let connection = connection(&paths);
    assert_eq!(card_count(&connection), 1);
    let (card, _) = stored_card(&connection, &id);
    assert!(matches!(card.name(), "Analyst" | "Guardian"));
    assert_eq!(
        section(&connection, "settings/cards").unwrap()["activeCardId"],
        id
    );
    assert_eq!(
        section(&connection, "settings/onboarding").unwrap()["onboarding/v3-completed"],
        true
    );
}
