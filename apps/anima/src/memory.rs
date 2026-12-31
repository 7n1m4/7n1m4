// SPDX-License-Identifier: MIT

use std::borrow::Cow;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{SystemTime, UNIX_EPOCH};

use anima_core::memory::JournalKind;
use anima_runtime::RuntimeHandle;
use anima_runtime::memory::{
    JournalSearch, MemoryCancellation, MemoryError, MemoryScope, RetrievalResult, valid_summary_day,
};
use anima_runtime::story::{StoryCancellation, StoryError, SummaryRange};
use anima_store::{StoredEchoChip, StoredJournalEntry, StoredSummary};
use rune::{Cx, El, ScrollSpec, TextEdit, Tx, WakeKey, col, el, row, text};
use rune_kit::{Field, TextInput};

use crate::{Screen, State, theme};

const JOURNAL_WAKE: WakeKey = WakeKey::new(u64::from_be_bytes(*b"journal1"));

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ScopeMode {
    #[default]
    Conversation,
    Character,
    Legacy,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Section {
    #[default]
    Journal,
    Summaries,
    Chips,
    Recall,
}

#[derive(Clone, PartialEq, Eq)]
struct Source {
    character: String,
    session: String,
    mode: ScopeMode,
}

impl Source {
    fn current(s: &State) -> Option<Self> {
        let mode = s.memory.mode;
        if mode == ScopeMode::Legacy {
            return Some(Self {
                character: String::new(),
                session: String::new(),
                mode,
            });
        }
        if s.card_id.is_empty() {
            return None;
        }
        Some(Self {
            character: s.card_id.clone(),
            session: if mode == ScopeMode::Conversation {
                s.session_id.clone()
            } else {
                String::new()
            },
            mode,
        })
    }
}

#[derive(Clone)]
struct Cancellation {
    runtime: MemoryCancellation,
    active: Arc<AtomicBool>,
}

impl Default for Cancellation {
    fn default() -> Self {
        Self {
            runtime: MemoryCancellation::default(),
            active: Arc::new(AtomicBool::new(true)),
        }
    }
}

impl Cancellation {
    fn cancel(&self) {
        self.active.store(false, Ordering::Release);
        self.runtime.cancel();
    }

    fn check(&self) -> Result<(), MemoryError> {
        if self.active.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(MemoryError::Cancelled)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadKind {
    Scope,
    Journal,
    JournalRetry,
}

struct Request {
    version: u64,
    source: Source,
    query: String,
    previous_scope: Option<MemoryScope>,
    kind: LoadKind,
    cancellation: Cancellation,
}

enum Loaded {
    Scope(Snapshot),
    Journal {
        query: String,
        journal: JournalSearch,
    },
    // The owner was revalidated, but its journal could not be read.
    JournalUnavailable,
}

struct Snapshot {
    scope: MemoryScope,
    query: String,
    journal: JournalSearch,
    summaries: Vec<StoredSummary>,
    chips: Vec<StoredEchoChip>,
    recall: RetrievalResult,
}

#[derive(Default)]
struct SummaryDraft {
    day: TextEdit,
    content: TextEdit,
}

impl SummaryDraft {
    fn revision(&self) -> (u64, u64) {
        (self.day.content_revision(), self.content.content_revision())
    }

    fn values(&self, original: Option<&StoredSummary>) -> (&str, &str) {
        let content = self.content.text.as_str();
        // A day-only correction must not silently rewrite the stored Markdown.
        let unchanged = original.is_some_and(|row| row.content == content);
        (
            self.day.text.trim(),
            if unchanged { content } else { content.trim() },
        )
    }

    fn validated(&self, original: Option<&StoredSummary>) -> Result<(&str, &str), &'static str> {
        let (day, content) = self.values(original);
        if !valid_summary_day(day) {
            Err("Enter a valid calendar day as YYYY-MM-DD.")
        } else if content.trim().is_empty() {
            Err("Write a summary first.")
        } else {
            Ok((day, content))
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum SummaryState {
    Current,
    Changed,
    Missing,
}

struct SummaryTarget {
    original: StoredSummary,
    owner: MemoryScope,
    state: SummaryState,
    dirty: bool,
    error: Option<&'static str>,
}

impl SummaryTarget {
    fn row<'a>(&self, snapshot: &'a Snapshot) -> Option<&'a StoredSummary> {
        snapshot.summaries.iter().find(|row| {
            row.id == self.original.id
                && row.character_id == self.original.character_id
                && row.universe_id == self.original.universe_id
        })
    }

    // Compare once when a snapshot lands, never on every frame. A refresh is not
    // permission to adopt a new original, including when the ID reappears.
    fn reconcile(&mut self, snapshot: &Snapshot) {
        if self.state != SummaryState::Missing {
            self.state = match self.row(snapshot) {
                None => SummaryState::Missing,
                Some(row) if self.state == SummaryState::Current && row == &self.original => {
                    SummaryState::Current
                }
                Some(_) => SummaryState::Changed,
            };
        }
    }

    fn changed(&mut self, draft: &SummaryDraft) {
        let (day, content) = draft.values(Some(&self.original));
        self.dirty = day != self.original.day || content != self.original.content;
        self.error = None;
    }

    fn rebase(&mut self, original: StoredSummary, draft: &SummaryDraft) {
        self.original = original;
        self.state = SummaryState::Current;
        self.changed(draft);
    }
}

#[derive(Default)]
struct SummaryEditor {
    generation: u64,
    target: Option<SummaryTarget>,
    // Rune's input accessors must remain valid even while focus leaves the form.
    draft: SummaryDraft,
    return_to: Option<(String, MemoryScope)>,
}

#[derive(Clone, Copy, PartialEq)]
enum RowKind {
    Journal,
    Summary,
    Chip,
}

#[derive(Clone, Copy)]
enum DailyAction {
    RebuildToday,
    EnsureYesterday,
}

impl DailyAction {
    fn key(self) -> &'static str {
        match self {
            Self::RebuildToday => "memory-rebuild-today",
            Self::EnsureYesterday => "memory-rebuild-yesterday",
        }
    }
}

enum Confirmation {
    Delete(Deletion),
    Rebuild { action: DailyAction, version: u64 },
}

struct Deletion {
    kind: RowKind,
    id: String,
    day: Option<String>,
    scope: MemoryScope,
    source: Source,
    scope_revision: u64,
    origin: String,
}

impl RowKind {
    fn title(self) -> &'static str {
        match self {
            Self::Journal => "Delete journal entry?",
            Self::Summary => "Delete summary?",
            Self::Chip => "Delete echo chip?",
        }
    }
}

#[derive(Clone, Copy)]
enum MemoryAlert {
    Validation(&'static str),
    Operation(&'static str),
}

/// View-owned drafts and revisioned snapshots; durable memory belongs to the runtime.
pub struct Memory {
    mode: ScopeMode,
    section: Section,
    source: Option<Source>,
    version: u64,
    scope_revision: u64,
    cancellation: Option<Cancellation>,
    scheduled: Option<(f64, Request)>,
    snapshot: Option<Snapshot>,
    // Retain the draft owner, not writable rows, across a full revalidation.
    pending_owner: Option<MemoryScope>,
    // Keep the same query editor mounted across retries, never the old rows.
    journal_retry: bool,
    confirmation_generation: u64,
    loading: bool,
    writing: Option<u64>,
    write_version: u64,
    // A rebuild owns the same write slot as an edit, but outlives snapshot refreshes.
    rebuild: Option<StoryCancellation>,
    error: Option<MemoryAlert>,
    status: Option<Cow<'static, str>>,
    confirmation: Option<Confirmation>,
    query: TextEdit,
    filter: Option<JournalKind>,
    journal_content: TextEdit,
    journal_kind: JournalKind,
    new_summary: SummaryDraft,
    summary_edit: SummaryEditor,
    chip_content: TextEdit,
    chip_kind: &'static str,
}

impl Default for Memory {
    fn default() -> Self {
        Self {
            mode: ScopeMode::Conversation,
            section: Section::Journal,
            source: None,
            version: 0,
            scope_revision: 0,
            cancellation: None,
            scheduled: None,
            snapshot: None,
            pending_owner: None,
            journal_retry: false,
            confirmation_generation: 0,
            loading: false,
            writing: None,
            write_version: 0,
            rebuild: None,
            error: None,
            status: None,
            confirmation: None,
            query: TextEdit::default(),
            filter: None,
            journal_content: TextEdit::default(),
            journal_kind: JournalKind::Note,
            new_summary: SummaryDraft::default(),
            summary_edit: SummaryEditor::default(),
            chip_content: TextEdit::default(),
            chip_kind: "note",
        }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        self.retire_rebuild();
        if let Some(cancellation) = &self.cancellation {
            cancellation.cancel();
        }
    }
}

impl Memory {
    fn invalid_input(&mut self, message: &'static str) {
        self.error = Some(MemoryAlert::Validation(message));
        self.status = None;
    }

    fn select_section(&mut self, section: Section) {
        if self.section == section {
            return;
        }
        // Only the form being left owns validation. Loading and write failures
        // remain applicable to the scope even when another tab is selected.
        if self.snapshot.is_some() && matches!(self.error, Some(MemoryAlert::Validation(_))) {
            self.error = None;
        }
        self.summary_edit.return_to = None;
        self.section = section;
    }

    fn retire_rebuild(&mut self) {
        if let Some(cancellation) = self.rebuild.take() {
            cancellation.cancel();
            self.writing = None;
        }
    }

    fn retire_read(&mut self) {
        self.scheduled = None;
        if let Some(cancellation) = self.cancellation.take() {
            cancellation.cancel();
        }
        self.version = self.version.wrapping_add(1);
        self.loading = false;
    }

    fn searching(&self) -> bool {
        self.loading && self.scheduled.is_none()
    }

    fn clear_scope(&mut self) {
        self.retire_read();
        self.source = None;
        self.snapshot = None;
        self.pending_owner = None;
        self.journal_retry = false;
        self.error = None;
        self.reset_drafts();
    }

    fn reset_drafts(&mut self) {
        self.retire_rebuild();
        self.scope_revision = self.scope_revision.wrapping_add(1);
        self.status = None;
        self.confirmation = None;
        self.query = TextEdit::default();
        self.filter = None;
        self.journal_content = TextEdit::default();
        self.journal_kind = JournalKind::Note;
        self.new_summary = SummaryDraft::default();
        self.summary_edit = SummaryEditor::default();
        self.chip_content = TextEdit::default();
        self.chip_kind = "note";
    }

    fn invalidate_snapshot(&mut self) {
        if let Some(snapshot) = self.snapshot.take() {
            self.pending_owner = Some(snapshot.scope);
        }
        self.confirmation = None;
    }

    fn begin(&mut self, source: Source) -> Request {
        self.journal_retry = false;
        self.invalidate_snapshot();
        self.begin_search(source)
    }

    fn begin_search(&mut self, source: Source) -> Request {
        if self.source.as_ref() != Some(&source) {
            self.clear_scope();
            self.source = Some(source.clone());
        } else {
            self.retire_read();
        }
        self.loading = true;
        self.error = None;
        let cancellation = Cancellation::default();
        self.cancellation = Some(cancellation.clone());
        Request {
            version: self.version,
            source,
            query: self.query.text.trim().to_owned(),
            previous_scope: self
                .snapshot
                .as_ref()
                .map(|snapshot| &snapshot.scope)
                .or(self.pending_owner.as_ref())
                .cloned(),
            // A retry must rebuild the invalidated summaries and chips too.
            kind: if self.snapshot.is_some() {
                LoadKind::Journal
            } else if self.journal_retry {
                LoadKind::JournalRetry
            } else {
                LoadKind::Scope
            },
            cancellation,
        }
    }

    fn complete(&mut self, request: &Request, result: Result<Loaded, MemoryError>) -> bool {
        if request.version != self.version || self.source.as_ref() != Some(&request.source) {
            return false;
        }
        self.loading = false;
        self.cancellation = None;
        self.journal_retry = matches!(result, Ok(Loaded::JournalUnavailable));
        match result {
            Ok(Loaded::Scope(snapshot)) => {
                if request
                    .previous_scope
                    .as_ref()
                    .is_some_and(|owner| owner != &snapshot.scope)
                {
                    self.reset_drafts();
                }
                if let Some(edit) = &mut self.summary_edit.target {
                    edit.reconcile(&snapshot);
                }
                self.pending_owner = None;
                self.snapshot = Some(snapshot);
            }
            Ok(Loaded::Journal { query, journal }) => {
                if let Some(snapshot) = &mut self.snapshot {
                    snapshot.query = query;
                    snapshot.journal = journal;
                }
            }
            Ok(Loaded::JournalUnavailable) | Err(_) => {
                self.invalidate_snapshot();
                self.error = Some(MemoryAlert::Operation(if self.journal_retry {
                    "Journal search failed. Try Search again or refresh this scope."
                } else {
                    "Memory couldn’t be loaded. Refresh this scope to try again."
                }));
            }
        }
        true
    }

    fn visible_journal<'a>(
        &'a self,
        snapshot: Option<&'a Snapshot>,
    ) -> impl Iterator<Item = &'a StoredJournalEntry> {
        let query = self.query.text.trim();
        let pending_query = (!query.is_empty()
            && snapshot.is_some_and(|snapshot| snapshot.query != query))
        .then(|| query.to_lowercase());
        snapshot
            .into_iter()
            .flat_map(|snapshot| &snapshot.journal.entries)
            .filter(move |entry| {
                self.filter.is_none_or(|kind| kind.as_str() == entry.kind)
                    && pending_query
                        .as_ref()
                        .is_none_or(|query| entry.content.to_lowercase().contains(query))
            })
    }
}

async fn load(handle: &RuntimeHandle, request: &Request) -> Result<Loaded, MemoryError> {
    request.cancellation.check()?;
    let source = &request.source;
    let scope = if source.mode == ScopeMode::Legacy {
        MemoryScope::default()
    } else {
        let session_scope = if source.mode == ScopeMode::Conversation && !source.session.is_empty()
        {
            let session = handle
                .session(&source.session)
                .await?
                .ok_or(MemoryError::InvalidScope)?;
            anima_core::memory::session_scope(&session)
        } else {
            Default::default()
        };
        if session_scope
            .character_id
            .as_ref()
            .is_some_and(|character| character != &source.character)
        {
            return Err(MemoryError::InvalidScope);
        }
        MemoryScope::new(
            Some(&source.character),
            session_scope.universe_id.as_deref(),
        )?
    };
    // A session can be retagged without changing its ID. Never apply the previous
    // owner's query to the new universe, even if this began as a journal search.
    let changed = request
        .previous_scope
        .as_ref()
        .is_some_and(|owner| owner != &scope);
    let query = if changed { "" } else { request.query.as_str() };
    let journal = match handle
        .search_journal(
            scope.clone(),
            query,
            Some(50),
            request.cancellation.runtime.clone(),
        )
        .await
    {
        Ok(journal) => journal,
        Err(MemoryError::Runtime(_)) if request.kind != LoadKind::Scope && !changed => {
            return Ok(Loaded::JournalUnavailable);
        }
        Err(error) => return Err(error),
    };
    if request.kind == LoadKind::Journal && !changed {
        return Ok(Loaded::Journal {
            query: query.to_owned(),
            journal,
        });
    }
    let summaries = handle.summaries(scope.clone(), None).await?;
    let chips = if scope.character_id().is_some() {
        handle.echo_chips(scope.clone()).await?
    } else {
        Vec::new()
    };
    let recall = handle
        .retrieve_memories(
            scope.clone(),
            query,
            None,
            50,
            None,
            request.cancellation.runtime.clone(),
        )
        .await?;
    Ok(Loaded::Scope(Snapshot {
        scope,
        query: query.to_owned(),
        journal,
        summaries,
        chips,
        recall,
    }))
}

/// Reload the selected character/session scope when entering Memory.
pub(crate) fn refresh(s: &mut State) {
    if !s.ready() {
        return;
    }
    let Some(source) = Source::current(s) else {
        s.memory.clear_scope();
        return;
    };
    let request = s.memory.begin(source);
    launch(s, request);
}

/// Retire pending searches and generation without losing same-scope drafts.
pub(crate) fn leave(s: &mut State) {
    s.memory.retire_read();
    s.memory.retire_rebuild();
    s.memory.confirmation = None;
    s.memory.summary_edit.return_to = None;
}

fn journal_source(s: &State) -> Option<Source> {
    if !s.ready()
        || s.screen != Screen::Memory
        || s.memory.section != Section::Journal
        || (s.memory.snapshot.is_none() && !s.memory.journal_retry)
    {
        return None;
    }
    Source::current(s).filter(|source| s.memory.source.as_ref() == Some(source))
}

fn query_changed(s: &mut State, tx: &mut Tx) {
    let Some(source) = journal_source(s) else {
        return;
    };
    // Retire the previous result immediately, but admit no task until the
    // trailing deadline or an explicit press consumes this same request.
    let request = s.memory.begin_search(source);
    let due = tx.clock() + 0.300;
    s.memory.scheduled = Some((due, request));
    tx.wake_at_key(JOURNAL_WAKE, due);
}

fn submit_search(s: &mut State, tx: &mut Tx) {
    if s.memory.searching() {
        return;
    }
    let Some(source) = journal_source(s) else {
        return;
    };
    let request = if let Some((_, request)) = s.memory.scheduled.take() {
        tx.cancel_wake(JOURNAL_WAKE);
        request
    } else {
        s.memory.begin_search(source)
    };
    launch(s, request);
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if s.memory
        .scheduled
        .as_ref()
        .is_none_or(|(due, _)| tx.clock() < *due)
    {
        return false;
    }
    let (_, request) = s.memory.scheduled.take().unwrap();
    // The journal can finish behind another Memory tab, but never for an
    // outgoing owner. Leave, refresh and scope changes also retire the timer.
    if s.screen == Screen::Memory && Source::current(s).as_ref() == Some(&request.source) {
        launch(s, request);
    } else {
        s.memory.retire_read();
    }
    true
}

fn launch(s: &mut State, request: Request) {
    s.task_with_tx(
        move |handle| async move {
            let result = load(&handle, &request).await;
            (request, result)
        },
        |s, (request, result), tx| {
            if s.screen != Screen::Memory || Source::current(s).as_ref() != Some(&request.source) {
                return;
            }
            let memory = &mut s.memory;
            if memory.complete(&request, result)
                && memory.writing.is_none()
                && let Some((id, owner)) = memory.summary_edit.return_to.take()
                && memory.section == Section::Summaries
                && memory.summary_edit.target.is_none()
                && memory.snapshot.as_ref().is_some_and(|snapshot| {
                    snapshot.summaries.iter().any(|row| {
                        row.id == id
                            && row.character_id.as_deref() == owner.character_id()
                            && row.universe_id.as_deref() == owner.universe_id()
                    })
                })
            {
                focus_summary(tx, &id, true);
            }
        },
    );
}

fn set_scope(s: &mut State, mode: ScopeMode) {
    if s.memory.mode != mode {
        s.memory.mode = mode;
        // Clear immediately, before any asynchronous scope resolution starts.
        s.memory.clear_scope();
        refresh(s);
    }
}

fn mutation<T, E, F>(
    s: &mut State,
    failure: impl FnOnce(&mut Memory, E) + Send + 'static,
    run: impl FnOnce(RuntimeHandle) -> F + Send + 'static,
    after: impl FnOnce(&mut Memory, T) + Send + 'static,
) where
    T: Send + 'static,
    E: Send + 'static,
    F: Future<Output = Result<T, E>> + Send + 'static,
{
    if !s.ready() || s.memory.writing.is_some() {
        return;
    }
    let Some(source) = Source::current(s) else {
        return;
    };
    if s.memory.source.as_ref() != Some(&source) || s.memory.snapshot.is_none() {
        return;
    }
    let scope_revision = s.memory.scope_revision;
    s.memory.write_version = s.memory.write_version.wrapping_add(1);
    let write = s.memory.write_version;
    s.memory.writing = Some(write);
    s.memory.error = None;
    s.memory.status = None;
    s.memory.confirmation = None;
    s.task(run, move |s, result| {
        if s.memory.writing != Some(write) {
            return;
        }
        s.memory.writing = None;
        s.memory.rebuild = None;
        if s.memory.scope_revision != scope_revision || s.memory.source.as_ref() != Some(&source) {
            return;
        }
        let visible = s.screen == Screen::Memory && Source::current(s).as_ref() == Some(&source);
        match result {
            Ok(receipt) => {
                // Navigation preserves drafts. Retire the submitted text even if the
                // write finished off-page, without reopening the page or replaying status.
                after(&mut s.memory, receipt);
                if visible {
                    refresh(s);
                } else {
                    s.memory.status = None;
                }
            }
            Err(error) if visible => failure(&mut s.memory, error),
            Err(_) => {}
        }
    });
}

fn append_journal(s: &mut State) {
    if s.memory.journal_content.text.trim().is_empty() {
        s.memory.invalid_input("Write a journal entry first.");
        return;
    }
    let Some(scope) = s
        .memory
        .snapshot
        .as_ref()
        .map(|snapshot| snapshot.scope.clone())
    else {
        return;
    };
    let text = s.memory.journal_content.text.clone();
    let submitted = text.clone();
    let kind = s.memory.journal_kind;
    mutation(
        s,
        |memory, _| {
            memory.error = Some(MemoryAlert::Operation(
                "Couldn’t save this journal entry. Your text is still here. Try again.",
            ))
        },
        move |handle| async move { handle.append_journal(scope, kind, text, None).await },
        move |memory, _| {
            if memory.journal_content.text == submitted && memory.journal_kind == kind {
                memory.journal_content = TextEdit::default();
            }
            memory.status = Some(Cow::Borrowed("Journal entry added."));
        },
    );
}

const SUMMARY_FAILED: &str = "Couldn’t save this summary. Your text is still here. Try again.";

fn save_summary(s: &mut State) {
    let draft = &s.memory.new_summary;
    let (day, content) = match draft.validated(None) {
        Ok(values) => values,
        Err(error) => {
            s.memory.invalid_input(error);
            return;
        }
    };
    let Some(snapshot) = &s.memory.snapshot else {
        return;
    };
    let scope = snapshot.scope.clone();
    let submitted = draft.revision();
    let summary = StoredSummary {
        id: uuid::Uuid::new_v4().to_string(),
        day: day.to_owned(),
        content: content.to_owned(),
        source_session_ids: Vec::new(),
        token_estimate: (content.chars().count() / 4) as i64,
        created_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0),
        character_id: scope.character_id().map(str::to_owned),
        universe_id: scope.universe_id().map(str::to_owned),
    };
    mutation(
        s,
        |memory, _| memory.error = Some(MemoryAlert::Operation(SUMMARY_FAILED)),
        move |handle| async move { handle.upsert_summaries(scope, vec![summary]).await },
        move |memory, _| {
            if memory.new_summary.revision() == submitted {
                memory.new_summary.content = TextEdit::default();
            }
            memory.status = Some(Cow::Borrowed("Summary saved."));
        },
    );
}

