// SPDX-License-Identifier: MIT
//! Library views hold editor drafts and operation identities, never another domain store.

use std::collections::HashSet;

use anima_core::cards::{AiriCompactionStrategy, CARD_IMPORT_MAX_BYTES, WrappedCard};
use anima_core::settings::CardsSettings;
use anima_runtime::cards::{
    CardCursor, CardFlag, CardFormEdits, CardImport, CardImportOutcome, card_form_system_prompt,
    select_outfit_document,
};
use anima_runtime::profile::ProfileHealth;
use anima_runtime::sessions::{ForkPoint, PageSize, SessionCursor};
use anima_store::{CardMetadata, StoredCard, StoredSession};
use rune::{
    Cx, El, FileDialogOptions, FileHandle, ScrollSpec, TextEdit, Tx, col, row, text, text_input,
};
use serde::Deserialize;
use serde::de::value::StrDeserializer;
use serde_json::{Value, json};

use crate::{Screen, State, data, theme};

pub(crate) mod search;

const PAGE: usize = 200;

/// Profile timestamps are Unix milliseconds. Show the timezone explicitly,
/// including for dates outside the user's current daylight-saving interval.
pub(crate) fn timestamp(ms: i64) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let date = time::OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)).ok()?;
    Some(format!(
        "{} {}, {:04} {:02}:{:02} UTC",
        MONTHS[date.month() as usize - 1],
        date.day(),
        date.year(),
        date.hour(),
        date.minute()
    ))
}

struct LibraryRow {
    id: String,
    label: String,
    dates: Option<(i64, i64)>,
    subtitle: Option<String>,
}

impl LibraryRow {
    fn card(id: String, label: String) -> Self {
        Self {
            id,
            label,
            dates: None,
            subtitle: None,
        }
    }

    fn session(id: String, label: String, created: i64, updated: i64) -> Self {
        let mut subtitle = timestamp(created);
        if updated != created
            && let Some(text) = &mut subtitle
            && let Some(last) = timestamp(updated)
        {
            text.push_str("\nLast active ");
            text.push_str(&last);
        }
        Self {
            id,
            label,
            dates: Some((created, updated)),
            subtitle,
        }
    }
}

#[derive(Default)]
struct LibraryPage {
    rows: Vec<LibraryRow>,
    next: Option<PageRequest>,
    selected: Option<StoredSession>,
    totals: Option<String>,
    active: Option<String>,
}

fn totals(health: ProfileHealth) -> String {
    let bound = |n| {
        if n == ProfileHealth::COUNT_LIMIT {
            "≥"
        } else {
            ""
        }
    };
    format!(
        "Conversations: {}{} · Messages: {}{}",
        bound(health.sessions),
        health.sessions,
        bound(health.messages),
        health.messages
    )
}

#[derive(Default)]
pub(crate) struct Library {
    route: Option<Screen>,
    search: TextEdit,
    pub(crate) messages: search::Messages,
    card: Option<CardEditor>,
    session: Option<SessionEditor>,
    // Keep only presentation data for the loaded prefix, not the metadata of
    // every conversation. The editor loads its own authoritative record.
    rows: Vec<LibraryRow>,
    totals: Option<String>,
    active: Option<String>,
    writing_session: bool,
    activating: bool,
    next: Option<PageRequest>,
    requested: usize,
    snapshot_during_read: bool,
    list_revision: u64,
    flags_revision: u64,
    flags_epoch: u64,
    writing_flags: bool,
    request: u64,
    pending_picker: Option<u64>,
    session_import: Option<SessionImport>,
    pending_transfers: usize,
    pending_flag_writes: usize,
    loading: bool,
    more: bool,
    busy: bool,
    error: Option<String>,
    status: Option<String>,
    deleting: Option<Delete>,
}

enum SessionImport {
    Reading(data::ImportOperation),
    Review(data::PendingImport),
    Applying,
}

#[derive(Clone)]
enum PageRequest {
    Cards(Option<CardCursor>),
    Sessions(Option<SessionCursor>),
}

impl PageRequest {
    async fn read(
        mut self,
        handle: anima_runtime::RuntimeHandle,
        count: usize,
        selected: Option<String>,
    ) -> Result<LibraryPage, String> {
        let first_sessions = matches!(self, Self::Sessions(None));
        let mut result = LibraryPage::default();
        loop {
            let next = match self {
                Self::Cards(cursor) => {
                    let page = handle
                        .cards_page(PAGE, cursor)
                        .await
                        .map_err(|e| e.to_string())?;
                    result.rows.extend(
                        page.records
                            .into_iter()
                            .map(|row| LibraryRow::card(row.id, row.name)),
                    );
                    page.next.map(|after| Self::Cards(Some(after)))
                }
                Self::Sessions(cursor) => {
                    let page = handle
                        .sessions_page(PageSize::new(PAGE).unwrap(), cursor)
                        .await
                        .map_err(|e| e.to_string())?;
                    for row in page.sessions {
                        if selected.as_ref() == Some(&row.id) {
                            result.selected = Some(row.clone());
                        }
                        result.rows.push(LibraryRow::session(
                            row.id,
                            row.title,
                            row.created_at,
                            row.updated_at,
                        ));
                    }
                    page.next.map(|after| Self::Sessions(Some(after)))
                }
            };
            match next {
                Some(request) if result.rows.len() < count => self = request,
                _ => {
                    result.next = next;
                    break;
                }
            }
        }
        if first_sessions {
            // A missing diagnostic or unreadable preference must not hide
            // conversations which were successfully read from this profile.
            result.totals = handle.profile_health().await.ok().map(totals);
            result.active = handle
                .active_session()
                .await
                .ok()
                .flatten()
                .map(|row| row.id);
        }
        Ok(result)
    }
}

impl Library {
    fn invalidate_flags(&mut self) -> u64 {
        self.flags_revision = self.flags_revision.wrapping_add(1);
        self.flags_revision
    }

    fn confirm_flags(&mut self, metadata: CardMetadata) {
        if let Some(editor) = &mut self.card
            && editor.metadata != metadata
        {
            editor.metadata = metadata;
            self.flags_epoch = self.flags_epoch.wrapping_add(1);
        }
    }

    // Retire the UI request, never the independent confirmed-write drain gate.
    fn retire_action(&mut self) {
        if let Some(SessionImport::Reading(operation)) = self.session_import.take() {
            operation.cancel();
        }
        self.pending_picker = None;
        self.request = self.request.wrapping_add(1);
        self.busy = false;
    }

    pub(crate) fn retire_held_presses(&mut self) {
        if self.busy {
            return;
        }
        self.request = self.request.wrapping_add(1);
    }

    pub(crate) fn cancel_session_import(&mut self) -> bool {
        if matches!(
            self.session_import,
            Some(SessionImport::Reading(_) | SessionImport::Review(_))
        ) {
            self.retire_action();
            return true;
        }
        false
    }

    fn invalidate_list(&mut self) {
        self.list_revision = self.list_revision.wrapping_add(1);
        self.snapshot_during_read = false;
        self.loading = false;
        self.more = false;
    }

    fn current(&self, cards: &[StoredCard], sessions: &[StoredSession]) -> bool {
        let visible = self.rows.iter().map(|row| (&row.id, &row.label, row.dates));
        let count = self.rows.len();
        match self.route {
            Some(Screen::Cards) => {
                (cards.len() > count) == self.next.is_some()
                    && visible.eq(cards
                        .iter()
                        .take(count)
                        .map(|row| (&row.id, &row.name, None)))
            }
            Some(Screen::Sessions) => {
                (sessions.len() > count) == self.next.is_some()
                    && visible
                        .eq(sessions.iter().take(count).map(|row| {
                            (&row.id, &row.title, Some((row.created_at, row.updated_at)))
                        }))
            }
            _ => true,
        }
    }

    fn put(&mut self, row: LibraryRow) {
        if let Some(current) = self.rows.iter_mut().find(|r| r.id == row.id) {
            *current = row;
        } else {
            self.rows.insert(0, row);
        }
    }

    /// Confirmed writes can still be waiting for runtime admission, or flushing
    /// to disk, even if another route or editor has since opened.
    pub(crate) fn committing(&self) -> bool {
        self.pending_transfers != 0 || self.pending_flag_writes != 0 || self.writing_session
    }

    #[cfg(feature = "ui-test")]
    pub(crate) fn capture_ready(&self) -> bool {
        self.route == Some(Screen::Sessions)
            && !self.rows.is_empty()
            && !self.loading
            && !self.more
            && !self.busy
            && !self.committing()
            && self.error.is_none()
    }
}

/// Shell Open requests must not race a previously accepted Make active.
pub(crate) fn activating_session(s: &State) -> bool {
    s.library.activating
}

#[derive(Clone)]
enum Delete {
    Card {
        id: String,
        name: String,
        return_to: String,
    },
    Session {
        id: String,
        name: String,
    },
}

const GENERATION_NUMBERS: [&str; 4] = ["maxTokens", "temperature", "topP", "contextWidth"];

#[derive(Default)]
struct DraftField {
    input: TextEdit,
    original: String,
}

impl DraftField {
    fn load(&mut self, text: String) {
        self.input.replace_text(&text);
        self.original = text;
    }

    fn edit<T, E>(&self, parse: impl FnOnce(&str) -> Result<T, E>) -> Result<Option<Option<T>>, E> {
        if self.input.text == self.original {
            return Ok(None);
        }
        match self.input.text.trim() {
            "" => Ok(Some(None)),
            text => parse(text).map(|value| Some(Some(value))),
        }
    }
}

#[derive(Default)]
struct CardEditor {
    saved: Option<StoredCard>,
    name: TextEdit,
    document: TextEdit,
    description: TextEdit,
    personality: TextEdit,
    scenario: TextEdit,
    system: TextEdit,
    greeting: TextEdit,
    original: [String; 5],
    original_generation_enabled: bool,
    generation_enabled: bool,
    numbers: [DraftField; 4],
    compaction: DraftField,
    metadata: CardMetadata,
}

impl CardEditor {
    fn new() -> Self {
        let mut editor = Self::default();
        editor.document.replace_text("{\n  \"name\": \"\"\n}");
        editor
    }

    fn open(card: StoredCard, metadata: CardMetadata) -> Self {
        let mut editor = Self::default();
        editor.name.replace_text(&card.name);
        editor.document.replace_text(&card.document);
        if let Ok(value) = serde_json::from_str::<Value>(&card.document) {
            // Match Chat's source-level decoding before Value collapses duplicate keys.
            let data = if serde_json::from_str::<WrappedCard>(&card.document).is_ok() {
                &value["data"]
            } else {
                &value
            };
            let fields = [
                string(data, "description"),
                string(data, "personality"),
                string(data, "scenario"),
                card_form_system_prompt(data).to_owned(),
                match data.get("greetings") {
                    Some(list) => list[0].as_str().unwrap_or_default().to_owned(),
                    None => string(data, "first_mes"),
                },
            ];
            editor.description.replace_text(&fields[0]);
            editor.personality.replace_text(&fields[1]);
            editor.scenario.replace_text(&fields[2]);
            editor.system.replace_text(&fields[3]);
            editor.greeting.replace_text(&fields[4]);
            editor.original = fields;
            let generation = &data["extensions"]["airi"]["generation"];
            editor.generation_enabled = generation["enabled"].as_bool().unwrap_or_default();
            editor.original_generation_enabled = editor.generation_enabled;
            for (field, key) in editor.numbers.iter_mut().zip(GENERATION_NUMBERS) {
                if let Some(number) = generation["known"][key].as_number() {
                    field.load(number.to_string());
                }
            }
            editor
                .compaction
                .load(string(&generation["compaction"], "strategy"));
        }
        editor.saved = Some(card);
        editor.metadata = metadata;
        editor
    }

    fn prepare(&self) -> Result<(String, String), String> {
        let name = self.name.text.trim();
        if name.is_empty() {
            return Err("A name is required.".into());
        }
        // Compare controls with the opened card, but patch the current raw draft.
        let fields = [
            &self.description.text,
            &self.personality.text,
            &self.scenario.text,
            &self.system.text,
            &self.greeting.text,
        ];
        let changed = |index: usize| {
            (fields[index] != &self.original[index]).then_some(fields[index].as_str())
        };
        let number = |index: usize| {
            self.numbers[index].edit(|text| {
                text.parse()
                    .map_err(|_| format!("{} must be a finite number.", GENERATION_NUMBERS[index]))
            })
        };
        let edits = CardFormEdits {
            name: self
                .saved
                .as_ref()
                .is_none_or(|saved| saved.name != name)
                .then_some(name),
            description: changed(0),
            personality: changed(1),
            scenario: changed(2),
            system_prompt: changed(3),
            greeting: changed(4),
            generation_enabled: (self.generation_enabled != self.original_generation_enabled)
                .then_some(self.generation_enabled),
            max_tokens: number(0)?,
            temperature: number(1)?,
            top_p: number(2)?,
            context_width: number(3)?,
            strategy: self.compaction.edit(|text| {
                AiriCompactionStrategy::deserialize(StrDeserializer::<serde_json::Error>::new(text))
                    .map_err(|_| "Choose none, prune, winnow or distill for compaction.")
            })?,
        };
        edits
            .apply(&self.document.text)
            .map(|document| (name.to_owned(), document))
            .map_err(|error| error.to_string())
    }
}

