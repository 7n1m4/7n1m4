// SPDX-License-Identifier: MIT
//! Lifecycle behaviors carried over from Flutter module settings and onboarding drafts.
#![cfg(feature = "ui-test")]

use anima_core::settings::{
    HearingSettings, OnboardingSettings, SpeechSettings, VisionSettings, onboarding_module_preset,
};
use anima_runtime::{ProfilePaths, Runtime};
use serde_json::json;

fn run<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

#[test]
fn typed_module_saves_keep_provider_options_and_write_only_valid_values() {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    run(handle.update::<SpeechSettings>(|speech| {
        speech.rate = 1.25;
        speech.voice = "nova".into();
        speech.voice_profiles = vec![json!({"id": "quiet"})];
    }))
    .unwrap();
    run(handle.update::<HearingSettings>(|hearing| {
        hearing.vad_threshold = 0.8;
        hearing.speech_provider_settings = json!({
            "app-local-audio-speech": {
                "deviceId": "mic-3",
                "sampleRate": 16000,
                "futureNestedOption": "keep-me",
                "futureSecretKey": "scrub-me"
            }
        });
    }))
    .unwrap();
    run(handle.update::<VisionSettings>(|vision| vision.context_window = 7)).unwrap();
    let speech = run(handle.settings::<SpeechSettings>()).unwrap();
    assert_eq!(speech.rate, 1.25);
    assert_eq!(speech.voice, "nova");
    assert_eq!(speech.voice_profiles, vec![json!({"id": "quiet"})]);
    let hearing = run(handle.settings::<HearingSettings>()).unwrap();
    assert_eq!(hearing.vad_threshold, 0.8);
    assert_eq!(
        hearing.speech_provider_settings["app-local-audio-speech"]["deviceId"],
        "mic-3"
    );
    assert_eq!(
        hearing.speech_provider_settings["app-local-audio-speech"]["futureNestedOption"],
        "keep-me"
    );
    assert!(
        hearing.speech_provider_settings["app-local-audio-speech"]
            .get("futureSecretKey")
            .is_none()
    );
    assert_eq!(
        run(handle.settings::<VisionSettings>())
            .unwrap()
            .context_window,
        7
    );
    run(runtime.shutdown()).unwrap();
}

#[test]
fn onboarding_draft_normalization_keeps_archetype_presets_and_authored_modules() {
    let quiet: OnboardingSettings = serde_json::from_value(json!({
        "onboarding/v3-draft": {
            "experienceArchetype": "quiet",
            "modules": {"vision": true}
        }
    }))
    .unwrap();
    assert_eq!(
        quiet.draft["modules"]["vision"], true,
        "authored module keys survive normalization"
    );
    assert_eq!(quiet.draft["modules"]["memory"], true);
    assert_eq!(quiet.draft["modules"]["hearing"], false);

    let performer: OnboardingSettings = serde_json::from_value(json!({
        "onboarding/v3-draft": {"experienceArchetype": "performer"}
    }))
    .unwrap();
    assert_eq!(performer.draft["experienceArchetype"], "swiss-army");
    assert_eq!(
        performer.draft["modules"],
        onboarding_module_preset("swiss-army")
    );

    let unknown: OnboardingSettings = serde_json::from_value(json!({
        "onboarding/v3-draft": {"experienceArchetype": "future-archetype", "modules": {"tools": true}}
    }))
    .unwrap();
    assert_eq!(unknown.draft["experienceArchetype"], "future-archetype");
    assert_eq!(unknown.draft["modules"]["tools"], true);

    // Legacy sensory fans out only into gaps: explicit screen wins, and the
    // archetype preset still supplies unflagged modules (muse default leaves
    // proactivity off, so the sensory spread must turn it on).
    let sensory_on: OnboardingSettings = serde_json::from_value(json!({
        "onboarding/v3-draft": {
            "experienceArchetype": "muse",
            "modules": {"sensory": true, "screen": false, "hearing": false}
        }
    }))
    .unwrap();
    assert_eq!(sensory_on.draft["modules"]["screen"], false);
    assert_eq!(sensory_on.draft["modules"]["proactivity"], true);
    assert_eq!(sensory_on.draft["modules"]["hearing"], false);
    assert_eq!(sensory_on.draft["modules"]["speech"], true);
    assert_eq!(sensory_on.draft["modules"]["tools"], false);

    // Explicit proactivity survives sensory: false, and copilot's authored
    // hearing true is not erased.
    let sensory_off: OnboardingSettings = serde_json::from_value(json!({
        "onboarding/v3-draft": {
            "experienceArchetype": "copilot",
            "modules": {"sensory": false, "proactivity": true}
        }
    }))
    .unwrap();
    assert_eq!(sensory_off.draft["modules"]["screen"], false);
    assert_eq!(sensory_off.draft["modules"]["proactivity"], true);
    assert_eq!(sensory_off.draft["modules"]["hearing"], true);
}
