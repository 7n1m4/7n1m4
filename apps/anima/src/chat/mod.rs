// SPDX-License-Identifier: MIT

mod surfaces;

use crate::{Screen, State, stage, theme};
use anima_core::settings::{ChatSendMode, ChatSuggestMode, SpeechSettings};
use anima_runtime::{
    chat::{TurnError, TurnOutcome, TurnSnapshot},
    composer::{EnterAction, EnterPolicy, Recall, Suggestion},
    display,
    sessions::{ForkPoint, HistoryCursor, PageSize},
    settings::{ChatWindowMode, ChatWindowPlacement},
};
use anima_store::StoredMessage;
use anima_types::{AttachmentDescriptor, ChatSendRequest};
use rune::{
    Cx, El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::{Deref, DerefMut},
    sync::Arc,
    time::Instant,
};

#[derive(Default)]
pub(crate) struct SavedDraft {
    pub(crate) input: TextEdit,
    observed: String,
    version: u64,
    files: Vec<AttachmentDescriptor>,
    previews: Vec<(AttachmentDescriptor, rune::Pixels)>,
    recall: Recall,
    reading: usize,
    restored: bool,
    submitting: Option<u64>,
    cancel_requested: bool,
    error: Option<&'static str>,
}

impl SavedDraft {
    fn observe(&mut self) -> bool {
        if self.observed == self.input.text {
            return false;
        }
        self.observed.clone_from(&self.input.text);
        self.version = self.version.wrapping_add(1);
        true
    }

    fn accept(&mut self, sent: &Submission) {
        self.submitting = None;
        self.cancel_requested = false;
        if sent.trigger_only {
            return;
        }
        self.recall.push(&sent.text);
        self.files
            .retain(|file| !sent.files.iter().any(|sent| sent == file));
        self.previews.retain(|(file, _)| self.files.contains(file));
        if self.version == sent.version && self.input.text == sent.text {
            self.input.replace_text("");
            self.observed.clear();
            self.version = self.version.wrapping_add(1);
        }
    }

    fn add_files(&mut self, files: Vec<AttachmentDescriptor>) -> Result<(), &'static str> {
        let mut all = self.files.clone();
        all.extend(files);
        anima_types::validate_chat_attachments(&all)?;
        self.files = all;
        self.version = self.version.wrapping_add(1);
        Ok(())
    }
}

struct Submission {
    serial: u64,
    session: String,
    version: u64,
    text: String,
    files: Vec<AttachmentDescriptor>,
    trigger_only: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shortcuts {
    Loading,
    Saving,
    Unavailable,
    Ready(ChatSendMode, ChatSuggestMode),
}

impl Shortcuts {
    fn suggest_description(self) -> &'static str {
        match self {
            Self::Ready(_, ChatSuggestMode::Enter) => {
                "Press Enter with a draft to get suggestions."
            }
            Self::Ready(_, ChatSuggestMode::CtrlEnter) => {
                "Press Ctrl+Enter or Command+Enter with a draft to get suggestions."
            }
            Self::Ready(send, ChatSuggestMode::DoubleEnter) if send != ChatSendMode::Enter => {
                "Press Enter twice with a draft to get suggestions."
            }
            _ => "Get suggestions without sending a message.",
        }
    }
}

pub(crate) struct Chat {
    draft: SavedDraft,
    drafts: HashMap<String, SavedDraft>,
    session: String,
    history_revision: u64,
    generation: u64,
    request: u64,
    refresh_busy: bool,
    refresh_again: bool,
    loading: bool,
    paging: bool,
    creating: bool,
    created: Option<&'static str>,
    history: Vec<StoredMessage>,
    before: Option<HistoryCursor>,
    turn: Option<TurnSnapshot>,
    caption_invalidated: bool,
    caption_epoch: u64,
    stopping: bool,
    error: Option<&'static str>,
    shortcuts: Shortcuts,
    settings_epoch: u64,
    speech: SpeechSettings,
    muted_busy: bool,
    enter: EnterPolicy,
    clock: Instant,
    follows: bool,
    details: bool,
    style_menu: bool,
    reply: Option<(String, String)>,
    suggestion_generation: u64,
    suggesting: bool,
    suggestion_guidance: Option<String>,
    suggestion_error: bool,
    suggestions: Vec<Suggestion>,
    save_queue: VecDeque<(String, String)>,
    flush_requested: bool,
    saving: bool,
    saving_item: Option<(String, String)>,
    failed_saves: HashMap<String, String>,
    pickers: HashSet<String>,
}

impl Default for Chat {
    fn default() -> Self {
        Self {
            draft: SavedDraft::default(),
            drafts: HashMap::new(),
            session: String::new(),
            history_revision: 0,
            generation: 0,
            request: 0,
            refresh_busy: false,
            refresh_again: false,
            loading: false,
            paging: false,
            creating: false,
            created: None,
            history: Vec::new(),
            before: None,
            turn: None,
            caption_invalidated: false,
            caption_epoch: 0,
            stopping: false,
            error: None,
            shortcuts: Shortcuts::Loading,
            settings_epoch: 0,
            speech: SpeechSettings::default(),
            muted_busy: false,
            enter: EnterPolicy::default(),
            clock: Instant::now(),
            follows: true,
            details: false,
            style_menu: false,
            reply: None,
            suggestion_generation: 0,
            suggesting: false,
            suggestion_guidance: None,
            suggestion_error: false,
            suggestions: Vec::new(),
            save_queue: VecDeque::new(),
            flush_requested: false,
            saving: false,
            saving_item: None,
            failed_saves: HashMap::new(),
            pickers: HashSet::new(),
        }
    }
}

impl Deref for Chat {
    type Target = SavedDraft;
    fn deref(&self) -> &Self::Target {
        &self.draft
    }
}
impl DerefMut for Chat {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.draft
    }
}

impl Chat {
    /// The stage borrows the live assistant, even after history folded it into
    /// a durable row. A lagged or superseded read cannot restore a stale prefix.
    pub(crate) fn caption_turn(&self) -> Option<&TurnSnapshot> {
        self.turn
            .as_ref()
            .filter(|turn| !self.caption_invalidated && turn.session_id == self.session)
    }

    pub(crate) fn accepts_effects(&self) -> bool {
        // Stop can precede reservation. Until the receipt supplies an ID to
        // retire, even the first cue from an otherwise current turn is stale.
        !self.cancel_requested && !self.stopping
    }

    pub(crate) fn automatic_speech(&self) -> Option<bool> {
        (!self.refresh_busy
            && !self.refresh_again
            && self.submitting.is_none()
            && self.accepts_effects())
        .then_some(self.speech.enabled)
    }

    fn busy(&self) -> bool {
        self.submitting.is_some()
            || self
                .turn
                .as_ref()
                .is_some_and(|turn| turn.outcome.is_none())
    }

    // A replacement may keep the same session id and have no rows in common.
    // Retire all reads and selections, not the locally edited draft or its send.
    fn reset_history(&mut self, revision: u64) {
        self.history_revision = revision;
        self.generation = self.generation.wrapping_add(1);
        self.refresh_busy = false;
        self.refresh_again = false;
        self.history.clear();
        self.before = None;
        self.turn = None;
        self.caption_invalidated = false;
        self.stopping = false;
        self.paging = false;
        self.creating = false;
        self.created = None;
        self.loading = true;
        if self.failed_saves.is_empty() {
            self.error = None;
        }
        self.reply = None;
        self.follows = true;
        self.enter.reset();
        self.clear_suggestions();
    }

    fn apply_turn(&mut self, turn: Option<TurnSnapshot>) -> bool {
        let Some(turn) = turn else {
            return false;
        };
        if turn.session_id != self.session {
            return false;
        }
        if self.turn.as_ref().is_some_and(|old| {
            old.message_id == turn.message_id
                && (old.character_id != turn.character_id
                    || old.outcome.is_some()
                    || old.revision >= turn.revision)
        }) {
            return false;
        }
        self.stopping = false;
        self.turn = Some(turn);
        true
    }

    fn merge_latest(&mut self, latest: Vec<StoredMessage>) {
        let mut rows = latest.into_iter();
        let Some(first) = rows.next() else {
            return;
        };
        let overlap = self.history.iter().position(|row| row.id == first.id);
        if let Some(index) = overlap {
            self.history.truncate(index);
        }
        let mut seen: HashSet<String> = self.history.iter().map(|row| row.id.clone()).collect();
        for row in std::iter::once(first).chain(rows) {
            if seen.insert(row.id.clone()) {
                self.history.push(row);
            }
        }
    }

    fn prepend(&mut self, older: Vec<StoredMessage>) {
        let mut seen = HashSet::new();
        let mut messages = Vec::with_capacity(older.len() + self.history.len());
        for row in older.into_iter().chain(self.history.drain(..)) {
            if seen.insert(row.id.clone()) {
                messages.push(row);
            }
        }
        self.history = messages;
    }

    fn suggestions_visible(&self) -> bool {
        self.suggesting || self.suggestion_error || !self.suggestions.is_empty()
    }

    fn clear_suggestions(&mut self) {
        self.suggestion_generation = self.suggestion_generation.wrapping_add(1);
        self.suggesting = false;
        self.suggestions.clear();
        self.suggestion_error = false;
        self.suggestion_guidance = None;
    }

    fn queue_save(&mut self, session: String, text: String) {
        self.save_queue.retain(|(id, _)| id != &session);
        self.save_queue.push_back((session, text));
    }

    fn draft_for(&mut self, session: &str) -> &mut SavedDraft {
        if self.session == session {
            &mut self.draft
        } else {
            self.drafts.entry(session.to_owned()).or_default()
        }
    }
}

pub(crate) fn persist(s: &State) -> Option<(String, String)> {
    (s.chat.restored || s.chat.version > 0 || !s.chat.input.text.is_empty())
        .then(|| (s.chat.session.clone(), s.chat.input.text.clone()))
}

