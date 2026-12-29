// SPDX-License-Identifier: MIT
//! First-run choices used by the wizard and the profile-local starter commit.

use anima_core::settings::{
    ChatProviderSettings, ConsciousnessSettings, HearingSettings, OnboardingSettings,
    SettingsSection, SpeechSettings, StageModelSettings,
};
use anima_runtime::engines::MANAGED_WHISPER_MODEL;
use anima_runtime::models::{ModelAvailability, ModelImport, MODEL_ASSET_PREFIX};
use anima_runtime::onboarding::{pacing_preset_for_ttft, OnboardingError};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, ProviderKind, ProviderRepo, SettingsRepo, StoredProvider};
use serde_json::{json, Value};

#[test]
fn known_first_token_delays_preserve_signed_limits_and_exact_cutoffs() {
    for (ms, expected) in [
        (i64::MIN, "snappy"),
        (-1_000_000, "snappy"),
        (-2500, "snappy"),
        (-800, "snappy"),
        (-799, "snappy"),
        (-1, "snappy"),
        (0, "snappy"),
        (1, "snappy"),
        (799, "snappy"),
        (800, "balanced"),
        (801, "balanced"),
        (1650, "balanced"),
        (2499, "balanced"),
        (2500, "balanced"),
        (2501, "deep"),
        (100_000, "deep"),
        (i64::MAX, "deep"),
    ] {
        assert_eq!(pacing_preset_for_ttft(ms), expected, "{ms} ms");
    }
}

#[test]
fn known_delay_changes_only_at_800_and_2501_ms() {
    let mut previous = None;
    let mut bands = Vec::new();
    for ms in -1000..=4000 {
        let preset = pacing_preset_for_ttft(ms);
        if previous.replace(preset) != Some(preset) {
            bands.push((ms, preset));
        }
    }
    assert_eq!(
        bands,
        [(-1000, "snappy"), (800, "balanced"), (2501, "deep")]
    );
}

fn setup(
    draft: Value,
    providers: &[&str],
    sections: &[(&str, Value)],
) -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    {
        let db = Database::open(&paths.data.join("airi.sqlite")).unwrap();
        let settings = SettingsRepo::new(db.clone());
        settings
            .set(
                OnboardingSettings::KEY,
                &json!({"onboarding/v3-draft": draft}),
            )
            .unwrap();
        for (key, value) in sections {
            settings.set(key, value).unwrap();
        }
        let accounts = ProviderRepo::new(db);
        for (index, id) in providers.iter().enumerate() {
            accounts
                .upsert(&StoredProvider {
                    id: (*id).into(),
                    kind: ProviderKind::OpenAiCompatible,
                    config: json!({"model": "saved-model"}),
                    enabled: true,
                    updated_at: (providers.len() - index) as i64,
                    instance_id: String::new(),
                    label: String::new(),
                    is_primary: false,
                })
                .unwrap();
        }
    }
    (directory, Runtime::open(paths).unwrap())
}

