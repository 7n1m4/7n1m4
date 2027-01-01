// SPDX-License-Identifier: MIT

//! Profile-scoped turn admission, cancellation and authoritative live snapshots.

mod pacing;

pub use pacing::FillerOffer;

use crate::{AppEvent, Operation, RuntimeError, RuntimeHandle, Services};
use anima_core::cards::{parse_card_json, CharacterCard};
use anima_core::chat::{TurnBuffer, TurnObserver};
use anima_core::memory::short_term::session_scope;
use anima_core::settings::{CardsSettings, SettingsSection, UserProfileSettings};
use anima_llm::ProviderConfig;
use anima_store::{CardRepo, SessionRepo, SummaryScope};
use anima_types::{ChatSendReply, ChatSendRequest, PersonaPrompt};
use futures_util::FutureExt;
use rusqlite::OptionalExtension;
use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use tokio::sync::{broadcast, Notify, Semaphore};

const MAX_CONCURRENT_TURNS: usize = 4;

/// The single terminal outcome of an accepted assistant identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnOutcome {
    /// Generation finished normally; nonempty text is durable in history.
    Complete,
    /// The matching turn was cancelled; a nonempty produced prefix is durable.
    Cancelled,
    /// Generation failed; no upstream diagnostics or credentials are exposed.
    Failed,
    /// The submitted user row was saved, but no provider is selected.
    MissingProvider,
}

/// Authoritative live state of the latest accepted turn in one session.
///
/// Raw text retains ACT markers for persistence. For an assistant preview,
/// pass the result of [`crate::display::strip_markers`] to [`crate::display::message_preview`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnSnapshot {
    /// Session that owns this generation.
    pub session_id: String,
    /// Character at admission. Unscoped sessions inherit the then-active card;
    /// an empty ID means there was no character, not a wildcard for a later one.
    pub character_id: String,
    /// Stable assistant identifier returned by acceptance.
    pub message_id: String,
    /// Complete ordered text produced so far, not surviving broadcast deltas.
    pub text: String,
    /// Monotonic revision within this assistant identifier.
    pub revision: u64,
    /// Absent while queued or generating, then sealed exactly once.
    pub outcome: Option<TurnOutcome>,
}

