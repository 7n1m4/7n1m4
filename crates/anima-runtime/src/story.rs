// SPDX-License-Identifier: MIT

//! Character-owned story progress and explicit memory generation.
//!
//! The core dating evaluator, narrative generator, daily summarizer and event
//! ledger remain the authorities. Generated results are committed only after
//! cancellation and ownership/revision checks; no fallback narrative is made.

use crate::memory::MemoryScope;
use crate::{AppEvent, RuntimeError, RuntimeHandle, Services};
use anima_core::dating_sim::{MoodState, Variables};
use anima_core::dating_sim_choices::{
    NARRATIVE_MAX_CHOICES, NARRATIVE_MAX_CHOICE_BYTES, NARRATIVE_MAX_SUBTITLE_BYTES,
};
use anima_core::memory::short_term::previous_local_day_key;
use anima_core::memory::{
    bucket_sessions_by_day, format_local_day_key, session_matches_scope, SessionBucket,
    ShortTermMemoryConfig, ShortTermMemoryService,
};
use anima_core::settings::DatingSimSettings;
use anima_core::{AiriSystemEvent, DatingSimService};
use anima_llm::{ChatProvider, ProviderConfig};
use anima_store::{
    params, Database, MessageRepo, StoredMessage, StoredSession, StoredSummary, SummaryScope,
};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

/// Counts from the existing core daily-summary service.
pub use anima_core::memory::RebuildResult as SummaryRebuild;

/// UTF-8 budget for a scene request. Only history may be shortened to fit.
pub const MAX_CONTEXT_BYTES: usize = 8 * 1024;

/// Durable progress belonging to exactly one character.
///
/// Numeric mood is retained independently of the evaluator's textual emotion.
/// Empty progress contains no invented dialogue or offered actions.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryState {
    /// Character owning this progress; never taken from a generated response.
    pub character_id: String,
    /// Optional saved universe context.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub universe_id: Option<String>,
    /// Monotonic native revision, checked before any replacement.
    pub revision: u64,
    /// Optional legacy numeric mood used by the narrative prompt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mood: Option<f64>,
    /// Optional saved intimacy, changed only by the core evaluator.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intimacy: Option<f64>,
    /// Current core tension metric.
    pub tension: f64,
    /// Last explicitly generated evaluation mood, if present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emotion: Option<String>,
    /// Ordered player choices and generated scene lines.
    pub transcript: Vec<String>,
    /// Last saved or generated scene text.
    pub subtitle: String,
    /// Offered choices, never locally fabricated.
    pub choices: Vec<String>,
}

impl Default for StoryState {
    fn default() -> Self {
        Self {
            character_id: String::new(),
            universe_id: None,
            revision: 0,
            mood: None,
            intimacy: None,
            tension: Variables::default().tension,
            emotion: None,
            transcript: Vec::new(),
            subtitle: String::new(),
            choices: Vec::new(),
        }
    }
}

impl StoryState {
    /// Classify the current metrics using the actual core mood thresholds.
    pub fn mood_state(&self) -> MoodState {
        Variables {
            intimacy: self.intimacy.unwrap_or_default(),
            tension: self.tension,
            ..Variables::default()
        }
        .mood()
    }

    // Stage the action on the private snapshot. No history is published until
    // the provider has supplied a valid scene and the revision check commits.
    fn prepare_narrative(
        &mut self,
        action: StoryAction,
    ) -> Result<anima_types::DatingSimGenerateNarrativeRequest, StoryError> {
        let action = match action {
            StoryAction::Begin(premise)
                if premise.len() <= MAX_CONTEXT_BYTES
                    && !premise.trim().is_empty()
                    && self.transcript.is_empty()
                    && self.subtitle.is_empty()
                    && self.choices.is_empty() =>
            {
                premise
            }
            StoryAction::Choice(choice) if self.choices.contains(&choice) => choice,
            _ => return Err(StoryError::InvalidChoice),
        };
        // Legacy progress can display a subtitle outside the transcript.
        if !self.subtitle.trim().is_empty() && !self.transcript.contains(&self.subtitle) {
            self.transcript.push(std::mem::take(&mut self.subtitle));
        }
        self.transcript.push(action);
        Ok(anima_types::DatingSimGenerateNarrativeRequest {
            character_id: Some(self.character_id.clone()),
            universe_id: self.universe_id.clone(),
            context: bounded_context(&self.transcript),
            mood: self.mood,
            intimacy: self.intimacy,
        })
    }
}

/// An explicit player action, not a command or provider configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoryAction {
    /// Begin empty progress with a nonblank premise of at most [`MAX_CONTEXT_BYTES`].
    Begin(String),
    /// Select one of the exact choices currently offered by the story.
    Choice(String),
}

/// A story action pinned to the character and revision the user saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoryRequest {
    /// Character whose progress may change.
    pub character_id: String,
    /// Revision from the displayed state.
    pub revision: u64,
    /// Explicit premise or offered choice.
    pub action: StoryAction,
}

