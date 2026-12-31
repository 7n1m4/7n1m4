// SPDX-License-Identifier: MIT
//! The same conversation picker row in Classic and mobile Contacts.

use anima_runtime::sessions::{SessionError, SessionTitleTarget, SessionsRevision};
use anima_store::StoredSession;
use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, TextInput, glyphs};

use crate::{
    State, adaptive,
    theme::{self, Selected, Theme},
};

const EDITOR: &str = "chat-rename-editor";
const TITLE: &str = "chat-rename-title";
const CHANGED: &str = "This conversation changed. Review the list and try again.";

// Imported IDs can be long, have identical ends or differ only in whitespace.
// FNV-1a over the exact bytes gives a compact display hint independent of the
// title, timestamps, other rows and Rust's choice of default hasher.
fn identity(id: &str) -> String {
    let code = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("#{:08x} {:08x}", code >> 32, code as u32)
}

#[derive(Default)]
pub(super) struct Rename {
    // Captured in the same runtime read as the rows, never sampled on click.
    snapshot: Option<SessionsRevision>,
    epoch: u64,
    editor: Option<Editor>,
    error: Option<&'static str>,
    outstanding: usize,
    detached_focus: Option<(String, bool)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Submission {
    Draft,
    Saving,
    Draining,
    Failed,
}

struct Editor {
    target: SessionTitleTarget,
    title: TextEdit,
    visit: u64,
    edit: u64,
    submission: Submission,
    invalid: bool,
}

impl Editor {
    fn saving(&self) -> bool {
        matches!(self.submission, Submission::Saving | Submission::Draining)
    }
}

pub(crate) fn committing(s: &State) -> bool {
    s.chat.rename.outstanding != 0
}

// Outstanding also counts writes from explicitly dismissed visits. Only a
// submission that still owns its editor can keep a window or profile open.
pub(crate) fn submitted(s: &State) -> bool {
    s.chat
        .rename
        .editor
        .as_ref()
        .is_some_and(|e| e.submission != Submission::Draft)
}

pub(crate) fn prepare_shutdown(s: &mut State) {
    let rename = &mut s.chat.rename;
    // Previously presented conflicts do not veto another Quit. A conflict
    // arriving during this drain must be shown once against the refreshed list.
    rename.error = None;
    if let Some(editor) = &mut rename.editor
        && editor.saving()
    {
        editor.submission = Submission::Draining;
    }
}

pub(crate) fn draining(s: &State) -> bool {
    s.chat
        .rename
        .editor
        .as_ref()
        .is_some_and(|e| e.submission == Submission::Draining)
}

pub(crate) fn failed(s: &State) -> bool {
    s.chat
        .rename
        .editor
        .as_ref()
        .is_some_and(|e| e.submission == Submission::Failed)
        || (!s.interactive() && s.chat.rename.error.is_some())
}

pub(crate) fn retire(s: &mut State) {
    let rename = &mut s.chat.rename;
    rename.epoch = rename.epoch.wrapping_add(1);
    rename.editor = None;
    rename.error = None;
    rename.detached_focus = None;
}

pub(crate) fn profile_pending(s: &mut State) {
    // A locally inserted row must wait for its own authoritative snapshot.
    let rename = &mut s.chat.rename;
    rename.snapshot = None;
    rename.epoch = rename.epoch.wrapping_add(1);
}

fn included(s: &State, session: &StoredSession) -> bool {
    let character = session
        .metadata
        .get("characterId")
        .and_then(serde_json::Value::as_str);
    if s.mobile {
        // Contacts assigns unscoped history to the stage speaker.
        let speaker = character
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or(&s.card_id);
        !speaker.is_empty() && speaker == s.chat_card_id
    } else {
        character.is_none_or(|id| id == s.chat_card_id)
    }
}

fn listed<'a>(s: &'a State, id: &str) -> Option<&'a StoredSession> {
    s.chat_sessions()
        .find(|row| row.id == id && included(s, row))
}

