// SPDX-License-Identifier: MIT

use anima_core::event_log::AiriSystemEvent;
use anima_core::settings::{CardsSettings, DatingSimSettings};
use anima_runtime::memory::{JournalSearch, MemoryCancellation, MemoryScope, RetrievalResult};
use anima_runtime::story::{
    MAX_CONTEXT_BYTES, StoryAction, StoryCancellation, StoryError, StoryRequest, StoryState,
    SummaryRange,
};
use anima_store::StoredSummary;
use rune::{Cx, El, ScrollSpec, TextEdit, Tx, col, el, row, text};

use crate::theme::Selected;
use crate::{Screen, State, theme};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Scene,
    Settings,
    Summaries,
    Recall,
    Events,
}

#[derive(Clone, Copy)]
enum Work {
    Narrative,
    Rebuild,
    Evaluate,
}

struct Pending {
    id: u64,
    kind: Work,
    cancellation: StoryCancellation,
    story_changed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadFailure {
    Character,
    Scene,
}

enum Confirmation {
    Rebuild {
        scope: MemoryScope,
        range: SummaryRange,
    },
    ClearEvents,
}

struct Preferences {
    base: DatingSimSettings,
    value: DatingSimSettings,
    depth: TextEdit,
    score: TextEdit,
    turns: TextEdit,
}

impl Preferences {
    fn new(value: DatingSimSettings) -> Self {
        Self {
            depth: TextEdit::new(value.context_depth.to_string()),
            score: TextEdit::new(value.max_score.to_string()),
            turns: TextEdit::new(value.max_turns.to_string()),
            base: value.clone(),
            value,
        }
    }

    fn dirty(&self) -> bool {
        self.base != self.value
            || self.depth.text != self.base.context_depth.to_string()
            || self.score.text != self.base.max_score.to_string()
            || self.turns.text != self.base.max_turns.to_string()
    }

    fn edited(&self) -> Option<DatingSimSettings> {
        let mut value = self.value.clone();
        value.context_depth = self.depth.text.trim().parse().ok()?;
        value.max_score = self.score.text.trim().parse().ok()?;
        value.max_turns = self.turns.text.trim().parse().ok()?;
        Some(value)
    }
}

/// Transient page selections, drafts, and scoped snapshots; saved stories live in the runtime.
#[derive(Default)]
pub struct Story {
    tab: Tab,
    selected: Option<String>,
    character: Option<String>,
    revision: u64,
    loading: bool,
    state: Option<StoryState>,
    load_error: Option<LoadFailure>,
    premise: TextEdit,
    evaluation: TextEdit,
    evaluation_error: Option<&'static str>,
    pending: Option<Pending>,
    next_work: u64,
    generation_error: Option<&'static str>,
    failed_action: Option<StoryAction>,
    status: Option<String>,
    preferences: Option<Preferences>,
    settings_epoch: u64,
    settings_saving: bool,
    settings_error: Option<&'static str>,
    settings_saved: bool,
    summaries: Vec<StoredSummary>,
    summaries_revision: u64,
    summaries_loading: bool,
    summaries_loaded: bool,
    summaries_error: Option<&'static str>,
    query: TextEdit,
    recall_revision: u64,
    recall_cancellation: Option<MemoryCancellation>,
    recall_loading: bool,
    recall: Option<RetrievalResult>,
    journal: Option<JournalSearch>,
    recall_error: bool,
    events: Vec<AiriSystemEvent>,
    events_revision: u64,
    events_loading: bool,
    events_loaded: bool,
    events_error: bool,
    events_clearing: bool,
    confirmation: Option<Confirmation>,
    confirmation_generation: u64,
}

impl Drop for Story {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Story {
    /// Only capture the saved rooftop scene once both offered choices are ready.
    #[cfg(feature = "ui-test")]
    pub(crate) fn capture_ready(&self) -> bool {
        self.tab == Tab::Scene
            && !self.loading
            && self.pending.is_none()
            && self.generation_error.is_none()
            && self.state.as_ref().is_some_and(|state| {
                !state.transcript.is_empty()
                    && !state.subtitle.is_empty()
                    && state.choices.len() == 2
            })
    }

    fn ask(&mut self, confirmation: Confirmation) {
        // Even reopening the same range in the same scope needs a fresh press.
        self.confirmation_generation = self.confirmation_generation.wrapping_add(1);
        self.confirmation = Some(confirmation);
    }

    fn cancel(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.cancellation.cancel();
        }
        self.invalidate_recall();
    }

    fn invalidate_recall(&mut self) {
        if let Some(cancellation) = self.recall_cancellation.take() {
            cancellation.cancel();
        }
        self.recall_revision = self.recall_revision.wrapping_add(1);
        self.recall_loading = false;
        self.recall = None;
        self.journal = None;
        self.recall_error = false;
    }

