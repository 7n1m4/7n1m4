// SPDX-License-Identifier: MIT

//! Explicit edits to the shortcuts and idle limit used by new chat turns.

use anima_core::settings::{ChatSendMode, ChatSettings, ChatSuggestMode};
use anima_runtime::settings::SettingsError;
use rune::{El, TextEdit, col, row};

use crate::theme::{self, Selected};
use crate::{Screen, State, chat};

const INVALID: &str = "Chat settings contain invalid values. Check each field and try again.";
const CHANGED: &str = "A preference you edited changed elsewhere. Reload before saving.";
const FAILED_AWAY: &str = "Could not save chat preferences. Open Chat preferences to retry.";

#[derive(Default, PartialEq)]
enum Status {
    #[default]
    Editing,
    Saving,
    SavingAway,
    SavingReopened,
    Saved,
    SaveFailed,
}

#[derive(Default)]
pub(super) struct Editor {
    request: u64,
    loaded: Option<ChatSettings>,
    load_error: Option<&'static str>,
    send: ChatSendMode,
    suggest: ChatSuggestMode,
    timeout: TextEdit,
    status: Status,
}

impl Editor {
    fn saving(&self) -> bool {
        matches!(
            self.status,
            Status::Saving | Status::SavingAway | Status::SavingReopened
        )
    }

    fn editable(&self) -> bool {
        self.loaded.is_some() && self.load_error.is_none() && !self.saving()
    }

    fn clear(&mut self) {
        *self = Self {
            request: self.request.wrapping_add(1),
            ..Default::default()
        };
    }

    fn changed(&mut self) {
        if self.status == Status::Saved {
            self.status = Status::Editing;
        }
    }

    fn milliseconds(&self) -> Option<u64> {
        let text = &self.timeout.text;
        if !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse().ok()
    }

    fn apply(&mut self, next: ChatSettings) {
        self.load_error = None;
        if let Some(base) = &self.loaded {
            if *base == next {
                return;
            }
            // Keep each local edit (including an invalid paste), but take live
            // changes to untouched fields. Never lend a conflict a new base.
            let send = self.send != base.send_mode;
            let suggest = self.suggest != base.suggest_mode;
            let timeout = self.milliseconds() != Some(base.stream_idle_timeout_ms);
            if (send && next.send_mode != base.send_mode)
                || (suggest && next.suggest_mode != base.suggest_mode)
                || (timeout && next.stream_idle_timeout_ms != base.stream_idle_timeout_ms)
            {
                self.load_error = Some(CHANGED);
                return;
            }
            if !send {
                self.send = next.send_mode;
            }
            if !suggest {
                self.suggest = next.suggest_mode;
            }
            if !timeout && next.stream_idle_timeout_ms != base.stream_idle_timeout_ms {
                self.timeout
                    .replace_text(next.stream_idle_timeout_ms.to_string());
            }
            self.changed();
        } else {
            self.send = next.send_mode;
            self.suggest = next.suggest_mode;
            self.timeout
                .replace_text(next.stream_idle_timeout_ms.to_string());
        }
        self.loaded = Some(next);
    }
}

pub(super) fn saving(s: &State) -> bool {
    s.settings.chat_preferences.saving()
}

pub(super) fn save_failed(s: &State) -> bool {
    s.settings.chat_preferences.status == Status::SaveFailed
}

#[cfg(feature = "ui-test")]
pub(super) fn ready(s: &State) -> bool {
    s.settings.chat_preferences.editable() && !save_failed(s)
}

pub(super) fn open(s: &mut State) {
    if s.notice.as_deref() == Some(FAILED_AWAY) {
        s.notice = None;
    }
    if saving(s) {
        s.settings.chat_preferences.status = Status::SavingReopened;
    } else {
        refresh(s);
    }
}

pub(super) fn leave(s: &mut State) {
    let editor = &mut s.settings.chat_preferences;
    editor.timeout.focused = false;
    if editor.saving() {
        editor.status = Status::SavingAway;
    } else if editor.status == Status::SaveFailed {
        // A rejected submission still belongs to this editor, even if another
        // editor opens during Quit. A late refresh must not dismiss it.
        editor.request = editor.request.wrapping_add(1);
    } else {
        editor.clear();
    }
}

pub(super) fn refresh(s: &mut State) {
    let editor = &mut s.settings.chat_preferences;
    if editor.saving() {
        // Saving invalidates any older read and settles with a fresh one.
        return;
    }
    editor.request = editor.request.wrapping_add(1);
    let request = editor.request;
    s.task(
        |handle| async move { handle.chat_preferences().await },
        move |s, result| {
            let editor = &mut s.settings.chat_preferences;
            if editor.request != request {
                return;
            }
            match result {
                Ok(next) => editor.apply(next),
                Err(SettingsError::Invalid) => editor.load_error = Some(INVALID),
                Err(_) => editor.load_error = Some("Could not load chat preferences."),
            }
        },
    );
}