#[derive(Default)]
struct SessionEditor {
    saved: Option<StoredSession>,
    search_owner: Option<String>,
    title: TextEdit,
    universe: TextEdit,
    character: TextEdit,
}

impl SessionEditor {
    fn open(session: StoredSession) -> Self {
        let mut editor = Self::default();
        editor.title.replace_text(&session.title);
        editor
            .universe
            .replace_text(string(&session.metadata, "universeId"));
        editor
            .character
            .replace_text(string(&session.metadata, "characterId"));
        editor.saved = Some(session);
        editor
    }

    fn dirty(&self) -> bool {
        self.saved
            .as_ref()
            .map_or(!self.title.text.is_empty(), |saved| {
                self.title.text != saved.title
                    || self.universe.text != scope(saved, "universeId")
                    || self.character.text != scope(saved, "characterId")
            })
    }

    // Update the committed field and all untouched fields. A successful action
    // on one field is not consent to discard the other two drafts.
    fn reconcile(&mut self, row: StoredSession, action: Option<SessionAction>) {
        let Some(previous) = self.saved.as_ref().filter(|saved| saved.id == row.id) else {
            *self = Self::open(row);
            return;
        };
        if matches!(
            action,
            Some(SessionAction::Rename | SessionAction::AutoTitle)
        ) || self.title.text == previous.title
        {
            self.title.replace_text(&row.title);
        }
        if matches!(action, Some(SessionAction::Universe))
            || self.universe.text == scope(previous, "universeId")
        {
            self.universe.replace_text(scope(&row, "universeId"));
        }
        if matches!(action, Some(SessionAction::Character))
            || self.character.text == scope(previous, "characterId")
        {
            self.character.replace_text(scope(&row, "characterId"));
        }
        self.saved = Some(row);
    }
}

fn scope<'a>(row: &'a StoredSession, key: &str) -> &'a str {
    row.metadata
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn string(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn begin(s: &mut State) -> Option<u64> {
    if !s.ready() || s.library.busy {
        return None;
    }
    s.library.request = s.library.request.wrapping_add(1);
    s.library.busy = true;
    s.library.error = None;
    s.library.status = None;
    Some(s.library.request)
}

fn begin_picker(s: &mut State) -> Option<u64> {
    let request = begin(s)?;
    s.library.pending_picker = Some(request);
    Some(request)
}

/// Navigation retires unconfirmed documents, not drafts or accepted writes.
/// Temporary blur from a system chooser is not Back.
pub(crate) fn leave(s: &mut State) {
    s.library.messages.close();
    s.library.invalidate_list();
    s.library.rows.clear();
    s.library.next = None;
    s.library.requested = 0;
    s.library.totals = None;
    s.library.active = None;
    if s.screen == Screen::Sessions {
        // A delayed creation must not take over a later visit. Keep unsaved
        // fields, but never carry an unanswered confirmation across routes.
        s.library.retire_action();
        s.library.status = None;
        if s.library
            .session
            .as_ref()
            .is_some_and(|editor| !editor.dirty())
        {
            s.library.session = None;
        }
    } else {
        cancel_picker(s);
    }
    if !s.library.busy {
        s.library.deleting = None;
    }
}

/// An explicit primary-window close can leave another chat window running.
/// Invalidate only the unanswered request, not the list or a confirmed write.
pub(crate) fn cancel_picker(s: &mut State) {
    if s.library.pending_picker == Some(s.library.request) {
        s.library.retire_action();
    } else {
        s.library.cancel_session_import();
    }
}

fn begin_write(s: &mut State) -> Option<u64> {
    let request = begin(s)?;
    // A pre-commit list read must not replace rows just committed by this action.
    s.library.invalidate_list();
    Some(request)
}

fn begin_session_write(s: &mut State, activate: bool) -> Option<u64> {
    if s.screen != Screen::Sessions
        || s.library.writing_session
        || (activate && s.activating_session())
    {
        return None;
    }
    let request = begin_write(s)?;
    s.library.messages.invalidate();
    s.library.writing_session = true;
    if activate {
        s.library.activating = true;
        s.begin_library_activation();
    }
    Some(request)
}

fn finish_session_write(s: &mut State, request: u64) -> bool {
    s.library.writing_session = false;
    search::resume(s);
    if std::mem::take(&mut s.library.activating) {
        s.dispatch_activation();
    }
    finish(s, request)
}

fn finish(s: &mut State, request: u64) -> bool {
    if s.library.request != request {
        return false;
    }
    s.library.busy = false;
    true
}

fn reset_actions(s: &mut State) {
    s.library.invalidate_flags();
    s.library.flags_epoch = s.library.flags_epoch.wrapping_add(1);
    s.library.writing_flags = false;
    s.library.retire_action();
    s.library.deleting = None;
    s.library.error = None;
    s.library.status = None;
}

fn reset_editor(s: &mut State) {
    reset_actions(s);
    if s.screen == Screen::Sessions {
        s.library.session = None;
    } else {
        s.library.card = None;
    }
}

/// Entry and explicit refresh preserve the selected editor, including unsaved JSON.
pub(crate) fn refresh(s: &mut State) {
    if !s.ready() || !matches!(s.screen, Screen::Cards | Screen::Sessions) {
        return;
    }
    if s.library.route != Some(s.screen) {
        reset_actions(s);
        // New chat can send the user to Characters first. An unsaved conversation
        // editor kept by leave() belongs to Sessions, not to that detour.
        s.library.card = None;
        s.library.search.replace_text("");
        s.library.route = Some(s.screen);
    }
    s.library.error = None;
    refresh_card_flags(s);
    request_page(s, PAGE, false);
}

/// Chat can change the selected character's flags while a draft is open.
/// Never replace the editor or disturb the list, focus or pending action.
pub(crate) fn refresh_card_flags(s: &mut State) {
    if s.screen != Screen::Cards || !s.ready() {
        return;
    }
    // Count invalidations even during detail open or a flag write. Their
    // receipts will request a fresh pair rather than racing a passive read.
    let revision = s.library.invalidate_flags();
    if s.library.writing_flags {
        return;
    }
    let Some(card) = s
        .library
        .card
        .as_ref()
        .and_then(|editor| editor.saved.as_ref())
    else {
        return;
    };
    let id = card.id.clone();
    s.task(
        move |runtime| async move {
            let flags = runtime.card_metadata(&id).await;
            (id, flags)
        },
        move |s, (id, result)| {
            if s.library.flags_revision == revision
                && s.library
                    .card
                    .as_ref()
                    .and_then(|editor| editor.saved.as_ref())
                    .is_some_and(|card| card.id == id)
                && let Ok(flags) = result
            {
                s.library.confirm_flags(flags);
            }
        },
    );
}

/// Reconcile changes from other views without resetting the loaded prefix or
/// its editor. Re-read through the keyset API so the next cursor is valid
/// even if rows moved, were inserted or were deleted during Load more.
pub(crate) fn apply_snapshot(s: &mut State, cards: &[StoredCard], sessions: &[StoredSession]) {
    if s.library.route != Some(s.screen) {
        return;
    }
    if s.library.loading || s.library.more {
        // A snapshot can change only the pending page, not the installed prefix.
        // Check the combined result on delivery rather than dropping Load more.
        s.library.snapshot_during_read = true;
    } else if !s.library.current(cards, sessions) {
        let requested = s.library.requested.max(PAGE);
        request_page(s, requested, false);
    }
}

fn load_more(s: &mut State) {
    if !s.ready()
        || s.library.loading
        || s.library.more
        || s.library.next.is_none()
        || (s.screen == Screen::Sessions && s.library.writing_session)
    {
        return;
    }
    s.library.error = None;
    let requested = s.library.rows.len() + PAGE;
    request_page(s, requested, true);
}

fn begin_page(s: &mut State, requested: usize, append: bool) -> (u64, PageRequest) {
    let request = if append {
        s.library.next.clone().expect("a pending page")
    } else if s.screen == Screen::Cards {
        PageRequest::Cards(None)
    } else {
        PageRequest::Sessions(None)
    };
    s.library.invalidate_list();
    s.library.requested = requested;
    s.library.more = append;
    s.library.loading = !append;
    (s.library.list_revision, request)
}

fn request_page(s: &mut State, requested: usize, append: bool) {
    let (revision, request) = begin_page(s, requested, append);
    let selected = s
        .library
        .session
        .as_ref()
        .filter(|editor| s.screen == Screen::Sessions && editor.search_owner.is_none())
        .and_then(|editor| editor.saved.as_ref())
        .map(|session| session.id.clone());
    s.task(
        move |handle| request.read(handle, if append { PAGE } else { requested }, selected),
        move |s, result| finish_page(s, revision, result),
    );
}

fn finish_page(s: &mut State, revision: u64, result: Result<LibraryPage, String>) {
    let list = &mut s.library;
    if revision != list.list_revision {
        return;
    }
    let append = list.more;
    let requested = list.requested;
    list.loading = false;
    list.more = false;
    let mut page = match result {
        Ok(page) => page,
        Err(error) => {
            let subject = if s.screen == Screen::Cards {
                "characters"
            } else {
                "conversations"
            };
            list.error = Some(if append {
                format!("Could not load more {subject}. {error} Try again.")
            } else {
                format!("Could not refresh {subject}. {error} Your existing list has been kept.")
            });
            return;
        }
    };
    let previous_next = std::mem::replace(&mut list.next, page.next);
    let previous_count = list.rows.len();
    if append {
        let known: HashSet<_> = list.rows.iter().map(|row| &row.id).collect();
        page.rows.retain(|row| !known.contains(&row.id));
        list.rows.append(&mut page.rows);
    } else {
        std::mem::swap(&mut list.rows, &mut page.rows);
    }
    if list.snapshot_during_read && !list.current(&s.cards, &s.sessions) {
        // Preserve the last accepted rows on failure of the fresh read.
        list.next = previous_next;
        if append {
            list.rows.truncate(previous_count);
        } else {
            list.rows = page.rows;
        }
        request_page(s, requested, false);
        return;
    }
    if !append {
        list.totals = page.totals;
        list.active = page.active;
    }
    if s.screen == Screen::Sessions
        && !list.busy
        && list.deleting.is_none()
        && let Some(editor) = &mut list.session
        && editor.search_owner.is_none()
        && let Some(saved) = &editor.saved
    {
        if let Some(row) = page.selected.filter(|row| row.id == saved.id) {
            editor.reconcile(row, None);
        } else if list.next.is_none()
            && !list.rows.iter().any(|row| row.id == saved.id)
            && !editor.dirty()
        {
            list.session = None;
        }
    }
}

fn refresh_sessions(s: &mut State) {
    if s.screen == Screen::Sessions {
        // Supersede even reads launched *during* the write. This also repairs
        // an already-gone deletion, which publishes no SessionsChanged event.
        s.library.totals = None;
        request_page(s, s.library.requested.max(PAGE), false);
    }
}

pub(crate) fn edit_card(s: &mut State, id: String) {
    if !s.ready() {
        return;
    }
    reset_editor(s);
    let Some(request) = begin(s) else {
        return;
    };
    let revision = s.library.flags_revision;
    s.task(
        move |runtime| async move {
            let card = runtime.card(&id).await?;
            let metadata = if card.is_some() {
                runtime.card_metadata(&id).await?
            } else {
                CardMetadata::default()
            };
            Ok::<_, anima_runtime::cards::CardError>((card, metadata))
        },
        move |s, result| {
            if !finish(s, request) {
                return;
            }
            match result {
                Ok((Some(card), metadata)) => {
                    s.library.card = Some(CardEditor::open(card, metadata));
                    if revision != s.library.flags_revision {
                        refresh_card_flags(s);
                    }
                }
                Ok((None, _)) => {
                    s.library.error = Some(
                        "This character is no longer in your library. Refresh to choose another."
                            .into(),
                    )
                }
                Err(error) => {
                    s.library.error = Some(format!("Could not open this character. {error}"))
                }
            }
        },
    );
}

fn edit_session(s: &mut State, id: String, search: Option<u64>) {
    if !s.ready() || search.is_some_and(|epoch| !search::can_select(s, epoch)) {
        return;
    }
    if search.is_none() {
        reset_editor(s);
    }
    let Some(request) = begin(s) else {
        return;
    };
    s.task(
        move |runtime| async move { runtime.session(&id).await },
        move |s, result| {
            if !finish(s, request) || search.is_some_and(|epoch| !search::can_select(s, epoch)) {
                return;
            }
            match result {
                Ok(Some(session)) => {
                    let mut editor = SessionEditor::open(session);
                    if search.is_some() {
                        editor.search_owner = s.library.messages.speaker.clone();
                        if !search::can_open(s, &editor) {
                            s.library.error = Some("This conversation is no longer assigned to the selected character.".into());
                            return;
                        }
                    }
                    s.library.session = Some(editor);
                }
                Ok(None) => {
                    s.library.error = Some(
                        "This conversation is no longer available. Refresh to choose another."
                            .into(),
                    )
                }
                Err(error) => {
                    s.library.error = Some(format!("Could not open this conversation. {error}"))
                }
            }
        },
    );
}

fn put_card(s: &mut State, card: StoredCard) {
    if s.screen == Screen::Cards {
        s.library
            .put(LibraryRow::card(card.id.clone(), card.name.clone()));
    }
    if let Some(existing) = s.cards.iter_mut().find(|saved| saved.id == card.id) {
        *existing = card;
    } else {
        s.cards.insert(0, card);
    }
}

fn put_session(s: &mut State, session: StoredSession) {
    if s.screen == Screen::Sessions {
        s.library.put(LibraryRow::session(
            session.id.clone(),
            session.title.clone(),
            session.created_at,
            session.updated_at,
        ));
    }
    if let Some(existing) = s.sessions.iter_mut().find(|saved| saved.id == session.id) {
        *existing = session;
    } else {
        s.sessions.insert(0, session);
    }
}

fn save_card(s: &mut State) {
    let Some(editor) = &s.library.card else {
        return;
    };
    s.library.status = None;
    let (name, document) = match editor.prepare() {
        Ok(value) => value,
        Err(error) => {
            s.library.error = Some(error);
            return;
        }
    };
    let original = editor.saved.clone();
    let Some(request) = begin_write(s) else {
        return;
    };
    s.task(
        move |runtime| async move {
            match original {
                Some(card) => {
                    runtime
                        .update_card_if_unchanged(card, &name, document)
                        .await
                }
                None => runtime.create_card(&name, document).await,
            }
        },
        move |s, result| match result {
            Ok(card) => {
                put_card(s, card.clone());
                if !finish(s, request) {
                    return;
                }
                s.library.status = Some(format!("Saved \"{}\".", card.name));
                let metadata = s.library.card.as_ref().unwrap().metadata;
                s.library.card = Some(CardEditor::open(card, metadata));
                refresh(s);
            }
            Err(error) => {
                if finish(s, request) {
                    s.library.error = Some(format!("The character was not saved. {error}"));
                }
            }
        },
    );
}

fn set_metadata(s: &mut State, liked: bool) {
    let Some(editor) = &s.library.card else {
        return;
    };
    let Some(card) = &editor.saved else {
        return;
    };
    let id = card.id.clone();
    let flag = if liked {
        CardFlag::Liked(!editor.metadata.liked)
    } else {
        CardFlag::Bookmarked(!editor.metadata.bookmarked)
    };
    let Some(request) = begin(s) else {
        return;
    };
    let revision = s.library.invalidate_flags();
    s.library.writing_flags = true;
    s.library.pending_flag_writes += 1;
    s.task(
        move |runtime| async move { runtime.set_card_flag(&id, flag).await },
        move |s, result| {
            // A replaced editor retires its feedback, not the admitted write.
            s.library.pending_flag_writes -= 1;
            if !finish(s, request) {
                return;
            }
            s.library.writing_flags = false;
            match result {
                Ok(flags) => s.library.confirm_flags(flags),
                Err(error) => {
                    s.library.error = Some(format!("Your library flags were not changed. {error}"))
                }
            }
            if revision != s.library.flags_revision {
                refresh_card_flags(s);
            }
        },
    );
}

fn activate_card(s: &mut State) {
    let Some(card) = s
        .library
        .card
        .as_ref()
        .and_then(|editor| editor.saved.as_ref())
    else {
        return;
    };
    let id = card.id.clone();
    let name = card.name.clone();
    let Some(request) = begin(s) else {
        return;
    };
    s.task(
        move |runtime| async move {
            if runtime
                .card(&id)
                .await
                .map_err(|error| error.to_string())?
                .is_none()
            {
                return Err("This character is no longer available.".to_owned());
            }
            runtime
                .update::<CardsSettings>(move |settings| settings.active_card_id = id)
                .await
                .map_err(|error| error.to_string())
        },
        move |s, result| {
            if !finish(s, request) {
                return;
            }
            match result {
                Ok(_) => {
                    s.library.status = Some(format!("\"{name}\" is now your stage character."));
                    s.refresh();
                }
                Err(error) => {
                    s.library.error = Some(format!("The stage character was not changed. {error}"))
                }
            }
        },
    );
}

fn outfit_path(value: &Value) -> &'static str {
    let canonical = if value
        .pointer("/data/extensions/airi")
        .is_some_and(Value::is_object)
    {
        "/data/extensions/airi/outfits"
    } else if value
        .pointer("/extensions/airi")
        .is_some_and(Value::is_object)
    {
        "/extensions/airi/outfits"
    } else if value.pointer("/data/extensions").is_some() {
        "/data/extensions/airi/outfits"
    } else {
        "/extensions/airi/outfits"
    };
    if value.pointer(canonical).is_none_or(Value::is_null) {
        "/outfits"
    } else {
        canonical
    }
}