fn summary_active(s: &State) -> bool {
    s.screen == Screen::Memory
        && s.memory.section == Section::Summaries
        && s.memory.writing.is_none()
        && s.memory.snapshot.is_some()
        && s.memory.source == Source::current(s)
}

fn focus_summary(tx: &mut Tx, id: &str, by_keys: bool) {
    let key = format!("memory-summary-edit-{id}");
    tx.scroll_into_view(key.clone());
    tx.focus(key, by_keys);
}

fn focus_summary_editor(tx: &mut Tx) {
    tx.scroll_into_view("memory-summary-editor");
    tx.focus_in("memory-summary-edit-day", "input", tx.by_keys());
}

fn start_summary_edit(s: &mut State, tx: &mut Tx, id: &str, version: u64) {
    if !summary_active(s) || s.memory.version != version || s.memory.summary_edit.target.is_some() {
        return;
    }
    let Some(row) = s
        .memory
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.summaries.iter().find(|row| row.id == id))
    else {
        return;
    };
    let Ok(owner) = MemoryScope::new(row.character_id.as_deref(), row.universe_id.as_deref())
    else {
        return;
    };
    let editor = &mut s.memory.summary_edit;
    editor.generation = editor.generation.wrapping_add(1);
    editor.draft = SummaryDraft {
        day: TextEdit::new(&row.day),
        content: TextEdit::new(&row.content),
    };
    editor.target = Some(SummaryTarget {
        original: row.clone(),
        owner,
        state: SummaryState::Current,
        dirty: false,
        error: None,
    });
    s.memory.error = None;
    s.memory.status = None;
    focus_summary_editor(tx);
}

