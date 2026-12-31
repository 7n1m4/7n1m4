// SPDX-License-Identifier: MIT
//! Saved-message search is a separate visit, not a filter on the loaded prefix.

use anima_runtime::sessions::{PageSize, SessionError, SessionSearch, SessionSearchCancellation};
use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::TextInput;

use super::{SessionEditor, edit_session, scope};
use crate::{Screen, State, chat::new_chat_character, theme};

#[cfg(all(test, feature = "ui-test"))]
#[test]
fn reissued_message_search_rejects_the_previous_visits_saved_snippet() {
    use super::tests::{activate, library};

    let (_root, db, mut ui) = library(
        r#"
        insert into cards(id,name,document,created_at,updated_at)
        values ('alpha','Alpha','{"name":"Alpha"}',1,1);
        insert or replace into settings(key,value,updated_at)
        values ('settings/cards','{"activeCardId":"alpha"}',1);
        insert into sessions(id,title,created_at,updated_at,metadata)
        values ('one','Same title',1,2,'{"characterId":"alpha"}');
        insert into messages(id,session_id,role,content,created_at)
        values ('first','one','user','needle retired',1);
    "#,
    );
    // Hold two genuine completions at the UI boundary. Same recipient, text,
    // session and hit identity; only the visit distinguishes the receipts.
    let hold = |ui: &mut rune::Runtime<State>| {
        activate(ui, "session-search-messages");
        let mut pending = None;
        ui.update(|s, _| {
            s.library.messages.query.replace_text("needle");
            assert!(can_submit(s));
            pending = begin(s);
        });
        let request = pending.unwrap();
        let epoch = request.epoch;
        let handle = ui.state.runtime_handle().unwrap();
        let result = ui.state.executor.block_on(request.read(handle)).unwrap();
        (epoch, result)
    };
    let (old_epoch, old) = hold(&mut ui);
    assert!(old.hits[0].after.contains("retired"));
    activate(&mut ui, "session-search-messages");
    db.execute(
        "update messages set content='needle replacement' where id='first'",
        [],
    )
    .unwrap();
    let (epoch, replacement) = hold(&mut ui);
    ui.update(move |s, _| finish(s, old_epoch, Ok(old)));
    ui.frame(0.);
    let pending = ui.accessibility_json().to_string();
    assert!(pending.contains("session-message-loading"));
    assert!(!pending.contains("needle retired"));
    ui.update(move |s, _| finish(s, epoch, Ok(replacement)));
    ui.frame(0.);
    let ready = ui.accessibility_json().to_string();
    assert!(ready.contains("session-message-result-one"));
    assert!(ready.contains("needle replacement"));
}
const QUERY: &str = "session-message-query";

#[derive(Default)]
pub(crate) struct Messages {
    pub(super) active: bool,
    pub(super) speaker: Option<String>,
    query: TextEdit,
    epoch: u64,
    pending_profile: bool,
    // A selected message result can outlive the search mode and its query.
    detail_revision: u64,
    phase: Phase,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Refreshing,
    Searching(SessionSearchCancellation),
    Ready(SessionSearch),
    Failed(&'static str),
}

impl Messages {
    // Keep the epoch across visits: the same query can find the same ID again.
    fn retire(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        if let Phase::Searching(cancel) = std::mem::take(&mut self.phase) {
            cancel.cancel();
        }
    }

    pub(crate) fn close(&mut self) {
        self.retire();
        self.active = false;
        self.speaker = None;
        self.query = TextEdit::default();
    }

    pub(crate) fn submitted(&self) -> bool {
        matches!(
            self.phase,
            Phase::Refreshing | Phase::Searching(_) | Phase::Ready(_)
        )
    }

    pub(super) fn invalidate(&mut self) {
        if self.submitted() {
            self.retire();
            self.phase = Phase::Refreshing;
        }
    }

    pub(crate) fn profile_pending(&mut self) {
        self.detail_revision = self.detail_revision.wrapping_add(1);
        self.pending_profile = true;
        self.invalidate();
    }

    pub(super) fn detail_action(&self, group: &str, control: El) -> El {
        col()
            .key(format!(
                "message-detail-{group}-{}-{}",
                self.detail_revision, self.pending_profile
            ))
            .w_full()
            .child(control)
    }