fn pending_admission(s: &State) -> bool {
    s.chat.submitting.is_some()
        || s.chat
            .drafts
            .values()
            .any(|draft| draft.submitting.is_some())
}

pub(crate) fn pending_saves(s: &State) -> bool {
    // Admission decides whether to clear a sent draft. Drain its acknowledgement
    // even on a save error, but never wait for the provider to finish replying.
    pending_admission(s)
        || s.chat.saving
        || (s.chat.failed_saves.is_empty()
            && (s.chat.flush_requested
                || !s.chat.save_queue.is_empty()
                || s.chat.input.text != s.chat.observed))
}

pub(crate) fn flush_on_hide(s: &mut State) {
    // A separate visibility task could write its pre-admission snapshot after
    // a successful send had already cleared the draft in this queue.
    s.chat.flush_requested = true;
    if s.chat.failed_saves.is_empty() {
        poll(s);
    } else {
        retry_saves(s);
    }
}

pub(crate) fn recover_after_close(s: &mut State) {
    // The shell drops callbacks from the closing epoch. A new read must be
    // allowed to start even when its predecessor never cleared its busy flag.
    let revision = s.chat.history_revision;
    s.chat.reset_history(revision);
    s.chat.muted_busy = false;
    for draft in std::iter::once(&mut s.chat.draft).chain(s.chat.drafts.values_mut()) {
        if draft.reading != 0 {
            draft.reading = 0;
            draft.error = Some("Image loading was interrupted. Please choose the images again.");
        }
    }
}

pub(crate) fn unsaved(s: &State) -> Vec<(String, String)> {
    let mut pending = std::collections::BTreeMap::new();
    for (id, text) in &s.chat.failed_saves {
        pending.insert(id.clone(), text.clone());
    }
    if let Some((id, text)) = &s.chat.saving_item {
        pending.insert(id.clone(), text.clone());
    }
    for (id, text) in &s.chat.save_queue {
        pending.insert(id.clone(), text.clone());
    }
    for (id, draft) in &s.chat.drafts {
        if pending.contains_key(id) {
            pending.insert(id.clone(), draft.input.text.clone());
        }
    }
    if let Some((id, text)) = persist(s)
        && (pending.contains_key(&id) || s.chat.input.text != s.chat.observed)
    {
        pending.insert(id, text);
    }
    pending.into_iter().collect()
}

fn retry_saves(s: &mut State) {
    let pending = unsaved(s);
    s.chat.failed_saves.clear();
    for (id, text) in pending {
        s.chat.queue_save(id, text);
    }
    s.chat.error = None;
    poll(s);
    refresh(s);
}

/// Final transcription changes only the editable draft; sending remains explicit.
pub(crate) fn dictated(s: &mut State, value: String) {
    if value.trim().is_empty() {
        return;
    }
    let needs_space = s.chat.input.focus > 0
        && !s.chat.input.text[..s.chat.input.focus].ends_with(char::is_whitespace)
        && !value.starts_with(char::is_whitespace);
    if needs_space {
        s.chat.input.insert(" ");
    }
    s.chat.input.insert(&value);
    poll(s);
}

pub(crate) fn pending_files(s: &State) -> bool {
    !s.chat.pickers.is_empty()
        || s.chat.reading > 0
        || s.chat.drafts.values().any(|draft| draft.reading > 0)
}

pub(crate) fn switch_session(s: &mut State, id: String) {
    if s.chat.session == id {
        s.session_id = id;
        refresh(s);
        return;
    }
    s.voice.cancel_dictation();
    let edited = s.chat.draft.observe();
    let outgoing = s.chat.session.clone();
    let value = s.chat.input.text.clone();
    if s.chat.restored || edited || !value.is_empty() {
        s.chat.queue_save(outgoing.clone(), value);
    }
    let draft = std::mem::take(&mut s.chat.draft);
    s.chat.drafts.insert(outgoing, draft);
    s.chat.draft = s.chat.drafts.remove(&id).unwrap_or_default();
    s.chat.session = id.clone();
    s.session_id = id;
    let revision = history_revision(s).unwrap_or_default();
    s.chat.reset_history(revision);
    poll(s);
    refresh(s);
}

pub(crate) fn poll(s: &mut State) -> bool {
    let edited = s.chat.draft.observe();
    if edited {
        let id = s.chat.session.clone();
        let value = s.chat.input.text.clone();
        s.chat.queue_save(id, value);
        s.chat.draft.error = None;
    }
    if s.ready() && !s.chat.saving && s.chat.failed_saves.is_empty() {
        if let Some((id, text)) = s.chat.save_queue.pop_front() {
            s.chat.saving = true;
            s.chat.saving_item = Some((id.clone(), text.clone()));
            s.task(
                move |runtime| async move { runtime.set_draft(&id, text).await },
                |s, result| {
                    s.chat.saving = false;
                    if let Some((id, text)) = s.chat.saving_item.take()
                        && result.is_err()
                    {
                        s.chat.failed_saves.insert(id, text);
                        s.chat.error = Some(
                            "Your draft could not be saved. Keep this window open and try again.",
                        );
                        if s.chat.flush_requested {
                            s.notice = Some("Could not save your draft. Please retry.".into());
                        }
                    }
                    poll(s);
                },
            );
            return true;
        }
        if s.chat.flush_requested && !pending_admission(s) {
            s.chat.flush_requested = false;
            s.chat.saving = true;
            s.task(
                |runtime| async move { runtime.flush_drafts().await },
                |s, result| {
                    s.chat.saving = false;
                    if result.is_err() {
                        s.notice = Some("Could not save your draft. Please retry.".into());
                    }
                    poll(s);
                },
            );
            return true;
        }
    }
    edited
}

fn history_revision(s: &State) -> Option<u64> {
    s.runtime_handle()?.history_revision(&s.chat.session).ok()
}

pub(crate) fn invalidate_caption(s: &mut State) {
    s.chat.caption_epoch = s.chat.caption_epoch.wrapping_add(1);
    s.chat.caption_invalidated = true;
    stage::captions::refresh(s);
}

fn commit_turn(s: &mut State, turn: TurnSnapshot, current_read: bool) {
    // The chat still needs the busy state from a delayed send receipt. Only a
    // post-invalidation read may reveal its prefix again, even at equal revision.
    let repaired =
        current_read && s.chat.caption_invalidated && s.chat.turn.as_ref() == Some(&turn);
    if s.chat.apply_turn(Some(turn)) || repaired {
        if current_read {
            s.chat.caption_invalidated = false;
        }
        stage::captions::refresh(s);
    }
}

fn accept_turn(s: &mut State, turn: TurnSnapshot, current_read: bool) {
    // The admission response and a transcript read can cross. Revisions only
    // order updates within a message, never two different message IDs.
    if s.runtime_handle()
        .is_some_and(|h| h.is_current_turn(&turn.session_id, &turn.message_id, &turn.character_id))
    {
        commit_turn(s, turn, current_read);
    }
}

// An in-flight transcript read can still supply history, but must never re-arm
// the pre-save shortcuts. Nor may one half of a double Enter survive the change.
pub(crate) fn invalidate_settings(s: &mut State) {
    s.chat.settings_epoch = s.chat.settings_epoch.wrapping_add(1);
    s.chat.enter.reset();
    if s.chat.shortcuts != Shortcuts::Saving {
        s.chat.shortcuts = Shortcuts::Loading;
    }
}

// Back can expose the composer before the settings writer returns. Both success
// and failure require a fresh read: another writer could have won in between.
pub(crate) fn saving_settings(s: &mut State, saving: bool) {
    invalidate_settings(s);
    if saving {
        s.chat.shortcuts = Shortcuts::Saving;
    } else {
        s.chat.shortcuts = Shortcuts::Loading;
        refresh(s);
    }
}

pub(crate) fn refresh(s: &mut State) {
    if !s.ready() {
        return;
    }
    if s.chat.session != s.session_id {
        switch_session(s, s.session_id.clone());
        return;
    }
    let Some(revision) = history_revision(s) else {
        return;
    };
    if revision != s.chat.history_revision {
        s.chat.reset_history(revision);
        s.cancel_pending_speech();
        stage::captions::refresh(s);
    }
    if s.chat.refresh_busy {
        s.chat.refresh_again = true;
        return;
    }
    s.chat.refresh_busy = true;
    let caption_epoch = s.chat.caption_epoch;
    let settings_epoch = s.chat.settings_epoch;
    let saving_settings = s.chat.shortcuts == Shortcuts::Saving;
    let generation = s.chat.generation;
    let request = s.chat.request;
    let id = s.chat.session.clone();
    let version = s.chat.version;
    // Restore from the runtime only into a pristine composer: a session that
    // was switched back to already carries its in-memory draft, and a late
    // read of the persisted value must never replace what the user has typed.
    let restore = !s.chat.restored && s.chat.version == 0 && s.chat.input.text.is_empty();
    s.task(
        move |runtime| async move {
            // Read the terminal snapshot before history so its durable row can
            // replace a prefix. A failed draft/settings read must not conceal
            // cancellation or leave the old caption mounted.
            let turn = if id.is_empty() {
                Ok(None)
            } else {
                runtime.turn(&id).await
            };
            let shortcuts = if saving_settings {
                Shortcuts::Saving
            } else {
                match runtime.chat_preferences().await {
                    Ok(settings) => Shortcuts::Ready(settings.send_mode, settings.suggest_mode),
                    Err(_) => Shortcuts::Unavailable,
                }
            };
            let data = async {
                let speech = runtime.settings::<SpeechSettings>().await.map_err(|_| ())?;
                let draft = if restore {
                    Some(runtime.draft(&id).await.map_err(|_| ())?)
                } else {
                    None
                };
                let history = if id.is_empty() {
                    None
                } else {
                    Some(
                        runtime
                            .history_page(&id, PageSize::default(), None)
                            .await
                            .map_err(|_| ())?,
                    )
                };
                Ok::<_, ()>((speech, draft, history))
            }
            .await;
            (turn, shortcuts, data)
        },
        move |s, (turn, shortcuts, result)| {
            if s.chat.generation != generation {
                return;
            }
            s.chat.refresh_busy = false;
            if s.chat.request != request || history_revision(s) != Some(revision) {
                s.chat.refresh_again = false;
                refresh(s);
                return;
            }
            s.chat.loading = false;
            if settings_epoch == s.chat.settings_epoch && s.chat.shortcuts != shortcuts {
                s.chat.shortcuts = shortcuts;
                s.chat.enter.reset();
            }
            let current_read = caption_epoch == s.chat.caption_epoch;
            match turn {
                Ok(Some(turn)) => accept_turn(s, turn, current_read),
                Ok(None) => {}
                Err(_) => {
                    invalidate_caption(s);
                    s.cancel_pending_speech();
                    s.chat.error = Some(
                        "The latest reply could not be loaded. Try reopening the conversation.",
                    );
                }
            }
            match result {
                Ok((speech, draft, page)) => {
                    s.chat.speech = speech;
                    if let Some(draft) = draft {
                        // A delayed restore never replaces text or selection edited meanwhile.
                        if s.chat.version == version && s.chat.input.text == s.chat.observed {
                            s.chat.input.replace_text(draft);
                            s.chat.draft.observed = s.chat.input.text.clone();
                        }
                        s.chat.restored = true;
                    }
                    if let Some(page) = page {
                        if s.chat.history.is_empty() {
                            s.chat.before = page.next;
                        }
                        s.chat.merge_latest(page.messages);
                    }
                    s.admit_completed_speech();
                }
                Err(()) => {
                    if !s.chat.refresh_again {
                        s.cancel_pending_speech();
                    }
                    s.chat.error =
                        Some("Conversation could not be loaded. Your unsent message is still here.")
                }
            }
            if s.chat.refresh_again {
                s.chat.refresh_again = false;
                refresh(s);
            }
        },
    );
}

