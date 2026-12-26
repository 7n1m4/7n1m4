// SPDX-License-Identifier: MIT

//! The saved Vision temperature is independent of the route used by chat images.

use anima_runtime::settings::{SettingsError, VisionPreference, VisionTemperature};
use rune::{El, TextEdit, col};

use crate::{State, theme};

const INVALID_NUMBER: &str = "Advanced options temperature must be a number.";
const CHANGED: &str =
    "The Vision account, model or temperature changed. Reload before editing again.";
const FAILED_AWAY: &str = "Could not save the Vision temperature. Open Vision to retry.";

#[derive(Default, PartialEq)]
enum Status {
    #[default]
    Editing,
    Saving,
    SavingAway,
    Saved(VisionTemperature),
    SaveFailed,
}

#[derive(Default)]
pub(super) struct Editor {
    request: u64,
    loaded: Option<VisionPreference>,
    load_error: Option<&'static str>,
    input: TextEdit,
    edited: bool,
    invalid: bool,
    status: Status,
}

impl Editor {
    fn saving(&self) -> bool {
        matches!(self.status, Status::Saving | Status::SavingAway)
    }

    fn clear(&mut self) {
        *self = Self {
            request: self.request.wrapping_add(1),
            ..Default::default()
        };
    }

    fn needs_repair(&self) -> bool {
        self.loaded
            .is_some_and(|p| p.temperature == VisionTemperature::Invalid)
            && !self.edited
    }

    fn can_save(&self) -> bool {
        self.loaded.is_some()
            && self.load_error.is_none()
            && !self.saving()
            && (self.edited || self.needs_repair())
    }

    fn apply(&mut self, next: VisionPreference) {
        if self.edited || self.invalid || self.status == Status::SaveFailed {
            // A refreshed selection must never lend its revision to an older draft.
            self.load_error = (self.loaded != Some(next)).then_some(CHANGED);
            return;
        }
        self.load_error = None;
        if self.loaded == Some(next) {
            return;
        }
        if self.status != Status::Saved(next.temperature) {
            self.status = Status::Editing;
        }
        self.loaded = Some(next);
        self.input.replace_text(match next.temperature {
            VisionTemperature::Number(n) => n.to_string(),
            VisionTemperature::Unset | VisionTemperature::Invalid => String::new(),
        });
    }

    fn submitted(&self) -> Result<Option<f64>, ()> {
        let text = &self.input.text;
        if self.needs_repair() || text.len() > 64 {
            return Err(());
        }
        if text.is_empty() {
            return Ok(None);
        }
        // Do not join pasted lines or turn an invalid number into a reset.
        text.parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or(())
    }
}

pub(super) fn saving(s: &State) -> bool {
    s.settings.vision.saving()
}

pub(super) fn save_failed(s: &State) -> bool {
    s.settings.vision.status == Status::SaveFailed
}

#[cfg(feature = "ui-test")]
pub(super) fn ready(s: &State) -> bool {
    s.settings.vision.loaded.is_some()
}

pub(super) fn open(s: &mut State) {
    if s.notice.as_deref() == Some(FAILED_AWAY) {
        s.notice = None;
    }
    if saving(s) {
        s.settings.vision.status = Status::Saving;
    } else {
        refresh(s);
    }
}

pub(super) fn leave(s: &mut State) {
    let editor = &mut s.settings.vision;
    if editor.saving() {
        editor.status = Status::SavingAway;
    } else {
        editor.clear();
    }
}

pub(super) fn refresh(s: &mut State) {
    let editor = &mut s.settings.vision;
    if editor.saving() {
        // Every active Save settles with a fresh read, including rejected writes.
        return;
    }
    editor.request = editor.request.wrapping_add(1);
    let request = editor.request;
    s.task(
        |handle| async move { handle.vision_preference().await },
        move |s, result| {
            let editor = &mut s.settings.vision;
            if editor.request != request {
                return;
            }
            match result {
                Ok(next) => editor.apply(next),
                Err(SettingsError::Invalid) => {
                    editor.load_error =
                        Some("The saved Vision options have an unsupported format.");
                }
                Err(_) => editor.load_error = Some("Could not load the Vision preference."),
            }
        },
    );
}