/// User-safe failure to admit or inspect a turn.
#[derive(Debug, thiserror::Error)]
pub enum TurnError {
    /// The request violates the common decoded input contract.
    #[error("{0}")]
    Invalid(&'static str),
    /// This session still owns a queued or running generation.
    #[error("a turn is already active in this session")]
    Busy,
    /// The view's conversation, character or retry target changed before admission.
    #[error("conversation changed; review it before sending again")]
    Stale,
    /// A request boolean, saved peer or card cannot authorize external tools.
    #[error("model tool use requires explicit local permission")]
    PermissionRequired,
    /// The runtime or its local storage is unavailable.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

/// Single-use local permission for model tool use on one turn.
///
/// Only a reviewed `server::tool` name reaches the core allowlist. The value is
/// not cloneable, serializable or storable, so no saved boolean, peer, card or
/// earlier turn can reuse or outlive it.
pub struct ToolGrant(Vec<String>);

impl ToolGrant {
    /// Build a grant from explicitly reviewed `server::tool` names.
    ///
    /// Call this only from an explicit local user action; a saved boolean,
    /// peer, card field or model output must never reach it. Malformed names
    /// are dropped, and a grant naming nothing grants nothing.
    pub fn reviewed(names: impl IntoIterator<Item = String>) -> Self {
        Self(
            names
                .into_iter()
                .filter(
                    |name| match name.split_once(anima_mcp::TOOL_NAME_SEPARATOR) {
                        Some((server, tool)) => !server.is_empty() && !tool.is_empty(),
                        None => false,
                    },
                )
                .collect(),
        )
    }
}

impl Accepted {
    fn tool_names(&self) -> Option<&[String]> {
        (!self.tools.is_empty()).then_some(self.tools.as_slice())
    }
}

/// One composer's submission, shared with its Stop action until the receipt
/// arrives. Use a fresh admission for every send, including retries.
#[derive(Clone, Default)]
pub struct TurnAdmission(Arc<Mutex<AdmissionState>>);

#[derive(Default)]
enum AdmissionState {
    #[default]
    Pending,
    Reviewed(Box<FillerOffer>),
    Cancelled,
    Claimed(Weak<Turn>),
}

impl TurnAdmission {
    fn state(&self) -> MutexGuard<'_, AdmissionState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether Stop won before persistence. Callers may skip preparatory
    /// work, such as choosing the first session, after this becomes true.
    pub fn cancelled(&self) -> bool {
        matches!(*self.state(), AdmissionState::Cancelled)
    }

    /// True only if Stop prevented the user row and provider dispatch. Once
    /// persistence has begun, signal that exact turn without waiting for the
    /// receipt or SQLite; the receipt and terminal state remain authoritative.
    pub fn cancel(&self) -> bool {
        let mut state = self.state();
        match &*state {
            AdmissionState::Pending | AdmissionState::Reviewed(_) => {
                *state = AdmissionState::Cancelled;
                true
            }
            AdmissionState::Cancelled => false,
            AdmissionState::Claimed(turn) => {
                if let Some(turn) = turn.upgrade() {
                    turn.signal_cancel();
                }
                false
            }
        }
    }

    fn claim(
        &self,
        turn: &Arc<Turn>,
        services: &Services,
        revision: Option<pacing::Revision>,
    ) -> Result<(), TurnError> {
        let mut state = self.state();
        if !matches!(
            *state,
            AdmissionState::Pending | AdmissionState::Reviewed(_)
        ) {
            return Err(TurnError::Stale);
        }
        let claimed = AdmissionState::Claimed(Arc::downgrade(turn));
        if let AdmissionState::Reviewed(offer) = std::mem::replace(&mut *state, claimed) {
            offer.bind(turn, services, revision);
        }
        Ok(())
    }
}

#[derive(Default)]
struct TurnTable {
    closing: bool,
    sessions: HashMap<String, Arc<Turn>>,
}

// Frame-side revision reads must never queue behind a terminal SQLite seal.
#[derive(Default)]
struct HistoryRevisions {
    sessions: HashMap<String, u64>,
    epoch: u64,
    scrub_epoch: u64,
}

/// Profile-owned turn table and inference capacity, independent of view lifetime.
pub struct Turns {
    table: Mutex<TurnTable>,
    history: Mutex<HistoryRevisions>,
    capacity: Semaphore,
}

impl Default for Turns {
    fn default() -> Self {
        Self {
            table: Mutex::new(TurnTable::default()),
            history: Mutex::new(HistoryRevisions::default()),
            capacity: Semaphore::new(MAX_CONCURRENT_TURNS),
        }
    }
}

impl Turns {
    fn table(&self) -> MutexGuard<'_, TurnTable> {
        self.table
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    // The serialized writer owns admission through publication. Readers must
    // still see the last accepted answer (and retry) if the next insert fails.
    fn prepare(
        &self,
        session_id: String,
        message_id: String,
        character_id: String,
    ) -> Result<Arc<Turn>, TurnError> {
        let table = self.table();
        if table.closing {
            return Err(RuntimeError::Closed.into());
        }
        if table
            .sessions
            .get(&session_id)
            .is_some_and(|turn| turn.outcome.get().is_none())
        {
            return Err(TurnError::Busy);
        }
        Ok(Arc::new(Turn {
            session_id,
            character_id,
            message_id,
            outcome: OnceLock::new(),
            buffer: Arc::new(TurnBuffer::default()),
            cancel: Arc::new(AtomicBool::new(false)),
            wake: Notify::new(),
            pacing: OnceLock::new(),
            state: Mutex::new(TurnState::default()),
        }))
    }

    fn publish(&self, turn: &Arc<Turn>) {
        let mut table = self.table();
        // Shutdown may have fenced admission while SQLite was committing.
        // The counted operation still owns the row and must seal it cancelled.
        if table.closing {
            turn.signal_cancel();
        }
        if let Some(previous) = table.sessions.insert(turn.session_id.clone(), turn.clone()) {
            previous.cancel_filler();
        }
    }

    fn get(&self, session_id: &str) -> Option<Arc<Turn>> {
        self.table().sessions.get(session_id).cloned()
    }

    /// Cancel a session only while it still owns accepted work.
    pub(crate) fn cancel_session(&self, id: &str) -> bool {
        self.get(id).is_some_and(|turn| turn.request_cancel())
    }

    pub(crate) fn has_active(&self, id: &str) -> bool {
        self.get(id)
            .is_some_and(|turn| turn.outcome.get().is_none())
    }

    pub(crate) fn has_any_active(&self) -> bool {
        self.table()
            .sessions
            .values()
            .any(|turn| turn.outcome.get().is_none())
    }

    fn history(&self) -> MutexGuard<'_, HistoryRevisions> {
        self.history
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn history_epoch(&self) -> u64 {
        self.history().epoch
    }

    pub(crate) fn history_revision(&self, id: &str) -> u64 {
        let history = self.history();
        history
            .sessions
            .get(id)
            .copied()
            .unwrap_or(history.scrub_epoch)
    }

    /// Under the write gate, only after a successful deletion or replacement.
    pub(crate) fn invalidate_history(&self, id: &str) {
        // An imported row may have an empty ID, but the composer uses "" for
        // New. Its revision must match a fresh UUID until a profile-wide scrub.
        if id.is_empty() {
            return;
        }
        self.table().sessions.remove(id);
        let mut history = self.history();
        history.epoch = history.epoch.wrapping_add(1);
        let epoch = history.epoch;
        history.sessions.insert(id.to_owned(), epoch);
    }

    /// A profile-wide scrub can change any row, including a prior retry's source.
    pub(crate) fn invalidate_scrubbed_history(&self) {
        self.table().sessions.clear();
        let mut history = self.history();
        history.sessions.clear();
        history.epoch = history.epoch.wrapping_add(1);
        history.scrub_epoch = history.epoch;
    }

    /// Reopen turn admission after the owner reports a recoverable close error.
    pub(crate) fn reopen_admission(&self) {
        self.table().closing = false;
    }

    /// Fence admission and cancel all pre-registered queued/running turns.
    pub(crate) fn cancel_all(&self) {
        let mut table = self.table();
        table.closing = true;
        // Revoke even already-playing terminal phrases before any one turn's
        // SQLite seal can hold up shutdown of the others.
        for turn in table.sessions.values() {
            turn.cancel_filler();
        }
        // Do not hold the identity table while waiting for a SQLite seal.
        let active: Vec<_> = table
            .sessions
            .values()
            .filter(|turn| turn.outcome.get().is_none())
            .cloned()
            .collect();
        drop(table);
        for turn in active {
            turn.request_cancel();
        }
    }
}

#[derive(Default)]
struct TurnState {
    terminal_revision: u64,
    cues: crate::events::CueParser,
    cue_ordinal: u64,
    retry: Option<Retry>,
}

struct Turn {
    session_id: String,
    message_id: String,
    character_id: String,
    // Set once under `state`, after persistence. Table readers never need
    // that potentially long-held lock to check ownership or admission.
    outcome: OnceLock<TurnOutcome>,
    buffer: Arc<TurnBuffer>,
    cancel: Arc<AtomicBool>,
    wake: Notify,
    pacing: OnceLock<Box<pacing::Pacing>>,
    state: Mutex<TurnState>,
}

impl Turn {
    fn state(&self) -> MutexGuard<'_, TurnState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn request_cancel(&self) -> bool {
        // Playback revocation need not wait for terminal SQLite persistence.
        self.cancel_filler();
        let _state = self.state();
        if self.outcome.get().is_some() {
            return false;
        }
        self.signal_cancel();
        true
    }

    fn signal_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.cancel_filler();
        self.wake.notify_one();
    }