fn older(s: &mut State) {
    if !s.ready() || s.chat.paging {
        return;
    }
    let Some(before) = s.chat.before.clone() else {
        return;
    };
    let id = s.chat.session.clone();
    let generation = s.chat.generation;
    s.chat.paging = true;
    s.task(
        move |runtime| async move {
            runtime
                .history_page(&id, PageSize::default(), Some(before))
                .await
        },
        move |s, result| {
            if s.chat.generation != generation {
                return;
            }
            s.chat.paging = false;
            if history_revision(s) != Some(s.chat.history_revision) {
                refresh(s);
                return;
            }
            match result {
                Ok(page) => {
                    s.chat.before = page.next;
                    s.chat.prepend(page.messages);
                }
                Err(_) => {
                    s.chat.error = Some("Earlier messages could not be loaded. Please try again.")
                }
            }
        },
    );
}

fn create_conversation(s: &mut State, fork: Option<ForkPoint>) {
    if !s.interactive() || s.selecting_chat() || s.chat.creating || s.chat.loading {
        return;
    }
    let branching = fork.is_some();
    let source = if branching {
        if s.chat.session.is_empty() || s.chat.busy() {
            return;
        }
        s.chat.session.clone()
    } else {
        if s.chat_card_id.is_empty() {
            s.navigate(Screen::Cards);
            return;
        }
        s.chat_card_id.clone()
    };
    let generation = s.chat.generation;
    let request = s.chat.request;
    let screen = s.screen;
    s.chat.creating = true;
    s.chat.created = None;
    s.task(
        move |runtime| async move {
            match fork {
                Some(point) => runtime.fork_session(&source, point).await,
                None => {
                    runtime
                        .create_session_with_metadata(
                            "New conversation",
                            serde_json::json!({"characterId": source}),
                        )
                        .await
                }
            }
        },
        move |s, result| {
            if s.chat.generation != generation {
                return;
            }
            s.chat.creating = false;
            if !s.interactive()
                || s.selecting_chat()
                || s.screen != screen
                || s.chat.request != request
            {
                return;
            }
            match result {
                Ok(session) => {
                    s.open_created_session(session);
                    s.chat.created = Some(if branching {
                        "Fork opened. The original conversation is unchanged."
                    } else {
                        "New conversation opened."
                    });
                }
                Err(_) => {
                    s.chat.draft.error = Some(if branching {
                        "Could not fork this conversation. The original is unchanged."
                    } else {
                        "Could not create a conversation. Please try again."
                    })
                }
            }
        },
    );
}

fn recipient_ready(s: &State) -> bool {
    s.interactive()
        && !s.selecting_chat()
        && !s.chat.creating
        && !s.chat.loading
        && !s.chat_card_id.is_empty()
        && s.session_id == s.chat.session
}

fn send(s: &mut State, trigger_only: bool) {
    if !recipient_ready(s) || s.chat.busy() || s.chat.reading != 0 {
        return;
    }
    let revision = s.chat.history_revision;
    let retry_of = if trigger_only {
        let Some(turn) = s.chat.turn.as_ref().filter(|turn| {
            matches!(
                turn.outcome,
                Some(TurnOutcome::MissingProvider | TurnOutcome::Failed)
            )
        }) else {
            return;
        };
        Some(turn.message_id.clone())
    } else {
        None
    };
    poll(s);
    let request = ChatSendRequest {
        session_id: s.chat.session.clone(),
        content: if trigger_only {
            String::new()
        } else {
            s.chat.input.text.clone()
        },
        gen_ui: true,
        persona: None,
        attachments: if trigger_only {
            Vec::new()
        } else {
            s.chat.files.clone()
        },
        tools_enabled: false,
        trigger_only,
        scene_hint: None,
    };
    if request.validate().is_err() {
        s.chat.draft.error = Some("Write a message or add a supported image before sending.");
        return;
    }
    if !trigger_only {
        s.voice.cancel_dictation();
    }
    s.chat.created = None;
    s.chat.request = s.chat.request.wrapping_add(1);
    let sent = Submission {
        serial: s.chat.request,
        session: s.chat.session.clone(),
        version: s.chat.version,
        text: request.content.clone(),
        files: request.attachments.clone(),
        trigger_only,
    };
    s.chat.draft.submitting = Some(sent.serial);
    s.chat.draft.cancel_requested = false;
    s.chat.error = None;
    s.chat.draft.error = None;
    s.chat.clear_suggestions();
    s.chat.enter.reset();
    let character = s.chat_card_id.clone();
    let speech_generation = s.speech_generation();
    s.task(
        move |runtime| async move {
            let mut request = request;
            let mut target_session = request.session_id.clone();
            let result = async {
                if request.session_id.is_empty() {
                    request.session_id = runtime
                        .create_session_with_metadata(
                            "New conversation",
                            serde_json::json!({"characterId":character}),
                        )
                        .await
                        .map_err(|_| false)?
                        .id;
                    target_session.clone_from(&request.session_id);
                }
                let reply = runtime
                    .send_for_character(request, &character, revision, retry_of.as_deref())
                    .await
                    .map_err(|error| matches!(error, TurnError::Stale))?;
                let turn = runtime.turn(&reply.session_id).await.ok().flatten();
                Ok::<_, bool>((reply, turn))
            }
            .await;
            (sent, target_session, result)
        },
        move |s, (sent, target_session, result)| {
            let owns = s.chat.session == sent.session && s.chat.submitting == Some(sent.serial);
            match result {
                Ok((reply, turn)) => {
                    let cancel = s.chat.draft_for(&sent.session).cancel_requested;
                    let stop_session = reply.session_id.clone();
                    let stop_message = reply.message_id.clone();
                    if owns {
                        s.chat.submitting = None;
                        let first = s.chat.session.is_empty();
                        if first {
                            s.chat.session.clone_from(&reply.session_id);
                            s.session_id.clone_from(&reply.session_id);
                            stage::stickers::scope_changed(s);
                        }
                        s.chat.draft.accept(&sent);
                        if !sent.trigger_only {
                            if sent.session.is_empty() {
                                s.chat.queue_save(sent.session, String::new());
                            }
                            let value = s.chat.input.text.clone();
                            s.chat.queue_save(reply.session_id, value);
                        }
                        if history_revision(s) == Some(revision) {
                            if let Some(turn) = turn {
                                accept_turn(s, turn, false);
                            }
                            if first && !cancel {
                                // The original boundary could not retire this ID:
                                // the composer did not know its session yet.
                                if speech_generation == s.speech_generation() {
                                    s.first_reply(&reply.message_id);
                                } else if s.runtime_handle().is_some_and(|h| h.is_current_turn(
                                    &stop_session, &stop_message, &s.chat_card_id,
                                )) {
                                    s.cancel_pending_speech();
                                }
                            }
                            s.chat.reply = None;
                        }
                        refresh(s);
                    } else if let Some(draft) = s.chat.drafts.get_mut(&sent.session) {
                        draft.accept(&sent);
                        if !sent.trigger_only {
                            let value = draft.input.text.clone();
                            s.chat.queue_save(reply.session_id, value);
                            if sent.session.is_empty() {
                                s.chat.queue_save(sent.session, String::new());
                            }
                        }
                    }
                    if cancel {
                        if owns {
                            s.chat.stopping = false;
                            if s.runtime_handle().is_some_and(|h| h.is_current_turn(&stop_session, &stop_message, &s.chat_card_id)) {
                                s.cancel_pending_speech();
                            }
                        }
                        s.task(
                            move |runtime| async move {
                                runtime.stop(&stop_session, &stop_message).await
                            },
                            |s, _| refresh(s),
                        );
                    }
                    s.refresh();
                    poll(s);
                }
                Err(stale) => {
                    let message = if stale {
                        s.refresh();
                        refresh(s);
                        "The conversation changed. Review it before sending again. Your draft is still here."
                    } else {
                        "Your message was not sent. The draft and images are ready to retry."
                    };
                    if owns {
                        s.chat.submitting = None;
                        s.chat.draft.cancel_requested = false;
                        s.chat.stopping = false;
                        if !target_session.is_empty() && s.chat.session.is_empty() {
                            s.chat.session.clone_from(&target_session);
                            s.session_id.clone_from(&target_session);
                            stage::stickers::scope_changed(s);
                            s.chat.queue_save(sent.session, String::new());
                            let value = s.chat.input.text.clone();
                            s.chat.queue_save(target_session, value);
                            poll(s);
                        }
                        s.chat.draft.error = Some(message);
                    } else if let Some(draft) = s.chat.drafts.get_mut(&sent.session) {
                        draft.submitting = None;
                        draft.cancel_requested = false;
                        draft.error = Some(message);
                    }
                    poll(s);
                }
            }
        },
    );
}