/// A generated scene that has actually committed to the selected character.
#[derive(Clone, Debug, PartialEq)]
pub struct StoryTurn {
    /// Authoritative committed state.
    pub state: StoryState,
    /// Resolved non-secret provider identity.
    pub provider_id: String,
    /// Resolved model identity.
    pub model: String,
}

/// Which local-calendar activity to summarize.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummaryRange {
    /// Rebuild each day containing scoped, summarizable activity.
    All,
    /// Rebuild today's activity only.
    Today,
    /// Create yesterday's block only if that exact scope has none.
    Yesterday,
}

/// One-shot cancellation for a story or summary operation.
#[derive(Clone, Debug)]
pub struct StoryCancellation {
    signal: watch::Sender<bool>,
}

impl Default for StoryCancellation {
    fn default() -> Self {
        let (signal, _) = watch::channel(false);
        Self { signal }
    }
}

impl StoryCancellation {
    /// Cancel outstanding generation without changing durable progress.
    pub fn cancel(&self) {
        self.signal.send_replace(true);
    }

    async fn cancelled(&self) {
        let mut receiver = self.signal.subscribe();
        let _ = receiver.wait_for(|cancelled| *cancelled).await;
    }
}

/// Runtime-owned cancellation of story work during profile shutdown.
#[derive(Clone, Debug, Default)]
pub struct StoryOperations {
    cancellation: StoryCancellation,
}

impl StoryOperations {
    /// Stop all story and summary awaits without blocking the caller.
    pub fn stop(&self) {
        self.cancellation.cancel();
    }

    /// Reopen admission after a failed shutdown leaves the profile open.
    pub fn reopen(&self) {
        self.cancellation.signal.send_replace(false);
    }