    pub(crate) fn profile_failed(&mut self) {
        self.pending_profile = false;
        self.retire();
    }
}

// The shell's session snapshot includes rows beyond the current keyset page.
// Neither a matching title nor an unassigned conversation inheriting the stage
// grants permission to search that conversation.
fn assigned<'a>(s: &'a State, id: &str, speaker: &str) -> Option<&'a anima_store::StoredSession> {
    s.chat_sessions()
        .find(|row| row.id == id && scope(row, "characterId").trim() == speaker)
}

pub(super) fn can_open(s: &State, editor: &SessionEditor) -> bool {
    let Some(owner) = editor.search_owner.as_deref() else {
        return true;
    };
    !s.library.messages.pending_profile
        && !s.screen_profile_pending()
        && new_chat_character(s) == Some(owner)
        && editor.saved.as_ref().is_some_and(|row| {
            scope(row, "characterId").trim() == owner && assigned(s, &row.id, owner).is_some()
        })
}

// A chooser can hide and restore its window. Only a data invalidation, not
// that visibility refresh, withdraws consent. Once accepted, the picker has
// released pending_picker and the independent transfer drain owns the write.
pub(crate) fn retire_unanswered(s: &mut State) {
    let library = &mut s.library;
    if s.screen != Screen::Sessions
        || library.writing_session
        || !library
            .session
            .as_ref()
            .is_some_and(|editor| editor.search_owner.is_some())
    {
        return;
    }
    if matches!(library.deleting, Some(super::Delete::Session { .. }))
        || library.pending_picker == Some(library.request)
    {
        library.deleting = None;
        library.retire_action();
        library.status =
            Some("Conversations changed. Review the conversation and try again.".into());
    }
}

pub(crate) fn profile_received(s: &mut State) {
    s.library.messages.pending_profile = false;
    // Search can select a session outside the loaded prefix. Only the full
    // snapshot can reconcile it, independently of page reads still in flight.
    if !s.library.writing_session
        && let Some(editor) = &s.library.session
        && let Some(owner) = editor.search_owner.as_deref()
        && let Some(saved) = &editor.saved
    {
        let current = assigned(s, &saved.id, owner);
        let lost = current.is_none() || new_chat_character(s) != Some(owner);
        let replacement = current
            .filter(|row| {
                saved.title != row.title
                    || saved.metadata != row.metadata
                    || saved.updated_at != row.updated_at
                    || saved.created_at != row.created_at
            })
            .cloned();
        let close = lost && !editor.dirty();
        if lost || replacement.is_some() {
            retire_unanswered(s);
        }
        if close {
            s.library.session = None;
        } else if let Some(row) = replacement {
            s.library.session.as_mut().unwrap().reconcile(row, None);
        }
    }
    if s.screen != Screen::Sessions || !s.library.messages.active {
        return;
    }
    if new_chat_character(s) != s.library.messages.speaker.as_deref() {
        let speaker = new_chat_character(s).map(str::to_owned);
        let search = &mut s.library.messages;
        search.retire();
        search.speaker = speaker;
        search.query = TextEdit::default();
    } else {
        resume(s);
    }
}

fn current(s: &State, epoch: u64) -> bool {
    let search = &s.library.messages;
    s.interactive()
        && s.screen == Screen::Sessions
        && search.active
        && search.epoch == epoch
        && !search.pending_profile
        && !s.screen_profile_pending()
        && !s.library.writing_session
        && search.speaker.is_some()
        && search.speaker.as_deref() == new_chat_character(s)
}

fn dirty(s: &State) -> bool {
    s.library.session.as_ref().is_some_and(SessionEditor::dirty)
}

pub(super) fn can_select(s: &State, epoch: u64) -> bool {
    current(s, epoch)
        && matches!(s.library.messages.phase, Phase::Ready(_))
        && !s.library.messages.query.is_composing()
        && !s.library.busy
        && s.library.deleting.is_none()
        && !dirty(s)
}

struct Request {
    epoch: u64,
    speaker: String,
    query: String,
    cancel: SessionSearchCancellation,
}

impl Request {
    async fn read(
        self,
        handle: anima_runtime::RuntimeHandle,
    ) -> Result<SessionSearch, SessionError> {
        handle
            .search_session_messages(&self.speaker, &self.query, PageSize::default(), self.cancel)
            .await
    }
}