fn stop(s: &mut State) {
    if !s.ready() || s.chat.stopping {
        return;
    }
    s.chat.enter.reset();
    if s.chat.submitting.is_some() {
        s.cancel_pending_speech();
        s.chat.draft.cancel_requested = true;
        s.chat.stopping = true;
        return;
    }
    let Some(turn) = s.chat.turn.as_ref().filter(|turn| turn.outcome.is_none()) else {
        return;
    };
    let session = turn.session_id.clone();
    let message = turn.message_id.clone();
    let generation = s.chat.generation;
    s.cancel_pending_speech();
    s.chat.stopping = true;
    s.task(
        move |runtime| async move { runtime.stop(&session, &message).await },
        move |s, result| {
            if s.chat.generation != generation {
                return;
            }
            s.chat.stopping = false;
            if result.is_err() {
                s.chat.error = Some("The reply could not be stopped. Please try again.");
            }
            refresh(s);
        },
    );
}

fn suggest(s: &mut State, retry: bool) {
    if !recipient_ready(s) || s.chat.busy() || s.chat.suggesting {
        return;
    }
    poll(s);
    let guidance = if retry {
        s.chat.suggestion_guidance.clone().unwrap_or_default()
    } else {
        s.chat.input.text.clone()
    };
    let version = s.chat.version;
    let session = s.chat.session.clone();
    let character = s.chat_name.clone();
    let generation = s.chat.generation;
    s.chat.suggestion_generation = s.chat.suggestion_generation.wrapping_add(1);
    let operation = s.chat.suggestion_generation;
    s.chat.suggesting = true;
    s.chat.suggestions.clear();
    s.chat.suggestion_error = false;
    s.chat.suggestion_guidance = Some(guidance.clone());
    s.chat.enter.reset();
    s.task(
        move |runtime| async move {
            runtime
                .suggest_replies(&session, &character, &guidance)
                .await
        },
        move |s, result| {
            if s.chat.generation != generation || s.chat.suggestion_generation != operation {
                return;
            }
            s.chat.suggesting = false;
            if !recipient_ready(s) || history_revision(s) != Some(s.chat.history_revision) {
                s.chat.clear_suggestions();
                refresh(s);
                return;
            }
            match result {
                Ok(choices) if !choices.is_empty() => {
                    s.chat.suggestions = choices;
                    // Retry reuses the previous guidance, not the draft at retry time.
                    if s.chat.version == version
                        && s.chat
                            .suggestion_guidance
                            .as_deref()
                            .is_some_and(|guidance| {
                                !guidance.trim().is_empty() && s.chat.input.text == guidance
                            })
                    {
                        s.chat.input.replace_text("");
                        poll(s);
                    }
                }
                _ => s.chat.suggestion_error = true,
            }
        },
    );
}

fn composer_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !s.chat.input.focused {
        return false;
    }
    match event.key {
        Key::Up | Key::Down
            if !event.mods.shift
                && !event.mods.ctrl
                && !event.mods.cmd
                && !s.chat.input.is_composing() =>
        {
            let previous = matches!(event.key, Key::Up);
            // Keep ordinary caret navigation inside multiline drafts.
            let at_edge = if previous {
                !s.chat.input.text[..s.chat.input.focus].contains('\n')
            } else {
                !s.chat.input.text[s.chat.input.focus..].contains('\n')
            };
            if !at_edge || s.chat.input.anchor != s.chat.input.focus {
                return false;
            }
            let current = s.chat.input.text.clone();
            let recalled = if previous {
                s.chat.draft.recall.previous(&current)
            } else {
                s.chat.draft.recall.next_entry()
            };
            if let Some(value) = recalled {
                s.chat.input.replace_text(value);
                let end = s.chat.input.text.len();
                s.chat.input.anchor = end;
                s.chat.input.focus = end;
                poll(s);
                return true;
            }
            false
        }
        Key::Enter => {
            let mods = event.mods;
            let primary = mods.ctrl || mods.cmd || mods.logo;
            if !recipient_ready(s)
                || (!mods.shift && (mods.alt && primary || mods.ctrl && mods.logo))
            {
                return true;
            }
            let ime = s.chat.input.is_composing();
            let repeat = tx.key_repeat();
            let action = match s.chat.shortcuts {
                Shortcuts::Ready(send_mode, suggest_mode) => {
                    let send_mode = match send_mode {
                        ChatSendMode::Enter => "enter",
                        ChatSendMode::CtrlEnter => "ctrl-enter",
                        ChatSendMode::DoubleEnter => "double-enter",
                    };
                    let suggest_mode = match suggest_mode {
                        ChatSuggestMode::Enter => "enter",
                        ChatSuggestMode::CtrlEnter => "ctrl-enter",
                        ChatSuggestMode::DoubleEnter => "double-enter",
                        ChatSuggestMode::Disabled => "disabled",
                    };
                    let now = s.chat.clock.elapsed().as_millis().min(u64::MAX as u128) as u64;
                    s.chat.enter.press(
                        send_mode,
                        suggest_mode,
                        primary,
                        mods.shift || mods.alt,
                        ime,
                        repeat,
                        now,
                    )
                }
                _ if (mods.shift || mods.alt) && !ime && !repeat => EnterAction::Newline,
                _ => EnterAction::Ignore,
            };
            match action {
                EnterAction::Ignore => true,
                EnterAction::Newline | EnterAction::Wait => {
                    s.chat.input.insert("\n");
                    poll(s);
                    true
                }
                EnterAction::Send => {
                    if s.chat.busy() {
                        stop(s);
                    } else {
                        send(s, false);
                    }
                    true
                }
                EnterAction::Suggest => {
                    if !s.chat.input.text.trim().is_empty() {
                        suggest(s, false);
                    }
                    true
                }
            }
        }
        _ => false,
    }
}

fn image_preview(file: &AttachmentDescriptor) -> Option<rune::Pixels> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(file.data.as_ref()))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(96, 96).into_rgba8();
    Some(rune::Pixels::from_rgba(
        image.width(),
        image.height(),
        image.into_raw(),
    ))
}

fn pick_images(s: &mut State, tx: &mut Tx) {
    if !recipient_ready(s) || s.chat.busy() || s.chat.reading > 0 || !s.chat.pickers.is_empty() {
        return;
    }
    let session = s.chat.session.clone();
    s.chat.pickers.insert(session.clone());
    let options = rune::FileDialogOptions {
        title: "Add images".into(),
        ..Default::default()
    }
    .filter("Images", &["png", "jpg", "jpeg", "webp", "gif"]);
    tx.pick_files(options, move |s: &mut State, result, tx| {
        s.chat.pickers.remove(&session);
        tx.focus("composer", true);
        let handles = match result {
            Ok(Some(handles)) if !handles.is_empty() => handles,
            Ok(_) => return,
            Err(_) => { s.chat.draft_for(&session).error = Some("The image picker is unavailable. Your draft has not changed."); return; }
        };
        if handles.len() > anima_types::CHAT_ATTACHMENT_MAX_COUNT {
            s.chat.draft_for(&session).error = Some("Choose up to four images, with no more than 384 KiB in total."); return;
        }
        let draft = s.chat.draft_for(&session);
        draft.reading += 1;
        let origin = session.clone();
        s.task(move |_| async move {
            let mut files = Vec::with_capacity(handles.len());
            for handle in handles {
                let name = handle.name().to_owned();
                let mime = handle.mime().map(str::to_ascii_lowercase).or_else(|| match handle.extension().map(str::to_ascii_lowercase).as_deref() {
                    Some("png") => Some("image/png".into()), Some("jpg" | "jpeg") => Some("image/jpeg".into()), Some("gif") => Some("image/gif".into()), Some("webp") => Some("image/webp".into()), _ => None,
                }).ok_or(())?;
                let data = handle.read_range(0, anima_types::CHAT_ATTACHMENT_MAX_BYTES + 1).await.map_err(|_| ())?;
                let file = AttachmentDescriptor { mime_type: mime, data: Arc::from(data), file_name: Some(name), url: None };
                file.validate().map_err(|_| ())?;
                files.push(file);
            }
            anima_types::validate_chat_attachments(&files).map_err(|_| ())?;
            tokio::task::spawn_blocking(move || {
                let previews = files.iter().filter_map(|file| image_preview(file).map(|pixels| (file.clone(), pixels))).collect::<Vec<_>>();
                (files, previews)
            }).await.map_err(|_| ())
        }, move |s, result| {
            let draft = s.chat.draft_for(&origin);
            draft.reading = draft.reading.saturating_sub(1);
            let result = result.and_then(|(files, previews)| {
                draft.add_files(files).map_err(|_| ())?;
                draft.previews.extend(previews);
                Ok(())
            });
            draft.error = result.err().map(|_| "Images could not be added. Use PNG, JPEG, WebP or GIF up to 128 KiB each and 384 KiB total.");
        });
    });
}

fn mute(s: &mut State) {
    if !s.ready() || s.chat.muted_busy {
        return;
    }
    let enabled = !s.chat.speech.enabled;
    if !enabled {
        s.cancel_pending_speech();
    }
    s.chat.muted_busy = true;
    s.task(
        move |runtime| async move {
            runtime
                .update::<SpeechSettings>(move |settings| settings.enabled = enabled)
                .await
        },
        |s, result| {
            s.chat.muted_busy = false;
            match result {
                Ok(speech) => s.chat.speech = speech,
                Err(_) => {
                    s.chat.error = Some("Voice preference could not be saved. Please try again.")
                }
            }
        },
    );
}

