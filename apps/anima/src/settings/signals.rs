// SPDX-License-Identifier: MIT

use anima_core::cards::AiriJournalingThreshold as Threshold;
use anima_runtime::cards::{
    CardError,
    preferences::{DreamPreferences, DreamSettings},
};
use rune::{El, TextEdit, Tx, WakeKey, col, row, text};
use rune_kit::{Field, TextInput};

use crate::theme::Selected;
use crate::{State, theme};

const DEBOUNCE: WakeKey = WakeKey::new(u64::from_be_bytes(*b"dreams01"));
const FAILED_AWAY: &str =
    "Could not save Memory Signals. Open The Dream State to review your changes.";

struct Limit {
    key: &'static str,
    label: &'static str,
    default: u32,
    max: u32,
    field: fn(&mut DreamSettings) -> &mut u32,
}

const LIMITS: [Limit; 3] = [
    Limit {
        key: "dream-max-sessions",
        label: "Max sessions per day (1–24)",
        default: 4,
        max: 24,
        field: |v| &mut v.max_sessions_per_day,
    },
    Limit {
        key: "dream-timeout",
        label: "Timeout in minutes (1–1440)",
        default: 60,
        max: 1440,
        field: |v| &mut v.session_timeout_minutes,
    },
    Limit {
        key: "dream-min-turns",
        label: "Min turns to dream (1–100)",
        default: 4,
        max: 100,
        field: |v| &mut v.min_conversation_turns,
    },
];

struct Draft {
    identity: u64,
    original: DreamPreferences,
    values: DreamSettings,
    inputs: [TextEdit; LIMITS.len()],
}

impl Draft {
    fn new(identity: u64, original: DreamPreferences) -> Self {
        let mut draft = Self {
            identity,
            values: original.settings,
            original,
            inputs: Default::default(),
        };
        draft.normalize();
        draft
    }

    fn normalize(&mut self) {
        for (input, limit) in self.inputs.iter_mut().zip(&LIMITS) {
            let value = *(limit.field)(&mut self.values);
            if input.text.parse::<u32>() != Ok(value) || input.text.starts_with('0') {
                input.replace_text(value.to_string());
            }
        }
    }

    // The guarded write can return unrelated, newer card fields. Keep changes
    // made while it ran, but do not silently rebase a competing edit to a leaf.
    fn accept(
        &mut self,
        request: u64,
        mut sent: DreamSettings,
        mut saved: DreamPreferences,
    ) -> bool {
        if !self.original.matches_submission(sent, &saved) {
            if self.values != sent && !self.original.can_rebase(sent, self.values, &saved) {
                return false;
            }
            // A held press belongs to the original setting, not an unrelated
            // edit merged into this receipt. Ordinary saves keep input focus.
            self.identity = request;
        }
        let values = &mut self.values;
        let fresh = &mut saved.settings;
        if values.enabled == sent.enabled {
            values.enabled = fresh.enabled;
        }
        if values.strict_afk_gating == sent.strict_afk_gating {
            values.strict_afk_gating = fresh.strict_afk_gating;
        }
        if values.journaling_threshold == sent.journaling_threshold {
            values.journaling_threshold = fresh.journaling_threshold;
        }
        for (limit, input) in LIMITS.iter().zip(&mut self.inputs) {
            let field = limit.field;
            let value = field(values);
            let latest = *field(fresh);
            if *value == *field(&mut sent) && *value != latest {
                *value = latest;
                input.replace_text(latest.to_string());
            }
        }
        self.original = saved;
        true
    }
}