fn save(s: &mut State) {
    let editor = &mut s.settings.vision;
    if !editor.can_save() {
        return;
    }
    let Ok(temperature) = editor.submitted() else {
        editor.invalid = true;
        return;
    };
    let expected = editor.loaded.expect("editable Vision preference");
    editor.request = editor.request.wrapping_add(1);
    editor.status = Status::Saving;
    s.task(
        move |handle| async move {
            handle
                .update_vision_temperature(expected, temperature)
                .await
        },
        move |s, result| {
            let editor = &mut s.settings.vision;
            let away = editor.status == Status::SavingAway;
            match result {
                Ok(()) => {
                    editor.clear();
                    if !away {
                        editor.status = Status::Saved(
                            temperature.map_or(VisionTemperature::Unset, VisionTemperature::Number),
                        );
                    }
                }
                Err(error) => {
                    editor.status = Status::SaveFailed;
                    if matches!(error, SettingsError::Invalid) {
                        editor.load_error = Some(CHANGED);
                    }
                    if away && s.interactive() {
                        s.notice = Some(FAILED_AWAY.into());
                    }
                }
            }
            if !away {
                refresh(s);
            }
        },
    );
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.vision;
    let mut body = col().key("vision-editor").w_full().gap(12.0)
        .child(theme::title(t, "Advanced options"))
        .child(theme::hint(t, "This saves a Vision preference only. Images attached in chat use the conversation’s provider and model. This does not enable screen capture."));
    if let Some(error) = editor.load_error {
        let stale = error == CHANGED;
        body = body
            .child(
                theme::hint(t, error)
                    .key(if stale {
                        "vision-stale"
                    } else {
                        "vision-load-error"
                    })
                    .role("alert")
                    .color(t.danger),
            )
            .child(if stale {
                theme::button(t, "vision-reload", "Discard draft and reload", |s| {
                    s.settings.vision.clear();
                    refresh(s);
                })
            } else {
                theme::button(t, "vision-retry", "Retry", refresh)
            });
    } else if editor.loaded.is_none() {
        return body.child(theme::hint(t, "Loading Vision preference…").role("status"));
    }
    if editor.loaded.is_none() {
        return body;
    }
    body = body.child(
        theme::id_field_changed(
            t,
            "vision-temperature",
            "Temperature (optional)",
            &editor.input,
            |s| &mut s.settings.vision.input,
            |s, _| {
                let editor = &mut s.settings.vision;
                editor.edited = true;
                editor.invalid = false;
                if editor.status != Status::SaveFailed {
                    editor.status = Status::Editing;
                }
            },
        )
        .disabled(editor.saving() || editor.load_error.is_some()),
    );
    if editor.invalid {
        body = body.child(
            theme::hint(t, INVALID_NUMBER)
                .key("vision-temperature-error")
                .role("alert")
                .color(t.danger),
        );
    } else if editor.needs_repair() {
        body = body.child(
            theme::hint(
                t,
                "The saved temperature is invalid. Enter a number to replace it.",
            )
            .key("vision-repair")
            .role("status"),
        );
    } else {
        body = body.child(theme::hint(
            t,
            "Enter a number using up to 64 characters, or clear the field to remove the override.",
        ));
    }
    if editor.load_error.is_none() {
        match editor.status {
            Status::SaveFailed if !editor.invalid => {
                body = body.child(theme::hint(t, "Could not save the Vision temperature. Your edit is still here. Try saving again.")
                    .key("vision-save-error").role("alert").color(t.danger));
            }
            Status::Saved(_) => {
                body = body.child(
                    theme::hint(t, "Vision preference saved.")
                        .key("vision-saved")
                        .role("status"),
                );
            }
            _ => {}
        }
    }
    body.child(
        theme::primary(
            t,
            "vision-save",
            if editor.saving() {
                "Saving…"
            } else {
                "Save temperature"
            },
            save,
        )
        .disabled(!editor.can_save()),
    )
}
