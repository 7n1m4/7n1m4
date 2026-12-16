// SPDX-License-Identifier: MIT
//! Optional daemon-owned additions to the client persona prompt.

use crate::settings::UserProfileSettings;

/// Compose a persona with an explicitly saved user profile.
///
/// An absent or text-empty profile leaves the persona byte-identical. Voice
/// selection is not prompt content and remains owned by the speech runtime.
#[derive(Default)]
pub struct PromptBuilder<'a> {
    persona: String,
    user_profile: Option<&'a UserProfileSettings>,
}

impl<'a> PromptBuilder<'a> {
    /// Start with the already joined client persona.
    pub fn new(persona: String) -> Self {
        Self {
            persona,
            user_profile: None,
        }
    }

    /// Supply a saved profile, or `None` when the section has never been saved.
    pub fn user_profile(mut self, profile: Option<&'a UserProfileSettings>) -> Self {
        self.user_profile = profile;
        self
    }

    /// Assemble the persona and optional `[User Profile]` section.
    pub fn build(mut self) -> String {
        let Some(profile) = self.user_profile else {
            return self.persona;
        };
        let fields = [
            ("Name", profile.name.trim()),
            ("Description", profile.description.trim()),
            ("Prompt", profile.prompt.trim()),
        ];
        if fields.iter().all(|(_, value)| value.is_empty()) {
            return self.persona;
        }
        if !self.persona.is_empty() {
            self.persona.push_str("\n\n");
        }
        self.persona.push_str("[User Profile]");
        for (label, value) in fields {
            if !value.is_empty() {
                self.persona.push('\n');
                self.persona.push_str(label);
                self.persona.push_str(": ");
                self.persona.push_str(value);
            }
        }
        self.persona
    }
}