    fn snapshot(&self) -> TurnSnapshot {
        let state = self.state();
        let (text, revision) = self.buffer.snapshot();
        let outcome = self.outcome.get().copied();
        TurnSnapshot {
            session_id: self.session_id.clone(),
            character_id: self.character_id.clone(),
            message_id: self.message_id.clone(),
            text,
            revision: if outcome.is_some() {
                state.terminal_revision
            } else {
                revision
            },
            outcome,
        }
    }

    fn invalidate(&self, events: &broadcast::Sender<AppEvent>, revision: u64) {
        let _ = events.send(AppEvent::Turn {
            session_id: self.session_id.clone(),
            message_id: self.message_id.clone(),
            revision,
        });
    }

    fn produced(&self, events: &broadcast::Sender<AppEvent>, delta: &str, revision: u64) {
        let mut state = self.state();
        if self.outcome.get().is_some() {
            return;
        }
        if let Some(pacing) = self.pacing.get() {
            pacing.produced(delta);
        }
        // The core appended to the shared buffer before this synchronous hook.
        // Parse each producer delta once, never by replaying a view snapshot.
        let cues = state.cues.feed(delta, false);
        self.invalidate(events, revision);
        for cue in cues {
            state.cue_ordinal += 1;
            let _ = events.send(AppEvent::Cue {
                session_id: self.session_id.clone(),
                message_id: self.message_id.clone(),
                ordinal: state.cue_ordinal,
                cue,
            });
        }
    }

    fn finish(
        &self,
        services: &Services,
        outcome: TurnOutcome,
        accepted: Accepted,
    ) -> Option<TurnOutcome> {
        let mut state = self.state();
        if self.outcome.get().is_some() {
            return None;
        }
        state.cues.feed("", true);
        state.terminal_revision = self.buffer.revision() + 1;
        // Stop and terminal sealing share this lock: a stop that returned true
        // cannot subsequently be overwritten by a normal completion. Durable
        // status is committed before terminal events make an answer executable.
        let outcome = if self.cancel.load(Ordering::SeqCst) {
            TurnOutcome::Cancelled
        } else {
            outcome
        };
        let outcome = *self.outcome.get_or_init(|| {
            if persist_outcome(services, self, outcome).is_ok() {
                outcome
            } else {
                TurnOutcome::Failed
            }
        });
        if outcome != TurnOutcome::Complete {
            self.cancel_filler();
        }
        if matches!(outcome, TurnOutcome::Failed | TurnOutcome::MissingProvider) {
            if let Some(user_id) = accepted.user_id {
                state.retry = Some(Retry {
                    user_id,
                    request: accepted.request,
                });
            }
        }
        self.invalidate(&services.events, state.terminal_revision);
        Some(outcome)
    }
}

