// SPDX-License-Identifier: MIT

use anima_core::settings::{SettingsSection, SpeechSettings, UserProfileSettings};
use anima_runtime::settings::{VoiceProfile, VoiceProfileError};
use anima_runtime::voice::{
    apply_ust, BracketAction, CodeBlockAction, LegacyMode, LinkMode, UstOptions,
};
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use serde_json::{json, Value};

const PRIVATE: &str = "PRIVATE-VOICE-OPTION-78";

fn repository(paths: &ProfilePaths) -> SettingsRepo {
    std::fs::create_dir_all(&paths.data).unwrap();
    SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap())
}

fn open(speech: Option<Value>) -> (tempfile::TempDir, ProfilePaths, Runtime) {
    let root = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(root.path()).unwrap();
    if let Some(speech) = speech {
        repository(&paths)
            .set(SpeechSettings::KEY, &speech)
            .unwrap();
    }
    let runtime = Runtime::open(paths.clone()).unwrap();
    (root, paths, runtime)
}

fn stored(paths: &ProfilePaths) -> Value {
    repository(paths).get(SpeechSettings::KEY).unwrap().unwrap()
}

fn profile(id: &str) -> VoiceProfile {
    VoiceProfile {
        id: id.into(),
        name: "Guide".into(),
        base_provider: "openai-audio-speech:work".into(),
        base_model: "studio".into(),
        base_voice: "alloy".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn blank_duplicate_and_unsafe_profile_ids_never_persist_or_revoke_playback() {
    let (_root, _paths, runtime) = open(None);
    let h = runtime.handle();
    let route = h.voice_route().unwrap();
    for id in ["", " \t"] {
        let error = h.create_voice_profile(profile(id)).await.unwrap_err();
        assert_eq!(error, VoiceProfileError::EmptyId);
        assert!(error.to_string().contains("ID cannot be empty"));
    }
    for id in ["id/1", "id:1", "a|b", "a b", " a", "é", &"x".repeat(65)] {
        assert_eq!(
            h.create_voice_profile(profile(id)).await.unwrap_err(),
            VoiceProfileError::InvalidId
        );
    }
    for provider in [
        "",
        "piper:",
        "piper: work",
        "virtual-audio-studio",
        "virtual-audio-studio:work",
        "speech-noop",
        "elevenlabs-native:work",
        "google-gemini-audio-speech",
        "openai-audio-transcription",
    ] {
        let mut draft = profile("valid-id");
        draft.base_provider = provider.into();
        assert_eq!(
            h.create_voice_profile(draft).await.unwrap_err(),
            VoiceProfileError::InvalidBase
        );
    }
    assert!(h
        .saved_settings::<SpeechSettings>()
        .await
        .unwrap()
        .is_none());
    assert!(!route.output_changed());
    let saved = h.create_voice_profile(profile("v-1_x.y")).await.unwrap();
    assert!(route.output_changed());
    let route = h.voice_route().unwrap();
    let mut other = profile("v-1_x.y");
    other.base_provider = "piper:*".into();
    assert_eq!(
        h.create_voice_profile(other).await.unwrap_err(),
        VoiceProfileError::DuplicateId
    );
    assert_eq!(
        h.edit_voice_profile(saved.profiles[0].clone(), profile("new"))
            .await
            .unwrap_err(),
        VoiceProfileError::FixedId
    );
    assert_eq!(h.voice_profiles().await.unwrap(), saved);
    assert!(!route.output_changed());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn retired_base_stays_readable_for_repair_but_cannot_be_reactivated_or_redirect_playback() {
    let original = json!({
        "activeProvider":"elevenlabs:work", "enabled":false, "voice":"narrator",
        "voiceProfiles":[{"id":"reader", "baseProvider":"elevenlabs:archive",
            "baseVoice":"narrator", "effects":{"tone":3}}]
    });
    let (_root, paths, runtime) = open(Some(original.clone()));
    let h = runtime.handle();
    let route = h.voice_route().unwrap();
    let saved = h.voice_profiles().await.unwrap();
    let old = saved.profiles[0].clone();
    assert_eq!(old.base_provider, "elevenlabs:archive");
    assert_eq!(saved.selected_id, None);
    assert_eq!(
        h.select_voice_profile(old.clone()).await.unwrap_err(),
        VoiceProfileError::InvalidBase
    );
    let rejected = h
        .update::<SpeechSettings>(|speech| {
            speech.voice_profiles[0]["baseProvider"] = json!("google-gemini-audio-speech:work");
        })
        .await;
    assert!(matches!(
        rejected,
        Err(anima_runtime::settings::SettingsError::Invalid)
    ));
    assert_eq!(stored(&paths), original);
    assert!(!route.output_changed());

    let mut repair = old.clone();
    repair.base_provider = "piper-local:reader".into();
    let repaired = h.edit_voice_profile(old, repair).await.unwrap();
    assert_eq!(repaired.selected_id, None);
    let mut expected = original;
    expected["voiceProfiles"][0]["baseProvider"] = json!("piper-local:reader");
    assert_eq!(stored(&paths), expected);
    assert!(route.output_changed());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn pending_voice_read_ignores_other_settings_but_not_lost_events_or_a_closed_profile() {
    let (_root, _paths, runtime) = open(Some(json!({"voice":"narrator"})));
    let h = runtime.handle();
    let pending = h.voice_profile_settings().await.unwrap();
    h.update::<UserProfileSettings>(|s| s.name = "Ari".into())
        .await
        .unwrap();
    let (speech, _) = pending.into_current().unwrap().unwrap();
    assert_eq!(speech.voice, "narrator");

    let pending = h.voice_profile_settings().await.unwrap();
    h.update::<SpeechSettings>(|s| s.voice = "new".into())
        .await
        .unwrap();
    assert!(pending.into_current().unwrap().is_none());
    let pending = h.voice_profile_settings().await.unwrap();
    h.update::<SpeechSettings>(|s| s.voice = "latest".into())
        .await
        .unwrap();
    // Push the speech event out of the core receiver's bounded history.
    for n in 0..65 {
        h.update::<UserProfileSettings>(move |s| s.name = format!("Name {n}"))
            .await
            .unwrap();
    }
    assert!(pending.into_current().unwrap().is_none());

    let pending = h.voice_profile_settings().await.unwrap();
    runtime.shutdown().await.unwrap();
    assert!(matches!(
        pending.into_current(),
        Err(anima_runtime::settings::SettingsError::Runtime(
            anima_runtime::RuntimeError::Closed
        ))
    ));
}

#[tokio::test]
async fn virtual_pet_uses_the_named_transform_and_renaming_keeps_its_exact_identity() {
    let (_root, paths, runtime) = open(Some(json!({
        "activeProvider": "virtual-audio-studio", "voice": "Pet",
        "voiceProfiles": [
            {"id":"pet-voice", "baseVoice":"pet-voice", "baseProvider":"piper",
             "ust":{"enabled":true,"asterisks":"mute","tildeReplacement":"nyan"}},
            {"id":"other", "name":"Pet", "ust":{"enabled":true,"asterisks":"flatten"}}
        ]
    })));
    let h = runtime.handle();
    let (speech, profiles) = h
        .voice_profile_settings()
        .await
        .unwrap()
        .into_current()
        .unwrap()
        .unwrap();
    let profiles = profiles.unwrap();
    assert_eq!(profiles.selected_id.as_deref(), Some("other"));
    let options = UstOptions::from_settings(&speech);
    assert_eq!(options.asterisks, Some(BracketAction::Flatten));
    assert_eq!(options.tilde_replacement, None);
    assert_eq!(profiles.profiles[1].ust, options);
    let route = h.voice_route().unwrap();
    assert_eq!(
        h.create_voice_profile(profile("Pet")).await.unwrap_err(),
        VoiceProfileError::Selector
    );
    assert!(!route.output_changed());
    let original = profiles.profiles[1].clone();
    let mut renamed = original.clone();
    renamed.name = "Cat".into();
    renamed.base_provider = "piper".into();
    renamed.base_voice = "guide".into();
    let saved = h.edit_voice_profile(original, renamed).await.unwrap();
    assert!(route.output_changed());
    assert_eq!(saved.voice, "other");
    assert_eq!(saved.selected_id.as_deref(), Some("other"));
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    let (speech, profiles) = reopened
        .handle()
        .voice_profile_settings()
        .await
        .unwrap()
        .into_current()
        .unwrap()
        .unwrap();
    assert_eq!(profiles.unwrap().profiles[1].name, "Cat");
    assert_eq!(UstOptions::from_settings(&speech), options);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn piper_base_match_and_scalar_edits_preserve_private_options_rules_and_later_volume() {
    let original = json!({
        "activeProvider":"piper", "voice":"pet-voice", "futureSection":{"palette":42},
        "voiceProfiles":[
            {"id":"pet-voice", "baseVoice":"pet-voice", "baseProvider":"piper",
             "effects":{"future":[{"apiKey":PRIVATE,"kind":"reverb"}]},
             "ust":{"enabled":true,"parentheses":"token","preserveMarkdownLinks":"mute",
                    "codeBlocks":"passThrough","mode":"flatten",
                    "future":{"secret":PRIVATE,"visible":true},
                    "customReplacements":[{"id":"keep","type":"text","pattern":"night",
                       "replacement":"day","token":PRIVATE,"extra":7}]}},
            {"id":"sibling","baseVoice":"pet-voice","baseProvider":"piper:work",
             "vendor":{"password":PRIVATE},"ust":{"enabled":true,"tildeReplacement":"other"}}
        ]
    });
    let (_root, paths, runtime) = open(Some(original.clone()));
    let h = runtime.handle();
    let (speech, profiles) = h
        .voice_profile_settings()
        .await
        .unwrap()
        .into_current()
        .unwrap()
        .unwrap();
    let profiles = profiles.unwrap();
    assert!(!format!("{profiles:?} {speech:?}").contains(PRIVATE));
    assert_eq!(profiles.selected_id.as_deref(), Some("pet-voice"));
    let before = profiles.profiles[0].clone();
    let options = UstOptions::from_settings(&speech);
    assert_eq!(options, before.ust);
    assert_eq!(options.parentheses, Some(BracketAction::Token));
    assert_eq!(options.links, LinkMode::Mute);
    assert_eq!(options.code_blocks, CodeBlockAction::PassThrough);
    assert_eq!(options.legacy_mode, Some(LegacyMode::Flatten));
    assert_eq!(options.strip_emojis, UstOptions::default().strip_emojis);

    h.update::<SpeechSettings>(|speech| speech.output_volume = 0.32)
        .await
        .unwrap();
    let mut edit = before.clone();
    edit.ust.tilde_replacement = Some("nyan".into());
    let changed = h.edit_voice_profile(before, edit).await.unwrap();
    assert!(!format!("{changed:?}").contains(PRIVATE));
    assert_eq!(
        apply_ust("a~b night", Some(&changed.profiles[0].ust)),
        "a nyan b day"
    );
    let before = changed.profiles[0].clone();
    let mut edit = before.clone();
    edit.ust.enabled = false;
    edit.ust.tilde_replacement = Some("meow".into());
    h.edit_voice_profile(before, edit).await.unwrap();
    runtime.shutdown().await.unwrap();
    let raw = stored(&paths);
    let mut expected = original["voiceProfiles"].clone();
    expected[0]["ust"]["enabled"] = json!(false);
    expected[0]["ust"]["tildeReplacement"] = json!("meow");
    assert_eq!(raw["voiceProfiles"], expected);
    assert_eq!(raw["futureSection"], original["futureSection"]);
    let reopened = Runtime::open(paths).unwrap();
    let (speech, profiles) = reopened
        .handle()
        .voice_profile_settings()
        .await
        .unwrap()
        .into_current()
        .unwrap()
        .unwrap();
    assert_eq!(speech.output_volume, 0.32);
    let profiles = profiles.unwrap();
    let ust = &profiles.profiles[0].ust;
    assert!(!ust.enabled);
    assert_eq!(ust.tilde_replacement.as_deref(), Some("meow"));
    assert_eq!(apply_ust("a~b night", Some(ust)), "a~b night");
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn editing_one_reordered_row_resets_nullable_rules_without_replacing_siblings() {
    let (_root, paths, runtime) = open(Some(json!({
        "voiceProfiles":[
            {"id":"other", "baseProvider":"piper", "baseVoice":"two"},
            {"id":"guide", "baseProvider":"piper", "baseVoice":"one", "ust":{
                "enabled":true, "preserveMarkdownLinks":"extract_text", "asterisks":"mute",
                "tildeReplacement":"nyan", "futureOption":true
            }}
        ]
    })));
    let h = runtime.handle();
    let original = h.voice_profiles().await.unwrap().profiles.remove(1);
    h.update::<SpeechSettings>(|speech| {
        speech.voice_profiles.reverse();
        speech.voice_profiles[1]["effects"] = json!({"strength":7});
    })
    .await
    .unwrap();
    let mut edit = original.clone();
    edit.ust.asterisks = None;
    edit.ust.tilde_replacement = None;
    let result = h.edit_voice_profile(original, edit).await.unwrap();
    assert_eq!(result.profiles[0].id, "guide");
    assert_eq!(result.profiles[0].ust.asterisks, None);
    assert_eq!(result.profiles[0].ust.tilde_replacement, None);
    runtime.shutdown().await.unwrap();
    assert_eq!(
        stored(&paths)["voiceProfiles"],
        json!([
            {"id":"guide", "baseProvider":"piper", "baseVoice":"one", "ust":{
                "enabled":true, "preserveMarkdownLinks":"extract_text", "futureOption":true
            }},
            {"id":"other", "baseProvider":"piper", "baseVoice":"two", "effects":{"strength":7}}
        ])
    );
}

#[tokio::test]
async fn implicit_profile_edits_cannot_claim_a_missing_name_or_make_a_base_match_ambiguous() {
    let (_root, _paths, runtime) = open(Some(json!({
        "activeProvider":" virtual-audio-studio ", "voice":"Missing",
        "voiceProfiles":[{"id":"original", "baseProvider":"openai-audio-speech:work", "baseVoice":"alloy"}]
    })));
    let h = runtime.handle();
    let saved = h.voice_profiles().await.unwrap();
    assert!(saved.selected_id.is_none());
    let original = saved.profiles[0].clone();
    let mut changed = original.clone();
    changed.name = "Missing".into();
    assert_eq!(
        h.edit_voice_profile(original, changed).await.unwrap_err(),
        VoiceProfileError::Selector
    );
    assert_eq!(
        h.create_voice_profile(profile("Missing"))
            .await
            .unwrap_err(),
        VoiceProfileError::Selector
    );
    assert_eq!(h.voice_profiles().await.unwrap(), saved);
    h.update::<SpeechSettings>(|speech| {
        speech.active_provider = "openai-audio-speech:work".into();
        speech.voice = "alloy".into();
    })
    .await
    .unwrap();
    assert_eq!(
        h.create_voice_profile(profile("second")).await.unwrap_err(),
        VoiceProfileError::Selector
    );
    assert_eq!(
        h.voice_profiles().await.unwrap().selected_id.as_deref(),
        Some("original")
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn selection_conflicts_and_linked_deletes_keep_both_saved_references_intact() {
    let (_root, paths, runtime) = open(None);
    let h = runtime.handle();
    h.create_voice_profile(profile("one")).await.unwrap();
    let both = h.create_voice_profile(profile("two")).await.unwrap();
    let route = h.voice_route().unwrap();
    let first = h
        .select_voice_profile(both.profiles[0].clone())
        .await
        .unwrap();
    assert!(route.output_changed());
    assert_eq!(first.active_provider, "virtual-audio-studio");
    assert_eq!(first.voice, "one");
    assert_eq!(first.active_model, "studio");
    let route = h.voice_route().unwrap();
    assert_eq!(
        h.select_voice_profile(both.profiles[1].clone())
            .await
            .unwrap_err(),
        VoiceProfileError::Conflict
    );
    assert_eq!(
        h.delete_voice_profile(first.profiles[0].clone())
            .await
            .unwrap_err(),
        VoiceProfileError::Selected
    );
    assert!(!route.output_changed());
    let second = h
        .select_voice_profile(first.profiles[1].clone())
        .await
        .unwrap();
    let user = h
        .update::<UserProfileSettings>(|user| {
            user.name = "Ada".into();
            user.voice_profile_id = "one".into();
        })
        .await
        .unwrap();
    let target = second.profiles[0].clone();
    assert_eq!(
        h.delete_voice_profile(target.clone()).await.unwrap_err(),
        VoiceProfileError::Linked
    );
    assert_eq!(h.settings::<UserProfileSettings>().await.unwrap(), user);
    assert_eq!(h.voice_profiles().await.unwrap(), second);
    h.update::<UserProfileSettings>(|user| user.voice_profile_id.clear())
        .await
        .unwrap();
    h.delete_voice_profile(target.clone()).await.unwrap();
    assert_eq!(
        h.edit_voice_profile(target, profile("one"))
            .await
            .unwrap_err(),
        VoiceProfileError::Conflict
    );
    runtime.shutdown().await.unwrap();
    let reopened = Runtime::open(paths).unwrap();
    let saved = reopened.handle().voice_profiles().await.unwrap();
    assert_eq!(saved.selected_id.as_deref(), Some("two"));
    assert_eq!(saved.profiles, [second.profiles[1].clone()]);
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn replaced_private_options_invalidate_an_otherwise_identical_edit_select_and_delete() {
    let (_root, paths, runtime) = open(None);
    let saved = runtime
        .handle()
        .create_voice_profile(profile("reader"))
        .await
        .unwrap();
    let old = saved.profiles[0].clone();
    runtime.shutdown().await.unwrap();
    let mut changed = stored(&paths);
    changed["voiceProfiles"][0]["providerOptions"] = json!({"token":PRIVATE});
    repository(&paths)
        .set(SpeechSettings::KEY, &changed)
        .unwrap();
    let reopened = Runtime::open(paths.clone()).unwrap();
    let h = reopened.handle();
    let mut edit = old.clone();
    edit.name = "Obsolete".into();
    let route = h.voice_route().unwrap();
    for result in [
        h.edit_voice_profile(old.clone(), edit).await,
        h.select_voice_profile(old.clone()).await,
        h.delete_voice_profile(old).await,
    ] {
        assert_eq!(result.unwrap_err(), VoiceProfileError::Conflict);
    }
    assert!(!route.output_changed());
    assert!(!format!("{:?}", h.voice_profiles().await.unwrap()).contains(PRIVATE));
    reopened.shutdown().await.unwrap();
    assert_eq!(stored(&paths), changed);
}

#[tokio::test]
async fn corrupt_or_ambiguous_rows_are_not_empty_lists_and_cannot_be_overwritten() {
    for rows in [
        json!([{"id":"dup"},{"id":"dup"}]),
        json!([{"id":"bad/id"}]),
        json!([{"id":"valid", "baseProvider":{"apiKey":PRIVATE}}]),
        json!([{"id":"valid", "ust":{"enabled":PRIVATE}}]),
        json!([{"id":"valid", "ust":{"codeBlocks":PRIVATE}}]),
        json!([{"id":"valid", "ust":{"customReplacements":PRIVATE}}]),
        json!([PRIVATE]),
    ] {
        let original = json!({"voiceProfiles":rows});
        let (_root, paths, runtime) = open(Some(original.clone()));
        let h = runtime.handle();
        let route = h.voice_route().unwrap();
        let error = h.voice_profiles().await.unwrap_err();
        assert!(!format!("{error}: {error:?}").contains(PRIVATE));
        let (speech, profiles) = h
            .voice_profile_settings()
            .await
            .unwrap()
            .into_current()
            .unwrap()
            .unwrap();
        assert_eq!(profiles.unwrap_err(), error);
        assert!(!format!("{speech:?}").contains(PRIVATE));
        assert_eq!(
            h.create_voice_profile(profile("fresh")).await.unwrap_err(),
            error
        );
        assert!(!route.output_changed());
        runtime.shutdown().await.unwrap();
        assert_eq!(stored(&paths), original);
    }
}