    fn check(&self, caller: &StoryCancellation) -> Result<(), StoryError> {
        if *caller.signal.borrow() || *self.cancellation.signal.borrow() {
            Err(StoryError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// User-safe failures without raw provider responses, SQL or secret values.
#[derive(Debug, thiserror::Error)]
pub enum StoryError {
    /// No valid, bounded character identifier was supplied.
    #[error("select a character for this story")]
    InvalidCharacter,
    /// Progress or evaluation content is invalid for this operation.
    #[error("story progress could not be used")]
    InvalidState,
    /// The submitted action was not offered by the current state.
    #[error("choose an option from the current scene")]
    InvalidChoice,
    /// The saved progress or summary sources changed while work was pending.
    #[error("this story changed; refresh before continuing")]
    Stale,
    /// No enabled saved provider/model is available; no fallback is attempted.
    #[error("choose an available conversation provider in settings")]
    ProviderUnavailable,
    /// Real generation failed or returned no valid scene/summary.
    #[error("generation is unavailable; your saved progress is unchanged")]
    GenerationFailed,
    /// The caller or profile shutdown cancelled the operation.
    #[error("generation cancelled")]
    Cancelled,
    /// The runtime closed or local storage/worker failed.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

impl From<anyhow::Error> for StoryError {
    fn from(error: anyhow::Error) -> Self {
        error
            .downcast::<Self>()
            .unwrap_or(Self::Runtime(RuntimeError::Store))
    }
}

struct StorySnapshot {
    state: StoryState,
    raw: Option<String>,
}

enum StoryUpdate<'a> {
    Edit,
    Generated(&'a StoryOperations, &'a StoryCancellation),
}

impl RuntimeHandle {
    /// Read one explicit character's saved progress without generating content.
    ///
    /// Missing progress is empty. An unreadable row or mismatched embedded
    /// owner is an error, never permission to overwrite an apparently empty scene.
    pub async fn story_state(&self, character_id: &str) -> Result<StoryState, StoryError> {
        let character_id = character(character_id)?;
        self.read(move |services| Ok(load_story(services, &character_id)?.state))
            .await
    }

    /// Save explicit edits against the latest revision, preserving unknown JSON.
    ///
    /// The underlying existing key/value row is compared and replaced in one
    /// transaction; another card's row can never be a replacement target.
    pub async fn save_story(
        &self,
        mut state: StoryState,
        expected_revision: u64,
    ) -> Result<StoryState, StoryError> {
        state.character_id = character(&state.character_id)?;
        self.write(move |services| {
            let snapshot = load_story(services, &state.character_id)?;
            if state.revision != expected_revision || snapshot.state.revision != expected_revision {
                return Err(StoryError::Stale);
            }
            commit_story(
                services,
                snapshot.raw,
                expected_revision,
                state,
                StoryUpdate::Edit,
            )
        })
        .await
    }

    /// Generate using the saved provider and commit one complete player choice.
    ///
    /// Failure, cancellation, stale revision or SQLite refusal leaves every
    /// transcript line, offered choice and metric unchanged. The runtime permit
    /// remains held throughout the actual core generation and commit.
    pub async fn advance_story(
        &self,
        request: StoryRequest,
        cancellation: StoryCancellation,
    ) -> Result<StoryTurn, StoryError> {
        let permit = self.acquire()?;
        let lifecycle = permit.story.clone();
        lifecycle.check(&cancellation)?;
        let character_id = character(&request.character_id)?;
        let (snapshot, input, provider, chat) = self
            .read(move |services| {
                services
                    .core
                    .db
                    .with_connection(|connection| require_character(connection, &character_id))?;
                let mut snapshot = load_story(services, &character_id)?;
                if snapshot.state.revision != request.revision {
                    return Err(StoryError::Stale);
                }
                let input = snapshot.state.prepare_narrative(request.action)?;
                let provider = crate::providers::selection(&services.core)
                    .map_err(|_| StoryError::ProviderUnavailable)?
                    .ok_or(StoryError::ProviderUnavailable)?;
                Ok((snapshot, input, provider, services.core.chat.clone()))
            })
            .await?;
        let (provider_id, config, model) = provider;
        let result = tokio::select! {
            biased;
            _ = cancellation.cancelled() => return Err(StoryError::Cancelled),
            _ = lifecycle.cancellation.cancelled() => return Err(StoryError::Cancelled),
            result = chat.generate_narrative(&provider_id, config, &model, input) =>
                result.map_err(|_| StoryError::GenerationFailed)?,
        };
        lifecycle.check(&cancellation)?;
        let revision = snapshot.state.revision;
        let mut state = snapshot.state;
        state.transcript.push(result.subtitle.clone());
        state.subtitle = result.subtitle;
        state.choices = result.choices;
        let state = self
            .write(move |services| {
                commit_story(
                    services,
                    snapshot.raw,
                    revision,
                    state,
                    StoryUpdate::Generated(&lifecycle, &cancellation),
                )
            })
            .await?;
        drop(permit);
        Ok(StoryTurn {
            state,
            provider_id: result.provider_id,
            model: result.model,
        })
    }

    /// Apply a real core parameter evaluation using the saved intimacy toggle.
    ///
    /// Parsing, metric updates and revision replacement are one serialized
    /// operation. Invalid input cannot partially mutate a character's state.
    pub async fn evaluate_story(
        &self,
        character_id: &str,
        revision: u64,
        raw: String,
    ) -> Result<StoryState, StoryError> {
        let character_id = character(character_id)?;
        self.write(move |services| {
            let snapshot = load_story(services, &character_id)?;
            if snapshot.state.revision != revision {
                return Err(StoryError::Stale);
            }
            let settings = services
                .core
                .settings()
                .load_section::<DatingSimSettings>()?;
            let outcome = anima_core::dating_sim::evaluate_with_settings(
                &raw,
                snapshot.state.intimacy.unwrap_or_default(),
                snapshot.state.tension,
                &settings,
            )
            .map_err(|_| StoryError::InvalidState)?;
            // A syntactically valid but unrelated object is not an evaluation.
            // Zero and clamped deltas, on the other hand, are legitimate results.
            if !outcome.has_intimacy_change && !outcome.has_tension_change && outcome.mood.is_none()
            {
                return Err(StoryError::InvalidState);
            }
            let mut state = snapshot.state;
            if settings.intimacy_gating && outcome.has_intimacy_change {
                state.intimacy = Some(outcome.intimacy);
            }
            state.tension = outcome.tension;
            if outcome.mood.is_some() {
                state.emotion = outcome.mood;
            }
            commit_story(services, snapshot.raw, revision, state, StoryUpdate::Edit)
        })
        .await
    }

    /// Rebuild exact-owner daily summaries through the actual core service.
    ///
    /// Only the messages belonging to each local day are staged in private
    /// in-memory SQLite. All generated blocks and scoped retention changes
    /// commit together, after verifying that source history and existing
    /// summaries are unchanged. Provider absence/failure never prunes data.
    /// Distinct existing blocks for the same day are retained, as in core.
    /// An idle daily action does not run retention. Ensuring yesterday never
    /// prunes, even when it creates a block; a full rebuild always runs retention.
    pub async fn rebuild_summaries(
        &self,
        scope: MemoryScope,
        range: SummaryRange,
        cancellation: StoryCancellation,
    ) -> Result<SummaryRebuild, StoryError> {
        let permit = self.acquire()?;
        let lifecycle = permit.story.clone();
        lifecycle.check(&cancellation)?;
        let prepared = self
            .read(move |services| prepare_rebuild(services, scope, range))
            .await?;
        let mut result = SummaryRebuild {
            created: 0,
            updated: 0,
            skipped: 0,
            pruned: 0,
        };
        if range != SummaryRange::All && prepared.buckets.is_empty() {
            lifecycle.check(&cancellation)?;
            return Ok(result);
        }
        let mut generated = Vec::with_capacity(prepared.buckets.len());
        for (day, bucket) in prepared.buckets {
            lifecycle.check(&cancellation)?;
            let providers = prepared.providers.clone();
            let config = prepared.config;
            let (service, sessions) =
                tokio::task::spawn_blocking(move || stage_day(bucket, providers, config))
                    .await
                    .map_err(|_| RuntimeError::Worker)??;
            let summary = tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Err(StoryError::Cancelled),
                _ = lifecycle.cancellation.cancelled() => return Err(StoryError::Cancelled),
                work = tokio::time::timeout(Duration::from_secs(30), service.summarize_day_scoped(
                    &day, &sessions, &prepared.provider.0, prepared.provider.1.clone(),
                    &prepared.provider.2, &prepared.scope,
                )) => work.map_err(|_| StoryError::GenerationFailed)?
                    .map_err(|_| StoryError::GenerationFailed)?,
            };
            if prepared.summaries.iter().any(|row| row.day == day) {
                result.updated += 1;
            } else {
                result.created += 1;
            }
            generated.push(summary);
        }
        let state = RebuildCommit {
            scope: prepared.scope,
            inputs: prepared.inputs,
            summaries: prepared.summaries,
            generated,
            max_days: prepared.config.max_days,
        };
        let result = self.write(move |services| -> Result<_, StoryError> {
            lifecycle.check(&cancellation)?;
            result.pruned = services.core.db.with_connection(|connection| {
                let tx = connection.unchecked_transaction()?;
                if read_inputs(&tx, &state.scope)? != state.inputs
                    || read_summaries(&tx, &state.scope)? != state.summaries
                {
                    return Err(StoryError::Stale.into());
                }
                for summary in &state.generated {
                    let written = tx.execute(
                        "insert into summaries (id,day,content,source_session_ids,token_estimate,created_at,character_id,universe_id)
                         values (?1,?2,?3,?4,?5,?6,?7,?8)",
                        params![summary.id, summary.day, summary.content,
                            serde_json::to_string(&summary.source_session_ids)?, summary.token_estimate,
                            summary.created_at, summary.character_id, summary.universe_id],
                    )?;
                    anyhow::ensure!(written == 1, "summary write refused");
                }
                let pruned = if range == SummaryRange::Yesterday {
                    0
                } else {
                    prune_summaries(&tx, &state)?
                };
                lifecycle.check(&cancellation)?;
                tx.commit()?;
                Ok(u32::try_from(pruned).unwrap_or(u32::MAX))
            })?;
            if !state.generated.is_empty() || result.pruned != 0 {
                services.publish(AppEvent::MemoryChanged);
            }
            Ok(result)
        }).await?;
        drop(permit);
        Ok(result)
    }

    /// Read the real profile event ledger, newest first, at its 500-entry cap.
    pub async fn recent_events(&self, limit: usize) -> Result<Vec<AiriSystemEvent>, StoryError> {
        self.read(move |services| Ok(services.event_log.recent(limit.min(500))))
            .await
    }

    /// Read the core ledger's human-readable text without making a second log.
    pub async fn recent_event_text(&self, limit: usize) -> Result<String, StoryError> {
        self.read(move |services| Ok(services.event_log.recent_text(limit.min(500))))
            .await
    }

    /// Append an explicit event through the existing in-memory ledger service.
    pub async fn append_event(
        &self,
        event: AiriSystemEvent,
    ) -> Result<AiriSystemEvent, StoryError> {
        self.write(move |services| {
            let event = services.event_log.append(event);
            services.publish(AppEvent::MemoryChanged);
            Ok(event)
        })
        .await
    }

    /// Explicitly clear only the in-memory ledger, never durable memory rows.
    pub async fn clear_events(&self) -> Result<(), StoryError> {
        self.write(|services| {
            services.event_log.clear();
            services.publish(AppEvent::MemoryChanged);
            Ok(())
        })
        .await
    }
}

fn character(value: &str) -> Result<String, StoryError> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 128 {
        return Err(StoryError::InvalidCharacter);
    }
    Ok(value.to_owned())
}

fn load_story(services: &Services, character_id: &str) -> Result<StorySnapshot, StoryError> {
    let raw = DatingSimService::new(services.core.db.clone()).get_state(character_id)?;
    let state = decode_story(character_id, raw.as_deref())?;
    Ok(StorySnapshot { state, raw })
}

fn document(raw: &str) -> Option<Value> {
    serde_json::from_str(raw).ok().or_else(|| {
        let normalized = finite_json(raw);
        if matches!(&normalized, Cow::Borrowed(_)) {
            None
        } else {
            serde_json::from_str(&normalized).ok()
        }
    })
}

fn decode_story(character_id: &str, raw: Option<&str>) -> Result<StoryState, StoryError> {
    let mut state = StoryState {
        character_id: character_id.to_owned(),
        ..StoryState::default()
    };
    let Some(raw) = raw.filter(|text| !text.trim().is_empty()) else {
        return Ok(state);
    };
    let value = document(raw).ok_or(StoryError::InvalidState)?;
    if let Some(text) = value.as_str() {
        if !text.is_empty() {
            state.transcript.push(text.to_owned());
        }
        return Ok(state);
    }
    let object = value.as_object().ok_or(StoryError::InvalidState)?;
    if object
        .get("characterId")
        .and_then(Value::as_str)
        .is_some_and(|owner| !owner.trim().is_empty() && owner.trim() != character_id)
    {
        return Err(StoryError::InvalidState);
    }
    state.universe_id = object
        .get("universeId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    if state
        .universe_id
        .as_ref()
        .is_some_and(|id| id.chars().count() > 128)
    {
        return Err(StoryError::InvalidState);
    }
    state.revision = match object.get("revision") {
        Some(value) => value.as_u64().ok_or(StoryError::InvalidState)?,
        None => 0,
    };
    let metric = |key: &str| {
        object
            .get(key)
            .or_else(|| object.get("variables").and_then(|values| values.get(key)))
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
    };
    state.mood = metric("mood");
    state.intimacy = metric("intimacy");
    state.tension = metric("tension").unwrap_or(state.tension);
    state.emotion = object
        .get("emotion")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Some(value) = object.get("transcript").filter(|value| !value.is_null()) {
        let lines = value.as_array().ok_or(StoryError::InvalidState)?;
        state.transcript = lines
            .iter()
            .filter_map(transcript_line)
            .map(str::to_owned)
            .collect();
        if state.transcript.is_empty() && lines.iter().any(|line| !line.is_string()) {
            return Err(StoryError::InvalidState);
        }
    }
    if let Some(value) = object.get("choices").filter(|value| !value.is_null()) {
        let choices = value.as_array().ok_or(StoryError::InvalidState)?;
        for choice in selectable_choices(choices) {
            if state.choices.len() == NARRATIVE_MAX_CHOICES {
                return Err(StoryError::InvalidState);
            }
            state.choices.push(choice.to_owned());
        }
        if !choices.is_empty() && state.choices.is_empty() {
            return Err(StoryError::InvalidState);
        }
    }
    state.subtitle = object
        .get("subtitle")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok(state)
}

fn transcript_line(value: &Value) -> Option<&str> {
    value.as_str().filter(|line| !line.is_empty())
}

fn valid_choice(choice: &str) -> bool {
    choice.len() <= NARRATIVE_MAX_CHOICE_BYTES && !choice.trim().is_empty()
}

fn selectable_choices(choices: &[Value]) -> impl Iterator<Item = &str> {
    choices
        .iter()
        .filter_map(Value::as_str)
        .filter(|choice| valid_choice(choice))
}

fn require_character(connection: &Connection, id: &str) -> anyhow::Result<()> {
    let exists: bool = connection.query_row(
        "select exists(select 1 from cards where id = ?1)",
        [id],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(StoryError::InvalidCharacter.into());
    }
    Ok(())
}

fn commit_story(
    services: &Services,
    raw: Option<String>,
    expected_revision: u64,
    mut state: StoryState,
    update: StoryUpdate<'_>,
) -> Result<StoryState, StoryError> {
    if state.revision != expected_revision || !state.tension.is_finite() {
        return Err(StoryError::InvalidState);
    }
    state.mood = state.mood.filter(|value| value.is_finite());
    state.intimacy = state.intimacy.filter(|value| value.is_finite());
    state.universe_id = state
        .universe_id
        .take()
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty());
    if state
        .universe_id
        .as_ref()
        .is_some_and(|id| id.chars().count() > 128)
        || state.subtitle.len() > NARRATIVE_MAX_SUBTITLE_BYTES
        || state.choices.len() > NARRATIVE_MAX_CHOICES
        || state.choices.iter().any(|choice| !valid_choice(choice))
    {
        return Err(StoryError::InvalidState);
    }
    state.revision = expected_revision
        .checked_add(1)
        .ok_or(StoryError::InvalidState)?;
    let mut object = raw
        .as_deref()
        .and_then(document)
        .and_then(|value| match value {
            Value::Object(object) => Some(object),
            _ => None,
        })
        .unwrap_or_default();
    // Optional fields may be absent from the new projection. Required fields
    // are replaced by `extend` below.
    for key in ["universeId", "mood", "intimacy", "emotion"] {
        object.remove(key);
    }
    let Value::Object(mut known) =
        serde_json::to_value(&state).map_err(|_| StoryError::InvalidState)?
    else {
        return Err(StoryError::InvalidState);
    };
    // An older transcript may interleave dialogue with opaque objects. Keep
    // those positions intact and append only the new visible suffix. Replacing
    // the visible prefix would make the opaque entries ambiguous.
    if let Some(lines) = object
        .get_mut("transcript")
        .and_then(Value::as_array_mut)
        .filter(|lines| lines.iter().any(|line| transcript_line(line).is_none()))
    {
        let Some(Value::Array(projected)) = known.remove("transcript") else {
            return Err(StoryError::InvalidState);
        };
        let mut suffix = projected.into_iter();
        for previous in lines.iter().filter_map(transcript_line) {
            if suffix.next().as_ref().and_then(Value::as_str) != Some(previous) {
                return Err(StoryError::InvalidState);
            }
        }
        lines.extend(suffix);
    }
    // A metric edit must not erase opaque legacy entries filtered from the
    // choice buttons. A generated scene always replaces the previous offers.
    if matches!(update, StoryUpdate::Edit)
        && object
            .get("choices")
            .and_then(Value::as_array)
            .is_some_and(|choices| {
                choices.len() > state.choices.len()
                    && selectable_choices(choices).eq(state.choices.iter().map(String::as_str))
            })
    {
        known.remove("choices");
    }
    object.extend(known);
    if let Some(variables) = object.get_mut("variables").and_then(Value::as_object_mut) {
        for (key, value) in [
            ("mood", state.mood),
            ("intimacy", state.intimacy),
            ("tension", Some(state.tension)),
        ] {
            if let Some(value) = value {
                variables.insert(key.into(), Value::from(value));
            } else {
                variables.remove(key);
            }
        }
    }
    let encoded = serde_json::to_string(&object).map_err(|_| StoryError::InvalidState)?;
    services.core.db.with_connection(|connection| {
        let tx = connection.unchecked_transaction()?;
        let current: Option<String> = tx
            .query_row(
                "select value from dating_sim_state where key = ?1",
                params![state.character_id],
                |row| row.get(0),
            )
            .optional()?;
        if current != raw {
            return Err(StoryError::Stale.into());
        }
        if let StoryUpdate::Generated(lifecycle, caller) = update {
            lifecycle.check(caller)?;
            require_character(&tx, &state.character_id)?;
        }
        // The core repository deliberately stores opaque values; this native
        // compare-and-replace needs its surrounding transaction as well.
        let written = tx.execute(
            "insert into dating_sim_state (key,value) values (?1,?2)
             on conflict(key) do update set value = excluded.value",
            params![state.character_id, encoded],
        )?;
        // SQLite can silently ignore a write. Never publish an uncommitted scene.
        anyhow::ensure!(written == 1, "story write refused");
        if let StoryUpdate::Generated(lifecycle, caller) = update {
            lifecycle.check(caller)?;
        }
        tx.commit()?;
        Ok(())
    })?;
    services.publish(AppEvent::StoryChanged {
        character_id: state.character_id.clone(),
    });
    Ok(state)
}

fn bounded_context(history: &[String]) -> String {
    let mut remaining = MAX_CONTEXT_BYTES;
    let mut parts = Vec::new();
    for text in history.iter().rev() {
        if !parts.is_empty() {
            if remaining == 0 {
                break;
            }
            remaining -= 1;
        }
        let mut start = text.len().saturating_sub(remaining);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        let tail = &text[start..];
        remaining -= tail.len();
        parts.push(tail);
        if start != 0 || remaining == 0 {
            break;
        }
    }
    parts.reverse();
    parts.join("\n")
}

// Dart's legacy JSON decoder admitted overflowing numbers. Normalize only
// syntactically valid numeric tokens outside strings, so one nonfinite metric
// cannot discard an otherwise valid transcript or a neighbouring finite value.
fn finite_json(raw: &str) -> Cow<'_, str> {
    static NUMBER: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?$")
            .expect("constant JSON number grammar")
    });
    let bytes = raw.as_bytes();
    let mut index = 0;
    let mut copied = 0;
    let mut output = String::new();
    while index < bytes.len() {
        if bytes[index] == b'"' {
            index += 1;
            while index < bytes.len() {
                match bytes[index] {
                    b'\\' => index = (index + 2).min(bytes.len()),
                    b'"' => {
                        index += 1;
                        break;
                    }
                    _ => index += 1,
                }
            }
        } else if bytes[index] == b'-' || bytes[index].is_ascii_digit() {
            let start = index;
            while index < bytes.len()
                && (bytes[index].is_ascii_digit()
                    || matches!(bytes[index], b'-' | b'+' | b'.' | b'e' | b'E'))
            {
                index += 1;
            }
            let token = &raw[start..index];
            if NUMBER.is_match(token) && token.parse::<f64>().is_ok_and(|value| !value.is_finite())
            {
                output.push_str(&raw[copied..start]);
                output.push_str("null");
                copied = index;
            }
        } else {
            index += 1;
        }
    }
    if copied == 0 {
        Cow::Borrowed(raw)
    } else {
        output.push_str(&raw[copied..]);
        Cow::Owned(output)
    }
}