fn summary_edit_changed(s: &mut State, _tx: &mut Tx) {
    let editor = &mut s.memory.summary_edit;
    if let Some(target) = &mut editor.target {
        target.changed(&editor.draft);
    }
}

fn cancel_summary_edit(s: &mut State, tx: &mut Tx) {
    if !summary_active(s) {
        return;
    }
    let editor = &mut s.memory.summary_edit;
    let Some(target) = editor.target.take() else {
        return;
    };
    editor.draft = SummaryDraft::default();
    let by_keys = tx.by_keys();
    if target.state == SummaryState::Missing {
        tx.scroll_into_view("memory-refresh");
        tx.focus("memory-refresh", by_keys);
    } else {
        focus_summary(tx, &target.original.id, by_keys);
    }
}

fn keep_summary_draft(s: &mut State, tx: &mut Tx, version: u64) {
    if !summary_active(s) || s.memory.version != version {
        return;
    }
    let editor = &mut s.memory.summary_edit;
    if let Some(target) = &mut editor.target
        && target.state == SummaryState::Changed
        && let Some(snapshot) = &s.memory.snapshot
        && let Some(latest) = target.row(snapshot)
    {
        target.rebase(latest.clone(), &editor.draft);
        focus_summary_editor(tx);
    }
}

fn save_summary_edit(s: &mut State) {
    if !summary_active(s) {
        return;
    }
    let editor = &mut s.memory.summary_edit;
    let Some(target) = &mut editor.target else {
        return;
    };
    if target.state != SummaryState::Current || !target.dirty {
        return;
    }
    let (day, content) = match editor.draft.validated(Some(&target.original)) {
        Ok((day, content)) => (day.to_owned(), content.to_owned()),
        Err(error) => {
            target.error = Some(error);
            s.memory.status = None;
            return;
        }
    };
    let submitted = editor.draft.revision();
    let generation = editor.generation;
    let original = target.original.clone();
    let owner = target.owner.clone();
    editor.return_to = Some((original.id.clone(), owner.clone()));
    target.error = None;
    mutation(
        s,
        |memory, _| {
            let editor = &mut memory.summary_edit;
            editor.return_to = None;
            if let Some(target) = &mut editor.target {
                target.error = Some(SUMMARY_FAILED);
            }
        },
        move |handle| async move { handle.edit_summary(owner, original, day, content).await },
        move |memory, committed| {
            let editor = &mut memory.summary_edit;
            if editor.generation != generation {
                return;
            }
            let Some(target) = &mut editor.target else {
                return;
            };
            match committed {
                // The following scoped refresh distinguishes a changed row from a
                // missing one. Neither case may fall through to the creation path.
                None => {
                    if target.state == SummaryState::Current {
                        target.state = SummaryState::Changed;
                    }
                    editor.return_to = None;
                }
                Some(row) if editor.draft.revision() != submitted => {
                    if target.state != SummaryState::Missing {
                        target.rebase(row, &editor.draft);
                    }
                    editor.return_to = None;
                }
                Some(_) => {
                    editor.target = None;
                    editor.draft = SummaryDraft::default();
                    if editor.return_to.is_some() {
                        memory.status = Some(Cow::Borrowed("Summary updated."));
                    }
                }
            }
        },
    );
}

fn save_chip(s: &mut State) {
    let Some(scope) = s
        .memory
        .snapshot
        .as_ref()
        .map(|snapshot| snapshot.scope.clone())
    else {
        return;
    };
    let Some(character) = scope.character_id() else {
        s.memory
            .invalid_input("Select a character to add an echo chip.");
        return;
    };
    let content = s.memory.chip_content.text.trim();
    if content.is_empty() {
        s.memory.invalid_input("Write an echo chip first.");
        return;
    }
    let submitted = s.memory.chip_content.text.clone();
    let kind = s.memory.chip_kind;
    let chip = StoredEchoChip {
        id: uuid::Uuid::new_v4().to_string(),
        character_id: character.to_owned(),
        universe_id: scope.universe_id().map(str::to_owned),
        chip_json: serde_json::json!({"content": content, "type": kind}).to_string(),
        created_at: 0,
    };
    mutation(
        s,
        |memory, _| {
            memory.error = Some(MemoryAlert::Operation(
                "Couldn’t save this echo chip. Your text is still here. Try again.",
            ))
        },
        move |handle| async move { handle.upsert_echo_chip(scope, chip).await },
        move |memory, _| {
            if memory.chip_content.text == submitted && memory.chip_kind == kind {
                memory.chip_content = TextEdit::default();
            }
            memory.status = Some(Cow::Borrowed("Echo chip added."));
        },
    );
}

fn can_rebuild(s: &State, version: u64) -> bool {
    s.interactive()
        && s.memory.mode == ScopeMode::Legacy
        && s.memory.version == version
        && !s.memory.loading
        && s.memory.summary_edit.target.is_none()
        && summary_active(s)
        && s.memory
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.scope == MemoryScope::default())
}

fn ask_rebuild(s: &mut State, action: DailyAction, version: u64) {
    if can_rebuild(s, version) && s.memory.confirmation.is_none() {
        s.memory.confirmation_generation = s.memory.confirmation_generation.wrapping_add(1);
        s.memory.confirmation = Some(Confirmation::Rebuild { action, version });
    }
}

fn rebuild(s: &mut State, action: DailyAction, version: u64) {
    if !can_rebuild(s, version) {
        return;
    }
    let range = match action {
        DailyAction::RebuildToday => SummaryRange::Today,
        DailyAction::EnsureYesterday => SummaryRange::Yesterday,
    };
    let cancellation = StoryCancellation::default();
    s.memory.rebuild = Some(cancellation.clone());
    mutation(
        s,
        |memory, error| {
            let message = match error {
                StoryError::Cancelled => {
                    memory.status = Some(Cow::Borrowed("Rebuild stopped."));
                    return;
                }
                StoryError::ProviderUnavailable => {
                    "Select a chat provider and model before rebuilding summaries."
                }
                StoryError::Stale => "Chats or summaries changed. Refresh memory and try again.",
                _ => "Couldn’t rebuild the summary. Check your provider and try again.",
            };
            memory.error = Some(MemoryAlert::Operation(message));
        },
        move |handle| async move {
            handle
                .rebuild_summaries(MemoryScope::default(), range, cancellation)
                .await
        },
        move |memory, result| {
            // An updated day means another block, not an overwritten summary.
            let added = result.created != 0 || result.updated != 0;
            let status = match (action, added) {
                (DailyAction::RebuildToday, true) => "Added a global summary for today.",
                (DailyAction::EnsureYesterday, true) => "Added a global summary for yesterday.",
                (DailyAction::RebuildToday, false) => "No new today summary.",
                (DailyAction::EnsureYesterday, false) => "No new yesterday summary.",
            };
            memory.status = Some(if result.pruned == 0 {
                Cow::Borrowed(status)
            } else {
                Cow::Owned(format!(
                    "{status} Older global summaries removed: {}.",
                    result.pruned
                ))
            });
        },
    );
}

fn ask_delete(s: &mut State, kind: RowKind, id: String, scope: MemoryScope, origin: String) {
    if s.memory.writing.is_some() || s.memory.snapshot.is_none() {
        return;
    }
    let Some(source) = Source::current(s) else {
        return;
    };
    if s.memory.source.as_ref() == Some(&source) {
        let day = if matches!(kind, RowKind::Summary) {
            s.memory
                .snapshot
                .as_ref()
                .and_then(|snapshot| {
                    snapshot
                        .summaries
                        .iter()
                        .find(|summary| summary.id == id)
                        .map(|summary| summary.day.as_str())
                })
                .filter(|day| valid_summary_day(day))
                .map(str::to_owned)
        } else {
            None
        };
        s.memory.confirmation_generation = s.memory.confirmation_generation.wrapping_add(1);
        s.memory.confirmation = Some(Confirmation::Delete(Deletion {
            kind,
            id,
            day,
            scope,
            source,
            scope_revision: s.memory.scope_revision,
            origin,
        }));
    }
}

fn confirm(s: &mut State, generation: u64) {
    if generation != s.memory.confirmation_generation {
        return;
    }
    let target = match s.memory.confirmation.take() {
        Some(Confirmation::Delete(target)) => target,
        Some(Confirmation::Rebuild { action, version }) => return rebuild(s, action, version),
        None => return,
    };
    if target.scope_revision != s.memory.scope_revision
        || Source::current(s).as_ref() != Some(&target.source)
    {
        return;
    }
    let kind = target.kind;
    let id = target.id;
    let day = target.day;
    let scope = target.scope;
    mutation(
        s,
        |memory, _| {
            memory.error = Some(MemoryAlert::Operation(
                "Couldn’t delete this memory. Your saved memories haven’t changed. Try again.",
            ))
        },
        move |handle| async move {
            match kind {
                RowKind::Journal => handle.delete_journal(scope, &id).await,
                RowKind::Summary => handle.delete_summary(scope, &id).await,
                RowKind::Chip => handle.delete_echo_chip(scope, &id).await,
            }
        },
        move |memory, changed| {
            memory.status = Some(match (day.as_deref(), changed) {
                (Some(day), true) => Cow::Owned(format!("Deleted summary for {day}.")),
                (Some(day), false) => Cow::Owned(format!("Summary for {day} was already gone.")),
                (None, true) => Cow::Borrowed("Memory deleted."),
                (None, false) => Cow::Borrowed("This memory was already removed."),
            });
        },
    );
}

fn section_title(t: &theme::Theme, title: &str) -> El {
    text(title)
        .role("heading")
        .level(2)
        .font(t.kit.ty.body_medium)
        .color(t.text)
        .wrap()
}

fn choice(
    s: &State,
    key: &str,
    label: &str,
    selected: bool,
    press: impl Fn(&mut State) + 'static,
) -> El {
    theme::button(&s.theme, key, label, press)
        .focus_selected(selected)
        .border(
            if selected { 2.0 } else { 1.0 },
            if selected {
                s.theme.accent
            } else {
                s.theme.border
            },
        )
}

fn kind_choices(s: &State, filter: bool) -> El {
    let mut first = row().w_full().gap(8.0);
    let mut second = row().w_full().gap(8.0);
    if filter {
        first = first.child(
            choice(
                s,
                "memory-filter-all",
                "All",
                s.memory.filter.is_none(),
                |s| s.memory.filter = None,
            )
            .grow(1.0),
        );
    }
    for (kind, label) in [
        (JournalKind::Note, "Note"),
        (JournalKind::Dream, "Dream"),
        (JournalKind::Milestone, "Milestone"),
        (JournalKind::Summary, "Summary"),
    ] {
        let key = format!(
            "memory-{}-{}",
            if filter { "filter" } else { "kind" },
            kind.as_str()
        );
        let selected = if filter {
            s.memory.filter == Some(kind)
        } else {
            s.memory.journal_kind == kind
        };
        let control = choice(s, &key, label, selected, move |s| {
            if filter {
                s.memory.filter = Some(kind);
            } else {
                s.memory.journal_kind = kind;
            }
        })
        .grow(1.0);
        if matches!(kind, JournalKind::Note | JournalKind::Dream) {
            first = first.child(control);
        } else {
            second = second.child(control);
        }
    }
    col().w_full().gap(8.0).child(first).child(second)
}