#[tokio::test]
async fn a_reviewed_import_survives_launch_and_reopen_without_replacing_its_namesake_or_default() {
    let previous = json!({
        "id":"preset-vrm-1", "name":"Imported model", "format":"vrm", "source":"file",
        "file":"previous.vrm", "url":"", "vendor":{"private":true}
    });
    let (directory, runtime) = setup(
        json!({"personaCardId":"default"}),
        &[],
        &[(
            StageModelSettings::KEY,
            json!({"modelId":"preset-vrm-1", "catalog":[previous], "scale":1.5}),
        )],
    );
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let handle = runtime.handle();
    let first = handle
        .import_catalog_model("vrm", "vrm", ModelImport::default(), || {
            Ok((None, &b"first document"[..]))
        })
        .await
        .unwrap();
    let chosen = handle
        .import_catalog_model("vrm", "vrm", ModelImport::default(), || {
            Ok((None, &b"chosen document"[..]))
        })
        .await
        .unwrap();
    assert_ne!(chosen.id, first.id);
    assert_ne!(chosen.id, "preset-vrm-1");
    assert_eq!(chosen.availability, ModelAvailability::Imported);
    assert_eq!(
        handle
            .model_inventory()
            .await
            .unwrap()
            .default_id
            .as_deref(),
        Some("preset-vrm-1")
    );
    handle
        .save_onboarding_draft(serde_json::Map::from_iter([
            ("vesselDisplayModelId".into(), json!(chosen.id)),
            (
                "vesselDisplayModelRevision".into(),
                json!(chosen.target.revision()),
            ),
        ]))
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    let resumed = Runtime::open(paths.clone()).unwrap();
    let card = resumed
        .handle()
        .commit_starter("default", "")
        .await
        .unwrap();
    resumed.shutdown().await.unwrap();
    let reopened = Runtime::open(paths.clone()).unwrap();
    let handle = reopened.handle();
    let doc: Value = serde_json::from_str(&handle.export_card(&card).await.unwrap()).unwrap();
    let airi = &doc["data"]["extensions"]["airi"];
    assert_eq!(airi["active_state"]["displayModelId"], chosen.id);
    assert_eq!(airi["modules"]["displayModelId"], chosen.id);
    let stage = handle.settings::<StageModelSettings>().await.unwrap();
    assert_eq!(stage.model_id, "preset-vrm-1");
    let row = stage
        .catalog
        .iter()
        .find(|row| row.id == chosen.id)
        .unwrap();
    assert!(row.file.starts_with(MODEL_ASSET_PREFIX));
    assert_ne!(row.file, chosen.id);
    let file = handle.model_asset_path("vrm", &row.file).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"chosen document");
    let repo = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    let saved: Value = repo.get(StageModelSettings::KEY).unwrap().unwrap();
    assert_eq!(saved["catalog"][0], previous);
    assert_eq!(saved["scale"], 1.5);
    std::fs::remove_file(file).unwrap();
    let inventory = handle.model_inventory().await.unwrap();
    let selected = inventory
        .entries
        .iter()
        .find(|row| row.id == chosen.id)
        .unwrap();
    assert_eq!(selected.availability, ModelAvailability::Missing);
    assert!(selected.target.same_descriptor(&chosen.target));
    assert_eq!(
        inventory
            .entries
            .iter()
            .find(|row| row.id == first.id)
            .unwrap()
            .availability,
        ModelAvailability::Imported
    );
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn launch_keeps_the_registered_order_and_pairs_the_selected_provider_with_its_starter() {
    for (starter, ids, override_id, fallback, engine, voice) in [
        (
            "aria",
            &["openai", "kilo"][..],
            None,
            "kilo",
            "pocket-tts-local",
            "airi_aria",
        ),
        (
            "default",
            &["groq", "kilo", "web-llm"],
            Some("groq"),
            "groq",
            "kokoro-local",
            "af_bella",
        ),
        (
            "aria",
            &["web-llm", "kilo"],
            Some(" groq "),
            " groq ",
            "kokoro-local",
            "af_sarah",
        ),
        (
            "default",
            &["kilo"],
            Some(" "),
            " ",
            "kokoro-local",
            "af_bella",
        ),
        (
            "aria",
            &["webllm"],
            Some("Groq"),
            "Groq",
            "moss-nano-local",
            "airi_aria",
        ),
    ] {
        let draft =
            json!({"personaCardId": starter, "llmProvider": override_id, "ttsProvider": engine});
        let (_directory, runtime) = setup(draft, ids, &[]);
        let handle = runtime.handle();
        let id = handle.commit_starter(starter, "").await.unwrap();
        let document: Value =
            serde_json::from_str(&handle.export_card(&id).await.unwrap()).unwrap();
        let expected = if override_id.is_none() && cfg!(target_os = "ios") {
            "apple-core-ai"
        } else {
            fallback
        };
        let airi = &document["data"]["extensions"]["airi"];
        assert_eq!(document["data"]["tags"], json!(["starter", starter]));
        assert_eq!(airi["generation"]["provider"], expected);
        assert_eq!(airi["modules"]["consciousness"]["provider"], expected);
        assert_eq!(
            handle
                .settings::<ChatProviderSettings>()
                .await
                .unwrap()
                .active_provider,
            expected
        );
        assert_eq!(
            handle
                .settings::<ConsciousnessSettings>()
                .await
                .unwrap()
                .active_provider,
            expected
        );
        let speech = handle.settings::<SpeechSettings>().await.unwrap();
        assert_eq!(speech.active_provider, engine);
        assert_eq!(speech.voice, voice);
        let accounts = handle.providers().await.unwrap();
        assert!(accounts
            .iter()
            .map(|account| account.id.as_str())
            .eq(ids.iter().copied()));
        assert!(accounts
            .iter()
            .all(|account| account.enabled && account.model == "saved-model"));
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn changing_accounts_clears_stale_local_selectors_but_not_the_new_accounts_model() {
    for (draft, speech_id, speech_model, voice, hearing_id, hearing_model) in [
        (
            json!({
                "ttsProvider": " ", "speechProvider": " kokoro:work ", "ttsModel": "q4",
                "sttProvider": " ", "hearingProvider": " whisper-local:work ",
                "sttModel": "onnx-community/whisper-tiny"
            }),
            "kokoro:work",
            "",
            "af_sarah",
            "whisper-local:work",
            "",
        ),
        (
            json!({
                "ttsProvider": "openai-audio-speech:pocket", "speechProvider": "moss", "ttsModel": "q4",
                "sttProvider": "openai-audio-transcription:work", "hearingProvider": "whisper-local",
                "sttModel": "custom"
            }),
            "openai-audio-speech:pocket",
            "q4",
            "",
            "openai-audio-transcription:work",
            "custom",
        ),
        (
            json!({
                "ttsProvider": "openai-audio-speech:work", "ttsVoiceId": " alloy ",
                "sttProvider": "openai-compatible-audio-transcription:work", "sttModel": "whisper-1"
            }),
            "openai-audio-speech:work",
            "",
            "alloy",
            "openai-compatible-audio-transcription:work",
            "whisper-1",
        ),
    ] {
        let (_directory, runtime) = setup(
            draft,
            &[],
            &[
                (
                    SpeechSettings::KEY,
                    json!({
                        "activeProvider": "kokoro-local:old", "activeModel": "old.onnx",
                        "voice": "private-local-voice", "enabled": false
                    }),
                ),
                (
                    HearingSettings::KEY,
                    json!({
                        "activeProvider": "whisper-local:old", "activeModel": "custom",
                        "activeCustomModel": "/private/old.ggml"
                    }),
                ),
            ],
        );
        let handle = runtime.handle();
        handle.commit_starter("aria", "").await.unwrap();
        let speech = handle.settings::<SpeechSettings>().await.unwrap();
        assert_eq!(speech.active_provider, speech_id);
        assert_eq!(speech.active_model, speech_model);
        assert_eq!(speech.voice, voice);
        assert!(!speech.enabled);
        let hearing = handle.settings::<HearingSettings>().await.unwrap();
        assert_eq!(hearing.active_provider, hearing_id);
        assert_eq!(hearing.active_model, hearing_model);
        assert!(hearing.active_custom_model.is_empty());
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn explicit_hearing_resets_and_account_switches_do_not_resurrect_private_files() {
    for (edit, provider, model) in [
        (json!({"sttModel":""}), "whisper-local:work", ""),
        (
            json!({"sttModel":"onnx-community/whisper-tiny"}),
            "whisper-local:work",
            "",
        ),
        (
            json!({"sttModel":" /private/new.bin "}),
            "whisper-local:work",
            "/private/new.bin",
        ),
        (json!({"sttProvider":"whisper-local"}), "whisper-local", ""),
        (
            json!({"hearingProvider":"whisper-local:*"}),
            "whisper-local:*",
            "",
        ),
        (
            json!({"sttProvider":"openai-audio-transcription:work"}),
            "openai-audio-transcription:work",
            "",
        ),
    ] {
        let (_directory, runtime) = setup(
            json!({}),
            &[],
            &[(
                HearingSettings::KEY,
                json!({"activeProvider":"whisper-local:work", "activeModel":"custom",
                       "activeCustomModel":"/private/old.bin", "autoSendEnabled":false}),
            )],
        );
        let handle = runtime.handle();
        handle
            .save_onboarding_draft(edit.as_object().unwrap().clone())
            .await
            .unwrap();
        let route = handle.voice_route().unwrap();
        handle.commit_starter("default", "").await.unwrap();
        assert!(route.input_changed());
        let hearing = handle.settings::<HearingSettings>().await.unwrap();
        assert_eq!(hearing.active_provider, provider);
        assert_eq!(hearing.active_model, model);
        assert!(hearing.active_custom_model.is_empty());
        assert!(!hearing.auto_send_enabled);
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn an_unavailable_local_profile_route_never_becomes_an_implicit_cloud_choice() {
    for (key, selected) in [
        (ChatProviderSettings::KEY, "web-llm:study"),
        (ConsciousnessSettings::KEY, "WebLLM"),
        (ChatProviderSettings::KEY, "apple-core-ai:private"),
        (ConsciousnessSettings::KEY, "web-rwkv"),
        (ChatProviderSettings::KEY, "moondream-local"),
        (ConsciousnessSettings::KEY, "blip-local"),
    ] {
        let (_directory, runtime) = setup(
            json!({"quickStart":true}),
            &["kilo"],
            &[(
                key,
                json!({"activeProvider":selected, "activeModel":"local-model"}),
            )],
        );
        let handle = runtime.handle();
        let chat = handle.settings::<ChatProviderSettings>().await.unwrap();
        let reasoning = handle.settings::<ConsciousnessSettings>().await.unwrap();
        assert!(matches!(
            handle.commit_starter("default", "").await,
            Err(OnboardingError::InvalidReasoning)
        ));
        assert_eq!(
            handle.settings::<ChatProviderSettings>().await.unwrap(),
            chat
        );
        assert_eq!(
            handle.settings::<ConsciousnessSettings>().await.unwrap(),
            reasoning
        );
        assert!(handle.cards().await.unwrap().is_empty());
        handle
            .save_onboarding_draft(serde_json::Map::from_iter([(
                "llmProvider".into(),
                json!("ollama:web-llm"),
            )]))
            .await
            .unwrap();
        handle.commit_starter("default", "").await.unwrap();
        assert_eq!(
            handle
                .settings::<ChatProviderSettings>()
                .await
                .unwrap()
                .active_provider,
            "ollama:web-llm"
        );
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn quick_start_cannot_replace_retired_profile_routes_with_factory_defaults() {
    let (_directory, runtime) = setup(
        json!({"quickStart":true}),
        &["groq"],
        &[
            (
                ChatProviderSettings::KEY,
                json!({"activeProvider":"anthropic:work"}),
            ),
            (
                SpeechSettings::KEY,
                json!({"activeProvider":"microsoft-speech", "enabled":true}),
            ),
            (
                HearingSettings::KEY,
                json!({"activeProvider":"deepgram-transcription:home"}),
            ),
        ],
    );
    let handle = runtime.handle();
    for (field, replacement) in [
        ("llmProvider", "groq"),
        ("ttsProvider", "speech-noop"),
        ("sttProvider", "whisper-local"),
    ] {
        let error = handle.commit_starter("default", "").await.unwrap_err();
        assert!(matches!(
            (field, error),
            ("llmProvider", OnboardingError::InvalidReasoning)
                | ("ttsProvider", OnboardingError::InvalidSpeech)
                | ("sttProvider", OnboardingError::InvalidHearing)
        ));
        assert!(handle.cards().await.unwrap().is_empty());
        handle
            .save_onboarding_draft(serde_json::Map::from_iter([(
                field.into(),
                json!(replacement),
            )]))
            .await
            .unwrap();
    }
    assert_eq!(
        handle
            .settings::<ChatProviderSettings>()
            .await
            .unwrap()
            .active_provider,
        "anthropic:work"
    );
    assert_eq!(
        handle
            .settings::<SpeechSettings>()
            .await
            .unwrap()
            .active_provider,
        "microsoft-speech"
    );
    assert_eq!(
        handle
            .settings::<HearingSettings>()
            .await
            .unwrap()
            .active_provider,
        "deepgram-transcription:home"
    );
    handle.commit_starter("default", "").await.unwrap();
    assert_eq!(
        handle
            .settings::<ChatProviderSettings>()
            .await
            .unwrap()
            .active_provider,
        "groq"
    );
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert_eq!(speech.active_provider, "speech-noop");
    assert!(!speech.enabled);
    assert_eq!(
        handle
            .settings::<HearingSettings>()
            .await
            .unwrap()
            .active_provider,
        "whisper-local"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn retired_draft_routes_require_an_explicit_replacement_before_launch() {
    for (field, removed, replacement) in [
        ("llmProvider", " anthropic:work ", "openai:anthropic"),
        ("visionProvider", "google-generative-ai:*", "ollama"),
        ("speechProvider", "elevenlabs-native:work", "speech-noop"),
        ("ttsProvider", "AZURE-SPEECH", "kokoro-local"),
        (
            "hearingProvider",
            "deepgram-transcription:work",
            "whisper-local",
        ),
        (
            "sttProvider",
            "browser-web-speech-api",
            "openai-audio-transcription",
        ),
    ] {
        let (_directory, runtime) = setup(
            json!({(field):removed, "modules":{"vision":true}, "userName":"Ada"}),
            &["groq"],
            &[],
        );
        let handle = runtime.handle();
        let original = handle.onboarding_for_setup().await.unwrap();
        let error = handle.commit_starter("aria", "").await.unwrap_err();
        assert!(matches!(
            (field, error),
            ("llmProvider", OnboardingError::InvalidReasoning)
                | ("visionProvider", OnboardingError::InvalidVision)
                | (
                    "speechProvider" | "ttsProvider",
                    OnboardingError::InvalidSpeech
                )
                | (
                    "hearingProvider" | "sttProvider",
                    OnboardingError::InvalidHearing
                )
        ));
        assert_eq!(handle.onboarding_for_setup().await.unwrap(), original);
        assert!(handle.cards().await.unwrap().is_empty());
        assert!(handle
            .saved_settings::<ChatProviderSettings>()
            .await
            .unwrap()
            .is_none());
        assert!(handle
            .saved_settings::<SpeechSettings>()
            .await
            .unwrap()
            .is_none());
        assert!(handle
            .saved_settings::<HearingSettings>()
            .await
            .unwrap()
            .is_none());
        let key = match field {
            "speechProvider" => "ttsProvider",
            "hearingProvider" => "sttProvider",
            _ => field,
        };
        handle
            .save_onboarding_draft(serde_json::Map::from_iter([(
                key.into(),
                json!(replacement),
            )]))
            .await
            .unwrap();
        handle.commit_starter("aria", "").await.unwrap();
        let setup = handle.settings::<OnboardingSettings>().await.unwrap();
        assert!(setup.completed);
        assert_eq!(setup.draft[key], replacement);
        assert_eq!(setup.draft["userName"], "Ada");
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn a_managed_whisper_marker_cannot_become_a_cloud_model_on_launch() {
    let (_directory, runtime) = setup(
        json!({"sttProvider":"openai-audio-transcription:work", "sttModel":MANAGED_WHISPER_MODEL}),
        &[],
        &[(
            HearingSettings::KEY,
            json!({"activeProvider":"whisper-local", "activeModel":"/private/old.bin"}),
        )],
    );
    let handle = runtime.handle();
    let before = handle.settings::<HearingSettings>().await.unwrap();
    let route = handle.voice_route().unwrap();
    assert!(matches!(
        handle.commit_starter("default", "").await,
        Err(OnboardingError::InvalidHearing)
    ));
    assert!(!route.input_changed());
    assert_eq!(handle.settings::<HearingSettings>().await.unwrap(), before);
    assert!(
        !handle
            .settings::<OnboardingSettings>()
            .await
            .unwrap()
            .completed
    );
    runtime.shutdown().await.unwrap();
}

// Restoring and saving the wizard must not turn a substring of an account
// name into an instruction to replace its voice or enable local playback.
async fn launch_after_edit(input: &str, restored: &str, provider: &str, voice: &str) {
    let (_directory, runtime) = setup(
        json!({"ttsProvider":input}),
        &[provider],
        &[(
            SpeechSettings::KEY,
            json!({
                "activeProvider":provider, "voice":"account-voice", "enabled":false
            }),
        )],
    );
    let handle = runtime.handle();
    let draft = handle.settings::<OnboardingSettings>().await.unwrap().draft;
    assert_eq!(draft["ttsProvider"], restored, "restoring {input:?}");
    handle
        .save_onboarding_draft(serde_json::Map::from_iter([(
            "currentStep".into(),
            json!("finale"),
        )]))
        .await
        .unwrap();
    let saved = handle.settings::<OnboardingSettings>().await.unwrap();
    assert_eq!(saved.draft["ttsProvider"], restored, "saving {input:?}");
    handle.commit_starter("aria", "").await.unwrap();
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert_eq!(speech.active_provider, provider, "launching {input:?}");
    assert_eq!(speech.voice, voice, "launching {input:?}");
    assert!(!speech.enabled);
    let selected = handle
        .provider_account(&speech.active_provider, "")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.id, provider);
    assert_eq!(selected.model.as_deref(), Some("saved-model"));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn only_real_engine_ids_apply_starter_voices_after_draft_restore_and_save() {
    for (input, expected) in [
        ("kokoro-local", "af_sarah"),
        ("pocket-tts-local", "airi_aria"),
        ("moss-nano-local", "airi_aria"),
        ("KOKORO Q4", "account-voice"),
        ("Pocket English", "account-voice"),
        ("Pocket-French", "account-voice"),
        ("My-Moss-Engine", "account-voice"),
        ("moss-pocket-kokoro", "account-voice"),
        ("moss-pocket", "account-voice"),
        ("kokoro-moss", "account-voice"),
        ("openai-compatible-audio-speech", "account-voice"),
        ("OpenAI", "account-voice"),
    ] {
        launch_after_edit(input, input, input, expected).await;
    }
    launch_after_edit("", "kokoro-local", "kokoro-local", "af_sarah").await;
}

#[tokio::test]
async fn embedded_engine_names_do_not_redirect_a_saved_account_or_replace_its_voice() {
    for id in [
        "XXKOKOROYY",
        "KoKoRo-local",
        "my-POCKET-engine",
        "theMOSSvoice",
        "_kokoro_",
        "123pocket456",
        "\u{2603}moss\u{2603}",
        "pocketbook",
        "kokoros",
        "mossy",
        "KOKORO-LOCAL",
    ] {
        launch_after_edit(id, id, id, "account-voice").await;
    }
}

#[tokio::test]
async fn incomplete_and_padded_ids_survive_in_the_draft_without_borrowing_a_local_voice() {
    for id in [
        "koko",
        "kokor",
        "ko koro",
        "pocke",
        "poket",
        "mos",
        "mosquito",
        "k ok oro",
        "CloudStudio",
        "gpt-4o-mini-tts",
        "CUSTOM-SPEECH",
    ] {
        launch_after_edit(id, id, id, "account-voice").await;
    }
    for (input, selected) in [
        (" OpenAI ", "OpenAI"),
        ("\tcloud\n", "cloud"),
        (" ", "saved-speech"),
        ("  ", "saved-speech"),
    ] {
        launch_after_edit(input, input, selected, "account-voice").await;
    }
}