type SummaryInputs = Vec<(StoredSession, Vec<StoredMessage>)>;
type ProviderTable = Arc<Mutex<HashMap<String, Arc<dyn ChatProvider>>>>;

struct PreparedRebuild {
    scope: SummaryScope,
    inputs: SummaryInputs,
    summaries: Vec<StoredSummary>,
    buckets: Vec<(String, Vec<SessionBucket>)>,
    provider: (String, ProviderConfig, String),
    providers: ProviderTable,
    config: ShortTermMemoryConfig,
}

struct RebuildCommit {
    scope: SummaryScope,
    inputs: SummaryInputs,
    summaries: Vec<StoredSummary>,
    generated: Vec<StoredSummary>,
    max_days: u32,
}

fn prune_summaries(connection: &Connection, state: &RebuildCommit) -> anyhow::Result<usize> {
    let scope = &state.scope;
    let Some(cutoff) = connection
        .query_row(
            "select distinct day from summaries where character_id is ?1 and universe_id is ?2
             order by day desc limit 1 offset ?3",
            params![scope.character_id, scope.universe_id, state.max_days],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(0);
    };
    let expired = params![scope.character_id, scope.universe_id, cutoff];
    connection.execute(
        "delete from memory_embeddings where kind = 'summary' and id in (
            select 'summary:' || id from summaries
            where character_id is ?1 and universe_id is ?2 and day <= ?3)",
        expired,
    )?;
    let pruned = connection.execute(
        "delete from summaries where character_id is ?1 and universe_id is ?2 and day <= ?3",
        expired,
    )?;
    // Either DELETE can be silently ignored. Check the exact pre-delete IDs
    // from the validated snapshot, including newly generated expired blocks.
    // An embedding need not have existed, but neither row may survive.
    let mut remains = connection.prepare(
        "select 1 from summaries where id = ?1 union all
         select 1 from memory_embeddings where kind = 'summary' and id = 'summary:' || ?1",
    )?;
    for summary in state.summaries.iter().chain(&state.generated) {
        if summary.day <= cutoff {
            anyhow::ensure!(!remains.exists([&summary.id])?, "summary retention refused");
        }
    }
    Ok(pruned)
}

