// SPDX-License-Identifier: MIT

use std::collections::HashSet;

use anima_core::settings::UserProfileSettings;
use anima_runtime::settings::{SettingsError, valid_voice_profile_id};
use rune::{El, TextEdit, col, row};

use crate::{State, theme};

const INVALID_PROFILE: &str =
    "User profile settings contain invalid values. Check each field and try again.";
const LOAD_FAILED: &str = "Could not load your profile. Check your saved settings and try again.";
const SAVE_FAILED_AWAY: &str = "Could not save your profile. Open Your profile to retry.";

// Track actual text edits, not focus or selection changes. A refresh can replace
// untouched fields without keeping a second copy of the description and prompt.
#[derive(Default)]
struct Field {
    input: TextEdit,
    loaded_revision: u64,
}

impl Field {
    fn edited(&self) -> bool {
        self.input.content_revision() != self.loaded_revision
    }

    fn change(&self) -> Option<String> {
        self.edited().then(|| self.input.text.clone())
    }
}

#[derive(Default, PartialEq, Eq)]
enum Status {
    #[default]
    Unloaded,
    Editing,
    Saving,
    SavingAway,
    Saved,
    SaveFailed,
}

#[derive(Default)]
pub(crate) struct ProfileEditor {
    request: u64,
    refresh_after_save: bool,
    status: Status,
    // A failed refresh blocks writes, but does not discard a failed Save or its draft.
    load_error: Option<&'static str>,
    absent: bool,
    name: Field,
    description: Field,
    prompt: Field,
    voice: Field,
    voice_ids: Option<HashSet<String>>,
}

impl super::Settings {
    /// A rejected, explicitly submitted edit still needs a retry or dismissal.
    pub(crate) fn profile_failed(&self) -> bool {
        self.profile_editor.status == Status::SaveFailed
    }

    /// Re-entering the same editor would first discard its draft.
    pub(crate) fn editing_profile(&self) -> bool {
        self.stage_route
            .is_some_and(|route| route.page == super::StagePage::Profile)
    }
}

impl ProfileEditor {
    pub(super) fn saving(&self) -> bool {
        matches!(self.status, Status::Saving | Status::SavingAway)
    }

    fn loaded(&self) -> bool {
        self.status != Status::Unloaded
    }

    fn editable(&self) -> bool {
        self.loaded() && !self.saving() && self.load_error.is_none()
    }

    fn dirty(&self) -> bool {
        self.name.edited()
            || self.description.edited()
            || self.prompt.edited()
            || self.voice.edited()
    }

    fn can_save(&self) -> bool {
        self.editable() && (self.absent || self.dirty()) && valid_id(&self.voice.input.text)
    }

    fn fields(&mut self, profile: UserProfileSettings) -> [(&mut Field, String); 4] {
        [
            (&mut self.name, profile.name),
            (&mut self.description, profile.description),
            (&mut self.prompt, profile.prompt),
            (&mut self.voice, profile.voice_profile_id),
        ]
    }

    fn apply(&mut self, profile: Option<UserProfileSettings>) {
        let committed = self.saving();
        let mut changed = self.absent != profile.is_none();
        self.absent = profile.is_none();
        for (field, value) in self.fields(profile.unwrap_or_default()) {
            if !committed && field.edited() {
                continue;
            }
            if field.input.text != value {
                field.input.replace_text(value);
                changed = true;
            }
            field.loaded_revision = field.input.content_revision();
        }
        self.load_error = None;
        if committed {
            self.status = Status::Saved;
        } else if !self.loaded() || (changed && self.status == Status::Saved) {
            self.status = Status::Editing;
        }
    }

    fn clear(&mut self) {
        *self = Self {
            request: self.request.wrapping_add(1),
            ..Default::default()
        };
    }
}

fn valid_id(id: &str) -> bool {
    id.is_empty() || valid_voice_profile_id(id)
}

