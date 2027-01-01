// SPDX-License-Identifier: MIT

pub(crate) mod add;
pub(crate) mod character_flags;
mod delete;
mod drafts;
pub(crate) mod images;
mod pacing;
pub(crate) mod provider_hint;
mod send_key;
pub(crate) mod session_row;
mod surfaces;
mod tools;

use drafts::retry_saves;
pub(crate) use drafts::{flush_on_hide, pending_saves, unsaved};
pub(crate) use pacing::invalidate_filler;

use crate::{Screen, State, stage, theme};
use anima_core::settings::{ChatSendMode, ChatSettings, ChatSuggestMode, SpeechSettings};
use anima_runtime::{
    chat::{TurnAdmission, TurnError, TurnOutcome, TurnSnapshot},
    composer::{EnterAction, EnterPolicy, Recall, Suggestion},
    display,
    events::ActCue,
    sessions::{ForkPoint, HistoryCursor, PageSize},
    settings::{ChatWindowMode, ChatWindowPlacement},
};
use anima_store::StoredMessage;
use anima_types::{AttachmentDescriptor, ChatSendRequest, CueKind};
use rune::{
    Cx, El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input,
};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, glyphs};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    ops::{Deref, DerefMut},
    sync::Arc,
    time::Instant,
};

// Keep the contiguous descriptor slice for typed validation and submission. A failed
// thumbnail still occupies its slot; identical descriptors are distinct selections.
#[derive(Default)]
struct PickedImages {
    files: Vec<AttachmentDescriptor>,
    previews: Vec<Option<rune::Pixels>>,
}

impl PickedImages {
    fn decode(files: Vec<AttachmentDescriptor>) -> Result<Self, &'static str> {
        anima_types::validate_chat_attachments(&files)?;
        let previews = files.iter().map(image_preview).collect();
        Ok(Self { files, previews })
    }
}

#[derive(Default)]
pub(crate) struct SavedDraft {
    pub(crate) input: TextEdit,
    observed: String,
    version: u64,
    images: PickedImages,
    attachment_revision: u64,
    recall: Recall,
    reading: usize,
    restored: bool,
    submitting: Option<PendingSend>,
    stopped_before_send: bool,
    error: Option<&'static str>,
}

struct PendingSend {
    serial: u64,
    admission: TurnAdmission,
    stop: Option<Stop>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    BeforeCommit,
    AfterCommit,
}

impl SavedDraft {
    fn observe(&mut self) -> bool {
        if self.observed == self.input.text {
            return false;
        }
        self.stopped_before_send = false;
        self.observed.clone_from(&self.input.text);
        self.version = self.version.wrapping_add(1);
        true
    }

    fn accept(&mut self, sent: &Submission) {
        self.submitting = None;
        if sent.trigger_only {
            return;
        }
        self.recall.push(&sent.text);
        // Text may have changed since admission without replacing the submitted images.
        if self.attachment_revision == sent.attachment_revision && !self.images.files.is_empty() {
            self.images = PickedImages::default();
            self.attachment_revision = self.attachment_revision.wrapping_add(1);
        }
        if self.version == sent.version && self.input.text == sent.text {
            self.input.replace_text("");
            self.observed.clear();
            self.version = self.version.wrapping_add(1);
        }
    }

    fn add_files(&mut self, batch: PickedImages) -> Result<(), &'static str> {
        if self.images.files.is_empty() {
            self.images = batch;
        } else {
            let previous = self.images.files.len();
            self.images.files.extend(batch.files);
            if let Err(error) = anima_types::validate_chat_attachments(&self.images.files) {
                self.images.files.truncate(previous);
                return Err(error);
            }
            self.images.previews.extend(batch.previews);
        }
        self.attachment_revision = self.attachment_revision.wrapping_add(1);
        self.version = self.version.wrapping_add(1);
        Ok(())
    }

    fn remove_file(&mut self, index: usize) {
        self.images.files.remove(index);
        self.images.previews.remove(index);
        self.attachment_revision = self.attachment_revision.wrapping_add(1);
        self.version = self.version.wrapping_add(1);
    }
}

struct Submission {
    serial: u64,
    session: String,
    version: u64,
    text: String,
    attachment_revision: u64,
    trigger_only: bool,
}

#[derive(PartialEq)]
enum Shortcuts {
    Loading,
    Saving,
    Unavailable,
    Ready(ChatSettings),
}