fn prepare_rebuild(
    services: &Services,
    scope: MemoryScope,
    range: SummaryRange,
) -> Result<PreparedRebuild, StoryError> {
    let provider = crate::providers::selection(&services.core)
        .map_err(|_| StoryError::ProviderUnavailable)?
        .ok_or(StoryError::ProviderUnavailable)?;
    let day = match range {
        SummaryRange::All => None,
        SummaryRange::Today => Some(format_local_day_key(now_ms())),
        SummaryRange::Yesterday => Some(previous_local_day_key(now_ms())),
    };
    let scope = SummaryScope {
        character_id: scope.character_id().map(str::to_owned),
        universe_id: scope.universe_id().map(str::to_owned),
    };
    let (inputs, summaries) = services.core.db.with_connection(|connection| {
        let tx = connection.unchecked_transaction()?;
        let inputs = read_inputs(&tx, &scope)?;
        let summaries = read_summaries(&tx, &scope)?;
        tx.commit()?;
        Ok((inputs, summaries))
    })?;
    let sessions: Vec<_> = inputs.iter().map(|(session, _)| session.clone()).collect();
    let histories: HashMap<_, _> = inputs
        .iter()
        .map(|(session, messages)| (session.id.as_str(), messages))
        .collect();
    let mut buckets = bucket_sessions_by_day(&sessions, &|id| {
        histories
            .get(id)
            .map(|messages| (*messages).clone())
            .unwrap_or_default()
    });
    if let Some(day) = day {
        buckets.retain(|(bucket_day, _)| {
            bucket_day == &day
                && !(range == SummaryRange::Yesterday && summaries.iter().any(|row| row.day == day))
        });
    }
    Ok(PreparedRebuild {
        scope,
        inputs,
        summaries,
        buckets,
        provider,
        providers: services.core.providers.clone(),
        config: ShortTermMemoryConfig::default(),
    })
}

