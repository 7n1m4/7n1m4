// SPDX-License-Identifier: MIT
//! Expression hints belong to the active character, not to the model catalog.

use anima_runtime::cards::{
    CardError,
    preferences::{
        EMOTION_NAME_MAX_BYTES, EMOTION_PROMPT_MAX_BYTES, EMOTION_SLOTS, EmotionPreferences,
        EmotionSettings,
    },
};
use rune::{El, TextEdit, col, row};

use crate::{State, theme};

const SAVE_FAILED_AWAY: &str =
    "Emotion calibration wasn’t saved. Open Emotion Calibration to retry or discard your changes.";

fn preset(model: &str) -> Option<[&'static str; 6]> {
    match model {
        "preset-vrm-1" | "preset-vrm-2" => {
            Some(["Fun", "Joy", "Angry", "Surprised", "Blink_L", "Sorrow"])
        }
        "preset-live2d-1" | "preset-live2d-2" => {
            Some(["exp_01", "exp_02", "exp_03", "exp_04", "exp_05", "exp_06"])
        }
        _ => None,
    }
}

#[derive(Default, PartialEq, Eq)]
enum Status {
    #[default]
    Loading,
    Empty,
    Unavailable(&'static str),
    Ready,
    Edited,
    Saving,
    SavingAway,
    Saved,
    Rejected,
}

#[derive(Default, PartialEq, Eq)]
enum Source {
    #[default]
    Current,
    Unavailable,
    Changed,
}

#[derive(Default)]
pub(super) struct Editor {
    request: u64,
    incarnation: u64,
    refresh_after_save: bool,
    original: Option<EmotionPreferences>,
    status: Status,
    source: Source,
    invalid: Option<String>,
    model: TextEdit,
    editing_model: bool,
    slots: [TextEdit; 6],
    notes: TextEdit,
    edited_slots: [bool; 6],
    preset_notice: Option<String>,
}

impl Editor {
    fn saving(&self) -> bool {
        matches!(self.status, Status::Saving | Status::SavingAway)
    }

    fn dirty(&self) -> bool {
        matches!(self.status, Status::Edited | Status::Rejected)
    }

    fn can_save(&self) -> bool {
        self.dirty() && self.source == Source::Current && self.invalid.is_none()
    }

    fn reset(&mut self) {
        *self = Self {
            request: self.request.wrapping_add(1),
            incarnation: self.incarnation.wrapping_add(1),
            ..Default::default()
        };
    }

    fn install(&mut self, prefs: EmotionPreferences, status: Status) {
        self.reset();
        self.model.replace_text(&prefs.settings.model_id);
        self.notes
            .replace_text(&prefs.settings.model_expression_prompt);
        // A saved empty slot is intentional. Never reseed it after clearing.
        let defaults = preset(&prefs.settings.model_id).filter(|_| !prefs.calibrated);
        for (i, value) in prefs.settings.mappings.iter().enumerate() {
            let text = match defaults {
                Some(values) if value.is_empty() => values[i],
                _ => value.as_str(),
            };
            self.slots[i].replace_text(text);
        }
        self.original = Some(prefs);
        self.status = status;
    }

    fn edited(&mut self) {
        if self.status != Status::Rejected {
            self.status = Status::Edited;
        }
        self.preset_notice = None;
        self.invalid = None;
    }

