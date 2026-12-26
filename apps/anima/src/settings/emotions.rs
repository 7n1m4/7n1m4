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
    refresh_after_save: bool,
    original: Option<EmotionPreferences>,
    status: Status,
    source: Source,
    invalid: Option<String>,
    model: TextEdit,
    slots: [TextEdit; 6],
    notes: TextEdit,
    mappings_edited: bool,
    preset_notice: Option<&'static str>,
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

    fn edited(&mut self, mappings: bool) {
        if self.status != Status::Rejected {
            self.status = Status::Edited;
        }
        self.mappings_edited |= mappings;
        self.preset_notice = None;
        self.invalid = None;
    }

    fn fill(&mut self, values: [&str; 6]) {
        for (slot, value) in self.slots.iter_mut().zip(values) {
            slot.replace_text(value);
        }
        self.edited(true);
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
    let editor = &mut s.settings.emotions;
    if editor.status == Status::SavingAway {
        editor.status = Status::Saving;
    }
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
                Ok(Some(prefs)) if editor.original.as_ref() == Some(&prefs) => {
                    editor.source = Source::Current;
                }
                // A failed read is not proof of a conflict. Keep the draft and
                // allow another check against the same original snapshot.
                Err(CardError::Runtime(_)) if editor.dirty() => editor.source = Source::Unavailable,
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
    let model = if model.is_empty() {
        &original.settings.model_id
    } else {
        model
    };
    if let Some(values) = preset(model) {
        editor.fill(values);
        editor.preset_notice = Some("Preset applied to the draft. Save to keep these mappings.");
    } else {
        editor.preset_notice =
            Some("No built-in preset for this model. Your mappings haven’t changed.");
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
    let edited = EmotionSettings {
        model_id: editor.model.text.clone(),
        // Suggestions are not saved by an unrelated notes-only edit.
        mappings: if editor.mappings_edited {
            editor.slots.each_ref().map(|slot| slot.text.clone())
        } else {
            original.settings.mappings.clone()
        },
        model_expression_prompt: editor.notes.text.clone(),
    };
    if !edited.is_valid() {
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
    s.task(
        move |handle| async move { handle.save_emotion_preferences(original, edited).await },
        |s, result| {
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
                    if away && s.interactive() {
                        s.notice = Some(SAVE_FAILED_AWAY.into());
                    }
                }
            }
            if !away && refresh_after {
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
    let mut body = col().key("emotion-calibration").w_full().gap(16.0).child(
        theme::hint(
            t,
            "Map six emotions to expression or motion names on the active character.",
        )
        .key("emotion-calibration-help"),
    );
    let Some(original) = &editor.original else {
        let message = match editor.status {
            Status::Empty => theme::hint(t, "Select a character in the library, then retry.")
                .key("emotion-calibration-empty")
                .role("status"),
            Status::Unavailable(error) => theme::hint(t, error)
                .key("emotion-calibration-load-error")
                .role("alert")
                .color(t.danger),
            _ => return body.child(theme::hint(t, "Loading character…").role("status")),
        };
        return body.child(message).child(theme::button(
            t,
            "emotion-calibration-retry",
            "Retry",
            refresh,
        ));
    };
    body = body
        .child(theme::hint(t, &format!("Character: {}", original.name)).key("emotion-character"));
    if editor.source == Source::Changed {
        body = body.child(theme::hint(t, "This character changed or is no longer available. Your draft hasn’t been saved. Copy anything you need before reloading.")
            .key("emotion-calibration-stale").role("alert").color(t.danger));
    } else if editor.source == Source::Unavailable {
        body = body.child(theme::hint(t, "Can’t check the active character right now. Retry to check without losing your changes.")
            .key("emotion-calibration-read-error").role("alert").color(t.danger))
            .child(theme::button(t, "emotion-calibration-retry", "Retry", refresh));
    }
    let mut fields = col()
        .w_full()
        .gap(12.0)
        .disabled(editor.saving())
        .child(theme::id_field_changed(
            t,
            "emotion-model-id",
            "Display model ID",
            &editor.model,
            |s| &mut s.settings.emotions.model,
            |s, _| s.settings.emotions.edited(false),
        ))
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
    if let Some(notice) = editor.preset_notice {
        fields = fields.child(
            theme::hint(t, notice)
                .key("emotion-preset-status")
                .role("status"),
        );
    } else if !original.calibrated
        && !editor.mappings_edited
        && preset(&original.settings.model_id).is_some()
    {
        fields = fields.child(theme::hint(t, "Empty slots show preset suggestions. Edit a slot or apply the preset to save all six fields. Leave a field blank to remove its mapping."));
    }
    for (i, (label, edit)) in FIELDS.into_iter().enumerate() {
        fields = fields.child(theme::id_field_changed(
            t,
            &format!("emotion-slot-{}", EMOTION_SLOTS[i]),
            label,
            &editor.slots[i],
            edit,
            |s, _| s.settings.emotions.edited(true),
        ));
    }
    fields = fields.child(theme::area_changed(t, "emotion-directives", "Expression notes", &editor.notes,
        |s| &mut s.settings.emotions.notes, 4, |s, _| s.settings.emotions.edited(false)))
        .child(theme::hint(t, "These notes may be sent to the chat model with future messages. Leave blank to remove them."));
    body = body.child(fields);
    if let Some(message) = &editor.invalid {
        body = body.child(
            theme::hint(t, message)
                .key("emotion-calibration-invalid")
                .role("alert")
                .color(t.danger),
        );
    } else if editor.status == Status::Rejected && editor.source == Source::Current {
        body = body.child(theme::hint(t, "Could not save the calibration. Your changes are still here. Try again or discard them.")
            .key("emotion-calibration-save-error").role("alert").color(t.danger));
    } else if editor.status == Status::Saved {
        body = body.child(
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
    body.child(
        row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(8.0)
            .child(
                theme::primary(t, "emotion-calibration-save", label, save)
                    .disabled(!editor.can_save()),
            )
            .child(
                theme::button(
                    t,
                    "emotion-calibration-discard",
                    "Discard and reload",
                    discard,
                )
                .disabled(!editor.dirty()),
            ),
    )
}