pub(crate) fn profile_received(s: &mut State, revision: SessionsRevision) {
    s.chat.rename.snapshot = Some(revision);
    // Do not rebase the editor onto a replacement or an intervening rename.
    if let Some(editor) = &s.chat.rename.editor
        && listed(s, editor.target.id()).is_none()
    {
        retire(s);
        s.chat.rename.error = Some(CHANGED);
    }
}

fn available(s: &State) -> bool {
    s.interactive()
        && !s.selecting_chat()
        && !s.chat.creating
        && if s.mobile {
            !s.window_hidden() && adaptive::contacts_visit(s).is_some()
        } else {
            super::character_flags::in_column(s) && s.committed_chat_host().is_some()
        }
}

fn begin(s: &mut State, tx: &mut Tx, id: &str, epoch: u64) {
    if !available(s) || s.chat.rename.epoch != epoch {
        return;
    }
    let (Some(runtime), Some(row), Some(revision)) = (
        s.runtime_handle(),
        listed(s, id),
        s.chat.rename.snapshot.as_ref(),
    ) else {
        return;
    };
    let Ok(target) = runtime.session_title_target(row, revision) else {
        retire(s);
        s.chat.rename.error = Some(CHANGED);
        return;
    };
    retire(s);
    s.chat.rename.editor = Some(Editor {
        title: TextEdit::new(target.title()),
        target,
        visit: s.chat.rename.epoch,
        edit: 0,
        submission: Submission::Draft,
        invalid: false,
    });
    tx.scroll_into_view(EDITOR);
    tx.focus(TITLE, tx.by_keys());
}

fn open_key(mobile: bool, id: &str) -> String {
    if mobile {
        format!("mobile-session-{id}")
    } else {
        format!("chat-session-{id}")
    }
}

fn focus_open(tx: &mut Tx, key: String, ring: bool) {
    tx.scroll_into_view(key.clone());
    tx.focus(key, ring);
}

fn finish(s: &mut State, tx: &mut Tx, ring: bool) {
    let editor = s.chat.rename.editor.take();
    retire(s);
    if let Some(editor) = editor
        && available(s)
        && listed(s, editor.target.id()).is_some()
        && !s.chat.input.focused
    {
        let key = open_key(s.mobile, editor.target.id());
        // Task receipts arrive on the primary Tx, not the detached focus tree.
        if s.committed_chat_host() == Some(super::images::Host::Detached)
            && tx.window_key() != Some("conversation")
        {
            s.chat.rename.detached_focus = Some((key, ring));
        } else {
            focus_open(tx, key, ring);
        }
    }
}

pub(crate) fn focus_detached(s: &mut State, tx: &mut Tx) -> bool {
    // Poll runs before queued input. Let a new press or key choose its own
    // focus first; harmless pointer movement must not consume the receipt.
    if s.chat.rename.detached_focus.is_some() && tx.input_waiting() {
        tx.wake_at(tx.clock());
        return false;
    }
    if let Some((key, ring)) = s.chat.rename.detached_focus.take()
        && tx.focused().is_none()
        && available(s)
        && s.committed_chat_host() == Some(super::images::Host::Detached)
        && !s.chat.input.focused
    {
        focus_open(tx, key, ring);
        return true;
    }
    false
}

pub(crate) fn detached_editor(s: &State) -> bool {
    s.chat.rename.editor.is_some() && s.committed_chat_host() == Some(super::images::Host::Detached)
}

pub(crate) fn back(s: &mut State, tx: &mut Tx) -> bool {
    if s.chat.rename.editor.as_ref().is_none_or(Editor::saving)
        || !matches!(
            (s.committed_chat_host(), tx.window_key()),
            (Some(super::images::Host::Detached), Some("conversation"))
                | (Some(super::images::Host::Primary), Some("main") | None)
        )
    {
        return false;
    }
    if !tx.key_repeat() {
        let ring = tx.by_keys();
        finish(s, tx, ring);
    }
    true
}