fn error(t: &theme::Theme, key: &str, message: &str) -> El {
    row()
        .key(key)
        .role("alert")
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .radius(12.0)
        .fill(t.surface)
        .border(1.0, t.danger)
        .child(text("!").color(t.danger))
        .child(text(message).color(t.text).wrap().shrink())
}

// Only the preview may contain synthetic Markdown repairs or truncation.
fn message_source<'a>(s: &'a State, id: &str) -> Option<std::borrow::Cow<'a, str>> {
    if let Some(turn) = s.chat.turn.as_ref().filter(|turn| turn.message_id == id) {
        return Some(display::strip_markers(&turn.text));
    }
    let message = s.chat.history.iter().find(|message| message.id == id)?;
    Some(if message.role == "assistant" {
        display::strip_markers(&message.content)
    } else {
        std::borrow::Cow::Borrowed(&message.content)
    })
}

fn reply_to(s: &mut State, id: &str) {
    if let Some(source) = message_source(s, id).map(|source| source.into_owned()) {
        // Unlike lines(), preserve CRLF and a final empty line in the quoted source.
        let mut quoted = String::with_capacity(source.len() + 4);
        for line in source.split('\n') {
            quoted.push_str("> ");
            quoted.push_str(line);
            quoted.push('\n');
        }
        quoted.push('\n');
        s.chat.input.insert(&quoted);
        s.chat.reply = Some((id.to_owned(), source));
        poll(s);
    }
}

const TRANSCRIPT_DIALECT: rune_kit::markdown::Dialect = rune_kit::markdown::Dialect::new()
    .hard_breaks(true)
    .html_as_text(true)
    .autolink(false);

// Selection copies the words as drawn, not HTML or repaired Markdown. Only the
// bubble's explicit Copy source and Reply actions read the original message.
fn transcript_markdown(visible: String) -> rune_kit::Markdown {
    rune_kit::Markdown::new(visible)
        .dialect(TRANSCRIPT_DIALECT)
        .selectable(true)
        .copy_html(false)
        .link_targets(|_| false)
        .link_menu(false)
        .missing_image(rune_kit::MissingImage::AltText)
        .tasks_read_only()
        .wrap_anywhere(true)
        .wrap_code(true)
}

fn message_content(s: &State, id: &str, raw: &str, assistant: bool, completed: bool) -> El {
    let t = &s.theme;
    if assistant
        && completed
        && let Some(surface) = surfaces::render(t, raw)
    {
        return surface;
    }
    let visible = if assistant {
        display::message_text(raw)
    } else {
        display::balance_chat_code_fences(raw).into_owned()
    };
    if visible.is_empty() {
        return text("…").color(t.muted);
    }
    // Only a still-arriving reply may hide a tentative delimiter. Failed,
    // cancelled and unsealed history must show all their remaining text.
    let streaming = assistant
        && !completed
        && s.chat
            .turn
            .as_ref()
            .is_some_and(|turn| turn.message_id == id && turn.outcome.is_none());
    transcript_markdown(visible)
        .streaming(streaming)
        .streaming_motion(false)
        .build(&t.kit)
        .w_full()
        .min_w(0.0)
}

fn bubble(
    s: &State,
    id: &str,
    role: &str,
    raw: &str,
    created_at: Option<i64>,
    completed: bool,
    metadata: Option<&serde_json::Value>,
) -> El {
    let t = &s.theme;
    let user = role == "user";
    let name = if user {
        "You"
    } else if role == "assistant" {
        s.chat_name.as_str()
    } else {
        role
    };
    let mut content = col()
        .key(format!("message-{id}"))
        .role("article")
        .label(if user {
            "Your message"
        } else {
            "Companion message"
        })
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .padding(16.0)
        .radius(20.0)
        .fill(if user { t.subtle } else { t.surface })
        .child(
            text(name)
                .font(t.kit.ty.small)
                .color(t.muted)
                .wrap_anywhere(),
        );
    if !raw.is_empty() {
        content = content.child(
            message_content(s, id, raw, role == "assistant", completed).key("message-content"),
        );
    }
    if let Some(files) = metadata
        .and_then(|value| value.get("attachments"))
        .and_then(serde_json::Value::as_array)
    {
        for (index, file) in files.iter().enumerate() {
            let name = file
                .get("fileName")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("Image");
            content = content.child(
                text(name)
                    .key(format!("message-{id}-image-{index}"))
                    .label("Attached image")
                    .color(t.muted)
                    .wrap(),
            );
        }
    }
    if s.chat.details
        && let Some(created_at) = created_at
    {
        let seconds = created_at.div_euclid(1000).rem_euclid(86_400);
        content = content.child(
            text(format!(
                "{:02}:{:02} UTC",
                seconds / 3600,
                (seconds / 60) % 60
            ))
            .color(t.muted)
            .font(t.kit.ty.small),
        );
    }
    let reply = id.to_owned();
    let drag = reply.clone();
    let copy = reply.clone();
    let fork = reply.clone();
    let actions = row()
        .gap(8.0)
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .child(
            theme::button(t, &format!("reply-{id}"), "Reply", move |s| {
                reply_to(s, &reply)
            })
            .preserve_focus_on_press(true),
        )
        .child(
            theme::tx_button(
                t,
                &format!("chat-copy-{id}"),
                "Copy source",
                move |s: &mut State, tx: &mut Tx| {
                    if let Some(source) = message_source(s, &copy) {
                        tx.copy(source.into_owned());
                    }
                },
            )
            .preserve_focus_on_press(true),
        )
        .child(
            theme::button(t, &format!("chat-fork-{id}"), "Fork here", move |s| {
                create_conversation(s, Some(ForkPoint::ThroughMessage(fork.clone())));
            })
            .disabled(
                s.selecting_chat()
                    || s.chat.busy()
                    || s.chat.creating
                    || s.chat.loading
                    || created_at.is_none(),
            )
            .preserve_focus_on_press(true),
        );
    content = content
        .child(actions)
        .touch_drag_axis(true)
        .claims_drag_axis(true)
        .on_drag(move |s: &mut State, event: &mut rune::Drag, tx: &mut Tx| {
            crate::adaptive::swipe_contacts(s, event, tx);
            if event.phase == rune::Phase::Up
                && !event.cancelled()
                && event.dx <= -56.0
                && -event.dx > event.dy.abs()
            {
                reply_to(s, &drag);
                tx.focus("composer", true);
            }
        });
    content
}

fn row_count(s: &State) -> usize {
    s.chat.history.len()
        + usize::from(s.chat.turn.as_ref().is_some_and(|turn| {
            !turn.text.is_empty() && !s.chat.history.iter().any(|row| row.id == turn.message_id)
        }))
}

fn completed(message: &StoredMessage, turn: Option<&TurnSnapshot>) -> bool {
    if message.role != "assistant" {
        return false;
    }
    match turn {
        Some(turn) => turn.outcome == Some(TurnOutcome::Complete),
        None => {
            message
                .metadata
                .get("turnOutcome")
                .and_then(serde_json::Value::as_str)
                == Some("complete")
        }
    }
}

fn history_row(s: &State, index: usize) -> El {
    if let Some(message) = s.chat.history.get(index) {
        let live = s
            .chat
            .turn
            .as_ref()
            .filter(|turn| turn.message_id == message.id);
        let raw = live.map_or(message.content.as_str(), |turn| turn.text.as_str());
        bubble(
            s,
            &message.id,
            &message.role,
            raw,
            Some(message.created_at),
            completed(message, live),
            Some(&message.metadata),
        )
    } else if let Some(turn) = s.chat.turn.as_ref() {
        bubble(
            s,
            &turn.message_id,
            "assistant",
            &turn.text,
            None,
            turn.outcome == Some(TurnOutcome::Complete),
            None,
        )
    } else {
        el()
    }
}

fn history(s: &State) -> El {
    let t = &s.theme;
    let list = col()
        .key("chat-history-rows")
        .w_full()
        .gap(12.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            row_count(s),
            120.0,
            |s: &State, index| {
                if let Some(message) = s.chat.history.get(index) {
                    format!("message-{}", message.id).into()
                } else {
                    format!(
                        "message-{}",
                        s.chat
                            .turn
                            .as_ref()
                            .map(|turn| turn.message_id.as_str())
                            .unwrap_or_default()
                    )
                    .into()
                }
            },
            history_row,
        );
    let mut panel = col()
        .key(format!("chat-history-{}", s.chat.session))
        .role("log")
        .label("Conversation history")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(16.0)
        .gap(12.0)
        .scroll(ScrollSpec {
            stick_bottom: s.chat.follows,
        })
        .on_scroll_tail_gap_if(48.0, |s: &mut State, away| {
            let changed = s.chat.follows == away;
            s.chat.follows = !away;
            changed
        });
    if s.chat.before.is_some() {
        panel = panel.child(
            theme::button(
                t,
                "chat-older",
                if s.chat.paging {
                    "Loading earlier messages…"
                } else {
                    "Earlier messages"
                },
                older,
            )
            .disabled(s.chat.paging),
        );
    }
    if s.chat.loading {
        panel = panel.child(
            theme::hint(t, "Opening your conversation…")
                .key("chat-loading")
                .role("status"),
        );
    } else if row_count(s) == 0 {
        panel = panel.child(
            col()
                .key("chat-empty")
                .gap(8.0)
                .child(theme::title(
                    t,
                    if s.chat_name.is_empty() {
                        "A little space to talk"
                    } else {
                        &s.chat_name
                    },
                ))
                .child(theme::hint(
                    t,
                    "Say what's on your mind. Your conversation stays in this profile.",
                )),
        );
    }
    panel.child(list)
}

