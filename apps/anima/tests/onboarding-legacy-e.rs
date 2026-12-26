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

#[cfg(feature = "ui-test")]
mod analysis {
    use super::*;
    use anima_app::{State, test_app_with_runtime};
    use anima_runtime::downloads::{DownloadError, DownloadState, ModelId, ModelSnapshot};
    use anima_runtime::providers::ProviderEdit;
    use rune::rune_json::Value as Node;
    use rune::{Env, Runtime as Ui};
    use std::time::{Duration, Instant};

    const DT: f64 = 1.0 / 60.0;
    const SIZE: (f32, f32) = (390., 780.);

    fn run<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn open(paths: &ProfilePaths) -> Ui<State> {
        SettingsRepo::new(database(paths))
            .set(
                "settings/onboarding",
                &json!({"onboarding/v3-draft": {
                    "currentStep":"screen", "quickStart":false,
                    "modules":{"screen":true,"proactivity":true,"vision":true},
                    "screenWatcherEnabled":true, "heartbeatsEnabled":false,
                    "visionProvider":"openai:analysis"
                }}),
            )
            .unwrap();
        let runtime = Runtime::open(paths.clone()).unwrap();
        let mut ui = test_app_with_runtime("onboarding", SIZE, runtime)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        shows(&mut ui, "setup-screen-enabled", "Screen interest: On");
        ui
    }

