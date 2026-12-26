// SPDX-License-Identifier: MIT
//! Choose the profile default without replacing a character's model.

use anima_runtime::models::{ModelEditError, ModelEntry, ModelInventory, ModelTarget};
use rune::{El, col, row, text};

use super::discover::{self, Filter, availability_label, format_filters, format_label};
use crate::stage::{DisplaySelection, customizer, display_selection};
use crate::theme::Selected;
use crate::{State, theme};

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
    choice: u64,
    restore: Option<ModelTarget>,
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
            choice: self.choice,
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
        ) || matches!((&self.inventory, &self.draft), (Some(list), Some(draft))
            if !list.entries.iter().any(|entry| entry.target == draft.target))
    }

    fn can_save(&self) -> bool {
        !self.reading
            && self.load_error.is_none()
            && self.submission != Submission::Saving
            && !self.stale()
            && self.inventory.is_some()
            && self.draft.is_some()
    }

    fn row(&self, request: u64, index: usize) -> Option<&ModelEntry> {
        if request != self.request || self.reading || self.load_error.is_some() || self.submitted()
        {
            return None;
        }
        let entry = self.inventory.as_ref()?.entries.get(index)?;
        self.filter.predicate()(entry).then_some(entry)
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

pub(super) fn customizing(s: &State) -> bool {
    customizer::reviewed(s).is_some()
}

pub(super) fn back(s: &mut State) -> bool {
    if !customizing(s) {
        return false;
    }
    if customizer::back(s) {
        return true;
    }
    let reviewed = customizer::reviewed(s).cloned();
    if let (Some(before), Some(after)) = (s.settings.display.restore.take(), &reviewed)
        && !before.same_descriptor(after)
    {
        // Follow an acknowledged mapping edit for focus only. A pending stage
        // selection still has to match the revision and default it reviewed.
        discover::edited(s, &before, after);
    }
    s.settings.display.restore = reviewed;
    customizer::leave(s);
    refresh(s);
    true
}

pub(super) fn leave(s: &mut State) {
    if customizing(s) {
        customizer::leave(s);
    }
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
    if customizing(s) {
        // Back always revalidates the inventory before enabling its actions.
        return;
    }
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
                    if editor.restore.as_ref().is_some_and(|target| {
                        !list
                            .entries
                            .iter()
                            .any(|entry| entry.target.same_descriptor(target))
                    }) {
                        editor.restore = None;
                    }
                    editor.load_error = None;
                    editor.inventory = Some(list);
                }
                Err(error) => {
                    // Keep the last known choices for comparison only. A failed
                    // refresh can never grant a write against that snapshot.
                    if editor
                        .inventory
                        .as_ref()
                        .is_some_and(|list| list.entries.is_empty())
                    {
                        editor.inventory = None;
                    }
                    if editor.submission == Submission::Saved {
                        editor.submission = Submission::Idle;
                    }
                    editor.load_error = Some(error);
                }
            }
        },
    );
}

fn choose(s: &mut State, request: u64, index: usize) {
    let editor = &mut s.settings.display;
    let Some(entry) = editor.row(request, index) else {
        return;
    };
    editor.draft = Some(entry.clone());
    editor.choice = editor.choice.wrapping_add(1);
    editor.submission = Submission::Idle;
    editor.blocked_review = false;
}

fn customize(s: &mut State, request: u64, index: usize) {
    let editor = &mut s.settings.display;
    let Some(entry) = editor.row(request, index).cloned() else {
        return;
    };
    editor.request = editor.request.wrapping_add(1);
    editor.filter.query.focused = false;
    editor.restore = Some(entry.target.clone());
    customizer::open_review(s, entry);
}