fn suggestion_panel(s: &State) -> El {
    let t = &s.theme;
    let mut panel = col()
        .key("chat-suggestions")
        .w_full()
        .gap(8.0)
        .padding(12.0)
        .radius(16.0)
        .fill(t.surface)
        .border(1.0, t.border);
    if s.chat.suggesting {
        panel = panel.child(theme::hint(t, "Finding a few ways to reply…").role("status"));
    }
    if s.chat.suggestion_error {
        panel = panel
            .child(error(
                t,
                "chat-suggestion-error",
                "Suggestions could not be prepared. Your message has not changed.",
            ))
            .child(theme::button(
                t,
                "chat-suggestion-retry",
                "Try suggestions again",
                |s| suggest(s, true),
            ));
    }
    for (index, choice) in s.chat.suggestions.iter().enumerate() {
        let value = choice.message.clone();
        panel = panel.child(
            theme::button(
                t,
                &format!("chat-suggestion-{index}"),
                &choice.title,
                move |s| {
                    s.chat.input.replace_text(value.clone());
                    poll(s);
                },
            )
            .preserve_focus_on_press(true)
            .on_key(|_: &mut State, event: &KeyEvent, tx: &mut Tx| {
                if event.key == Key::Escape {
                    tx.focus("composer", true);
                    true
                } else {
                    false
                }
            }),
        );
    }
    panel.child(
        theme::button(t, "chat-suggestion-dismiss", "Dismiss suggestions", |s| {
            s.chat.clear_suggestions()
        })
        .preserve_focus_on_press(true),
    )
}

fn composer(s: &State) -> El {
    let t = &s.theme;
    if s.chat_card_id.is_empty() {
        return col()
            .key("chat-choose-character")
            .padding(16.0)
            .gap(12.0)
            .fill(t.surface)
            .child(theme::hint(
                t,
                "Choose a character to begin a conversation.",
            ))
            .child(theme::primary(
                t,
                "chat-manage-characters",
                "Choose or create a character",
                |s| s.navigate(Screen::Cards),
            ));
    }
    let mut panel = col()
        .key("chat-composer")
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .padding(12.0)
        .radius(20.0)
        .fill(t.surface)
        .border(1.0, t.border);
    if let Some((_, preview)) = &s.chat.reply {
        panel = panel.child(
            col()
                .key("chat-reply-preview")
                .gap(6.0)
                .child(
                    text(format!("Replying to: {preview}"))
                        .color(t.muted)
                        .wrap()
                        .max_h(72.0),
                )
                .child(
                    theme::button(t, "chat-reply-dismiss", "Cancel reply", |s| {
                        s.chat.reply = None
                    })
                    .preserve_focus_on_press(true),
                ),
        );
    }
    if let Some(message) = s.chat.draft.error {
        panel = panel.child(error(t, "chat-draft-error", message));
    }
    if s.chat.shortcuts == Shortcuts::Unavailable {
        panel = panel.child(
            theme::hint(
                t,
                "Chat shortcuts are unavailable. Use the buttons instead.",
            )
            .key("chat-shortcuts-unavailable")
            .role("status"),
        );
    }
    if s.chat.reading > 0 {
        panel = panel.child(
            theme::hint(t, "Reading images…")
                .key("chat-image-loading")
                .role("status"),
        );
    }
    if !s.chat.files.is_empty() {
        let mut files = row().key("chat-attachments").gap(8.0).w_full().scroll_x();
        for (index, file) in s.chat.files.iter().enumerate() {
            let name = file.file_name.as_deref().unwrap_or("Image");
            let mut preview = col()
                .key(format!("chat-image-{index}"))
                .gap(4.0)
                .padding(8.0)
                .radius(12.0)
                .fill(t.subtle);
            if let Some((_, pixels)) = s.chat.previews.iter().find(|(image, _)| image == file) {
                preview =
                    preview.child(el().size(72.0, 72.0).pixels(pixels).label(name).role("img"));
            }
            files = files.child(
                preview
                    .child(text(name).color(t.text).truncate().max_w(130.0))
                    .child(
                        theme::button(
                            t,
                            &format!("chat-image-remove-{index}"),
                            "Remove image",
                            move |s| {
                                if index < s.chat.files.len() {
                                    let removed = s.chat.draft.files.remove(index);
                                    s.chat.draft.previews.retain(|(file, _)| file != &removed);
                                    s.chat.draft.version = s.chat.version.wrapping_add(1);
                                }
                            },
                        )
                        .disabled(s.chat.busy())
                        .preserve_focus_on_press(true),
                    ),
            );
        }
        panel = panel.child(files);
    }
    let lines = (s
        .chat
        .input
        .text
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1)
    .clamp(1, 10) as f32;
    let editor = text_input(&s.chat.input, t.kit.ty.body)
        .key("composer")
        .label("Message")
        .placeholder("Write a message…", t.muted)
        .color(t.text)
        .w_full()
        .h((lines * 23.0 + 20.0).min(250.0))
        .min_h(48.0)
        .max_h(250.0)
        .px(10.0)
        .py(10.0)
        .radius(12.0)
        .fill(t.bg)
        .border(1.0, t.border)
        .focus_border(t.accent)
        .on_edit(|s: &mut State| &mut s.chat.input)
        .on_key_preview(composer_key)
        .disabled(!recipient_ready(s));
    let mut controls = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .gap(8.0)
        .center_y()
        .justify_end()
        .child(
            theme::tx_button(t, "chat-add-image", "Add images", pick_images)
                .disabled(!recipient_ready(s) || s.chat.busy() || s.chat.reading > 0)
                .preserve_focus_on_press(true),
        )
        .child(
            theme::button(
                t,
                "chat-suggest",
                if s.chat.suggestions_visible() {
                    "Dismiss"
                } else {
                    "Suggest"
                },
                |s| {
                    if s.chat.suggestions_visible() {
                        s.chat.clear_suggestions();
                    } else {
                        suggest(s, false);
                    }
                },
            )
            .description(if s.chat.suggestions_visible() {
                "Close suggestions without changing the draft."
            } else {
                s.chat.shortcuts.suggest_description()
            })
            .disabled(!recipient_ready(s) || s.chat.busy())
            .preserve_focus_on_press(true),
        )
        .child(
            theme::button(t, "chat-mic", "Dictate", crate::voice::listen)
                .disabled(!recipient_ready(s)),
        );
    if s.chat.busy() {
        controls = controls.child(
            theme::primary(
                t,
                "stop",
                if s.chat.stopping {
                    "Stopping…"
                } else {
                    "Stop"
                },
                stop,
            )
            .disabled(
                s.chat.stopping
                    || (s.chat.submitting.is_none()
                        && s.chat
                            .turn
                            .as_ref()
                            .is_none_or(|turn| turn.outcome.is_some())),
            )
            .preserve_focus_on_press(true),
        );
    } else {
        controls = controls.child(
            theme::primary(t, "send", "Send", |s| send(s, false))
                .disabled(
                    !recipient_ready(s)
                        || s.chat.reading > 0
                        || (s.chat.input.text.trim().is_empty() && s.chat.files.is_empty()),
                )
                .preserve_focus_on_press(true),
        );
    }
    panel.child(editor).child(controls)
}

/// Shared mobile/desktop conversation: the outer mobile surface owns safe insets.
pub(crate) fn body(s: &State, _cx: &mut Cx<State>) -> El {
    let t = &s.theme;
    let mut body = col()
        .key("chat-body")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(8.0);
    if !s.mobile {
        body = body.fill(t.bg);
    }
    if !s.chat.session.is_empty() && !s.chat.history.is_empty() {
        body = body.child(
            theme::button(t, "chat-fork", "Fork conversation", |s| {
                create_conversation(s, Some(ForkPoint::All))
            })
            .disabled(s.selecting_chat() || s.chat.busy() || s.chat.creating || s.chat.loading)
            .preserve_focus_on_press(true),
        );
    }
    if let Some(status) = s.chat.created {
        body = body.child(theme::hint(t, status).key("chat-created").role("status"));
    }
    body = body.child(history(s));
    if let Some(message) = s.chat.error {
        body = body
            .child(error(t, "chat-error", message))
            .child(theme::button(t, "chat-retry", "Try again", retry_saves));
    }
    if let Some(turn) = &s.chat.turn {
        match turn.outcome {
            Some(TurnOutcome::MissingProvider) => {
                body = body.child(col().key("chat-provider-setup").role("status").padding(12.0).gap(8.0).radius(16.0).fill(t.surface)
                    .child(theme::hint(t, "Your message is saved. Choose a chat provider so your companion can reply."))
                    .child(theme::primary(t, "chat-open-providers", "Set up a provider", |s| s.navigate(Screen::Providers)))
                    .child(theme::button(t, "chat-retry-reply", "Try reply again", |s| send(s, true))
                        .disabled(!recipient_ready(s) || s.chat.busy())));
            }
            Some(TurnOutcome::Failed) => {
                body = body
                    .child(error(
                        t,
                        "chat-reply-error",
                        "The reply could not finish. Any received text is still shown.",
                    ))
                    .child(
                        theme::button(t, "chat-retry-reply", "Try reply again", |s| send(s, true))
                            .disabled(!recipient_ready(s) || s.chat.busy()),
                    );
            }
            Some(TurnOutcome::Cancelled) => {
                body = body.child(
                    theme::hint(t, "Reply stopped.")
                        .key("chat-stopped")
                        .role("status"),
                )
            }
            None if turn.text.is_empty() => {
                body = body.child(
                    theme::hint(t, "Preparing a reply…")
                        .key("chat-thinking")
                        .role("status"),
                )
            }
            _ => {}
        }
    }
    if !s.chat.follows {
        let id = format!("chat-history-{}", s.chat.session);
        body = body.child(
            theme::tx_button(
                t,
                "chat-latest",
                "Latest messages",
                move |s: &mut State, tx: &mut Tx| {
                    s.chat.follows = true;
                    tx.scroll_to_bottom(id.clone());
                },
            )
            .preserve_focus_on_press(true),
        );
    }
    if s.chat.suggestions_visible() {
        body = body.child(suggestion_panel(s));
    }
    body.child(composer(s))
}

