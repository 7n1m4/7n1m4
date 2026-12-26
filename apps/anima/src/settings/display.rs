// SPDX-License-Identifier: MIT
//! Choose the profile default without replacing a character's model.

use anima_runtime::models::{ModelEditError, ModelEntry, ModelInventory};
use rune::{El, col, row, text};

use super::discover::{Filter, format_filters, format_label};
use crate::stage::{DisplaySelection, display_selection};
use crate::theme::Selected;
use crate::{State, theme};

const FAILED_AWAY: &str = "The stage default was not saved. Open Display Models to review it.";

#[derive(Default, PartialEq, Eq)]
enum Submission {
    #[default]
    Idle,
    Saving,
    Saved,
    Failed(ModelEditError),
}

#[derive(Default)]
pub(super) struct Editor {
    request: u64,
    reading: bool,
    refresh_after_save: bool,
    away: bool,
    blocked_review: bool,
    filter: Filter,
    inventory: Option<ModelInventory>,
    load_error: Option<ModelEditError>,
    // The exact reviewed row, including the default and revision it was read against.
    draft: Option<ModelEntry>,
    submission: Submission,
}

impl Editor {
    fn clear(&mut self) {
        *self = Self {
            request: self.request.wrapping_add(1),
            ..Self::default()
        };
    }

    fn submitted(&self) -> bool {
        matches!(self.submission, Submission::Saving | Submission::Failed(_))
    }

    fn stale(&self) -> bool {
        matches!(
            self.submission,
            Submission::Failed(ModelEditError::Conflict)
        ) || matches!((&self.inventory, &self.draft), (Some(list), Some(draft)) if !list.entries.contains(draft))
    }

    fn can_save(&self) -> bool {
        !self.reading
            && self.load_error.is_none()
            && self.submission != Submission::Saving
            && !self.stale()
            && matches!((&self.inventory, &self.draft), (Some(list), Some(draft)) if list.default_id.as_ref() != Some(&draft.id))
    }
}

pub(super) fn saving(s: &State) -> bool {
    s.settings.display.submission == Submission::Saving
}

pub(super) fn save_failed(s: &State) -> bool {
    matches!(s.settings.display.submission, Submission::Failed(_))
}

#[cfg(feature = "ui-test")]
pub(super) fn ready(s: &State) -> bool {
    let editor = &s.settings.display;
    !editor.reading
        && editor.load_error.is_none()
        && editor.inventory.is_some()
        && !matches!(display_selection(s), DisplaySelection::Resolving)
}

pub(super) fn open(s: &mut State) {
    if s.notice.as_deref() == Some(FAILED_AWAY) {
        s.notice = None;
    }
    s.settings.display.away = false;
    refresh(s);
}

pub(super) fn review(s: &mut State, entry: ModelEntry) {
    let editor = &mut s.settings.display;
    if editor.submitted() {
        editor.blocked_review = true;
    } else {
        editor.clear();
        editor.draft = Some(entry);
    }
    open(s);
}

pub(super) fn leave(s: &mut State) {
    let editor = &mut s.settings.display;
    if editor.submitted() {
        editor.request = editor.request.wrapping_add(1);
        editor.reading = false;
        editor.away = true;
        editor.blocked_review = false;
        editor.filter.query.focused = false;
    } else {
        editor.clear();
    }
}

pub(super) fn refresh(s: &mut State) {
    let editor = &mut s.settings.display;
    if editor.submission == Submission::Saving {
        editor.refresh_after_save = true;
        return;
    }
    editor.request = editor.request.wrapping_add(1);
    let request = editor.request;
    editor.reading = true;
    s.task(
        |h| async move { h.model_inventory().await },
        move |s, result| {
            let editor = &mut s.settings.display;
            if request != editor.request {
                return;
            }
            editor.reading = false;
            match result {
                Ok(list) => {
                    if editor.submission == Submission::Saved
                        && editor.inventory.as_ref() != Some(&list)
                    {
                        editor.submission = Submission::Idle;
                    }
                    editor.load_error = None;
                    editor.inventory = Some(list);
                }
                Err(error) => {
                    editor.inventory = None;
                    editor.load_error = Some(error);
                }
            }
        },
    );
}

