// SPDX-License-Identifier: MIT
//! Onboarding draft normalization, first-run flags, starter catalog and speech
//! provider rules, exercised against the real runtime.

use anima_core::settings::{OnboardingSettings, SpeechSettings, onboarding_module_preset};
use anima_runtime::onboarding::{OnboardingError, OnboardingState};
use anima_runtime::provider_tools::ProviderToolsError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use serde_json::{Value, json};

fn profile() -> (tempfile::TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

fn database(paths: &ProfilePaths) -> Database {
    std::fs::create_dir_all(&paths.data).unwrap();
    Database::open(&paths.data.join("airi.sqlite")).unwrap()
}

fn stored_document(paths: &ProfilePaths, id: &str) -> Value {
    let text = database(paths)
        .with_connection(|connection| {
            Ok(
                connection.query_row("SELECT document FROM cards WHERE id = ?1", [id], |row| {
                    row.get::<_, String>(0)
                })?,
            )
        })
        .unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn non_string_draft_archetype_and_modules_fall_back_to_casual() {
    let settings: OnboardingSettings = serde_json::from_value(json!({
        "onboarding/v3-draft": {"experienceArchetype": 42, "modules": "not-a-map"}
    }))
    .unwrap();
    assert_eq!(settings.draft["experienceArchetype"], "casual");
    assert_eq!(
        settings.draft["modules"],
        onboarding_module_preset("casual")
    );
    assert_eq!(settings.draft["personaCardId"], "relu");

    let copilot: OnboardingSettings = serde_json::from_value(json!({
        "onboarding/v3-draft": {
            "experienceArchetype": "copilot",
            "personaCardId": "yuki",
            "modules": {"vision": true}
        }
    }))
    .unwrap();
    assert_eq!(copilot.draft["experienceArchetype"], "copilot");
    assert_eq!(copilot.draft["personaCardId"], "yuki");
    assert_eq!(copilot.draft["modules"]["vision"], true);
    assert_eq!(copilot.draft["modules"]["hearing"], true);
    assert_eq!(copilot.draft["modules"]["emotions"], false);
}

#[tokio::test]
async fn first_run_gate_requires_explicit_v3_boolean_flags() {
    for (stored, expected) in [
        (json!({}), OnboardingState::Required),
        (
            json!({"onboarding/v3-completed": false, "onboarding/v3-skipped": false}),
            OnboardingState::Required,
        ),
        (
            json!({"onboarding/v3-completed": true}),
            OnboardingState::Completed,
        ),
        (
            json!({"onboarding/v3-completed": false, "onboarding/v3-skipped": true}),
            OnboardingState::Skipped,
        ),
        (
            json!({"onboarding/v3-completed": true, "onboarding/v3-skipped": true}),
            OnboardingState::Completed,
        ),
        (
            json!({
                "onboarding/v1-completed": true,
                "onboarding/completed": true,
                "onboarding/skipped": true
            }),
            OnboardingState::Required,
        ),
        (
            json!({"onboarding/v3-draft": {"done": true}, "theme": "dark"}),
            OnboardingState::Required,
        ),
    ] {
        let (_directory, paths) = profile();
        SettingsRepo::new(database(&paths))
            .set("settings/onboarding", &stored)
            .unwrap();
        let runtime = Runtime::open(paths).unwrap();
        assert_eq!(
            runtime.handle().onboarding_state().await.unwrap(),
            expected,
            "{stored}"
        );
        runtime.shutdown().await.unwrap();
    }

    for stored in [
        json!({"onboarding/v3-completed": "true", "onboarding/v3-skipped": "true"}),
        json!({"onboarding/v3-completed": 1, "onboarding/v3-skipped": 1}),
        json!({"onboarding/v3-completed": null, "onboarding/v3-skipped": null}),
        json!({"onboarding/v3-completed": {"value": true}, "onboarding/v3-skipped": [true]}),
    ] {
        let (_directory, paths) = profile();
        SettingsRepo::new(database(&paths))
            .set("settings/onboarding", &stored)
            .unwrap();
        let runtime = Runtime::open(paths.clone()).unwrap();
        assert!(
            matches!(
                runtime.handle().onboarding_state().await,
                Err(OnboardingError::Store)
            ),
            "{stored}"
        );
        runtime.shutdown().await.unwrap();
        let store = SettingsRepo::new(database(&paths));
        assert_eq!(
            store.get::<Value>("settings/onboarding").unwrap(),
            Some(stored)
        );
        let cards: i64 = database(&paths)
            .with_connection(|connection| {
                Ok(connection.query_row("SELECT COUNT(*) FROM cards", [], |row| row.get(0))?)
            })
            .unwrap();
        assert_eq!(cards, 0);
    }
}

#[tokio::test]
async fn snappy_thinking_is_enabled_in_the_saved_relu_card() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let h = runtime.handle();
    h.update::<OnboardingSettings>(|s| {
        s.draft["userName"] = json!("Richy");
        s.draft["llmProvider"] = json!("openai");
        s.draft["modules"]["thinking"] = json!(true);
        s.draft["pacingPreset"] = json!("snappy");
    })
    .await
    .unwrap();
    let id = h.commit_starter("default", "ReLU").await.unwrap();
    assert!(!id.is_empty());
    runtime.shutdown().await.unwrap();
    let document = stored_document(&paths, &id);
    assert_eq!(document["data"]["name"], "ReLU");
    let pacing = &document["data"]["extensions"]["airi"]["acting"]["pacing"];
    assert_eq!(pacing["enabled"], true);
    assert_eq!(pacing["pacingProfile"], "snappy");
}

#[tokio::test]
async fn starter_catalog_commits_known_personas_and_falls_back_for_unknown_ids() {
    let mut vessels = Vec::new();
    for (starter, name, vessel) in [
        ("default", "ReLU", "preset-live2d-2"),
        ("aria", "Dr. Aria", "preset-vrm-1"),
        ("lupin", "Lupin", "preset-vrm-2"),
    ] {
        let (_directory, paths) = profile();
        let runtime = Runtime::open(paths.clone()).unwrap();
        let id = runtime.handle().commit_starter(starter, "").await.unwrap();
        runtime.shutdown().await.unwrap();
        let document = stored_document(&paths, &id);
        assert_eq!(document["data"]["name"], name);
        assert_eq!(document["data"]["nickname"], name);
        assert_eq!(document["data"]["tags"], json!(["starter", starter]));
        assert_eq!(
            document["data"]["extensions"]["airi"]["modules"]["displayModelId"],
            vessel
        );
        assert_eq!(
            document["data"]["extensions"]["airi"]["active_state"]["displayModelId"],
            vessel
        );
        assert!(
            document["data"]["description"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
        );
        assert!(
            document["data"]["personality"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
        );
        assert!(
            document["data"]["system_prompt"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
        );
        vessels.push(vessel);
    }
    vessels.sort_unstable();
    vessels.dedup();
    assert_eq!(vessels.len(), 3);

    for unknown in [
        "unknown",
        "",
        " ",
        "aria ",
        " aria",
        " aria ",
        "Default",
        "DEFAULT",
        "ARIA",
        "Lupin",
        "default\n",
        "aria\n",
        "aria2",
        "2aria",
        "ar",
        "lupi",
        "default-default",
    ] {
        let (_directory, paths) = profile();
        let runtime = Runtime::open(paths.clone()).unwrap();
        let id = runtime.handle().commit_starter(unknown, "").await.unwrap();
        runtime.shutdown().await.unwrap();
        let document = stored_document(&paths, &id);
        assert_eq!(document["data"]["name"], "ReLU", "starter={unknown:?}");
        assert_eq!(
            document["data"]["tags"],
            json!(["starter", "default"]),
            "starter={unknown:?}"
        );
        assert_eq!(
            document["data"]["extensions"]["airi"]["modules"]["displayModelId"], "preset-live2d-2",
            "starter={unknown:?}"
        );
    }

    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let voices = runtime
        .handle()
        .provider_voices("kokoro-local")
        .await
        .unwrap();
    for voice in ["af_bella", "af_sarah", "af_nicole"] {
        assert!(
            voices.voices.iter().any(|entry| entry.id == voice),
            "{voice}"
        );
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn unknown_starter_uses_relu_with_trimmed_user_and_saved_provider() {
    for (user_name, expected_name) in [(" ", "there"), (" Ada ", "Ada")] {
        let (_directory, paths) = profile();
        SettingsRepo::new(database(&paths))
            .set(
                "settings/onboarding",
                &json!({
                    "onboarding/v3-draft": {
                        "userName": user_name,
                        "llmProvider": "prov-9",
                        "llmModel": "model-9"
                    }
                }),
            )
            .unwrap();
        let runtime = Runtime::open(paths.clone()).unwrap();
        let id = runtime
            .handle()
            .commit_starter("mystery-x", "")
            .await
            .unwrap();
        runtime.shutdown().await.unwrap();
        let document = stored_document(&paths, &id);
        assert_eq!(
            document["data"]["first_mes"],
            format!(
                "Good morning, {expected_name}! Nya~ I've been waiting for the screen to light up. Did you sleep well?"
            )
        );
        assert!(
            document["data"]["mes_example"]
                .as_str()
                .unwrap()
                .starts_with("{{user}}: ReLU")
        );
        let airi = &document["data"]["extensions"]["airi"];
        assert_eq!(
            airi["modules"]["consciousness"],
            json!({"provider": "prov-9", "model": "model-9"})
        );
        assert_eq!(airi["generation"]["provider"], "prov-9");
        assert_eq!(airi["generation"]["model"], "model-9");
        assert_eq!(airi["modules"]["displayModelId"], "preset-live2d-2");
        assert_eq!(airi["active_state"]["displayModelId"], "preset-live2d-2");
    }
}

#[tokio::test]
async fn speech_voice_choice_is_stored_for_every_starter() {
    for starter in ["default", "aria", "lupin"] {
        let (_directory, paths) = profile();
        SettingsRepo::new(database(&paths))
            .set(
                "settings/onboarding",
                &json!({
                    "onboarding/v3-draft": {
                        "modules": {"speech": true},
                        "ttsProvider": "pocket-tts-local",
                        "ttsVoiceId": "airi_relu"
                    }
                }),
            )
            .unwrap();
        let runtime = Runtime::open(paths.clone()).unwrap();
        runtime.handle().commit_starter(starter, "").await.unwrap();
        let speech = runtime.handle().settings::<SpeechSettings>().await.unwrap();
        assert_eq!(speech.active_provider, "pocket-tts-local", "{starter}");
        assert_eq!(speech.voice, "airi_relu", "{starter}");
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn speech_provider_aliases_normalize_and_unknown_ids_stay_verbatim() {
    let (_directory, paths) = profile();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    for (alias, canonical) in [
        ("kokoro", "kokoro-local"),
        ("pocket", "pocket-tts-local"),
        ("moss", "moss-nano-local"),
        ("ming3", "ming3-local"),
        ("elevenlabs-native", "elevenlabs"),
    ] {
        assert_eq!(
            handle.provider_capabilities(alias).await.unwrap(),
            handle.provider_capabilities(canonical).await.unwrap(),
            "{alias}"
        );
    }
    for unknown in [
        "kokoros",
        "pocketbook",
        "mossy",
        "Kokoro",
        "KOKORO-LOCAL",
        "totally-bogus",
    ] {
        assert!(
            matches!(
                handle.provider_capabilities(unknown).await,
                Err(ProviderToolsError::UnknownProvider)
            ),
            "{unknown}"
        );
    }
    runtime.shutdown().await.unwrap();
}