    fn fill(&mut self, values: [&str; 6]) {
        for (slot, value) in self.slots.iter_mut().zip(values) {
            slot.replace_text(value);
        }
        self.edited_slots.fill(true);
        self.edited();
    }
}

pub(super) fn saving(s: &State) -> bool {
    s.settings.emotions.saving()
}

pub(super) fn save_failed(s: &State) -> bool {
    s.settings.emotions.status == Status::Rejected
}

#[cfg(feature = "ui-test")]
pub(super) fn ready(s: &State) -> bool {
    s.settings.emotions.status != Status::Loading && !saving(s)
}

pub(super) fn open(s: &mut State) {
    if s.notice.as_deref() == Some(SAVE_FAILED_AWAY) {
        s.notice = None;
    }
    // A write from another visit must finish, but its success is not a
    // receipt for this visit. Load the current selection when it settles.
    refresh(s);
}

pub(super) fn leave(s: &mut State) {
    let editor = &mut s.settings.emotions;
    if editor.saving() {
        editor.status = Status::SavingAway;
    } else if editor.status == Status::Rejected {
        // A submitted draft outlives this visit until retried or explicitly discarded.
        editor.request = editor.request.wrapping_add(1);
        s.notice = Some(SAVE_FAILED_AWAY.into());
    } else {
        editor.reset();
    }
}

fn discard(s: &mut State) {
    s.settings.emotions.reset();
    refresh(s);
}

pub(super) fn refresh(s: &mut State) {
    let editor = &mut s.settings.emotions;
    if editor.saving() {
        editor.refresh_after_save = true;
        return;
    }
    if editor.source == Source::Changed {
        return;
    }
    if editor.original.is_none() {
        editor.status = Status::Loading;
    }
    editor.request = editor.request.wrapping_add(1);
    let request = editor.request;
    s.task(
        |handle| async move { handle.emotion_preferences().await },
        move |s, result| {
            let editor = &mut s.settings.emotions;
            if editor.request != request {
                return;
            }
            match result {
                Ok(Some(prefs))
                    if editor.original.as_ref().is_some_and(|before| before.same_calibration(&prefs)) =>
                {
                    // A library rename is not a competing calibration edit.
                    editor.original = Some(prefs);
                    editor.source = Source::Current;
                }
                // A failed read is not proof of a conflict. Keep the draft and
                // allow another check against the same original snapshot.
                Err(CardError::Runtime(_)) if editor.dirty() || editor.status == Status::Saved => {
                    editor.source = Source::Unavailable;
                }
                // Never rebase an edited form onto a different active card or revision.
                _ if editor.dirty() => editor.source = Source::Changed,
                Ok(Some(prefs)) => editor.install(prefs, Status::Ready),
                other => {
                    editor.reset();
                    editor.status = match other {
                        Ok(_) => Status::Empty,
                        Err(CardError::NotFound) => Status::Unavailable(
                            "The selected character is missing. Choose another in the library, then retry.",
                        ),
                        Err(CardError::InvalidDocument | CardError::InvalidJson) => Status::Unavailable(
                            "This character’s calibration data can’t be edited safely. Check the card in the library, then retry.",
                        ),
                        Err(_) => Status::Unavailable("Could not load the active character. Try again."),
                    };
                }
            }
        },
    );
}

fn apply_preset(s: &mut State) {
    let editor = &mut s.settings.emotions;
    let Some(original) = &editor.original else {
        return;
    };
    let model = editor.model.text.trim();
    if editor.model.text.chars().any(char::is_control) || model.len() > EMOTION_NAME_MAX_BYTES {
        editor.preset_notice = Some("Check the model ID. Your mappings haven’t changed.".into());
        return;
    }
    let model = if model.is_empty() {
        original.settings.model_id.trim()
    } else {
        model
    };
    if let Some(values) = preset(model) {
        let notice =
            format!("Applied the built-in preset for {model}. Save to keep these mappings.");
        editor.fill(values);
        editor.preset_notice = Some(notice);
    } else {
        editor.preset_notice = Some(format!(
            "No built-in preset for model {model}. Your mappings haven’t changed."
        ));
    }
}

fn save(s: &mut State) {
    let editor = &mut s.settings.emotions;
    if !editor.can_save() {
        return;
    }
    let Some(original) = &editor.original else {
        return;
    };
    // Suggestions belong to the resolved model. Neither a notes-only edit nor
    // editing one slot on a different model opts into the old model's preset.
    let include_suggestions = editor.edited_slots.contains(&true)
        && editor.model.text.trim() == original.settings.model_id.trim();
    let edited = EmotionSettings {
        model_id: editor.model.text.clone(),
        mappings: std::array::from_fn(|i| {
            if include_suggestions || editor.edited_slots[i] {
                editor.slots[i].text.clone()
            } else {
                original.settings.mappings[i].clone()
            }
        }),
        model_expression_prompt: editor.notes.text.clone(),
    };
    if !edited.is_valid() {
        editor.editing_model = true;
        editor.preset_notice = None;
        editor.invalid = Some(if edited.model_id.trim().is_empty() {
            "Enter a display model ID before saving.".into()
        } else if edited.model_expression_prompt.len() > EMOTION_PROMPT_MAX_BYTES {
            format!("Shorten the expression notes to {EMOTION_PROMPT_MAX_BYTES} bytes or fewer.")
        } else {
            format!(
                "Use one line of up to {EMOTION_NAME_MAX_BYTES} bytes for each model ID and expression name."
            )
        });
        return;
    }
    let original = original.clone();
    editor.request = editor.request.wrapping_add(1);
    editor.status = Status::Saving;
    editor.preset_notice = None;
    s.task(
        move |handle| async move { handle.save_emotion_preferences(original, edited).await },
        |s, result| {
            let visible = s.settings.editing(super::StagePage::Emotions);
            let editor = &mut s.settings.emotions;
            let away = editor.status == Status::SavingAway;
            let refresh_after = std::mem::take(&mut editor.refresh_after_save);
            match result {
                Ok(_) if away => editor.reset(),
                Ok(prefs) => editor.install(prefs, Status::Saved),
                Err(error) => {
                    editor.status = Status::Rejected;
                    if !matches!(error, CardError::Runtime(_)) {
                        editor.source = Source::Changed;
                    }
                    if !visible && s.interactive() {
                        s.notice = Some(SAVE_FAILED_AWAY.into());
                    }
                }
            }
            if visible && refresh_after {
                refresh(s);
            }
        },
    );
}

fn slot<const I: usize>(s: &mut State) -> &mut TextEdit {
    &mut s.settings.emotions.slots[I]
}

type SlotField = (&'static str, fn(&mut State) -> &mut TextEdit);
const FIELDS: [SlotField; 6] = [
    ("Smile", slot::<0>),
    ("Blush", slot::<1>),
    ("Pout", slot::<2>),
    ("Surprise", slot::<3>),
    ("Wink", slot::<4>),
    ("Shy", slot::<5>),
];

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.emotions;
    let body = col().key("emotion-calibration").w_full().gap(16.0).child(
        theme::hint(
            t,
            "Map six emotions to expression or motion names on the active character.",
        )
        .key("emotion-calibration-help"),
    );
    let Some(original) = editor
        .original
        .as_ref()
        .filter(|_| editor.status != Status::SavingAway)
    else {
        let message = match editor.status {
            Status::Empty => theme::hint(
                t,
                "No active character. Select one in the library, then retry.",
            )
            .key("emotion-calibration-empty")
            .role("status"),
            Status::Unavailable(error) => theme::hint(t, error)
                .key("emotion-calibration-load-error")
                .role("alert")
                .color(t.danger),
            _ => {
                return body.child(
                    theme::hint(t, "Loading character…")
                        .key("emotion-calibration-loading")
                        .role("status"),
                );
            }
        };
        return body.child(message).child(theme::button(
            t,
            "emotion-calibration-retry",
            "Retry",
            refresh,
        ));
    };
    // A held press resolves through Rune's current element path. A new card
    // or revision must never inherit a press on the preceding draft.
    let mut draft = col()
        .key(format!("emotion-draft-{}", editor.incarnation))
        .w_full()
        .gap(16.0)
        .child(theme::hint(t, &format!("Character: {}", original.name)).key("emotion-character"));
    if editor.source == Source::Changed {
        draft = draft.child(theme::hint(t, "This character changed or is no longer available. Your draft hasn’t been saved. Copy anything you need before reloading.")
            .key("emotion-calibration-stale").role("alert").color(t.danger));
    } else if editor.source == Source::Unavailable {
        let notice = if editor.status == Status::Saved {
            theme::hint(
                t,
                "The saved character couldn’t be checked again. Retry before making another save.",
            )
            .key("emotion-calibration-recheck")
            .role("status")
        } else {
            theme::hint(t, "Can’t check the active character right now. Retry to check without losing your changes.")
                .key("emotion-calibration-read-error").role("alert").color(t.danger)
        };
        draft = draft.child(notice).child(theme::button(
            t,
            "emotion-calibration-retry",
            "Retry",
            refresh,
        ));
    }
    let resolved = &original.settings.model_id;
    let model = if editor.editing_model {
        &editor.model.text
    } else {
        resolved
    };
    let mut fields = col().w_full().gap(12.0).disabled(editor.saving()).child(
        row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(8.0)
            .child(
                theme::hint(t, &format!("Model: {model}"))
                    .key("emotion-model-label")
                    .min_w(0.0)
                    .grow(1.0),
            )
            .child(theme::button(
                t,
                "emotion-model-change",
                if editor.editing_model {
                    "Done"
                } else {
                    "Change"
                },
                |s| {
                    let editor = &mut s.settings.emotions;
                    editor.editing_model = !editor.editing_model;
                },
            )),
    );
    if editor.editing_model {
        fields = fields.child(theme::id_field_changed(
            t,
            "emotion-model-id",
            "Display model ID",
            &editor.model,
            |s| &mut s.settings.emotions.model,
            |s, _| s.settings.emotions.edited(),
        ));
    } else if editor.model.text != *resolved {
        fields = fields.child(
            theme::hint(t, &format!("Draft model: {}", editor.model.text))
                .key("emotion-model-draft"),
        );
    }
    fields = fields
        .child(theme::hint(
            t,
            "This ID labels the mapping. It doesn’t switch the stage model or play an expression.",
        ))
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .flex_wrap()
                .gap(8.0)
                .child(theme::button(
                    t,
                    "emotion-apply-preset",
                    "Apply preset",
                    apply_preset,
                ))
                .child(theme::button(
                    t,
                    "emotion-clear-mappings",
                    "Clear mappings",
                    |s| s.settings.emotions.fill([""; 6]),
                )),
        );
    if let Some(notice) = &editor.preset_notice {
        fields = fields.child(
            theme::hint(t, notice)
                .key("emotion-preset-status")
                .role("status"),
        );
    } else if !original.calibrated
        && editor.edited_slots.contains(&false)
        && preset(resolved).is_some()
    {
        let help = if editor.model.text.trim() == resolved.trim() {
            "Empty slots show preset suggestions. Edit a slot or apply the preset to save all six fields. Leave a field blank to remove its mapping."
        } else {
            "Unedited suggestions from the previous model won’t be saved. Apply a preset or enter the new model’s expressions."
        };
        fields = fields.child(theme::hint(t, help));
    }
    for (i, (label, edit)) in FIELDS.into_iter().enumerate() {
        fields = fields.child(theme::id_field_changed(
            t,
            &format!("emotion-slot-{}", EMOTION_SLOTS[i]),
            label,
            &editor.slots[i],
            edit,
            move |s, _| {
                let editor = &mut s.settings.emotions;
                editor.edited_slots[i] = true;
                editor.edited();
            },
        ));
    }
    fields = fields.child(theme::area_changed(t, "emotion-directives", "Expression notes", &editor.notes,
        |s| &mut s.settings.emotions.notes, 4, |s, _| s.settings.emotions.edited()))
        .child(theme::hint(t, "These notes may be sent to the chat model with future messages. Leave blank to remove them."));
    draft = draft.child(fields);
    if let Some(message) = &editor.invalid {
        draft = draft.child(
            theme::hint(t, message)
                .key("emotion-calibration-invalid")
                .role("alert")
                .color(t.danger),
        );
    } else if editor.status == Status::Rejected && editor.source == Source::Current {
        draft = draft.child(theme::hint(t, "Could not save the calibration. Your changes are still here. Try again or discard them.")
            .key("emotion-calibration-save-error").role("alert").color(t.danger));
    } else if editor.status == Status::Saved {
        draft = draft.child(
            theme::hint(t, "Emotion calibration saved.")
                .key("emotion-calibration-saved")
                .role("status"),
        );
    }
    let label = match editor.status {
        Status::Saving => "Saving…",
        Status::Rejected if editor.source == Source::Current => "Retry save",
        _ => "Save calibration",
    };
    let mut actions = row().w_full().min_w(0.0).flex_wrap().gap(8.0).child(
        theme::primary(t, "emotion-calibration-save", label, save).disabled(!editor.can_save()),
    );
    if editor.dirty() {
        actions = actions.child(theme::button(
            t,
            "emotion-calibration-discard",
            "Discard and reload",
            discard,
        ));
    } else if editor.source == Source::Current && !editor.saving() {
        actions = actions.child(theme::button(
            t,
            "emotion-calibration-reload",
            "Reload",
            refresh,
        ));
    }
    body.child(draft.child(actions))
}