/// Only an explicitly sealed complete answer may drive executable UI content.
/// A crash between core insertion and sealing leaves `pending`, never complete.
fn persist_outcome(
    services: &Services,
    turn: &Turn,
    outcome: TurnOutcome,
) -> Result<(), RuntimeError> {
    let outcome = match outcome {
        TurnOutcome::Complete => "complete",
        TurnOutcome::Cancelled => "cancelled",
        TurnOutcome::Failed => "failed",
        TurnOutcome::MissingProvider => return Ok(()),
    };
    // A failed insert must not seal a different pending row with the same id.
    let failed_prefix = (outcome == "failed").then(|| turn.buffer.snapshot().0);
    services.core.db.with_connection(|connection| {
        let row = connection.query_row(
            "select metadata from messages where id = ?1 and session_id = ?2 and role = 'assistant'
             and (?3 is null or content = ?3)",
            anima_store::params![turn.message_id, turn.session_id, failed_prefix],
            |row| row.get::<_, String>(0),
        ).optional()?;
        // Core stores only nonempty answers; a stop before text has no row.
        let Some(metadata) = row else {
            anyhow::ensure!(outcome != "complete", "assistant answer missing");
            return Ok(());
        };
        let mut metadata: serde_json::Value = serde_json::from_str(&metadata)?;
        let status = metadata.get_mut("turnOutcome").ok_or_else(|| anyhow::anyhow!("assistant status missing"))?;
        anyhow::ensure!(status.as_str() == Some("pending"), "assistant is not awaiting completion");
        *status = outcome.into();
        let updated = connection.execute(
            "update messages set metadata = ?1 where id = ?2 and session_id = ?3 and role = 'assistant'",
            anima_store::params![serde_json::to_string(&metadata)?, turn.message_id, turn.session_id],
        )?;
        anyhow::ensure!(updated == 1, "assistant status was not recorded");
        Ok(())
    }).map_err(Into::into)
}

/// Retained only while the failed question is the latest turn in its session.
struct Retry {
    user_id: String,
    request: ChatSendRequest,
}

struct Selection {
    character: String,
    revision: u64,
    retry_of: Option<String>,
    admission: TurnAdmission,
}

struct Accepted {
    request: ChatSendRequest,
    turn: Arc<Turn>,
    user_id: Option<String>,
    provider: Option<(String, ProviderConfig, String)>,
    persona: String,
    chat: anima_core::ChatService,
    // The turn's reviewed allowlist; empty means no tool grant was given.
    tools: Vec<String>,
}

fn optional_text(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_owned())
}

fn card_persona(card: &CharacterCard) -> Option<PersonaPrompt> {
    let data = &card.data;
    let airi = card.airi_extension();
    if airi
        .and_then(|airi| airi.rwkv.as_ref())
        .and_then(|rwkv| rwkv.zero_prompt_verified)
        == Some(true)
    {
        return None;
    }
    let greetings: Vec<String> = match data.extra.get("greetings") {
        Some(value) => value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str())
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .collect(),
        None => std::iter::once(&data.first_mes)
            .chain(&data.alternate_greetings)
            .filter(|text| !text.is_empty())
            .cloned()
            .collect(),
    };
    let acting = airi.and_then(|airi| airi.acting.as_ref());
    let directives: Vec<String> = acting
        .into_iter()
        .flat_map(|acting| {
            [
                Some(acting.model_expression_prompt.as_str()),
                Some(acting.speech_expression_prompt.as_str()),
                Some(acting.speech_mannerism_prompt.as_str()),
                acting.sticker_directives_prompt.as_deref(),
            ]
        })
        .flatten()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
        .collect();
    let allowed = airi
        .and_then(|airi| airi.generation.as_ref())
        .and_then(|generation| generation.known.as_ref())
        .and_then(|known| known.allowed_tools.as_ref());
    let allows = |tool: &str| allowed.is_none_or(|tools| tools.iter().any(|name| name == tool));
    let instruction = |tool: &str, text: Option<&str>| {
        allows(tool).then(|| text.and_then(optional_text)).flatten()
    };
    let (_, system_prompt) =
        crate::cards::resolve_system_prompt(data.extra.get("systemPrompt"), &data.system_prompt);
    Some(PersonaPrompt {
        system_prompt: optional_text(system_prompt),
        nickname: data.nickname.as_deref().and_then(optional_text),
        description: optional_text(&data.description),
        personality: optional_text(&data.personality),
        scenario: optional_text(&data.scenario),
        greetings: (!greetings.is_empty()).then_some(greetings),
        acting_directives: (!directives.is_empty()).then_some(directives),
        artistry_instruction: instruction(
            "image_journal",
            airi.and_then(|airi| airi.artistry.as_ref())
                .and_then(|artistry| artistry.widget_instruction.as_deref()),
        ),
        text_journal_instruction: instruction(
            "text_journal",
            airi.and_then(|airi| airi.text_journal.as_ref())
                .and_then(|journal| journal.widget_instruction.as_deref()),
        ),
        sandbox_instruction: allowed
            .filter(|tools| tools.iter().any(|name| name == "bash"))
            .and_then(|_| airi.and_then(|airi| airi.sandbox.as_ref()))
            .and_then(|sandbox| sandbox.widget_instruction.as_deref())
            .and_then(optional_text),
        dating_sim_premise: None,
        dating_sim_appearances: None,
        dating_sim_scene: None,
    })
}

