//! Deterministic edge-case integration tests for `anima_core::prompt::PromptBuilder`.
//!
//! Exercises only public exports: `PromptBuilder` (`anima_core::prompt`) and
//! `UserProfileSettings` (`anima_core::settings`).

use anima_core::prompt::PromptBuilder;
use anima_core::settings::UserProfileSettings;

fn empty_profile() -> UserProfileSettings {
    UserProfileSettings {
        name: String::new(),
        description: String::new(),
        prompt: String::new(),
        voice_profile_id: String::new(),
    }
}

#[test]
fn no_profile_leaves_persona_byte_identical() {
    let persona = "You are a helpful assistant.";
    assert_eq!(
        PromptBuilder::new(persona.to_string()).build(),
        persona
    );
}

#[test]
fn none_profile_is_same_as_absent() {
    let persona = "You are a helpful assistant.";
    assert_eq!(
        PromptBuilder::new(persona.to_string())
            .user_profile(None)
            .build(),
        persona
    );
}

#[test]
fn empty_persona_with_no_profile_stays_empty() {
    assert_eq!(PromptBuilder::new(String::new()).build(), "");
}

#[test]
fn all_empty_profile_leaves_persona_unchanged() {
    let persona = "You are a helpful assistant.";
    assert_eq!(
        PromptBuilder::new(persona.to_string())
            .user_profile(Some(&empty_profile()))
            .build(),
        persona
    );
}

#[test]
fn empty_persona_with_all_empty_profile_stays_empty() {
    assert_eq!(
        PromptBuilder::new(String::new())
            .user_profile(Some(&empty_profile()))
            .build(),
        ""
    );
}

#[test]
fn whitespace_only_fields_treated_as_empty() {
    let profile = UserProfileSettings {
        name: "   ".to_string(),
        description: "\t\n  ".to_string(),
        prompt: " ".to_string(),
        voice_profile_id: "voice-1".to_string(),
    };
    let persona = "You are a helpful assistant.";
    assert_eq!(
        PromptBuilder::new(persona.to_string())
            .user_profile(Some(&profile))
            .build(),
        persona
    );
}

#[test]
fn name_only_profile_renders_section() {
    let profile = UserProfileSettings {
        name: "Ada".to_string(),
        ..empty_profile()
    };
    assert_eq!(
        PromptBuilder::new("You are a helpful assistant.".to_string())
            .user_profile(Some(&profile))
            .build(),
        "You are a helpful assistant.\n\n[User Profile]\nName: Ada"
    );
}

#[test]
fn description_only_profile_renders_section() {
    let profile = UserProfileSettings {
        description: "A keen listener.".to_string(),
        ..empty_profile()
    };
    assert_eq!(
        PromptBuilder::new("You are a helpful assistant.".to_string())
            .user_profile(Some(&profile))
            .build(),
        "You are a helpful assistant.\n\n[User Profile]\nDescription: A keen listener."
    );
}

#[test]
fn prompt_only_profile_renders_section() {
    let profile = UserProfileSettings {
        prompt: "Speak concisely.".to_string(),
        ..empty_profile()
    };
    assert_eq!(
        PromptBuilder::new("You are a helpful assistant.".to_string())
            .user_profile(Some(&profile))
            .build(),
        "You are a helpful assistant.\n\n[User Profile]\nPrompt: Speak concisely."
    );
}

#[test]
fn all_fields_render_in_label_order() {
    let profile = UserProfileSettings {
        name: "Ada".to_string(),
        description: "A keen listener.".to_string(),
        prompt: "Speak concisely.".to_string(),
        ..empty_profile()
    };
    assert_eq!(
        PromptBuilder::new("You are a helpful assistant.".to_string())
            .user_profile(Some(&profile))
            .build(),
        "You are a helpful assistant.\n\n[User Profile]\n\
         Name: Ada\n\
         Description: A keen listener.\n\
         Prompt: Speak concisely."
    );
}

#[test]
fn empty_persona_with_content_profile_has_no_leading_blank_line() {
    let profile = UserProfileSettings {
        name: "Ada".to_string(),
        ..empty_profile()
    };
    assert_eq!(
        PromptBuilder::new(String::new())
            .user_profile(Some(&profile))
            .build(),
        "[User Profile]\nName: Ada"
    );
}

#[test]
fn unicode_fields_render_verbatim() {
    let profile = UserProfileSettings {
        name: "Äda 🎵".to_string(),
        description: "Café naïve 東京".to_string(),
        prompt: "Je suis prompt — émoji ✓".to_string(),
        ..empty_profile()
    };
    assert_eq!(
        PromptBuilder::new("Vous êtes un assistant.".to_string())
            .user_profile(Some(&profile))
            .build(),
        "Vous êtes un assistant.\n\n[User Profile]\n\
         Name: Äda 🎵\n\
         Description: Café naïve 東京\n\
         Prompt: Je suis prompt — émoji ✓"
    );
}

#[test]
fn name_trimmed_of_surrounding_whitespace() {
    let profile = UserProfileSettings {
        name: "  Ada  ".to_string(),
        ..empty_profile()
    };
    assert_eq!(
        PromptBuilder::new("You are a helpful assistant.".to_string())
            .user_profile(Some(&profile))
            .build(),
        "You are a helpful assistant.\n\n[User Profile]\nName: Ada"
    );
}

#[test]
fn voice_profile_id_is_not_prompt_content() {
    let profile = UserProfileSettings {
        voice_profile_id: "voice-42".to_string(),
        ..empty_profile()
    };
    assert_eq!(
        PromptBuilder::new("You are a helpful assistant.".to_string())
            .user_profile(Some(&profile))
            .build(),
        "You are a helpful assistant."
    );
}
