// SPDX-License-Identifier: MIT
//! Streaming speech chunking and speech-settings reload behavior owned by the runtime.

use anima_core::settings::SpeechSettings;
use anima_runtime::voice::{apply_ust, TtsChunker, UstOptions};
use anima_runtime::{ProfilePaths, Runtime};
use serde_json::json;

#[test]
fn streaming_tts_sentences_and_tail_are_spoken_once_and_new_turn_does_not_inherit_fragment() {
    let mut chunker = TtsChunker::new(4, 240);
    assert_eq!(
        chunker.push("This sentence starts early. A trailing"),
        ["This sentence starts early."]
    );
    assert_eq!(chunker.flush(), ["A trailing"]);
    assert_eq!(
        chunker.push("Never inherit this fragment. More"),
        ["Never inherit this fragment."]
    );
    chunker.reset();
    assert_eq!(
        chunker.push("A clean new sentence."),
        ["A clean new sentence."]
    );
    assert!(chunker.flush().is_empty());
}

fn profiled(active: &str, tilde: &str) -> SpeechSettings {
    SpeechSettings {
        active_provider: "piper".into(),
        voice: active.into(),
        voice_profiles: vec![json!({
            "baseProvider": "piper",
            "baseVoice": active,
            "ust": {"enabled": true, "tildeReplacement": tilde}
        })],
        ..SpeechSettings::default()
    }
}

#[tokio::test]
async fn speech_settings_reload_changes_spoken_text_and_keeps_last_good_options() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
    let handle = runtime.handle();
    let speech = handle
        .update::<SpeechSettings>(|s| *s = profiled("pet", "nyan"))
        .await
        .unwrap();
    assert_eq!(
        apply_ust("a~b", Some(&UstOptions::from_settings(&speech))),
        "a nyan b"
    );

    let before = speech.clone();
    assert!(handle
        .update::<SpeechSettings>(|s| s.rate = f64::NAN)
        .await
        .is_err());
    assert_eq!(
        apply_ust("a~b", Some(&UstOptions::from_settings(&before))),
        "a nyan b"
    );

    let speech = handle
        .update::<SpeechSettings>(|s| *s = profiled("pet", "meow"))
        .await
        .unwrap();
    assert_eq!(
        apply_ust("a~b", Some(&UstOptions::from_settings(&speech))),
        "a meow b"
    );
    runtime.shutdown().await.unwrap();
}