fn editing(s: &mut State, visit: u64) -> Option<&mut Editor> {
    s.chat
        .rename
        .editor
        .as_mut()
        .filter(|e| e.visit == visit && !e.saving())
}

fn save(s: &mut State, tx: &mut Tx, visit: u64) {
    if tx.key_repeat() || !available(s) {
        return;
    }
    let Some(editor) = editing(s, visit) else {
        return;
    };
    if editor.title.is_composing() {
        return;
    }
    let title = editor.title.text.trim();
    if title.is_empty() {
        editor.invalid = true;
        tx.scroll_into_view(EDITOR);
        tx.focus(TITLE, tx.by_keys());
        return;
    }
    let title = title.to_owned();
    let target = editor.target.clone();
    editor.submission = Submission::Saving;
    let ring = tx.by_keys();
    tx.blur();
    s.chat.rename.outstanding += 1;
    s.task_with_tx(
        move |runtime| async move { runtime.rename_session_if_unchanged(target, &title).await },
        move |s, result, tx| {
            // A dismissed Contacts sheet still owns its admitted write, never
            // focus or status in a later visit. SessionsChanged owns reordering.
            s.chat.rename.outstanding -= 1;
            if s.chat
                .rename
                .editor
                .as_ref()
                .is_none_or(|e| e.visit != visit)
            {
                return;
            }
            match result {
                Ok(_) => finish(s, tx, ring),
                Err(SessionError::Changed | SessionError::NotFound) => {
                    retire(s);
                    s.chat.rename.error = Some(CHANGED);
                    s.refresh_session_picker();
                }
                Err(_) => {
                    if let Some(editor) = &mut s.chat.rename.editor {
                        editor.submission = Submission::Failed;
                    }
                }
            }
        },
    );
}

fn error(t: &Theme, message: &str) -> El {
    theme::hint(t, message)
        .key("chat-rename-error")
        .role("alert")
        .color(t.danger)
        .wrap_anywhere()
}

fn display_title(title: &str) -> &str {
    if title.trim().is_empty() {
        "Untitled conversation"
    } else {
        title
    }
}

fn identity_hint(t: &Theme, secondary: String) -> El {
    text(secondary)
        .font(t.kit.ty.small)
        .color(t.muted)
        .w_full()
        .min_w(0.0)
        .wrap_anywhere()
        .a11y_hidden()
}

fn editor(t: &Theme, e: &Editor) -> El {
    let visit = e.visit;
    let edit = e.edit;
    let title = display_title(e.target.title());
    let secondary = identity(e.target.id());
    let mut form = col()
        .key(EDITOR)
        .role("group")
        .label(format!("{title}, {secondary}"))
        .w_full()
        .min_w(0.)
        .gap(6.)
        .child(identity_hint(t, secondary));
    if e.saving() {
        return form.child(
            theme::hint(t, "Saving title…")
                .key("chat-rename-saving")
                .role("status"),
        );
    }
    let mut title = TextInput::new(&e.title)
        .label("Conversation title")
        .width(None)
        .select_all_on_focus(true)
        .on_edit_opt(move |s: &mut State| editing(s, visit).map(|editor| &mut editor.title))
        .on_change(move |s: &mut State, _| {
            if let Some(editor) = editing(s, visit) {
                editor.edit = editor.edit.wrapping_add(1);
                editor.invalid = false;
            }
        })
        .on_submit(move |s: &mut State, tx| save(s, tx, visit))
        .build(&t.kit)
        .key(TITLE)
        .min_h(48.);
    if e.submission == Submission::Failed {
        // The saving/status view unmounted the field. Its own window receives
        // this callback when the rejected editor is actually visible again.
        title = title.on_mount(move |s: &mut State, tx| {
            if available(s) && !s.chat.input.focused && editing(s, visit).is_some() {
                tx.scroll_into_view(EDITOR);
                tx.focus(TITLE, true);
            }
        });
    }
    form = form.child(title);
    if e.invalid {
        form = form.child(error(t, "A title is required."));
    } else if e.submission == Submission::Failed {
        form = form.child(error(t, "Could not rename this conversation. Try again."));
    }
    let save = theme::tx_button(t, "chat-rename-save", "Save", move |s, tx| {
        if editing(s, visit).is_some_and(|editor| editor.edit == edit) {
            save(s, tx, visit);
        }
    })
    .preserve_focus_on_press(true)
    .disabled(e.title.is_composing());
    let cancel = theme::tx_button(t, "chat-rename-cancel", "Cancel", move |s, tx| {
        if editing(s, visit).is_some() {
            back(s, tx);
        }
    });
    // Only a held Save expires while typing; keep the composing field mounted.
    form.child(
        row()
            .w_full()
            .flex_wrap()
            .gap(6.)
            .child(col().key(format!("rename-draft-{edit}")).child(save))
            .child(cancel),
    )
    .on_escape(move |s: &mut State, tx| {
        if editing(s, visit).is_some() {
            back(s, tx);
        }
    })
}

