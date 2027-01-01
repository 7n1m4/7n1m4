//! Deterministic edge-case tests for `PromptBuilder`.
//! (covers: unsaved/default profile, non-empty fields, whitespace-only fields,
//! deterministic assembly order without trailing garbage, empty optional fields)

use anima_core::prompt::PromptBuilder;
use anima_core::settings::UserProfileSettings;

fn full_profile() -> UserProfileSettings {
    UserProfileSettings {
        name: "Alex".to_string(),
        description: "A curious learner.".to_string(),
        prompt: "Always be concise.".to_string(),
        voice_profile_id: String::new(),
    }
}

#[test]
fn unsaved_profile_emits_no_user_profile_section() {
    let persona = "You are a helpful assistant.";
    let out = PromptBuilder::new(persona.to_string()).build();
    assert_eq!(out, persona);
    assert!(!out.contains("[User Profile]"));
}

#[test]
fn non_empty_profile_fields_inject_section() {
    let persona = "You are a helpful assistant.";
    let out = PromptBuilder::new(persona.to_string())
        .user_profile(Some(&full_profile()))
        .build();
    assert!(out.starts_with(persona));
    assert!(out.contains("[User Profile]"));
    assert!(out.contains("\nName: Alex"));
    assert!(out.contains("\nDescription: A curious learner."));
    assert!(out.contains("\nPrompt: Always be concise."));
    // deterministic order: header then Name, Description, Prompt
    let header = out.find("[User Profile]").unwrap();
    let name = out.find("Name:").unwrap();
    let desc = out.find("Description:").unwrap();
    let prompt = out.find("Prompt:").unwrap();
    assert!(header < name && name < desc && desc < prompt);
    // no trailing garbage
    assert!(!out.ends_with('\n'));
}

#[test]
fn whitespace_only_fields_are_omitted_cleanly() {
    let profile = UserProfileSettings {
        name: "   ".to_string(),
        description: "  \t  ".to_string(),
        prompt: "\n".to_string(),
        voice_profile_id: String::new(),
    };
    let persona = "You are a helpful assistant.";
    let out = PromptBuilder::new(persona.to_string())
        .user_profile(Some(&profile))
        .build();
    assert_eq!(out, persona);
    assert!(!out.contains("[User Profile]"));
}

#[test]
fn persona_and_profile_assemble_in_deterministic_order() {
    let persona = "You are a helpful assistant.";
    let out = PromptBuilder::new(persona.to_string())
        .user_profile(Some(&full_profile()))
        .build();
    let expected = format!(
        "{}\n\n[User Profile]\nName: Alex\nDescription: A curious learner.\nPrompt: Always be concise.",
        persona
    );
    assert_eq!(out, expected);
}

#[test]
fn empty_optional_fields_do_not_leave_blank_headers() {
    let profile = UserProfileSettings {
        name: "Alex".to_string(),
        description: String::new(),
        prompt: String::new(),
        voice_profile_id: String::new(),
    };
    let persona = "You are a helpful assistant.";
    let out = PromptBuilder::new(persona.to_string())
        .user_profile(Some(&profile))
        .build();
    let expected = format!("{}\n\n[User Profile]\nName: Alex", persona);
    assert_eq!(out, expected);
    assert!(!out.contains("Description:"));
    assert!(!out.contains("Prompt:"));
}

#[test]
fn empty_persona_with_profile_has_no_leading_blank() {
    let out = PromptBuilder::new(String::new())
        .user_profile(Some(&full_profile()))
        .build();
    let expected =
        "[User Profile]\nName: Alex\nDescription: A curious learner.\nPrompt: Always be concise.";
    assert_eq!(out, expected);
    assert!(!out.starts_with('\n'));
}
