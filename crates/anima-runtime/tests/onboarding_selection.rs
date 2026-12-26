// SPDX-License-Identifier: MIT
//! First-run choices used by the wizard and the profile-local starter commit.

use anima_core::settings::{
    ChatProviderSettings, ConsciousnessSettings, HearingSettings, OnboardingSettings,
    SettingsSection, SpeechSettings,
};
use anima_runtime::onboarding::pacing_preset_for_ttft;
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
            None,
            "web-llm",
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
                "sttProvider": "deepgram-transcription:work", "sttModel": "nova-3"
            }),
            "openai-audio-speech:work",
            "",
            "alloy",
            "deepgram-transcription:work",
            "nova-3",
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
        ("elevenlabs", "account-voice"),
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
        "ElevenLabs",
        "gpt-4o-mini-tts",
        "AZURE-SPEECH",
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