    fn node<'a>(tree: &'a Node, key: &str) -> Option<&'a Node> {
        if tree.get("key").and_then(Node::as_str) == Some(key) {
            return Some(tree);
        }
        tree.get("children")?
            .as_array()?
            .iter()
            .find_map(|child| node(child, key))
    }

    #[track_caller]
    fn shows(ui: &mut Ui<State>, key: &str, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(DT);
            if node(&ui.accessibility_json(), key).is_some_and(|n| n.to_string().contains(text)) {
                return;
            }
            assert!(Instant::now() < deadline, "{key} did not show {text}");
            std::thread::yield_now();
        }
    }

    fn press(ui: &mut Ui<State>, key: &str) {
        ui.update(|_, tx| {
            tx.instant();
            tx.scroll_into_view(key);
        });
        ui.frame(DT);
        ui.click(key);
        ui.frame(DT);
    }

    // Exercise the production receipt renderer without starting a network request.
    fn receipt(ui: &mut Ui<State>, revision: u64, verified: bool, state: DownloadState) {
        ui.update(move |s, _| {
            s.preview_model_snapshot(ModelSnapshot {
                id: ModelId::Moondream,
                revision,
                verified,
                state,
            });
        });
        ui.frame(DT);
    }

    #[test]
    fn vision_account_and_ocr_stay_distinct_from_moondream_downloads_and_capture() {
        let (_dir, paths) = profile();
        let mut ui = open(&paths);
        press(&mut ui, "setup-screen-external");
        shows(&mut ui, "setup-screen-external-guide", "API key");
        shows(&mut ui, "setup-screen-external-guide", "off this device");
        shows(
            &mut ui,
            "setup-screen-external-status",
            "Unconfigured. No saved account",
        );
        press(&mut ui, "setup-screen-ocr");
        shows(&mut ui, "setup-screen-ocr", "Lightweight OCR");
        shows(&mut ui, "setup-screen-ocr-guide", "Read text only");
        shows(&mut ui, "setup-screen-ocr-guide", "on this device");
        shows(
            &mut ui,
            "setup-analysis-preference",
            "text recognition (OCR)",
        );
        assert!(ui.find("setup-screen-external-status").is_none());
        assert!(ui.find("model-moondream-review").is_none());

        let handle = ui.state.runtime_handle().unwrap();
        run(handle.save_provider(ProviderEdit {
            id: "openai".into(),
            instance_id: "analysis".into(),
            enabled: true,
            api_key: Some("private-analysis-canary".into()),
            model: "saved-model".into(),
            ..Default::default()
        }))
        .unwrap();
        press(&mut ui, "setup-screen-external");
        shows(
            &mut ui,
            "setup-screen-external-status",
            "saved account enabled. Connection and image support not tested",
        );
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("private-analysis-canary")
        );

        press(&mut ui, "setup-screen-moondream");
        shows(&mut ui, "setup-screen-moondream", "Moondream VLM");
        shows(
            &mut ui,
            "setup-screen-moondream-guide",
            "neither required for this download nor a guarantee",
        );
        shows(&mut ui, "model-moondream-status", "Not downloaded.");
        shows(&mut ui, "model-moondream-review", "Download model");
        assert!(ui.find("setup-screen-external-status").is_none());
        assert!(ui.find("model-moondream-start").is_none());
        press(&mut ui, "model-moondream-review");
        shows(&mut ui, "model-moondream-start", "Start download");
        shows(
            &mut ui,
            "model-moondream",
            "Downloads continue when you leave this page.",
        );
        shows(&mut ui, "model-moondream", "SHA-256 checksum");
        press(&mut ui, "setup-screen-ocr");
        assert!(ui.find("model-moondream-start").is_none());
        press(&mut ui, "setup-screen-moondream");
        shows(&mut ui, "model-moondream-status", "Not downloaded.");
        assert!(ui.find("model-moondream-start").is_none());

        receipt(&mut ui, 10_001, true, DownloadState::Idle);
        shows(
            &mut ui,
            "model-moondream-verified",
            "Downloaded and verified.",
        );
        let bytes = ModelId::Moondream.info().bytes;
        receipt(
            &mut ui,
            10_002,
            true,
            DownloadState::Downloading {
                received: bytes.div_ceil(2),
            },
        );
        shows(&mut ui, "model-moondream-status", "Downloading · 50%");
        shows(&mut ui, "model-moondream-cancel", "Cancel download");
        receipt(&mut ui, 10_003, true, DownloadState::Cancelled);
        shows(&mut ui, "model-moondream-status", "Download cancelled.");
        shows(
            &mut ui,
            "model-moondream-verified",
            "A verified file is available.",
        );
        receipt(
            &mut ui,
            10_004,
            true,
            DownloadState::Downloading { received: bytes },
        );
        shows(&mut ui, "model-moondream", "Verifying the file");
        assert!(ui.find("model-moondream-verified").is_none());
        receipt(&mut ui, 10_005, true, DownloadState::Idle);
        shows(
            &mut ui,
            "model-moondream-verified",
            "Download complete. File verified.",
        );
        assert!(ui.find("model-moondream-cancel").is_none());
        shows(
            &mut ui,
            "setup-screen-moondream-guide",
            "cannot run Moondream",
        );
        shows(&mut ui, "setup-screen-moondream-guide", "no screen access");
        shows(&mut ui, "setup-awareness-review", "Review access");
        assert!(ui.find("setup-awareness-list").is_none());

        press(&mut ui, "setup-all-steps");
        press(&mut ui, "setup-jump-finale");
        shows(&mut ui, "setup-launch", "Launch Anima Stage");
        shows(
            &mut ui,
            "setup-analysis-preference",
            "does not install or run",
        );
        press(&mut ui, "setup-launch");
        shows(&mut ui, "stage-chat", "stage-chat");
        let cards = run(handle.cards()).unwrap();
        assert_eq!(cards.len(), 1);
        let card: Value = serde_json::from_str(&cards[0].document).unwrap();
        let screen = &card["data"]["extensions"]["airi"]["screenWatching"];
        assert_eq!(screen["vlmTier"], "moondream");
        assert_eq!(screen["enabled"], false);
        assert_eq!(screen["enableVlm"], false);
    }

    #[test]
    fn download_errors_offer_retry_or_deferral_without_losing_check_in_minutes() {
        let (_dir, paths) = profile();
        let mut ui = open(&paths);
        press(&mut ui, "setup-screen-moondream");
        shows(&mut ui, "model-moondream-status", "Not downloaded.");
        let handle = ui.state.runtime_handle().unwrap();
        let watcher = run(handle.watch_model(ModelId::Moondream)).unwrap();
        let initial = *watcher.borrow();
        assert_eq!(initial.state, DownloadState::Idle);
        assert!(!initial.verified);

        // Fail staging, not the initial cache inspection. The transport requires
        // a staging file, and this blocker outlives the disposable runtime.
        let blocker = paths.cache.join("managed-models");
        assert!(
            paths
                .managed_model_path(ModelId::Moondream)
                .starts_with(&blocker)
        );
        std::fs::create_dir_all(&paths.cache).unwrap();
        std::fs::write(&blocker, b"not a directory").unwrap();
        press(&mut ui, "model-moondream-review");
        shows(&mut ui, "model-moondream-start", "Start download");
        assert_eq!(*watcher.borrow(), initial);
        press(&mut ui, "model-moondream-start");
        shows(
            &mut ui,
            "model-moondream-error",
            "Storage unavailable. Check free space and write access",
        );
        let failed = *watcher.borrow();
        assert!(failed.revision > initial.revision);
        assert_eq!(failed.state, DownloadState::Failed(DownloadError::Storage));
        assert!(!failed.verified);
        assert_eq!(std::fs::read(&blocker).unwrap(), b"not a directory");
        shows(&mut ui, "setup-step-screen", "Settings → Local inference");
        shows(&mut ui, "model-moondream-retry", "Retry download");
        press(&mut ui, "model-moondream-retry");
        shows(&mut ui, "model-moondream-start", "Start download");
        press(&mut ui, "model-moondream-decline");
        assert!(ui.find("model-moondream-start").is_none());
        assert!(ui.find("model-moondream-retry").is_some());
        assert_eq!(*watcher.borrow(), failed);

        receipt(
            &mut ui,
            failed.revision + 1,
            false,
            DownloadState::Failed(DownloadError::Network),
        );
        shows(
            &mut ui,
            "model-moondream-error",
            "Download interrupted. Check your connection",
        );
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("Storage unavailable")
        );
        shows(&mut ui, "setup-analysis-later", "Adjust later");
        shows(&mut ui, "setup-skip", "Setup Later");
        press(&mut ui, "setup-analysis-later");
        shows(&mut ui, "setup-heartbeats", "Check-ins: Off");
        press(&mut ui, "setup-heartbeats");
        shows(
            &mut ui,
            "setup-check-in-minutes",
            "Check-in interval (minutes)",
        );
        press(&mut ui, "setup-check-in-minutes-30");
        shows(
            &mut ui,
            "setup-expectations",
            "Preferred interval: 30 minutes",
        );
        press(&mut ui, "setup-edit-screen");
        shows(&mut ui, "setup-screen-enabled", "Screen interest: On");
        shows(&mut ui, "setup-analysis-preference", "on-device Moondream");
        press(&mut ui, "setup-skip");
        shows(&mut ui, "stage-chat", "stage-chat");

        assert!(run(handle.cards()).unwrap().is_empty());
        let settings = run(handle.settings::<OnboardingSettings>()).unwrap();
        assert!(settings.skipped && !settings.completed);
        let draft = &settings.draft;
        assert_eq!(draft["currentStep"], "screen");
        assert_eq!(draft["screenWatcherTier"], "moondream");
        assert_eq!(draft["heartbeatsEnabled"], true);
        assert_eq!(draft["heartbeatsInterval"], 30);
    }
}