fn choose(s: &mut State, request: u64, index: usize) {
    let editor = &mut s.settings.display;
    if request != editor.request
        || editor.reading
        || editor.load_error.is_some()
        || editor.submitted()
    {
        return;
    }
    let Some(list) = &editor.inventory else {
        return;
    };
    let entry = &list.entries[index];
    editor.draft = (list.default_id.as_ref() != Some(&entry.id)).then(|| entry.clone());
    editor.submission = Submission::Idle;
    editor.blocked_review = false;
}

fn discard(s: &mut State) {
    if !saving(s) {
        s.settings.display.clear();
        refresh(s);
    }
}

fn save(s: &mut State) {
    let editor = &mut s.settings.display;
    if !editor.can_save() {
        return;
    }
    let Some(entry) = &editor.draft else { return };
    let target = entry.target.clone();
    editor.request = editor.request.wrapping_add(1);
    editor.submission = Submission::Saving;
    editor.blocked_review = false;
    s.task(
        move |h| async move { h.select_stage_model(target).await },
        |s, result| {
            let editor = &mut s.settings.display;
            let refresh_after_save = std::mem::take(&mut editor.refresh_after_save);
            match result {
                Ok(_) if editor.away => {
                    editor.clear();
                    return;
                }
                Ok(list) => {
                    editor.submission = Submission::Saved;
                    editor.draft = None;
                    editor.inventory = Some(list);
                }
                Err(error) => {
                    editor.submission = Submission::Failed(error);
                    if editor.away && s.interactive() {
                        s.notice = Some(FAILED_AWAY.into());
                    }
                }
            }
            if refresh_after_save && !s.settings.display.away {
                refresh(s);
            }
        },
    );
}

fn name(entry: &ModelEntry) -> String {
    format!(
        "{} · {} · {}",
        entry.name,
        format_label(&entry.format),
        entry.id
    )
}