fn stage_day(
    bucket: Vec<SessionBucket>,
    providers: ProviderTable,
    config: ShortTermMemoryConfig,
) -> Result<(ShortTermMemoryService, Vec<StoredSession>), StoryError> {
    // Stage only this day's filtered messages, never a backup of the profile
    // (and therefore never provider credentials or unrelated conversations).
    let db = Database::open(Path::new(":memory:"))?;
    let messages = MessageRepo::new(db.clone());
    let mut sessions = Vec::with_capacity(bucket.len());
    for entry in bucket {
        for message in entry.messages {
            messages.insert_with_session(&entry.session.title, &message)?;
        }
        sessions.push(entry.session);
    }
    Ok((
        ShortTermMemoryService::with_shared_providers(db, providers, config),
        sessions,
    ))
}

fn read_inputs(connection: &Connection, scope: &SummaryScope) -> anyhow::Result<SummaryInputs> {
    let mut statement = connection.prepare(
        "select id,title,created_at,updated_at,metadata from sessions order by updated_at desc,id",
    )?;
    let rows = statement.query_map([], |row| {
        let metadata: String = row.get(4)?;
        Ok((
            StoredSession {
                id: row.get(0)?,
                title: row.get(1)?,
                created_at: row.get(2)?,
                updated_at: row.get(3)?,
                metadata: Value::Null,
            },
            metadata,
        ))
    })?;
    let mut inputs = Vec::new();
    let mut messages = connection.prepare(
        "select id,session_id,role,content,created_at,metadata from messages where session_id = ?1 order by created_at,rowid",
    )?;
    for row in rows {
        let (mut session, metadata) = row?;
        session.metadata = serde_json::from_str(&metadata)?;
        // Core treats unreadable stamps as absent for compatibility. For provider
        // disclosure, an unassigned dimension requires an actually absent key.
        let Some(stamps) = session.metadata.as_object() else {
            continue;
        };
        if stamps.contains_key("characterId") != scope.character_id.is_some()
            || stamps.contains_key("universeId") != scope.universe_id.is_some()
            || !session_matches_scope(&session, scope)
        {
            continue;
        }
        let history = messages.query_map(params![session.id], |row| {
            let metadata: String = row.get(5)?;
            Ok((
                StoredMessage {
                    id: row.get(0)?,
                    session_id: row.get(1)?,
                    role: row.get(2)?,
                    content: row.get(3)?,
                    created_at: row.get(4)?,
                    metadata: Value::Null,
                },
                metadata,
            ))
        })?;
        let mut decoded = Vec::new();
        for message in history {
            let (mut message, metadata) = message?;
            message.metadata = serde_json::from_str(&metadata)?;
            decoded.push(message);
        }
        inputs.push((session, decoded));
    }
    Ok(inputs)
}