fn outfits(value: &Value) -> Option<&Vec<Value>> {
    value.pointer(outfit_path(value)).and_then(Value::as_array)
}

fn choose_outfit(s: &mut State, outfit_id: String) {
    let Some(editor) = &s.library.card else {
        return;
    };
    let Some(card) = &editor.saved else {
        return;
    };
    // A draft can have more outfits than the saved card. Clear competing
    // defaults there too, but commit only the selection on the stored card.
    let Ok(draft) = select_outfit_document(&editor.document.text, &outfit_id) else {
        s.library.status = None;
        s.library.error = Some("Fix and save the outfit list in the JSON document before choosing an outfit. No outfit was changed.".into());
        return;
    };
    let original = card.clone();
    let Some(request) = begin_write(s) else {
        return;
    };
    s.task(
        move |runtime| async move {
            runtime
                .set_card_outfit_if_unchanged(original, &outfit_id)
                .await
        },
        move |s, result| match result {
            Ok(card) => {
                put_card(s, card.clone());
                if !finish(s, request) {
                    return;
                }
                if let Some(editor) = &mut s.library.card {
                    editor.document.replace_text(&draft);
                    editor.saved = Some(card);
                }
                s.library.status = Some("Outfit saved. Your other edits are still a draft.".into());
            }
            Err(error) => {
                if finish(s, request) {
                    s.library.error = Some(format!("The outfit was not changed. {error}"));
                }
            }
        },
    );
}

#[derive(Clone, Copy)]
enum SessionAction {
    Rename,
    Universe,
    Character,
    Fork,
    Activate,
    AutoTitle,
}

fn new_chat(s: &mut State) {
    if s.activating_session() {
        return;
    }
    let Some(speaker) = crate::chat::new_chat_character(s) else {
        s.navigate(Screen::Cards);
        return;
    };
    // A scoped conversation can have a different speaker from the stage.
    let metadata = json!({"characterId": speaker});
    let Some(request) = begin_session_write(s, false) else {
        return;
    };
    s.task(
        move |runtime| async move {
            runtime
                .create_session_with_metadata("New chat", metadata)
                .await
        },
        move |s, result| {
            let current = finish_session_write(s, request);
            match result {
                Ok(row) if current && s.interactive() => s.open_created_session(row),
                Ok(row) => {
                    put_session(s, row);
                    refresh_sessions(s);
                }
                Err(error) if current => {
                    s.library.error = Some(format!("Could not create a conversation. {error}"));
                }
                Err(_) => {}
            }
        },
    );
}

fn save_session(s: &mut State, action: SessionAction) {
    let Some(editor) = &s.library.session else {
        return;
    };
    let id = editor.saved.as_ref().map(|session| session.id.clone());
    let fork_source = if matches!(action, SessionAction::Fork) {
        id.clone()
    } else {
        None
    };
    s.library.status = None;
    let value = match action {
        SessionAction::Rename => editor.title.text.trim().to_owned(),
        SessionAction::Universe => editor.universe.text.trim().to_owned(),
        SessionAction::Character => editor.character.text.trim().to_owned(),
        _ => String::new(),
    };
    if matches!(
        action,
        SessionAction::Rename | SessionAction::Universe | SessionAction::Character
    ) && value.is_empty()
    {
        s.library.error = Some(
            match action {
                SessionAction::Rename => "A title is required.",
                SessionAction::Universe => "A universe identifier is required.",
                _ => "A character identifier is required.",
            }
            .into(),
        );
        return;
    }
    let Some(request) = begin_session_write(s, matches!(action, SessionAction::Activate)) else {
        return;
    };
    s.task(
        move |runtime| async move {
            let Some(id) = id else {
                return runtime
                    .create_session(&value)
                    .await
                    .map_err(|error| error.to_string());
            };
            match action {
                SessionAction::Rename => runtime.rename_session(&id, &value).await,
                SessionAction::Universe => runtime.set_session_universe(&id, &value).await,
                SessionAction::Character => runtime.set_session_character(&id, &value).await,
                SessionAction::Fork => runtime.fork_session(&id, ForkPoint::All).await,
                SessionAction::AutoTitle => runtime.auto_title_session(&id).await,
                SessionAction::Activate => {
                    runtime
                        .activate_session(Some(&id))
                        .await
                        .and_then(|session| {
                            session.ok_or(anima_runtime::sessions::SessionError::NotFound)
                        })
                }
            }
            .map_err(|error| error.to_string())
        },
        move |s, result| {
            let current = finish_session_write(s, request);
            match result {
                Ok(session) => {
                    if current {
                        let editor = s.library.session.as_mut().unwrap();
                        s.library.status = Some(if let Some(source) = fork_source {
                            format!(
                                "Forked session {source} into {}. The original is unchanged.",
                                session.id
                            )
                        } else if matches!(action, SessionAction::Activate) {
                            s.library.active = Some(session.id.clone());
                            format!("Activated session {} (\"{}\").", session.id, session.title)
                        } else {
                            format!("Saved \"{}\".", session.title)
                        });
                        // A fork copies stored data only. Keep a dirty source
                        // open rather than moving its unsaved edits to the fork.
                        if !matches!(action, SessionAction::Fork) || !editor.dirty() {
                            editor.reconcile(session.clone(), Some(action));
                        }
                    }
                    put_session(s, session);
                    refresh_sessions(s);
                }
                Err(error) if current => {
                    s.library.error = Some(format!("The conversation was not changed. {error}"));
                }
                Err(_) => {}
            }
        },
    );
}

fn dismiss_delete(s: &mut State) {
    if !s.library.busy {
        s.library.deleting = None;
    }
}

fn delete(s: &mut State) {
    let Some(target) = s.library.deleting.clone() else {
        return;
    };
    let Some(request) = (match target {
        Delete::Card { .. } => begin_write(s),
        Delete::Session { .. } => begin_session_write(s, false),
    }) else {
        return;
    };
    match target {
        Delete::Card { id, name, .. } => {
            let removed = id.clone();
            s.task(move |runtime| async move {
                let deleted = runtime.delete_card(&id).await.map_err(|error| error.to_string())?;
                let cleanup = runtime.update::<CardsSettings>(move |settings| {
                    if settings.active_card_id == id { settings.active_card_id.clear(); }
                }).await.err().map(|error| error.to_string());
                Ok::<_, String>((deleted, cleanup))
            }, move |s, result| {
                match result {
                    Ok((deleted, cleanup)) => {
                        s.cards.retain(|card| card.id != removed);
                        if s.screen == Screen::Cards {
                            s.library.rows.retain(|row| row.id != removed);
                        }
                        if !finish(s, request) { return; }
                        if s.library.card.as_ref()
                            .and_then(|editor| editor.saved.as_ref())
                            .is_some_and(|saved| saved.id == removed)
                        {
                            s.library.card = None;
                        }
                        s.library.deleting = None;
                        s.library.status = Some(if deleted { format!("Deleted \"{name}\".") } else { format!("\"{name}\" was already gone.") });
                        s.refresh();
                        if let Some(error) = cleanup { s.library.error = Some(format!("The character is gone, but its saved stage selection could not be cleared. {error}")); }
                    }
                    Err(error) => if finish(s, request) {
                        s.library.deleting = None;
                        s.library.error = Some(format!("The character was not deleted. {error}"));
                    },
                }
            });
        }
        Delete::Session { id, name } => {
            let removed = id.clone();
            s.task(
                move |runtime| async move { runtime.delete_session(&id).await },
                move |s, result| {
                    let current = finish_session_write(s, request);
                    match result {
                        Ok(deleted) => {
                            s.sessions.retain(|session| session.id != removed);
                            if s.screen == Screen::Sessions {
                                s.library.rows.retain(|row| row.id != removed);
                                if s.library.active.as_ref() == Some(&removed) {
                                    s.library.active = None;
                                }
                                if s.library
                                    .session
                                    .as_ref()
                                    .and_then(|editor| editor.saved.as_ref())
                                    .is_some_and(|row| row.id == removed)
                                {
                                    s.library.session = None;
                                    s.library.deleting = None;
                                }
                            }
                            if current {
                                s.library.status = Some(if deleted {
                                    format!("Deleted session {removed} (\"{name}\").")
                                } else {
                                    format!("Session {removed} was already gone.")
                                });
                            }
                            refresh_sessions(s);
                            s.refresh();
                        }
                        Err(error) if current => {
                            s.library.deleting = None;
                            s.library.error =
                                Some(format!("The conversation was not deleted. {error}"));
                        }
                        Err(_) => {}
                    }
                },
            );
        }
    }
}