// Detached chat shares this editor with the main window. Never adopt, discard,
// or submit a form the user is editing there, including a rejected submission.
pub(crate) fn send_key_issue(s: &State) -> Option<&'static str> {
    let editor = &s.settings.chat_preferences;
    if save_failed(s) {
        Some(if editor.load_error == Some(CHANGED) {
            "Chat preferences changed elsewhere. Review the unsaved changes."
        } else {
            "Could not save chat preferences. Your changes are still available."
        })
    } else if !editor.saving()
        && (editor.loaded.is_some() || s.settings.editing(super::StagePage::ChatPreferences))
    {
        Some("Finish editing Chat preferences before changing the send key here.")
    } else {
        None
    }
}

pub(crate) fn send_key_review(s: &State, issue: &str) -> El {
    let mut panel = col().w_full().gap(4.).child(
        theme::hint(&s.theme, issue)
            .key("chat-send-key-error")
            .role("alert")
            .color(s.theme.danger),
    );
    let editing = s.screen == Screen::Settings && s.settings.stage_route.is_some();
    if !editing || s.window_hidden() {
        panel = panel.child(theme::button(
            &s.theme,
            "chat-send-key-review",
            if editing {
                "Show Settings"
            } else {
                "Review chat preferences"
            },
            |s| {
                // Re-show a closed primary without leaving its current form.
                // Opening a different page here could discard another draft.
                if s.screen == Screen::Settings {
                    if s.window_hidden() {
                        s.navigate(Screen::Settings);
                    }
                    if s.settings.stage_route.is_some() {
                        return;
                    }
                }
                super::recover_editor(s, super::StagePage::ChatPreferences);
            },
        ));
    }
    panel
}

pub(crate) fn save_send_key(s: &mut State, base: ChatSettings, mode: ChatSendMode) {
    if saving(s) || send_key_issue(s).is_some() || base.send_mode == mode {
        return;
    }
    let editor = &mut s.settings.chat_preferences;
    editor.apply(base);
    editor.send = mode;
    submit(s, Status::SavingAway);
}

fn save(s: &mut State) {
    submit(s, Status::Saving);
}