fn discard(s: &mut State) {
    if !saving(s) {
        let editor = &mut s.settings.display;
        editor.draft = None;
        editor.submission = Submission::Idle;
        editor.blocked_review = false;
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
    let request = editor.request;
    editor.submission = Submission::Saving;
    editor.blocked_review = false;
    s.task(
        move |h| async move { h.select_stage_model(target).await },
        move |s, result| {
            let editor = &mut s.settings.display;
            let refresh_after_save = std::mem::take(&mut editor.refresh_after_save);
            match result {
                Ok(_) if editor.away => {
                    editor.clear();
                    return;
                }
                Ok(list) => {
                    editor.submission = if request == editor.request {
                        Submission::Saved
                    } else {
                        Submission::Idle
                    };
                    editor.draft = None;
                    editor.inventory = Some(list);
                }
                Err(error) => {
                    // Keep a rejected submission for review and Quit recovery,
                    // but never send its error to another page's notice area.
                    editor.submission = Submission::Failed(error);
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
        DisplaySelection::NoBody => ("no-body", "This character was set up without a body and won’t use the stage default. Use ‘Choose a model’ on stage to give it one.".into()),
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
    if customizing(s) {
        return customizer::view(s);
    }
    let t = &s.theme;
    let editor = &s.settings.display;
    let busy = editor.reading || saving(s);
    let mut body = col().key("display-models").w_full().gap(16.)
        .child(theme::hint(t, "Choose a local catalog entry for characters without their own model. Saving a default doesn’t check whether the file can play."));
    if let Some(list) = &editor.inventory {
        if editor.load_error.is_some() {
            body = body.child(
                theme::hint(
                    t,
                    "Showing the last catalog read successfully. Reload to make changes.",
                )
                .key("display-models-stale")
                .role("status"),
            );
        } else {
            body = body.child(current(s, list));
        }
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
        Some(discover::catalog_error(error))
    } else if editor.stale() {
        Some("The model or saved default changed. Discard this choice and review the current catalog.".into())
    } else if let Submission::Failed(error) = editor.submission {
        Some(format!("The stage default was not saved. {error}"))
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
    } else if editor.submission == Submission::Saved
        && let Some(list) = &editor.inventory
        && let Some(selected) = list
            .entries
            .iter()
            .find(|entry| list.default_id.as_ref() == Some(&entry.id))
    {
        body = body.child(
            theme::hint(
                t,
                &format!("Stage default saved. Selected {}.", name(selected)),
            )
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
        .key(format!(
            "display-actions-{}-{}",
            editor.request, editor.choice
        ))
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
    body = body
        .child(theme::field_changed(
            t,
            "display-model-search",
            "Find a model by name or ID",
            &editor.filter.query,
            |s| &mut s.settings.display.filter.query,
            |s, _| s.settings.display.restore = None,
        ))
        .child(format_filters(s, &editor.filter, "display-models", |s| {
            s.settings.display.restore = None;
            &mut s.settings.display.filter
        }));
    if list.entries.is_empty()
        && editor.filter.kind.is_none()
        && editor.filter.query.text.trim().is_empty()
    {
        return body.child(theme::hint(t, "No models in your local catalog. A character’s own file is separate from this list.")
            .key("display-models-empty").role("status"));
    }
    let request = editor.request;
    let mut rows = editor.filter.matching(&list.entries).peekable();
    if rows.peek().is_none() {
        return body.child(
            theme::hint(t, "No display models match these filters.")
                .key("display-models-no-match")
                .role("status"),
        );
    }
    let disabled = busy || save_failed(s) || editor.load_error.is_some();
    let draft = editor
        .draft
        .as_ref()
        .filter(|_| !disabled && !editor.stale());
    for (index, entry) in rows {
        let selected = draft.map_or_else(
            || list.default_id.as_ref() == Some(&entry.id),
            |draft| draft.target == entry.target,
        );
        let label = name(entry);
        let key = format!("display-model-select-{index}");
        let press = move |s: &mut State| choose(s, request, index);
        let button = if selected {
            theme::primary(t, &key, "Selected", press)
        } else {
            theme::button(t, &key, "Choose", press)
        };
        let customize_key = format!("display-model-customize-{index}");
        let mut edit = theme::button(t, &customize_key, "Customize", move |s| {
            customize(s, request, index);
        })
        .label(format!("Customize {label}"))
        .disabled(disabled);
        if !disabled
            && editor
                .restore
                .as_ref()
                .is_some_and(|target| entry.target.same_descriptor(target))
        {
            edit = edit.on_mount(move |s: &mut State, tx| {
                let editor = &mut s.settings.display;
                if editor.request == request && editor.restore.take().is_some() {
                    tx.scroll_into_view(customize_key.as_str());
                    tx.focus(customize_key.as_str(), true);
                }
            });
        }
        body = body.child(
            col()
                .key(format!("display-row-{request}-{index}-{disabled}"))
                .w_full()
                .min_w(0.)
                .gap(8.)
                .padding(12.)
                .fill(t.surface)
                .radius(12.)
                .child(discover::format_caption(
                    discover::format_icon(t, &entry.format)
                        .key(format!("display-model-icon-{index}")),
                    text(&label).font(t.kit.ty.ui_medium).color(t.text),
                ))
                .child(theme::hint(t, availability_label(entry)))
                .child(
                    row()
                        .w_full()
                        .min_w(0.)
                        .flex_wrap()
                        .gap(8.)
                        .child(
                            button
                                .label(format!("Choose {label}"))
                                .description(availability_label(entry))
                                .role("radio")
                                .checked(selected)
                                .selected(selected)
                                .disabled(disabled),
                        )
                        .child(edit),
                ),
        );
    }
    body
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use crate::settings::{self, StagePage};
    use anima_core::settings::{SettingsSection, StageModelSettings};
    use anima_runtime::ProfilePaths;
    use anima_store::{Database, SettingsRepo};
    use rune::{Env, Runtime};
    use serde_json::json;
    use std::time::{Duration, Instant};

    fn panel() -> (tempfile::TempDir, tokio::runtime::Runtime, Runtime<State>) {
        let size = (900., 1500.);
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let workers = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let profile =
            workers.block_on(async { anima_runtime::Runtime::open(paths.clone()).unwrap() });
        // Seed before subscribing so no setup invalidation can race the held read.
        let store = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
        store.set(StageModelSettings::KEY, &json!({"modelId":"first", "catalog":[
            {"id":"first","name":"First","format":"vrm","source":"file","file":"first.vrm","url":""},
            {"id":"second","name":"Late Model","format":"live2d-zip","source":"file","file":"private.zip","url":""}
        ]})).unwrap();
        drop(store);
        let mut ui = crate::test_app_with_runtime("settings", size, profile)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.));
        let deadline = Instant::now() + Duration::from_secs(5);
        while ui.find("settings-route-mdl-display-models").is_none() {
            ui.frame(0.);
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        (root, workers, ui)
    }

    // Admit the real profile operation, but don't run it until the user has
    // had a chance to see the pending state or navigate away.
    fn defer(ui: &mut Runtime<State>, action: fn(&mut State)) -> tokio::runtime::Runtime {
        let gate = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        ui.update(|s, _| {
            let owner = std::mem::replace(&mut s.executor, gate.handle().clone());
            action(s);
            s.executor = owner;
        });
        ui.frame(0.);
        gate
    }

    fn finish(ui: &mut Runtime<State>, gate: tokio::runtime::Runtime) {
        gate.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                while gate.metrics().num_alive_tasks() != 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
        });
        ui.frame(0.);
    }

    #[test]
    fn a_pending_catalog_disables_reload_and_cannot_publish_after_back() {
        let (_root, _workers, mut ui) = panel();
        let enter = |s: &mut State| settings::open_stage(s, StagePage::Display);
        let gate = defer(&mut ui, enter);
        assert!(ui.find("display-models-busy").is_some());
        assert!(
            ui.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("display-models-reload") && e.disabled)
        );
        assert!(!ui.accessibility_json().to_string().contains("Late Model"));
        finish(&mut ui, gate);
        assert!(ui.accessibility_json().to_string().contains("Late Model"));
        assert!(ui.find("display-models-busy").is_none());
        assert!(
            ui.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("display-models-reload") && !e.disabled)
        );
        ui.click("settings-back");
        let gate = defer(&mut ui, enter);
        assert!(ui.find("display-models-busy").is_some());
        ui.click("settings-back");
        finish(&mut ui, gate);
        assert!(ui.find("settings-route-mdl-display-models").is_some());
        assert!(!ui.accessibility_json().to_string().contains("Late Model"));
        assert!(ui.state.settings.display.inventory.is_none());
    }

    #[test]
    fn late_selection_receipts_never_replace_the_new_page_or_announce_success_or_failure_there() {
        for replace in [false, true] {
            let (_root, _workers, mut ui) = panel();
            let gate = defer(&mut ui, |s| settings::open_stage(s, StagePage::Display));
            finish(&mut ui, gate);
            ui.click("display-model-select-1");
            let gate = defer(&mut ui, save);
            assert!(ui.find("display-models-busy").is_some());
            ui.click("settings-back");
            ui.update(|s, _| settings::open_stage(s, StagePage::Discover));
            ui.frame(0.);
            let h = ui.state.runtime_handle().unwrap();
            if replace {
                ui.state
                    .executor
                    .block_on(h.update::<StageModelSettings>(|settings| {
                        settings.catalog[1].name = "Replacement".into();
                    }))
                    .unwrap();
            }
            finish(&mut ui, gate);
            let saved = ui.state.executor.block_on(h.model_inventory()).unwrap();
            assert_eq!(
                saved.default_id.as_deref(),
                Some(if replace { "first" } else { "second" })
            );
            assert!(ui.find("discover-avatars").is_some());
            assert!(
                ui.find("display-models-error").is_none()
                    && ui.find("display-models-saved").is_none()
            );
            assert!(ui.state.notice.is_none());
            assert_eq!(save_failed(&ui.state), replace);
            assert!(!saving(&ui.state));
        }
    }
}