fn file_button(
    s: &State,
    key: &str,
    label: &str,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    theme::tx_button(&s.theme, key, label, action).disabled(
        s.library.busy || !s.ready() || (s.screen == Screen::Sessions && s.library.writing_session),
    )
}

fn pick_session_import(s: &mut State, tx: &mut Tx) {
    if !s.interactive() || s.screen != Screen::Sessions || s.library.writing_session {
        return;
    }
    let Some(request) = begin(s) else {
        return;
    };
    let operation = data::ImportOperation::default();
    s.library.session_import = Some(SessionImport::Reading(operation.clone()));
    let mut options = FileDialogOptions::new().add_to_recent(false);
    options.title = "Import conversation".into();
    let options = options.filter("Conversation", &["jsonl"]);
    tx.pick_file(options, move |s: &mut State, result, _| {
        if !current_import(s, request) {
            return;
        }
        let file = match result {
            Ok(Some(file)) => file,
            Ok(None) => {
                s.library.retire_action();
                s.library.status = Some(data::SESSION_IMPORT_CANCELLED.into());
                return;
            }
            Err(_) => {
                s.library.retire_action();
                s.library.error = Some("The file picker could not open. Try again.".into());
                return;
            }
        };
        s.task_with_tx(
            move |runtime| async move {
                data::prepare_import(&runtime, file, data::DocumentKind::Session, &operation).await
            },
            move |s, result, tx| {
                if !current_import(s, request) {
                    return;
                }
                match result {
                    Ok(pending) => {
                        s.library.session_import = Some(SessionImport::Review(pending));
                        tx.focus("session-import-cancel", true);
                    }
                    Err(error) => {
                        s.library.retire_action();
                        s.library.error = Some(match error {
                            data::DocumentError::Unsupported => {
                                "Choose a JSONL conversation export.".into()
                            }
                            data::DocumentError::Read => {
                                "Nothing was imported. The selected document could not be read completely.".into()
                            }
                            _ => error.to_string(),
                        });
                    }
                }
            },
        );
    });
}

fn current_import(s: &State, request: u64) -> bool {
    s.interactive() && s.screen == Screen::Sessions && s.library.request == request
}

fn cancel_import(s: &mut State, request: u64) {
    if current_import(s, request) && s.library.cancel_session_import() {
        s.library.status = Some(data::DocumentError::Cancelled.to_string());
    }
}

fn confirm_import(s: &mut State) {
    if s.screen != Screen::Sessions || s.library.writing_session {
        return;
    }
    let Some(SessionImport::Review(pending)) = s.library.session_import.take() else {
        return;
    };
    // The picker holds this request busy through review. Retire held presses
    // (fork, etc.) without re-entering the busy gate, then hand off.
    s.library.request = s.library.request.wrapping_add(1);
    let request = s.library.request;
    s.library.busy = true;
    s.library.error = None;
    s.library.status = None;
    s.library.invalidate_list();
    s.library.messages.invalidate();
    s.library.writing_session = true;
    // Keep this request busy across the handoff. Only confirmation owns a
    // shutdown gate; a picker or blocked provider read must not hold Quit.
    s.library.session_import = Some(SessionImport::Applying);
    s.task(
        move |runtime| async move { data::apply_import(&runtime, pending).await },
        move |s, result| {
            let current = finish_session_write(s, request);
            if !s.interactive() {
                return;
            }
            if result.as_ref().is_ok_and(data::ImportReport::applied) {
                refresh_sessions(s);
            }
            if current {
                s.library.session_import = None;
                match result {
                    Ok(report) => s.library.status = Some(report.receipt()),
                    Err(error) => s.library.error = Some(error.to_string()),
                }
            }
        },
    );
}

fn pick_card_import(s: &mut State, tx: &mut Tx) {
    let Some(request) = begin_picker(s) else {
        return;
    };
    let mut options = FileDialogOptions::new().add_to_recent(false);
    options.title = "Import character".into();
    let options = options.filter("Character cards", &["json", "png"]);
    tx.pick_file(options, move |s: &mut State, result, _| {
        if s.library.request != request {
            return;
        }
        s.library.pending_picker = None;
        match result {
            Ok(None) => {
                finish(s, request);
            }
            Err(_) => {
                finish(s, request);
                s.library.error = Some("The file picker could not open. Try again.".into());
            }
            Ok(Some(file)) => {
                let png = match file.extension() {
                    Some(ext) if ext.eq_ignore_ascii_case("png") => true,
                    Some(ext) if ext.eq_ignore_ascii_case("json") => false,
                    _ => {
                        finish(s, request);
                        s.library.error = Some("Choose a JSON or PNG character card.".into());
                        return;
                    }
                };
                s.library.pending_transfers += 1;
                s.task(
                    move |runtime| async move {
                        let bytes = tokio::task::spawn_blocking(move || read_card(file))
                            .await
                            .map_err(|_| "The selected document could not be read.".to_owned())??;
                        let source = if png {
                            CardImport::Png(bytes)
                        } else {
                            let document = String::from_utf8(bytes)
                                .map_err(|_| "The card file is not UTF-8 JSON.".to_owned())?;
                            CardImport::from_json_input(document)
                                .map_err(|error| error.to_string())?
                        };
                        runtime
                            .import_card(source)
                            .await
                            .map_err(|error| error.to_string())
                    },
                    move |s, result| finish_card_import(s, request, result, false),
                );
            }
        }
    });
}

fn read_card(file: FileHandle) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let limit = CARD_IMPORT_MAX_BYTES;
    let size = file.size();
    if size.is_some_and(|size| size > limit as u64) {
        return Err(format!(
            "The document exceeds the {limit} byte import limit."
        ));
    }
    let mut bytes = Vec::new();
    file.reader()
        .map_err(|_| "The selected document could not be opened.".to_owned())?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "The selected document could not be read completely.".to_owned())?;
    if bytes.len() > limit {
        return Err(format!(
            "The document exceeds the {limit} byte import limit."
        ));
    }
    if bytes.is_empty() {
        return Err("The selected document is empty.".into());
    }
    if size.is_some_and(|size| size != bytes.len() as u64) {
        return Err("The document changed or was only partially read. Choose it again.".into());
    }
    Ok(bytes)
}

fn finish_card_import(
    s: &mut State,
    request: u64,
    result: Result<CardImportOutcome, String>,
    from_editor: bool,
) {
    s.library.pending_transfers -= 1;
    match result {
        Ok(outcome) => {
            let (card, renamed) = match outcome {
                CardImportOutcome::Imported(card) => (card, false),
                CardImportOutcome::Renamed(card) => (card, true),
            };
            if !finish(s, request) {
                put_card(s, card);
                return;
            }
            s.library.status = Some(if renamed {
                format!(
                    "Imported as \"{}\" to keep your existing character.",
                    card.name
                )
            } else {
                format!("Imported \"{}\".", card.name)
            });
            // File import adds a library row; only importing the editor's own JSON
            // submits that form. Keep any other open editor, even a new character.
            if from_editor || s.library.card.is_none() {
                s.library.card = Some(CardEditor::open(card.clone(), CardMetadata::default()));
            }
            put_card(s, card);
            refresh(s);
        }
        Err(error) => {
            if finish(s, request) {
                s.library.error = Some(format!("Nothing was imported. {error}"));
            }
        }
    }
}

fn import_json(s: &mut State) {
    let Some(editor) = &s.library.card else {
        return;
    };
    if editor.document.text.len() > CARD_IMPORT_MAX_BYTES {
        s.library.error = Some(anima_runtime::cards::CardError::TooLarge.to_string());
        return;
    }
    let document = editor.document.text.clone();
    let Some(request) = begin_write(s) else {
        return;
    };
    s.library.pending_transfers += 1;
    s.task(
        move |runtime| async move {
            runtime
                .import_card(
                    CardImport::from_json_input(document).map_err(|error| error.to_string())?,
                )
                .await
                .map_err(|error| error.to_string())
        },
        move |s, result| finish_card_import(s, request, result, true),
    );
}

enum Export {
    Card(anima_runtime::cards::CardExport),
    Session(String),
}

// Imported identifiers need not be portable file stems. Even with a .json
// extension, device names remain reserved on Windows.
fn card_export_stem(id: &str) -> &str {
    if id.len() > 80
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return "character";
    }
    let reserved = match id.len() {
        3 => ["CON", "PRN", "AUX", "NUL"]
            .iter()
            .any(|name| id.eq_ignore_ascii_case(name)),
        4 if matches!(id.as_bytes()[3], b'1'..=b'9') => {
            id[..3].eq_ignore_ascii_case("COM") || id[..3].eq_ignore_ascii_case("LPT")
        }
        _ => false,
    };
    if reserved { "character" } else { id }
}

fn pick_export(s: &mut State, tx: &mut Tx, cards: bool) {
    let selected = if cards {
        s.library
            .card
            .as_ref()
            .and_then(|editor| editor.saved.as_ref())
            .map(|card| &card.id)
    } else {
        s.library
            .session
            .as_ref()
            .filter(|editor| search::can_open(s, editor))
            .and_then(|editor| editor.saved.as_ref())
            .map(|session| &session.id)
    };
    let Some(id) = selected.cloned() else {
        return;
    };
    if !cards && id.trim().is_empty() {
        s.library.status = None;
        s.library.error = Some("Choose a session before exporting.".into());
        return;
    }
    let Some(request) = begin_picker(s) else {
        return;
    };
    let mut options = FileDialogOptions::new().add_to_recent(false);
    options.title = "Export saved document".into();
    if !cards {
        options.file_name = Some(crate::data::session_export_filename(&id));
        pick_destination(
            tx,
            request,
            options.filter("Conversation JSONL", &["jsonl"]),
            Export::Session(id),
        );
        return;
    }

    options.file_name = Some(format!("{}.json", card_export_stem(&id)));
    let options = options.filter("Character JSON", &["json", "application/json"]);
    // The preflight and the unanswered chooser share the same cancellation fence.
    s.task_with_tx(
        move |runtime| async move { runtime.prepare_card_export(&id).await },
        move |s, result, tx| {
            if !s.interactive() || s.library.request != request {
                return;
            }
            match result {
                // Rune cannot present a new chooser on a hidden window. Once it
                // has opened, a temporary picker-induced blur is not cancellation.
                Ok(_) if s.window_hidden() => cancel_picker(s),
                Ok(card) => pick_destination(tx, request, options, Export::Card(card)),
                Err(error) => {
                    s.library.pending_picker = None;
                    finish(s, request);
                    s.library.error =
                        Some(format!("Could not export the saved character. {error}"));
                }
            }
        },
    );
}

fn pick_destination(tx: &mut Tx, request: u64, options: FileDialogOptions, source: Export) {
    tx.pick_save_file(options, move |s: &mut State, result, _| {
        if !s.interactive() || s.library.request != request {
            return;
        }
        s.library.pending_picker = None;
        match result {
            Ok(None) => {
                finish(s, request);
                if let Export::Session(id) = source {
                    s.library.status = Some(crate::data::session_export_cancelled(&id));
                }
            }
            Err(_) => {
                finish(s, request);
                s.library.error =
                    Some("The save picker could not open. Nothing was exported.".into());
            }
            Ok(Some(file)) => {
                s.library.pending_transfers += 1;
                s.task(
                    move |runtime| save_export(runtime, source, file),
                    move |s, result| {
                        // The drain receipt is independent of the editor identity.
                        s.library.pending_transfers -= 1;
                        if !finish(s, request) {
                            return;
                        }
                        match result {
                            Ok(receipt) => s.library.status = Some(receipt),
                            Err(error) => s.library.error = Some(error),
                        }
                    },
                );
            }
        }
    });
}