/// Resolve under the writer gate. No session ID means New, not a missing row.
/// Only unchecked Send may create a supplied ID. A stale review returns `None`.
pub(crate) fn resolve_target(
    services: &Services,
    session_id: Option<&str>,
    expected: Option<(&str, u64)>,
) -> Result<Option<(String, SummaryScope)>, RuntimeError> {
    let session = match session_id {
        Some(id) => SessionRepo::new(services.core.db.clone()).get(id)?,
        None => None,
    };
    if expected.is_some_and(|(_, revision)| {
        (session_id.is_some() && session.is_none())
            || services
                .turns
                .history_revision(session_id.unwrap_or_default())
                != revision
    }) {
        return Ok(None);
    }
    let scope = session.as_ref().map(session_scope).unwrap_or_default();
    let card_id = match &scope.character_id {
        Some(id) => id.clone(),
        None => {
            services
                .core
                .settings()
                .load_section::<CardsSettings>()?
                .active_card_id
        }
    };
    if expected.is_some_and(|(character, _)| card_id != character) {
        return Ok(None);
    }
    Ok(Some((card_id, scope)))
}

fn accept(
    services: &Services,
    mut request: ChatSendRequest,
    selection: Option<Selection>,
    tools: Vec<String>,
) -> Result<Accepted, TurnError> {
    let session_id = (!request.session_id.is_empty()).then_some(request.session_id.as_str());
    if selection
        .as_ref()
        .is_some_and(|s| session_id.is_none() || s.admission.cancelled())
    {
        return Err(TurnError::Stale);
    }
    let expected = selection
        .as_ref()
        .map(|s| (s.character.as_str(), s.revision));
    let (card_id, scope) =
        resolve_target(services, session_id, expected)?.ok_or(TurnError::Stale)?;
    let provider = crate::providers::selection(&services.core).map_err(RuntimeError::from)?;
    let settings = services.core.settings();
    let mut retry_user = None;
    if let Some(id) = selection.as_ref().and_then(|s| s.retry_of.as_deref()) {
        let previous = services
            .turns
            .get(&request.session_id)
            .filter(|turn| turn.message_id == id && turn.character_id == card_id)
            .ok_or(TurnError::Stale)?;
        let (original, user_id) = {
            let state = previous.state();
            let retry = state.retry.as_ref().ok_or(TurnError::Stale)?;
            (retry.request.clone(), retry.user_id.clone())
        };
        let matches = services.core.db.with_connection(|connection| {
            Ok(connection.query_row(
                "select exists(select 1 from messages where id = ?1 and session_id = ?2 and role = 'user' and content = ?3)",
                anima_store::params![user_id, request.session_id, original.content],
                |row| row.get::<_, bool>(0),
            )?)
        }).map_err(RuntimeError::from)?;
        if !matches {
            return Err(TurnError::Stale);
        }
        // The original decoded attachments are shared. This is not a new
        // question or a trigger-only turn: rerun vision on the same row.
        request = original;
        retry_user = Some(user_id);
    }
    let mut reviewed_revision = None;
    let card = if card_id.is_empty() {
        None
    } else {
        let stored = CardRepo::new(services.core.db.clone())
            .get(&card_id)
            .map_err(RuntimeError::from)?
            .ok_or(RuntimeError::Store)?;
        // Retry restored the original request above, including its trigger flag.
        if !request.trigger_only
            && selection.as_ref().is_some_and(|s| {
                s.retry_of.is_none() && matches!(*s.admission.state(), AdmissionState::Reviewed(_))
            })
        {
            reviewed_revision = Some(pacing::revision(&stored));
        }
        Some(parse_card_json(stored.document.as_bytes()).map_err(RuntimeError::from)?)
    };
    let persona = request
        .persona
        .as_ref()
        .map(PersonaPrompt::join)
        .or_else(|| {
            card.as_ref()
                .and_then(card_persona)
                .map(|persona| persona.join())
        })
        .unwrap_or_default();
    let profile = settings
        .load_opt::<UserProfileSettings>(UserProfileSettings::KEY)
        .map_err(RuntimeError::from)?;
    let persona = anima_core::prompt::PromptBuilder::new(persona)
        .user_profile(profile.as_ref())
        .build();
    let context = card.map(|card| {
        let mut extension = card.airi_extension().cloned().unwrap_or_default();
        // A saved or imported preset may tune generation, but cannot redirect
        // the user's chosen account, endpoint or model. Leave storage intact.
        if let Some(preset) = extension.generation.as_mut() {
            preset.provider = None;
            preset.model = None;
        }
        (card_id.clone(), extension)
    });
    // Capture the policy at acceptance, but do not start the clock in the
    // queue. Malformed shortcuts disable keyboard actions, not explicit Send;
    // use the normal deadline without modifying the damaged row.
    let preferences = match crate::settings::effective_chat(&settings) {
        Ok(preferences) => preferences,
        Err(crate::settings::SettingsError::Invalid) => Default::default(),
        Err(_) => return Err(RuntimeError::Store.into()),
    };
    let chat =
        services
            .core
            .chat
            .with_turn_context(context, scope, preferences.stream_idle_timeout_ms);
    if request.session_id.is_empty() {
        request.session_id = uuid::Uuid::new_v4().to_string();
    }
    // Storage and provider forwarding use a single normalized descriptor.
    for attachment in &mut request.attachments {
        attachment.mime_type.make_ascii_lowercase();
    }
    let turn = services.turns.prepare(
        request.session_id.clone(),
        uuid::Uuid::new_v4().to_string(),
        card_id,
    )?;
    if let Some(selection) = selection {
        selection
            .admission
            .claim(&turn, services, reviewed_revision)?;
    }
    let persisted = if retry_user.is_some() {
        Ok(retry_user)
    } else if request.trigger_only {
        let sessions = SessionRepo::new(services.core.db.clone());
        sessions.get(&request.session_id).and_then(|existing| {
            if existing.is_none() {
                sessions.create(&request.session_id, &request.session_id)?;
            }
            Ok(None)
        })
    } else {
        services
            .core
            .append_user_turn_with_attachments(
                &request.session_id,
                &request.content,
                &request.attachments,
            )
            .map(|message| Some(message.id))
    };
    let user_id = persisted.map_err(|_| RuntimeError::Store)?;
    services.turns.publish(&turn);
    services
        .core
        .chat
        .register_cancel(&turn.session_id, &turn.cancel);
    turn.invalidate(&services.events, 0);
    services.publish(AppEvent::SessionsChanged);
    Ok(Accepted {
        request,
        turn,
        user_id,
        provider,
        persona,
        chat,
        tools,
    })
}