#[derive(Default)]
enum Load {
    #[default]
    Loading,
    Empty,
    Failed(&'static str),
    Ready,
    RefreshFailed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rejection {
    Changed,
    Unavailable,
}

#[derive(Default)]
pub(super) struct Editor {
    open: bool,
    request: u64,
    load: Load,
    draft: Option<Draft>,
    due: Option<f64>,
    saving: bool,
    saved: bool,
    rejected: Option<Rejection>,
    refresh_after_save: bool,
}

impl Editor {
    fn clear(&mut self) {
        *self = Self {
            request: self.request.wrapping_add(1),
            ..Default::default()
        };
    }

    fn pending(&self) -> bool {
        self.saving || self.due.is_some() || self.rejected.is_some()
    }
}

pub(super) fn saving(s: &State) -> bool {
    s.settings.signals.saving
}

pub(super) fn save_failed(s: &State) -> bool {
    s.settings.signals.rejected.is_some()
}

#[cfg(feature = "ui-test")]
pub(super) fn ready(s: &State) -> bool {
    !matches!(s.settings.signals.load, Load::Loading)
}

pub(super) fn open(s: &mut State) {
    if s.notice.as_deref() == Some(FAILED_AWAY) {
        s.notice = None;
    }
    s.settings.signals.open = true;
    refresh(s);
}

pub(super) fn leave(s: &mut State) {
    s.settings.signals.open = false;
    flush(s);
    if !s.settings.signals.pending() {
        s.settings.signals.clear();
    }
}

pub(super) fn refresh(s: &mut State) {
    let editor = &mut s.settings.signals;
    if !editor.open {
        return;
    }
    let switched = editor
        .draft
        .as_ref()
        .is_some_and(|d| d.original.card_id() != s.card_id);
    if editor.pending() {
        if switched && !editor.saving {
            editor.rejected = Some(Rejection::Changed);
            editor.due = None;
        }
        editor.refresh_after_save = true;
        return;
    }
    if switched {
        editor.draft = None;
        editor.saved = false;
    }
    if editor.draft.is_none() {
        editor.load = Load::Loading;
    }
    editor.refresh_after_save = false;
    editor.request = editor.request.wrapping_add(1);
    let request = editor.request;
    s.task(
        |handle| async move { handle.dream_preferences().await },
        move |s, result| {
            let editor = &mut s.settings.signals;
            if !editor.open || request != editor.request {
                return;
            }
            if editor.pending() {
                editor.refresh_after_save = true;
                return;
            }
            editor.load = match result {
                Ok(Some(snapshot)) => {
                    if editor.draft.as_ref().is_none_or(|d| d.original != snapshot) {
                        editor.saved = false;
                        editor.draft = Some(Draft::new(request, snapshot));
                    }
                    Load::Ready
                }
                Ok(None) => Load::Empty,
                Err(CardError::NotFound) => Load::Failed("Card not found."),
                Err(CardError::InvalidDocument) => Load::Failed(
                    "The character’s saved Dream State settings are invalid. Check the character card and try again.",
                ),
                Err(_) if editor.draft.is_some() => Load::RefreshFailed,
                Err(_) => Load::Failed("Could not load Memory Signals. Try again."),
            };
            if matches!(editor.load, Load::Empty | Load::Failed(_)) {
                editor.draft = None;
                editor.saved = false;
            }
        },
    );
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if s.settings.signals.due.is_some_and(|due| tx.clock() >= due) {
        flush(s);
        return true;
    }
    false
}

// One writer owns the original revision until its receipt arrives. Taking
// the deadline, even while saving, requests an immediate drain of later edits.
pub(super) fn flush(s: &mut State) {
    let editor = &mut s.settings.signals;
    editor.due = None;
    let Some(draft) = &mut editor.draft else {
        return;
    };
    if editor.rejected.is_some() {
        return;
    }
    draft.normalize();
    if editor.saving {
        return;
    }
    let sent = draft.values;
    if sent == draft.original.settings {
        if editor.refresh_after_save && s.interactive() {
            refresh(s);
        }
        return;
    }
    let original = draft.original.clone();
    editor.request = editor.request.wrapping_add(1);
    editor.saving = true;
    editor.saved = false;
    s.task(
        move |handle| async move { handle.save_dream_preferences(original, sent).await },
        move |s, result| {
            let editor = &mut s.settings.signals;
            editor.saving = false;
            let draft = editor.draft.as_mut().expect("saving retains the draft");
            editor.rejected = match result {
                Ok(saved) => {
                    (!draft.accept(editor.request, sent, saved)).then_some(Rejection::Changed)
                }
                Err(CardError::Changed | CardError::NotFound | CardError::InvalidDocument) => {
                    Some(Rejection::Changed)
                }
                Err(_) => Some(Rejection::Unavailable),
            };
            if editor.rejected.is_some() {
                editor.due = None;
                if !editor.open && s.interactive() {
                    s.notice = Some(FAILED_AWAY.into());
                }
                return;
            }
            editor.saved = true;
            editor.load = Load::Ready;
            // Check the committed card after all queued edits drain. A failed
            // shell snapshot may never deliver the CardsChanged invalidation.
            editor.refresh_after_save = true;
            if editor.due.is_none() {
                if !editor.open && draft.values == draft.original.settings {
                    editor.clear();
                } else {
                    flush(s);
                }
            }
        },
    );
}

fn draft(s: &mut State) -> &mut Draft {
    s.settings
        .signals
        .draft
        .as_mut()
        .expect("loaded Dream State")
}

fn changed(s: &mut State, tx: &mut Tx, index: usize) {
    let limit = &LIMITS[index];
    let d = draft(s);
    let input = &mut d.inputs[index];
    // Match the digits-only controls. Empty and zero use the per-field
    // default. Clamp while reading so even a long paste cannot overflow.
    if !input.text.bytes().all(|b| b.is_ascii_digit()) {
        let digits: String = input.text.chars().filter(char::is_ascii_digit).collect();
        input.replace_text(digits);
    }
    let number = input
        .text
        .bytes()
        .fold(0, |n, b| (n * 10 + u32::from(b - b'0')).min(limit.max));
    *(limit.field)(&mut d.values) = if number == 0 { limit.default } else { number };
    let editor = &mut s.settings.signals;
    editor.saved = false;
    if editor.rejected.is_none() {
        let due = tx.clock() + 0.150;
        editor.due = Some(due);
        tx.wake_at_key(DEBOUNCE, due);
    }
}

fn number(s: &State, d: &Draft, index: usize) -> El {
    let limit = &LIMITS[index];
    let kit = &s.theme.kit;
    let control = TextInput::new(&d.inputs[index])
        .label(limit.label)
        .input_mode(rune::InputMode::Numeric)
        .width(None)
        .on_edit(move |s: &mut State| &mut draft(s).inputs[index])
        .on_change(move |s, tx| changed(s, tx, index))
        .on_submit(|s, tx| {
            tx.cancel_wake(DEBOUNCE);
            flush(s);
        })
        .build(kit)
        .key(limit.key)
        .min_h(48.);
    Field::new()
        .label(limit.label)
        .control(control)
        .build(kit)
        .key(format!("{}-field", limit.key))
        .gap(16.)
}

fn switch(
    t: &theme::Theme,
    key: &str,
    label: &str,
    checked: bool,
    field: fn(&mut DreamSettings) -> &mut bool,
) -> El {
    row()
        .w_full()
        .gap(8.)
        .center_y()
        .child(
            text(label)
                .font(t.kit.ty.ui_medium)
                .color(t.text)
                .wrap()
                .grow(1.)
                .min_w(0.),
        )
        .child(
            theme::button(t, key, if checked { "On" } else { "Off" }, move |s| {
                let value = field(&mut draft(s).values);
                *value = !*value;
                flush(s);
            })
            .label(label)
            .role("switch")
            .checked(checked),
        )
}

fn threshold(t: &theme::Theme, current: Threshold) -> El {
    let mut choices = col().w_full().gap(8.).child(
        text("Journaling threshold")
            .font(t.kit.ty.ui_medium)
            .color(t.text)
            .wrap(),
    );
    for (value, key, label) in [
        (
            Threshold::Minimal,
            "dream-journaling-threshold-minimal",
            "Minimal — tags only",
        ),
        (
            Threshold::Balanced,
            "dream-journaling-threshold-balanced",
            "Balanced — significant moments",
        ),
        (
            Threshold::Lush,
            "dream-journaling-threshold-lush",
            "Lush — most sessions",
        ),
    ] {
        let choose = move |s: &mut State| {
            draft(s).values.journaling_threshold = value;
            flush(s);
        };
        let button = if current == value {
            theme::primary(t, key, label, choose)
        } else {
            theme::button(t, key, label, choose)
        };
        choices = choices.child(button.selected(value == current));
    }
    choices
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.signals;
    let mut body = col().key("dream-editor").w_full().gap(16.).child(
        theme::hint(t, "Memory Signals are saved for the active character. Background dreaming is unavailable.")
            .key("dream-state-summary"),
    );
    match editor.load {
        Load::Loading => {
            return body.child(theme::hint(t, "Loading Memory Signals…").role("status"));
        }
        Load::Empty => {
            return body.child(
                theme::hint(t, "No active card selected.")
                    .key("dream-no-card")
                    .role("status"),
            );
        }
        Load::Failed(message) => {
            return body
                .child(
                    theme::hint(t, message)
                        .key("dream-load-error")
                        .role("alert")
                        .color(t.danger),
                )
                .child(theme::button(t, "dream-reload", "Retry", refresh));
        }
        Load::RefreshFailed if !editor.pending() => {
            body = body
                .child(
                    theme::hint(
                        t,
                        if editor.saved {
                            "Saved, but could not refresh the latest settings."
                        } else {
                            "Could not refresh the latest settings."
                        },
                    )
                    .key("dream-sync-warning")
                    .role("alert"),
                )
                .child(theme::button(t, "dream-reload", "Retry refresh", refresh));
        }
        Load::Ready | Load::RefreshFailed => {}
    }
    let d = editor.draft.as_ref().expect("loaded Dream State");
    body = body.child(
        text(&d.original.name)
            .key("dream-character")
            .color(t.text)
            .wrap_anywhere(),
    );
    if let Some(rejection) = editor.rejected {
        let message = match rejection {
            Rejection::Changed => {
                "The character or its settings changed. These edits weren’t saved. Review them before reloading."
            }
            Rejection::Unavailable => "Could not save Memory Signals. Your changes are still here.",
        };
        body = body.child(
            theme::hint(t, message)
                .key("dream-save-error")
                .role("alert")
                .color(t.danger),
        );
        if rejection == Rejection::Unavailable {
            body = body.child(theme::primary(t, "dream-retry", "Retry save", |s| {
                s.settings.signals.rejected = None;
                flush(s);
            }));
        }
        body = body.child(theme::button(
            t,
            "dream-discard",
            "Discard edits and reload",
            |s| {
                s.settings.signals.clear();
                open(s);
            },
        ));
    } else if editor.saving {
        body = body.child(
            theme::hint(t, "Saving changes…")
                .key("dream-saving")
                .role("status"),
        );
    } else if editor.due.is_some() {
        body = body.child(
            theme::hint(t, "Changes pending…")
                .key("dream-pending")
                .role("status"),
        );
    } else if editor.saved {
        body = body.child(
            theme::hint(t, "Dream state updated.")
                .key("dream-save-status")
                .role("status"),
        );
    }
    // A release must not dispatch a press that began on another character
    // or another revision, even if the controls occupy the very same slots.
    let mut controls = col()
        .key(format!("dream-controls-{}", d.identity))
        .w_full()
        .gap(16.)
        .disabled(editor.rejected == Some(Rejection::Changed))
        .child(switch(t, "dream-state-enabled", "Enable Dream State", d.values.enabled, |v| &mut v.enabled))
        .child(threshold(t, d.values.journaling_threshold))
        .child(theme::hint(t, "Changes save automatically. Leave a number blank or enter 0 to reset it to its default (4 sessions, 60 minutes, 4 turns)."));
    for index in 0..LIMITS.len() {
        controls = controls.child(number(s, d, index));
    }
    body.child(controls.child(switch(
        t,
        "dream-strict-afk",
        "Strict AFK gating · only while away",
        d.values.strict_afk_gating,
        |v| &mut v.strict_afk_gating,
    )))
}