async fn save_export(
    runtime: anima_runtime::RuntimeHandle,
    source: Export,
    file: FileHandle,
) -> Result<String, String> {
    let snapshot = match source {
        Export::Session(id) => {
            let mut receipt = crate::data::save_session_export(&runtime, file, id)
                .await
                .map_err(|error| error.to_string())?;
            receipt.push_str(" Unsaved edits were not included.");
            return Ok(receipt);
        }
        Export::Card(snapshot) => snapshot,
    };
    let file = if let Some(path) = file.path() {
        snapshot
            .save(path.to_owned())
            .await
            .map_err(|error| error.to_string())?;
        file
    } else {
        let bytes = snapshot.into_bytes();
        tokio::task::spawn_blocking(move || file.write_bytes(&bytes).map(|()| file))
            .await
            .map_err(|_| "The export could not be saved.".to_owned())?
            .map_err(|_| {
                "The export could not be saved completely. Choose a destination and try again."
                    .to_owned()
            })?
    };
    let mut receipt = String::from("Saved document exported. Unsaved edits were not included.");
    {
        // Only a local success receipt may show the chosen path. Provider names
        // are display labels, never a source of directory or URI information.
        const MAX_LOCATION: usize = 160;
        const LABEL: &str = " Saved to: ";
        let name = file.name();
        let location = file
            .path()
            .and_then(std::path::Path::to_str)
            .filter(|path| path.len() <= MAX_LOCATION)
            .or_else(|| {
                (!name.is_empty()
                    && name.len() <= MAX_LOCATION
                    && !name.contains(['/', '\\', ':', '?', '#']))
                .then_some(name)
            });
        if let Some(location) = location {
            let start = receipt.len();
            receipt.push_str(LABEL);
            crate::data::append_document_location(&mut receipt, location);
            if receipt.len() > start + LABEL.len() + MAX_LOCATION {
                receipt.truncate(start);
            }
        }
    }
    Ok(receipt)
}

fn field(
    s: &State,
    key: &str,
    label: &str,
    value: &TextEdit,
    edit: fn(&mut State) -> &mut TextEdit,
) -> El {
    theme::field(&s.theme, key, label, value, edit).disabled(s.library.busy)
}

fn multiline(
    s: &State,
    key: &str,
    label: &str,
    value: &TextEdit,
    edit: fn(&mut State) -> &mut TextEdit,
    height: f32,
) -> El {
    col()
        .w_full()
        .gap(8.0)
        .child(theme::hint(&s.theme, label))
        .child(
            text_input(value, rune::tok::type_::BODY)
                .key(key)
                .label(label)
                .return_inserts_newline(true)
                .indent_with_tab(false)
                .w_full()
                .h(height)
                .padding(12.0)
                .radius(12.0)
                .color(s.theme.text)
                .fill(s.theme.subtle)
                .border(1.0, s.theme.border)
                .focus_border(s.theme.accent)
                .on_edit(edit)
                .disabled(s.library.busy),
        )
}

fn actions(compact: bool) -> El {
    if compact {
        col().w_full().gap(8.0)
    } else {
        row().w_full().gap(8.0)
    }
}

// The runtime trims identifiers. A malformed imported row must never act on
// a different, canonical card just because their trimmed identifiers match.
fn canonical_card_id(id: &str) -> bool {
    !id.is_empty() && id.trim() == id
}

fn card_delete_button(s: &State, key: &str, label: &str, id: &str, name: &str) -> El {
    let valid = canonical_card_id(id);
    let target = Delete::Card {
        id: id.to_owned(),
        name: name.to_owned(),
        return_to: key.to_owned(),
    };
    theme::button(&s.theme, key, label, move |s| {
        if !valid || !s.ready() || s.library.busy {
            return;
        }
        // Reopening even the same card must retire a held confirmation press.
        s.library.request = s.library.request.wrapping_add(1);
        s.library.error = None;
        s.library.status = None;
        s.library.deleting = Some(target.clone());
    })
    .disabled(!valid || !s.ready() || s.library.busy)
}

fn generation_toggle(s: &State, enabled: bool) -> El {
    // A held press must not toggle a replacement draft, even New → New.
    let request = s.library.request;
    let label = if enabled {
        "Use generation overrides · On"
    } else {
        "Use generation overrides · Off"
    };
    col()
        .key(format!("card-generation-choice-{request}"))
        .w_full()
        .child(
            theme::wrapping_button(
                &s.theme,
                "card-generation-enabled",
                label,
                false,
                move |s| {
                    if s.library.request == request
                        && !s.library.busy
                        && let Some(editor) = &mut s.library.card
                    {
                        editor.generation_enabled = !editor.generation_enabled;
                    }
                },
            )
            .role("checkbox")
            .label("Use generation overrides")
            .checked(enabled)
            .disabled(s.library.busy),
        )
}

fn card_form(s: &State, editor: &CardEditor, compact: bool) -> El {
    let saved = editor.saved.as_ref();
    let title = saved.map_or("New character", |card| card.name.as_str());
    let mut form = col()
        .key(if saved.is_some() {
            "card-detail"
        } else {
            "card-editor"
        })
        .role("region")
        .label(title)
        .w_full()
        .gap(16.0)
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(theme::button(
                    &s.theme,
                    "card-close",
                    "Back to characters",
                    reset_editor,
                ))
                .child(theme::title(&s.theme, title)),
        )
        .child(field(s, "card-name", "Name", &editor.name, |s| {
            &mut s.library.card.as_mut().unwrap().name
        }))
        .child(
            theme::primary(
                &s.theme,
                "card-save",
                if saved.is_some() {
                    "Save character"
                } else {
                    "Create character"
                },
                save_card,
            )
            .disabled(s.library.busy),
        );
    if let Some(card) = saved {
        let id = card.id.clone();
        form = form.child(actions(compact)
            .child(theme::button(&s.theme, "card-chat", "Chat with this character", move |s| s.start_chat(id.clone())).disabled(s.library.busy))
            .child(theme::button(&s.theme, "card-activate", "Use on stage", activate_card).disabled(s.library.busy)))
            .child(theme::hint(&s.theme, "Chat selection affects only the conversation. Use on stage saves your companion selection."))
            .child(actions(compact)
                .key(format!("card-flags-{}-{}", s.library.flags_epoch, card.id))
                .child(theme::button(&s.theme, "card-liked", if editor.metadata.liked { "Liked" } else { "Like" }, |s| set_metadata(s, true)).role("checkbox").label("Liked").checked(editor.metadata.liked).disabled(s.library.busy))
                .child(theme::button(&s.theme, "card-bookmarked", if editor.metadata.bookmarked { "Bookmarked" } else { "Bookmark" }, |s| set_metadata(s, false)).role("checkbox").label("Bookmarked").checked(editor.metadata.bookmarked).disabled(s.library.busy)))
            .child(actions(compact)
                .child(file_button(s, "card-export", "Export saved JSON", |s, tx| pick_export(s, tx, true)))
                .child(card_delete_button(s, "card-delete", "Delete character", &card.id, &card.name)));
    }
    form = form.child(multiline(s, "card-description", "Description", &editor.description, |s| &mut s.library.card.as_mut().unwrap().description, 96.0))
        .child(field(s, "card-personality", "Personality", &editor.personality, |s| &mut s.library.card.as_mut().unwrap().personality))
        .child(field(s, "card-scenario", "Scenario", &editor.scenario, |s| &mut s.library.card.as_mut().unwrap().scenario))
        .child(multiline(s, "card-system", "System prompt", &editor.system, |s| &mut s.library.card.as_mut().unwrap().system, 80.0))
        .child(multiline(s, "card-greeting", "First greeting", &editor.greeting, |s| &mut s.library.card.as_mut().unwrap().greeting, 80.0))
        .child(theme::title(&s.theme, "Generation settings"))
        .child(generation_toggle(s, editor.generation_enabled))
        .child(theme::hint(&s.theme, "Use this character’s maximum tokens, temperature and Top P in chat. Only positive whole numbers set a token limit. Turning this off keeps the values. Clear a field to remove its value."))
        .child(field(s, "card-max-tokens", "Maximum tokens", &editor.numbers[0].input, |s| &mut s.library.card.as_mut().unwrap().numbers[0].input))
        .child(field(s, "card-temperature", "Temperature", &editor.numbers[1].input, |s| &mut s.library.card.as_mut().unwrap().numbers[1].input))
        .child(field(s, "card-top-p", "Top P", &editor.numbers[2].input, |s| &mut s.library.card.as_mut().unwrap().numbers[2].input))
        .child(field(s, "card-context-width", "Context width", &editor.numbers[3].input, |s| &mut s.library.card.as_mut().unwrap().numbers[3].input))
        .child(field(s, "card-compaction", "Compaction strategy (none, prune, winnow or distill)", &editor.compaction.input, |s| &mut s.library.card.as_mut().unwrap().compaction.input))
        .child(theme::hint(&s.theme, "On Save, changed fields update the JSON below. For unchanged fields, including those reset to their original values, the JSON takes precedence. Later greetings and vendor data are kept."))
        .child(multiline(s, "card-document", "Full JSON document", &editor.document, |s| &mut s.library.card.as_mut().unwrap().document, 240.0));
    if saved.is_none() {
        form = form.child(
            theme::button(
                &s.theme,
                "card-import-json",
                "Import this JSON as a new character",
                import_json,
            )
            .disabled(s.library.busy),
        );
    }
    if (saved.is_some() || editor.document.text.len() <= CARD_IMPORT_MAX_BYTES)
        && let Ok(value) = serde_json::from_str::<Value>(&editor.document.text)
        && let Some(items) = outfits(&value)
    {
        let saved_document =
            saved.and_then(|card| serde_json::from_str::<Value>(&card.document).ok());
        let saved_outfits = saved_document.as_ref().and_then(outfits);
        form = form.child(theme::title(&s.theme, "Outfits"));
        for (index, outfit) in items.iter().enumerate() {
            let Some(id) = outfit.get("id").and_then(Value::as_str) else {
                continue;
            };
            let label = outfit.get("name").and_then(Value::as_str).unwrap_or(id);
            let selected = saved_outfits.is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("id").and_then(Value::as_str) == Some(id)
                        && item.get("defaultEnabled").and_then(Value::as_bool) == Some(true)
                })
            });
            let id = id.to_owned();
            form = form.child(
                theme::button(&s.theme, &format!("card-outfit-{index}"), label, move |s| {
                    choose_outfit(s, id.clone())
                })
                .role("radio")
                .checked(selected)
                .disabled(s.library.busy || saved.is_none()),
            );
        }
    }
    form
}

fn session_form(s: &State, editor: &SessionEditor, compact: bool) -> El {
    let busy = s.library.busy || s.library.writing_session || !search::can_open(s, editor);
    // A profile refresh can replace the history under a selected ID. Retire
    // held actions, but never remount the title or scope editors mid-edit.
    let action = |group: &str, control: El| {
        if editor.search_owner.is_some() {
            s.library.messages.detail_action(group, control)
        } else {
            control
        }
    };
    let saved = editor.saved.as_ref();
    let title = saved.map_or("New conversation", |session| session.title.as_str());
    let mut form = col()
        .key(if saved.is_some() {
            "session-detail"
        } else {
            "session-editor"
        })
        .role("region")
        .label(title)
        .w_full()
        .gap(16.0)
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(theme::button(
                    &s.theme,
                    "session-close",
                    "Back to conversations",
                    reset_editor,
                ))
                .child(theme::title(&s.theme, title)),
        )
        .child(field(s, "session-title", "Title", &editor.title, |s| {
            &mut s.library.session.as_mut().unwrap().title
        }))
        .child(action(
            "title",
            theme::primary(
                &s.theme,
                "session-rename",
                if saved.is_some() {
                    "Save title"
                } else {
                    "Create conversation"
                },
                |s| save_session(s, SessionAction::Rename),
            )
            .disabled(busy),
        ));
    if let Some(session) = saved {
        let id = session.id.clone();
        let delete_id = session.id.clone();
        let delete_name = session.title.clone();
        form = form
            .child(theme::hint(&s.theme, &session.id))
            .child(action(
                "open",
                actions(compact)
                    .child(
                        theme::primary(&s.theme, "session-open", "Open chat", move |s| {
                            if !s.library.session.as_ref().is_some_and(|editor| {
                                editor.saved.as_ref().is_some_and(|row| row.id == id)
                                    && search::can_open(s, editor)
                            }) {
                                return;
                            }
                            if s.sessions.iter().any(|row| row.id == id) {
                                s.open_session(id.clone());
                            } else if let Some(row) = s
                                .library
                                .session
                                .as_ref()
                                .and_then(|editor| editor.saved.as_ref())
                                .filter(|row| row.id == id)
                            {
                                s.open_created_session(row.clone());
                            }
                        })
                        .disabled(busy || s.activating_session()),
                    )
                    .child(
                        theme::button(&s.theme, "session-activate", "Make active", |s| {
                            save_session(s, SessionAction::Activate)
                        })
                        .disabled(busy || s.activating_session()),
                    ),
            ))
            .child(action(
                "history",
                actions(compact)
                    .child(
                        theme::button(&s.theme, "session-fork", "Fork conversation", |s| {
                            save_session(s, SessionAction::Fork)
                        })
                        .disabled(busy),
                    )
                    .child(
                        theme::button(
                            &s.theme,
                            "session-auto-title",
                            "Use a title from messages",
                            |s| save_session(s, SessionAction::AutoTitle),
                        )
                        .disabled(busy),
                    ),
            ))
            .child(field(
                s,
                "session-universe",
                "Universe identifier",
                &editor.universe,
                |s| &mut s.library.session.as_mut().unwrap().universe,
            ))
            .child(theme::hint(
                &s.theme,
                "Changing universe also retags memory associated with the previous universe.",
            ))
            .child(action(
                "universe",
                theme::button(&s.theme, "session-set-universe", "Save universe", |s| {
                    save_session(s, SessionAction::Universe)
                })
                .disabled(busy),
            ))
            .child(field(
                s,
                "session-character",
                "Character identifier",
                &editor.character,
                |s| &mut s.library.session.as_mut().unwrap().character,
            ))
            .child(action(
                "character",
                theme::button(&s.theme, "session-set-character", "Save character", |s| {
                    save_session(s, SessionAction::Character)
                })
                .disabled(busy),
            ))
            .child(action(
                "transfer",
                actions(compact)
                    .child(
                        theme::tx_button(&s.theme, "session-export", "Export JSONL", |s, tx| {
                            pick_export(s, tx, false)
                        })
                        .disabled(busy || !s.ready()),
                    )
                    .child(
                        theme::button(
                            &s.theme,
                            "session-delete",
                            "Delete conversation",
                            move |s| {
                                s.library.request = s.library.request.wrapping_add(1);
                                s.library.error = None;
                                s.library.status = None;
                                s.library.deleting = Some(Delete::Session {
                                    id: delete_id.clone(),
                                    name: delete_name.clone(),
                                })
                            },
                        )
                        .disabled(busy),
                    ),
            ));
    }
    // A fork or reselection can replace the target without changing a single
    // visible label. Retire held presses on the old editor, not just its text.
    col()
        .key(format!("session-actions-{}", s.library.request))
        .w_full()
        .child(form)
}