fn current(s: &State, list: &ModelInventory) -> El {
    let lookup = |id: &str| list.entries.iter().find(|entry| entry.id == id);
    let saved = match list.default_id.as_deref() {
        None => "No stage default saved.".into(),
        Some(id) => match lookup(id) {
            Some(entry) => format!("Saved default: {}", name(entry)),
            None => "The saved default is no longer in the local catalog.".into(),
        },
    };
    let (key, status) = match display_selection(s) {
        DisplaySelection::Resolving => ("resolving", "Checking the character’s stage selection…".into()),
        DisplaySelection::NoCharacter => ("no-character", "No active character. The default is used by characters without their own model.".into()),
        DisplaySelection::Unavailable => ("unavailable", "The character’s stage selection could not be read.".into()),
        DisplaySelection::Inline => ("override", "Character override: this character has its own model file or portrait. Saving a default won’t replace it.".into()),
        DisplaySelection::Override(id) => ("override", match id.and_then(lookup) {
            Some(entry) => format!("Character override: {}. Saving a default won’t replace it.", name(entry)),
            None => "This character’s model override is unavailable. The default won’t replace it.".into(),
        }),
        DisplaySelection::Profile(id) => ("profile", match id.and_then(lookup) {
            Some(entry) => format!("Stage selection from the profile: {}", name(entry)),
            None if id.is_none() => "This character has no model override or stage selection.".into(),
            None => "The stage selection is unavailable in this catalog.".into(),
        }),
    };
    col()
        .w_full()
        .gap(8.)
        .child(theme::hint(&s.theme, &saved).key("display-models-default"))
        .child(
            theme::hint(&s.theme, &status)
                .key(format!("display-models-{key}"))
                .role("status"),
        )
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.display;
    let busy = editor.reading || saving(s);
    let mut body = col().key("display-models").w_full().gap(16.)
        .child(theme::hint(t, "Choose a local catalog entry for characters without their own model. Saving a default doesn’t check whether the file can play."));
    if let Some(list) = &editor.inventory {
        body = body.child(current(s, list));
    }
    if editor.blocked_review {
        body = body.child(theme::hint(t, "Another choice was already submitted. Your new selection wasn’t applied. Return to Discover to review it again.")
            .key("display-models-blocked").role("alert").color(t.danger));
    }
    if let Some(draft) = &editor.draft {
        body = body.child(
            theme::hint(t, &format!("Review: {}", name(draft)))
                .key("display-models-review")
                .role("status"),
        );
    }
    let error = if let Some(error) = editor.load_error {
        Some(error.to_string())
    } else if editor.stale() {
        Some("The model or saved default changed. Discard this choice and review the current catalog.".into())
    } else if let Submission::Failed(error) = editor.submission {
        Some(error.to_string())
    } else {
        None
    };
    if let Some(message) = error {
        body = body.child(
            theme::hint(t, &message)
                .key("display-models-error")
                .role("alert")
                .color(t.danger),
        );
    } else if editor.submission == Submission::Saved {
        body = body.child(
            theme::hint(t, "Stage default saved.")
                .key("display-models-saved")
                .role("status"),
        );
    }
    if busy {
        let message = if saving(s) {
            "Saving the stage default…"
        } else {
            "Reading the local catalog…"
        };
        body = body.child(
            theme::hint(t, message)
                .key("display-models-busy")
                .role("status"),
        );
    }
    let mut actions = row()
        .w_full()
        .min_w(0.)
        .flex_wrap()
        .gap(8.)
        .child(theme::button(t, "display-models-reload", "Reload", refresh).disabled(busy));
    if editor.draft.is_some() {
        let label = if save_failed(s) {
            "Retry save"
        } else {
            "Save default"
        };
        actions = actions
            .child(
                theme::primary(t, "display-models-save", label, save).disabled(!editor.can_save()),
            )
            .child(
                theme::button(t, "display-models-discard", "Discard choice", discard)
                    .disabled(saving(s)),
            );
    }
    body = body.child(actions);
    let Some(list) = &editor.inventory else {
        return body;
    };
    if list.entries.is_empty() {
        return body.child(theme::hint(t, "No models in your local catalog. A character’s own file is separate from this list.")
            .key("display-models-empty").role("status"));
    }
    body = body
        .child(theme::field(
            t,
            "display-model-search",
            "Find a model by name or ID",
            &editor.filter.query,
            |s| &mut s.settings.display.filter.query,
        ))
        .child(format_filters(s, &editor.filter, "display-models", |s| {
            &mut s.settings.display.filter
        }));
    let request = editor.request;
    let mut rows = editor.filter.matching(&list.entries).peekable();
    if rows.peek().is_none() {
        return body.child(
            theme::hint(t, "No display models match these filters.")
                .key("display-models-no-match")
                .role("status"),
        );
    }
    for (index, entry) in rows {
        let selected = editor.draft.as_ref().map_or_else(
            || list.default_id.as_ref() == Some(&entry.id),
            |draft| draft == entry,
        );
        let label = name(entry);
        let key = format!("display-model-select-{index}");
        let press = move |s: &mut State| choose(s, request, index);
        let button = if selected {
            theme::primary(t, &key, "Selected", press)
        } else {
            theme::button(t, &key, "Choose", press)
        };
        body = body.child(
            col()
                .w_full()
                .min_w(0.)
                .gap(8.)
                .padding(12.)
                .fill(t.surface)
                .radius(12.)
                .child(text(&label).font(t.kit.ty.ui_medium).color(t.text).wrap())
                .child(
                    button
                        .label(format!("Choose {label}"))
                        .role("radio")
                        .checked(selected)
                        .selected(selected)
                        .disabled(busy || save_failed(s)),
                ),
        );
    }
    body
}