pub(crate) fn open(s: &mut State) {
    if s.notice.as_deref() == Some(SAVE_FAILED_AWAY) {
        s.notice = None;
    }
    let editor = &mut s.settings.profile_editor;
    // Back cannot retract an accepted write. Rejoining that save avoids a read
    // overtaking it and showing the old profile after a quick return.
    if editor.saving() {
        editor.status = Status::Saving;
        editor.refresh_after_save = true;
    } else {
        refresh(s);
    }
}

pub(crate) fn leave(s: &mut State) {
    let editor = &mut s.settings.profile_editor;
    if editor.saving() {
        editor.status = Status::SavingAway;
    } else {
        editor.clear();
    }
}

pub(crate) fn refresh(s: &mut State) {
    let editor = &mut s.settings.profile_editor;
    if editor.saving() {
        // The invalidation may belong to a newer edit or to speech settings.
        editor.refresh_after_save = true;
        return;
    }
    if !editor.loaded() {
        editor.load_error = None;
    }
    editor.request = editor.request.wrapping_add(1);
    let request = editor.request;
    s.task(
        |handle| async move {
            let (profile, voices) = tokio::join!(
                handle.saved_settings::<UserProfileSettings>(),
                handle.voice_profiles(),
            );
            // Only exact, unambiguous IDs belong here. A failed lookup is not an empty list.
            let ids = voices
                .ok()
                .map(|list| list.profiles.into_iter().map(|voice| voice.id).collect());
            (profile, ids)
        },
        move |s, (profile, voices)| {
            let editor = &mut s.settings.profile_editor;
            if editor.request != request {
                return;
            }
            editor.voice_ids = voices;
            match profile {
                Ok(profile) => editor.apply(profile),
                Err(SettingsError::Invalid) => editor.load_error = Some(INVALID_PROFILE),
                Err(_) => editor.load_error = Some(LOAD_FAILED),
            }
        },
    );
}

#[cfg(feature = "ui-test")]
pub(crate) fn ready(s: &State) -> bool {
    s.settings.profile_editor.loaded()
}

fn reset(s: &mut State) {
    let editor = &mut s.settings.profile_editor;
    if !editor.editable() {
        return;
    }
    for (field, value) in editor.fields(UserProfileSettings::default()) {
        field.input.replace_text(value);
    }
    if editor.status != Status::SaveFailed {
        editor.status = Status::Editing;
    }
}

fn save(s: &mut State) {
    let editor = &mut s.settings.profile_editor;
    if !editor.can_save() {
        return;
    }
    let name = editor.name.change();
    let description = editor.description.change();
    let prompt = editor.prompt.change();
    let voice = editor.voice.change();
    editor.request = editor.request.wrapping_add(1);
    editor.status = Status::Saving;
    s.task(
        move |handle| async move {
            handle
                .update::<UserProfileSettings>(move |profile| {
                    if let Some(name) = name {
                        profile.name = name;
                    }
                    if let Some(description) = description {
                        profile.description = description;
                    }
                    if let Some(prompt) = prompt {
                        profile.prompt = prompt;
                    }
                    if let Some(voice) = voice {
                        profile.voice_profile_id = voice;
                    }
                })
                .await
        },
        |s, result| {
            let editor = &mut s.settings.profile_editor;
            let away = editor.status == Status::SavingAway;
            let refresh_after_save = std::mem::take(&mut editor.refresh_after_save);
            match result {
                Ok(_) if away => editor.clear(),
                Ok(saved) => editor.apply(Some(saved)),
                Err(error) => {
                    editor.status = Status::SaveFailed;
                    // The stored profile may have become invalid since the editor opened.
                    if matches!(error, SettingsError::Invalid) {
                        editor.load_error = Some(INVALID_PROFILE);
                    }
                    if away && s.interactive() {
                        s.notice = Some(SAVE_FAILED_AWAY.into());
                    }
                }
            }
            if away {
                // Setup may be waiting to inherit this profile. A rejected
                // write has no invalidation; a successful one's can arrive first.
                crate::onboarding::refresh_profile(s);
            } else if refresh_after_save {
                refresh(s);
            }
        },
    );
}