fn owner_label(scope: &MemoryScope) -> String {
    match (scope.character_id(), scope.universe_id()) {
        (None, None) => "Legacy shared memory".into(),
        (None, Some(universe)) => format!("Legacy memory · {universe}"),
        (Some(_), None) => "All character universes".into(),
        (Some(_), Some(universe)) => format!("Universe: {universe}"),
    }
}

fn memory_row(
    s: &State,
    kind: RowKind,
    id: &str,
    content: &str,
    subtitle: &str,
    scope: MemoryScope,
) -> El {
    let t = &s.theme;
    let stem = match kind {
        RowKind::Journal => "journal",
        RowKind::Summary => "summary",
        RowKind::Chip => "chip",
    };
    let row_key = format!("memory-{stem}-row-{id}");
    let delete_key = format!("memory-{stem}-delete-{id}");
    let origin = delete_key.clone();
    let delete_id = id.to_owned();
    let label = owner_label(&scope);
    let editing = kind == RowKind::Summary && s.memory.summary_edit.target.is_some();
    let disabled = s.memory.writing.is_some() || editing;
    let delete = theme::button(t, &delete_key, "Delete", move |s| {
        ask_delete(s, kind, delete_id.clone(), scope.clone(), origin.clone())
    })
    .disabled(disabled);
    let actions = if kind == RowKind::Summary {
        let version = s.memory.version;
        let edit_key = format!("memory-summary-edit-{id}");
        let id = id.to_owned();
        row()
            .key(format!("memory-summary-actions-{version}"))
            .w_full()
            .min_w(0.)
            .flex_wrap()
            .gap(8.)
            .child(
                theme::tx_button(t, &edit_key, "Edit", move |s, tx| {
                    start_summary_edit(s, tx, &id, version);
                })
                .disabled(disabled),
            )
            .child(delete)
    } else {
        delete
    };
    col()
        .key(row_key)
        .role("article")
        .w_full()
        .padding(16.0)
        .gap(8.0)
        .radius(12.0)
        .fill(t.surface)
        .border(1.0, t.border)
        .child(text(content).font(t.kit.ty.body).color(t.text).wrap())
        .child(theme::hint(t, subtitle))
        .child(theme::hint(t, &label))
        .child(actions)
}

fn journal_view(s: &State, snapshot: Option<&Snapshot>) -> El {
    let t = &s.theme;
    let active = s.memory.searching();
    let input = TextInput::new(&s.memory.query)
        .label("Search journal")
        .width(None)
        .on_edit(|s: &mut State| &mut s.memory.query)
        .on_change(query_changed)
        .build(&t.kit)
        .key("memory-search")
        .min_h(48.0);
    // A held press must not follow a newer query or outlive admission. Keep
    // the editor outside that keyed lifetime so typing and IME focus survive.
    let phase = if active {
        "active"
    } else if s.memory.scheduled.is_some() {
        "scheduled"
    } else {
        "idle"
    };
    let submit = el()
        .key(format!("journal-submit-{}-{phase}", s.memory.version))
        .child(
            theme::tx_button(
                t,
                "memory-search-submit",
                if active { "Searching…" } else { "Search" },
                submit_search,
            )
            .preserve_focus_on_press(true)
            .disabled(active),
        );
    let mut body = col()
        .w_full()
        .gap(16.0)
        .child(section_title(t, "Journal"))
        .child(theme::hint(
            t,
            "Find a note, dream, milestone or summary in this scope.",
        ))
        .child(
            Field::new()
                .label("Search journal")
                .control(input)
                .build(&t.kit)
                .key("memory-search-field")
                .gap(16.0),
        )
        .child(submit);
    let Some(snapshot) = snapshot else {
        return body;
    };
    body = body.child(kind_choices(s, true));
    let mut any = false;
    for entry in s.memory.visible_journal(Some(snapshot)) {
        any = true;
        // Runtime-returned owners are validated, not reconstructed from the active selection.
        if let Ok(scope) =
            MemoryScope::new(entry.character_id.as_deref(), entry.universe_id.as_deref())
        {
            body = body.child(memory_row(
                s,
                RowKind::Journal,
                &entry.id,
                &entry.content,
                &entry.kind,
                scope,
            ));
        }
    }
    if !any
        && snapshot.query == s.memory.query.text.trim()
        && !s.memory.loading
        && s.memory.error.is_none()
    {
        body = body
            .child(theme::hint(t, "No journal entries in this scope.").key("memory-journal-empty"));
    }
    if snapshot.journal.truncated {
        body = body.child(theme::hint(
            t,
            "This search reached its scan limit. Try a more specific phrase.",
        ));
    }
    body.child(section_title(t, "New journal entry"))
        .child(theme::area(t, "memory-journal-content", "New journal entry", &s.memory.journal_content, |s| &mut s.memory.journal_content))
        .child(kind_choices(s, false))
        .child(theme::primary(t, "memory-journal-save", "Append journal entry", append_journal).disabled(s.memory.writing.is_some()))
        .child(theme::hint(t, "Journal entries are append-only. Corrections are new entries; deletion always asks first."))
}

fn alert(t: &theme::Theme, key: &str, message: &str) -> El {
    text(message)
        .key(key)
        .role("alert")
        .font(t.kit.ty.body)
        .color(t.danger)
        .wrap()
}

fn summary_alert(t: &theme::Theme, key: &str, message: &str) -> El {
    // An alert grows an already mounted editor. Reveal its new bounds without
    // moving keyboard focus or remounting either text field.
    alert(t, key, message)
        .on_mount(|_: &mut State, tx| tx.scroll_into_view("memory-summary-editor"))
}

fn summary_editor(s: &State, target: &SummaryTarget, latest: Option<&StoredSummary>) -> El {
    let t = &s.theme;
    let editor = &s.memory.summary_edit;
    let busy = s.memory.writing.is_some();
    let version = s.memory.version;
    let (day, content) = editor.draft.revision();
    // Only the actions change identity on a keystroke or a new saved version.
    // The fields keep their cursor, selection and IME for this opening.
    let mut actions = col()
        .key(format!("memory-edit-actions-{version}-{day}-{content}"))
        .w_full()
        .min_w(0.)
        .gap(8.);
    let mut body = col()
        .key("memory-summary-editor")
        .role("group")
        .w_full()
        .min_w(0.)
        .padding(16.)
        .gap(12.)
        .radius(12.)
        .fill(t.surface)
        .border(1., t.border)
        .child(section_title(t, "Edit daily summary"))
        .child(theme::hint(t, &owner_label(&target.owner)));
    if !busy
        && target.state == SummaryState::Changed
        && let Some(latest) = latest
    {
        body = body
            .child(summary_alert(
                t,
                "memory-summary-edit-conflict",
                "This summary changed. Compare both versions before saving.",
            ))
            .child(theme::hint(t, &format!("Saved version · {}", latest.day)))
            .child(
                text(&latest.content)
                    .font(t.kit.ty.body)
                    .color(t.text)
                    .wrap(),
            );
        actions = actions.child(theme::tx_button(
            t,
            "memory-summary-edit-keep",
            "Use my draft",
            move |s, tx| {
                keep_summary_draft(s, tx, version);
            },
        ));
    } else if !busy && target.state == SummaryState::Missing {
        body = body.child(summary_alert(
            t,
            "memory-summary-edit-missing",
            "This summary is no longer available. Copy your draft before cancelling.",
        ));
        actions = actions.child(theme::tx_button(
            t,
            "memory-summary-edit-copy",
            "Copy draft",
            |s, tx| {
                let draft = &s.memory.summary_edit.draft;
                tx.copy(format!("{}\n{}", draft.day.text, draft.content.text));
            },
        ));
    } else if let Some(error) = target.error {
        body = body.child(summary_alert(t, "memory-summary-edit-error", error));
    }
    let save_key = "memory-summary-edit-save";
    let save = if !busy && target.dirty && target.state == SummaryState::Current {
        theme::primary(t, save_key, "Save changes", save_summary_edit)
    } else {
        theme::button(t, save_key, "Save changes", save_summary_edit).disabled(true)
    };
    let buttons = row()
        .w_full()
        .min_w(0.)
        .flex_wrap()
        .gap(8.)
        .child(
            theme::tx_button(
                t,
                "memory-summary-edit-cancel",
                "Cancel",
                cancel_summary_edit,
            )
            .disabled(busy),
        )
        .child(save);
    body = body
        .child(theme::field_changed(
            t,
            "memory-summary-edit-day",
            "Day (YYYY-MM-DD)",
            &editor.draft.day,
            |s| &mut s.memory.summary_edit.draft.day,
            summary_edit_changed,
        ))
        .child(theme::area_changed(
            t,
            "memory-summary-edit-content",
            "Your draft",
            &editor.draft.content,
            |s| &mut s.memory.summary_edit.draft.content,
            4,
            summary_edit_changed,
        ))
        .child(actions.child(buttons));
    col()
        .key(format!(
            "memory-edit-{}-{}",
            s.memory.scope_revision, editor.generation
        ))
        .role("article")
        .w_full()
        .min_w(0.)
        .child(body)
}

fn summaries_view(s: &State, snapshot: &Snapshot) -> El {
    let t = &s.theme;
    let editing = s.memory.summary_edit.target.as_ref();
    let mut body = col()
        .w_full()
        .gap(16.0)
        .child(section_title(t, "Daily summaries"));
    if s.memory.mode == ScopeMode::Legacy
        && editing.is_none()
        && snapshot.scope == MemoryScope::default()
    {
        let version = s.memory.version;
        let mut actions = row()
            .key(format!("memory-rebuild-actions-{version}"))
            .w_full()
            .min_w(0.)
            .flex_wrap()
            .gap(8.);
        for (action, label) in [
            (DailyAction::RebuildToday, "Rebuild Today"),
            (DailyAction::EnsureYesterday, "Ensure Yesterday"),
        ] {
            actions = actions.child(
                theme::wrapping_button(t, action.key(), label, false, move |s| {
                    ask_rebuild(s, action, version)
                })
                .disabled(s.memory.writing.is_some() || s.memory.loading)
                .grow(1.),
            );
        }
        body = body.child(actions);
    }
    // Removed or evicted rows have no slot left in the list. The user's draft
    // must still be reachable, without ever converting it into a new summary.
    if let Some(target) = editing.filter(|edit| edit.state == SummaryState::Missing) {
        body = body.child(summary_editor(s, target, None));
    } else if snapshot.summaries.is_empty() && s.memory.error.is_none() && !s.memory.loading {
        body =
            body.child(theme::hint(t, "No summaries in this scope.").key("memory-summary-empty"));
    }
    for summary in &snapshot.summaries {
        if let Some(target) = editing
            .filter(|edit| edit.state != SummaryState::Missing && edit.original.id == summary.id)
        {
            body = body.child(summary_editor(s, target, Some(summary)));
        } else if let Ok(scope) = MemoryScope::new(
            summary.character_id.as_deref(),
            summary.universe_id.as_deref(),
        ) {
            body = body.child(memory_row(
                s,
                RowKind::Summary,
                &summary.id,
                &summary.content,
                &summary.day,
                scope,
            ));
        }
    }
    if editing.is_some() {
        return body;
    }
    body.child(section_title(t, "Write a summary"))
        .child(theme::hint(
            t,
            "Save your own daily summary. This doesn’t run a generation job.",
        ))
        .child(theme::field(
            t,
            "memory-summary-day",
            "Day (YYYY-MM-DD)",
            &s.memory.new_summary.day,
            |s| &mut s.memory.new_summary.day,
        ))
        .child(theme::area(
            t,
            "memory-summary-content",
            "Summary",
            &s.memory.new_summary.content,
            |s| &mut s.memory.new_summary.content,
        ))
        .child(
            theme::primary(t, "memory-summary-save", "Save summary", save_summary)
                .disabled(s.memory.writing.is_some()),
        )
}