fn picker_row(s: &State, session: &StoredSession) -> El {
    let t = s.conversation_theme();
    let rename = &s.chat.rename;
    if let Some(e) = &rename.editor
        && e.target.id() == session.id
    {
        return col()
            .key(format!("rename-visit-{}", e.visit))
            .w_full()
            .child(editor(t, e));
    }
    let selected = session.id == s.session_id;
    let id = session.id.clone();
    let title = display_title(&session.title);
    let secondary = identity(&id);
    let epoch = rename.epoch;
    let action = IconButton::new(&glyphs::CURSOR_TEXT)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Large)
        .side(48.)
        .label(format!("Rename {title}, {secondary}"))
        .help("Rename conversation")
        .press_on_return(true)
        .disabled(rename.snapshot.is_none() || !available(s))
        .on_press(move |s: &mut State, tx: &mut Tx| begin(s, tx, &id, epoch))
        .build(&t.kit)
        .key(format!("chat-rename-open-{}", session.id));
    let id = session.id.clone();
    let open = col()
        .key(open_key(s.mobile, &id))
        .role("button")
        .label(format!("{title}, {secondary}"))
        .selected(selected)
        .focusable(true)
        .press_on_return()
        .focus_ring(2.0, 0.0, t.accent)
        .grow(1.)
        .shrink()
        .min_w(0.0)
        .min_h(48.0)
        .px(12.0)
        .py(6.0)
        .radius(8.0)
        .fill(t.subtle)
        .border(if selected { 2.0 } else { 0.0 }, t.accent)
        .hover_fill(t.text.alpha(0.05))
        .press_fill(t.text.alpha(0.08))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if s.mobile {
                adaptive::back(s);
                tx.focus("composer", false);
            }
            s.open_session(id.clone());
        })
        .child(
            text(title)
                .font(t.kit.ty.ui_medium)
                .color(t.text)
                .w_full()
                .min_w(0.0)
                .truncate()
                .a11y_hidden(),
        )
        .child(identity_hint(t, secondary));
    row()
        .key(format!("picker-row-{}", session.id))
        .w_full()
        .min_w(0.)
        .gap(4.)
        .center_y()
        .child(open)
        .child(col().key(format!("rename-snapshot-{epoch}")).child(action))
}

pub(crate) fn append(s: &State, mut column: El, show_empty: bool) -> El {
    let t = s.conversation_theme();
    if let Some(message) = s.chat.rename.error
        && (s.chat.rename.snapshot.is_some() || s.screen_profile_failed())
    {
        column = column.child(
            error(t, message)
                .on_mount(|_: &mut State, tx| tx.scroll_into_view("chat-rename-error")),
        );
    }
    let mut empty = show_empty;
    for session in s.chat_sessions().filter(|row| included(s, row)) {
        empty = false;
        column = column.child(picker_row(s, session));
    }
    if empty {
        column = column.child(theme::hint(t, "No conversations yet."));
    }
    column
}