fn rail(s: &State) -> El {
    let t = &s.theme;
    let mut rail = col()
        .key("character-rail")
        .role("navigation")
        .label("Characters")
        .w(56.0)
        .h_full()
        .gap(8.0)
        .py(8.0)
        .items_center()
        .fill(t.surface);
    for card in &s.cards {
        let id = card.id.clone();
        let initial = card
            .name
            .chars()
            .next()
            .map(|letter| letter.to_string())
            .unwrap_or_else(|| "?".into());
        rail = rail.child(
            theme::button(
                t,
                &format!("chat-character-{}", card.id),
                &initial,
                move |s| s.start_chat(id.clone()),
            )
            .label(&card.name)
            .help(&card.name)
            .size(48.0, 48.0)
            .radius(24.0)
            .border(if card.id == s.chat_card_id { 2.0 } else { 0.0 }, t.accent),
        );
    }
    rail.child(
        theme::button(t, "chat-cards", "Cards", |s| s.navigate(Screen::Cards)).size(48.0, 48.0),
    )
    .child(
        theme::button(t, "chat-sessions", "Chats", |s| {
            s.navigate(Screen::Sessions)
        })
        .size(48.0, 48.0),
    )
}

fn session_column(s: &State) -> El {
    let t = &s.theme;
    let mut column = col()
        .key("chat-session-column")
        .w(240.0)
        .h_full()
        .gap(8.0)
        .padding(12.0)
        .fill(t.surface)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(theme::title(t, "Conversations"))
        .child(
            theme::button(t, "chat-new", "New conversation", |s| {
                create_conversation(s, None)
            })
            .disabled(s.selecting_chat() || s.chat.creating || s.chat.loading),
        );
    for session in &s.sessions {
        let character = session
            .metadata
            .get("characterId")
            .and_then(serde_json::Value::as_str);
        if character.is_some_and(|id| id != s.chat_card_id) {
            continue;
        }
        let id = session.id.clone();
        column = column.child(
            theme::button(
                t,
                &format!("chat-session-{}", session.id),
                &session.title,
                move |s| s.open_session(id.clone()),
            )
            .border(if session.id == s.session_id { 2.0 } else { 0.0 }, t.accent),
        );
    }
    column
}

fn style_menu(s: &State) -> El {
    let t = &s.theme;
    let mut menu = col()
        .key("chat-style-menu")
        .role("group")
        .label("Chat view")
        .padding(12.0)
        .gap(8.0)
        .fill(t.surface)
        .child(theme::button(t, "chat-style-floating", "Floating", |s| {
            let mut window = s.window.clone();
            window.mode = ChatWindowMode::Floating;
            s.change_window(window);
        }))
        .child(theme::button(t, "chat-style-legacy", "Classic", |s| {
            let mut window = s.window.clone();
            window.mode = ChatWindowMode::Legacy;
            s.change_window(window);
        }));
    if s.window.fullscreen_enabled {
        menu = menu.child(theme::button(
            t,
            "chat-style-fullscreen",
            "Fullscreen",
            |s| {
                let mut window = s.window.clone();
                window.mode = ChatWindowMode::Fullscreen;
                s.change_window(window);
            },
        ));
    }
    if s.window.mode == ChatWindowMode::Floating {
        menu = menu.child(theme::button(
            t,
            "chat-placement",
            if s.window.placement == ChatWindowPlacement::Attached {
                "Detach"
            } else {
                "Attach"
            },
            |s| {
                let mut window = s.window.clone();
                window.placement = if window.placement == ChatWindowPlacement::Attached {
                    ChatWindowPlacement::Free
                } else {
                    ChatWindowPlacement::Attached
                };
                s.change_window(window);
            },
        ));
    }
    menu.child(theme::button(
        t,
        "chat-feed",
        if s.window.danmaku {
            "Hide message feed"
        } else {
            "Show message feed"
        },
        |s| {
            let mut window = s.window.clone();
            window.danmaku = !window.danmaku;
            s.change_window(window);
        },
    ))
    .child(theme::button(
        t,
        "chat-metadata",
        if s.chat.details {
            "Hide timestamps"
        } else {
            "Show timestamps"
        },
        |s| s.chat.details = !s.chat.details,
    ))
    .child(theme::button(
        t,
        "chat-style-close",
        "Close view options",
        |s| s.chat.style_menu = false,
    ))
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = &s.theme;
    let name = s
        .sessions
        .iter()
        .find(|session| session.id == s.session_id)
        .map(|session| session.title.as_str())
        .filter(|title| !title.is_empty())
        .unwrap_or(if s.chat_name.is_empty() {
            "Conversation"
        } else {
            &s.chat_name
        });
    let header = row()
        .key("chat-header")
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .min_h(44.0)
        .gap(8.0)
        .px(12.0)
        .center_y()
        .fill(t.surface)
        .child(theme::button(t, "chat-fold", "Fold chat", |s| {
            s.navigate(Screen::Stage)
        }))
        .child(
            text(name)
                .role("heading")
                .level(1)
                .color(t.text)
                .truncate()
                .min_w(104.0)
                .grow(1.0)
                .shrink(),
        )
        .child(
            theme::button(
                t,
                "chat-mute",
                if s.chat.speech.enabled {
                    "Mute"
                } else {
                    "Unmute"
                },
                mute,
            )
            .disabled(s.chat.muted_busy),
        )
        .child(theme::button(t, "chat-style", "View", |s| {
            s.chat.style_menu = !s.chat.style_menu
        }))
        .child(theme::button(t, "chat-providers", "Provider", |s| {
            s.navigate(Screen::Providers)
        }));
    let mut chat = col()
        .key("chat-conversation")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .radius(28.0)
        .fill(t.bg)
        .child(header);
    if s.chat.style_menu {
        chat = chat.child(style_menu(s));
    }
    chat = chat.child(body(s, cx));
    let mut layout = row()
        .key("chat")
        .w_full()
        .h_full()
        .min_h(0.0)
        .gap(6.0)
        .fill(t.bg)
        .child(rail(s));
    if s.window.mode == ChatWindowMode::Legacy {
        if !s.window.legacy_sessions_collapsed {
            layout = layout.child(session_column(s));
        }
        chat = chat.child(theme::button(
            t,
            "chat-toggle-sessions",
            if s.window.legacy_sessions_collapsed {
                "Show conversations"
            } else {
                "Hide conversations"
            },
            |s| {
                let mut window = s.window.clone();
                window.legacy_sessions_collapsed = !window.legacy_sessions_collapsed;
                s.change_window(window);
            },
        ));
    }
    layout.child(chat)
}

#[cfg(feature = "ui-test")]
pub(crate) fn seed_turn(s: &mut State, turn: TurnSnapshot) {
    commit_turn(s, turn, true);
}

#[cfg(feature = "ui-test")]
const MARKDOWN_SAMPLE: &str = concat!(
    "<|ACTOR|>**Night sky** · [Chart](https://example.invalid/chart)\n\n",
    "```rust\nlet stars = 42;\n```\n\n",
    "![Orion illustration](https://example.invalid/orion.png)\n\nLook south."
);

#[cfg(feature = "ui-test")]
pub(crate) fn markdown_ready(s: &State) -> bool {
    !s.chat.loading
        && !s.chat.refresh_busy
        && !s.chat.refresh_again
        && s.chat.turn.as_ref().is_some_and(|turn| {
            turn.session_id == s.chat.session
                && turn.message_id == "preview-markdown"
                && turn.text == MARKDOWN_SAMPLE
                && turn.outcome == Some(TurnOutcome::Complete)
        })
}