fn voice_hint(t: &theme::Theme, editor: &ProfileEditor) -> El {
    let id = editor.voice.input.text.as_str();
    if !valid_id(id) {
        return theme::hint(t, "Use up to 64 ASCII letters, digits, dots, underscores or hyphens, or leave the ID blank.")
            .key("user-profile-voice-error").role("alert").color(t.danger);
    }
    let (key, message) = match &editor.voice_ids {
        _ if id.is_empty() => (
            "user-profile-voice-empty",
            "Leave blank for no voice profile.",
        ),
        None => (
            "user-profile-voice-unavailable",
            "Could not check local voice profiles. You can still keep this ID.",
        ),
        Some(ids) if ids.contains(id) => (
            "user-profile-voice-found",
            "This ID matches a local voice profile.",
        ),
        Some(_) => (
            "user-profile-voice-missing",
            "No local voice profile matches this ID. Keep it for later or clear it.",
        ),
    };
    theme::hint(t, message).key(key).role("status")
}

pub(crate) fn view(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.profile_editor;
    let mut body = col().key("user-profile-editor").w_full().gap(16.0);
    if let Some(error) = editor.load_error {
        body = body
            .child(
                theme::hint(t, error)
                    .key("user-profile-load-error")
                    .role("alert")
                    .color(t.danger),
            )
            .child(theme::button(t, "user-profile-retry", "Retry", refresh));
        if !editor.loaded() {
            return body;
        }
    } else if !editor.loaded() {
        return body.child(theme::hint(t, "Loading your profile…").role("status"));
    }
    body = body.child(theme::hint(t, "Your name, description and extra prompt are shared with the chat model on future turns. This does not edit your characters."));
    if editor.absent {
        body = body.child(
            theme::hint(
                t,
                "No profile saved yet. These details won’t be shared until you save.",
            )
            .key("user-profile-unset")
            .role("status"),
        );
    }
    body = body.child(
        col()
            .w_full()
            .gap(16.0)
            .disabled(editor.saving())
            .child(theme::field(
                t,
                "user-profile-name",
                "Display name",
                &editor.name.input,
                |s| &mut s.settings.profile_editor.name.input,
            ))
            .child(theme::area(
                t,
                "user-profile-description",
                "Description",
                &editor.description.input,
                |s| &mut s.settings.profile_editor.description.input,
            ))
            .child(theme::area(
                t,
                "user-profile-prompt",
                "Extra prompt",
                &editor.prompt.input,
                |s| &mut s.settings.profile_editor.prompt.input,
            ))
            .child(theme::id_field(
                t,
                "user-profile-voice-profile-id",
                "Voice profile ID (optional)",
                &editor.voice.input,
                |s| &mut s.settings.profile_editor.voice.input,
            ))
            .child(voice_hint(t, editor))
            .child(theme::hint(
                t,
                "The ID stays out of chat prompts and does not switch the speaking voice.",
            )),
    );
    if editor.load_error.is_none() && editor.status == Status::SaveFailed {
        body = body.child(
            theme::hint(
                t,
                "Could not save your profile. Your changes are still here. Try saving again.",
            )
            .key("user-profile-save-error")
            .role("alert")
            .color(t.danger),
        );
    } else if editor.load_error.is_none() && editor.status == Status::Saved && !editor.dirty() {
        body = body.child(
            theme::hint(t, "Profile saved.")
                .key("user-profile-saved")
                .role("status"),
        );
    }
    body.child(
        row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(8.0)
            .child(
                theme::primary(
                    t,
                    "user-profile-save",
                    if editor.saving() {
                        "Saving…"
                    } else {
                        "Save profile"
                    },
                    save,
                )
                .disabled(!editor.can_save()),
            )
            .child(
                theme::button(t, "user-profile-reset", "Reset draft", reset)
                    .disabled(!editor.editable()),
            )
            .child(
                theme::button(t, "user-profile-cancel", "Cancel", |s| s.back())
                    .disabled(editor.saving()),
            ),
    )
}