fn submit(s: &mut State, status: Status) {
    let editor = &mut s.settings.chat_preferences;
    if !editor.editable() || editor.status == Status::Saved {
        return;
    }
    let Some(stream_idle_timeout_ms) = editor.milliseconds() else {
        return;
    };
    // Even an untouched form can explicitly commit the legacy 30 s migration.
    let base = editor.loaded.clone().expect("loaded chat preferences");
    let draft = ChatSettings {
        send_mode: editor.send,
        suggest_mode: editor.suggest,
        stream_idle_timeout_ms,
    };
    editor.request = editor.request.wrapping_add(1);
    let toolbar = status == Status::SavingAway;
    editor.status = status;
    chat::saving_settings(s, true);
    s.task(
        move |handle| async move { handle.save_chat_preferences(base, draft).await },
        move |s, result| {
            chat::saving_settings(s, false);
            let editor = &mut s.settings.chat_preferences;
            let away = editor.status == Status::SavingAway;
            let announce = editor.status == Status::Saving;
            match result {
                Ok(saved) => {
                    editor.clear();
                    if !away {
                        editor.apply(saved);
                        if announce {
                            editor.status = Status::Saved;
                        }
                    }
                }
                Err(error) => {
                    editor.status = Status::SaveFailed;
                    if matches!(error, SettingsError::Invalid) {
                        editor.load_error = Some(CHANGED);
                    }
                    // The toolbar already presents an alert with direct recovery.
                    if away && s.interactive() && (!toolbar || s.screen != Screen::Chat) {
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

fn shortcuts<M: Copy + PartialEq + 'static>(
    s: &State,
    label: &'static str,
    options: &[(M, &'static str, &'static str)],
    selected: M,
    field: fn(&mut Editor) -> &mut M,
) -> El {
    let t = &s.theme;
    let mut choices = row().w_full().flex_wrap().gap(8.);
    for &(mode, key, name) in options {
        let press = move |s: &mut State| {
            let editor = &mut s.settings.chat_preferences;
            if editor.editable() && *field(editor) != mode {
                *field(editor) = mode;
                editor.changed();
            }
        };
        let button = if selected == mode {
            theme::primary(t, key, name, press)
        } else {
            theme::button(t, key, name, press)
        };
        choices = choices.child(
            button
                .label(format!("{label}: {name}"))
                .selected(selected == mode)
                .disabled(!s.settings.chat_preferences.editable()),
        );
    }
    col()
        .w_full()
        .gap(8.)
        .child(theme::title(t, label))
        .child(choices)
}

pub(crate) fn send_key_hint(send: ChatSendMode, suggest: ChatSuggestMode) -> Option<&'static str> {
    use ChatSendMode as Send;
    use ChatSuggestMode as Suggest;
    match (send, suggest) {
        (Send::DoubleEnter, Suggest::Enter) => Some(
            "Enter is reserved for suggestions, so Double Enter cannot send. Use the Send button.",
        ),
        (Send::Enter, Suggest::Enter)
        | (Send::CtrlEnter, Suggest::CtrlEnter)
        | (Send::DoubleEnter, Suggest::DoubleEnter) => {
            Some("These shortcuts match. Suggestions take priority. Use the Send button.")
        }
        _ => None,
    }
}

fn gesture_hint(send: ChatSendMode, suggest: ChatSuggestMode) -> &'static str {
    if let Some(hint) = send_key_hint(send, suggest) {
        return hint;
    }
    match (send, suggest) {
        (_, ChatSuggestMode::Disabled) => {
            "Only the shortcut is off. The Suggest button still works."
        }
        (ChatSendMode::Enter, ChatSuggestMode::DoubleEnter) => {
            "Enter sends before a second press can request suggestions. Use the Suggest button."
        }
        _ => "Use the suggestion shortcut to request ideas for your next message.",
    }
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.chat_preferences;
    let mut body = col().key("chat-preferences-editor").w_full().gap(12.);
    if let Some(error) = editor.load_error {
        let stale = error == CHANGED;
        body = body.child(
            theme::hint(t, error)
                .key(if stale {
                    "chat-stale"
                } else {
                    "chat-load-error"
                })
                .role("alert")
                .color(t.danger),
        );
        if !stale {
            body = body.child(theme::button(t, "chat-retry", "Retry", refresh));
        }
    } else if editor.loaded.is_none() {
        return body.child(theme::hint(t, "Loading chat preferences…").role("status"));
    }
    if editor.loaded.is_some() {
        body = body
            .child(shortcuts(
                s,
                "Send shortcut",
                &[
                    (ChatSendMode::Enter, "chat-send-enter", "Enter"),
                    (ChatSendMode::CtrlEnter, "chat-send-ctrl-enter", "Ctrl+Enter"),
                    (ChatSendMode::DoubleEnter, "chat-send-double-enter", "Double Enter"),
                ],
                editor.send,
                |editor| &mut editor.send,
            ))
            .child(theme::hint(t, "Shift+Enter inserts a new line. Ctrl+Enter also accepts Command+Enter. For Double Enter, press twice within 350 ms."))
            .child(shortcuts(
                s,
                "Suggestion shortcut",
                &[
                    (ChatSuggestMode::Enter, "chat-suggest-enter", "Enter"),
                    (ChatSuggestMode::CtrlEnter, "chat-suggest-ctrl-enter", "Ctrl+Enter"),
                    (ChatSuggestMode::DoubleEnter, "chat-suggest-double-enter", "Double Enter"),
                    (ChatSuggestMode::Disabled, "chat-suggest-disabled", "Disabled"),
                ],
                editor.suggest,
                |editor| &mut editor.suggest,
            ))
            .child(theme::hint(t, gesture_hint(editor.send, editor.suggest)).key("chat-shortcut-hint"));
        if editor.suggest != ChatSuggestMode::Disabled {
            body = body.child(theme::hint(
                t,
                "The suggestion shortcut needs text. On a blank draft, use the Suggest button.",
            ));
        }
        body = body
            .child(
                theme::id_field_changed(
                    t,
                    "chat-stream-idle-timeout-ms",
                    "Stream idle timeout (ms)",
                    &editor.timeout,
                    |s| &mut s.settings.chat_preferences.timeout,
                    |s, _| s.settings.chat_preferences.changed(),
                )
                .disabled(!editor.editable()),
            )
            .child(theme::hint(t, "How long to wait for the first reply text and between updates on new turns. Enter 0 for no idle limit. The old 30000 ms setting saves as 600000 ms (10 minutes)."));
    }
    let invalid = editor.milliseconds().is_none();
    if editor.load_error.is_none() {
        if invalid {
            body = body.child(
                theme::hint(
                    t,
                    "Enter a whole number of milliseconds from 0 to 18446744073709551615.",
                )
                .key("chat-timeout-error")
                .role("alert")
                .color(t.danger),
            );
        } else if editor.status == Status::SaveFailed {
            body = body.child(
                theme::hint(
                    t,
                    "Could not save chat preferences. Your edits are still here. Try saving again.",
                )
                .key("chat-save-error")
                .role("alert")
                .color(t.danger),
            );
        } else if editor.status == Status::Saved {
            body = body.child(
                theme::hint(t, "Chat preferences saved.")
                    .key("chat-saved")
                    .role("status"),
            );
        }
    }
    if editor.load_error == Some(CHANGED) || editor.status == Status::SaveFailed {
        body = body.child(theme::button(
            t,
            "chat-reload",
            "Discard draft and reload",
            |s| {
                s.settings.chat_preferences.clear();
                refresh(s);
            },
        ));
    }
    body.child(
        theme::primary(
            t,
            "chat-save",
            if editor.saving() {
                "Saving…"
            } else {
                "Save chat preferences"
            },
            save,
        )
        .disabled(!editor.editable() || invalid || editor.status == Status::Saved),
    )
}