impl Shortcuts {
    fn suggest_description(&self) -> &'static str {
        match self {
            Self::Ready(prefs) if prefs.suggest_mode == ChatSuggestMode::Enter => {
                "Press Enter with a draft to get suggestions."
            }
            Self::Ready(prefs) if prefs.suggest_mode == ChatSuggestMode::CtrlEnter => {
                "Press Ctrl+Enter or Command+Enter with a draft to get suggestions."
            }
            Self::Ready(prefs)
                if prefs.suggest_mode == ChatSuggestMode::DoubleEnter
                    && prefs.send_mode != ChatSendMode::Enter =>
            {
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
    page_epoch: u64,
    page_error: bool,
    history_error: bool,
    stream_loaded: bool,
    provider_hint: provider_hint::Hint,
    creating: bool,
    created: Option<&'static str>,
    history: Vec<StoredMessage>,
    before: Option<HistoryCursor>,
    turn: Option<TurnSnapshot>,
    reply_cue: Option<(String, String)>,
    caption_invalidated: bool,
    caption_epoch: u64,
    stopping: bool,
    error: Option<&'static str>,
    shortcuts: Shortcuts,
    add: add::AddMenu,
    send_key_return: Option<&'static str>,
    send_key_epoch: u64,
    settings_epoch: u64,
    speech: SpeechSettings,
    muted_busy: bool,
    pacing: pacing::Pacing,
    enter: EnterPolicy,
    clock: Instant,
    follows: bool,
    details: bool,
    style_menu: bool,
    style_visit: u64,
    flags: character_flags::Flags,
    rename: session_row::Rename,
    reply: Option<(String, String)>,
    viewer: images::Viewer,
    describe: images::DescribeImage,
    deletion: Option<delete::Deletion>,
    delete_epoch: u64,
    suggestion_generation: u64,
    suggesting: bool,
    suggestion_guidance: Option<String>,
    suggestion_error: bool,
    suggestions: Vec<Suggestion>,
    saves: drafts::Saves,
    pickers: HashSet<String>,
    tools: tools::Tools,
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
            page_epoch: 0,
            page_error: false,
            history_error: false,
            stream_loaded: false,
            provider_hint: provider_hint::Hint::default(),
            creating: false,
            created: None,
            history: Vec::new(),
            before: None,
            turn: None,
            reply_cue: None,
            caption_invalidated: false,
            caption_epoch: 0,
            stopping: false,
            error: None,
            shortcuts: Shortcuts::Loading,
            add: add::AddMenu::default(),
            send_key_return: None,
            send_key_epoch: 0,
            settings_epoch: 0,
            speech: SpeechSettings::default(),
            muted_busy: false,
            pacing: pacing::Pacing::default(),
            enter: EnterPolicy::default(),
            clock: Instant::now(),
            follows: true,
            details: false,
            style_menu: false,
            style_visit: 0,
            flags: character_flags::Flags::default(),
            rename: session_row::Rename::default(),
            reply: None,
            viewer: images::Viewer::default(),
            describe: images::DescribeImage::default(),
            deletion: None,
            delete_epoch: 0,
            suggestion_generation: 0,
            suggesting: false,
            suggestion_guidance: None,
            suggestion_error: false,
            suggestions: Vec::new(),
            saves: Default::default(),
            pickers: HashSet::new(),
            tools: tools::Tools::default(),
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

    // An admitted cue can arrive before its text. Keep only the latest label,
    // never reconstruct it from a snapshot or from historical message source.
    pub(crate) fn note_cue(&mut self, message: String, cue: &ActCue) {
        let kind = match cue.kind {
            CueKind::Emotion => "Emotion",
            CueKind::Motion => "Motion",
            CueKind::Vfx => "VFX",
        };
        let percent = (cue.intensity * 100.).round();
        self.reply_cue = Some((message, format!("{kind} cue: {} · {percent}%", cue.tag)));
    }

    pub(crate) fn clear_cue(&mut self) {
        self.reply_cue = None;
    }

    pub(crate) fn accepts_effects(&self) -> bool {
        // Stop can precede reservation. Until the receipt supplies an ID to
        // retire, even the first cue from an otherwise current turn is stale.
        !self.stopping()
    }

    fn stopping(&self) -> bool {
        self.stopping || self.submitting.as_ref().is_some_and(|p| p.stop.is_some())
    }

    pub(crate) fn automatic_speech(&self) -> Option<bool> {
        (!self.refresh_busy
            && !self.refresh_again
            && self.submitting.is_none()
            && self.accepts_effects())
        .then_some(self.speech.enabled)
    }

    // A pending deletion can reset the history generation and retire the
    // callback that would open a newly created conversation.
    pub(crate) fn creation_blocked(&self) -> bool {
        self.creating || self.deleting()
    }

    pub(crate) fn has_parked_draft(&self) -> bool {
        self.drafts.get("").is_some_and(|draft| {
            !draft.input.text.is_empty() || !draft.images.files.is_empty() || draft.reading != 0
        })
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
        self.clear_cue();
        self.caption_invalidated = false;
        self.stopping = false;
        self.paging = false;
        self.page_error = false;
        self.history_error = false;
        self.stream_loaded = false;
        self.creating = false;
        self.created = None;
        self.loading = true;
        self.error = None;
        self.reply = None;
        self.viewer.close();
        self.describe = images::DescribeImage::default();
        self.deletion = None;
        self.follows = true;
        self.add.close();
        self.send_key_return = None;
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
        let changed = self
            .turn
            .as_ref()
            .is_none_or(|old| old.message_id != turn.message_id);
        if changed || turn.outcome.is_some() {
            self.stopping = false;
            self.stream_loaded = false;
        }
        self.turn = Some(turn);
        true
    }

    // Preserve a paged prefix only when the new suffix has a known seam.
    // With no overlap we cannot know how many rows lie in the gap: rebase
    // onto the new cursor and retire both successful and failed older reads.
    fn merge_latest(&mut self, latest: Vec<StoredMessage>, next: Option<HistoryCursor>) {
        let overlap = latest.first().and_then(|first| {
            self.history
                .iter()
                .position(|row| row.id == first.id && row.created_at == first.created_at)
        });
        if let Some(index) = overlap {
            self.history.truncate(index);
            self.history.extend(latest);
        } else {
            self.history = latest;
            self.before = next;
            self.page_epoch = self.page_epoch.wrapping_add(1);
            self.paging = false;
            self.page_error = false;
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

    pub(crate) fn clear_suggestions(&mut self) {
        self.suggestion_generation = self.suggestion_generation.wrapping_add(1);
        self.suggesting = false;
        self.suggestions.clear();
        self.suggestion_error = false;
        self.suggestion_guidance = None;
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

pub(crate) fn recover_after_close(s: &mut State) {
    // The shell drops callbacks from the closing epoch. A new read must be
    // allowed to start even when its predecessor never cleared its busy flag.
    invalidate_filler(s);
    let revision = s.chat.history_revision;
    s.chat.reset_history(revision);
    s.chat.viewer.recover_after_close();
    character_flags::recover(s);
    s.chat.muted_busy = false;
    for draft in std::iter::once(&mut s.chat.draft).chain(s.chat.drafts.values_mut()) {
        if draft.reading != 0 {
            draft.reading = 0;
            draft.error = Some("Image loading was interrupted. Please choose the images again.");
        }
    }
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
    session_row::retire(s);
    if s.chat.session == id {
        s.session_id = id;
        refresh(s);
        return;
    }
    invalidate_filler(s);
    // A tool grant belongs to the send it was reviewed for, never the next
    // conversation this composer opens.
    s.chat.tools = tools::Tools::default();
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
    // A detached chat can lose ownership to the primary settings editor.
    let dismissed = s.chat.send_key_return.is_some() && !send_key::available(s);
    if dismissed {
        s.chat.send_key_return = None;
    }
    let edited = s.chat.draft.observe();
    let add_dismissed = add::dismiss_stale(s);
    let delete_dismissed = delete::dismiss_stale(s);
    let image_dismissed = images::dismiss_stale(s);
    if edited {
        // An existing conversation can immediately admit a replacement after
        // cancellation. A first Send may already have allocated its session:
        // wait for the ID so retry cannot create another empty conversation.
        if !s.chat.session.is_empty()
            && s.chat
                .submitting
                .as_ref()
                .is_some_and(|p| p.stop == Some(Stop::BeforeCommit))
        {
            s.chat.submitting = None;
        }
        let id = s.chat.session.clone();
        let value = s.chat.input.text.clone();
        s.chat.queue_save(id, value);
        s.chat.draft.error = None;
    }
    let filler_changed = pacing::poll(s);
    drafts::dispatch(s)
        || edited
        || dismissed
        || add_dismissed
        || delete_dismissed
        || image_dismissed
        || filler_changed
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
    s.chat.send_key_return = None;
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
    provider_hint::refresh(s);
    let Some(revision) = history_revision(s) else {
        return;
    };
    if revision != s.chat.history_revision {
        s.chat.replace_history(revision);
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
    // Read the admitted user's row once. While the same answer is streaming,
    // its snapshot is authoritative; replay durable history again at terminal.
    let loaded = s
        .chat
        .turn
        .as_ref()
        .filter(|t| s.chat.stream_loaded && t.outcome.is_none())
        .map(|t| t.message_id.clone());
    // Restore from the runtime only into a pristine composer: a session that
    // was switched back to already carries its in-memory draft, and a late
    // read of the persisted value must never replace what the user has typed.
    let restore = !s.chat.restored && s.chat.version == 0 && s.chat.input.text.is_empty();
    s.task_with_tx(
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
                    Ok(settings) => Shortcuts::Ready(settings),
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
                let skip = matches!(&turn, Ok(Some(t)) if t.outcome.is_none()
                    && loaded.as_ref() == Some(&t.message_id));
                let history = if id.is_empty() || skip {
                    None
                } else {
                    Some(runtime.history_page(&id, PageSize::default(), None).await)
                };
                Ok::<_, ()>((speech, draft, history))
            }
            .await;
            (turn, shortcuts, data)
        },
        move |s, (turn, shortcuts, result), tx| {
            if !s.interactive() || s.chat.generation != generation {
                return;
            }
            s.chat.refresh_busy = false;
            if s.chat.request != request || history_revision(s) != Some(revision) {
                s.chat.refresh_again = false;
                refresh(s);
                return;
            }
            s.chat.loading = false;
            crate::adaptive::focus_new_chat(s, tx);
            if settings_epoch == s.chat.settings_epoch && s.chat.shortcuts != shortcuts {
                s.chat.shortcuts = shortcuts;
                s.chat.send_key_return = None;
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
                        s.chat.history_error = page.is_err();
                        if let Ok(page) = page {
                            s.chat.merge_latest(page.messages, page.next);
                            s.chat.stream_loaded =
                                s.chat.turn.as_ref().is_some_and(|t| t.outcome.is_none());
                        }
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
    if !s.interactive() || s.selecting_chat() || s.chat.paging {
        return;
    }
    let Some(before) = s.chat.before.clone() else {
        return;
    };
    let id = s.chat.session.clone();
    let generation = s.chat.generation;
    let page_epoch = s.chat.page_epoch;
    s.chat.paging = true;
    s.chat.page_error = false;
    s.task(
        move |runtime| async move {
            runtime
                .history_page(&id, PageSize::default(), Some(before))
                .await
        },
        move |s, result| {
            if !s.interactive()
                || s.chat.generation != generation
                || s.chat.page_epoch != page_epoch
            {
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
                Err(_) => s.chat.page_error = true,
            }
        },
    );
}

// A saved conversation can outlive its character. Never substitute the
// stage character or carry an orphaned scope into a new conversation.
pub(crate) fn new_chat_character(s: &State) -> Option<&str> {
    let id = s.chat_card_id.as_str();
    (!id.trim().is_empty() && s.cards.iter().any(|card| card.id == id)).then_some(id)
}

pub(crate) fn create_conversation(s: &mut State, fork: Option<ForkPoint>) {
    if !s.interactive() || s.selecting_chat() || s.chat.creation_blocked() {
        return;
    }
    let branching = fork.is_some();
    let source = if branching {
        if s.chat.session.is_empty() || s.chat.busy() || s.chat.loading {
            return;
        }
        s.chat.session.clone()
    } else {
        let Some(character) = new_chat_character(s) else {
            s.navigate(Screen::Cards);
            return;
        };
        character.to_owned()
    };
    let generation = s.chat.generation;
    let request = s.chat.request;
    let navigation = s.chat_navigation();
    let contacts = crate::adaptive::contacts_visit(s);
    s.chat.creating = true;
    s.chat.created = None;
    s.task(
        move |runtime| async move {
            let result = match fork {
                Some(point) => runtime.fork_session(&source, point).await,
                None => {
                    runtime
                        .create_session_with_metadata(
                            "New conversation",
                            serde_json::json!({"characterId": source}),
                        )
                        .await
                }
            };
            (source, result)
        },
        move |s, (source, result)| {
            if s.chat.generation != generation {
                return;
            }
            s.chat.creating = false;
            if !s.interactive()
                || s.selecting_chat()
                || s.chat_navigation() != navigation
                || s.chat.request != request
                || crate::adaptive::contacts_visit(s) != contacts
                || (!branching && new_chat_character(s) != Some(source.as_str()))
            {
                return;
            }
            match result {
                Ok(session) => {
                    s.open_created_session(session);
                    if contacts.is_some() {
                        crate::adaptive::chat_opened(s);
                    }
                    s.chat.created = Some(if branching {
                        "Fork opened. The original conversation is unchanged."
                    } else {
                        "New conversation opened."
                    });
                }
                Err(_) if contacts.is_some() => crate::adaptive::chat_failed(s),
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

fn editor_ready(s: &State) -> bool {
    s.interactive()
        && !s.selecting_chat()
        && !s.chat.loading
        && !s.chat.deleting()
        && !s.chat_card_id.is_empty()
        && s.session_id == s.chat.session
}

fn recipient_ready(s: &State) -> bool {
    !s.chat.creating && editor_ready(s)
}

fn can_submit(s: &State) -> bool {
    recipient_ready(s)
        && !s.chat.busy()
        && s.chat.reading == 0
        && !s.chat.pickers.contains(&s.chat.session)
}

fn send(s: &mut State, trigger_only: bool) {
    if !can_submit(s) {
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
    let grant = s.chat.tools.grant();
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
            s.chat.images.files.clone()
        },
        tools_enabled: grant.is_some(),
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
        attachment_revision: s.chat.attachment_revision,
        trigger_only,
    };
    let admission = pacing::admission(s, trigger_only);
    // The grant belongs to this send only; a queued or retried turn never
    // inherits it. Clearing here also invalidates a held press on the switch.
    if grant.is_some() {
        s.chat.tools = tools::Tools::default();
    }
    s.chat.draft.submitting = Some(PendingSend {
        serial: sent.serial,
        admission: admission.clone(),
        stop: None,
    });
    s.chat.draft.stopped_before_send = false;
    s.chat.error = None;
    s.chat.draft.error = None;
    s.chat.clear_suggestions();
    s.chat.enter.reset();
    let character = s.chat_card_id.clone();
    let speech_generation = s.speech_generation();
    let navigation = s.chat_navigation();
    s.task(
        move |runtime| async move {
            let mut request = request;
            let mut target_session = request.session_id.clone();
            let result = async {
                if request.session_id.is_empty() {
                    request.session_id = runtime
                        .create_session_for_admission(
                            "New conversation",
                            serde_json::json!({"characterId":character}),
                            &admission,
                        )
                        .await
                        .map_err(|_| false)?
                        .ok_or(false)?
                        .id;
                    target_session.clone_from(&request.session_id);
                }
                let reply = runtime
                    .send_for_character_with_tools(
                        request,
                        &character,
                        revision,
                        retry_of.as_deref(),
                        &admission,
                        grant,
                    )
                    .await
                    .map_err(|error| matches!(error, TurnError::Stale))?;
                let turn = runtime.turn(&reply.session_id).await.ok().flatten();
                Ok::<_, bool>((reply, turn))
            }
            .await;
            (sent, target_session, result)
        },
        move |s, (sent, target_session, result)| {
            let owns = s.chat.session == sent.session;
            let draft = s.chat.draft_for(&sent.session);
            let Some(pending) = draft.submitting.as_ref().filter(|p| p.serial == sent.serial) else {
                return;
            };
            let cancel = pending.stop;
            if cancel == Some(Stop::BeforeCommit) {
                draft.submitting = None;
                draft.stopped_before_send = true;
                if sent.session.is_empty() && !target_session.is_empty() {
                    keep_created_draft(s, target_session, navigation, owns);
                }
                poll(s);
                return;
            }
            match result {
                Ok((reply, turn)) => {
                    let stop_session = reply.session_id.clone();
                    let stop_message = reply.message_id.clone();
                    if owns {
                        let first = s.chat.session.is_empty();
                        if first {
                            bind_created(s, &reply.session_id, navigation);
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
                            if first && cancel.is_none() {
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
                    } else if let Some(draft) = s.chat.drafts.get_mut(&sent.session) {
                        draft.accept(&sent);
                        if !sent.trigger_only {
                            if sent.session.is_empty() {
                                park_created_draft(s, reply.session_id);
                            } else {
                                let value = draft.input.text.clone();
                                s.chat.queue_save(reply.session_id, value);
                            }
                        }
                    }
                    if cancel.is_some() {
                        if owns {
                            s.chat.stopping = false;
                            s.stop_reply_effects(&stop_session, &stop_message);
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
                        "The conversation changed. Review it before sending again. Your draft is still here."
                    } else {
                        "Your message was not sent. The draft and images are ready to retry."
                    };
                    if owns {
                        invalidate_filler(s);
                        s.chat.submitting = None;
                        s.chat.stopping = false;
                        s.chat.draft.error = Some(message);
                    } else if let Some(draft) = s.chat.drafts.get_mut(&sent.session) {
                        draft.submitting = None;
                        draft.error = Some(message);
                    }
                    if sent.session.is_empty() && !target_session.is_empty() {
                        keep_created_draft(s, target_session, navigation, owns);
                    }
                    poll(s);
                }
            }
        },
    );
}

// Creation may commit just before a cancelled or rejected admission. Keep
// the draft on that ID for retry, but never reopen a parked conversation.
fn keep_created_draft(s: &mut State, session: String, navigation: u64, owns: bool) {
    if owns {
        bind_created(s, &session, navigation);
        let value = s.chat.input.text.clone();
        s.chat.queue_save(String::new(), String::new());
        s.chat.queue_save(session, value);
    } else {
        park_created_draft(s, session);
    }
    s.refresh();
}

fn park_created_draft(s: &mut State, session: String) {
    let parked = s.chat.drafts.remove("").unwrap();
    let value = parked.input.text.clone();
    let picking = s.chat.pickers.contains(&session);
    let destination = s.chat.draft_for(&session);
    if !picking
        && destination.reading == 0
        && destination.version == 0
        && destination.input.text.is_empty()
    {
        *destination = parked;
        s.chat.queue_save(session, value);
        s.chat.queue_save(String::new(), String::new());
    } else {
        // The session appeared in the picker before the receipt. Its new
        // draft wins; the edited or cleared original still needs flushing.
        s.chat.queue_save(String::new(), value);
        s.chat.drafts.insert(String::new(), parked);
    }
}

fn bind_created(s: &mut State, session: &str, navigation: u64) {
    session.clone_into(&mut s.chat.session);
    session.clone_into(&mut s.session_id);
    let revision = history_revision(s).unwrap_or_default();
    s.chat.reset_history(revision);
    character_flags::bind(s);
    stage::stickers::scope_changed(s);
    if s.chat_navigation() == navigation {
        s.remember_session();
    }
}

fn stop(s: &mut State) {
    if !s.ready() || s.chat.stopping() {
        return;
    }
    invalidate_filler(s);
    s.chat.enter.reset();
    if let Some(pending) = s.chat.draft.submitting.as_mut() {
        pending.stop = Some(if pending.admission.cancel() {
            Stop::BeforeCommit
        } else {
            Stop::AfterCommit
        });
        s.cancel_pending_speech();
        return;
    }
    let Some(turn) = s.chat.turn.as_ref().filter(|turn| turn.outcome.is_none()) else {
        return;
    };
    let session = turn.session_id.clone();
    let message = turn.message_id.clone();
    let generation = s.chat.generation;
    s.stop_reply_effects(&session, &message);
    s.chat.stopping = true;
    s.task(
        move |runtime| async move { (runtime.stop(&session, &message).await, message) },
        move |s, (result, message)| {
            if s.chat.generation != generation
                || s.chat
                    .turn
                    .as_ref()
                    .is_none_or(|turn| turn.message_id != message)
            {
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
    let session = s.chat.session.clone();
    let character_id = s.chat_card_id.clone();
    let revision = s.chat.history_revision;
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
                .suggest_replies(&session, &character_id, revision, &character, &guidance)
                .await
        },
        move |s, result| {
            if s.chat.generation != generation || s.chat.suggestion_generation != operation {
                return;
            }
            s.chat.suggesting = false;
            match result {
                Ok(None) => {
                    // A retag can leave the session and transcript unchanged.
                    s.chat.clear_suggestions();
                    s.refresh();
                }
                _ if !recipient_ready(s) || history_revision(s) != Some(revision) => {
                    s.chat.clear_suggestions();
                    refresh(s);
                }
                // A preview never consumes the draft, even when it was also the guidance.
                Ok(Some(choices)) if !choices.is_empty() => s.chat.suggestions = choices,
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
            let action = match &s.chat.shortcuts {
                Shortcuts::Ready(prefs) => {
                    let send_mode = match prefs.send_mode {
                        ChatSendMode::Enter => "enter",
                        ChatSendMode::CtrlEnter => "ctrl-enter",
                        ChatSendMode::DoubleEnter => "double-enter",
                    };
                    let suggest_mode = match prefs.suggest_mode {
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

fn can_pick_images(s: &State) -> bool {
    s.chat.reading == 0 && s.chat.pickers.is_empty()
}

fn pick_images(s: &mut State, tx: &mut Tx) {
    if !recipient_ready(s) || s.chat.busy() || !can_pick_images(s) {
        return;
    }
    let session = s.chat.session.clone();
    let navigation = s.chat_navigation();
    s.chat.pickers.insert(session.clone());
    let options = rune::FileDialogOptions {
        title: "Add images".into(),
        ..Default::default()
    }
    .filter("Images", &["png", "jpg", "jpeg", "webp", "gif"]);
    tx.pick_files(options, move |s: &mut State, result, tx| {
        s.chat.pickers.remove(&session);
        if s.chat_navigation() == navigation && s.chat.session == session && recipient_ready(s) {
            tx.focus("composer", true);
        }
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
            tokio::task::spawn_blocking(move || PickedImages::decode(files))
                .await.map_err(|_| ())?.map_err(|_| ())
        }, move |s, result| {
            let draft = s.chat.draft_for(&origin);
            draft.reading = draft.reading.saturating_sub(1);
            let result = result.and_then(|batch| draft.add_files(batch).map_err(|_| ()));
            draft.error = result.err().map(|_| "Images could not be added. Use PNG, JPEG, WebP or GIF up to 128 KiB each and 384 KiB total.");
        });
    });
}

fn mute(s: &mut State) {
    if !s.ready() || s.chat.muted_busy {
        return;
    }
    invalidate_filler(s);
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
        .child(text("!").font(t.kit.ty.body_medium).color(t.danger))
        .child(
            text(message)
                .font(t.kit.ty.body)
                .color(t.text)
                .wrap()
                .shrink(),
        )
}

fn source_text(raw: &str, assistant: bool) -> Cow<'_, str> {
    if assistant {
        display::strip_markers(raw)
    } else {
        Cow::Borrowed(raw)
    }
}

// AIRI treats a BOM as whitespace. Test the source, never the repaired or
// truncated preview, and keep every character of a nonblank payload.
fn has_source(source: &str) -> bool {
    source
        .chars()
        .any(|c| !c.is_whitespace() && c != '\u{feff}')
}

// Resolve again on activation: a live marker may have closed since render.
fn message_source<'a>(s: &'a State, id: &str) -> Option<Cow<'a, str>> {
    let source = if let Some(turn) = s.chat.turn.as_ref().filter(|turn| turn.message_id == id) {
        source_text(&turn.text, true)
    } else {
        let message = s.chat.history.iter().find(|message| message.id == id)?;
        source_text(&message.content, message.role == "assistant")
    };
    has_source(&source).then_some(source)
}

fn reply_to(s: &mut State, id: &str) -> bool {
    let Some(source) = message_source(s, id).map(Cow::into_owned) else {
        return false;
    };
    // Unlike lines(), preserve CRLF and a final empty line in the quoted source.
    let mut quoted = String::with_capacity(source.len() + 4);
    for line in source.split('\n') {
        quoted.push_str("> ");
        quoted.push_str(line);
        quoted.push('\n');
    }
    quoted.push('\n');
    s.chat.input.insert(&quoted);
    // A new choice, even if later dismissed, supersedes any pre-reload marker.
    if let Some(delete::Deletion::Reloaded(reply)) = &mut s.chat.deletion {
        *reply = None;
    }
    s.chat.reply = Some((id.to_owned(), source));
    poll(s);
    true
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

fn message_content(
    s: &State,
    id: &str,
    raw: &str,
    source: Cow<'_, str>,
    assistant: bool,
    completed: bool,
) -> El {
    let t = s.conversation_theme();
    if assistant
        && completed
        && let Some(surface) = surfaces::render(t, raw)
    {
        return surface;
    }
    let visible = display::message_preview(source);
    if visible.is_empty() {
        return text("…").font(t.kit.ty.body).color(t.muted);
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
    let t = s.conversation_theme();
    let user = role == "user";
    let assistant = role == "assistant";
    let name = if user {
        text("You")
    } else if !assistant {
        text(role)
    } else if let Some((message, label)) = &s.chat.reply_cue
        && message == id
        && s.chat.caption_turn().is_some_and(|turn| {
            turn.message_id == id
                && turn.character_id == s.chat_card_id
                && matches!(turn.outcome, None | Some(TurnOutcome::Complete))
        })
    {
        text(format!("{} · {label}", s.chat_name)).key("chat-reply-cue")
    } else {
        text(s.chat_name.as_str())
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
        .child(name.font(t.kit.ty.small).color(t.muted).wrap_anywhere());
    let source = source_text(raw, assistant);
    let actionable = has_source(&source);
    if !raw.is_empty() {
        content = content.child(
            message_content(s, id, raw, source, assistant, completed).key("message-content"),
        );
    }
    let drag = Arc::<str>::from(id);
    if let Some(files) = metadata
        .and_then(|value| value.get("attachments"))
        .and_then(serde_json::Value::as_array)
    {
        let count = files.len().min(anima_types::CHAT_ATTACHMENT_MAX_COUNT);
        for (index, file) in files[..count].iter().enumerate() {
            content.push_child(images::attachment(s, &drag, user, file, index, count));
        }
    }
    if s.chat.details
        && let Some(created_at) =
            created_at.filter(|value| (1..=8_640_000_000_000_000).contains(value))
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
    content
        .child(message_actions(s, &drag, actionable, created_at.is_some()))
        .touch_drag_axis(true)
        .claims_drag_axis(true)
        .on_drag(move |s: &mut State, event: &mut rune::Drag, tx: &mut Tx| {
            crate::adaptive::swipe_contacts(s, event, tx);
            // A same-ID stream can acquire text while a finger is down. The
            // original row and the current source must both permit a reply.
            if event.phase == rune::Phase::Down {
                event.data = if actionable && !delete::reviewing(s, &drag) {
                    1.0
                } else {
                    0.0
                };
            } else if event.phase == rune::Phase::Up
                && event.data == 1.0
                && !event.cancelled()
                && event.dx <= -56.0
                && -event.dx > event.dy.abs()
                && !delete::reviewing(s, &drag)
                && reply_to(s, &drag)
            {
                tx.focus("composer", true);
            }
        })
}

fn message_actions(s: &State, id: &Arc<str>, actionable: bool, stored: bool) -> El {
    if stored && let Some(review) = delete::review(s, id) {
        return review;
    }
    let t = s.conversation_theme();
    // Rune resolves a release by path. An import can reuse every message ID,
    // so retire the buttons with their history while keeping the list mounted.
    let mut actions = row()
        .key(format!(
            "chat-message-actions-{}-{}-{id}",
            s.chat.generation,
            s.chat_navigation()
        ))
        .gap(8.0)
        .w_full()
        .min_w(0.0)
        .flex_wrap();
    if actionable {
        let reply = id.clone();
        let copy = id.clone();
        actions.push_child(
            theme::button(t, &format!("reply-{id}"), "Reply", move |s| {
                reply_to(s, &reply);
            })
            .preserve_focus_on_press(true),
        );
        actions.push_child(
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
        );
    }
    let fork = id.clone();
    actions.push_child(
        theme::button(t, &format!("chat-fork-{id}"), "Fork here", move |s| {
            create_conversation(s, Some(ForkPoint::ThroughMessage(fork.to_string())));
        })
        .disabled(
            s.selecting_chat()
                || s.chat.busy()
                || s.chat.creation_blocked()
                || s.chat.loading
                || !stored,
        )
        .preserve_focus_on_press(true),
    );
    if stored {
        actions.push_child(delete::trigger(s, id.clone()));
    }
    actions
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
    let t = s.conversation_theme();
    let count = row_count(s);
    // Keep the keyed list and bottom-follow state across the first arrival,
    // without a gap to a zero-height sibling crowding the phone greeting.
    let compact = s.mobile
        && count == 0
        && !s.chat.loading
        && !s.chat.history_error
        && s.chat.before.is_none()
        && !s.chat.paging;
    let list = col()
        .key("chat-history-rows")
        .w_full()
        .gap(12.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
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
        .px(16.0)
        .py(if compact { 8.0 } else { 16.0 })
        .gap(if compact { 0.0 } else { 12.0 })
        .scroll(ScrollSpec {
            stick_bottom: s.chat.follows,
        })
        .on_scroll_tail_gap_if(48.0, |s: &mut State, away| {
            let changed = s.chat.follows == away;
            s.chat.follows = !away;
            changed
        });
    if s.chat.before.is_some() && !s.selecting_chat() {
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
    } else if count == 0 && !s.chat.history_error {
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

fn suggestion_ready(s: &State) -> bool {
    recipient_ready(s) && s.suggestion_profile_ready()
}

fn suggestion_panel(s: &State) -> El {
    let t = s.conversation_theme();
    let mut panel = col()
        .key("chat-suggestions")
        .w_full()
        .gap(8.0)
        .padding(12.0)
        .radius(16.0)
        .fill(t.surface)
        .border(1.0, t.border);
    if s.chat.suggesting {
        panel = panel.child(
            theme::hint(t, "Finding a few ways to reply…")
                .key("chat-suggestion-loading")
                .role("status"),
        );
    }
    if s.chat.suggestion_error {
        panel = panel
            .child(error(
                t,
                "chat-suggestion-error",
                "Suggestions could not be prepared. Your message has not changed.",
            ))
            .child(theme::wrapping_button(
                t,
                "chat-suggestion-retry",
                "Try suggestions again",
                false,
                |s| suggest(s, true),
            ));
    }
    if !s.chat.suggestions.is_empty() && s.screen_profile_failed() {
        panel = panel.child(theme::wrapping_button(
            t,
            "chat-suggestion-reload-profile",
            "Reload profile to use suggestions",
            false,
            |s| s.refresh(),
        ));
    }
    let request = s.chat.suggestion_generation;
    let ready = suggestion_ready(s);
    for (index, choice) in s.chat.suggestions.iter().enumerate() {
        // Plain prose, not a fixed-height Kit label or executable generated content.
        panel = panel.child(
            col()
                .key(format!("chat-suggestion-{index}"))
                .role("button")
                .label(&choice.title)
                .description(&choice.message)
                .disabled(!ready)
                .focusable(true)
                .press_on_return()
                .preserve_focus_on_press(true)
                .w_full()
                .min_w(0.)
                .min_h(CONTROL_SIDE)
                .padding(12.)
                .gap(4.)
                .radius(12.)
                .fill(t.subtle)
                .focus_ring(2., 2., t.accent)
                .hover_fill(t.text.alpha(0.05))
                .press_fill(t.text.alpha(0.08))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if s.chat.suggestion_generation == request
                        && suggestion_ready(s)
                        && history_revision(s) == Some(s.chat.history_revision)
                    {
                        let chat = &mut s.chat;
                        chat.draft
                            .input
                            .replace_text(&chat.suggestions[index].message);
                        poll(s);
                        tx.focus("composer", tx.by_keys());
                    }
                })
                .child(
                    text(&choice.title)
                        .font(t.kit.ty.body_medium)
                        .color(t.text)
                        .w_full()
                        .min_w(0.)
                        .wrap_anywhere()
                        .a11y_hidden(),
                )
                .child(
                    text(&choice.message)
                        .font(t.kit.ty.body)
                        .color(t.text)
                        .w_full()
                        .min_w(0.)
                        .wrap_anywhere()
                        .a11y_hidden(),
                ),
        );
    }
    panel.child(
        theme::wrapping_button(
            t,
            "chat-suggestion-dismiss",
            "Dismiss suggestions",
            false,
            |s| s.chat.clear_suggestions(),
        )
        .preserve_focus_on_press(true),
    )
}

// Desktop appends to its existing containers. Mobile collects the same notices
// in a single viewport, reserving space only for the controls actually added.
struct Notices {
    content: El,
    min_height: Option<f32>,
    action_height: f32,
}

impl Notices {
    fn new(content: El, action_height: f32) -> Self {
        Self {
            content,
            min_height: None,
            action_height,
        }
    }

    fn child(mut self, item: El) -> Self {
        self.min_height.get_or_insert(0.0);
        self.content.push_child(item);
        self
    }

    fn action(mut self, item: El) -> Self {
        // One full target, including the provider nudge's 4pt top/bottom insets.
        self.min_height = Some(self.action_height + 8.0);
        self.child(item)
    }
}

fn composer_notices(s: &State, mut panel: Notices) -> Notices {
    let t = s.conversation_theme();
    // Mobile opens tools from View; desktop keeps the switch in the header so
    // the composer's height still belongs to the transcript and the draft.
    if (s.mobile || s.chat.tools.enabled())
        && let Some(notice) = tools::notice(s)
    {
        panel = if s.chat.tools.enabled() {
            panel.action(notice)
        } else {
            panel.child(notice)
        };
    }
    if let Some(notice) = pacing::notice(s) {
        panel = panel.action(notice);
    }
    if let Some((_, preview)) = &s.chat.reply {
        panel = panel.action(
            col()
                .key("chat-reply-preview")
                .gap(6.0)
                .child(
                    text(format!("Replying to: {preview}"))
                        .font(t.kit.ty.body)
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
    if !s.mobile {
        if let Some(issue) = crate::settings::send_key_issue(s) {
            panel = panel.action(crate::settings::send_key_review(s, issue));
        }
        if let Shortcuts::Ready(prefs) = &s.chat.shortcuts
            && let Some(hint) = crate::settings::send_key_hint(prefs.send_mode, prefs.suggest_mode)
        {
            panel = panel.child(
                theme::hint(t, hint)
                    .key("chat-send-key-hint")
                    .role("status"),
            );
        }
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
    panel
}

const IMAGE_SIDE: f32 = 80.0;
const COMPOSER_GAP: f32 = 8.0;
const CONTROL_SIDE: f32 = 48.0;

fn attachment_strip(s: &State) -> El {
    let t = s.conversation_theme();
    let generation = s.chat.generation;
    let revision = s.chat.attachment_revision;
    let count = s.chat.images.files.len();
    let mut tiles = row().gap(COMPOSER_GAP);
    for (index, file) in s.chat.images.files.iter().enumerate() {
        let name = file
            .file_name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or("Image");
        let preview = if let Some(pixels) = &s.chat.images.previews[index] {
            el().key(format!("chat-image-preview-{index}"))
                .size(IMAGE_SIDE, IMAGE_SIDE)
                .radius(12.0)
                .pixels_fit(pixels, rune::SurfaceFit::Fill)
                .label(name)
                .role("img")
        } else {
            col()
                .size(IMAGE_SIDE, IMAGE_SIDE)
                .padding(4.0)
                .justify_end()
                .child(
                    text(name)
                        .font(t.kit.ty.small)
                        .color(t.text)
                        .wrap_anywhere()
                        .max_lines(2)
                        .elide_middle(),
                )
        };
        let remove = el()
            .key(format!("chat-image-remove-{index}"))
            .role("button")
            .label(format!("Remove image {name}, {} of {count}", index + 1))
            .focusable(true)
            .press_on_return()
            .preserve_focus_on_press(true)
            .disabled(s.chat.busy())
            .size(CONTROL_SIDE, CONTROL_SIDE)
            .radius(12.0)
            .focus_ring(2.0, 0.0, t.accent)
            .hover_fill(t.surface.alpha(0.12))
            .press_fill(t.surface.alpha(0.24))
            .on_press(move |s: &mut State, _: &mut Tx| {
                if s.chat.generation == generation
                    && s.chat.attachment_revision == revision
                    && !s.chat.busy()
                {
                    s.chat.draft.remove_file(index);
                }
            })
            .child(
                el().pin(None, Some(4.0), Some(4.0), None)
                    .size(24.0, 24.0)
                    .radius(12.0)
                    .fill(t.surface)
                    .border(1.0, t.border)
                    .center()
                    .child(text("×").font(t.kit.ty.body_medium).color(t.text)),
            );
        // A release resolves the live handler by path. Retire just the button when
        // another file or another conversation takes over the indexed slot.
        let describe = el()
            .key(format!("chat-image-describe-{index}"))
            .role("button")
            .label(format!("Describe image {name}, {} of {count}", index + 1))
            .focusable(true)
            .press_on_return()
            .preserve_focus_on_press(true)
            .disabled(s.chat.busy() || s.chat.describe.pending())
            .min_h(CONTROL_SIDE)
            .px(12.0)
            .radius(12.0)
            .focus_ring(2.0, 0.0, t.accent)
            .fill(t.subtle)
            .hover_fill(t.surface.alpha(0.12))
            .press_fill(t.surface.alpha(0.24))
            .on_press(move |s: &mut State, _: &mut Tx| images::describe_image(s, index))
            .center_y()
            .child(
                text("Describe image")
                    .font(t.kit.ty.small)
                    .color(t.text)
                    .a11y_hidden(),
            );
        tiles = tiles
            .child(
                el().key(format!("chat-image-{index}"))
                    .size(IMAGE_SIDE, IMAGE_SIDE)
                    .radius(12.0)
                    .fill(t.subtle)
                    .child(preview)
                    .child(
                        el().key(format!("remove-{generation}-{revision}-{index}"))
                            .pin(None, Some(0.0), Some(0.0), None)
                            .child(remove),
                    ),
            )
            .child(describe);
    }
    let strip = row()
        .key("chat-attachments")
        .w_full()
        .min_w(0.0)
        .h(IMAGE_SIDE)
        .scroll_x()
        .scroll_x_wheel(true)
        .child(tiles);
    let mut column = col()
        .key("chat-attachments-panel")
        .w_full()
        .min_w(0.0)
        .gap(COMPOSER_GAP)
        .child(strip);
    if let Some(preview) = images::describe_preview(s) {
        column = column.child(preview);
    }
    column
}

fn composer(s: &State, action_height: f32) -> El {
    let t = s.conversation_theme();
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
    let padding = if s.mobile { 8.0 } else { 12.0 };
    let mut panel = col()
        .key("chat-composer")
        .w_full()
        .min_w(0.0)
        .gap(COMPOSER_GAP)
        .padding(padding)
        .radius(20.0)
        .fill(t.surface)
        .border(1.0, t.border);
    let has_images = !s.chat.images.files.is_empty();
    if s.mobile {
        // Only the multiline field can give up height; keep the strip and every
        // action above the keyboard even when notices also need to scroll.
        let strip = if has_images {
            IMAGE_SIDE + COMPOSER_GAP
        } else {
            0.0
        };
        panel = panel.shrink().min_h(2.0 * padding + strip + action_height);
    } else {
        panel = composer_notices(s, Notices::new(panel, action_height)).content;
    }
    if has_images {
        panel = panel.child(attachment_strip(s));
    }
    // Let Rune measure wrapped lines at the actual width left by the actions.
    // Keep the padding inside the hit target and outside the ten-line budget.
    let inset = 10.0;
    let viewport = |editor| {
        rune::auto_grow(editor, 1, 10)
            .key("chat-editor-viewport")
            .min_w(0.)
            .min_h(action_height)
            .max_h(10.0 * t.kit.ty.body.line_height + 2.0 * inset)
    };
    let editor = text_input(&s.chat.input, t.kit.ty.body)
        .key("composer")
        .label("Message")
        .placeholder("Write a message…", t.muted)
        .color(t.text)
        .w_full()
        .wrap_anywhere()
        .min_w(0.0)
        .min_h(action_height)
        .padding(inset)
        .on_edit(|s: &mut State| &mut s.chat.input)
        .on_key_preview(composer_key)
        // Back from Contacts must be able to refocus the previous draft while
        // creation finishes. Send, suggestions and dictation still wait.
        .disabled(!editor_ready(s) || (!s.mobile && s.chat.creating));
    // A held press belongs to the draft or turn that was visible on Down.
    // Key only the actions: refreshing history must never remount the editor.
    let action = if let Some(pending) = &s.chat.submitting {
        format!("pending-{}", pending.serial)
    } else if let Some(turn) = s.chat.turn.as_ref().filter(|t| t.outcome.is_none()) {
        format!("turn-{}", turn.message_id)
    } else {
        format!(
            "draft-{}-{}-{}",
            s.chat.request,
            s.chat.version,
            s.chat.pacing.send_key()
        )
    };
    let mic = IconButton::new(&glyphs::MIC)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Large)
        .side(48.)
        .label("Dictate")
        .help("Dictate")
        .press_on_return(true)
        .disabled(!recipient_ready(s))
        .on_press(crate::voice::listen)
        .build(&t.kit)
        .key("chat-mic");
    let submit = if s.chat.busy() {
        theme::primary(
            t,
            "stop",
            if s.chat.stopping() {
                "Stopping…"
            } else {
                "Stop"
            },
            stop,
        )
        .disabled(s.chat.stopping())
    } else {
        theme::primary(t, "send", "Send", |s| send(s, false)).disabled(
            !can_submit(s)
                || (s.chat.input.text.trim().is_empty() && s.chat.images.files.is_empty()),
        )
    }
    .preserve_focus_on_press(true);
    let actions = format!("chat-actions-{}-{action}", s.chat.generation);
    if s.mobile {
        // One outline surrounds both controls. The transparent editor keeps its
        // own hit box and stable path as the action identities change.
        let field = row()
            .key("chat-input")
            .self_stretch()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .items_end()
            .radius(14.)
            .fill(t.bg)
            .border(
                1.,
                if s.chat.input.focused {
                    t.accent
                } else {
                    t.border
                },
            )
            .child(viewport(editor).self_stretch().grow(1.))
            .child(el().key(format!("{actions}-mic")).child(mic));
        panel.child(
            row()
                .w_full()
                .shrink()
                .min_h(action_height)
                .items_end()
                .gap(6.)
                .child(el().key(format!("{actions}-add")).child(add::trigger(s)))
                .child(field)
                .child(el().key(actions).child(submit.px(8.))),
        )
    } else {
        let editor = editor
            .radius(12.0)
            .fill(t.surface)
            .border(1.0, t.surface)
            .focus_border(t.accent);
        panel.child(viewport(editor)).child(
            row()
                .key(actions)
                .w_full()
                .min_w(0.)
                .flex_wrap()
                .gap(8.)
                .center_y()
                .child(add::trigger(s))
                .child(el().grow(1.))
                .child(mic)
                .child(send_key::trigger(s))
                .child(submit),
        )
    }
}

/// Shared mobile/desktop conversation: the outer mobile surface owns safe insets.
pub(crate) fn body(s: &State, _cx: &mut Cx<State>) -> El {
    let t = s.conversation_theme();
    // Kit scales the ExtraLarge buttons used by Send, Stop and the notice actions.
    // The fixed-size icons set a floor, not a cap, on the height of their row.
    let action_height = if s.mobile {
        t.kit
            .metrics
            .button
            .as_ref()
            .map_or_else(
                || rune_kit::ButtonMetrics::kit(&t.kit).extra_large.height,
                |metrics| metrics.extra_large.height,
            )
            .max(CONTROL_SIDE)
    } else {
        CONTROL_SIDE
    };
    let mut body = col()
        .key("chat-body")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .gap(8.0);
    if s.mobile {
        body = body.child(history(s));
        // Keep history bounded and the editor outside this viewport. Pending
        // reply/suggestion controls precede Fork when the keyboard leaves little room.
        let notices = conversation_notices(s, Notices::new(col().w_full().gap(8.0), action_height));
        let notices = conversation_tools(s, composer_notices(s, notices));
        if let Some(min_height) = notices.min_height {
            let viewport = col()
                .key(format!(
                    "chat-notices-{}-{}",
                    s.chat.generation, s.chat.suggestion_generation
                ))
                .w_full()
                .shrink()
                .min_h(min_height)
                .scroll(ScrollSpec::default());
            // Reveals otherwise land flush against a pixel-snapped clip. Leave
            // space at the content ends too, where the scroll offset is clamped.
            body = body.child(if min_height > 0.0 {
                viewport.scroll_margin(4.0).child(notices.content.py(2.0))
            } else {
                viewport.child(notices.content)
            });
        }
    } else {
        let mut notices = conversation_tools(s, Notices::new(body.fill(t.bg), action_height));
        notices.content.push_child(history(s));
        body = conversation_notices(s, notices).content;
    }
    delete::with_back(s, body.child(composer(s, action_height)))
}

fn conversation_tools(s: &State, mut body: Notices) -> Notices {
    let t = s.conversation_theme();
    // The unscoped draft belongs to the stage speaker. Keep it reachable
    // even when the desktop session column is collapsed or absent.
    if !s.mobile && s.chat.has_parked_draft() && new_chat_character(s) == Some(s.card_id.as_str()) {
        body = body.action(
            theme::wrapping_button(t, "chat-resume-draft", "Resume unsent draft", false, |s| {
                s.open_session(String::new());
                crate::adaptive::chat_opened(s);
            })
            .disabled(s.selecting_chat() || s.chat.creating),
        );
    }
    if !s.chat.session.is_empty() && !s.chat.history.is_empty() {
        let fork = theme::button(t, "chat-fork", "Fork conversation", |s| {
            create_conversation(s, Some(ForkPoint::All))
        })
        .disabled(
            s.selecting_chat() || s.chat.busy() || s.chat.creation_blocked() || s.chat.loading,
        )
        .preserve_focus_on_press(true);
        body = body.action(
            col()
                .key(format!(
                    "chat-conversation-actions-{}-{}",
                    s.chat.generation,
                    s.chat_navigation()
                ))
                .child(fork),
        );
    }
    if let Some(status) = s.chat.created {
        body = body.child(theme::hint(t, status).key("chat-created").role("status"));
    }
    body
}

fn conversation_notices(s: &State, mut body: Notices) -> Notices {
    let t = s.conversation_theme();
    if let Some(failure) = delete::failure(s) {
        body = body.action(failure);
    }
    if let Some(message) = s.chat.saves.error().or(s.chat.error) {
        body = body
            .child(error(t, "chat-error", message))
            .action(theme::button(t, "chat-retry", "Try again", retry_saves));
    }
    if s.chat.history_error {
        body = body
            .child(error(
                t,
                "chat-history-error",
                "Chat history unavailable for this session.",
            ))
            .action(theme::button(
                t,
                "chat-history-retry",
                "Reload messages",
                refresh,
            ));
    }
    if s.chat.page_error {
        body = body.child(error(
            t,
            "chat-older-error",
            "Earlier messages could not be loaded. Please try again.",
        ));
    }
    if let Some(hint) = provider_hint::view(s) {
        body = body.action(hint);
    }
    if s.chat.stopped_before_send {
        body = body.child(
            theme::hint(t, "Stopped before sending. Your draft is still here.")
                .key("chat-stopped")
                .role("status"),
        );
    } else if let Some(turn) = &s.chat.turn {
        match turn.outcome {
            Some(TurnOutcome::MissingProvider) => {}
            Some(TurnOutcome::Failed) => {
                body = body
                    .child(error(
                        t,
                        "chat-reply-error",
                        "The reply could not finish. Any received text is still shown.",
                    ))
                    .action(
                        theme::button(t, "chat-retry-reply", "Try reply again", |s| send(s, true))
                            .disabled(!can_submit(s)),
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
        body = body.action(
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
        // Dismiss and Retry belong to this request just as much as its choices.
        let request = col()
            .key(format!(
                "chat-suggestion-request-{}",
                s.chat.suggestion_generation
            ))
            .w_full()
            .min_w(0.);
        // On mobile the notices already share a viewport above the keyboard.
        let viewport = if s.mobile {
            request
        } else {
            request
                .max_h(320.)
                .shrink()
                .min_h(body.action_height + 8.)
                .scroll(ScrollSpec::default())
                .scroll_margin(4.)
        };
        body = body.action(viewport.child(suggestion_panel(s)));
    }
    body
}

fn rail(s: &State) -> El {
    let t = s.conversation_theme();
    let rail = col()
        .key("character-rail")
        .role("navigation")
        .label("Characters")
        .w((t.kit.ty.body.size * 4.).max(56.))
        .h_full()
        .gap(8.0)
        .py(8.0)
        .items_center()
        .fill(t.surface);
    let characters = col()
        .key("chat-characters")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(
            col()
                .key("chat-character-rows")
                .w_full()
                .items_center()
                .gap(8.0)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    s.cards.len(),
                    48.0,
                    |s: &State, i| format!("chat-character-{}", s.cards[i].id).into(),
                    |s: &State, i| {
                        let t = s.conversation_theme();
                        let card = &s.cards[i];
                        let id = card.id.clone();
                        let initial = card.name.chars().next().unwrap_or('?').to_string();
                        theme::button(
                            t,
                            &format!("chat-character-{}", card.id),
                            &initial,
                            move |s| s.start_chat(id.clone()),
                        )
                        .label(&card.name)
                        .help(&card.name)
                        .px(0.)
                        .size(48.0, 48.0)
                        .radius(24.0)
                        .border(if card.id == s.chat_card_id { 2.0 } else { 0.0 }, t.accent)
                    },
                ),
        );
    rail.child(characters)
        .child(
            theme::button(t, "chat-cards", "Cards", |s| s.navigate(Screen::Cards))
                .px(0.)
                .w_full(),
        )
        .child(
            theme::button(t, "chat-sessions", "Chats", |s| {
                s.navigate(Screen::Sessions)
            })
            .px(0.)
            .w_full(),
        )
}

fn session_column(s: &State) -> El {
    let t = s.conversation_theme();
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
        .child(theme::title(t, "Conversations").wrap_anywhere())
        .child(
            theme::button(t, "chat-new", "New chat", |s| create_conversation(s, None))
                .disabled(s.selecting_chat() || s.chat.creation_blocked()),
        );
    if let Some(flags) = character_flags::group(s) {
        column = column.child(flags);
    }
    session_row::append(s, column, false)
}

fn style_menu(s: &State) -> El {
    let t = s.conversation_theme();
    let mut menu = row()
        .w_full()
        .flex_wrap()
        .gap(8.0)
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
    let mut options = menu
        .child(theme::button(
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
        ));
    if s.mobile && !s.chat.tools.enabled() {
        options = options.child(tools::toggle_button(s));
    }
    let options = options.child(theme::button(
        t,
        "chat-style-close",
        "Close view options",
        |s| s.chat.style_menu = false,
    ));
    let mut panel = col()
        .key("chat-style-menu")
        .role("group")
        .label("Chat view")
        .w_full()
        .max_h(400.)
        .min_h(80.)
        .shrink()
        .padding(12.)
        .gap(8.)
        .fill(t.surface)
        .scroll(ScrollSpec::default())
        .child(options);
    if !character_flags::in_column(s)
        && let Some(flags) = character_flags::group(s)
    {
        panel = panel.child(flags);
    }
    panel
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = s.conversation_theme();
    let name = s
        .chat_sessions()
        .find(|session| session.id == s.session_id)
        .map(|session| session.title.as_str())
        .filter(|title| !title.is_empty())
        .unwrap_or(if s.chat_name.is_empty() {
            "Conversation"
        } else {
            &s.chat_name
        });
    let mut header = row()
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
                .key("chat-title")
                .font(t.kit.ty.body_medium)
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
            if !character_flags::in_column(s) {
                character_flags::retire_surface(s);
            }
            s.chat.style_menu = !s.chat.style_menu;
        }));
    if !s.mobile && !s.chat.tools.enabled() {
        header = header.child(tools::toggle_button(s));
    }
    let header = header.child(theme::button(t, "chat-providers", "Provider", |s| {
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
    if character_flags::in_column(s) {
        layout = layout.child(session_column(s));
    }
    if s.window.mode == ChatWindowMode::Legacy {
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
    add::overlay(s, send_key::overlay(s, layout.child(chat)))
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
    #[cfg(feature = "ui-test")]
    use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo};
    #[cfg(feature = "ui-test")]
    use std::sync::atomic::{AtomicUsize, Ordering};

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
    struct Conversations {
        ui: rune::Runtime<State>,
        db: rusqlite::Connection,
        first: String,
        second: String,
        other_card: String,
        _root: tempfile::TempDir,
    }

    #[cfg(feature = "ui-test")]
    fn conversations(
        provider: Option<std::sync::Arc<dyn anima_llm::ChatProvider>>,
    ) -> Conversations {
        use anima_core::settings::CardsSettings;
        use anima_runtime::{ProfilePaths, Runtime};
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let path = paths.data.join("airi.sqlite");
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (profile, first, second, other_card) = executor.block_on(async {
            let selected = provider.is_some();
            let profile = match provider {
                Some(provider) => Runtime::open_with_providers(
                    paths,
                    std::collections::HashMap::from([("openai-compatible".into(), provider)]),
                )
                .unwrap(),
                None => Runtime::open(paths).unwrap(),
            };
            let h = profile.handle();
            h.skip_onboarding().await.unwrap();
            let a = h
                .create_card("Mira", r#"{"name":"Mira"}"#.into())
                .await
                .unwrap();
            let b = h
                .create_card("June", r#"{"name":"June"}"#.into())
                .await
                .unwrap();
            let first = h
                .create_session_with_metadata(
                    "First conversation",
                    serde_json::json!({"characterId":a.id}),
                )
                .await
                .unwrap();
            let second = h
                .create_session_with_metadata(
                    "Other conversation",
                    serde_json::json!({"characterId":b.id}),
                )
                .await
                .unwrap();
            h.update::<CardsSettings>(move |s| s.active_card_id = a.id)
                .await
                .unwrap();
            h.activate_session(Some(&first.id)).await.unwrap();
            if selected {
                h.select_provider("openai-compatible", "controlled")
                    .await
                    .unwrap();
            }
            (profile, first.id, second.id, b.id)
        });
        // The first operation after provisioning rebinds the profile's event
        // relay. Let the app own it, never a parked one-operation executor.
        drop(executor);
        let size = (1080., 840.);
        let mut ui = crate::test_app_with_runtime("legacy", size, profile)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.));
        until_chat(&mut ui, |ui| {
            ui.state.chat.session == first && settled(&ui.state)
        });
        let db = rusqlite::Connection::open(path).unwrap();
        Conversations {
            ui,
            db,
            first,
            second,
            other_card,
            _root: root,
        }
    }

    #[cfg(feature = "ui-test")]
    fn settled(s: &State) -> bool {
        recipient_ready(s)
            && !s.chat.refresh_busy
            && !s.chat.refresh_again
            && !s.activating_session()
            && !pending_saves(s)
    }

    #[cfg(feature = "ui-test")]
    #[track_caller]
    fn until_chat(
        ui: &mut rune::Runtime<State>,
        condition: impl Fn(&rune::Runtime<State>) -> bool,
    ) {
        let deadline = Instant::now() + std::time::Duration::from_secs(8);
        loop {
            ui.frame(1. / 60.);
            if condition(ui) {
                return;
            }
            assert!(Instant::now() < deadline, "chat did not settle");
            std::thread::yield_now();
        }
    }

    // Park only work dispatched by this user action. Once released, the real
    // typed operation posts its result through the normal Rune callback queue.
    #[cfg(feature = "ui-test")]
    fn park(
        ui: &mut rune::Runtime<State>,
        action: impl FnOnce(&mut rune::Runtime<State>),
    ) -> tokio::runtime::Runtime {
        let gate = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let active = std::mem::replace(&mut ui.state.executor, gate.handle().clone());
        action(ui);
        ui.state.executor = active;
        assert!(gate.metrics().num_alive_tasks() > 0);
        gate
    }

    #[cfg(feature = "ui-test")]
    fn release(gate: tokio::runtime::Runtime) {
        gate.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while gate.metrics().num_alive_tasks() != 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("parked chat operation did not finish");
        });
    }

    #[cfg(feature = "ui-test")]
    fn replace_draft(ui: &mut rune::Runtime<State>, value: &str) {
        ui.click("composer");
        ui.key(KeyEvent {
            key: Key::Command('a'),
            mods: rune::Mods {
                ctrl: true,
                cmd: true,
                ..Default::default()
            },
        });
        ui.key(Key::Text(value.to_owned()).into());
        ui.frame(0.);
        assert_eq!(ui.state.chat.input.text, value);
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn keep_editing_allows_another_saved_image_after_an_interrupted_read() {
        const OPEN: &str = "chat-image-open-0-photo";
        // Two opaque red pixels per row, two rows.
        const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR4nGP4z8DwH4QZYAwAR8oH+WdZbrcAAAAASUVORK5CYII=";
        for dismissed in [false, true] {
            let mut fixture = conversations(None);
            let ui = &mut fixture.ui;
            let metadata = serde_json::json!({
                "attachments": [{"mimeType":"image/png", "data":PNG}]
            });
            fixture
                .db
                .execute(
                    "INSERT INTO messages(id,session_id,role,content,created_at,metadata)
                 VALUES('photo',?1,'user','',1,?2)",
                    rusqlite::params![fixture.first, metadata.to_string()],
                )
                .unwrap();
            ui.update(|s, _| refresh(s));
            until_chat(ui, |ui| settled(&ui.state) && ui.find(OPEN).is_some());
            let paths = anima_runtime::ProfilePaths::preview(fixture._root.path()).unwrap();
            let blocked = paths.support.join("composer_drafts.json");
            std::fs::create_dir(&blocked).unwrap();
            replace_draft(ui, "Still editing");
            let read = park(ui, |ui| ui.click(OPEN));
            ui.frame(0.);
            assert!(ui.find("chat-image-close").is_some());
            if dismissed {
                ui.click("chat-image-close");
            }
            ui.request_quit(rune::QuitReason::User);
            until_chat(ui, |ui| ui.find("keep-editing").is_some());
            std::fs::remove_dir(blocked).unwrap();
            ui.click("keep-editing");
            release(read);
            until_chat(ui, |ui| settled(&ui.state) && ui.find(OPEN).is_some());
            assert_eq!(ui.state.chat.input.text, "Still editing");
            ui.click(OPEN);
            until_chat(ui, |ui| ui.find("chat-image-content").is_some());
            ui.capture_subtree_pixels("chat-image-content")
                .unwrap()
                .with_rgba(|w, h, pixels| {
                    let center = ((h / 2 * w + w / 2) * 4) as usize;
                    assert_eq!(&pixels[center..center + 4], &[255, 0, 0, 255]);
                })
                .unwrap();
        }
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn dismiss_pending_suggestions_discards_the_late_result() {
        late_suggestion(false);
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn switching_sessions_discards_the_old_suggestion_and_keeps_the_new_draft() {
        late_suggestion(true);
    }

    #[cfg(feature = "ui-test")]
    #[derive(Default)]
    struct LateSuggestion {
        calls: AtomicUsize,
        started: tokio::sync::Notify,
        finish: tokio::sync::Notify,
    }

    #[cfg(feature = "ui-test")]
    #[async_trait::async_trait]
    impl ChatProvider for LateSuggestion {
        fn id(&self) -> &str {
            "openai-compatible"
        }
        async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
            Ok(Vec::new())
        }
        async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
            assert!(request.messages[0].content.contains("keep me"));
            self.calls.fetch_add(1, Ordering::Relaxed);
            self.started.notify_one();
            self.finish.notified().await;
            Ok(Box::pin(futures_util::stream::iter([
                Ok(ChatChunk::text(
                    r#"{"options":[{"title":"A","message":"late"}]}"#,
                )),
                Ok(ChatChunk::finish("stop")),
            ])))
        }
    }

    #[cfg(feature = "ui-test")]
    fn parked_suggestion() -> (Conversations, Arc<LateSuggestion>, tokio::runtime::Runtime) {
        let provider = Arc::new(LateSuggestion::default());
        let mut fixture = conversations(Some(provider.clone()));
        let ui = &mut fixture.ui;
        let handle = ui.state.runtime_handle().unwrap();
        ui.state
            .executor
            .block_on(handle.update::<ChatSettings>(|prefs| {
                prefs.suggest_mode = ChatSuggestMode::Disabled;
            }))
            .unwrap();
        replace_draft(ui, "keep me");
        until_chat(ui, |ui| {
            settled(&ui.state)
                && matches!(&ui.state.chat.shortcuts,
                Shortcuts::Ready(prefs) if prefs.suggest_mode == ChatSuggestMode::Disabled)
        });
        ui.click("chat-add");
        let gate = park(ui, |ui| ui.click("chat-suggest"));
        (fixture, provider, gate)
    }

    #[cfg(feature = "ui-test")]
    fn late_suggestion(switch: bool) {
        let (mut fixture, provider, gate) = parked_suggestion();
        let ui = &mut fixture.ui;
        let handle = ui.state.runtime_handle().unwrap();
        gate.block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                provider.started.notified(),
            )
            .await
            .expect("suggestion request did not reach the provider");
        });
        assert!(ui.find("chat-suggestion-loading").is_some());
        let expected = if switch {
            ui.click(&format!("chat-character-{}", fixture.other_card));
            until_chat(ui, |ui| {
                settled(&ui.state) && ui.state.chat.session == fixture.second
            });
            replace_draft(ui, "other conversation");
            "other conversation"
        } else {
            ui.click("chat-suggestion-dismiss");
            "keep me"
        };
        assert!(ui.find("chat-suggestions").is_none());
        assert_eq!(ui.state.chat.input.text, expected);
        provider.finish.notify_one();
        release(gate);
        ui.frame(0.);
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        assert!(ui.find("chat-suggestions").is_none());
        assert_eq!(ui.state.chat.input.text, expected);
        assert!(
            ui.state
                .executor
                .block_on(handle.history(&fixture.first))
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn suggestion_stale_admission_refreshes_the_recipient_without_retry() {
        let (mut fixture, provider, gate) = parked_suggestion();
        let ui = &mut fixture.ui;
        // Retag without delivering an invalidation. Only the stale admission
        // receipt can repair this speaker; a transcript read isn't enough.
        fixture
            .db
            .execute(
                "UPDATE sessions SET metadata = ?1 WHERE id = ?2",
                rusqlite::params![
                    serde_json::json!({"characterId": fixture.other_card}).to_string(),
                    fixture.first
                ],
            )
            .unwrap();
        provider.finish.notify_one();
        release(gate);
        until_chat(ui, |ui| {
            settled(&ui.state) && ui.state.chat_card_id == fixture.other_card
        });
        assert_eq!(provider.calls.load(Ordering::Relaxed), 0);
        assert_eq!(ui.state.chat.session, fixture.first);
        assert_eq!(ui.state.chat.input.text, "keep me");
        assert!(ui.find("chat-suggestions").is_none());
        assert!(ui.find("chat-suggestion-retry").is_none());
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn suggestion_apply_waits_for_profile_and_recovers_only_for_the_same_speaker() {
        use anima_core::settings::{CardsSettings, OnboardingSettings, SettingsSection};
        use anima_runtime::ProfilePaths;

        mod capture {
            use crate as anima_app;
            include!("../../tests/support/capture.rs");
        }

        let (mut fixture, provider, gate) = parked_suggestion();
        let ui = &mut fixture.ui;
        let handle = ui.state.runtime_handle().unwrap();
        let speaker = ui.state.chat_card_id.clone();
        let paths = ProfilePaths::preview(fixture._root.path()).unwrap();
        let rows = anima_store::SettingsRepo::new(
            anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap(),
        );
        let saved = ui
            .state
            .executor
            .block_on(handle.settings::<OnboardingSettings>())
            .unwrap();

        // A valid result arriving during a read stays visible, but it cannot
        // overwrite the draft until the speaker is known again.
        let profile = park(ui, |ui| ui.update(|s, _| s.refresh()));
        provider.finish.notify_one();
        release(gate);
        let choice = "chat-suggestion-0";
        until_chat(ui, |ui| ui.find(choice).is_some());
        ui.click(choice);
        assert_eq!(ui.state.chat.input.text, "keep me");
        rows.set(
            OnboardingSettings::KEY,
            &serde_json::json!({"onboarding/v3-completed": []}),
        )
        .unwrap();
        release(profile);
        until_chat(ui, |ui| ui.state.screen_profile_failed());
        ui.settle_all();
        ui.frame(0.);
        assert!(ui.find("chat-suggestion-reload-profile").is_some());
        assert!(ui.find("chat-suggestion-retry").is_none());
        capture::save(ui, "ANIMA_CL_CAPTURE_DIR", "chat-body", "cl1-reload");
        ui.click(choice);
        assert_eq!(ui.state.chat.input.text, "keep me");
        rows.set(OnboardingSettings::KEY, &saved).unwrap();
        ui.click("chat-suggestion-reload-profile");
        until_chat(ui, |ui| settled(&ui.state) && suggestion_ready(&ui.state));
        assert!(ui.find("chat-suggestion-reload-profile").is_none());

        // A stage-only change must preserve this scoped preview, but a held
        // press across its disabled frame must not turn into a selection.
        ui.settle_all();
        ui.frame(0.);
        let (x, y) = ui.find(choice).unwrap();
        ui.pointer_down(x, y);
        ui.frame(1. / 60.);
        assert!(ui.pressing());
        let stage = fixture.other_card.clone();
        ui.state
            .executor
            .block_on(handle.update::<CardsSettings>(move |s| s.active_card_id = stage))
            .unwrap();
        let profile = park(ui, |ui| {
            until_chat(ui, |ui| !ui.state.suggestion_profile_ready());
        });
        assert!(!ui.pressing());
        release(profile);
        until_chat(ui, |ui| {
            ui.state.card_id == fixture.other_card && suggestion_ready(&ui.state)
        });
        assert_eq!(ui.state.chat_card_id, speaker);
        ui.settle_all();
        ui.frame(0.);
        assert_eq!(ui.find(choice), Some((x, y)));
        ui.pointer_up(x, y);
        ui.frame(1. / 60.);
        assert_eq!(ui.state.chat.input.text, "keep me");
        ui.click(choice);
        assert_eq!(ui.state.chat.input.text, "late");
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        assert!(
            ui.state
                .executor
                .block_on(handle.history(&fixture.first))
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn cancelled_admission_cannot_release_the_replacement_turn() {
        use futures_util::StreamExt;
        struct HeldReply {
            calls: AtomicUsize,
            finish: Arc<tokio::sync::Notify>,
        }
        #[async_trait::async_trait]
        impl ChatProvider for HeldReply {
            fn id(&self) -> &str {
                "openai-compatible"
            }
            async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
                Ok(Vec::new())
            }
            async fn stream(&self, _: ChatRequest) -> Result<ChatStream, LlmError> {
                self.calls.fetch_add(1, Ordering::Relaxed);
                let finish = self.finish.clone();
                Ok(Box::pin(
                    futures_util::stream::once(async { Ok(ChatChunk::text("Only B is live")) })
                        .chain(futures_util::stream::once(async move {
                            finish.notified().await;
                            Ok(ChatChunk::finish("stop"))
                        })),
                ))
            }
        }
        let provider = Arc::new(HeldReply {
            calls: AtomicUsize::new(0),
            finish: Arc::default(),
        });
        let mut fixture = conversations(Some(provider.clone()));
        let ui = &mut fixture.ui;
        replace_draft(ui, "first");
        until_chat(ui, |ui| settled(&ui.state));
        let a = park(ui, |ui| ui.click("send"));
        ui.click("stop");
        assert_eq!(ui.state.chat.input.text, "first");
        replace_draft(ui, "second");
        assert!(ui.find("send").is_some() && ui.find("stop").is_none());
        ui.click("send");
        until_chat(ui, |ui| {
            ui.state.chat.input.text.is_empty()
                && ui
                    .accessibility_json()
                    .to_string()
                    .contains("Only B is live")
        });
        let live = ui.state.chat.turn.as_ref().unwrap().message_id.clone();
        assert!(ui.find("stop").is_some() && ui.find("send").is_none());
        release(a);
        ui.frame(0.);
        assert_eq!(ui.state.chat.turn.as_ref().unwrap().message_id, live);
        assert!(ui.find("stop").is_some() && ui.find("send").is_none());
        assert!(ui.find("chat-stopped").is_none() && ui.find("chat-draft-error").is_none());
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Only B is live")
        );
        provider.finish.notify_one();
        until_chat(ui, |ui| {
            ui.find("send").is_some() && ui.find("stop").is_none() && settled(&ui.state)
        });
        assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
        assert!(ui.state.chat.input.text.is_empty());
        let h = ui.state.runtime_handle().unwrap();
        let rows = ui
            .state
            .executor
            .block_on(h.history(&fixture.first))
            .unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| row.content.as_str())
                .collect::<Vec<_>>(),
            ["second", "Only B is live"]
        );
    }

    #[cfg(feature = "ui-test")]
    fn seed_page(db: &rusqlite::Connection, id: &str, stamp: i64, label: &str) {
        db.execute(
            "WITH RECURSIVE n(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM n WHERE i<50)
            INSERT INTO messages(id,session_id,role,content,created_at,metadata)
            SELECT ?3||i,?1,'user',?3||i,?2,'{}' FROM n",
            rusqlite::params![id, stamp, label],
        )
        .unwrap();
    }

    #[cfg(feature = "ui-test")]
    fn park_earlier(ui: &mut rune::Runtime<State>) -> tokio::runtime::Runtime {
        ui.update(|_, tx| tx.scroll_into_view("chat-older"));
        ui.frame(0.);
        let gate = park(ui, |ui| ui.click("chat-older"));
        ui.frame(0.);
        assert!(ui.state.chat.paging);
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Loading earlier messages")
        );
        gate
    }

    #[cfg(feature = "ui-test")]
    fn reload_with_pending_page(fixture: &mut Conversations) -> tokio::runtime::Runtime {
        let ui = &mut fixture.ui;
        // The old query still has a full extra page and a continuation below
        // stamp 2. Only the head changes; the session and revision are stable.
        seed_page(&fixture.db, &fixture.first, 1, "STALE OLDER TEXT ");
        seed_page(&fixture.db, &fixture.first, 2, "Fresh newest ");
        ui.update(|s, _| refresh(s));
        until_chat(ui, |ui| {
            settled(&ui.state) && ui.find("chat-older").is_some()
        });
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Fresh newest ")
        );
        let old = park_earlier(ui);
        fixture
            .db
            .execute("DELETE FROM messages WHERE created_at=2", [])
            .unwrap();
        seed_page(&fixture.db, &fixture.first, 4, "Reloaded newest ");
        ui.update(|s, _| refresh(s));
        until_chat(ui, |ui| {
            settled(&ui.state)
                && ui
                    .accessibility_json()
                    .to_string()
                    .contains("Reloaded newest ")
        });
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("Fresh newest ")
        );
        assert!(ui.find("chat-older").is_some());
        old
    }

    #[cfg(feature = "ui-test")]
    fn finish_current_page(fixture: &mut Conversations, gate: tokio::runtime::Runtime) {
        let ui = &mut fixture.ui;
        // Only the new keyset can see this row before the refreshed head.
        fixture
            .db
            .execute("DELETE FROM messages WHERE created_at=1", [])
            .unwrap();
        fixture
            .db
            .execute(
                "UPDATE messages SET content='NEW OLDER TEXT' WHERE id='Reloaded newest 0'",
                [],
            )
            .unwrap();
        release(gate);
        ui.frame(0.);
        assert!(!ui.state.chat.paging && ui.find("chat-older").is_none());
        let rows = &ui.state.chat.history;
        assert_eq!(rows[0].content, "NEW OLDER TEXT");
        assert_eq!(rows[1].content, "Reloaded newest 1");
        assert_eq!(rows.last().unwrap().content, "Reloaded newest 50");
        assert_eq!(
            rows.iter()
                .filter(|row| row.content == "NEW OLDER TEXT")
                .count(),
            1
        );
        assert!(
            !rows
                .iter()
                .any(|row| row.content.starts_with("STALE OLDER TEXT"))
        );
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains("NEW OLDER TEXT") && tree.contains("Reloaded newest 1"));
        assert!(!tree.contains("Earlier messages could not be loaded"));
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn late_older_page_cannot_restore_an_obsolete_continuation() {
        let mut fixture = conversations(None);
        let old = reload_with_pending_page(&mut fixture);
        release(old);
        let ui = &mut fixture.ui;
        ui.frame(0.);
        assert_eq!(ui.state.chat.history[0].content, "Reloaded newest 1");
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("STALE OLDER TEXT")
        );
        let current = park_earlier(ui);
        finish_current_page(&mut fixture, current);
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn failed_old_page_cannot_unlock_or_report_against_the_current_page() {
        let mut fixture = conversations(None);
        let old = reload_with_pending_page(&mut fixture);
        let ui = &mut fixture.ui;
        let current = park_earlier(ui);
        fixture
            .db
            .execute(
                "UPDATE messages SET metadata='not-json' WHERE id='STALE OLDER TEXT 50'",
                [],
            )
            .unwrap();
        release(old);
        ui.frame(0.);
        assert!(ui.state.chat.paging);
        let tree = ui.accessibility_json();
        fn older_disabled(element: &rune::rune_json::Value) -> bool {
            use rune::rune_json::Value;
            if element.get("key").and_then(Value::as_str) == Some("chat-older") {
                element
                    .get("states")
                    .and_then(Value::as_array)
                    .is_some_and(|states| {
                        states
                            .iter()
                            .any(|state| state.as_str() == Some("disabled"))
                    })
            } else {
                element
                    .get("children")
                    .and_then(Value::as_array)
                    .is_some_and(|children| children.iter().any(older_disabled))
            }
        }
        assert!(older_disabled(&tree));
        assert!(tree.to_string().contains("Loading earlier messages"));
        assert!(
            !tree
                .to_string()
                .contains("Earlier messages could not be loaded")
        );
        finish_current_page(&mut fixture, current);
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn stale_new_chat_receipt_neither_opens_nor_reports_against_another_character() {
        for rejected in [false, true] {
            let mut fixture = conversations(None);
            let ui = &mut fixture.ui;
            ui.update(|s, _| s.open_session(String::new()));
            until_chat(ui, |ui| {
                settled(&ui.state) && ui.state.chat.session.is_empty()
            });
            replace_draft(ui, "Still writing");
            until_chat(ui, |ui| settled(&ui.state));
            if rejected {
                fixture
                    .db
                    .execute_batch(
                        "CREATE TRIGGER reject_chat BEFORE INSERT ON sessions
                     BEGIN SELECT RAISE(ABORT, 'rejected'); END;",
                    )
                    .unwrap();
            }
            let request = park(ui, |ui| ui.click("chat-new"));
            assert!(ui.state.chat.creating);
            // A recipient refresh on the blank conversation need not change
            // either the session ID or the navigation generation.
            assert_ne!(ui.state.chat_card_id, fixture.other_card);
            ui.state.chat_card_id.clone_from(&fixture.other_card);
            release(request);
            ui.frame(0.);
            assert!(!ui.state.chat.creating);
            assert!(ui.state.chat.session.is_empty());
            assert_eq!(ui.state.chat.input.text, "Still writing");
            assert!(ui.find("chat-created").is_none());
            assert!(ui.find("chat-draft-error").is_none());
        }
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn first_send_parks_only_the_created_draft_after_switching_conversations() {
        let mut fixture = conversations(None);
        let ui = &mut fixture.ui;
        ui.update(|s, _| s.open_session(String::new()));
        until_chat(ui, |ui| {
            settled(&ui.state) && ui.state.chat.session.is_empty()
        });
        replace_draft(ui, "Sent from blank");
        until_chat(ui, |ui| settled(&ui.state));
        let original = ui.state.chat_card_id.clone();
        let request = park(ui, |ui| ui.click("send"));
        replace_draft(ui, "Follow-up for created chat");
        ui.click(&format!("chat-character-{}", fixture.other_card));
        until_chat(ui, |ui| {
            recipient_ready(&ui.state)
                && ui.state.chat_card_id == fixture.other_card
                && ui.state.chat.session == fixture.second
        });
        replace_draft(ui, "Keep this other draft");
        release(request);
        until_chat(ui, |ui| {
            settled(&ui.state)
                && ui
                    .state
                    .sessions
                    .iter()
                    .any(|row| row.id != fixture.first && row.id != fixture.second)
        });
        let new = ui
            .state
            .sessions
            .iter()
            .find(|row| row.id != fixture.first && row.id != fixture.second)
            .unwrap()
            .id
            .clone();
        let h = ui.state.runtime_handle().unwrap();
        assert_eq!(ui.state.chat.session, fixture.second);
        assert_eq!(ui.state.chat.input.text, "Keep this other draft");
        assert_eq!(
            ui.state
                .executor
                .block_on(h.active_session())
                .unwrap()
                .unwrap()
                .id,
            fixture.second
        );
        assert!(
            ui.find(&format!("chat-history-{}", fixture.second))
                .is_some()
        );
        assert!(ui.find("send").is_some() && ui.find("stop").is_none());
        let history = ui.state.executor.block_on(h.history(&new)).unwrap();
        assert_eq!(
            history
                .iter()
                .map(|row| row.content.as_str())
                .collect::<Vec<_>>(),
            ["Sent from blank"]
        );
        // Classic only shows the selected character's conversations.
        ui.click(&format!("chat-character-{original}"));
        let created = format!("chat-session-{new}");
        until_chat(ui, |ui| {
            settled(&ui.state) && ui.state.chat_card_id == original && ui.find(&created).is_some()
        });
        ui.click(&created);
        until_chat(ui, |ui| settled(&ui.state) && ui.state.chat.session == new);
        assert_eq!(ui.state.chat.input.text, "Follow-up for created chat");
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Sent from blank")
        );
        ui.update(|s, _| s.open_session(String::new()));
        until_chat(ui, |ui| {
            settled(&ui.state) && ui.state.chat.session.is_empty()
        });
        assert!(ui.state.chat.input.text.is_empty());
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn stopped_first_send_keeps_the_edited_draft_until_creation_is_resolved() {
        let mut fixture = conversations(None);
        let ui = &mut fixture.ui;
        ui.update(|s, _| s.open_session(String::new()));
        until_chat(ui, |ui| {
            settled(&ui.state) && ui.state.chat.session.is_empty()
        });
        replace_draft(ui, "Unsent first draft");
        until_chat(ui, |ui| settled(&ui.state));
        let request = park(ui, |ui| ui.click("send"));
        ui.click("stop");
        replace_draft(ui, "Corrected before creation");
        assert!(ui.find("send").is_none());
        release(request);
        until_chat(ui, |ui| settled(&ui.state) && ui.find("send").is_some());
        assert!(ui.state.chat.session.is_empty());
        assert_eq!(ui.state.chat.input.text, "Corrected before creation");
        let count: i64 = fixture
            .db
            .query_row("SELECT count(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn character_switch_retires_the_old_cursor_before_the_new_history_arrives() {
        let mut fixture = conversations(None);
        let ui = &mut fixture.ui;
        seed_page(&fixture.db, &fixture.first, 20, "Previous row ");
        fixture
            .db
            .execute(
                "INSERT INTO messages(id,session_id,role,content,created_at,metadata)
            VALUES ('other',?1,'user','Other character history',30,'{}')",
                [&fixture.second],
            )
            .unwrap();
        ui.update(|s, _| refresh(s));
        until_chat(ui, |ui| {
            settled(&ui.state) && ui.find("chat-older").is_some()
        });
        let gate = park(ui, |ui| {
            ui.click(&format!("chat-character-{}", fixture.other_card))
        });
        ui.frame(0.);
        assert!(ui.find("chat-loading").is_some());
        assert!(ui.find("chat-older").is_none());
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("Previous row ")
        );
        release(gate);
        until_chat(ui, |ui| {
            settled(&ui.state)
                && ui
                    .accessibility_json()
                    .to_string()
                    .contains("Other character history")
        });
        assert_eq!(ui.state.chat.session, fixture.second);
        assert!(ui.find("chat-older").is_none() && ui.find("chat-history-error").is_none());
        let h = ui.state.runtime_handle().unwrap();
        assert_eq!(
            ui.state
                .executor
                .block_on(h.active_session())
                .unwrap()
                .unwrap()
                .id,
            fixture.second
        );
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn a_late_character_read_cannot_replace_the_returned_conversation() {
        let mut fixture = conversations(None);
        let ui = &mut fixture.ui;
        fixture.db.execute("INSERT INTO messages(id,session_id,role,content,created_at,metadata) VALUES
             ('first',?1,'user','Chosen conversation',1,'{}'), ('old',?2,'user','Late character reply',2,'{}')",
             [&fixture.first, &fixture.second]).unwrap();
        let original = ui.state.chat_card_id.clone();
        let gate = park(ui, |ui| {
            ui.click(&format!("chat-character-{}", fixture.other_card))
        });
        ui.frame(0.);
        assert_eq!(ui.state.chat.session, fixture.second);
        ui.click(&format!("chat-character-{original}"));
        // The first switch also parked the outgoing draft save and activation.
        // The new recipient must be usable before those writes can drain.
        until_chat(ui, |ui| {
            recipient_ready(&ui.state)
                && ui.state.chat.session == fixture.first
                && ui
                    .accessibility_json()
                    .to_string()
                    .contains("Chosen conversation")
        });
        release(gate);
        until_chat(ui, |ui| settled(&ui.state));
        assert_eq!(ui.state.chat.session, fixture.first);
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains("Chosen conversation") && !tree.contains("Late character reply"));
        assert!(
            ui.find(&format!("chat-history-{}", fixture.first))
                .is_some()
        );
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn classic_new_with_a_missing_speaker_opens_cards_without_replacing_the_chat() {
        let mut fixture = conversations(None);
        let ui = &mut fixture.ui;
        let h = ui.state.runtime_handle().unwrap();
        let row = ui
            .state
            .executor
            .block_on(h.create_session_with_metadata(
                "Imported conversation",
                serde_json::json!({"characterId": "retired-card"}),
            ))
            .unwrap();
        let id = row.id.clone();
        ui.update(|s, _| s.open_created_session(row));
        until_chat(ui, |ui| settled(&ui.state) && ui.state.chat.session == id);
        assert_eq!(ui.state.chat_card_id, "retired-card");
        assert!(
            ui.state
                .cards
                .iter()
                .any(|card| card.id == ui.state.card_id && card.name == "Mira")
        );
        replace_draft(ui, "Keep the imported draft");
        until_chat(ui, |ui| settled(&ui.state));
        let ids = |s: &State| {
            s.executor
                .block_on(h.sessions())
                .unwrap()
                .into_iter()
                .map(|row| row.id)
                .collect::<Vec<_>>()
        };
        let before = ids(&ui.state);

        ui.click("chat-new");
        until_chat(ui, |ui| {
            ui.find("card-new").is_some() && ui.find("library-loading").is_none()
        });
        assert_eq!(ui.state.chat.session, id);
        assert_eq!(ui.state.chat.input.text, "Keep the imported draft");
        ui.key(Key::BrowserBack.into());
        until_chat(ui, |ui| settled(&ui.state) && ui.find("composer").is_some());
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains("Imported conversation") && tree.contains("Keep the imported draft"));
        assert_eq!(ui.state.chat_card_id, "retired-card");
        assert_eq!(ui.state.chat.session, id);
        assert_eq!(
            ui.state
                .executor
                .block_on(h.active_session())
                .unwrap()
                .unwrap()
                .id,
            id
        );
        assert_eq!(ids(&ui.state), before);
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn new_conversation_during_loading_ignores_the_late_history() {
        let mut fixture = conversations(None);
        let ui = &mut fixture.ui;
        fixture
            .db
            .execute(
                "INSERT INTO messages(id,session_id,role,content,created_at,metadata)
            VALUES ('late',?1,'user','Old text after New',2,'{}')",
                [&fixture.second],
            )
            .unwrap();
        let gate = park(ui, |ui| {
            ui.click(&format!("chat-character-{}", fixture.other_card))
        });
        ui.frame(0.);
        assert!(ui.find("chat-loading").is_some());
        ui.click("chat-new");
        until_chat(ui, |ui| {
            recipient_ready(&ui.state)
                && ui.state.chat_card_id == fixture.other_card
                && ui.find("chat-created").is_some()
                && ui.find("chat-empty").is_some()
        });
        let fresh = ui.state.chat.session.clone();
        assert!(fresh != fixture.first && fresh != fixture.second && !fresh.is_empty());
        replace_draft(ui, "My fresh draft");
        release(gate);
        until_chat(ui, |ui| settled(&ui.state));
        assert_eq!(ui.state.chat.session, fresh);
        assert_eq!(ui.state.chat.input.text, "My fresh draft");
        assert!(
            ui.find("chat-empty").is_some()
                && !ui
                    .accessibility_json()
                    .to_string()
                    .contains("Old text after New")
        );
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn closing_chat_rejects_queued_history_even_while_writes_drain() {
        let mut fixture = conversations(None);
        let ui = &mut fixture.ui;
        fixture
            .db
            .execute(
                "INSERT INTO messages(id,session_id,role,content,created_at,metadata)
            VALUES ('late',?1,'user','Late text during close',2,'{}')",
                [&fixture.first],
            )
            .unwrap();
        let read = park(ui, |ui| refresh(&mut ui.state));
        let write = park(ui, |ui| dictated(&mut ui.state, "Preserve on quit".into()));
        release(read);
        assert!(!ui.state.begin_shutdown());
        assert!(!ui.state.interactive() && ui.state.ready());
        ui.frame(0.);
        assert!(ui.state.chat.history.is_empty());
        assert_eq!(ui.state.chat.input.text, "Preserve on quit");
        release(write);
        until_chat(ui, |ui| !ui.state.ready());
        assert!(ui.state.chat.history.is_empty());
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn first_send_rebinds_character_flags_to_the_created_conversation() {
        let mut fixture = conversations(None);
        let ui = &mut fixture.ui;
        let speaker = ui.state.chat_card_id.clone();
        let enabled = |ui: &rune::Runtime<State>, key: &str, label: &str| {
            ui.elements().iter().any(|el| {
                !el.exiting
                    && !el.disabled
                    && el.key.as_deref() == Some(key)
                    && el.accessible_name.as_deref() == Some(label)
            })
        };
        ui.update(|s, _| s.open_session(String::new()));
        until_chat(ui, |ui| {
            settled(&ui.state)
                && ui.state.chat.session.is_empty()
                && enabled(ui, "chat-like", "Like")
        });
        ui.click("chat-like");
        until_chat(ui, |ui| enabled(ui, "chat-like", "Liked"));
        replace_draft(ui, "First message");
        ui.click("send");
        until_chat(ui, |ui| {
            settled(&ui.state)
                && ui.find("chat-provider-setup").is_some()
                && enabled(ui, "chat-like", "Liked")
                && enabled(ui, "chat-bookmark", "Bookmark")
        });
        let fresh = &ui.state.chat.session;
        assert!(!fresh.is_empty() && fresh != &fixture.first && fresh != &fixture.second);
        let h = ui.state.runtime_handle().unwrap();
        let row = ui
            .state
            .executor
            .block_on(h.session(fresh))
            .unwrap()
            .unwrap();
        assert_eq!(row.metadata["characterId"], speaker);
        ui.click("chat-bookmark");
        until_chat(ui, |ui| enabled(ui, "chat-bookmark", "Bookmarked"));
        let metadata = |id: &str| ui.state.executor.block_on(h.card_metadata(id)).unwrap();
        assert_eq!(
            metadata(&speaker),
            anima_store::CardMetadata {
                liked: true,
                bookmarked: true,
            }
        );
        assert_eq!(
            metadata(&fixture.other_card),
            anima_store::CardMetadata::default()
        );
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn first_send_binds_the_created_session_before_late_previous_history() {
        let mut fixture = conversations(None);
        let ui = &mut fixture.ui;
        fixture
            .db
            .execute(
                "INSERT INTO messages(id,session_id,role,content,created_at,metadata)
            VALUES ('late',?1,'user','STALE OLD MESSAGE',1,'{}')",
                [&fixture.first],
            )
            .unwrap();
        let old = park(ui, |ui| refresh(&mut ui.state));
        ui.update(|s, _| s.open_session(String::new()));
        until_chat(ui, |ui| {
            settled(&ui.state) && ui.state.chat.session.is_empty()
        });
        replace_draft(ui, "live message");
        ui.click("send");
        until_chat(ui, |ui| {
            settled(&ui.state)
                && ui.find("chat-provider-setup").is_some()
                && ui
                    .state
                    .chat
                    .history
                    .iter()
                    .any(|row| row.content == "live message")
        });
        let fresh = ui.state.chat.session.clone();
        let h = ui.state.runtime_handle().unwrap();
        until_chat(ui, |ui| {
            ui.state
                .executor
                .block_on(h.active_session())
                .unwrap()
                .is_some_and(|r| r.id == fresh)
        });
        release(old);
        ui.frame(0.);
        assert!(!fresh.is_empty() && fresh != fixture.first && fresh != fixture.second);
        assert_eq!(ui.state.chat.session, fresh);
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains("live message") && !tree.contains("STALE OLD MESSAGE"));
        assert!(ui.find(&format!("chat-history-{fresh}")).is_some());
        let title = ui
            .state
            .executor
            .block_on(h.session(&fresh))
            .unwrap()
            .unwrap()
            .title;
        let elements = ui.elements();
        let heading = elements
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some("chat-title"))
            .unwrap();
        assert!(elements.iter().any(
            |e| e.path.starts_with(&heading.path) && e.text.as_deref() == Some(title.as_str())
        ));
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn detached_send_key_reveals_the_hidden_preferences_draft_without_replacing_it() {
        use crate::settings::{StagePage, open_stage};

        let mut fixture = conversations(None);
        let ui = &mut fixture.ui;
        ui.update(|s, _| {
            s.window.placement = ChatWindowPlacement::Free;
            s.navigate(Screen::Chat);
        });
        until_chat(ui, |ui| {
            settled(&ui.state) && ui.shared_window_keys().contains(&"conversation")
        });
        ui.with_window("conversation", |chat| {
            chat.frame(0.);
            chat.click("chat-send-key");
            chat.frame(0.);
            assert!(chat.find("chat-send-key-double").is_some());
        })
        .unwrap();
        ui.update(|s, _| open_stage(s, StagePage::ChatPreferences));
        until_chat(ui, |ui| ui.find("chat-stream-idle-timeout-ms").is_some());
        ui.update(|_, tx| tx.focus("chat-stream-idle-timeout-ms", true));
        ui.frame(0.);
        ui.key(KeyEvent {
            key: Key::Command('a'),
            mods: rune::Mods {
                ctrl: true,
                cmd: true,
                ..Default::default()
            },
        });
        ui.paste("keep-invalid-draft");
        ui.frame(0.);
        assert!(ui.find("chat-timeout-error").is_some());
        ui.request_close();
        ui.frame(0.);
        assert!(ui.state.window_hidden());
        ui.with_window("conversation", |chat| {
            chat.frame(0.);
            assert!(chat.find("chat-send-key-menu").is_none());
            assert!(
                chat.elements()
                    .iter()
                    .any(|e| { e.key.as_deref() == Some("chat-send-key") && e.disabled })
            );
            chat.click("chat-send-key-review");
            chat.frame(0.);
        })
        .unwrap();
        until_chat(ui, |ui| {
            !ui.state.window_hidden() && ui.find("chat-timeout-error").is_some()
        });
        assert!(ui.request_close_window("conversation"));
        ui.frame(0.);
        assert!(ui.state.interactive());
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("keep-invalid-draft")
        );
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
    fn enlarged_kit_labels_keep_phone_actions_and_add_menu_above_keyboard() {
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
        ui.set_system_text_scale(1.5);
        ui.frame(0.0);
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
        for key in ["chat-add", "chat-mic", "send"] {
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
        ui.click("chat-add");
        ui.settle_all();
        ui.frame(0.);
        let elements = ui.elements();
        for key in ["chat-add-image", "chat-suggest"] {
            let item = elements
                .iter()
                .find(|el| !el.exiting && el.key.as_deref() == Some(key))
                .unwrap();
            let [x, y, w, h] = item.visible;
            assert!(w >= 48. && h >= 48. && x >= 0. && x + w <= size.0 + 0.5);
            assert!(y >= 0. && y + h <= size.1 - 300. + 0.5);
        }
        ui.key(Key::Escape.into());
        replace_draft(&mut ui, "hold this");
        until_chat(&mut ui, |ui| settled(&ui.state));
        let gate = park(&mut ui, |ui| ui.click("send"));
        for label in ["Stop", "Stopping…"] {
            ui.settle_all();
            ui.frame(0.);
            let elements = ui.elements();
            let mut previous_right = 0.;
            for key in ["chat-add", "composer", "chat-mic", "stop"] {
                let button = elements
                    .iter()
                    .find(|el| !el.exiting && !el.flying && el.key.as_deref() == Some(key))
                    .unwrap();
                let [x, y, w, h] = button.visible;
                assert!(w >= 48. && h >= 48., "{key} shrank alongside {label}");
                assert!(x >= previous_right - 0.5 && x + w <= size.0 + 0.5);
                assert!(y >= 0. && y + h <= size.1 - 300. + 0.5);
                previous_right = x + w;
            }
            assert!(
                elements
                    .iter()
                    .any(|el| !el.exiting && el.text.as_deref() == Some(label))
            );
            if label == "Stop" {
                ui.click("stop");
            }
        }
        release(gate);
        until_chat(&mut ui, |ui| !ui.state.chat.busy());
        assert_eq!(ui.state.chat.input.text, "hold this");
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
            attachment_revision: draft.attachment_revision,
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
        chat.merge_latest(
            vec![message("reply", "Hello"), message("new", "Next")],
            None,
        );
        assert_eq!(
            chat.history
                .iter()
                .map(|row| (row.id.as_str(), row.content.as_str()))
                .collect::<Vec<_>>(),
            [("old", "Older"), ("reply", "Hello"), ("new", "Next")]
        );
        chat.merge_latest(
            vec![message("reply", "Hello"), message("new", "Next")],
            None,
        );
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
        let mut add = |files| PickedImages::decode(files).and_then(|batch| draft.add_files(batch));
        add(vec![descriptor("keep.png", 1)]).unwrap();
        let max = anima_types::CHAT_ATTACHMENT_MAX_BYTES;
        assert!(add(vec![descriptor("oversized.png", max + 1)]).is_err());
        // A valid batch can still exceed the aggregate limit with the existing image.
        assert!(
            add(vec![
                descriptor("a.png", max),
                descriptor("b.png", max),
                descriptor("c.png", max)
            ])
            .is_err()
        );
        assert_eq!(draft.images.files.len(), 1);
        assert_eq!(draft.images.files[0].file_name.as_deref(), Some("keep.png"));
        assert_eq!((draft.input.anchor, draft.input.focus), (2, 8));
        draft
            .add_files(PickedImages::decode(vec![descriptor("new.png", 20)]).unwrap())
            .unwrap();
        assert_eq!(
            draft
                .images
                .files
                .iter()
                .map(|file| file.file_name.as_deref().unwrap())
                .collect::<Vec<_>>(),
            ["keep.png", "new.png"]
        );
    }
}
