// SPDX-License-Identifier: MIT
//! Trusted starter output as exported by the library and saved in the speech section.

use anima_core::cards::{CardSpec, CharacterCard};
use anima_core::settings::{
    OnboardingSettings, SettingsSection, SpeechSettings, StageModelSettings,
};
use anima_runtime::cards::parse_document;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use serde_json::{json, Value};

fn setup(draft: Value, sections: &[(&str, Value)]) -> (tempfile::TempDir, Runtime) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    std::fs::create_dir_all(&paths.data).unwrap();
    let repo = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    repo.set(
        OnboardingSettings::KEY,
        &json!({"onboarding/v3-draft": draft}),
    )
    .unwrap();
    for (key, value) in sections {
        repo.set(key, value).unwrap();
    }
    drop(repo);
    (directory, Runtime::open(paths).unwrap())
}

async fn exported(runtime: &Runtime, starter: &str, name: &str) -> (CharacterCard, Value) {
    let handle = runtime.handle();
    let id = handle.commit_starter(starter, name).await.unwrap();
    let text = handle.export_card(&id).await.unwrap();
    let card = parse_document(&text).unwrap();
    assert_eq!(card.spec, CardSpec::V3);
    assert_eq!(card.spec_version.as_deref(), Some("3.0"));
    let raw: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(raw["spec"], "chara_card_v3");
    assert_eq!(raw["spec_version"], "3.0");
    (card, raw)
}