async fn generate(services: &Services, accepted: &Accepted) -> TurnOutcome {
    let turn = &accepted.turn;
    if turn.cancel.load(Ordering::SeqCst) {
        return TurnOutcome::Cancelled;
    }
    let Some((provider_id, config, model)) = &accepted.provider else {
        return TurnOutcome::MissingProvider;
    };
    let slot = tokio::select! {
        biased;
        _ = turn.wake.notified() => return TurnOutcome::Cancelled,
        slot = services.turns.capacity.acquire() => slot,
    };
    let Ok(_slot) = slot else {
        return TurnOutcome::Failed;
    };
    if turn.cancel.load(Ordering::SeqCst) {
        return TurnOutcome::Cancelled;
    }
    let pacing = turn.pacing.get().map(|p| (p, tokio::time::Instant::now()));
    let observed = turn.clone();
    let events = services.events.clone();
    let observer: TurnObserver = Arc::new(move |delta, revision| {
        observed.produced(&events, delta, revision);
    });
    let request = &accepted.request;
    let server_search = accepted.chat.server_web_search_enabled(provider_id, model);
    let generation = accepted.chat.send_accepted_message_with_attachments(
        &turn.session_id,
        provider_id,
        config.clone(),
        model,
        &request.content,
        &accepted.persona,
        &turn.message_id,
        accepted.user_id.as_deref(),
        turn.cancel.clone(),
        request.gen_ui,
        accepted.tool_names(),
        &request.attachments,
        request.trigger_only,
        request.scene_hint.as_deref(),
        server_search,
        turn.buffer.clone(),
        observer,
    );
    // Capacity wait is not provider latency. Poll generation first at a tie,
    // and never detach an alarm that could outlive this generation.
    let result = if let Some((pacing, started)) = pacing {
        pacing.during(started, generation).await
    } else {
        generation.await
    };
    match result {
        Ok(outcome) if outcome.stopped => TurnOutcome::Cancelled,
        _ if turn.cancel.load(Ordering::SeqCst) => TurnOutcome::Cancelled,
        Ok(_) => TurnOutcome::Complete,
        Err(_) => TurnOutcome::Failed,
    }
}