fn chips_view(s: &State, snapshot: Option<&Snapshot>) -> El {
    let t = &s.theme;
    let mut body = col()
        .w_full()
        .gap(16.0)
        .child(section_title(t, "Echo chips"));
    let character = snapshot.and_then(|snapshot| snapshot.scope.character_id());
    if let Some(snapshot) = snapshot {
        if character.is_none() {
            return body.child(theme::hint(
                t,
                "Select a character scope to read or add echo chips.",
            ));
        }
        if snapshot.chips.is_empty() && s.memory.error.is_none() && !s.memory.loading {
            body =
                body.child(theme::hint(t, "No echo chips in this scope.").key("memory-chip-empty"));
        }
        for chip in &snapshot.chips {
            let document = serde_json::from_str::<serde_json::Value>(&chip.chip_json).ok();
            let content = document
                .as_ref()
                .and_then(|document| document.get("content"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&chip.chip_json);
            let kind = document
                .as_ref()
                .and_then(|document| document.get("type"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("Echo chip");
            if let Ok(scope) =
                MemoryScope::new(Some(&chip.character_id), chip.universe_id.as_deref())
            {
                body = body.child(memory_row(s, RowKind::Chip, &chip.id, content, kind, scope));
            }
        }
    }
    let mut kinds = row().w_full().gap(8.0);
    for (kind, label) in [
        ("note", "Note"),
        ("mood", "Mood"),
        ("preference", "Preference"),
    ] {
        kinds = kinds.child(choice(
            s,
            &format!("memory-chip-type-{kind}"),
            label,
            s.memory.chip_kind == kind,
            move |s| s.memory.chip_kind = kind,
        ));
    }
    body.child(section_title(t, "New echo chip"))
        .child(theme::hint(
            t,
            "A small memory you choose to keep. Nothing is generated automatically.",
        ))
        .child(theme::field(
            t,
            "memory-chip-content",
            "Echo chip",
            &s.memory.chip_content,
            |s| &mut s.memory.chip_content,
        ))
        .child(kinds)
        .child(
            theme::primary(t, "memory-chip-save", "Add echo chip", save_chip)
                .disabled(character.is_none() || s.memory.writing.is_some()),
        )
}

fn recall_view(s: &State, snapshot: Option<&Snapshot>) -> El {
    let t = &s.theme;
    let mut body = col().w_full().gap(16.0).child(section_title(t, "Recall"));
    match snapshot.map(|snapshot| &snapshot.recall) {
        None => body,
        Some(RetrievalResult::Unavailable) => body
            .child(theme::hint(t, "Semantic recall isn’t available without an embedding backend. Your journal is still searchable.").key("memory-recall-unavailable"))
            .child(theme::button(t, "memory-open-journal", "Search the journal", |s| s.memory.select_section(Section::Journal))),
        Some(RetrievalResult::Available(entries)) => {
            if entries.is_empty() {
                body = body.child(theme::hint(t, "No retrieved memories.").key("memory-recall-empty"));
            }
            for entry in entries {
                body = body.child(col().w_full().gap(8.0).padding(16.0).radius(12.0).fill(t.surface)
                    .child(text(&entry.content).font(t.kit.ty.body).color(t.text).wrap())
                    .child(theme::hint(t, &entry.kind)));
            }
            body
        }
    }
}

fn confirmation(s: &State, target: &Confirmation, height: f32) -> El {
    let t = &s.theme;
    let generation = s.memory.confirmation_generation;
    let dismiss = move |s: &mut State, _: &mut Tx| {
        if s.memory.confirmation_generation == generation {
            s.memory.confirmation = None;
        }
    };
    let dialog = col()
        .role("dialog")
        .w_full()
        .max_w(480.)
        .min_h(0.)
        .max_h((height - 32.).max(48.))
        .padding(20.)
        .gap(16.)
        .radius(16.)
        .fill(t.surface)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .modal_tx(true, dismiss)
        .on_escape(dismiss)
        .key_layer(move |s: &mut State, event, tx| {
            if !matches!(event.key, rune::Key::BrowserBack) {
                return false;
            }
            if !tx.key_repeat() {
                dismiss(s, tx);
            }
            true
        })
        .on_back_gesture(move |s: &mut State, event, tx| {
            if matches!(event, rune::BackGestureEvent::Committed) {
                dismiss(s, tx);
            }
            true
        });
    let (dialog, cancel_key, confirm_key, label) = match target {
        Confirmation::Delete(target) => {
            let warning = match target.day.as_deref() {
                Some(day) => Cow::Owned(format!(
                    "Delete the summary for {day}? This cannot be undone."
                )),
                None => Cow::Borrowed(
                    "This permanently removes the selected memory. Other memories won’t be changed.",
                ),
            };
            let title = target.kind.title();
            let dialog = dialog
                .key("memory-confirm-delete")
                .label(title)
                .focus_return(target.origin.clone())
                .child(section_title(t, title))
                .child(theme::hint(t, warning.as_ref()))
                .child(theme::hint(t, &owner_label(&target.scope)));
            (
                dialog,
                "memory-delete-cancel",
                "memory-delete-confirm",
                "Delete",
            )
        }
        Confirmation::Rebuild { action, .. } => {
            let (title, warning) = match action {
                DailyAction::RebuildToday => (
                    "Rebuild Today?",
                    "Adds a new summary for today’s activity without replacing existing ones. Retention may remove older global summaries.",
                ),
                DailyAction::EnsureYesterday => (
                    "Ensure Yesterday?",
                    "Adds a summary only if yesterday has activity and no global summary. No older summaries are removed.",
                ),
            };
            let dialog = dialog
                 .key("memory-rebuild-dialog")
                 .label(title)
                 .focus_return(action.key())
                 .child(section_title(t, title).w_full().min_w(0.).wrap_anywhere())
                 .child(theme::hint(t, "Uses the local day and selected chat provider and model when the job starts. Only chats with no character and no universe are sent. Global summaries are visible to all characters.").w_full().min_w(0.).wrap_anywhere())
                 .child(theme::hint(t, warning).w_full().min_w(0.).wrap_anywhere());
            (
                dialog,
                "memory-rebuild-dismiss",
                "memory-rebuild-confirm",
                "Confirm",
            )
        }
    };
    // The same choice can be dismissed and reopened during a single held press.
    let actions = row()
        .key(format!("memory-confirm-actions-{generation}"))
        .w_full()
        .min_w(0.)
        .flex_wrap()
        .gap(8.)
        .child(theme::tx_button(t, cancel_key, "Cancel", dismiss))
        .child(theme::wrapping_button(
            t,
            confirm_key,
            label,
            true,
            move |s| confirm(s, generation),
        ));
    el().key("memory-confirm-backdrop")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(16.0)
        .center()
        .fill(rune::Color::BLACK.alpha(0.35))
        .child(dialog.child(actions))
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = &s.theme;
    // A selection changed elsewhere must never paint the outgoing snapshot, even
    // before the shell has delivered that selection's refresh notification.
    let coherent = Source::current(s).as_ref() == s.memory.source.as_ref();
    let snapshot = if coherent {
        s.memory.snapshot.as_ref()
    } else {
        None
    };
    let header = row()
        .w_full()
        .gap(16.0)
        .center_y()
        .child(theme::back(t))
        .child(theme::title(t, "Memory"));
    let mut scope_controls = col().w_full().gap(16.0)
        .child(theme::hint(t, "Memories stay in the selected character and universe. Legacy memory is a separate, explicit scope."));
    let mut scopes = col().w_full().gap(8.0);
    for (mode, key, label) in [
        (ScopeMode::Conversation, "conversation", "Conversation"),
        (ScopeMode::Character, "character", "Character"),
        (ScopeMode::Legacy, "legacy", "Legacy"),
    ] {
        scopes = scopes.child(
            choice(
                s,
                &format!("memory-scope-{key}"),
                label,
                s.memory.mode == mode,
                move |s| set_scope(s, mode),
            )
            .disabled(mode != ScopeMode::Legacy && s.card_id.is_empty()),
        );
    }
    scope_controls = scope_controls.child(scopes);
    if let Some(snapshot) = snapshot {
        let character = if s.memory.mode == ScopeMode::Legacy {
            "Legacy memory"
        } else {
            &s.card_name
        };
        scope_controls = scope_controls.child(theme::hint(
            t,
            &format!("{character} · {}", owner_label(&snapshot.scope)),
        ));
    }
    let mut first_tabs = row().w_full().gap(8.0);
    let mut second_tabs = row().w_full().gap(8.0);
    for (section, key, label) in [
        (Section::Journal, "journal", "Journal"),
        (Section::Summaries, "summaries", "Summaries"),
        (Section::Chips, "chips", "Chips"),
        (Section::Recall, "recall", "Recall"),
    ] {
        let control = choice(
            s,
            &format!("memory-tab-{key}"),
            label,
            s.memory.section == section,
            move |s| s.memory.select_section(section),
        )
        .grow(1.0);
        if matches!(section, Section::Journal | Section::Summaries) {
            first_tabs = first_tabs.child(control);
        } else {
            second_tabs = second_tabs.child(control);
        }
    }
    let tabs = col().w_full().gap(8.0).child(first_tabs).child(second_tabs);
    let mut body = col()
        .w_full()
        .gap(16.0)
        .child(scope_controls)
        .child(tabs)
        .child(theme::button(
            t,
            "memory-refresh",
            "Refresh memory",
            refresh,
        ));
    if s.memory.loading && coherent {
        body = body.child(
            theme::hint(t, "Loading memory…")
                .key("memory-loading")
                .role("status"),
        );
    }
    if let Some(write) = s.memory.writing {
        if s.memory.rebuild.is_some() {
            // Keep Stop reachable across tabs and a same-owner MemoryChanged refresh.
            body = body.child(
                col()
                    .key(format!("memory-rebuild-job-{write}"))
                    .w_full()
                    .gap(8.)
                    .child(
                        theme::hint(t, "Rebuilding a global summary…")
                            .key("memory-rebuild-progress")
                            .role("status"),
                    )
                    .child(theme::button(
                        t,
                        "memory-rebuild-cancel",
                        "Stop",
                        move |s| {
                            if s.memory.writing == Some(write)
                                && let Some(token) = &s.memory.rebuild
                            {
                                // The runtime receipt distinguishes cancellation from a commit that won the race.
                                token.cancel();
                            }
                        },
                    )),
            );
        } else {
            body = body.child(
                theme::hint(t, "Saving your change…")
                    .key("memory-saving")
                    .role("status"),
            );
        }
    }
    if coherent {
        if let Some(MemoryAlert::Validation(error) | MemoryAlert::Operation(error)) = s.memory.error
        {
            // Restoring the scope label moves Refresh into the outgoing alert's bounds.
            body = body.child(alert(t, "memory-error", error).transition(rune::Transition::none()));
        }
        if let Some(status) = s.memory.status.as_deref().filter(|_| snapshot.is_some()) {
            body = body.child(theme::hint(t, status).key("memory-status").role("status"));
        }
    }
    if s.card_id.is_empty() && s.memory.mode != ScopeMode::Legacy {
        body = body
            .child(theme::hint(
                t,
                "Select a character to explore their memories.",
            ))
            .child(theme::primary(
                t,
                "memory-choose-character",
                "Choose a character",
                |s| s.navigate(Screen::Cards),
            ));
    } else if !coherent {
        body = body.child(theme::hint(
            t,
            "The selected character has changed. Refresh to load their memories.",
        ));
    } else {
        body = match (s.memory.section, snapshot) {
            (Section::Journal, _) if snapshot.is_some() || s.memory.journal_retry => {
                body.child(journal_view(s, snapshot).key("memory-journal-body"))
            }
            (Section::Summaries, Some(loaded)) => {
                body.child(summaries_view(s, loaded).key("memory-summaries-body"))
            }
            (Section::Chips, Some(_)) => {
                body.child(chips_view(s, snapshot).key("memory-chips-body"))
            }
            (Section::Recall, Some(_)) => {
                body.child(recall_view(s, snapshot).key("memory-recall-body"))
            }
            _ => body,
        };
    }
    let mut root = el().key("memory-page").w_full().h_full().fill(t.bg).child(
        col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .padding(16.0)
            .gap(16.0)
            .child(header)
            .child(
                col()
                    .key("memory-scroll")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(body),
            ),
    );
    let [top, right, bottom, left] = cx.safe_area();
    if let Some(target) = s
        .memory
        .confirmation
        .as_ref()
        .filter(|target| match target {
            Confirmation::Delete(target) => {
                coherent && s.memory.source.as_ref() == Some(&target.source)
            }
            Confirmation::Rebuild { version, .. } => can_rebuild(s, *version),
        })
    {
        let mut height = cx.window_size().1;
        if s.mobile {
            height -= top + bottom.max(cx.keyboard_inset());
        }
        root = root.child(confirmation(s, target, height));
    }
    if !s.mobile {
        return root;
    }
    el().w_full().h_full().fill(t.bg).child(
        el().pin(
            Some(left),
            Some(top),
            Some(right),
            Some(bottom.max(cx.keyboard_inset())),
        )
        .child(root),
    )
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use anima_runtime::{ProfilePaths, Runtime};
    use serde_json::json;
    use std::time::Duration;

    async fn source(handle: &RuntimeHandle, character: &str, universe: &str) -> Source {
        let session = handle
            .create_session_with_metadata(
                character,
                json!({
                    "characterId": character, "universeId": universe,
                }),
            )
            .await
            .unwrap();
        Source {
            character: character.into(),
            session: session.id,
            mode: ScopeMode::Conversation,
        }
    }

    fn settle(ui: &mut rune::Runtime<State>) {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while ui.state.memory.loading || ui.state.memory.writing.is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "memory operation did not finish"
            );
            std::thread::yield_now();
            ui.frame(1.0 / 60.0);
        }
    }

    mod journal_admission {
        use super::*;
        use anima_core::settings::CardsSettings;
        use rune::rune_json::Value;
        use rune::{Key, KeyEvent};

        mod capture {
            use crate as anima_app;
            include!("../tests/support/capture.rs");
        }

        type Ui = rune::Runtime<State>;
        const FIELD: &str = "memory-search";
        const SEARCH: &str = "memory-search-submit";

        const HIKE: &str = "milestone hike";
        const TEA: &str = "milk tea";

        struct Rows {
            hike: String,
            tea: String,
        }

        fn page(phone: bool) -> (tempfile::TempDir, Ui, Rows) {
            let directory = tempfile::tempdir().unwrap();
            let profile = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
            let handle = profile.handle();
            // Seed before subscribing: no setup invalidation can race the held read.
            let rows = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let card = handle
                        .create_card("Aria", r#"{"name":"Aria"}"#.into())
                        .await
                        .unwrap();
                    let scope = MemoryScope::new(Some(&card.id), None).unwrap();
                    handle
                        .update::<CardsSettings>(move |c| c.active_card_id = card.id)
                        .await
                        .unwrap();
                    let append = |note: &str| {
                        handle.append_journal(scope.clone(), JournalKind::Note, note.into(), None)
                    };
                    Rows {
                        hike: format!("memory-journal-row-{}", append(HIKE).await.unwrap()),
                        tea: format!("memory-journal-row-{}", append(TEA).await.unwrap()),
                    }
                });
            let size = if phone { (320., 844.) } else { (960., 1150.) };
            let mut ui = crate::test_app_with_runtime("memory", size, profile)
                .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.));
            if phone {
                ui.update(|s, _| s.mobile = true);
                ui.set_safe_area([24., 0., 12., 0.]);
                ui.set_keyboard_inset(240.);
            }
            ui.frame(0.);
            settle(&mut ui);
            assert_row(&ui, &rows.hike, HIKE);
            assert_row(&ui, &rows.tea, TEA);
            (directory, ui, rows)
        }

        fn type_query(ui: &mut Ui, text: &str) {
            ui.update(|_, tx| {
                tx.scroll_into_view(FIELD);
                tx.focus_in(FIELD, "input", true);
            });
            ui.frame(0.);
            ui.key(KeyEvent::from(Key::End));
            ui.key(KeyEvent::from(Key::Text(text.into())));
            ui.frame(0.);
        }

        // Hold only the tasks admitted during the interaction. No fake search,
        // sleep or shared database lock: driving the executor runs the real read.
        fn hold(ui: &mut Ui, interact: impl FnOnce(&mut Ui)) -> tokio::runtime::Runtime {
            let gate = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let owner = ui.state.executor.clone();
            ui.update(|s, _| s.executor = gate.handle().clone());
            interact(ui);
            ui.update(|s, _| s.executor = owner);
            gate
        }

        fn finish(ui: &mut Ui, gate: tokio::runtime::Runtime) {
            gate.block_on(async {
                tokio::time::timeout(Duration::from_secs(3), async {
                    while gate.metrics().num_alive_tasks() != 0 {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .unwrap();
            });
            ui.frame(0.);
        }

        fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
            if tree.get("key").and_then(Value::as_str) == Some(key) {
                return Some(tree);
            }
            tree.get("children")?
                .as_array()?
                .iter()
                .find_map(|child| node(child, key))
        }

        fn named(tree: &Value, text: &str) -> bool {
            tree.get("name").and_then(Value::as_str) == Some(text)
                || tree
                    .get("children")
                    .and_then(Value::as_array)
                    .is_some_and(|children| children.iter().any(|child| named(child, text)))
        }

        fn assert_row(ui: &Ui, key: &str, note: &str) {
            assert_article(ui, key, note, false);
        }

        fn assert_article(ui: &Ui, key: &str, note: &str, visible: bool) {
            let tree = ui.accessibility_json();
            let row = node(&tree, key).unwrap_or_else(|| panic!("missing {key}"));
            assert!(named(row, note), "missing {note} in {key}");
            let elements = ui.elements();
            let article = elements
                .iter()
                .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(key))
                .unwrap();
            let text = elements
                .iter()
                .find(|e| {
                    !e.exiting
                        && !e.flying
                        && e.path.starts_with(&article.path)
                        && e.text.as_deref() == Some(note)
                })
                .unwrap_or_else(|| panic!("missing rendered {note} inside {key}"));
            if visible {
                let [_, top, _, height] = elements
                    .iter()
                    .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some("memory-scroll"))
                    .unwrap()
                    .rect;
                let [_, y, w, h] = text.rect;
                assert!(
                    text.opacity > 0.
                        && !text.text_cut
                        && w > 0.
                        && h > 0.
                        && text.visible[2] >= w - 0.5
                        && text.visible[3] >= h - 0.5
                        && y >= top - 0.5
                        && y + h <= top + height + 0.5
                        && (!ui.state.mobile || y + h <= 844. - 240.),
                    "clipped {note} in {key}"
                );
            }
        }

        fn reveal_row(ui: &mut Ui, key: &str, note: &str) {
            ui.update(|_, tx| tx.scroll_into_view(key.to_owned()));
            ui.frame(0.);
            ui.settle_all();
            ui.frame(0.);
            assert_article(ui, key, note, true);
        }

        fn assert_absent(ui: &Ui, key: &str, note: &str) {
            let tree = ui.accessibility_json();
            assert!(node(&tree, key).is_none() && !named(&tree, note));
            assert!(
                !ui.elements().iter().any(|e| {
                    !e.exiting
                        && !e.flying
                        && (e.key.as_deref() == Some(key) || e.text.as_deref() == Some(note))
                }),
                "stale row {key}"
            );
        }

        fn state(node: &Value, name: &str) -> bool {
            node.get("states")
                .and_then(Value::as_array)
                .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(name)))
        }

        fn assert_query(ui: &Ui, query: &str, active: bool) {
            let tree = ui.accessibility_json();
            let submit = node(&tree, SEARCH).unwrap();
            assert_eq!(
                state(submit, "disabled"),
                active,
                "Search must be disabled only during the active read"
            );
            let input = node(node(&tree, FIELD).unwrap(), "input").unwrap();
            assert!(state(input, "focused") && !state(input, "disabled"));
            assert_eq!(input.get("value").and_then(Value::as_str), Some(query));
            if active {
                assert!(node(&tree, "memory-loading").is_some());
            }
            assert!(node(&tree, "memory-error").is_none());
        }

        #[test]
        fn debounced_search_stays_editable_and_rejects_stale_completions() {
            for phone in [false, true] {
                let (_directory, mut ui, rows) = page(phone);
                reveal_row(&mut ui, &rows.hike, HIKE);
                reveal_row(&mut ui, &rows.tea, TEA);
                let old = hold(&mut ui, |ui| {
                    type_query(ui, "mil");
                    ui.frame(0.299);
                    assert_query(ui, "mil", false);
                    ui.frame(0.002);
                    assert_query(ui, "mil", true);
                });
                assert_eq!(old.metrics().num_alive_tasks(), 1);
                ui.update(|_, tx| tx.scroll_into_view(SEARCH));
                ui.settle_all();
                ui.frame(0.);
                assert_query(&ui, "mil", true);
                let elements = ui.elements();
                assert_eq!(
                    elements
                        .iter()
                        .filter(|e| !e.exiting
                            && !e.flying
                            && e.key.as_deref() == Some("memory-loading"))
                        .count(),
                    1
                );
                let live = |key: &str| {
                    elements
                        .iter()
                        .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(key))
                        .unwrap()
                };
                let [left, top, width, height] = live("memory-scroll").rect;
                if phone {
                    assert!(top >= 24. && top + height <= 844. - 240.);
                }
                for key in [FIELD, SEARCH] {
                    let control = live(key);
                    let [x, y, w, h] = control.rect;
                    assert!(
                        x >= left
                            && x + w <= left + width
                            && y >= top
                            && y + h <= top + height
                            && control.visible[2] >= w - 0.5
                            && control.visible[3] >= h - 0.5
                            && w >= 48.
                            && h >= 48.,
                        "{key} clipped: {:?}",
                        control.visible
                    );
                }
                capture::save(
                    &mut ui,
                    "ANIMA_CJ_CAPTURE_DIR",
                    "memory-page",
                    if phone {
                        "cj1-memory-busy-phone"
                    } else {
                        "cj1-memory-busy-desktop"
                    },
                );

                let cancelled = ui.state.memory.cancellation.clone().unwrap();
                let current = hold(&mut ui, |ui| {
                    // Continue typing without refocusing the field.
                    ui.key(KeyEvent::from(Key::Text("k".into())));
                    ui.frame(0.);
                    assert_query(ui, "milk", false);
                    assert!(matches!(cancelled.check(), Err(MemoryError::Cancelled)));
                    ui.frame(0.301);
                    assert_query(ui, "milk", true);
                });
                finish(&mut ui, old);
                assert_query(&ui, "milk", true);
                assert_row(&ui, &rows.tea, TEA);
                assert_absent(&ui, &rows.hike, HIKE);
                finish(&mut ui, current);
                assert_query(&ui, "milk", false);
                let tree = ui.accessibility_json();
                assert!(node(&tree, "memory-loading").is_none());
                assert_row(&ui, &rows.tea, TEA);
                assert_absent(&ui, &rows.hike, HIKE);
                reveal_row(&mut ui, &rows.tea, TEA);
                assert!(
                    !ui.elements().iter().any(|e| {
                        e.opacity > 0.
                            && (e.key.as_deref() == Some(rows.hike.as_str())
                                || e.text.as_deref() == Some(HIKE))
                    }),
                    "stale journal paint after settling"
                );
                let snapshot = ui.state.memory.snapshot.as_ref().unwrap();
                assert_eq!(snapshot.query, "milk");
                assert_eq!(snapshot.journal.entries.len(), 1);
                assert_eq!(snapshot.journal.entries[0].content, "milk tea");
            }
        }

        #[test]
        fn explicit_search_consumes_the_debounce_and_a_held_press_cannot_repeat_it() {
            let (directory, mut ui, rows) = page(false);
            let first = hold(&mut ui, |ui| {
                type_query(ui, "mil");
                let start = ui.clock();
                ui.click(SEARCH);
                assert!(ui.clock() - start < 0.300);
                assert_query(ui, "mil", true);
                let (x, y) = ui.find(SEARCH).unwrap();
                ui.pointer_down(x, y);
                ui.pointer_up(x, y);
                ui.frame(0.350);
                assert_query(ui, "mil", true);
            });
            assert_eq!(first.metrics().num_alive_tasks(), 1, "duplicate admission");
            finish(&mut ui, first);
            assert_query(&ui, "mil", false);
            type_query(&mut ui, "k");
            // Use the shared strip of the two hit boxes: completion removes
            // the single loading line above the form.
            let bounds = |ui: &Ui| {
                ui.elements()
                    .into_iter()
                    .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(SEARCH))
                    .unwrap()
                    .rect
            };
            let [left, top, width, _] = bounds(&ui);
            let (x, y) = (left + width / 2., top + 5.);
            ui.pointer_move(x, y);
            ui.pointer_down(x, y);
            ui.frame(0.);
            assert!(ui.pressing());
            let second = hold(&mut ui, |ui| {
                ui.frame(0.301);
                assert_query(ui, "milk", true);
            });
            finish(&mut ui, second);
            let [left, top, width, height] = bounds(&ui);
            assert!(x >= left && x < left + width && y >= top && y < top + height);
            let release = hold(&mut ui, |ui| {
                ui.pointer_up(x, y);
                ui.frame(0.);
                assert_query(ui, "milk", false);
            });
            assert_eq!(release.metrics().num_alive_tasks(), 0);
            // A real read failure leaves only the retry editor mounted. A fresh
            // press must still work and the retry must have its own busy fence.
            let paths = ProfilePaths::preview(directory.path()).unwrap();
            let db = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
            let entry = &ui.state.memory.snapshot.as_ref().unwrap().journal.entries[0];
            let (id, created_at) = (entry.id.clone(), entry.created_at);
            db.with_connection(|connection| {
                connection.execute(
                    "update journal_entries set created_at = 'invalid' where id = ?1",
                    [&id],
                )?;
                Ok(())
            })
            .unwrap();
            let deliberate = hold(&mut ui, |ui| ui.click(SEARCH));
            assert_query(&ui, "milk", true);
            finish(&mut ui, deliberate);
            let failed = ui.accessibility_json();
            assert!(node(&failed, "memory-error").is_some());
            assert!(!state(node(&failed, SEARCH).unwrap(), "disabled"));
            assert!(ui.state.memory.snapshot.is_none());
            db.with_connection(|connection| {
                connection.execute(
                    "update journal_entries set created_at = ?1 where id = ?2",
                    anima_store::params![created_at, id],
                )?;
                Ok(())
            })
            .unwrap();
            let retry = hold(&mut ui, |ui| {
                ui.click(SEARCH);
                assert_query(ui, "milk", true);
                let (x, y) = ui.find(SEARCH).unwrap();
                ui.pointer_down(x, y);
                ui.pointer_up(x, y);
                ui.frame(0.350);
            });
            assert_eq!(retry.metrics().num_alive_tasks(), 1);
            finish(&mut ui, retry);
            assert_query(&ui, "milk", false);
            assert_row(&ui, &rows.tea, TEA);
            assert_absent(&ui, &rows.hike, HIKE);
        }

        #[test]
        fn retired_rebuild_receipts_cannot_interrupt_a_new_legacy_job() {
            let (_directory, mut ui, _) = page(false);
            ui.click("memory-scope-legacy");
            settle(&mut ui);
            ui.click("memory-tab-summaries");
            ui.click("memory-rebuild-today");
            assert!(ui.find("memory-rebuild-confirm").is_some());
            // A same-owner invalidation closes unsubmitted consent, not an admitted job.
            ui.update(|s, _| refresh(s));
            settle(&mut ui);
            assert!(node(&ui.accessibility_json(), "memory-rebuild-dialog").is_none());
            for leave_page in [false, true] {
                ui.click("memory-rebuild-today");
                let old = hold(&mut ui, |ui| ui.click("memory-rebuild-confirm"));
                assert!(ui.find("memory-rebuild-cancel").is_some());
                if leave_page {
                    ui.update(|s, _| s.navigate(Screen::Settings));
                    ui.frame(0.);
                    ui.update(|s, _| s.back());
                } else {
                    ui.click("memory-scope-character");
                    settle(&mut ui);
                    ui.click("memory-scope-legacy");
                }
                settle(&mut ui);
                ui.click("memory-rebuild-yesterday");
                let current = hold(&mut ui, |ui| ui.click("memory-rebuild-confirm"));
                finish(&mut ui, old);
                let tree = ui.accessibility_json();
                assert!(node(&tree, "memory-rebuild-cancel").is_some());
                assert!(
                    node(&tree, "memory-error").is_none() && node(&tree, "memory-status").is_none()
                );
                let read = hold(&mut ui, |ui| ui.click("memory-refresh"));
                ui.click("memory-tab-journal");
                assert!(ui.state.memory.snapshot.is_none());
                assert!(ui.find("memory-rebuild-cancel").is_some());
                ui.click("memory-rebuild-cancel");
                if leave_page {
                    finish(&mut ui, read);
                    finish(&mut ui, current);
                } else {
                    finish(&mut ui, current);
                    finish(&mut ui, read);
                }
                assert!(named(&ui.accessibility_json(), "Rebuild stopped."));
                ui.click("memory-tab-summaries");
            }
        }

        #[test]
        fn refresh_scope_and_leave_retire_scheduled_searches() {
            let (_directory, mut ui, rows) = page(false);
            for action in ["memory-refresh", "memory-scope-legacy", "back"] {
                type_query(&mut ui, "m");
                let pending = ui.state.memory.cancellation.clone().unwrap();
                if action == "back" {
                    ui.update(|s, _| s.navigate(Screen::Settings));
                    ui.frame(0.);
                    assert!(!ui.state.memory.loading);
                    ui.update(|s, _| s.back());
                } else {
                    ui.click(action);
                }
                assert!(matches!(pending.check(), Err(MemoryError::Cancelled)));
                settle(&mut ui);
                let version = ui.state.memory.version;
                let stale = hold(&mut ui, |ui| {
                    ui.frame(0.350);
                });
                assert_eq!(stale.metrics().num_alive_tasks(), 0);
                assert_eq!(ui.state.memory.version, version);
                assert!(!ui.state.memory.loading && ui.state.memory.error.is_none());
                if action != "memory-refresh" {
                    assert!(ui.find("memory-journal-empty").is_some());
                    assert_absent(&ui, &rows.hike, HIKE);
                    assert_absent(&ui, &rows.tea, TEA);
                }
            }
        }
    }

    #[test]
    fn a_later_summary_edit_survives_the_receipt_and_saves_against_the_committed_row() {
        let size = (960.0, 1500.0);
        let mut ui = crate::test_app("memory", size)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
        ui.frame(0.0);
        ui.update(|s, _| {
            set_scope(s, ScopeMode::Legacy);
            s.memory.section = Section::Summaries;
        });
        settle(&mut ui);
        ui.update(|s, _| {
            s.memory.new_summary.day.replace_text("2026-11-25");
            s.memory.new_summary.content.replace_text("Original");
            save_summary(s);
        });
        settle(&mut ui);
        let id = ui.state.memory.snapshot.as_ref().unwrap().summaries[0]
            .id
            .clone();
        ui.click(&format!("memory-summary-edit-{id}"));
        // Deliver both edits in one UI transaction, before even a fast write can return.
        ui.update(|s, tx| {
            s.memory
                .summary_edit
                .draft
                .content
                .replace_text("Submitted");
            summary_edit_changed(s, tx);
            save_summary_edit(s);
            assert!(s.memory.writing.is_some());
            s.memory
                .summary_edit
                .draft
                .content
                .replace_text("Still typing");
            summary_edit_changed(s, tx);
        });
        settle(&mut ui);
        let memory = &ui.state.memory;
        assert_eq!(
            memory.snapshot.as_ref().unwrap().summaries[0].content,
            "Submitted"
        );
        assert_eq!(memory.summary_edit.draft.content.text, "Still typing");
        assert!(memory.status.is_none());
        ui.click("memory-summary-edit-save");
        settle(&mut ui);
        let saved = &ui.state.memory.snapshot.as_ref().unwrap().summaries;
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, id);
        assert_eq!(saved[0].content, "Still typing");
    }

    #[test]
    fn off_page_success_retires_only_the_submitted_draft_without_replaying_status() {
        let size = (960.0, 1500.0);
        let mut ui = crate::test_app("memory", size)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.0));
        ui.frame(0.0);
        ui.update(|s, _| set_scope(s, ScopeMode::Legacy));
        settle(&mut ui);
        for (submitted, replacement) in [("Moonrise", ""), ("Sunrise", "New thought")] {
            ui.update(move |s, _| {
                s.memory.journal_content.text = submitted.into();
                append_journal(s);
                assert!(s.memory.writing.is_some());
                if !replacement.is_empty() {
                    s.memory.journal_content.text = replacement.into();
                }
                s.navigate(Screen::Sessions);
            });
            settle(&mut ui);
            ui.update(|s, _| s.navigate(Screen::Memory));
            settle(&mut ui);
            let memory = &ui.state.memory;
            let rows = &memory.snapshot.as_ref().unwrap().journal.entries;
            assert!(rows.iter().any(|row| row.content == submitted));
            assert_eq!(memory.journal_content.text, replacement);
            assert!(memory.status.is_none());
        }
    }

    #[tokio::test]
    async fn scope_switch_rejects_stale_success_and_error_before_the_replacement_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let mut sources = Vec::new();
        for character in ["A", "B"] {
            sources.push(source(&handle, character, "observatory").await);
            let scope = MemoryScope::new(Some(character), Some("observatory")).unwrap();
            handle
                .append_journal(
                    scope.clone(),
                    JournalKind::Note,
                    format!("entry {character}"),
                    None,
                )
                .await
                .unwrap();
            handle
                .upsert_summaries(
                    scope.clone(),
                    vec![StoredSummary {
                        id: format!("summary-{character}"),
                        day: "2026-12-16".into(),
                        content: format!("summary {character}"),
                        source_session_ids: vec![],
                        token_estimate: 12,
                        created_at: 1,
                        character_id: Some(character.into()),
                        universe_id: Some("observatory".into()),
                    }],
                )
                .await
                .unwrap();
            handle
                .upsert_echo_chip(
                    scope,
                    StoredEchoChip {
                        id: format!("chip-{character}"),
                        character_id: character.into(),
                        universe_id: Some("observatory".into()),
                        chip_json: json!({"content": format!("chip {character}"), "type": "mood"})
                            .to_string(),
                        created_at: 1,
                    },
                )
                .await
                .unwrap();
        }
        let mut memory = Memory::default();
        let initial = memory.begin(sources[0].clone());
        assert!(memory.complete(&initial, load(&handle, &initial).await));
        let old = memory.begin(sources[0].clone());
        let old_success = load(&handle, &old).await;
        let replacement = memory.begin(sources[1].clone());
        assert!(matches!(
            old.cancellation.check(),
            Err(MemoryError::Cancelled)
        ));
        assert!(memory.snapshot.is_none());
        assert!(memory.loading);
        assert!(!memory.complete(
            &old,
            Err(MemoryError::Runtime(anima_runtime::RuntimeError::Store))
        ));
        assert!(memory.snapshot.is_none());
        assert!(memory.error.is_none());
        assert!(memory.loading);
        assert!(
            memory
                .visible_journal(memory.snapshot.as_ref())
                .next()
                .is_none()
        );
        assert!(!memory.complete(&old, old_success));
        assert!(memory.snapshot.is_none());
        assert!(memory.error.is_none());
        assert!(memory.loading);

        assert!(memory.complete(&replacement, load(&handle, &replacement).await));
        let snapshot = memory.snapshot.as_ref().unwrap();
        assert_eq!(snapshot.scope.character_id(), Some("B"));
        assert_eq!(snapshot.scope.universe_id(), Some("observatory"));
        assert_eq!(
            snapshot
                .journal
                .entries
                .iter()
                .map(|row| row.content.as_str())
                .collect::<Vec<_>>(),
            ["entry B"]
        );
        assert_eq!(
            snapshot
                .summaries
                .iter()
                .map(|row| (row.content.as_str(), row.character_id.as_deref()))
                .collect::<Vec<_>>(),
            [("summary B", Some("B"))]
        );
        assert_eq!(
            snapshot
                .chips
                .iter()
                .map(|row| row.character_id.as_str())
                .collect::<Vec<_>>(),
            ["B"]
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&snapshot.chips[0].chip_json).unwrap()["content"],
            "chip B"
        );
        assert!(matches!(snapshot.recall, RetrievalResult::Unavailable));
        assert!(memory.error.is_none());
        assert!(!memory.loading);
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn late_real_snapshots_and_errors_cannot_replace_the_latest_character() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let mut memory = Memory::default();
        let mut requests = Vec::new();
        let mut results = Vec::new();
        for character in ["A", "B", "C"] {
            let source = source(&handle, character, "observatory").await;
            let scope = MemoryScope::new(Some(character), Some("observatory")).unwrap();
            handle
                .append_journal(
                    scope.clone(),
                    JournalKind::Note,
                    format!("entry {character}"),
                    None,
                )
                .await
                .unwrap();
            handle
                .upsert_echo_chip(
                    scope.clone(),
                    StoredEchoChip {
                        id: format!("chip-{character}"),
                        character_id: character.into(),
                        universe_id: Some("observatory".into()),
                        chip_json: json!({"content": format!("chip {character}"), "type": "mood"})
                            .to_string(),
                        created_at: 1,
                    },
                )
                .await
                .unwrap();
            let request = memory.begin(source);
            let snapshot = load(&handle, &request).await.unwrap();
            requests.push(request);
            results.push(snapshot);
        }
        let latest = results.pop().unwrap();
        assert!(memory.complete(&requests[2], Ok(latest)));
        assert!(!memory.complete(&requests[0], Ok(results.remove(0))));
        assert!(!memory.complete(
            &requests[1],
            Err(MemoryError::Runtime(anima_runtime::RuntimeError::Store))
        ));
        let snapshot = memory.snapshot.as_ref().unwrap();
        assert_eq!(snapshot.scope.character_id(), Some("C"));
        assert_eq!(
            memory
                .visible_journal(memory.snapshot.as_ref())
                .map(|entry| entry.content.as_str())
                .collect::<Vec<_>>(),
            ["entry C"]
        );
        assert_eq!(
            snapshot
                .chips
                .iter()
                .map(|chip| chip.character_id.as_str())
                .collect::<Vec<_>>(),
            ["C"]
        );
        assert!(
            memory.visible_journal(None).next().is_none(),
            "an outgoing scope cannot paint journal rows"
        );
        assert!(memory.error.is_none());
        assert!(!memory.loading);
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn same_session_retag_replaces_drafts_and_reloads_without_the_previous_query() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let source = source(&handle, "Aria", "observatory").await;
        let old_scope = MemoryScope::new(Some("Aria"), Some("observatory")).unwrap();
        let new_scope = MemoryScope::new(Some("Aria"), Some("market")).unwrap();
        let old_id = handle
            .append_journal(
                old_scope.clone(),
                JournalKind::Dream,
                "lantern".into(),
                None,
            )
            .await
            .unwrap();
        handle
            .append_journal(
                new_scope.clone(),
                JournalKind::Note,
                "fresh fruit".into(),
                None,
            )
            .await
            .unwrap();
        let mut memory = Memory::default();
        let initial = memory.begin(source.clone());
        assert!(memory.complete(&initial, load(&handle, &initial).await));
        memory.query.text = "lantern".into();
        memory.filter = Some(JournalKind::Dream);
        memory.journal_content.text = "private journal draft".into();
        memory.new_summary.day.text = "2026-11-26".into();
        memory.new_summary.content.text = "private summary".into();
        memory.chip_content.text = "private chip".into();
        let old = memory.begin_search(source.clone());
        let stale = load(&handle, &old).await;
        let revision = memory.scope_revision;
        memory.confirmation = Some(Confirmation::Delete(Deletion {
            kind: RowKind::Journal,
            id: old_id,
            day: None,
            scope: old_scope,
            source: source.clone(),
            scope_revision: revision,
            origin: "journal-delete".into(),
        }));

        handle
            .set_session_universe(&source.session, "market")
            .await
            .unwrap();
        let refresh = memory.begin(source.clone());
        assert!(memory.confirmation.is_none());
        assert!(
            memory.snapshot.is_none(),
            "an immediate save must have no admitted owner"
        );
        assert!(!memory.complete(&old, stale));
        assert!(memory.complete(&refresh, load(&handle, &refresh).await));
        let snapshot = memory.snapshot.as_ref().unwrap();
        assert_eq!(snapshot.scope, new_scope);
        assert!(snapshot.query.is_empty() && memory.query.text.is_empty());
        assert!(
            memory
                .visible_journal(Some(snapshot))
                .any(|row| row.content == "fresh fruit")
        );
        assert!(memory.journal_content.text.is_empty() && memory.new_summary.day.text.is_empty());
        assert!(memory.new_summary.content.text.is_empty() && memory.chip_content.text.is_empty());
        assert_ne!(
            memory.scope_revision, revision,
            "a pending write for the previous owner must not apply"
        );
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn rejected_session_owner_cannot_be_bypassed_by_search_and_same_owner_retry_restores_drafts()
     {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let source = source(&handle, "Aria", "observatory").await;
        let scope = MemoryScope::new(Some("Aria"), Some("observatory")).unwrap();
        handle
            .append_journal(scope, JournalKind::Note, "private note".into(), None)
            .await
            .unwrap();
        let mut memory = Memory::default();
        let initial = memory.begin(source.clone());
        assert!(memory.complete(&initial, load(&handle, &initial).await));
        memory.journal_content.text = "unsaved thought".into();
        handle
            .set_session_character(&source.session, "Bea")
            .await
            .unwrap();
        let rejected = memory.begin(source.clone());
        assert!(memory.complete(&rejected, load(&handle, &rejected).await));
        assert!(memory.error.is_some());
        assert!(
            memory.snapshot.is_none(),
            "a failed scope lookup cannot leave writable rows"
        );
        let search = memory.begin_search(source.clone());
        let result = load(&handle, &search).await;
        assert!(matches!(result, Err(MemoryError::InvalidScope)));
        assert!(memory.complete(&search, result));
        assert!(memory.snapshot.is_none());

        handle
            .set_session_character(&source.session, "Aria")
            .await
            .unwrap();
        let retry = memory.begin(source);
        assert!(memory.complete(&retry, load(&handle, &retry).await));
        assert_eq!(memory.journal_content.text, "unsaved thought");
        assert_eq!(
            memory.snapshot.as_ref().unwrap().journal.entries[0].content,
            "private note"
        );
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn journal_search_during_post_write_refresh_observes_chip_insert_and_delete_in_both_completion_orders()
     {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let source = source(&handle, "Aria", "observatory").await;
        let scope = MemoryScope::new(Some("Aria"), Some("observatory")).unwrap();
        handle
            .append_journal(
                scope.clone(),
                JournalKind::Note,
                "observatory lantern".into(),
                None,
            )
            .await
            .unwrap();
        let mut memory = Memory::default();
        let initial = memory.begin(source.clone());
        assert!(memory.complete(&initial, load(&handle, &initial).await));
        handle
            .upsert_echo_chip(
                scope.clone(),
                StoredEchoChip {
                    id: "chip".into(),
                    character_id: "Aria".into(),
                    universe_id: Some("observatory".into()),
                    chip_json: "red lantern".into(),
                    created_at: 1,
                },
            )
            .await
            .unwrap();
        let insert = memory.begin(source.clone());
        let insert_result = load(&handle, &insert).await;
        memory.query.text = "lantern".into();
        let search = memory.begin_search(source.clone());
        assert!(!memory.complete(&insert, insert_result));
        assert!(memory.complete(&search, load(&handle, &search).await));
        let snapshot = memory.snapshot.as_ref().unwrap();
        assert_eq!(snapshot.chips[0].chip_json, "red lantern");
        assert_eq!(snapshot.journal.entries[0].content, "observatory lantern");

        assert!(handle.delete_echo_chip(scope, "chip").await.unwrap());
        let delete = memory.begin(source.clone());
        let delete_result = load(&handle, &delete).await;
        memory.query.text = "no match".into();
        let search = memory.begin_search(source);
        assert!(memory.complete(&search, load(&handle, &search).await));
        assert!(!memory.complete(&delete, delete_result));
        let snapshot = memory.snapshot.as_ref().unwrap();
        assert!(snapshot.chips.is_empty() && snapshot.journal.entries.is_empty());
        assert_eq!(snapshot.query, "no match");
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn journal_only_search_keeps_the_real_summary_and_chip_snapshot_coherent() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let source = source(&handle, "Aria", "observatory").await;
        let scope = MemoryScope::new(Some("Aria"), Some("observatory")).unwrap();
        handle
            .append_journal(
                scope.clone(),
                JournalKind::Note,
                "a lantern note".into(),
                None,
            )
            .await
            .unwrap();
        handle
            .upsert_summaries(
                scope.clone(),
                vec![StoredSummary {
                    id: "summary".into(),
                    day: "2026-11-26".into(),
                    content: "a stored summary".into(),
                    source_session_ids: vec![],
                    token_estimate: 4,
                    created_at: 1,
                    character_id: Some("Aria".into()),
                    universe_id: Some("observatory".into()),
                }],
            )
            .await
            .unwrap();
        handle
            .upsert_echo_chip(
                scope,
                StoredEchoChip {
                    id: "chip".into(),
                    character_id: "Aria".into(),
                    universe_id: Some("observatory".into()),
                    chip_json: json!({"content": "lantern glow", "type": "mood"}).to_string(),
                    created_at: 1,
                },
            )
            .await
            .unwrap();
        let mut memory = Memory::default();
        let initial = memory.begin(source.clone());
        assert!(memory.complete(&initial, load(&handle, &initial).await));
        memory.query.text = "no match".into();
        let search = memory.begin_search(source);
        let result = load(&handle, &search).await;
        assert!(matches!(&result, Ok(Loaded::Journal { .. })));
        assert!(memory.complete(&search, result));
        let snapshot = memory.snapshot.as_ref().unwrap();
        assert!(snapshot.journal.entries.is_empty());
        assert_eq!(snapshot.query, "no match");
        assert_eq!(snapshot.summaries[0].content, "a stored summary");
        assert_eq!(snapshot.chips[0].id, "chip");
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn changing_the_query_rejects_an_old_hit_even_if_its_text_matches_the_new_query() {
        let directory = tempfile::tempdir().unwrap();
        let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let source = source(&handle, "Aria", "observatory").await;
        let scope = MemoryScope::new(Some("Aria"), Some("observatory")).unwrap();
        let stale_id = handle
            .append_journal(
                scope.clone(),
                JournalKind::Note,
                "alpha includes beta".into(),
                None,
            )
            .await
            .unwrap();
        let mut memory = Memory::default();
        let initial = memory.begin(source.clone());
        assert!(memory.complete(&initial, load(&handle, &initial).await));
        memory.query.text = "alpha".into();
        let old = memory.begin_search(source.clone());
        let old_result = load(&handle, &old).await;
        handle
            .delete_journal(scope.clone(), &stale_id)
            .await
            .unwrap();
        handle
            .append_journal(scope.clone(), JournalKind::Note, "beta note".into(), None)
            .await
            .unwrap();
        handle
            .append_journal(scope, JournalKind::Milestone, "fresh beta".into(), None)
            .await
            .unwrap();
        memory.query.text = "beta".into();
        let new = memory.begin_search(source);
        memory.filter = Some(JournalKind::Milestone);
        assert!(!memory.complete(&old, old_result));
        assert!(memory.loading);
        assert!(memory.complete(&new, load(&handle, &new).await));
        assert_eq!(
            memory
                .visible_journal(memory.snapshot.as_ref())
                .map(|entry| entry.content.as_str())
                .collect::<Vec<_>>(),
            ["fresh beta"]
        );
        runtime.shutdown().await.unwrap();
    }
}