fn read_summaries(
    connection: &Connection,
    scope: &SummaryScope,
) -> anyhow::Result<Vec<StoredSummary>> {
    let mut statement = connection.prepare(
        "select id,day,content,source_session_ids,token_estimate,created_at,character_id,universe_id
         from summaries where character_id is ?1 and universe_id is ?2 order by id",
    )?;
    let rows = statement.query_map(params![scope.character_id, scope.universe_id], |row| {
        let ids: String = row.get(3)?;
        Ok((
            StoredSummary {
                id: row.get(0)?,
                day: row.get(1)?,
                content: row.get(2)?,
                source_session_ids: Vec::new(),
                token_estimate: row.get(4)?,
                created_at: row.get(5)?,
                character_id: row.get(6)?,
                universe_id: row.get(7)?,
            },
            ids,
        ))
    })?;
    rows.map(|row| {
        let (mut summary, ids) = row?;
        summary.source_session_ids = serde_json::from_str(&ids)?;
        Ok(summary)
    })
    .collect()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrative_input_uses_exact_saved_scope_and_metrics_before_prompt_formatting() {
        for (universe, expected) in [
            (r#""universeId":"uni-9","#, Some("uni-9")),
            ("", None),
            (r#""universeId":"","#, None),
            (r#""universeId":42,"#, None),
        ] {
            let raw = format!(
                r#"{{"characterId":"c1",{universe}"transcript":["Open"],"choices":["Go"]}}"#
            );
            let mut state = decode_story("c1", Some(&raw)).unwrap();
            let input = state
                .prepare_narrative(StoryAction::Choice("Go".into()))
                .unwrap();
            assert_eq!(input.character_id.as_deref(), Some("c1"));
            assert_eq!(input.universe_id.as_deref(), expected);
            assert_eq!(input.context, "Open\nGo");
            assert_eq!((input.mood, input.intimacy), (None, None));
        }

        for (raw, universe, mood, intimacy) in [
            (r#"{"mood":30,"intimacy":1.5}"#, None, 30.0, Some(1.5)),
            (r#"{"universeId":"u1","mood":0.5}"#, Some("u1"), 0.5, None),
        ] {
            let mut state = decode_story("c1", Some(raw)).unwrap();
            let input = state
                .prepare_narrative(StoryAction::Begin("ctx".into()))
                .unwrap();
            assert_eq!(input.character_id.as_deref(), Some("c1"));
            assert_eq!(input.universe_id.as_deref(), universe);
            assert_eq!((input.mood, input.intimacy), (Some(mood), intimacy));
            assert_eq!(input.context, "ctx");
        }

        let mut state = decode_story("char-1", Some(r#"{"mood":30,"intimacy":42.5,"transcript":["Opening line"],"subtitle":"Opening line","choices":["Approach"]}"#)).unwrap();
        let input = state
            .prepare_narrative(StoryAction::Choice("Approach".into()))
            .unwrap();
        assert_eq!(input.character_id.as_deref(), Some("char-1"));
        assert_eq!((input.mood, input.intimacy), (Some(30.0), Some(42.5)));
        assert_eq!(input.context, "Opening line\nApproach");

        let mut state = decode_story("char-hana", Some(r#"{"universeId":"univ-tokyo","mood":0.65,"intimacy":0.4,"transcript":["Evening breeze crosses the rooftop."],"subtitle":"Hana looks toward the skyline.","choices":["Offer her a warm drink"]}"#)).unwrap();
        let input = state
            .prepare_narrative(StoryAction::Choice("Offer her a warm drink".into()))
            .unwrap();
        assert_eq!(input.character_id.as_deref(), Some("char-hana"));
        assert_eq!(input.universe_id.as_deref(), Some("univ-tokyo"));
        assert_eq!((input.mood, input.intimacy), (Some(0.65), Some(0.4)));
        assert_eq!(input.context, "Evening breeze crosses the rooftop.\nHana looks toward the skyline.\nOffer her a warm drink");

        let mut state = decode_story("c1", None).unwrap();
        let input = state
            .prepare_narrative(StoryAction::Begin("short".into()))
            .unwrap();
        assert_eq!(input.context, "short");
        let turns: Vec<_> = (0..50)
            .map(|i| format!("turn-{i}-{}", "y".repeat(200)))
            .collect();
        let bounded = bounded_context(&turns);
        assert_eq!(bounded.len(), 8192);
        assert!(bounded.ends_with(&turns[49]));
        assert!(!bounded.contains("turn-0-"));
    }
}