    fn clear_character(&mut self) {
        self.cancel();
        self.revision = self.revision.wrapping_add(1);
        self.state = None;
        self.loading = false;
        self.load_error = None;
        self.character = None;
        self.premise = TextEdit::default();
        self.evaluation = TextEdit::default();
        self.evaluation_error = None;
        self.generation_error = None;
        self.failed_action = None;
        self.status = None;
        self.confirmation = None;
        self.summaries.clear();
        self.summaries_revision = self.summaries_revision.wrapping_add(1);
        self.summaries_loading = false;
        self.summaries_loaded = false;
        self.summaries_error = None;
        self.query = TextEdit::default();
    }
}

async fn resolve_character(
    handle: &anima_runtime::RuntimeHandle,
    selected: Option<String>,
) -> Result<Option<String>, ()> {
    // The library may have loaded only its first page. Absence from that view
    // is not evidence that a previously selected character has been deleted.
    if let Some(id) = selected
        && handle.card(&id).await.map_err(|_| ())?.is_some()
    {
        return Ok(Some(id));
    }
    let active = handle
        .settings::<CardsSettings>()
        .await
        .map_err(|_| ())?
        .active_card_id;
    if !active.trim().is_empty() && handle.card(&active).await.map_err(|_| ())?.is_some() {
        return Ok(Some(active));
    }
    let page = handle.cards_page(1, None).await.map_err(|_| ())?;
    Ok(page.records.into_iter().next().map(|card| card.id))
}

fn current_character(s: &State) -> Option<&str> {
    s.story.character.as_deref()
}

fn active(s: &State, character: &str) -> bool {
    s.screen == Screen::Story && current_character(s) == Some(character)
}

fn story_scope(s: &State) -> Option<MemoryScope> {
    if s.story.loading {
        return None;
    }
    let state = s.story.state.as_ref()?;
    MemoryScope::new(Some(&state.character_id), state.universe_id.as_deref()).ok()
}

/// Reload the page from the current in-process profile without generating a scene.
pub(crate) fn refresh(s: &mut State) {
    if !s.ready() || s.story.pending.is_some() || s.story.loading {
        return;
    }
    // Retire consent before resolving a possibly different owner or universe.
    if matches!(s.story.confirmation, Some(Confirmation::Rebuild { .. })) {
        s.story.confirmation = None;
    }
    let selected = s.story.selected.clone();
    s.story.revision = s.story.revision.wrapping_add(1);
    let revision = s.story.revision;
    let settings_epoch = s.story.settings_epoch;
    s.story.loading = true;
    s.story.load_error = None;
    s.story.generation_error = None;
    s.story.failed_action = None;
    s.story.invalidate_recall();
    s.story.summaries_revision = s.story.summaries_revision.wrapping_add(1);
    s.story.summaries_loading = false;
    s.task(
        move |handle| async move {
            let (character, state) = match resolve_character(&handle, selected).await {
                Ok(Some(id)) => {
                    let state = handle
                        .story_state(&id)
                        .await
                        .map(Some)
                        .map_err(|_| LoadFailure::Scene);
                    (Some(id), state)
                }
                Ok(None) => (None, Ok(None)),
                Err(()) => (None, Err(LoadFailure::Character)),
            };
            let settings = handle.settings::<DatingSimSettings>().await;
            (revision, settings_epoch, character, state, settings)
        },
        |s, (revision, settings_epoch, character, state, settings)| {
            if s.screen != Screen::Story || s.story.revision != revision {
                return;
            }
            s.story.loading = false;
            // A known new owner retires the previous draft even if its scene
            // cannot be read. Failed discovery alone must not discard a draft.
            if !matches!(state, Err(LoadFailure::Character)) {
                if character != s.story.selected {
                    s.story.selected = None;
                }
                if character != s.story.character {
                    s.story.clear_character();
                    s.story.character = character;
                }
            }
            match state {
                Ok(state) => {
                    if s.story.state.as_ref().map(|value| &value.universe_id)
                        != state.as_ref().map(|value| &value.universe_id)
                    {
                        s.story.invalidate_recall();
                        s.story.query = TextEdit::default();
                        s.story.summaries.clear();
                        s.story.summaries_revision = s.story.summaries_revision.wrapping_add(1);
                        s.story.summaries_loading = false;
                        s.story.summaries_loaded = false;
                        s.story.summaries_error = None;
                    }
                    s.story.state = state;
                }
                Err(error) => {
                    s.story.state = None;
                    s.story.status = None;
                    s.story.load_error = Some(error);
                }
            }
            if s.story.settings_epoch == settings_epoch
                && !s.story.settings_saving
                && !s.story.preferences.as_ref().is_some_and(Preferences::dirty)
            {
                match settings {
                    Ok(settings) => {
                        s.story.preferences = Some(Preferences::new(settings));
                        s.story.settings_error = None;
                    }
                    Err(_) => {
                        s.story.settings_error =
                            Some("Story preferences couldn’t be loaded. Try again.")
                    }
                }
            }
            load_tab(s);
        },
    );
}

/// Supersede pending reads even if the shell's card snapshot hasn't arrived.
/// A change to an unrelated card must not cancel a live narrative.
pub(crate) fn cards_changed(s: &mut State) {
    s.story.loading = false;
    if let Some(pending) = &s.story.pending {
        let id = pending.id;
        let selected = s.story.selected.clone();
        s.story.revision = s.story.revision.wrapping_add(1);
        let revision = s.story.revision;
        s.task(
            move |handle| async move { resolve_character(&handle, selected).await },
            move |s, result| {
                if s.screen != Screen::Story || s.story.revision != revision {
                    return;
                }
                if result
                    .as_ref()
                    .is_ok_and(|next| next.as_deref() == current_character(s))
                {
                    return;
                }
                if s.story.pending.as_ref().is_some_and(|work| work.id == id) {
                    s.story.cancel();
                }
                refresh(s);
            },
        );
    } else {
        refresh(s);
    }
}

/// Reconcile an invalidation for the page-local character, not the stage selection.
pub(crate) fn changed(s: &mut State, character_id: &str) {
    if s.screen != Screen::Story || (!s.story.loading && current_character(s) != Some(character_id))
    {
        return;
    }
    if let Some(pending) = s.story.pending.as_mut() {
        // This may be our own commit. Don't cancel it or lose a later invalidation.
        pending.story_changed = true;
    } else {
        // During discovery even the owner is not yet known. Supersede the old read.
        s.story.loading = false;
        refresh(s);
    }
}

/// Cancel page-owned inference and retrieval before navigation, suspension, or shutdown.
pub(crate) fn stop(s: &mut State) {
    s.story.cancel();
    s.story.revision = s.story.revision.wrapping_add(1);
    s.story.loading = false;
    s.story.summaries_revision = s.story.summaries_revision.wrapping_add(1);
    s.story.summaries_loading = false;
    s.story.events_revision = s.story.events_revision.wrapping_add(1);
    s.story.events_loading = false;
    s.story.confirmation = None;
    s.story.status = None;
    s.story.evaluation_error = None;
}

fn select_character(s: &mut State, id: String) {
    let same = current_character(s) == Some(id.as_str());
    let pinning = s.story.selected.as_deref() != Some(id.as_str());
    s.story.selected = Some(id);
    if !same {
        s.story.clear_character();
    } else if pinning && s.story.pending.is_some() {
        // A concurrent Stage switch may already be resolving the automatic
        // owner. Recheck the explicit pick instead, including deletion.
        cards_changed(s);
        return;
    } else if s.story.loading {
        s.story.loading = false;
    } else if s.story.load_error.is_none() {
        return;
    }
    refresh(s);
}

/// Enter the scene from Settings without discarding drafts on another tab.
pub(crate) fn open_scene(s: &mut State) {
    tab(s, Tab::Scene);
}

/// Open the actual preferences editor for a targeted Settings search result.
pub(crate) fn open_preferences(s: &mut State) {
    tab(s, Tab::Settings);
}

fn tab(s: &mut State, next: Tab) {
    if s.story.tab != next {
        s.story.confirmation = None;
        s.story.tab = next;
        load_tab(s);
    }
}

fn load_tab(s: &mut State) {
    match s.story.tab {
        Tab::Summaries => load_summaries(s),
        Tab::Recall => recall(s),
        Tab::Events => load_events(s),
        Tab::Scene | Tab::Settings => {}
    }
}

fn advance(s: &mut State, action: StoryAction) {
    if !s.interactive()
        || s.screen != Screen::Story
        || s.story.tab != Tab::Scene
        || s.story.pending.is_some()
        || s.story.loading
    {
        return;
    }
    let Some(state) = s.story.state.as_ref() else {
        return;
    };
    match &action {
        StoryAction::Begin(premise)
            if premise.len() > MAX_CONTEXT_BYTES || premise.trim().is_empty() =>
        {
            return;
        }
        StoryAction::Choice(choice) if !state.choices.contains(choice) => return,
        _ => {}
    }
    let character = state.character_id.clone();
    let request = StoryRequest {
        character_id: character.clone(),
        revision: state.revision,
        action: action.clone(),
    };
    s.story.revision = s.story.revision.wrapping_add(1);
    s.story.next_work = s.story.next_work.wrapping_add(1);
    let id = s.story.next_work;
    let cancellation = StoryCancellation::default();
    s.story.pending = Some(Pending {
        id,
        kind: Work::Narrative,
        cancellation: cancellation.clone(),
        story_changed: false,
    });
    s.story.generation_error = None;
    s.story.failed_action = None;
    s.story.status = None;
    s.task(
        move |handle| async move {
            (
                character,
                id,
                action,
                handle.advance_story(request, cancellation).await,
            )
        },
        |s, (character, id, action, result)| {
            if !active(s, &character) {
                return;
            }
            let Some(pending) = s.story.pending.take_if(|pending| pending.id == id) else {
                return;
            };
            match result {
                Ok(turn) => {
                    s.story.state = Some(turn.state);
                    s.story.premise = TextEdit::default();
                    s.story.generation_error = None;
                    s.story.failed_action = None;
                    s.story.status = Some("Scene saved.".into());
                    s.story.summaries_loaded = false;
                    s.story.invalidate_recall();
                }
                Err(StoryError::InvalidCharacter | StoryError::Cancelled) => refresh(s),
                Err(StoryError::Stale | StoryError::InvalidChoice) => {
                    s.story.status = Some("The story changed. Your previous choice wasn’t applied.".into());
                    refresh(s);
                }
                Err(error @ (StoryError::ProviderUnavailable | StoryError::GenerationFailed)) => {
                    s.story.generation_error = Some(if matches!(error, StoryError::ProviderUnavailable) {
                        "Narrative unavailable. Choose a saved provider and model, then try again."
                    } else {
                        "Narrative unavailable. Your saved story hasn’t changed. Check your provider and try again."
                    });
                    s.story.failed_action = Some(action);
                }
                Err(StoryError::InvalidState) => {
                    s.story.generation_error = Some("This story couldn’t be continued. Refresh it and choose an available scene or character.");
                }
                Err(StoryError::Runtime(_)) => {
                    s.story.generation_error = Some("The turn couldn’t be saved. Refresh your saved story before trying again.");
                }
            }
            if pending.story_changed {
                refresh(s);
            }
        },
    );
}

fn begin(s: &mut State) {
    if s.story.generation_error.is_some() || s.story.premise.text.len() > MAX_CONTEXT_BYTES {
        return;
    }
    let premise = s.story.premise.text.clone();
    advance(s, StoryAction::Begin(premise));
}

fn retry(s: &mut State) {
    if let Some(action) = s.story.failed_action.clone() {
        advance(s, action);
    }
}

/// Apply an explicit evaluation payload. The runtime parses, gates intimacy and
/// replaces metrics in one serialized step, so nothing mutates on invalid input.
fn evaluate(s: &mut State) {
    if !s.interactive()
        || s.screen != Screen::Story
        || s.story.tab != Tab::Scene
        || s.story.pending.is_some()
        || s.story.loading
    {
        return;
    }
    let Some(state) = s.story.state.as_ref() else {
        return;
    };
    let raw = s.story.evaluation.text.clone();
    if raw.trim().is_empty() {
        s.story.evaluation_error = Some("Paste an evaluation payload before applying it.");
        return;
    }
    let character = state.character_id.clone();
    let revision = state.revision;
    s.story.next_work = s.story.next_work.wrapping_add(1);
    let id = s.story.next_work;
    s.story.pending = Some(Pending {
        id,
        kind: Work::Evaluate,
        cancellation: StoryCancellation::default(),
        story_changed: false,
    });
    s.story.evaluation_error = None;
    s.story.status = None;
    s.task(
        move |handle| async move {
            let result = handle.evaluate_story(&character, revision, raw).await;
            (character, id, result)
        },
        |s, (character, id, result)| {
            if !active(s, &character) {
                return;
            }
            let Some(pending) = s.story.pending.take_if(|pending| pending.id == id) else {
                return;
            };
            match result {
                Ok(state) => {
                    s.story.state = Some(state);
                    s.story.evaluation = TextEdit::default();
                    s.story.evaluation_error = None;
                    s.story.status = Some("Evaluation applied.".into());
                }
                Err(StoryError::Stale) => {
                    s.story.evaluation_error =
                        Some("The story changed. This evaluation wasn’t applied.");
                    refresh(s);
                }
                Err(StoryError::InvalidCharacter | StoryError::Cancelled) => refresh(s),
                Err(_) => {
                    s.story.evaluation_error = Some(
                        "This payload couldn’t be evaluated. Use an intimacy, tension, or mood change; nothing has changed.",
                    );
                }
            }
            if pending.story_changed {
                refresh(s);
            }
        },
    );
}

fn cancel_work(s: &mut State, id: u64) {
    if let Some(pending) = s.story.pending.take_if(|pending| pending.id == id) {
        pending.cancellation.cancel();
        s.story.generation_error = None;
        s.story.failed_action = None;
        // Cancellation can arrive just after the runtime commits. Reload its
        // authoritative state instead of claiming an already-committed turn was undone.
        s.story.status = None;
        refresh(s);
    }
}

fn save_preferences(s: &mut State) {
    if !s.ready() || s.story.settings_saving {
        return;
    }
    let Some(preferences) = s.story.preferences.as_ref() else {
        return;
    };
    let Some(edited) = preferences.edited() else {
        s.story.settings_error =
            Some("Use whole numbers for context depth, maximum score, and maximum turns.");
        s.story.settings_saved = false;
        return;
    };
    let before = preferences.base.clone();
    s.story.settings_epoch = s.story.settings_epoch.wrapping_add(1);
    let epoch = s.story.settings_epoch;
    s.story.settings_saving = true;
    s.story.settings_error = None;
    s.story.settings_saved = false;
    s.task(move |handle| async move {
        let result = handle.update::<DatingSimSettings>(move |latest| {
            macro_rules! change {
                ($($field:ident),+ $(,)?) => { $(if before.$field != edited.$field { latest.$field = edited.$field; })+ };
            }
            change!(intimacy_gating, auto_ticks, branching_choices, lightning_rounds, inline_caption,
                context_depth, game_mode, show_choice_weights, max_score, max_turns, scenery_route);
        }).await;
        (epoch, result)
    }, |s, (epoch, result)| {
        if s.story.settings_epoch != epoch { return; }
        s.story.settings_saving = false;
        match result {
            Ok(settings) => {
                s.story.preferences = Some(Preferences::new(settings));
                s.story.settings_saved = true;
            }
            Err(_) => s.story.settings_error = Some("Story preferences couldn’t be saved. Check the values and try again; your edits are still here."),
        }
    });
}

fn load_summaries(s: &mut State) {
    if !s.ready() || s.story.summaries_loading {
        return;
    }
    let Some(scope) = story_scope(s) else {
        return;
    };
    let character = scope.character_id().unwrap_or_default().to_owned();
    s.story.summaries_revision = s.story.summaries_revision.wrapping_add(1);
    let revision = s.story.summaries_revision;
    s.story.summaries_loading = true;
    s.story.summaries_error = None;
    s.task(
        move |handle| async move {
            let result = handle.summaries(scope.clone(), Some(500)).await;
            (character, revision, scope, result)
        },
        |s, (character, revision, requested_scope, result)| {
            if !active(s, &character)
                || s.story.summaries_revision != revision
                || story_scope(s).as_ref() != Some(&requested_scope)
            {
                return;
            }
            s.story.summaries_loading = false;
            match result {
                Ok(summaries) => {
                    s.story.summaries = summaries;
                    s.story.summaries_loaded = true;
                }
                Err(_) => {
                    s.story.summaries_error =
                        Some("Summaries couldn’t be loaded. Your saved summaries haven’t changed.")
                }
            }
        },
    );
}

fn rebuild(s: &mut State, scope: MemoryScope, range: SummaryRange) {
    if !s.ready()
        || s.screen != Screen::Story
        || s.story.tab != Tab::Summaries
        || s.story.pending.is_some()
        || story_scope(s).as_ref() != Some(&scope)
    {
        return;
    }
    let character = scope.character_id().unwrap_or_default().to_owned();
    s.story.next_work = s.story.next_work.wrapping_add(1);
    let id = s.story.next_work;
    let cancellation = StoryCancellation::default();
    s.story.pending = Some(Pending {
        id,
        kind: Work::Rebuild,
        cancellation: cancellation.clone(),
        story_changed: false,
    });
    s.story.summaries_error = None;
    s.story.status = None;
    s.task(move |handle| async move { (character, id, handle.rebuild_summaries(scope, range, cancellation).await) },
        |s, (character, id, result)| {
            if !active(s, &character) { return; }
            let Some(pending) = s.story.pending.take_if(|pending| pending.id == id) else { return; };
            match result {
                Ok(result) => {
                    s.story.status = Some(format!("Summary rebuild complete: {} created, {} updated, {} skipped, {} pruned.",
                        result.created, result.updated, result.skipped, result.pruned));
                    load_summaries(s);
                }
                Err(error) => s.story.summaries_error = Some(match error {
                    StoryError::ProviderUnavailable => "Summaries couldn’t be rebuilt. Choose a saved provider and model, then try again.",
                    StoryError::Cancelled => "Summary rebuild cancelled. Refresh to see the saved summaries.",
                    _ => "Summaries couldn’t be rebuilt. No successful rebuild was reported. Refresh and try again.",
                }),
            }
            if pending.story_changed { refresh(s); }
        });
}

fn recall(s: &mut State) {
    if !s.ready() {
        return;
    }
    let Some(scope) = story_scope(s) else {
        return;
    };
    let character = scope.character_id().unwrap_or_default().to_owned();
    s.story.invalidate_recall();
    let revision = s.story.recall_revision;
    let query = s.story.query.text.trim().to_owned();
    let cancellation = MemoryCancellation::default();
    s.story.recall_cancellation = Some(cancellation.clone());
    s.story.recall_loading = true;
    s.task(
        move |handle| async move {
            let journal = handle
                .search_journal(scope.clone(), &query, Some(50), cancellation.clone())
                .await;
            let recall = handle
                .retrieve_memories(scope.clone(), &query, None, 50, None, cancellation)
                .await;
            (character, revision, scope, journal, recall)
        },
        |s, (character, revision, requested_scope, journal, recall)| {
            if !active(s, &character)
                || s.story.recall_revision != revision
                || story_scope(s).as_ref() != Some(&requested_scope)
            {
                return;
            }
            s.story.recall_loading = false;
            s.story.recall_cancellation = None;
            match (journal, recall) {
                (Ok(journal), Ok(recall)) => {
                    s.story.journal = Some(journal);
                    s.story.recall = Some(recall);
                }
                _ => s.story.recall_error = true,
            }
        },
    );
}

fn load_events(s: &mut State) {
    if !s.ready() || s.story.events_loading || s.story.events_clearing {
        return;
    }
    s.story.events_revision = s.story.events_revision.wrapping_add(1);
    let revision = s.story.events_revision;
    s.story.events_loading = true;
    s.story.events_error = false;
    s.task(
        move |handle| async move { (revision, handle.recent_events(100).await) },
        |s, (revision, result)| {
            if s.screen != Screen::Story || s.story.events_revision != revision {
                return;
            }
            s.story.events_loading = false;
            match result {
                Ok(events) => {
                    s.story.events = events;
                    s.story.events_loaded = true;
                }
                Err(_) => s.story.events_error = true,
            }
        },
    );
}

fn clear_events(s: &mut State) {
    if !s.ready() || s.story.events_clearing {
        return;
    }
    s.story.events_revision = s.story.events_revision.wrapping_add(1);
    let revision = s.story.events_revision;
    s.story.events_loading = false;
    s.story.events_clearing = true;
    s.task(
        move |handle| async move { (revision, handle.clear_events().await) },
        |s, (revision, result)| {
            s.story.events_clearing = false;
            if s.story.events_revision != revision {
                return;
            }
            match result {
                Ok(()) => {
                    s.story.events.clear();
                    s.story.events_loaded = true;
                    s.story.events_error = false;
                }
                Err(_) => s.story.events_error = true,
            }
        },
    );
}

fn heading(t: &theme::Theme, title: &str) -> El {
    text(title)
        .role("heading")
        .level(2)
        .font(t.kit.ty.body_medium)
        .color(t.text)
        .wrap()
}

fn alert(t: &theme::Theme, key: &str, message: &str) -> El {
    text(message)
        .key(key)
        .role("alert")
        .font(t.kit.ty.body)
        .color(t.danger)
        .wrap()
}

fn selected_button(
    s: &State,
    key: &str,
    label: &str,
    selected: bool,
    press: impl Fn(&mut State) + 'static,
) -> El {
    let button = if selected {
        theme::primary(&s.theme, key, label, press)
    } else {
        theme::button(&s.theme, key, label, press)
    };
    button.selected(selected)
}

// Offered dialogue is prose, not a single-line kit label. Preserve the entire
// choice on phones and expose one named, keyboard-operable action.
fn choice_button(s: &State, i: usize, choice: &str) -> El {
    let t = &s.theme;
    let revision = s.story.revision;
    row()
        .key(format!("story-choice-{i}"))
        .role("button")
        .label(choice)
        .focusable(true)
        .focus_on_press()
        .press_on_return()
        .w_full()
        .min_w(0.)
        .min_h(48.)
        .px(16.)
        .py(12.)
        .center_y()
        .radius(8.)
        .fill(t.accent)
        .border(1., t.accent)
        .focus_border(t.on_accent)
        .press_scale(if t.reduced_motion { 1. } else { 0.95 })
        .on_press(move |s: &mut State| {
            if s.story.revision == revision
                && let Some(choice) = s
                    .story
                    .state
                    .as_ref()
                    .and_then(|state| state.choices.get(i))
            {
                let action = StoryAction::Choice(choice.clone());
                advance(s, action);
            }
        })
        .child(
            text(choice)
                .font(t.kit.ty.ui_medium)
                .color(t.on_accent)
                .grow(1.)
                .min_w(0.)
                .wrap_anywhere()
                .a11y_hidden(),
        )
}

fn generation_failure(s: &State, error: &str) -> El {
    let t = &s.theme;
    let warning = alert(t, "story-generation-error", error);
    let Some(action) = &s.story.failed_action else {
        return warning;
    };
    // A held press belongs to one failed attempt, even when the next one
    // offers the same text at the same position.
    let key = format!("story-recovery-{}", s.story.revision);
    let mut recovery = col()
        .key(key.as_str())
        .w_full()
        .min_w(0.)
        .gap(8.)
        .child(warning);
    if let StoryAction::Choice(choice) = action {
        // Premises already have an editable draft. A choice needs its own
        // read-only preview, separate from the committed transcript.
        recovery = recovery
            .on_mount(move |_: &mut State, tx| tx.scroll_into_view(key.as_str()))
            .child(theme::hint(t, "Not saved"))
            .child(
                text(choice)
                    .key("story-failed-choice")
                    .font(t.kit.ty.body_medium)
                    .color(t.text)
                    .w_full()
                    .min_w(0.)
                    .wrap_anywhere(),
            );
    }
    let busy = s.story.pending.is_some();
    recovery = recovery
        .child(theme::primary(t, "story-retry", "Retry scene generation", retry).disabled(busy));
    if matches!(action, StoryAction::Choice(_)) {
        recovery = recovery.child(
            theme::button(
                t,
                "story-choose-another",
                "Choose another response",
                refresh,
            )
            .disabled(busy),
        );
    }
    recovery.child(theme::button(
        t,
        "story-provider-setup",
        "Provider settings",
        |s| s.navigate(Screen::Providers),
    ))
}

fn scene_view(s: &State) -> El {
    let t = &s.theme;
    let mut body = col().w_full().gap(16.0);
    if s.story.loading {
        return body.child(
            theme::hint(t, "Loading your saved story…")
                .key("story-loading")
                .role("status"),
        );
    }
    if s.story.load_error == Some(LoadFailure::Character)
        || (current_character(s).is_none() && s.story.load_error.is_none())
    {
        body = body
            .child(heading(t, "Select a character card to begin.").key("story-select-character"));
        body = body.child(if s.story.load_error.is_some() {
            alert(
                t,
                "story-character-error",
                "The active character couldn’t be loaded. Choose a character or try refreshing.",
            )
        } else {
            theme::hint(t, "No active character is selected for the story yet.")
        });
        return body.child(theme::primary(
            t,
            "story-choose-character",
            "Choose a character",
            |s| s.navigate(Screen::Cards),
        ));
    }
    if s.story.load_error == Some(LoadFailure::Scene) {
        body = body.child(alert(
            t,
            "story-load-error",
            "Your saved story couldn’t be loaded. Nothing has changed. Try refreshing.",
        ));
    }
    let state = s.story.state.as_ref();
    let has_lines = state.is_some_and(|state| {
        state.transcript.iter().any(|line| !line.trim().is_empty())
            || !state.subtitle.trim().is_empty()
    });
    if !has_lines {
        body = body.child(theme::hint(t, "No story transcript yet.").key("story-empty"));
    }
    if let Some(state) = state {
        let metric = |value: Option<f64>| {
            value
                .filter(|v| v.is_finite())
                .map_or_else(|| "Not set".into(), |v| v.to_string())
        };
        if has_lines || state.mood.is_some() || state.intimacy.is_some() {
            body = body.child(theme::hint(
                t,
                &format!(
                    "Mood: {} · Intimacy: {} · Tension: {}",
                    metric(state.mood),
                    metric(state.intimacy),
                    state.tension
                ),
            ));
        }
        if let Some(emotion) = state
            .emotion
            .as_deref()
            .filter(|emotion| !emotion.trim().is_empty())
        {
            body = body.child(theme::hint(t, &format!("Emotion: {emotion}")));
        }
        body = body
            .child(theme::field_changed(
                t,
                "story-evaluation",
                "Evaluation payload",
                &s.story.evaluation,
                |s| &mut s.story.evaluation,
                |s, _| s.story.evaluation_error = None,
            ))
            .child(theme::hint(
                t,
                "Apply JSON metrics such as an intimacy, tension, or mood change. Intimacy changes follow your story preferences. Evaluating never generates dialogue.",
            ));
        if let Some(error) = s.story.evaluation_error {
            body = body.child(alert(t, "story-evaluation-error", error));
        }
        body = body.child(
            theme::button(t, "story-evaluate", "Evaluate", evaluate)
                .disabled(s.story.pending.is_some() || s.story.evaluation.text.trim().is_empty()),
        );
        for (i, line) in state
            .transcript
            .iter()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
        {
            body = body.child(
                text(line)
                    .key(format!("story-line-{i}"))
                    .font(t.kit.ty.body)
                    .color(t.text)
                    .wrap_anywhere(),
            );
        }
        if !state.subtitle.trim().is_empty() && !state.transcript.contains(&state.subtitle) {
            body = body.child(
                text(&state.subtitle)
                    .key("story-subtitle")
                    .font(t.kit.ty.body)
                    .color(t.text)
                    .wrap_anywhere(),
            );
        }
        if let Some(error) = s.story.generation_error {
            body = body.child(generation_failure(s, error));
        } else if s.story.pending.is_none() && !state.choices.is_empty() {
            let mut choices = col()
                .key(format!("story-choices-{}", s.story.revision))
                .w_full()
                .min_w(0.)
                .gap(16.);
            for (i, choice) in state.choices.iter().enumerate() {
                choices = choices.child(choice_button(s, i, choice));
            }
            body = body.child(choices);
        }
        if state.transcript.is_empty() && state.subtitle.is_empty() && state.choices.is_empty() {
            let too_long = s.story.premise.text.len() > MAX_CONTEXT_BYTES;
            body = body
                .child(theme::hint(
                    t,
                    "Write a premise below to begin a scene with your saved provider.",
                ))
                .child(
                    theme::field_changed(
                        t,
                        "story-premise",
                        "Scene premise",
                        &s.story.premise,
                        |s| &mut s.story.premise,
                        |s, _| {
                            if s.story.failed_action.take().is_some() {
                                s.story.generation_error = None;
                            }
                        },
                    )
                    .disabled(s.story.pending.is_some()),
                );
            if too_long {
                body = body.child(alert(t, "story-premise-limit", &format!(
                    "Shorten the premise to {MAX_CONTEXT_BYTES} UTF-8 bytes or less. Nothing has been sent."
                )));
            }
            body = body.child(
                theme::button(t, "story-begin", "Begin scene", begin).disabled(
                    s.story.pending.is_some()
                        || s.story.generation_error.is_some()
                        || too_long
                        || s.story.premise.text.trim().is_empty(),
                ),
            );
        } else if state.choices.is_empty() && s.story.pending.is_none() {
            let character_id = state.character_id.clone();
            body = body.child(theme::hint(t, "This saved scene has no offered choices. You can continue the conversation in chat."))
                .child(theme::button(t, "story-continue-chat", "Continue in chat", move |s| s.start_chat(character_id.clone())));
        }
    }
    body
}

fn toggle(s: &State, key: &str, title: &str, value: bool, edit: fn(&mut DatingSimSettings)) -> El {
    selected_button(
        s,
        key,
        &format!("{title}: {}", if value { "On" } else { "Off" }),
        value,
        move |s| {
            if let Some(preferences) = &mut s.story.preferences {
                edit(&mut preferences.value);
                s.story.settings_saved = false;
            }
        },
    )
    .disabled(s.story.settings_saving)
}

fn settings_view(s: &State) -> El {
    let t = &s.theme;
    let mut body = col().w_full().gap(16.0).child(heading(t, "Story preferences"))
        .child(theme::hint(t, "Preferences shape generated scenes. Automatic ticks and scenery playback aren’t run from this page."));
    if let Some(error) = s.story.settings_error {
        body = body.child(alert(t, "story-settings-error", error));
    }
    let Some(preferences) = &s.story.preferences else {
        return body.child(theme::button(
            t,
            "story-settings-retry",
            "Load preferences",
            refresh,
        ));
    };
    let value = &preferences.value;
    for control in [
        toggle(
            s,
            "story-intimacy-gating",
            "Intimacy changes",
            value.intimacy_gating,
            |v| v.intimacy_gating = !v.intimacy_gating,
        ),
        toggle(
            s,
            "story-auto-ticks",
            "Automatic tick preference",
            value.auto_ticks,
            |v| v.auto_ticks = !v.auto_ticks,
        ),
        toggle(
            s,
            "story-branching-choices",
            "Branching choices",
            value.branching_choices,
            |v| v.branching_choices = !v.branching_choices,
        ),
        toggle(
            s,
            "story-lightning-rounds",
            "Lightning rounds",
            value.lightning_rounds,
            |v| v.lightning_rounds = !v.lightning_rounds,
        ),
        toggle(
            s,
            "story-inline-caption",
            "Inline captions",
            value.inline_caption,
            |v| v.inline_caption = !v.inline_caption,
        ),
        toggle(
            s,
            "story-choice-weights",
            "Show choice weights",
            value.show_choice_weights,
            |v| v.show_choice_weights = !v.show_choice_weights,
        ),
    ] {
        body = body.child(control.w_full());
    }
    body = body.child(heading(t, "Game mode"));
    for (mode, label) in [("open_ended", "Open ended"), ("goal_driven", "Goal driven")] {
        body = body.child(
            selected_button(
                s,
                &format!("story-mode-{mode}"),
                label,
                value.game_mode == mode,
                move |s| {
                    if let Some(preferences) = &mut s.story.preferences {
                        preferences.value.game_mode = mode.into();
                        s.story.settings_saved = false;
                    }
                },
            )
            .disabled(s.story.settings_saving),
        );
    }
    body = body
        .child(
            theme::field(
                t,
                "story-context-depth",
                "Context depth",
                &preferences.depth,
                |s| {
                    &mut s
                        .story
                        .preferences
                        .as_mut()
                        .expect("mounted preferences")
                        .depth
                },
            )
            .disabled(s.story.settings_saving),
        )
        .child(
            theme::field(
                t,
                "story-max-score",
                "Maximum score",
                &preferences.score,
                |s| {
                    &mut s
                        .story
                        .preferences
                        .as_mut()
                        .expect("mounted preferences")
                        .score
                },
            )
            .disabled(s.story.settings_saving),
        )
        .child(
            theme::field(
                t,
                "story-max-turns",
                "Maximum turns",
                &preferences.turns,
                |s| {
                    &mut s
                        .story
                        .preferences
                        .as_mut()
                        .expect("mounted preferences")
                        .turns
                },
            )
            .disabled(s.story.settings_saving),
        )
        .child(heading(t, "Scenery preference"));
    for (route, label) in [
        ("inherit", "Use character preference"),
        ("background", "Background"),
        ("widget", "Scene widget"),
        ("bg_widget", "Background and widget"),
    ] {
        body = body.child(
            selected_button(
                s,
                &format!("story-scenery-{route}"),
                label,
                value.scenery_route == route,
                move |s| {
                    if let Some(preferences) = &mut s.story.preferences {
                        preferences.value.scenery_route = route.into();
                        s.story.settings_saved = false;
                    }
                },
            )
            .disabled(s.story.settings_saving),
        );
    }
    if s.story.settings_saved {
        body = body.child(
            theme::hint(t, "Story preferences saved.")
                .key("story-settings-saved")
                .role("status"),
        );
    }
    body.child(
        theme::primary(
            t,
            "story-settings-save",
            if s.story.settings_saving {
                "Saving preferences…"
            } else {
                "Save story preferences"
            },
            save_preferences,
        )
        .disabled(s.story.settings_saving || !preferences.dirty()),
    )
}

fn rebuild_action(range: SummaryRange) -> (&'static str, &'static str) {
    match range {
        SummaryRange::Today => ("story-rebuild-today", "Rebuild today"),
        SummaryRange::Yesterday => ("story-rebuild-yesterday", "Fill yesterday if missing"),
        SummaryRange::All => ("story-rebuild-all", "Rebuild all days"),
    }
}

fn summaries_view(s: &State) -> El {
    let t = &s.theme;
    let mut body = col().w_full().gap(16.0).child(heading(t, "Daily summaries"))
        .child(theme::hint(t, "Shared summaries are shown too. Rebuilding uses your saved provider only for this character and story universe. New blocks are added without replacing existing ones."))
        .child(theme::hint(t, "Showing up to 500 newest daily summaries."));
    if story_scope(s).is_none() {
        return body.child(theme::hint(t, "Load a character’s story to see summaries."));
    }
    body = body.child(
        theme::button(
            t,
            "story-summaries-refresh",
            "Refresh summaries",
            load_summaries,
        )
        .disabled(s.story.summaries_loading),
    );
    if s.story.summaries_loading {
        body = body.child(
            theme::hint(t, "Loading summaries…")
                .key("story-summaries-loading")
                .role("status"),
        );
    }
    if let Some(error) = s.story.summaries_error {
        body = body.child(alert(t, "story-summaries-error", error));
    }
    if s.story.summaries_loaded && s.story.summaries.is_empty() {
        body = body.child(
            theme::hint(t, "No daily summaries in this story scope.").key("story-summaries-empty"),
        );
    }
    for summary in &s.story.summaries {
        body = body.child(
            col()
                .key(format!("story-summary-{}", summary.id))
                .w_full()
                .padding(16.0)
                .gap(8.0)
                .radius(12.0)
                .fill(t.surface)
                .child(heading(t, &summary.day))
                .child(
                    text(&summary.content)
                        .font(t.kit.ty.body)
                        .color(t.text)
                        .wrap(),
                ),
        );
    }
    for range in [
        SummaryRange::Today,
        SummaryRange::Yesterday,
        SummaryRange::All,
    ] {
        let (key, label) = rebuild_action(range);
        body = body.child(
            theme::button(t, key, label, move |s| {
                if let Some(scope) = story_scope(s) {
                    s.story.ask(Confirmation::Rebuild { scope, range });
                }
            })
            .disabled(s.story.pending.is_some()),
        );
    }
    body
}

fn recall_view(s: &State) -> El {
    let t = &s.theme;
    let mut body = col().w_full().gap(16.0).child(heading(t, "Recall"))
        .child(theme::hint(t, "Search this character’s journal in the story universe. Recall never adds memories or changes the story."));
    if story_scope(s).is_none() {
        return body.child(theme::hint(
            t,
            "Load a character’s story to search their memories.",
        ));
    }
    body = body
        .child(theme::field_changed(
            t,
            "story-recall-query",
            "Search memories",
            &s.story.query,
            |s| &mut s.story.query,
            |s, _| s.story.invalidate_recall(),
        ))
        .child(
            theme::button(t, "story-recall-search", "Search memories", recall)
                .disabled(s.story.recall_loading),
        );
    if s.story.recall_loading {
        body = body.child(
            theme::hint(t, "Searching memories…")
                .key("story-recall-loading")
                .role("status"),
        );
    }
    if s.story.recall_error {
        body = body.child(alert(
            t,
            "story-recall-error",
            "Memories couldn’t be retrieved. Your saved memories haven’t changed. Try again.",
        ));
    }
    match &s.story.recall {
        Some(RetrievalResult::Unavailable) => body = body.child(theme::hint(t, "Semantic recall isn’t available: this profile has no embedding backend. Journal search is still available.").key("story-recall-unavailable")),
        Some(RetrievalResult::Available(entries)) => {
            body = body.child(heading(t, "Retrieved memories"));
            if entries.is_empty() { body = body.child(theme::hint(t, "No retrieved memories.").key("story-recall-empty")); }
            for (i, entry) in entries.iter().enumerate() {
                body = body.child(text(&entry.content).key(format!("story-retrieved-{i}")).font(t.kit.ty.body).color(t.text).wrap());
            }
        }
        None => {}
    }
    if let Some(journal) = &s.story.journal {
        body = body.child(heading(t, "Journal matches"));
        if journal.entries.is_empty() {
            body = body.child(
                theme::hint(t, "No journal entries match this search.").key("story-journal-empty"),
            );
        }
        if journal.truncated {
            body = body.child(theme::hint(t, "Only the bounded journal search results are shown. Narrow the search for more specific results."));
        }
        for entry in &journal.entries {
            body = body.child(
                text(&entry.content)
                    .key(format!("story-journal-{}", entry.id))
                    .font(t.kit.ty.body)
                    .color(t.text)
                    .wrap(),
            );
        }
    }
    body
}

fn events_view(s: &State) -> El {
    let t = &s.theme;
    let mut body = col().w_full().gap(16.0).child(heading(t, "Event history"))
        .child(theme::hint(t, "Recent events for this open profile, across all characters. This history is kept in memory, not in the story transcript."))
        .child(theme::button(t, "story-events-refresh", "Refresh event history", load_events).disabled(s.story.events_loading || s.story.events_clearing));
    if s.story.events_loading {
        body = body.child(
            theme::hint(t, "Loading event history…")
                .key("story-events-loading")
                .role("status"),
        );
    }
    if s.story.events_error {
        body = body.child(alert(
            t,
            "story-events-error",
            "Event history couldn’t be read or cleared. Try again.",
        ));
    }
    if s.story.events_loaded && s.story.events.is_empty() {
        body = body.child(theme::hint(t, "No recent events.").key("story-events-empty"));
    }
    for event in &s.story.events {
        body = body.child(
            col()
                .key(format!("story-event-{}", event.id))
                .w_full()
                .gap(8.0)
                .padding(16.0)
                .radius(12.0)
                .fill(t.surface)
                .child(
                    text(&event.text_summary)
                        .font(t.kit.ty.body)
                        .color(t.text)
                        .wrap(),
                )
                .child(theme::hint(t, &event.iso_time)),
        );
    }
    if !s.story.events.is_empty() {
        body = body.child(
            theme::button(t, "story-events-clear", "Clear event history", |s| {
                s.story.ask(Confirmation::ClearEvents)
            })
            .disabled(s.story.events_clearing),
        );
    }
    if s.story.events_clearing {
        body = body.child(theme::hint(t, "Clearing event history…").role("status"));
    }
    body
}

fn confirmation(s: &State, confirmation: &Confirmation, height: f32) -> El {
    let t = &s.theme;
    let generation = s.story.confirmation_generation;
    let (key, title, detail, cancel_key, confirm_key, (opener, confirm_label)) = match confirmation
    {
        Confirmation::Rebuild { range, .. } => {
            let (title, detail) = match range {
                SummaryRange::Today => (
                    "Rebuild today’s summary?",
                    "The provider and model selected when the job starts may receive today’s chats for this character and story universe. Adding a summary may remove older summaries in this scope.",
                ),
                SummaryRange::Yesterday => (
                    "Fill yesterday’s missing summary?",
                    "The provider and model selected when the job starts may receive yesterday’s chats for this character and story universe only if yesterday’s summary is missing. No summaries will be removed.",
                ),
                SummaryRange::All => (
                    "Rebuild summaries for all days?",
                    "The provider and model selected when the job starts may receive chats from all days for this character and story universe. Retention may remove older summaries in this scope even without new chats.",
                ),
            };
            (
                "story-rebuild-confirmation",
                title,
                detail,
                "story-rebuild-cancel",
                "story-rebuild-confirm",
                rebuild_action(*range),
            )
        }
        Confirmation::ClearEvents => (
            "story-clear-confirmation",
            "Clear event history?",
            "This clears recent events for every character in the open profile. Saved conversations, memories, and stories won’t be deleted.",
            "story-events-clear-cancel",
            "story-events-clear-confirm",
            ("story-events-clear", "Clear event history"),
        ),
    };
    let dismiss = move |s: &mut State, _tx: &mut Tx| {
        if s.story.confirmation_generation == generation {
            s.story.confirmation = None;
        }
    };
    let actions = col()
        .key(format!("story-confirm-actions-{generation}"))
        .w_full()
        .gap(16.0)
        .child(theme::tx_button(t, cancel_key, "Cancel", dismiss))
        .child(theme::primary(t, confirm_key, confirm_label, move |s| {
            if s.story.confirmation_generation != generation {
                return;
            }
            match s.story.confirmation.take() {
                Some(Confirmation::Rebuild { scope, range }) => rebuild(s, scope, range),
                Some(Confirmation::ClearEvents) => clear_events(s),
                None => {}
            }
        }));
    el().key("story-confirm-backdrop")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .padding(16.0)
        .fill(rune::Color::BLACK.alpha(0.35))
        .child(
            col()
                .key(key)
                .role("dialog")
                .label(title)
                .w_full()
                .max_w(480.0)
                .padding(20.0)
                .gap(16.0)
                .radius(16.0)
                .fill(t.surface)
                .max_h((height - 32.0).max(0.0))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .modal_tx(true, dismiss)
                .focus_return(opener)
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
                })
                .child(heading(t, title).w_full().min_w(0.0).wrap_anywhere())
                .child(theme::hint(t, detail).w_full().min_w(0.0).wrap_anywhere())
                .child(actions),
        )
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = &s.theme;
    let mut tabs = row().w_full().flex_wrap().gap(8.0);
    for (tab_kind, key, label) in [
        (Tab::Scene, "scene", "Scene"),
        (Tab::Settings, "settings", "Story preferences"),
        (Tab::Summaries, "summaries", "Daily summaries"),
        (Tab::Recall, "recall", "Recall"),
        (Tab::Events, "events", "Event history"),
    ] {
        tabs = tabs.child(selected_button(
            s,
            &format!("story-tab-{key}"),
            label,
            s.story.tab == tab_kind,
            move |s| tab(s, tab_kind),
        ));
    }
    tabs = tabs.child(
        theme::button(t, "story-refresh", "Refresh saved story", refresh)
            .disabled(s.story.loading || s.story.pending.is_some()),
    );
    let mut body = col().w_full().gap(16.0).child(tabs);
    if !s.cards.is_empty() {
        let mut characters = row().gap(8.0);
        for card in &s.cards {
            let id = card.id.clone();
            characters = characters.child(selected_button(
                s,
                &format!("story-character-{}", card.id),
                &card.name,
                s.story.load_error != Some(LoadFailure::Character)
                    && current_character(s) == Some(card.id.as_str()),
                move |s| select_character(s, id.clone()),
            ));
        }
        body = body.child(
            row()
                .w_full()
                .center_y()
                .gap(12.)
                .child(heading(t, "Character"))
                .child(
                    row()
                        .grow(1.)
                        .min_w(0.)
                        .h(52.)
                        .scroll_x()
                        .scroll_x_wheel(true)
                        .child(characters),
                ),
        );
    }
    // A choice can be thousands of lines below the top of the transcript.
    // Keep cancellation beside Back, outside the scrolled reading surface.
    let mut header = col().w_full().gap(8.).child(
        row()
            .w_full()
            .gap(16.)
            .center_y()
            .child(theme::back(t))
            .child(theme::title(t, "Story")),
    );
    if let Some(pending) = &s.story.pending {
        let (key, message) = match pending.kind {
            Work::Narrative => ("story-generating", "Creating the next scene…"),
            Work::Rebuild => ("story-rebuilding", "Rebuilding daily summaries…"),
            Work::Evaluate => ("story-evaluating", "Applying the evaluation…"),
        };
        let id = pending.id;
        header = header.child(
            row()
                .key(format!("story-pending-{id}"))
                .w_full()
                .gap(8.)
                .center_y()
                .child(
                    theme::hint(t, message)
                        .key(key)
                        .role("status")
                        .grow(1.)
                        .min_w(0.),
                )
                .child(theme::button(t, "story-cancel", "Cancel", move |s| {
                    cancel_work(s, id)
                })),
        );
    } else if !s.story.loading
        && let Some(status) = &s.story.status
    {
        body = body.child(theme::hint(t, status).key("story-status").role("status"));
    }
    body = body.child(match s.story.tab {
        Tab::Scene => scene_view(s),
        Tab::Settings => settings_view(s),
        Tab::Summaries => summaries_view(s),
        Tab::Recall => recall_view(s),
        Tab::Events => events_view(s),
    });
    let mut page = el().key("story-page").w_full().h_full().fill(t.bg).child(
        col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .padding(16.0)
            .gap(16.0)
            .child(header)
            .child(
                col()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(body),
            ),
    );
    if let Some(value) = &s.story.confirmation {
        page = page.child(confirmation(s, value, cx.window_size().1));
    }
    page
}