fn matches(query: &str, title: &str, id: &str) -> bool {
    query.is_empty() || title.to_lowercase().contains(query) || id.to_lowercase().contains(query)
}

fn import_review(s: &State, cx: &mut Cx<State>, pending: &data::PendingImport) -> El {
    let t = &s.theme;
    let request = s.library.request;
    let title = "Review conversation import";
    let [top, right, bottom, left] = cx.safe_area();
    let bottom = bottom.max(cx.keyboard_inset());
    let width = cx.window_size().0 - left - right;
    let margin = ((width - 560.0) / 2.0).max(0.0);
    let compact = width < 480.0;
    // The dialog's default return target must be safe for a repeated Enter
    // while Import file is disabled. Only dismissal returns to the picker.
    let dismiss = move |s: &mut State, tx: &mut Tx| {
        if current_import(s, request)
            && matches!(s.library.session_import, Some(SessionImport::Review(_)))
        {
            cancel_import(s, request);
            tx.focus("library-import-file", tx.by_keys());
        }
    };
    let cancel = theme::tx_button(t, "session-import-cancel", "Cancel", dismiss);
    let confirm = theme::wrapping_button(
        t,
        "session-import-confirm",
        "Import this document",
        true,
        move |s| confirm_import(s),
    );
    let dialog = col()
        .key("session-import-review")
        .role("dialog")
        .label(title)
        .modal_tx(false, dismiss)
        .focus_return("library-working")
        .key_layer(move |s: &mut State, event, tx| {
            if !matches!(event.key, rune::Key::BrowserBack) {
                return false;
            }
            dismiss(s, tx);
            true
        })
        .on_back_gesture(move |s: &mut State, event, tx| {
            if matches!(event, rune::BackGestureEvent::Committed) {
                dismiss(s, tx);
            }
            true
        })
        .pin(
            Some(left + margin),
            Some(top),
            Some(right + margin),
            Some(bottom),
        )
        .min_h(0.0)
        .padding(16.0)
        .gap(16.0)
        .fill(t.surface)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(theme::title(t, title).w_full().min_w(0.0).wrap_anywhere())
        .child(
            text(pending.review())
                .key("session-import-warning")
                .color(t.text)
                .w_full()
                .min_w(0.0)
                .wrap_anywhere(),
        )
        .child(
            actions(compact)
                .child(if compact { cancel.w_full() } else { cancel })
                .child(if compact { confirm.w_full() } else { confirm }),
        );
    // A fresh scroll and press lifetime even for identical reviews.
    col()
        .key(format!("session-import-{request}"))
        .w_full()
        .h_full()
        .fill(t.bg)
        .child(dialog)
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    if let Some(SessionImport::Review(pending)) = &s.library.session_import {
        return import_review(s, cx, pending);
    }
    let cards = s.screen == Screen::Cards;
    let compact = cx.core.window_size.0 < 768.0;
    let t = &s.theme;
    if let Some(target) = &s.library.deleting {
        let (title, description, return_to) = match target {
            Delete::Card {
                id,
                name,
                return_to,
            } => (
                format!("Delete \"{name}\" ({id})? This cannot be undone."),
                "This removes the character and its library flags. Conversations stay.",
                return_to.as_str(),
            ),
            Delete::Session { name, .. } => (
                format!("Delete \"{name}\"?"),
                "This permanently removes this conversation and its messages. Other conversations stay.",
                "session-delete",
            ),
        };
        let mut dialog = col()
            .key("library-delete-confirmation")
            .role("dialog")
            .label(title.as_str())
            .modal(false, dismiss_delete)
            .focus_return(return_to)
            .key_layer(|s: &mut State, event, _| {
                if !matches!(event.key, rune::Key::BrowserBack) {
                    return false;
                }
                dismiss_delete(s);
                true
            })
            .on_back_gesture(|s: &mut State, event, _| {
                if matches!(event, rune::BackGestureEvent::Committed) {
                    dismiss_delete(s);
                }
                true
            })
            .w_full()
            .h_full()
            .padding(24.0)
            .gap(16.0)
            .fill(t.bg)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(theme::title(t, &title).w_full().min_w(0.0).wrap_anywhere())
            .child(theme::hint(t, description))
            .child(
                actions(compact)
                    .key(format!("delete-actions-{}", s.library.request))
                    .child(
                        theme::button(t, "library-delete-cancel", "Cancel", dismiss_delete)
                            .disabled(s.library.busy),
                    )
                    .child(
                        theme::primary(t, "library-delete-confirm", "Delete", delete)
                            .disabled(s.library.busy),
                    ),
            );
        if s.library.busy {
            dialog = dialog.child(
                theme::hint(t, "Deleting…")
                    .key("library-working")
                    .role("status"),
            );
        }
        if let Some(error) = &s.library.error {
            dialog = dialog.child(
                text(error.clone())
                    .key("library-error")
                    .role("alert")
                    .color(t.danger)
                    .wrap(),
            );
        }
        return dialog;
    }
    let detail = if cards {
        s.library
            .card
            .as_ref()
            .map(|editor| card_form(s, editor, compact))
    } else {
        s.library
            .session
            .as_ref()
            .map(|editor| session_form(s, editor, compact))
    };
    let mut content = col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(16.0)
        .gap(16.0)
        .fill(t.bg)
        .child(
            row()
                .w_full()
                .gap(16.0)
                .center_y()
                .child(theme::back(t))
                .child(
                    theme::title(t, if cards { "Characters" } else { "Conversations" })
                        .grow(1.0)
                        .shrink(),
                ),
        );
    let messages = !cards && s.library.messages.active;
    if !messages && (!compact || detail.is_none()) {
        let field = theme::field(
            t,
            "library-search",
            "Search by name or identifier",
            &s.library.search,
            |s| &mut s.library.search,
        );
        content = content.child(if cards {
            field
        } else {
            row()
                .w_full()
                .center_y()
                .gap(8.)
                .child(field.grow(1.).shrink().min_w(0.))
                .child(search::toggle(s))
        });
    }
    if !messages {
        content = content.child(library_controls(s, cards, compact));
    }
    if !cards
        && !messages
        && (!compact || detail.is_none())
        && let Some(summary) = &s.library.totals
    {
        content = content.child(theme::hint(t, summary).key("session-totals"));
    }
    if let Some(message) = &s.library.error {
        content = content.child(
            text(message.clone())
                .key("library-error")
                .role("alert")
                .color(t.danger)
                .wrap(),
        );
    }
    if let Some(message) = &s.library.status {
        content = content.child(
            text(message.clone())
                .key("library-status")
                .role("status")
                .color(t.text)
                .wrap_anywhere()
                .w_full()
                .min_w(0.0),
        );
    }
    if s.library.loading && !messages {
        content = content.child(
            theme::hint(t, "Refreshing your library…")
                .key("library-loading")
                .role("status"),
        );
    }
    if s.library.busy {
        content = content.child(library_working(s));
    }
    if compact && let Some(detail) = detail {
        return content.child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(detail),
        );
    }
    let list = if messages {
        search::results(s)
    } else {
        library_list(s, cards)
    };
    let list = col()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list);
    if compact {
        content.child(list.w_full().grow(1.0))
    } else {
        content.child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .child(list.w(if messages { 336.0 } else { 280.0 }))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_h(0.0)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(detail.unwrap_or_else(|| {
                            theme::hint(
                                t,
                                if cards {
                                    "Choose a character to view or edit its card."
                                } else {
                                    "Choose a conversation to open or manage it."
                                },
                            )
                        })),
                ),
        )
    }
}

fn library_controls(s: &State, cards: bool, compact: bool) -> El {
    let t = &s.theme;
    let controls = actions(compact)
        .child(
            // A background reconciliation must not move keyboard focus to
            // Import file. An explicit refresh supersedes the old list revision.
            theme::button(t, "library-refresh", "Refresh", refresh)
                .disabled(!s.ready() || (!cards && s.library.writing_session)),
        )
        .child(file_button(
            s,
            "library-import-file",
            "Import file",
            if cards {
                pick_card_import
            } else {
                pick_session_import
            },
        ));
    if cards {
        controls.child(
            theme::primary(t, "card-new", "Create character", |s| {
                reset_editor(s);
                s.library.card = Some(CardEditor::new());
            })
            .disabled(!s.ready()),
        )
    } else {
        controls
            .child(
                theme::primary(t, "session-new", "Create conversation", |s| {
                    reset_editor(s);
                    s.library.session = Some(SessionEditor::default());
                })
                .disabled(!s.ready()),
            )
            .child(
                theme::button(t, "session-new-chat", "New chat", new_chat).disabled(
                    !s.ready()
                        || s.library.busy
                        || s.library.writing_session
                        || s.activating_session(),
                ),
            )
    }
}

fn library_working(s: &State) -> El {
    let t = &s.theme;
    let message = match s.library.session_import {
        Some(SessionImport::Reading(_)) => "Choosing or reading a document…",
        Some(SessionImport::Applying) => "Finishing your confirmed transfer…",
        _ => "Working…",
    };
    let working = theme::hint(t, message)
        .key("library-working")
        .role("status")
        .focusable(matches!(
            s.library.session_import,
            Some(SessionImport::Applying)
        ));
    if let Some(SessionImport::Reading(_)) = s.library.session_import {
        let request = s.library.request;
        row()
            .key(format!("session-import-reading-{request}"))
            .w_full()
            .gap(8.0)
            .center_y()
            .child(working.grow(1.0).min_w(0.0))
            .child(theme::button(
                t,
                "session-import-cancel-read",
                "Cancel",
                move |s| cancel_import(s, request),
            ))
    } else {
        working
    }
}