fn begin(s: &mut State) -> Option<Request> {
    let search = &mut s.library.messages;
    let speaker = search.speaker.clone()?;
    search.retire();
    let cancel = SessionSearchCancellation::default();
    search.phase = Phase::Searching(cancel.clone());
    Some(Request {
        epoch: search.epoch,
        speaker,
        query: search.query.text.clone(),
        cancel,
    })
}

fn finish(s: &mut State, epoch: u64, result: Result<SessionSearch, SessionError>) {
    if !current(s, epoch) || !matches!(s.library.messages.phase, Phase::Searching(_)) {
        return;
    }
    s.library.messages.phase = match result {
        Ok(result) => Phase::Ready(result),
        Err(SessionError::InvalidQuery) => {
            Phase::Failed("Search for up to 256 characters at a time.")
        }
        Err(SessionError::Cancelled) => Phase::Idle,
        Err(_) => Phase::Failed("Could not search saved messages. Try again."),
    };
}

fn start(s: &mut State) {
    let Some(request) = begin(s) else { return };
    let epoch = request.epoch;
    s.task(
        move |handle| request.read(handle),
        move |s, result| finish(s, epoch, result),
    );
}

pub(super) fn resume(s: &mut State) {
    let search = &s.library.messages;
    if matches!(search.phase, Phase::Refreshing) && current(s, search.epoch) {
        start(s);
    }
}

fn can_submit(s: &State) -> bool {
    let search = &s.library.messages;
    current(s, search.epoch)
        && !matches!(search.phase, Phase::Refreshing | Phase::Searching(_))
        && !search.query.is_composing()
        && search
            .query
            .text
            .chars()
            .any(|ch| !ch.is_whitespace() && ch != '\u{feff}')
}

fn submit(s: &mut State, tx: &mut Tx) {
    if can_submit(s) {
        tx.blur();
        start(s);
    }
}

pub(super) fn toggle(s: &State) -> El {
    let active = s.library.messages.active;
    let epoch = s.library.messages.epoch;
    col().key(format!("message-mode-{epoch}")).child(
        theme::tx_button(
            &s.theme,
            "session-search-messages",
            if active { "Titles" } else { "Messages" },
            move |s, tx| {
                if s.screen != Screen::Sessions
                    || s.library.messages.epoch != epoch
                    || !s.interactive()
                {
                    return;
                }
                s.library.messages.close();
                if active {
                    tx.focus("library-search", tx.by_keys());
                } else {
                    s.library.messages.active = true;
                    s.library.messages.speaker = new_chat_character(s).map(str::to_owned);
                    tx.focus(QUERY, tx.by_keys());
                }
            },
        )
        .label("Search saved messages")
        .checked(active)
        .disabled(s.library.busy),
    )
}

fn controls(s: &State) -> El {
    let t = &s.theme;
    let search = &s.library.messages;
    let epoch = search.epoch;
    let input = TextInput::new(&search.query)
        .label("Search saved messages")
        .width(None)
        .on_edit(|s: &mut State| &mut s.library.messages.query)
        .on_change(|s: &mut State, _| s.library.messages.retire())
        .on_submit(submit)
        .build(&t.kit)
        .key(QUERY)
        .min_h(48.);
    // Only actions change identity on edit. Never remount a composing field.
    col().w_full().gap(8.).child(input).child(
        row()
            .w_full()
            .gap(4.)
            .key(format!("message-actions-{epoch}"))
            .child(
                theme::tx_button(t, "session-message-search", "Search", move |s, tx| {
                    if s.library.messages.epoch == epoch {
                        submit(s, tx);
                    }
                })
                .preserve_focus_on_press(true)
                .disabled(!can_submit(s)),
            )
            .child(
                theme::tx_button(t, "session-message-clear", "Clear", move |s, tx| {
                    let search = &mut s.library.messages;
                    if search.epoch == epoch && search.active {
                        search.retire();
                        search.query.replace_text("");
                        tx.focus(QUERY, tx.by_keys());
                    }
                })
                .preserve_focus_on_press(true),
            )
            .child(toggle(s)),
    )
}