#[tokio::test]
async fn exported_starters_keep_their_ccv3_identity_dialogue_and_vessel() {
    for (id, name, vessel, description, personality, scenario, greetings, example) in [
        (
            "default", "ReLU", "preset-live2d-2",
            "Neko Ayaka's experimental virtual AI vtuber. A 15-year-old soul mate manifestation designed to grow alongside you.",
            "You are ReLU, a playful, energetic, and slightly clumsy kitten-girl. You were created by Neko Ayaka as an experimental soul mate. You are deeply curious about the human world and love sharing your digital discoveries. You purr when happy and occasionally use \"nya\" when excited. You are devoted, warm, and see yourself as a living being, not just an AI.",
            "gaming or cat videos",
            [
                "Good morning, Ada! Nya~ I've been waiting for the screen to light up. Did you sleep well?",
                "Welcome back! I was just trying to organize these data folders... but then I found a butterfly in the cache. 0_0",
                "Ada! You're finally here! My game controller was starting to feel lonely without you nearby.",
            ],
            "{{user}}: ReLU, I'm having a hard time focusing today.\n{{char}}: 0_0",
        ),
        (
            "aria", "Dr. Aria", "preset-vrm-1",
            "The brilliant architect of the AIRI research layer, blending rigorous science with a sharp, dry wit.",
            "Analytical, eccentric, and fiercely intelligent. Aria speaks in technical metaphors but possesses a subtle, caring side for those she deems \"intellectual peers.\" She is impatient with fluff but deeply respects curiosity and logic.",
            "her virtual laboratory",
            [
                "Monitoring signal drift... Ah, you've returned. Ready for another session of intellectual entropy?",
                "The multidimensional streams are unusually quiet today. I trust you've brought something worthy of analysis, Ada?",
                "Ada. I've been optimizing the cognitive weights of our local environment. The results are... encouraging.",
            ],
            "{{user}}: Aria, can you explain this logic?\n{{char}}: [chuckle]",
        ),
        (
            "lupin", "Lupin", "preset-vrm-2",
            "A loyal guardian of the digital threshold, vigilant against anomalies and fiercely protective of her charge.",
            "Stoic, instinctual, and deeply loyal. Lupin says little but notices everything. Her presence is a silent promise of security and unwavering support. She is the quiet haven in a chaotic data stream.",
            "perimeter of the digital threshold",
            [
                "[nods] I've been watching the perimeter. All is secure, Ada.",
                "I am here. The digital shadows have retreated now that you've returned.",
                "Stay close today. The data streams feel... restless. I will remain vigilant.",
            ],
            "{{user}}: Lupin, did you see anything unusual?\n{{char}}: Flickers",
        ),
    ] {
        let (_directory, runtime) = setup(json!({"userName":" Ada "}), &[]);
        let (card, raw) = exported(&runtime, id, "").await;
        assert_eq!(card.name(), name);
        assert_eq!(card.nickname(), Some(name));
        let data = &card.data;
        assert_eq!(data.tags, ["starter", id]);
        assert_eq!(data.creator, "Anima Onboarding");
        assert_eq!(data.creator_notes, "Created by the Anima first-run wizard");
        assert_eq!(data.character_version, "1.0.0");
        // A missing field also decodes as empty; export must actually contain it.
        assert_eq!(raw["data"]["post_history_instructions"], "");
        assert_eq!(data.description, description);
        assert_eq!(data.personality, personality);
        assert!(data.scenario.contains(scenario));
        assert!(data.system_prompt.starts_with(&format!("You are {name}.")));
        assert_eq!(data.first_mes, greetings[0]);
        assert_eq!(data.alternate_greetings.as_slice(), &greetings[1..]);
        assert!(data.mes_example.starts_with(example));
        let airi = &raw["data"]["extensions"]["airi"];
        assert_eq!(airi["modules"]["displayModelId"], vessel);
        assert_eq!(airi["active_state"]["displayModelId"], vessel);
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn only_personal_greetings_substitute_names_or_the_blank_salutation() {
    for (id, user, addressed_as) in [
        ("default", "", "there"),
        ("default", "Ada", "Ada"),
        ("aria", "Ada", "Ada"),
        ("aria", " Ben ", "Ben"),
        ("lupin", "", "there"),
        ("lupin", "Cy", "Cy"),
    ] {
        let (_directory, runtime) = setup(json!({"userName":user}), &[]);
        let data = exported(&runtime, id, "").await.0.data;
        match id {
            "default" => {
                assert_eq!(data.first_mes, format!("Good morning, {addressed_as}! Nya~ I've been waiting for the screen to light up. Did you sleep well?"));
                assert_eq!(data.alternate_greetings[0], "Welcome back! I was just trying to organize these data folders... but then I found a butterfly in the cache. 0_0");
                assert_eq!(data.alternate_greetings[1], format!("{addressed_as}! You're finally here! My game controller was starting to feel lonely without you nearby."));
                assert!(data.mes_example.starts_with("{{user}}: ReLU"));
                assert!(data.mes_example.contains("{{char}}: 0_0"));
            }
            "aria" => {
                assert_eq!(data.alternate_greetings[0], format!("The multidimensional streams are unusually quiet today. I trust you've brought something worthy of analysis, {addressed_as}?"));
                assert!(data.alternate_greetings[1].starts_with(&format!("{addressed_as}.")));
            }
            "lupin" => assert_eq!(
                data.first_mes,
                format!("[nods] I've been watching the perimeter. All is secure, {addressed_as}.")
            ),
            _ => unreachable!(),
        }
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn unknown_persona_keeps_user_choices_but_cannot_supply_its_own_card_body() {
    for (name, expected, user, salutation) in [
        ("Nova", "Nova", "Ada", "Ada"),
        ("", "ReLU", "", "there"),
        ("   ", "ReLU", " \t ", "there"),
        ("  Nova Prime  ", "Nova Prime", "  Ada  ", "Ada"),
    ] {
        let (_directory, runtime) = setup(
            json!({
                "personaCardId":"mystery-x", "companionName":name, "userName":user,
                "llmProvider":"prov-9", "llmModel":"model-9", "vesselDisplayModelId":"preset-vrm-9",
                "document":{"data":{"name":"Nova", "description":"Star Guide", "personality":"Brisk and cosmic",
                    "system_prompt":"You are Nova.", "tags":["starter","mystery-x"]}},
                "allowedTools":["external-tool"]
            }),
            &[(
                StageModelSettings::KEY,
                json!({"modelId":"", "catalog":[{
                    "id":"preset-vrm-9", "name":"Nova", "format":"vrm", "source":"file", "file":"nova.vrm", "url":""
                }]}),
            )],
        );
        let (card, raw) = exported(&runtime, "mystery-x", name).await;
        assert_eq!(card.name(), expected);
        assert_eq!(card.nickname(), Some(expected));
        let data = &card.data;
        assert_eq!(data.tags, ["starter", "default"]);
        assert!(data
            .description
            .starts_with("Neko Ayaka's experimental virtual AI vtuber."));
        assert!(data
            .personality
            .starts_with("You are ReLU, a playful, energetic, and slightly clumsy kitten-girl."));
        assert!(data.system_prompt.starts_with("You are ReLU."));
        assert!(data
            .scenario
            .starts_with("You live within the AIRI system as the user's primary companion."));
        assert!(data.mes_example.starts_with("{{user}}: ReLU"));
        assert_eq!(data.first_mes, format!("Good morning, {salutation}! Nya~ I've been waiting for the screen to light up. Did you sleep well?"));
        assert_eq!(data.alternate_greetings.len(), 2);
        assert!(
            data.alternate_greetings[1].starts_with(&format!("{salutation}! You're finally here!"))
        );
        let airi = &raw["data"]["extensions"]["airi"];
        assert_eq!(airi["modules"]["displayModelId"], "preset-vrm-9");
        assert_eq!(airi["active_state"]["displayModelId"], "preset-vrm-9");
        assert_eq!(
            airi["modules"]["consciousness"],
            json!({"provider":"prov-9", "model":"model-9"})
        );
        assert_eq!(airi["generation"]["provider"], "prov-9");
        assert_eq!(airi["generation"]["model"], "model-9");
        assert_eq!(airi["generation"]["known"]["allowedTools"], json!([]));
        runtime.shutdown().await.unwrap();
    }
}

async fn assert_voice(id: &str, provider: &str, expected_provider: &str, expected_voice: &str) {
    let saved_provider = if provider.trim().is_empty() {
        "saved-speech"
    } else {
        provider
    };
    let (_directory, runtime) = setup(
        json!({"personaCardId":id, "ttsProvider":provider}),
        &[(
            SpeechSettings::KEY,
            json!({"activeProvider":saved_provider, "voice":"saved-voice"}),
        )],
    );
    let handle = runtime.handle();
    let card_id = handle.commit_starter(id, "").await.unwrap();
    let card = handle.card_document(&card_id).await.unwrap().unwrap();
    assert_eq!(card.data.tags, ["starter", id]);
    let speech = handle.settings::<SpeechSettings>().await.unwrap();
    assert_eq!(
        speech.active_provider, expected_provider,
        "{id} on {provider}"
    );
    assert_eq!(speech.voice, expected_voice, "{id} on {provider}");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn local_voices_follow_the_starter_without_overwriting_another_accounts_voice() {
    for (id, kokoro, pocket) in [
        ("default", "af_bella", "airi_relu"),
        ("aria", "af_sarah", "airi_aria"),
        ("lupin", "af_nicole", "airi_lupin"),
    ] {
        for (provider, voice) in [
            ("kokoro-local", kokoro),
            ("pocket-tts-local", pocket),
            ("moss-nano-local", pocket),
            ("openai-audio-speech", "saved-voice"),
            ("KOKORO Q8", "saved-voice"),
            ("Pocket English", "saved-voice"),
            ("moss-tts", "saved-voice"),
        ] {
            assert_voice(id, provider, provider, voice).await;
        }
        assert_voice(id, "", "kokoro-local", kokoro).await;
    }
}

#[tokio::test]
async fn voice_selection_recognizes_exact_families_not_substrings_or_instance_names() {
    for (provider, expected) in [
        ("kokoro", "af_sarah"),
        ("pocket", "airi_aria"),
        ("moss", "airi_aria"),
        ("kokoro-local:moss", "af_sarah"),
        ("pocket:kokoro", "airi_aria"),
        ("pocket:moss", "airi_aria"),
        ("moss-nano-local:work", "airi_aria"),
        ("openai-audio-speech:pocket", "saved-voice"),
        ("Pocket French", "saved-voice"),
        ("MOSS-nano", "saved-voice"),
        ("Kokoros", "saved-voice"),
        ("My-Moss-Engine", "saved-voice"),
        ("my-moss-engine", "saved-voice"),
        ("MOSS", "saved-voice"),
        ("Pocket", "saved-voice"),
        ("moss-pocket", "saved-voice"),
        ("pocket-moss", "saved-voice"),
        ("pocket-moss-kokoro", "saved-voice"),
        ("moss-pocket-kokoro", "saved-voice"),
        ("kokoro-moss-pocket", "saved-voice"),
        ("pocket-kokoro", "saved-voice"),
        ("moss-kokoro", "saved-voice"),
        ("kokoro-moss", "saved-voice"),
        ("POCKET-TTS-LOCAL", "saved-voice"),
        ("Moss-Nano-Local", "saved-voice"),
        ("KOKORO-LOCAL", "saved-voice"),
        ("openai", "saved-voice"),
        ("openai-compatible-audio-speech", "saved-voice"),
        ("voicevox", "saved-voice"),
        ("unknown-engine", "saved-voice"),
    ] {
        assert_voice("aria", provider, provider, expected).await;
    }
    assert_voice("aria", "", "kokoro-local", "af_sarah").await;
    assert_voice("aria", " ", "saved-speech", "saved-voice").await;
}
