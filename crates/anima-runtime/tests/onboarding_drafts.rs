// SPDX-License-Identifier: MIT
//! First-run edits and restoration through the profile's real settings row.

use anima_core::settings::{
    onboarding_module_preset, HearingSettings, OnboardingSettings, SettingsSection, SpeechSettings,
    StageModelSettings, UserProfileSettings, VisionSettings, VisionStrategy,
};
use anima_runtime::onboarding::{OnboardingError, OnboardingState};
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use serde_json::{json, Value};

const SECTION: &str = "settings/onboarding";
const DRAFT: &str = "onboarding/v3-draft";
const COMPLETED: &str = "onboarding/v3-completed";
const SKIPPED: &str = "onboarding/v3-skipped";

fn profile(section: &Value) -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap())
        .set(SECTION, section)
        .unwrap();
    (directory, paths)
}

fn row(paths: &ProfilePaths) -> Value {
    SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap())
        .get(SECTION)
        .unwrap()
        .unwrap()
}

async fn close(runtime: Runtime) {
    runtime.shutdown().await.unwrap();
    drop(runtime);
}

fn patch(value: Value) -> serde_json::Map<String, Value> {
    let Value::Object(map) = value else {
        panic!("expected draft patch")
    };
    map
}

#[tokio::test]
async fn partial_save_and_skip_do_not_turn_factory_hints_into_launch_choices() {
    let (_directory, paths) = profile(&json!({
        (DRAFT): {"personaCardId":"aria", "modules":{"speech":false}, "extra":{"level":3}},
        (COMPLETED): false, (SKIPPED): false, "extension":17
    }));
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let profile = handle
        .update::<UserProfileSettings>(|user| {
            user.name = "Saved person".into();
            user.description = "Saved bio".into();
            user.prompt = "Saved prompt".into();
        })
        .await
        .unwrap();
    let vision = handle
        .update::<VisionSettings>(|vision| {
            vision.active_provider = "saved-images".into();
            vision.active_model = "saved-model".into();
            vision.strategy = VisionStrategy::Forward;
            vision.prompt_shim = "Use my direct instructions".into();
            vision.prompt_shim_forward = "Use my forward instructions".into();
        })
        .await
        .unwrap();
    handle
        .save_onboarding_draft(patch(json!({"currentStep":"finale"})))
        .await
        .unwrap();
    let saved = handle.settings::<OnboardingSettings>().await.unwrap();
    assert_eq!(saved.draft["userName"], "Richy");
    assert!(saved.draft.get("ttsVoiceId").is_none());
    assert!(!saved.completed && !saved.skipped);
    handle.skip_onboarding().await.unwrap();
    close(runtime).await;
    assert_eq!(
        row(&paths),
        json!({
            (DRAFT): {"personaCardId":"aria", "modules":{"speech":false},
                "extra":{"level":3}, "currentStep":"finale"},
            (COMPLETED): false, (SKIPPED): true, "extension":17
        })
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_eq!(
        handle.onboarding_state().await.unwrap(),
        OnboardingState::Skipped
    );
    let draft = handle.settings::<OnboardingSettings>().await.unwrap().draft;
    assert_eq!(draft["modules"]["speech"], false);
    assert_eq!(draft["modules"]["vision"], true);
    assert_eq!(draft["extra"]["level"], 3);
    handle.commit_starter("aria", "").await.unwrap();
    assert_eq!(
        handle.settings::<UserProfileSettings>().await.unwrap(),
        profile
    );
    assert_eq!(handle.settings::<VisionSettings>().await.unwrap(), vision);
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert!(!speech.enabled);
    assert_eq!(speech.voice, "af_sarah");
    close(runtime).await;
    let committed = row(&paths);
    assert_eq!(committed[COMPLETED], true);
    assert_eq!(committed[SKIPPED], false);
    assert!(committed[DRAFT].get("userName").is_none());
    assert!(committed[DRAFT].get("ttsVoiceId").is_none());
}

#[tokio::test]
async fn draft_save_and_setup_later_patch_only_the_chosen_v3_key() {
    for completed in [false, true] {
        let mut expected = json!({
            (DRAFT): {"modules":{"vision":false}}, (COMPLETED):completed,
            (SKIPPED):false, "futureSection":{"version":2}
        });
        let (_directory, paths) = profile(&expected);
        let runtime = Runtime::open(paths.clone()).unwrap();
        runtime
            .handle()
            .save_onboarding_draft(patch(json!({"userName":"Ada"})))
            .await
            .unwrap();
        close(runtime).await;
        expected[DRAFT]["userName"] = json!("Ada");
        assert_eq!(row(&paths), expected);
        let runtime = Runtime::open(paths.clone()).unwrap();
        runtime.handle().skip_onboarding().await.unwrap();
        close(runtime).await;
        expected[SKIPPED] = json!(true);
        assert_eq!(row(&paths), expected);
    }
}

#[tokio::test]
async fn absent_and_non_object_drafts_recover_but_storage_errors_never_reseed() {
    for (section, name) in [
        (json!({(DRAFT):{"userName":"Ada"}}), "Ada"),
        (json!({"unrelated":1}), "Richy"),
        (json!({(DRAFT):"not-a-map"}), "Richy"),
    ] {
        let (_directory, paths) = profile(&section);
        let runtime = Runtime::open(paths.clone()).unwrap();
        let settings = runtime
            .handle()
            .settings::<OnboardingSettings>()
            .await
            .unwrap();
        assert_eq!(settings.draft["userName"], name);
        assert_eq!(settings.draft["experienceArchetype"], "casual");
        assert_eq!(
            settings.draft["modules"],
            onboarding_module_preset("casual")
        );
        assert_eq!(settings.draft["personaCardId"], "relu");
        close(runtime).await;
        assert_eq!(row(&paths), section);
    }
    let original = json!({(DRAFT):{"userName":"Ada"},(SKIPPED):"false"});
    let (_directory, paths) = profile(&original);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert!(matches!(
        handle.settings::<OnboardingSettings>().await,
        Err(SettingsError::Storage)
    ));
    assert!(matches!(
        handle
            .save_onboarding_draft(patch(json!({"userName":"Grace"})))
            .await,
        Err(SettingsError::Storage)
    ));
    assert!(matches!(
        handle
            .update::<OnboardingSettings>(|settings| {
                settings.draft["userName"] = json!("replacement");
            })
            .await,
        Err(SettingsError::Storage)
    ));
    assert!(matches!(
        handle.skip_onboarding().await,
        Err(OnboardingError::Store)
    ));
    close(runtime).await;
    assert_eq!(row(&paths), original);
}

#[tokio::test]
async fn ignored_draft_and_skip_writes_return_errors_without_losing_the_last_save() {
    let original = json!({(DRAFT):{"userName":"Ada", "currentStep":"profile"}});
    let (_directory, paths) = profile(&original);
    rusqlite::Connection::open(paths.data.join("airi.sqlite"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse_draft BEFORE INSERT ON settings
         WHEN NEW.key='settings/onboarding' BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert!(matches!(
        handle
            .save_onboarding_draft(patch(json!({"userName":"Grace"})))
            .await,
        Err(SettingsError::Storage)
    ));
    assert!(matches!(
        handle
            .update::<OnboardingSettings>(|settings| {
                settings.draft["userName"] = json!("Grace");
            })
            .await,
        Err(SettingsError::Storage)
    ));
    assert!(matches!(
        handle.skip_onboarding().await,
        Err(OnboardingError::Store)
    ));
    assert_eq!(
        handle.onboarding_state().await.unwrap(),
        OnboardingState::Required
    );
    close(runtime).await;
    assert_eq!(row(&paths), original);
}

#[tokio::test]
async fn draft_edits_remove_the_provider_and_keep_independent_module_choices_after_reopen() {
    let (_directory, paths) = profile(&json!({}));
    let runtime = Runtime::open(paths.clone()).unwrap();
    let mut edited = runtime
        .handle()
        .update::<OnboardingSettings>(|settings| {
            settings.draft["userName"] = json!("Ada");
            settings.draft["llmProvider"] = json!("gemini");
            settings.draft["modules"]["artistry"] = json!(true);
        })
        .await
        .unwrap();
    assert_eq!(edited.draft["userName"], "Ada");
    assert_eq!(edited.draft["llmProvider"], "gemini");
    edited.draft["userName"] = json!("Grace");
    edited.draft["modules"]["vision"] = json!(false);
    assert_eq!(edited.draft["modules"]["vision"], false);
    close(runtime).await;
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let restored = handle
        .saved_settings::<OnboardingSettings>()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored.draft["userName"], "Ada");
    assert_eq!(restored.draft["llmProvider"], "gemini");
    assert!(matches!(
        handle.commit_starter("default", "").await,
        Err(OnboardingError::InvalidReasoning)
    ));
    assert!(handle.cards().await.unwrap().is_empty());
    assert_eq!(restored.draft["experienceArchetype"], "casual");
    assert_eq!(restored.draft["modules"]["artistry"], true);
    assert_eq!(restored.draft["modules"]["vision"], true);
    let merged = handle
        .update::<OnboardingSettings>(|settings| {
            settings
                .draft
                .as_object_mut()
                .unwrap()
                .remove("llmProvider");
            settings.draft["personaCardId"] = json!("custom");
            settings.draft["ignoredNull"] = Value::Null;
        })
        .await
        .unwrap();
    assert_eq!(merged.draft["userName"], "Ada");
    assert_eq!(merged.draft["personaCardId"], "custom");
    assert!(merged.draft.get("llmProvider").is_none());
    assert!(merged.draft.get("ignoredNull").is_none());
    assert_eq!(merged.draft["modules"]["artistry"], true);
    assert_eq!(merged.draft["modules"]["vision"], true);
    let off = handle
        .update::<OnboardingSettings>(|settings| {
            settings.draft["modules"]["artistry"] = json!(false);
        })
        .await
        .unwrap();
    assert_eq!(off.draft["modules"]["artistry"], false);
    assert_eq!(off.draft["modules"]["vision"], true);
    close(runtime).await;
    let saved = row(&paths);
    assert!(saved[DRAFT].get("llmProvider").is_none());
    assert_eq!(saved[DRAFT]["modules"]["artistry"], false);
}

#[tokio::test]
async fn muse_partial_edits_retain_inherited_and_authored_siblings() {
    let (_directory, paths) = profile(&json!({(DRAFT):{
        "experienceArchetype":"muse", "userName":"Ada", "personaCardId":"yuki",
        "modules":{"tools":true}, "pacingPreset":"calm"
    }}));
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let original = handle.settings::<OnboardingSettings>().await.unwrap();
    let encoded = serde_json::to_value(&original).unwrap();
    let decoded: OnboardingSettings = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(decoded.draft["experienceArchetype"], "muse");
    assert_eq!(decoded.draft["personaCardId"], "yuki");
    assert_eq!(decoded.draft["userName"], "Ada");
    assert_eq!(decoded.draft["pacingPreset"], "calm");
    assert_eq!(decoded.draft["modules"]["tools"], true);
    assert_eq!(decoded.draft["modules"]["vision"], true);
    let second: OnboardingSettings =
        serde_json::from_slice(&serde_json::to_vec(&decoded).unwrap()).unwrap();
    assert_eq!(second.draft, decoded.draft);
    let changed = handle
        .update::<OnboardingSettings>(|settings| {
            settings.draft["modules"]["tools"] = json!(false);
            settings.draft["pacingPreset"] = json!("fast");
        })
        .await
        .unwrap();
    assert_eq!(changed.draft["pacingPreset"], "fast");
    assert_eq!(changed.draft["modules"]["tools"], false);
    let changed = handle
        .update::<OnboardingSettings>(|settings| {
            settings.draft["modules"]["tools"] = json!(true);
            settings.draft["modules"]["hearing"] = json!(true);
        })
        .await
        .unwrap();
    let modules = &changed.draft["modules"];
    assert_eq!(modules["tools"], true);
    assert_eq!(modules["hearing"], true);
    assert_eq!(modules["vision"], true);
    assert_eq!(modules["speech"], true);
    assert_eq!(modules["proactivity"], false);
    close(runtime).await;
    assert_eq!(row(&paths)[DRAFT]["pacingPreset"], "fast");
}

#[tokio::test]
async fn quiet_module_overrides_survive_preset_changes_without_freezing_inherited_flags() {
    let (_directory, paths) = profile(&json!({(DRAFT):{
        "experienceArchetype":"quiet", "modules":{"vision":true,"speech":true}
    }}));
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let quiet = handle.settings::<OnboardingSettings>().await.unwrap();
    assert_eq!(quiet.draft["experienceArchetype"], "quiet");
    let modules = &quiet.draft["modules"];
    assert_eq!(modules["vision"], true);
    assert_eq!(modules["speech"], true);
    assert_eq!(modules["hearing"], false);
    assert_eq!(modules["memory"], true);
    let edited = handle
        .update::<OnboardingSettings>(|settings| {
            settings.draft["modules"]["memory"] = json!(false);
            settings.draft["modules"]["custom-key"] = json!(true);
        })
        .await
        .unwrap();
    assert_eq!(edited.draft["modules"]["vision"], true);
    assert_eq!(edited.draft["modules"]["memory"], false);
    assert_eq!(edited.draft["modules"]["custom-key"], true);
    assert_eq!(edited.draft["modules"]["tools"], true);
    let copilot = handle
        .update::<OnboardingSettings>(|settings| {
            settings.draft["experienceArchetype"] = json!("copilot");
            settings.draft["personaCardId"] = json!("yuki");
        })
        .await
        .unwrap();
    assert_eq!(copilot.draft["modules"]["hearing"], true);
    close(runtime).await;
    let runtime = Runtime::open(paths).unwrap();
    let saved = runtime
        .handle()
        .settings::<OnboardingSettings>()
        .await
        .unwrap();
    assert_eq!(saved.draft["experienceArchetype"], "copilot");
    assert_eq!(saved.draft["personaCardId"], "yuki");
    let modules = &saved.draft["modules"];
    assert_eq!(modules["vision"], true);
    assert_eq!(modules["hearing"], true);
    assert_eq!(modules["emotions"], false);
    assert_eq!(modules["memory"], false);
    assert_eq!(modules["custom-key"], true);
    close(runtime).await;
}

#[tokio::test]
async fn untouched_values_survive_pacing_edits_and_explicit_null_removes_only_overrides() {
    let mut source = json!({(DRAFT):{"userName":"Ada","modules":{"vision":false}}});
    let (_directory, paths) = profile(&source);
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let original: OnboardingSettings = serde::Deserialize::deserialize(&source).unwrap();
    source[DRAFT]["userName"] = json!("Grace");
    assert_eq!(original.draft["userName"], "Ada");
    assert_eq!(
        handle.settings::<OnboardingSettings>().await.unwrap().draft["userName"],
        "Ada"
    );
    handle
        .save_onboarding_draft(patch(json!({"pacingPreset":"calm"})))
        .await
        .unwrap();
    let saved = handle.settings::<OnboardingSettings>().await.unwrap();
    assert_eq!(saved.draft["userName"], "Ada");
    assert_eq!(saved.draft["modules"]["vision"], false);
    assert_eq!(saved.draft["pacingPreset"], "calm");
    handle
        .save_onboarding_draft(patch(json!({"userName":"Grace"})))
        .await
        .unwrap();
    assert_eq!(
        handle.settings::<OnboardingSettings>().await.unwrap().draft["userName"],
        "Grace"
    );
    handle
        .save_onboarding_draft(patch(json!({"userName":null,"never-present":null})))
        .await
        .unwrap();
    assert_eq!(
        handle.settings::<OnboardingSettings>().await.unwrap().draft["userName"],
        "Richy"
    );
    close(runtime).await;
    assert_eq!(
        row(&paths),
        json!({(DRAFT):{"modules":{"vision":false},"pacingPreset":"calm"}})
    );
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    handle
        .save_onboarding_draft(patch(json!({"userName":"Ada"})))
        .await
        .unwrap();
    handle
        .save_onboarding_draft(patch(
            json!({"userName":null,"modules":null,"pacingPreset":"calm"}),
        ))
        .await
        .unwrap();
    let reset = handle.settings::<OnboardingSettings>().await.unwrap();
    assert_eq!(reset.draft["userName"], "Richy");
    assert_eq!(reset.draft["modules"]["vision"], true);
    assert_eq!(reset.draft["pacingPreset"], "calm");
    close(runtime).await;
    assert_eq!(row(&paths), json!({(DRAFT):{"pacingPreset":"calm"}}));
}

#[tokio::test]
async fn malformed_new_choices_fail_atomically_and_a_legacy_bundle_can_be_repaired() {
    let (_directory, paths) = profile(&json!({(DRAFT):{"userName":"Ada","modules":"bogus"}}));
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    handle
        .save_onboarding_draft(patch(json!({"userName":"Grace"})))
        .await
        .unwrap();
    for bad in [
        json!({"modules":"bogus"}),
        json!({"modules":{"screen":1}}),
        json!({"ttsProvider":false}),
        json!({"ttsPitch":"1.5"}),
        json!({"ttsPitch":20.01}),
        json!({"ttsRate":0.24}),
        json!({"ttsRate":4.01}),
        json!({"vesselDisplayModelRevision":false}),
        json!({"pacingPreset":7}),
    ] {
        let mut changes = patch(bad);
        changes.insert("userName".into(), json!("rejected"));
        assert!(matches!(
            handle.save_onboarding_draft(changes).await,
            Err(SettingsError::Invalid)
        ));
    }
    let saved = handle.settings::<OnboardingSettings>().await.unwrap();
    assert_eq!(saved.draft["userName"], "Grace");
    assert_eq!(saved.draft["modules"], onboarding_module_preset("casual"));
    handle
        .save_onboarding_draft(patch(json!({"modules":{"tools":true,"missing":null}})))
        .await
        .unwrap();
    let repaired = handle.settings::<OnboardingSettings>().await.unwrap();
    assert_eq!(repaired.draft["modules"]["tools"], true);
    assert_eq!(repaired.draft["modules"]["vision"], true);
    close(runtime).await;
    assert_eq!(
        row(&paths),
        json!({(DRAFT):{"userName":"Grace","modules":{"tools":true}}})
    );
}

#[tokio::test]
async fn draft_voice_and_vision_choices_apply_only_at_launch_and_survive_reopen() {
    let (_directory, paths) = profile(&json!({(DRAFT):{"modules":{"vision":true}}}));
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let speech = handle
        .update::<SpeechSettings>(|s| {
            s.enabled = false;
            s.output_volume = 0.35;
            s.rate = 0.8;
            s.pitch = 2.0;
        })
        .await
        .unwrap();
    let hearing = handle
        .update::<HearingSettings>(|s| {
            s.active_provider = "whisper-local".into();
            s.active_model = "custom".into();
            s.active_custom_model = "/private/previous.bin".into();
            s.auto_send_enabled = false;
        })
        .await
        .unwrap();
    let vision = handle
        .update::<VisionSettings>(|s| {
            s.active_provider = "previous".into();
            s.active_model = "previous-model".into();
        })
        .await
        .unwrap();
    handle.save_onboarding_draft(patch(json!({
        "ttsProvider":"openai-audio-speech:work:studio", "ttsModel":"tts-1", "ttsVoiceId":"alloy",
        "ttsRate":1.25, "ttsPitch":-4.0,
        "sttProvider":"openai-audio-transcription:listener", "sttModel":"whisper-1",
        "visionProvider":"new-vision:work", "visionModel":""
    }))).await.unwrap();
    close(runtime).await;
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    assert_eq!(handle.settings::<SpeechSettings>().await.unwrap(), speech);
    assert_eq!(handle.settings::<HearingSettings>().await.unwrap(), hearing);
    assert_eq!(handle.settings::<VisionSettings>().await.unwrap(), vision);
    handle.commit_starter("aria", "").await.unwrap();
    close(runtime).await;
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert_eq!(speech.active_provider, "openai-audio-speech:work:studio");
    assert_eq!(speech.active_model, "tts-1");
    assert_eq!(speech.voice, "alloy");
    assert_eq!((speech.rate, speech.pitch), (1.25, -4.0));
    assert_eq!(speech.output_volume, 0.35);
    assert!(!speech.enabled);
    let hearing = handle.settings::<HearingSettings>().await.unwrap();
    assert_eq!(
        hearing.active_provider,
        "openai-audio-transcription:listener"
    );
    assert_eq!(hearing.active_model, "whisper-1");
    assert!(hearing.active_custom_model.is_empty());
    assert!(!hearing.auto_send_enabled);
    let vision = handle.settings::<VisionSettings>().await.unwrap();
    assert_eq!(vision.active_provider, "new-vision:work");
    assert!(vision.active_model.is_empty());
    close(runtime).await;
}

#[tokio::test]
async fn null_adjustments_keep_saved_voice_preferences_after_an_unrelated_edit() {
    let (_directory, paths) = profile(&json!({(DRAFT):{"ttsRate":null,"ttsPitch":null}}));
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    handle
        .update::<SpeechSettings>(|speech| {
            speech.rate = 1.2;
            speech.pitch = -2.0;
        })
        .await
        .unwrap();
    handle
        .save_onboarding_draft(patch(json!({"currentStep":"finale"})))
        .await
        .unwrap();
    handle.commit_starter("aria", "").await.unwrap();
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert_eq!((speech.rate, speech.pitch), (1.2, -2.0));
    close(runtime).await;
}

#[tokio::test]
async fn launch_rejects_unbound_and_remote_local_paths_without_touching_saved_routes() {
    for (draft, speech_error) in [
        (
            json!({"ttsProvider":" ","ttsModel":"/private/a.onnx"}),
            true,
        ),
        (
            json!({"ttsProvider":" ","ttsVoiceId":"/private/a.bin"}),
            true,
        ),
        (
            json!({"sttProvider":" ","sttModel":"/private/b.bin"}),
            false,
        ),
        (
            json!({"ttsProvider":"openai-audio-speech:work","ttsVoiceId":"C:\\private\\a.bin"}),
            true,
        ),
        (
            json!({"sttProvider":"openai-audio-transcription:work","sttModel":"file:///private/b.bin"}),
            false,
        ),
        (json!({"ttsProvider":"openai-audio-speech:work"}), true),
        (
            json!({"sttProvider":"openai-audio-transcription:work","sttModel":"custom"}),
            false,
        ),
        (json!({"ttsProvider":"openai-audio-speech:"}), true),
        (
            json!({"sttProvider":"openai-audio-transcription: work"}),
            false,
        ),
    ] {
        let (_directory, paths) = profile(&json!({(DRAFT):draft}));
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        let speech = handle
            .update::<SpeechSettings>(|s| {
                s.active_provider = "openai-audio-speech:work".into();
                s.active_model = "tts-1".into();
                s.voice = "/private/retained-voice.bin".into();
            })
            .await
            .unwrap();
        let hearing = handle
            .update::<HearingSettings>(|s| {
                s.active_provider = "openai-audio-transcription:work".into();
                s.active_model = "custom".into();
                s.active_custom_model = "/private/retained-model.bin".into();
            })
            .await
            .unwrap();
        let error = handle.commit_starter("aria", "").await.unwrap_err();
        assert!(matches!(
            (speech_error, error),
            (true, OnboardingError::InvalidSpeech) | (false, OnboardingError::InvalidHearing)
        ));
        assert_eq!(handle.settings::<SpeechSettings>().await.unwrap(), speech);
        assert_eq!(handle.settings::<HearingSettings>().await.unwrap(), hearing);
        assert_eq!(
            handle.onboarding_state().await.unwrap(),
            OnboardingState::Required
        );
        close(runtime).await;
        let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM cards", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

#[tokio::test]
async fn a_reviewed_vessel_cannot_be_replaced_under_a_preset_id_before_launch() {
    let (_directory, paths) = profile(&json!({(DRAFT):{}}));
    let id = "preset-vrm-1";
    let mut models = json!({"catalog":[{
        "id":id,"name":"Aria","format":"vrm","source":"file","file":"a.vrm","url":"",
        "vendor":{"version":1}
    }]});
    let repo = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    repo.set(StageModelSettings::KEY, &models).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let reviewed = handle.model_inventory().await.unwrap().entries.remove(0);
    handle
        .save_onboarding_draft(patch(json!({
            "vesselDisplayModelId":id,"vesselDisplayModelRevision":reviewed.target.revision()
        })))
        .await
        .unwrap();
    close(runtime).await;
    models["catalog"][0]["vendor"]["version"] = json!(2);
    repo.set(StageModelSettings::KEY, &models).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    assert!(matches!(
        handle.commit_starter("default", "").await,
        Err(OnboardingError::UnknownVessel)
    ));
    assert_eq!(
        handle.onboarding_state().await.unwrap(),
        OnboardingState::Required
    );
    let replacement = handle.model_inventory().await.unwrap().entries.remove(0);
    handle
        .save_onboarding_draft(patch(json!({
            "vesselDisplayModelId":id,"vesselDisplayModelRevision":replacement.target.revision()
        })))
        .await
        .unwrap();
    let card = handle.commit_starter("default", "").await.unwrap();
    let document: Value = serde_json::from_str(&handle.export_card(&card).await.unwrap()).unwrap();
    assert_eq!(
        document["data"]["extensions"]["airi"]["modules"]["displayModelId"],
        id
    );
    assert_eq!(
        repo.get::<Value>(StageModelSettings::KEY).unwrap().unwrap(),
        models
    );
    close(runtime).await;
}

#[tokio::test]
async fn legacy_text_fields_preserve_authored_strings_without_coercing_invalid_values() {
    for (input, name) in [
        (json!({}), Some("Richy")),
        (json!({"userName":"", "personaCardId":""}), Some("")),
        (
            json!({"userName":true,"personaCardId":1,"companionName":3,"llmProvider":false,"llmModel":1.5,
            "ttsModel":2,"ttsVoiceId":4,"sttModel":5,"vesselDisplayModelId":6,"ttsProvider":1,"sttProvider":false,"pacingPreset":7}),
            None,
        ),
    ] {
        let section = json!({(DRAFT):input});
        let (_directory, paths) = profile(&section);
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        let draft = handle.settings::<OnboardingSettings>().await.unwrap().draft;
        assert_eq!(draft["userName"].as_str(), name);
        assert_eq!(draft["personaCardId"], "relu");
        for key in [
            "companionName",
            "llmProvider",
            "llmModel",
            "ttsModel",
            "ttsVoiceId",
            "sttModel",
            "vesselDisplayModelId",
        ] {
            assert!(draft.get(key).is_none(), "{key}");
        }
        assert_eq!(draft["ttsProvider"], "kokoro-local");
        assert_eq!(draft["sttProvider"], "whisper-local");
        assert_eq!(draft["pacingPreset"], "balanced");
        close(runtime).await;
        assert_eq!(row(&paths), section);
    }
    let selected = json!({"userName":"Ada","personaCardId":"yuki","companionName":"","llmProvider":"openai",
        "llmModel":"gpt-x","ttsModel":"kokoro-v1","ttsVoiceId":"voice-9","sttModel":"whisper-large",
        "vesselDisplayModelId":"","ttsProvider":"piper-local","sttProvider":"openai-whisper","pacingPreset":"snappy"});
    let (_directory, paths) = profile(&json!({}));
    let runtime = Runtime::open(paths.clone()).unwrap();
    runtime
        .handle()
        .save_onboarding_draft(patch(selected.clone()))
        .await
        .unwrap();
    close(runtime).await;
    let runtime = Runtime::open(paths).unwrap();
    let draft = runtime
        .handle()
        .settings::<OnboardingSettings>()
        .await
        .unwrap()
        .draft;
    for (key, value) in patch(selected) {
        assert_eq!(draft[&key], value, "{key}");
    }
    close(runtime).await;
}

#[tokio::test]
async fn wizard_strips_credentials_not_shortcuts_module_flags_or_authored_voice() {
    let (_directory, paths) = profile(&json!({(DRAFT):{
        "llmProvider":"", "llmModel":"  ", "llmApiKey":"private-marker", "sttTriggerKey":"Ctrl+Space",
        "llmBaseUrl":"https://private-marker@host.invalid/path", "modules":{"custom-key":"private-marker"},
        "extra":{"records":[{"token":"private-marker","id":2}]}, "ttsVoiceId":"af_bella"
    }}));
    let runtime = Runtime::open(paths.clone()).unwrap();
    let handle = runtime.handle();
    let initial = handle.settings::<OnboardingSettings>().await.unwrap().draft;
    assert!(!initial.to_string().contains("private-marker"));
    assert!(initial["modules"].get("custom-key").is_none());
    handle.save_onboarding_draft(patch(json!({
        "userPrompt":"", "visionStrategy":"direct", "modules":{"custom-key":true,"secretKey":"private-marker"},
        "extra":{"quality":3,"password":"private-marker"}, "artistryComfyServerUrl":"https://private-marker@host.invalid"
    }))).await.unwrap();
    let saved = handle.settings::<OnboardingSettings>().await.unwrap().draft;
    assert_eq!(saved["ttsVoiceId"], "af_bella");
    assert_eq!(saved["modules"]["custom-key"], true);
    assert!(!saved.to_string().contains("private-marker"));
    handle.commit_starter("aria", "").await.unwrap();
    assert_eq!(
        handle.settings::<SpeechSettings>().await.unwrap().voice,
        "af_bella"
    );
    close(runtime).await;
    let raw = row(&paths);
    assert!(!raw.to_string().contains("private-marker"));
    assert_eq!(
        raw[DRAFT],
        json!({
            "llmModel":"  ", "sttTriggerKey":"Ctrl+Space", "llmBaseUrl":"https://host.invalid/path",
            "modules":{"custom-key":true}, "extra":{"records":[{"id":2}],"quality":3}, "ttsVoiceId":"af_bella",
            "userPrompt":"", "visionStrategy":"direct", "artistryComfyServerUrl":"https://host.invalid"
        })
    );
}

#[tokio::test]
async fn current_speech_selectors_win_then_trimmed_aliases_without_changing_raw_choices() {
    for (current, alias, expected) in [
        ("  service  ", " other ", "  service  "),
        (" ", " other ", "other"),
        ("", " other ", "other"),
        (" ", "", " "),
    ] {
        let mut section = json!({(DRAFT):{"ttsProvider":current,"sttProvider":current,"speechProvider":alias,"hearingProvider":alias}});
        let (_directory, paths) = profile(&section);
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        handle
            .save_onboarding_draft(patch(json!({"currentStep":"speech"})))
            .await
            .unwrap();
        let draft = handle.settings::<OnboardingSettings>().await.unwrap().draft;
        assert_eq!(draft["ttsProvider"], expected);
        assert_eq!(draft["sttProvider"], expected);
        assert!(draft.get("ttsVoiceId").is_none());
        close(runtime).await;
        section[DRAFT]["currentStep"] = json!("speech");
        assert_eq!(row(&paths), section);
    }
}

#[tokio::test]
async fn quiet_and_an_explicit_empty_vessel_override_the_starter_but_absence_does_not() {
    for (archetype, vessel, expected) in [
        ("quiet", Some("preset-vrm-1"), ""),
        ("muse", Some(""), ""),
        ("muse", None, "preset-vrm-1"),
        ("muse", Some("preset-vrm-1"), "preset-vrm-1"),
        // A retired Live2D preset resolves to its VRM replacement on read.
        ("muse", Some("preset-live2d-2"), "preset-vrm-1"),
    ] {
        let mut draft = json!({"experienceArchetype":archetype});
        if let Some(id) = vessel {
            draft["vesselDisplayModelId"] = json!(id);
        }
        let (_directory, paths) = profile(&json!({(DRAFT):draft}));
        let runtime = Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        let id = handle.commit_starter("default", "").await.unwrap();
        let document: Value =
            serde_json::from_str(&handle.export_card(&id).await.unwrap()).unwrap();
        let airi = &document["data"]["extensions"]["airi"];
        assert_eq!(airi["modules"]["displayModelId"], expected);
        assert_eq!(airi["active_state"]["displayModelId"], expected);
        // The authored ID survives in storage; no passive read rewrote it.
        let stored: Value = row(&paths);
        if let Some(id) = vessel {
            assert_eq!(stored[DRAFT]["vesselDisplayModelId"], id);
        }
        close(runtime).await;
    }
}