fn library_list(s: &State, cards: bool) -> El {
    let t = &s.theme;
    let query = s.library.search.text.trim().to_lowercase();
    let mut list = col()
        .w_full()
        .gap(8.0)
        .role(if cards { "list" } else { "listbox" })
        .label(if cards { "Characters" } else { "Conversations" });
    let mut count = 0;
    for item in &s.library.rows {
        let (id, label) = (&item.id, &item.label);
        if !matches(&query, label, id) {
            continue;
        }
        count += 1;
        let (kind, selected) = if cards {
            (
                "card",
                s.library
                    .card
                    .as_ref()
                    .and_then(|editor| editor.saved.as_ref())
                    .is_some_and(|saved| saved.id == *id),
            )
        } else {
            (
                "session",
                s.library
                    .session
                    .as_ref()
                    .and_then(|editor| editor.saved.as_ref())
                    .is_some_and(|saved| saved.id == *id),
            )
        };
        let target = id.clone();
        let option = theme::button(
            t,
            &format!("{kind}-{id}"),
            if cards { "Open" } else { label },
            move |s| {
                if cards {
                    edit_card(s, target.clone());
                } else {
                    edit_session(s, target.clone(), None);
                }
            },
        )
        .checked(selected)
        .description(id);
        list = if cards {
            let valid = canonical_card_id(id);
            // Names and imported identifiers can be arbitrarily long. Keep
            // them outside the two independent, fixed-label touch targets.
            let entry = col()
                .key(format!("library-card-row-{id}"))
                .role("listitem")
                .w_full()
                .min_w(0.0)
                .gap(4.0)
                .child(
                    text(label.as_str())
                        .color(t.text)
                        .w_full()
                        .min_w(0.0)
                        .wrap_anywhere(),
                )
                .child(
                    theme::hint(
                        t,
                        if valid {
                            id
                        } else {
                            "Invalid character identifier."
                        },
                    )
                    .w_full()
                    .min_w(0.0)
                    .wrap_anywhere(),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(option.label(label.as_str()).grow(1.0).disabled(!valid))
                        .child(
                            card_delete_button(
                                s,
                                &format!("library-delete-card-{id}"),
                                "Delete",
                                id,
                                label,
                            )
                            .label(format!("Delete {label} ({id})")),
                        ),
                );
            list.child(entry)
        } else {
            // Imported rows can lack an ID. Keep them visible, but never treat
            // a missing identity as the shell's request for a new chat.
            let missing_id = id.trim().is_empty();
            let mut entry = col()
                .key(format!("library-session-row-{id}"))
                .w_full()
                .gap(4.0)
                .child(option.w_full().role("option").disabled(missing_id));
            if missing_id {
                entry = entry.child(theme::hint(
                    t,
                    "Cannot open this conversation: missing identifier.",
                ));
            } else if s.library.active.as_ref() == Some(id) {
                entry = entry.child(theme::hint(t, "Active conversation"));
            }
            list.child(entry.child(theme::hint(t, item.subtitle.as_deref().unwrap_or(id))))
        };
    }
    if count == 0 && !s.library.loading && s.library.error.is_none() {
        list = list.child(
            theme::hint(
                t,
                if s.library.rows.is_empty() {
                    if cards {
                        "No characters yet. Create one or import a character card."
                    } else {
                        "No conversations yet. Start a new chat or import a conversation."
                    }
                } else {
                    "No matching results. Try another name or identifier."
                },
            )
            .key(if s.library.rows.is_empty() {
                "library-empty"
            } else {
                "library-no-matches"
            }),
        );
    }
    if s.library.next.is_some() {
        list = list.child(
            theme::button(
                t,
                "library-load-more",
                if s.library.more {
                    "Loading more…"
                } else {
                    "Load more"
                },
                load_more,
            )
            .disabled(s.library.loading || s.library.more || (!cards && s.library.writing_session)),
        );
    }
    list
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use std::time::{Duration, Instant};

    use anima_runtime::{ProfilePaths, Runtime as Profile, sessions::SessionError};
    use rune::{Env, Key, KeyEvent, Runtime};
    use rusqlite::Connection;

    use super::*;

    const SIZE: (f32, f32) = (1100., 900.);
    const FIRST: &str = "
        with recursive filler(n) as (values(1) union all select n+1 from filler where n<198)
        insert into sessions(rowid,id,title,created_at,updated_at)
        select n+100,'middle-'||n,'Middle '||n,1,400 from filler;
        insert into sessions(rowid,id,title,created_at,updated_at) values
        (12,'alpha','Alpha session',1,500),(11,'beta','Beta session',1,200),
        (10,'gamma','Gamma session',1,200);";
    const DELTA: &str = "
        insert into sessions(rowid,id,title,created_at,updated_at) values (22,'delta','Delta session',1,300);
        with recursive history(n) as (values(1) union all select n+1 from history where n<7)
        insert into messages(id,session_id,role,content,created_at)
        select 'msg-'||n,'delta','user','Message '||n,n from history;";

    fn settled(ui: &mut Runtime<State>) -> String {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(0.);
            let list = &ui.state.library;
            if list.route == Some(Screen::Sessions) && !list.loading && !list.more {
                return ui.accessibility_json().to_string();
            }
            assert!(Instant::now() < end, "conversation list did not settle");
            std::thread::yield_now();
        }
    }

    pub(super) fn library(sql: &str) -> (tempfile::TempDir, Connection, Runtime<State>) {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let profile = Profile::open(paths.clone()).unwrap();
        let db = Connection::open(paths.data.join("airi.sqlite")).unwrap();
        db.execute_batch(sql).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(profile.handle().skip_onboarding())
            .unwrap();
        let mut ui = crate::test_app_with_runtime("sessions", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        assert!(settled(&mut ui).contains("session-totals"));
        (root, db, ui)
    }

    pub(super) fn activate(ui: &mut Runtime<State>, key: &'static str) -> String {
        ui.update(|_, tx| {
            tx.instant();
            tx.scroll_into_view(key);
            tx.focus(key, true);
        });
        ui.frame(0.);
        ui.key(KeyEvent::from(Key::Enter));
        settled(ui)
    }

    // Hold the actual profile result at the UI handoff. No scheduler race,
    // fabricated cursor or fabricated page response is involved.
    fn hold_older(ui: &mut Runtime<State>) -> (u64, Result<LibraryPage, String>) {
        let count = ui.state.library.rows.len() + PAGE;
        let mut pending = None;
        ui.update(|s, _| pending = Some(begin_page(s, count, true)));
        let (revision, request) = pending.unwrap();
        let handle = ui.state.runtime_handle().unwrap();
        let page = ui.state.executor.block_on(request.read(handle, PAGE, None));
        ui.frame(0.);
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Loading more…")
        );
        (revision, page)
    }

    #[test]
    fn older_conversations_append_after_newer_rows() {
        let (_root, _db, mut ui) = library(FIRST);
        let first = ui.accessibility_json().to_string();
        assert!(first.contains("Alpha session") && !first.contains("Gamma session"));
        let next = activate(&mut ui, "library-load-more");
        let alpha = next.find("Alpha session").unwrap();
        let gamma = next.find("Gamma session").unwrap();
        assert!(alpha < gamma);
        assert!(!next.contains("library-load-more"));
    }

    #[test]
    fn older_rows_append_in_order_and_retry_reuses_the_exact_tied_cursor() {
        let (_root, db, mut ui) = library(FIRST);
        db.execute("update sessions set metadata='broken' where id='gamma'", [])
            .unwrap();
        let failed = activate(&mut ui, "library-load-more");
        assert!(failed.contains("Could not load more conversations."));
        assert!(failed.contains("Alpha session") && failed.contains("Beta session"));
        assert!(!failed.contains("Gamma session"));
        // At the same updated_at as the last accepted row (200,11), (200,10)
        // belongs to the retry, but a new (200,13) belongs to the prior page.
        db.execute_batch("update sessions set metadata='{}' where id='gamma';
            insert into sessions(rowid,id,title,created_at,updated_at) values (13,'new','Newer insert',1,200);").unwrap();
        let retry = activate(&mut ui, "library-load-more");
        let alpha = retry.find("Alpha session").unwrap();
        let beta = retry.find("Beta session").unwrap();
        let gamma = retry.find("Gamma session").unwrap();
        assert!(alpha < beta && beta < gamma);
        assert!(!retry.contains("Newer insert"));
        assert!(!retry.contains("library-error") && !retry.contains("library-load-more"));
    }

    #[test]
    fn refresh_rejects_a_late_successful_older_page() {
        let (_root, db, mut ui) = library(FIRST);
        let (revision, page) = hold_older(&mut ui);
        assert_eq!(page.as_ref().unwrap().rows[0].label, "Gamma session");
        db.execute("delete from sessions where id != 'alpha'", [])
            .unwrap();
        let refreshed = activate(&mut ui, "library-refresh");
        assert!(refreshed.contains("Alpha session") && !refreshed.contains("Beta session"));
        ui.update(move |s, _| finish_page(s, revision, page));
        let current = settled(&mut ui);
        assert!(current.contains("Alpha session") && !current.contains("Gamma session"));
        assert!(!current.contains("library-load-more"));
    }

    #[test]
    fn stale_pagination_error_cannot_replace_delta_or_its_new_cursor() {
        let (_root, db, mut ui) = library(FIRST);
        db.execute("update sessions set metadata='broken' where id='gamma'", [])
            .unwrap();
        let (revision, page) = hold_older(&mut ui);
        assert!(page.is_err());
        db.execute_batch(
            "delete from sessions where rowid<100;
            insert into sessions(rowid,id,title,created_at,updated_at) values
            (23,'top','Newest session',1,500),(22,'delta','Delta session',1,300),
            (21,'zeta','Zeta session',1,300);",
        )
        .unwrap();
        let refreshed = activate(&mut ui, "library-refresh");
        assert!(refreshed.contains("Delta session") && !refreshed.contains("Zeta session"));
        ui.update(move |s, _| finish_page(s, revision, page));
        let current = settled(&mut ui);
        assert!(current.contains("Delta session") && !current.contains("library-error"));
        assert!(!current.contains("Alpha session") && !current.contains("Beta session"));
        // (300,21) is reachable from (300,22), never from the old (200,11).
        let next = activate(&mut ui, "library-load-more");
        assert!(next.contains("Delta session") && next.contains("Zeta session"));
        assert!(!next.contains("Gamma session") && !next.contains("library-error"));
    }

    #[test]
    fn failed_refresh_discards_the_held_page_and_releases_load_more_for_retry() {
        let (_root, db, mut ui) = library(FIRST);
        db.execute("update sessions set title='Stale' where id='gamma'", [])
            .unwrap();
        let (revision, page) = hold_older(&mut ui);
        assert_eq!(page.as_ref().unwrap().rows[0].label, "Stale");
        db.execute_batch(
            "update sessions set metadata='broken' where id='alpha';
            update sessions set title='Gamma session' where id='gamma';",
        )
        .unwrap();
        let failed = activate(&mut ui, "library-refresh");
        assert!(failed.contains("Could not refresh conversations."));
        ui.update(move |s, _| finish_page(s, revision, page));
        let current = settled(&mut ui);
        assert!(!current.contains("Stale") && current.contains("library-load-more"));
        let retry = activate(&mut ui, "library-load-more");
        assert!(retry.contains("Gamma session") && retry.contains("Alpha session"));
        assert!(!retry.contains("Stale") && !retry.contains("library-error"));
    }

    #[test]
    fn leaving_the_library_retires_pages_and_a_new_profile_rejects_the_old_cursor() {
        let (_root, db, mut ui) = library(FIRST);
        let Some(PageRequest::Sessions(Some(cursor))) = ui.state.library.next.clone() else {
            panic!("expected a typed conversation cursor")
        };
        let (revision, page) = hold_older(&mut ui);
        assert_eq!(page.as_ref().unwrap().rows[0].label, "Gamma session");
        ui.update(|s, _| s.navigate(Screen::Settings));
        ui.frame(0.);
        db.execute("delete from sessions", []).unwrap();
        db.execute_batch(DELTA).unwrap();
        ui.update(|s, _| s.navigate(Screen::Sessions));
        assert!(settled(&mut ui).contains("Delta session"));
        ui.update(move |s, _| finish_page(s, revision, page));
        let current = settled(&mut ui);
        assert!(
            current.contains("Delta session") && current.contains("Conversations: 1 · Messages: 7")
        );
        for obsolete in [
            "Alpha session",
            "Beta session",
            "Gamma session",
            "library-load-more",
        ] {
            assert!(!current.contains(obsolete));
        }
        // A different profile owns a different shell, not a swappable client.
        let (_new_root, _new_db, mut other) = library(DELTA);
        let runtime = other.state.runtime_handle().unwrap();
        assert!(matches!(
            other
                .state
                .executor
                .block_on(runtime.sessions_page(PageSize::new(PAGE).unwrap(), Some(cursor))),
            Err(SessionError::InvalidCursor)
        ));
        let replacement = settled(&mut other);
        assert!(
            replacement.contains("Delta session")
                && replacement.contains("Conversations: 1 · Messages: 7")
        );
        assert!(!replacement.contains("Gamma session"));
    }

    const CARD_FIRST: &str = r#"
        with recursive filler(n) as (values(1) union all select n+1 from filler where n<198)
        insert into cards(rowid,id,name,document,created_at,updated_at)
        select n+100,'middle-'||n,'Middle '||n,'{"name":"Middle"}',1,400 from filler;
        insert into cards(rowid,id,name,document,created_at,updated_at) values
        (12,'alpha','Alpha character','{"name":"Alpha character"}',1,500),
        (11,'beta','Beta character','{"name":"Beta character"}',1,200),
        (10,'gamma','Gamma character','{"name":"Gamma character"}',1,200);"#;
    const CARD_DRAFT: &str =
        r#"{"name":"Alpha character","privateDraft":{"keep":[true,null,"雪"]}}"#;
    const CARD_REPLACEMENT: &str = r#"
        delete from cards where id in ('beta','gamma');
        insert into cards(rowid,id,name,document,created_at,updated_at) values
        (22,'delta','Delta character','{"name":"Delta character"}',1,300),
        (21,'zeta','Zeta character','{"name":"Zeta character"}',1,300);"#;

    fn settled_cards(ui: &mut Runtime<State>) -> rune::rune_json::Value {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(0.);
            let list = &ui.state.library;
            if list.route == Some(Screen::Cards) && !list.loading && !list.more && !list.busy {
                return ui.accessibility_json();
            }
            assert!(Instant::now() < end, "character list did not settle");
            std::thread::yield_now();
        }
    }

    fn card_page_fixture() -> (tempfile::TempDir, Connection, Runtime<State>) {
        let root = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(root.path()).unwrap();
        let profile = Profile::open(paths.clone()).unwrap();
        let db = Connection::open(paths.data.join("airi.sqlite")).unwrap();
        db.execute_batch(CARD_FIRST).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(profile.handle().skip_onboarding())
            .unwrap();
        let mut ui = crate::test_app_with_runtime("cards", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(true, 1.));
        settled_cards(&mut ui);
        assert_eq!(rendered_card_ids(&ui), card_prefix());
        (root, db, ui)
    }

    fn card_node<'a>(
        tree: &'a rune::rune_json::Value,
        key: &str,
    ) -> Option<&'a rune::rune_json::Value> {
        if tree.get("key").and_then(rune::rune_json::Value::as_str) == Some(key) {
            return Some(tree);
        }
        tree.get("children")?
            .as_array()?
            .iter()
            .find_map(|child| card_node(child, key))
    }

    fn rendered_card_ids(ui: &Runtime<State>) -> Vec<String> {
        fn collect(tree: &rune::rune_json::Value, ids: &mut Vec<String>) {
            if let Some(id) = tree
                .get("key")
                .and_then(rune::rune_json::Value::as_str)
                .and_then(|key| key.strip_prefix("library-card-row-"))
            {
                ids.push(id.to_owned());
            }
            if let Some(children) = tree
                .get("children")
                .and_then(rune::rune_json::Value::as_array)
            {
                for child in children {
                    collect(child, ids);
                }
            }
        }
        let mut ids = Vec::new();
        collect(&ui.accessibility_json(), &mut ids);
        assert_eq!(
            ids,
            ui.state
                .library
                .rows
                .iter()
                .map(|row| row.id.clone())
                .collect::<Vec<_>>()
        );
        ids
    }

    fn card_prefix() -> Vec<String> {
        std::iter::once("alpha".to_owned())
            .chain((1..=198).rev().map(|n| format!("middle-{n}")))
            .chain(std::iter::once("beta".to_owned()))
            .collect()
    }

    fn current_card_cursor(ui: &Runtime<State>) -> Option<CardCursor> {
        match &ui.state.library.next {
            Some(PageRequest::Cards(cursor)) => *cursor,
            None => None,
            _ => panic!("expected a character continuation"),
        }
    }

    fn activate_card_action(ui: &mut Runtime<State>, key: &str) -> rune::rune_json::Value {
        let key = key.to_owned();
        ui.update(move |_, tx| {
            tx.instant();
            tx.scroll_into_view(key.clone());
            tx.focus(key, true);
        });
        ui.frame(0.);
        ui.key(KeyEvent::from(Key::Enter));
        settled_cards(ui)
    }

    fn open_card_draft(ui: &mut Runtime<State>) {
        activate_card_action(ui, "card-alpha");
        ui.update(|_, tx| {
            tx.instant();
            tx.scroll_into_view("card-document");
            tx.focus("card-document", true);
        });
        ui.frame(0.);
        ui.key(KeyEvent {
            key: Key::Command('a'),
            mods: rune::Mods {
                cmd: true,
                ctrl: true,
                ..Default::default()
            },
        });
        ui.frame(0.);
        ui.key(KeyEvent::from(Key::Backspace));
        ui.frame(0.);
        ui.key(KeyEvent::from(Key::Text(CARD_DRAFT.into())));
        ui.frame(0.);
        assert_card_draft(ui);
    }

    fn assert_card_draft(ui: &Runtime<State>) {
        let editor = ui.state.library.card.as_ref().unwrap();
        assert_eq!(editor.saved.as_ref().unwrap().id, "alpha");
        assert_eq!(editor.document.text, CARD_DRAFT);
        let runtime = ui.state.runtime_handle().unwrap();
        let saved = ui
            .state
            .executor
            .block_on(runtime.card("alpha"))
            .unwrap()
            .unwrap();
        assert_eq!(saved.document, r#"{"name":"Alpha character"}"#);
    }

    // Hold a real Cards result at the same private handoff as the Sessions cases.
    fn hold_card_continuation(ui: &mut Runtime<State>) -> (u64, Result<LibraryPage, String>) {
        let count = ui.state.library.rows.len() + PAGE;
        let mut pending = None;
        ui.update(|s, _| pending = Some(begin_page(s, count, true)));
        let (revision, request) = pending.unwrap();
        assert!(matches!(&request, PageRequest::Cards(Some(_))));
        let handle = ui.state.runtime_handle().unwrap();
        let page = ui.state.executor.block_on(request.read(handle, PAGE, None));
        ui.frame(0.);
        let tree = ui.accessibility_json();
        let control = card_node(&tree, "library-load-more").unwrap();
        assert_eq!(
            control.get("name").and_then(rune::rune_json::Value::as_str),
            Some("Loading more…")
        );
        assert!(
            control["states"]
                .as_array()
                .unwrap()
                .iter()
                .any(|state| state.as_str() == Some("disabled"))
        );
        (revision, page)
    }

    fn assert_card_read_error(ui: &Runtime<State>, prefix: &str) {
        let tree = ui.accessibility_json();
        let error = card_node(&tree, "library-error").unwrap();
        assert!(
            error
                .get("name")
                .and_then(rune::rune_json::Value::as_str)
                .unwrap()
                .starts_with(prefix)
        );
        let visible = tree.to_string();
        for private in [
            "PRIVATE-CARD-DOCUMENT",
            "Invalid column type",
            "SELECT",
            "zeroblob",
        ] {
            assert!(
                !visible.contains(private),
                "private read detail appeared: {private}"
            );
        }
        assert!(card_node(&tree, "library-status").is_none());
        assert!(card_node(&tree, "library-loading").is_none());
    }

    #[test]
    fn card_pages_append_exact_tied_ids_and_exclude_an_interleaved_newer_insert() {
        let (_root, db, mut ui) = card_page_fixture();
        assert_eq!(
            current_card_cursor(&ui),
            Some(CardCursor {
                updated_at: 200,
                row_id: 11
            })
        );
        db.execute_batch(
            r#"insert into cards(rowid,id,name,document,created_at,updated_at)
            values(13,'interleaved','Interleaved','{"name":"Interleaved"}',1,200);"#,
        )
        .unwrap();
        activate_card_action(&mut ui, "library-load-more");
        let mut expected = card_prefix();
        expected.push("gamma".into());
        assert_eq!(rendered_card_ids(&ui), expected);
        assert!(current_card_cursor(&ui).is_none());
        assert!(card_node(&ui.accessibility_json(), "library-load-more").is_none());
        activate_card_action(&mut ui, "library-refresh");
        let mut refreshed = card_prefix();
        refreshed.pop();
        refreshed.push("interleaved".into());
        assert_eq!(rendered_card_ids(&ui), refreshed);
        assert_eq!(
            current_card_cursor(&ui),
            Some(CardCursor {
                updated_at: 200,
                row_id: 13
            })
        );
        activate_card_action(&mut ui, "library-load-more");
        refreshed.extend(["beta".into(), "gamma".into()]);
        assert_eq!(rendered_card_ids(&ui), refreshed);
        assert!(current_card_cursor(&ui).is_none());
        assert!(ui.duplicate_keys().is_empty());
    }

    #[test]
    fn card_page_failure_preserves_prefix_draft_and_cursor_until_retry_succeeds() {
        let (_root, db, mut ui) = card_page_fixture();
        open_card_draft(&mut ui);
        let cursor = current_card_cursor(&ui);
        db.execute_batch(
            "update cards set document=cast('PRIVATE-CARD-DOCUMENT' as blob) where id='gamma';",
        )
        .unwrap();
        let (revision, page) = hold_card_continuation(&mut ui);
        assert!(page.is_err());
        ui.update(move |s, _| finish_page(s, revision, page));
        settled_cards(&mut ui);
        assert_card_read_error(&ui, "Could not load more characters.");
        assert_eq!(rendered_card_ids(&ui), card_prefix());
        assert_eq!(current_card_cursor(&ui), cursor);
        assert_card_draft(&ui);
        let tree = ui.accessibility_json();
        let retry = card_node(&tree, "library-load-more").unwrap();
        assert!(
            !retry
                .get("states")
                .and_then(rune::rune_json::Value::as_array)
                .is_some_and(|states| states
                    .iter()
                    .any(|state| state.as_str() == Some("disabled")))
        );

        // A failed full refresh must keep that same accepted prefix and cursor too.
        db.execute_batch(
            "update cards set document=cast('PRIVATE-CARD-DOCUMENT' as blob) where id='alpha';",
        )
        .unwrap();
        activate_card_action(&mut ui, "library-refresh");
        assert_card_read_error(&ui, "Could not refresh characters.");
        assert_eq!(rendered_card_ids(&ui), card_prefix());
        assert_eq!(current_card_cursor(&ui), cursor);
        assert_eq!(
            ui.state.library.card.as_ref().unwrap().document.text,
            CARD_DRAFT
        );
        db.execute_batch(
            r#"update cards set document='{"name":"Alpha character"}' where id='alpha';
            update cards set document='{"name":"Gamma character"}' where id='gamma';
            insert into cards(rowid,id,name,document,created_at,updated_at)
            values(13,'interleaved','Interleaved','{"name":"Interleaved"}',1,200);"#,
        )
        .unwrap();
        activate_card_action(&mut ui, "library-load-more");
        let mut expected = card_prefix();
        expected.push("gamma".into());
        assert_eq!(rendered_card_ids(&ui), expected);
        assert!(current_card_cursor(&ui).is_none());
        assert!(card_node(&ui.accessibility_json(), "library-error").is_none());
        assert_card_draft(&ui);
    }

    #[test]
    fn card_refresh_rejects_a_held_successful_continuation_without_losing_the_draft() {
        let (_root, db, mut ui) = card_page_fixture();
        open_card_draft(&mut ui);
        let (revision, page) = hold_card_continuation(&mut ui);
        assert_eq!(page.as_ref().unwrap().rows[0].id, "gamma");
        db.execute_batch(CARD_REPLACEMENT).unwrap();
        activate_card_action(&mut ui, "library-refresh");
        let mut expected = card_prefix();
        *expected.last_mut().unwrap() = "delta".into();
        assert_eq!(rendered_card_ids(&ui), expected);
        let cursor = Some(CardCursor {
            updated_at: 300,
            row_id: 22,
        });
        assert_eq!(current_card_cursor(&ui), cursor);
        ui.update(move |s, _| finish_page(s, revision, page));
        settled_cards(&mut ui);
        assert_eq!(rendered_card_ids(&ui), expected);
        assert_eq!(current_card_cursor(&ui), cursor);
        assert!(card_node(&ui.accessibility_json(), "library-error").is_none());
        assert_card_draft(&ui);
        activate_card_action(&mut ui, "library-load-more");
        expected.push("zeta".into());
        assert_eq!(rendered_card_ids(&ui), expected);
        assert!(current_card_cursor(&ui).is_none());
        assert_card_draft(&ui);
    }

    #[test]
    fn card_refresh_rejects_a_held_failed_continuation_and_keeps_the_new_cursor() {
        let (_root, db, mut ui) = card_page_fixture();
        open_card_draft(&mut ui);
        db.execute_batch(
            "update cards set document=cast('PRIVATE-CARD-DOCUMENT' as blob) where id='gamma';",
        )
        .unwrap();
        let (revision, page) = hold_card_continuation(&mut ui);
        assert!(page.is_err());
        db.execute_batch(CARD_REPLACEMENT).unwrap();
        activate_card_action(&mut ui, "library-refresh");
        let mut expected = card_prefix();
        *expected.last_mut().unwrap() = "delta".into();
        assert_eq!(rendered_card_ids(&ui), expected);
        let cursor = Some(CardCursor {
            updated_at: 300,
            row_id: 22,
        });
        assert_eq!(current_card_cursor(&ui), cursor);
        ui.update(move |s, _| finish_page(s, revision, page));
        settled_cards(&mut ui);
        assert_eq!(rendered_card_ids(&ui), expected);
        assert_eq!(current_card_cursor(&ui), cursor);
        assert!(card_node(&ui.accessibility_json(), "library-error").is_none());
        assert_card_draft(&ui);
        activate_card_action(&mut ui, "library-load-more");
        expected.push("zeta".into());
        assert_eq!(rendered_card_ids(&ui), expected);
        assert!(current_card_cursor(&ui).is_none());
        assert_card_draft(&ui);
    }

    #[test]
    fn card_pending_continuation_disables_reentry_and_installs_each_id_once() {
        let (_root, _db, mut ui) = card_page_fixture();
        let cursor = current_card_cursor(&ui);
        let (revision, page) = hold_card_continuation(&mut ui);
        ui.update(|_, tx| tx.focus("library-load-more", true));
        ui.frame(0.);
        for _ in 0..2 {
            ui.key(KeyEvent::from(Key::Enter));
            ui.frame(0.);
        }
        assert_eq!(ui.state.library.list_revision, revision);
        assert!(ui.state.library.more);
        assert_eq!(current_card_cursor(&ui), cursor);
        assert_eq!(rendered_card_ids(&ui), card_prefix());
        ui.update(move |s, _| finish_page(s, revision, page));
        settled_cards(&mut ui);
        let mut expected = card_prefix();
        expected.push("gamma".into());
        assert_eq!(rendered_card_ids(&ui), expected);
        assert!(current_card_cursor(&ui).is_none());
        assert!(card_node(&ui.accessibility_json(), "library-load-more").is_none());
        assert!(ui.duplicate_keys().is_empty());
    }
}