async fn run(permit: Operation, accepted: Accepted) {
    // A third-party provider panic must not strand an accepted identifier or
    // retain its session lock. Diagnostics are deliberately not published.
    let outcome = AssertUnwindSafe(generate(&permit, &accepted))
        .catch_unwind()
        .await
        .unwrap_or(TurnOutcome::Failed);
    // Do not leave preparation live while terminal persistence waits for SQLite.
    if let Some(pacing) = accepted.turn.pacing.get() {
        pacing.finish(outcome);
    }
    permit
        .core
        .chat
        .unregister_cancel(&accepted.turn.session_id, &accepted.turn.cancel);
    // Final metadata writes do not block Tokio or depend on the public write
    // gate (which may be draining during shutdown). The counted permit remains
    // owned until persistence and terminal publication are both complete.
    let _ = tokio::task::spawn_blocking(move || {
        let turn = accepted.turn.clone();
        if let Some(outcome) = turn.finish(&permit, outcome, accepted) {
            permit.publish(AppEvent::TurnFinished {
                session_id: turn.session_id.clone(),
                message_id: turn.message_id.clone(),
                outcome,
            });
        }
        permit.publish(AppEvent::SessionsChanged);
    })
    .await;
}

impl RuntimeHandle {
    /// Persist and accept one turn, returning its effective session and stable
    /// assistant identifier before inference. One session cannot double-submit.
    ///
    /// With no explicit persona, the session's saved character supplies it;
    /// only unscoped sessions inherit the stage's active card. Character,
    /// profile and grounding context are captured before any capacity await.
    /// A model-tool boolean is not local authority: without an explicit
    /// reviewed [`ToolGrant`] the request is rejected before persistence.
    pub async fn send(&self, request: ChatSendRequest) -> Result<ChatSendReply, TurnError> {
        self.submit(request, None, None).await
    }

    /// Admit only against the conversation and speaker seen by the composer.
    /// For a retry pass an empty trigger and the failed assistant's id. The
    /// original question supplies its own decoded attachments and user row.
    /// Cancelling `admission` before persistence returns [`TurnError::Stale`].
    pub async fn send_for_character(
        &self,
        request: ChatSendRequest,
        character: &str,
        revision: u64,
        retry_of: Option<&str>,
        admission: &TurnAdmission,
    ) -> Result<ChatSendReply, TurnError> {
        self.send_for_character_with_tools(request, character, revision, retry_of, admission, None)
            .await
    }

    /// Like [`Self::send_for_character`], with the turn's explicit reviewed
    /// [`ToolGrant`]. Only this entry admits model tool use.
    pub async fn send_for_character_with_tools(
        &self,
        request: ChatSendRequest,
        character: &str,
        revision: u64,
        retry_of: Option<&str>,
        admission: &TurnAdmission,
        tools: Option<ToolGrant>,
    ) -> Result<ChatSendReply, TurnError> {
        if retry_of.is_some()
            && (!request.trigger_only
                || !request.content.is_empty()
                || !request.attachments.is_empty())
        {
            return Err(TurnError::Invalid(
                "a retry cannot replace the original question",
            ));
        }
        let selection = Selection {
            character: character.to_owned(),
            revision,
            retry_of: retry_of.map(str::to_owned),
            admission: admission.clone(),
        };
        self.submit(request, Some(selection), tools).await
    }

    /// Cached generation of the stored conversation, independent of streaming
    /// revisions. Only replacing, deleting or scrubbing history invalidates it.
    pub fn history_revision(&self, session_id: &str) -> Result<u64, RuntimeError> {
        Ok(self.acquire()?.turns.history_revision(session_id))
    }

    async fn submit(
        &self,
        request: ChatSendRequest,
        selection: Option<Selection>,
        tools: Option<ToolGrant>,
    ) -> Result<ChatSendReply, TurnError> {
        request.validate().map_err(TurnError::Invalid)?;
        // A saved boolean, peer or card field is not local authority. Only an
        // explicit reviewed grant admits a tool-using turn, and only the names
        // it lists reach the core allowlist.
        let allowlist = match (request.tools_enabled, tools) {
            (false, None) => Vec::new(),
            (false, Some(_)) => {
                return Err(TurnError::Invalid(
                    "a tool grant requires opting this turn into tools",
                ));
            }
            (true, None) => return Err(TurnError::PermissionRequired),
            (true, Some(grant)) if grant.0.is_empty() => {
                return Err(TurnError::PermissionRequired);
            }
            (true, Some(grant)) => grant.0,
        };
        let permit = self.acquire()?;
        let executor = tokio::runtime::Handle::try_current().map_err(|_| RuntimeError::Worker)?;
        self.write(move |services| {
            let accepted = accept(services, request, selection, allowlist)?;
            let reply = ChatSendReply {
                session_id: accepted.turn.session_id.clone(),
                message_id: accepted.turn.message_id.clone(),
                accepted: true,
            };
            // Once storage commits, accepted work outlives a dropped caller
            // future just as it outlives the window that initiated the send.
            // Only the user row belongs in the prompt at admission. Core
            // persists a nonempty assistant reply as pending before sealing.
            executor.spawn(run(permit, accepted));
            Ok(reply)
        })
        .await
    }