pub(super) fn results(s: &State) -> El {
    let search = &s.library.messages;
    let t = &s.theme;
    let status = |key: &str, message: &str| {
        theme::hint(t, message)
            .key(key)
            .role("status")
            .w_full()
            .min_w(0.)
            .wrap_anywhere()
    };
    let mut body = col()
        .key("session-message-results")
        .role("region")
        .label("Saved messages")
        .w_full()
        .min_w(0.)
        .gap(12.)
        .child(controls(s));
    if s.screen_profile_failed() {
        return body.child(status(
            "session-message-unavailable",
            "Could not load conversations. Refresh your profile to try again.",
        ));
    }
    if search.pending_profile || s.screen_profile_pending() {
        return body.child(status(
            "session-message-loading",
            "Refreshing conversations…",
        ));
    }
    let Some(speaker) = new_chat_character(s).filter(|&id| Some(id) == search.speaker.as_deref())
    else {
        return body.child(status(
            "session-message-unavailable",
            "Choose a character before searching saved messages.",
        ));
    };
    body = body.child(status(
        "session-message-scope",
        &format!(
            "Conversations assigned to {} ({speaker}). Unassigned conversations are excluded.",
            s.chat_name
        ),
    ));
    if dirty(s) {
        body = body.child(status(
            "session-message-unsaved",
            "Save your changes or close the editor before opening a result.",
        ));
    }
    match &search.phase {
        Phase::Idle => body,
        Phase::Refreshing | Phase::Searching(_) => body.child(status(
            "session-message-loading",
            "Searching saved messages…",
        )),
        Phase::Failed(message) => {
            body.child(status("session-message-unavailable", message).role("alert"))
        }
        Phase::Ready(result) => {
            let epoch = search.epoch;
            let enabled = can_select(s, epoch);
            let mut list = col()
                .key(format!("message-hits-{epoch}-{enabled}"))
                .w_full()
                .min_w(0.)
                .gap(12.)
                .role("listbox")
                .label("Matching conversations");
            let mut truncated = result.truncated;
            for hit in &result.hits {
                let Some(session) = assigned(s, &hit.session_id, speaker) else {
                    truncated = true;
                    continue;
                };
                let id = &hit.session_id;
                let target = id.clone();
                let prefix = if hit.from_user { "You: " } else { "" };
                let snippet = format!("{prefix}{}{}{}", hit.before, hit.matched, hit.after);
                let start = prefix.len() + hit.before.len();
                let range = start..start + hit.matched.len();
                let selected = s
                    .library
                    .session
                    .as_ref()
                    .and_then(|editor| editor.saved.as_ref())
                    .is_some_and(|saved| saved.id == *id);
                list = list.child(
                    col()
                        .key(format!("session-message-result-{id}"))
                        .role("option")
                        .label(session.title.as_str())
                        .description(format!("{id} · {snippet}"))
                        .checked(selected)
                        .focusable(true)
                        .press_on_return()
                        .on_press(move |s: &mut State| edit_session(s, target.clone(), Some(epoch)))
                        .disabled(!enabled)
                        .focus_ring(2., 2., t.accent)
                        .w_full()
                        .min_w(0.)
                        .min_h(48.)
                        .padding(12.)
                        .gap(4.)
                        .radius(8.)
                        .fill(t.subtle)
                        .hover(t.text.alpha(0.05))
                        .press(t.text.alpha(0.08))
                        .child(
                            text(session.title.as_str())
                                .font(t.kit.ty.ui_medium)
                                .color(t.text)
                                .w_full()
                                .min_w(0.)
                                .wrap_anywhere()
                                .a11y_hidden(),
                        )
                        .child(
                            theme::hint(t, id)
                                .w_full()
                                .min_w(0.)
                                .wrap_anywhere()
                                .a11y_hidden(),
                        )
                        .child(
                            text(snippet)
                                .color(t.text)
                                .w_full()
                                .min_w(0.)
                                .wrap_anywhere()
                                .text_highlight(t.kit.find_highlight(range, false))
                                .a11y_hidden(),
                        ),
                );
            }
            if truncated {
                body = body.child(status(
                    "session-message-truncated",
                    "Search incomplete. Some conversations or messages were not included.",
                ));
            } else if result.hits.is_empty() {
                return body.child(status(
                    "session-message-empty",
                    "No matching saved messages.",
                ));
            }
            body.child(list)
        }
    }
}