#[cfg(feature = "ui-test")]
pub(crate) fn seed(s: &mut State, scene: &str) {
    let (message, text, outcome) = match scene {
        "missing-provider" => ("preview-missing-provider", "", TurnOutcome::MissingProvider),
        "chat-markdown" => ("preview-markdown", MARKDOWN_SAMPLE, TurnOutcome::Complete),
        "caption-stage" => (
            "preview-caption",
            crate::stage_fixtures::CAPTION,
            TurnOutcome::Complete,
        ),
        _ => return,
    };
    let turn = TurnSnapshot {
        session_id: s.session_id.clone(),
        character_id: s.chat_card_id.clone(),
        message_id: message.into(),
        text: text.into(),
        revision: 1,
        outcome: Some(outcome),
    };
    seed_turn(s, turn);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(
        message: &str,
        revision: u64,
        text: &str,
        outcome: Option<TurnOutcome>,
    ) -> TurnSnapshot {
        TurnSnapshot {
            session_id: "a".into(),
            character_id: "aria".into(),
            message_id: message.into(),
            revision,
            text: text.into(),
            outcome,
        }
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn a_pre_save_transcript_read_cannot_rearm_enter_while_the_writer_is_pending() {
        let size = (970., 800.);
        let mut ui = crate::test_app("floating", size).headless_runtime(size, rune::Env::default());
        let settle = |ui: &mut rune::Runtime<State>| {
            let deadline = Instant::now() + std::time::Duration::from_secs(5);
            loop {
                ui.frame(0.);
                if recipient_ready(&ui.state)
                    && !ui.state.chat.refresh_busy
                    && !ui.state.chat.refresh_again
                {
                    break;
                }
                assert!(Instant::now() < deadline, "chat read did not settle");
                std::thread::yield_now();
            }
        };
        settle(&mut ui);
        ui.click("composer");
        ui.key(Key::Text("unsent".into()).into());
        // Both actions share one UI turn: the old read cannot deliver until
        // after the editor has announced that its write started.
        ui.update(|s, _| {
            refresh(s);
            saving_settings(s, true);
        });
        settle(&mut ui);
        ui.key(Key::Enter.into());
        ui.key(KeyEvent {
            key: Key::Enter,
            mods: rune::Mods {
                shift: true,
                ..Default::default()
            },
        });
        ui.frame(0.);
        assert_eq!(ui.state.chat.input.text, "unsent\n");
        assert!(!ui.state.chat.busy());
        let handle = ui.state.runtime_handle().unwrap();
        ui.state
            .executor
            .block_on(
                handle.update::<anima_core::settings::ChatSettings>(|prefs| {
                    prefs.send_mode = ChatSendMode::CtrlEnter;
                    prefs.suggest_mode = ChatSuggestMode::Disabled;
                }),
            )
            .unwrap();
        ui.update(|s, _| saving_settings(s, false));
        settle(&mut ui);
        ui.key(Key::Enter.into());
        ui.frame(0.);
        assert_eq!(ui.state.chat.input.text, "unsent\n\n");
        assert!(
            ui.state
                .executor
                .block_on(handle.history(&ui.state.session_id))
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn enlarged_kit_labels_keep_all_four_actions_inside_the_phone_composer() {
        let size = (320.0, 844.0);
        let mut ui =
            crate::test_app("phone", size).headless_runtime(size, rune::Env::new(true, 1.0));
        ui.set_keyboard_inset(300.0);
        ui.frame(0.0);
        let send_size = |elements: &[rune::ElementInfo]| {
            let send = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("send"))
                .unwrap();
            elements
                .iter()
                .find(|el| {
                    !el.exiting
                        && !el.flying
                        && el.path.starts_with(&send.path)
                        && el.text.as_deref() == Some("Send")
                })
                .unwrap()
                .text_style
                .as_ref()
                .unwrap()
                .size
        };
        let original = send_size(&ui.elements());
        // Exercise enlarged Kit tokens directly, independent of system preference routing.
        ui.update(|s, _| s.theme.kit = s.theme.kit.with_text_scale(1.5));
        ui.frame(0.0);
        ui.settle_all();
        ui.frame(0.0);
        let elements = ui.elements();
        assert!(
            send_size(&elements) > original,
            "the rendered label did not enlarge"
        );
        let find = |key: &str| {
            elements
                .iter()
                .find(|el| !el.exiting && !el.flying && el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
        };
        let panel = find("chat-composer");
        let [x, y, w, h] = panel.rect;
        let [left, top, right, bottom] = panel.inset;
        assert!(x >= -0.5 && x + w <= size.0 + 0.5 && y + h <= size.1 - 300.0 + 0.5);
        for key in ["chat-add-image", "chat-suggest", "chat-mic", "send"] {
            let button = find(key);
            let [bx, by, bw, bh] = button.rect;
            assert!(
                bx >= x + left - 0.5 && bx + bw <= x + w - right + 0.5,
                "{key} overflows horizontally"
            );
            assert!(
                by >= y + top - 0.5 && by + bh <= y + h - bottom + 0.5,
                "{key} overflows vertically"
            );
            assert!(
                button.visible[2] >= 48.0 && button.visible[3] >= 48.0,
                "{key} lost its touch target"
            );
        }
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn a_pre_lag_receipt_does_not_relight_an_invalidated_caption_or_release_stop() {
        let size = (450., 600.);
        let mut ui =
            crate::test_app("caption-stage", size).headless_runtime(size, rune::Env::default());
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            ui.frame(0.);
            if ui.state.studio_ready("caption-stage") && !ui.state.chat.refresh_busy {
                break;
            }
            assert!(Instant::now() < deadline, "caption stage did not settle");
            std::thread::yield_now();
        }
        let mut partial = ui.state.chat.caption_turn().unwrap().clone();
        partial.message_id = "pending".into();
        partial.outcome = None;
        partial.text = "Partial thought".into();
        ui.update(|s, _| seed_turn(s, partial.clone()));
        ui.frame(0.);
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Partial thought")
        );
        ui.update(|s, _| {
            invalidate_caption(s);
            partial.revision += 1;
            partial.text.push_str(" continued");
            commit_turn(s, partial.clone(), false);
        });
        ui.frame(0.);
        assert!(ui.find("stage-captions").is_none());
        assert!(ui.state.chat.busy(), "the active turn still needs Stop");
        ui.update(|s, _| commit_turn(s, partial.clone(), true));
        ui.frame(0.);
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Partial thought continued")
        );
        ui.update(|s, _| {
            invalidate_caption(s);
            commit_turn(
                s,
                TurnSnapshot {
                    revision: partial.revision + 1,
                    outcome: Some(TurnOutcome::Cancelled),
                    ..partial.clone()
                },
                true,
            );
            commit_turn(s, partial, false);
        });
        ui.frame(0.);
        assert!(ui.find("stage-captions").is_none());
        assert!(!ui.state.chat.busy());
    }

    #[test]
    fn snapshots_replace_partial_text_and_ignore_duplicate_or_older_revisions() {
        let mut chat = Chat::default();
        chat.session = "a".into();
        assert!(chat.apply_turn(Some(turn(
            "reply",
            65,
            "Hello<|ACTOR:emotion:happy|> world",
            None
        ))));
        assert!(!chat.apply_turn(Some(turn("reply", 64, "stale", None))));
        assert!(!chat.apply_turn(Some(turn("reply", 65, "duplicate", None))));
        assert!(chat.apply_turn(Some(turn(
            "reply",
            66,
            "Hello<|ACTOR:emotion:happy|> world!",
            Some(TurnOutcome::Complete)
        ))));
        assert_eq!(
            chat.turn.as_ref().unwrap().text,
            "Hello<|ACTOR:emotion:happy|> world!"
        );
        assert!(!chat.busy());
        assert!(!chat.apply_turn(Some(turn("reply", 65, "late", None))));
        let mut other = turn("other", 99, "wrong session", None);
        other.session_id = "b".into();
        assert!(!chat.apply_turn(Some(other)));
        assert_eq!(chat.turn.as_ref().unwrap().message_id, "reply");
    }

    #[test]
    fn acceptance_clears_only_unchanged_origin_draft_and_preserves_new_edits() {
        let mut draft = SavedDraft::default();
        draft.input.replace_text("retry me");
        draft.version = 3;
        let sent = Submission {
            serial: 1,
            session: "a".into(),
            version: 3,
            text: "retry me".into(),
            files: Vec::new(),
            trigger_only: false,
        };
        draft.input.replace_text("typed while awaiting acceptance");
        draft.version += 1;
        draft.accept(&sent);
        assert_eq!(draft.input.text, "typed while awaiting acceptance");
        assert_eq!(draft.recall.previous(""), Some("retry me".into()));
        let mut unchanged = SavedDraft::default();
        unchanged.input.replace_text("retry me");
        unchanged.version = 3;
        unchanged.accept(&sent);
        assert_eq!(unchanged.input.text, "");
    }

    #[test]
    fn historical_partial_and_unconfirmed_legacy_messages_cannot_activate_generated_controls() {
        let mut message = StoredMessage {
            id: "reply".into(),
            session_id: "a".into(),
            role: "assistant".into(),
            content: "{\"surfaceUpdate\":{}}".into(),
            created_at: 1,
            metadata: serde_json::json!({}),
        };
        assert!(!completed(&message, None));
        for outcome in ["cancelled", "failed"] {
            message.metadata = serde_json::json!({"turnOutcome":outcome});
            assert!(!completed(&message, None));
        }
        message.metadata = serde_json::json!({"turnOutcome":"complete"});
        assert!(completed(&message, None));
        assert!(!completed(
            &message,
            Some(&turn("reply", 1, &message.content, None))
        ));
        message.role = "user".into();
        assert!(!completed(&message, None));
    }

    #[test]
    fn paged_history_resnapshot_replaces_by_id_without_repeating_a_partial() {
        let message = |id: &str, content: &str| StoredMessage {
            id: id.into(),
            session_id: "a".into(),
            role: "assistant".into(),
            content: content.into(),
            created_at: 10,
            metadata: serde_json::json!({}),
        };
        let mut chat = Chat::default();
        chat.history = vec![message("old", "Older"), message("reply", "Hel")];
        chat.merge_latest(vec![message("reply", "Hello"), message("new", "Next")]);
        assert_eq!(
            chat.history
                .iter()
                .map(|row| (row.id.as_str(), row.content.as_str()))
                .collect::<Vec<_>>(),
            [("old", "Older"), ("reply", "Hello"), ("new", "Next")]
        );
        chat.merge_latest(vec![message("reply", "Hello"), message("new", "Next")]);
        assert_eq!(chat.history.len(), 3);
        chat.prepend(vec![message("earlier", "Earlier"), message("old", "Older")]);
        assert_eq!(
            chat.history
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["earlier", "old", "reply", "new"]
        );
    }

    #[test]
    fn attachment_batch_failure_preserves_existing_images_and_selection() {
        let descriptor = |name: &str, size: usize| AttachmentDescriptor {
            mime_type: "image/png".into(),
            data: vec![7; size].into(),
            file_name: Some(name.into()),
            url: None,
        };
        let mut draft = SavedDraft::default();
        draft.input.replace_text("selected draft");
        draft.input.anchor = 2;
        draft.input.focus = 8;
        draft.files.push(descriptor("keep.png", 1));
        assert!(
            draft
                .add_files(vec![descriptor(
                    "oversized.png",
                    anima_types::CHAT_ATTACHMENT_MAX_BYTES + 1
                )])
                .is_err()
        );
        assert_eq!(draft.files.len(), 1);
        assert_eq!(draft.files[0].file_name.as_deref(), Some("keep.png"));
        assert_eq!((draft.input.anchor, draft.input.focus), (2, 8));
        draft.add_files(vec![descriptor("new.png", 20)]).unwrap();
        assert_eq!(
            draft
                .files
                .iter()
                .map(|file| file.file_name.as_deref().unwrap())
                .collect::<Vec<_>>(),
            ["keep.png", "new.png"]
        );
    }
}