    /// Cancel only the currently accepted matching assistant identifier.
    ///
    /// This bypasses serialized storage writes and never targets a newer turn
    /// merely because it belongs to the same session.
    pub async fn stop(&self, session_id: &str, message_id: &str) -> Result<bool, TurnError> {
        let permit = self.acquire()?;
        Ok(permit
            .turns
            .get(session_id)
            .is_some_and(|turn| turn.message_id == message_id && turn.request_cancel()))
    }

    /// Snapshot just the accepted assistant ID at a visibility, Stop or session
    /// boundary. Queued notifications for this turn are no longer live effects.
    pub fn current_turn_id(&self, session_id: &str) -> Option<String> {
        let permit = self.acquire().ok()?;
        let table = permit.turns.table();
        table
            .sessions
            .get(session_id)
            .map(|turn| turn.message_id.clone())
    }

    /// Check the latest assistant and its immutable admission character without
    /// reading text, SQLite or the terminal seal. A closed profile never matches.
    /// Callers must also check their current session and character selection.
    pub fn is_current_turn(&self, session_id: &str, message_id: &str, character: &str) -> bool {
        self.acquire().is_ok_and(|permit| {
            let table = permit.turns.table();
            table
                .sessions
                .get(session_id)
                .is_some_and(|turn| turn.message_id == message_id && turn.character_id == character)
        })
    }

    /// Read the latest accepted turn directly from its authoritative buffer.
    /// Completed turns remain available until the next send in that session;
    /// older messages are available through durable history, not a second log.
    pub async fn turn(&self, session_id: &str) -> Result<Option<TurnSnapshot>, TurnError> {
        let permit = self.acquire()?;
        Ok(permit.turns.get(session_id).map(|turn| turn.snapshot()))
    }

    /// Subscribe before reading initial state, closing the snapshot/event race.
    pub async fn subscribe_turn(&self, session_id: &str) -> Result<TurnSubscription, TurnError> {
        let events = self.subscribe();
        let snapshot = self.turn(session_id).await?;
        Ok(TurnSubscription {
            handle: self.clone(),
            session_id: session_id.into(),
            events,
            snapshot,
        })
    }
}

/// A revision-aware turn invalidation subscription, not a transcript replica.
///
/// Subscriber lag and core resync notifications refresh the complete current
/// snapshot. Duplicate or stale invalidations never append text or replay cues.
pub struct TurnSubscription {
    handle: RuntimeHandle,
    session_id: String,
    events: broadcast::Receiver<AppEvent>,
    snapshot: Option<TurnSnapshot>,
}

impl TurnSubscription {
    /// Most recently read authoritative state, including completion before the
    /// first paint. An unknown session has no accepted turn yet.
    pub fn snapshot(&self) -> Option<&TurnSnapshot> {
        self.snapshot.as_ref()
    }

    async fn refresh(&mut self) -> Result<bool, TurnError> {
        let next = self.handle.turn(&self.session_id).await?;
        let Some(next) = next else {
            self.snapshot = None;
            return Ok(false);
        };
        if self.snapshot.as_ref().is_some_and(|current| {
            current.message_id == next.message_id && current.revision >= next.revision
        }) {
            return Ok(false);
        }
        self.snapshot = Some(next);
        Ok(true)
    }

    /// Refresh after resume; return a snapshot only when its identity or
    /// revision advanced. This never re-emits a terminal or an acting cue.
    pub async fn resync(&mut self) -> Result<Option<&TurnSnapshot>, TurnError> {
        if self.refresh().await? {
            Ok(self.snapshot.as_ref())
        } else {
            Ok(None)
        }
    }

    /// Wait for newer state, repairing lag by snapshot rather than text replay.
    pub async fn changed(&mut self) -> Result<&TurnSnapshot, TurnError> {
        loop {
            let relevant = match self.events.recv().await {
                Ok(AppEvent::Turn {
                    session_id,
                    message_id,
                    revision,
                }) => {
                    session_id == self.session_id
                        && !self.snapshot.as_ref().is_some_and(|current| {
                            current.message_id == message_id && current.revision >= revision
                        })
                }
                Ok(AppEvent::CoreResyncRequired) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    true
                }
                Ok(_) => false,
                Err(broadcast::error::RecvError::Closed) => return Err(RuntimeError::Closed.into()),
            };
            if relevant && self.refresh().await? {
                return self
                    .snapshot
                    .as_ref()
                    .ok_or_else(|| RuntimeError::Worker.into());
            }
        }
    }
}
