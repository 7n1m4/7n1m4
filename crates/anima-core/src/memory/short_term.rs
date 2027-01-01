// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Short-term memory: daily summary blocks.
//!
//! Ported from the deleted Electron store
//! `packages/stage-ui/src/stores/memory-short-term.ts` (web-death C3,
//! `f40c2d277`).
//! Semantics kept:
//!
//! - One summary block per local-calendar day, keyed by a `YYYY-MM-DD`
//!   string.
//! - A per-day token budget ([`ShortTermMemoryConfig::token_budget_per_day`],
//!   default 1000, mirroring the card extension `tokenBudgetPerDay` default).
//! - A `max_days` retention cap (default 365), enforced by
//!   [`SummaryRepo::prune_over_days`](anima_store::SummaryRepo::prune_over_days).
//! - Transcript cap of [`MAX_SOURCE_CHARS_PER_DAY`] (24_000 chars).
//! - `window_size` days (default 3, mirroring `windowSize`) considered for
//!   prompt injection via
//!   [`ShortTermMemoryService::build_context_from_day_rows`].
//!
//! Not ported (Electron-only, single-user desktop): character cards as
//! summarizer context (the Rust core has no card store yet),
//! universe/user scoping, broadcast-channel sync, `ensureYesterdayBlock`
//! scheduling, and IndexedDB normalization layers.
//!
//! Summaries are generated through the same provider table the chat pipeline
//! uses (registered `ChatProvider` clients, falling back to the static
//! `anima_llm` registry); there is intentionally no separate HTTP path.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anima_llm::{ChatMessage, ChatProvider, ChatRequest, ProviderConfig, ProviderRegistry, Role};
use anima_store::{
    Database, MessageRepo, SessionRepo, StoredMessage, StoredSession, StoredSummary, SummaryRepo,
    SummaryScope,
};
use anyhow::{bail, Context, Result};

use crate::chat::collect_completion;
use crate::{new_id, now_ms};

/// Maximum characters of transcript fed to the summarizer (mirrors the
/// Electron `MAX_SOURCE_CHARS_PER_DAY`).
pub const MAX_SOURCE_CHARS_PER_DAY: usize = 24_000;

/// Short-term memory tuning.
///
/// Defaults mirror the Electron card extension defaults: `windowSize = 3`,
/// `tokenBudgetPerDay = 1000`, and the plan's 365-day retention cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortTermMemoryConfig {
    /// Days of summaries considered "current" for prompt injection.
    pub window_size: u32,
    /// Target token budget per daily summary (and per day injected into the
    /// prompt context).
    pub token_budget_per_day: u64,
    /// Maximum number of distinct days retained.
    pub max_days: u32,
}

impl Default for ShortTermMemoryConfig {
    fn default() -> Self {
        Self {
            window_size: 3,
            token_budget_per_day: 1000,
            max_days: 365,
        }
    }
}

/// Rough word-based token estimate: whitespace-split words × 1.33, rounded up.
///
/// This is deliberately distinct from `crate::compaction::estimate_tokens`
/// (the CJK/char-aware counter): that one prices CJK code points at one
/// token each and charges blank text one token, while this word heuristic
/// charges empty text zero. Non-empty text estimates at least 1 token.
pub fn estimate_tokens_by_words(text: &str) -> u64 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let words = trimmed.split_whitespace().count() as f64;
    ((words * 1.33).ceil() as u64).max(1)
}

/// Truncate a raw model completion to the token budget: keep whole words
/// up to `floor(budget / 1.33)` and append an ellipsis when truncated.
fn sanitize_summary(raw: &str, token_budget: u64) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if estimate_tokens_by_words(trimmed) <= token_budget {
        return trimmed.to_string();
    }
    let word_budget = ((token_budget as f64) / 1.33).floor().max(1.0) as usize;
    let kept: Vec<&str> = trimmed.split_whitespace().take(word_budget).collect();
    let mut out = kept.join(" ");
    out.push('…');
    out
}

/// Validate a `YYYY-MM-DD` day key (shape check only; ranges unchecked).
fn validate_day(day: &str) -> Result<()> {
    let bytes = day.as_bytes();
    let ok = bytes.len() == 10
        && bytes.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        });
    if !ok {
        bail!("day must be a YYYY-MM-DD key, got {day:?}");
    }
    Ok(())
}

/// Build the summarizer prompt (mirrors the Electron `buildSummarizerMessages`,
/// minus character-card context, which the Rust core has no store for yet).
fn build_summarizer_messages(day: &str, transcript: &str, target_tokens: u64) -> Vec<ChatMessage> {
    let system = [
        "You summarize one local-calendar day of chat history into a compact short-term memory block for future session continuity.",
        "Write concise markdown only.",
        "Use the same main language(s) as the chat history for the summary.",
        "Focus on salient events, emotional tone shifts, promises or plans, preferences, facts worth remembering, and unresolved threads.",
        "Do not roleplay. Do not embellish. Do not invent facts. Do not quote large chunks of dialogue.",
        &format!("Aim for roughly {target_tokens} tokens or less unless the day is unusually dense."),
    ]
    .join("\n");
    let user = [
        format!("Date: {day}"),
        format!("Transcript:\n{transcript}"),
        "Produce a single dense markdown summary block that future sessions can load as hidden continuity context.".to_string(),
    ]
    .join("\n\n");
    vec![
        ChatMessage {
            role: Role::System,
            content: system,
            tool_call_id: None,
            tool_calls: Vec::new(),
            images: Vec::new(),
        },
        ChatMessage {
            role: Role::User,
            content: user,
            tool_call_id: None,
            tool_calls: Vec::new(),
            images: Vec::new(),
        },
    ]
}

/// Local-calendar day key (`YYYY-MM-DD`), matching the TypeScript
/// `formatLocalDayKey` semantics (local time, not UTC).
pub type DayKey = String;

/// One session's contribution to a single local-calendar day bucket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBucket {
    /// The session whose messages fall on this day.
    pub session: StoredSession,
    /// The messages of that session falling on this day (user/assistant only,
    /// non-empty), in source order.
    pub messages: Vec<StoredMessage>,
}

/// Format a millisecond timestamp as a local-calendar `YYYY-MM-DD` day key,
/// matching the TypeScript `formatLocalDayKey`.
pub fn format_local_day_key(timestamp_ms: i64) -> DayKey {
    let (year, month, day) = local_date_parts(timestamp_ms);
    day_key(year, month, day)
}

/// The calendar date immediately before the timestamp's local date, even
/// when a daylight-saving transition makes the day shorter or longer.
pub fn previous_local_day_key(timestamp_ms: i64) -> DayKey {
    let (year, month, day) = local_date_parts(timestamp_ms);
    if day > 1 {
        return day_key(year, month, day - 1);
    }
    // Keep the full year range of localtime_r, including years outside
    // time::Date's narrower range. Month supplies Gregorian leap-year rules.
    let year = year - i32::from(month == time::Month::January);
    let month = month.previous();
    day_key(year, month, month.length(year))
}

fn day_key(year: i32, month: time::Month, day: u8) -> DayKey {
    format!("{year:04}-{:02}-{day:02}", u8::from(month))
}

fn local_date_parts(timestamp_ms: i64) -> (i32, time::Month, u8) {
    // SAFETY: `localtime_r` is reentrant and writes into our stack buffer;
    // `tzset` refreshes the process timezone cache so a runtime change of
    // `TZ` (as done by tests) is honoured.
    unsafe {
        tzset();
    }
    let secs = timestamp_ms.div_euclid(1000);
    #[repr(C)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: i64,
        tm_zone: *const i8,
    }
    let mut tm = Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    extern "C" {
        fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
    }
    let res = unsafe { localtime_r(&secs, &mut tm) };
    if res.is_null() {
        return time::OffsetDateTime::from_unix_timestamp(secs)
            .unwrap_or(time::OffsetDateTime::UNIX_EPOCH)
            .to_calendar_date();
    }
    (
        tm.tm_year + 1900,
        time::Month::try_from((tm.tm_mon + 1) as u8).expect("localtime_r month in 1..=12"),
        tm.tm_mday as u8,
    )
}

/// Alias matching the TypeScript helper name casing in snake_case.
pub fn local_day_key(timestamp_ms: i64) -> DayKey {
    format_local_day_key(timestamp_ms)
}

#[cfg(test)]
pub(crate) mod tz {
    /// Serializes every test that mutates the process-global `TZ` environment
    /// variable or reads local-calendar day keys. [`format_local_day_key`]
    /// calls `tzset()`, which re-reads `TZ`; a concurrent mutator elsewhere in
    /// the `--lib` test binary can otherwise flip the process timezone between
    /// a test's day-key computation and its assertions, breaking runs near
    /// local midnight.
    static TZ_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Holds [`TZ_LOCK`] for the whole test and restores `TZ` to its prior
    /// value on drop, even on panic. Tests that only call
    /// [`format_local_day_key`](super::format_local_day_key) must also hold
    /// this lock: their day keys depend on the process timezone, which a
    /// concurrent [`TzGuard`] would otherwise change mid-test.
    pub(crate) struct TzGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        prev_tz: Option<String>,
        /// Whether `new()` actually rewrote `TZ`. Only a mutated guard
        /// restores `TZ` on drop; [`TzGuard::hold`](Self::hold) never does.
        mutated: bool,
    }

    impl TzGuard {
        /// Locks [`TZ_LOCK`], then sets `TZ` to `tz` when given (`None`
        /// removes it), leaving the previous value to be restored on drop.
        pub(crate) fn new(tz: Option<&str>) -> Self {
            let _lock = TZ_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let prev_tz = std::env::var("TZ").ok();
            match tz {
                Some(value) => std::env::set_var("TZ", value),
                None => std::env::remove_var("TZ"),
            }
            Self {
                _lock,
                prev_tz,
                mutated: true,
            }
        }

        /// Locks [`TZ_LOCK`] and records the current `TZ` WITHOUT touching
        /// it, for tests that only read local-calendar day keys. Unlike
        /// [`TzGuard::new`](Self::new), drop restores nothing: day keys are
        /// computed under whatever `TZ` the environment provides (e.g.
        /// `TZ=UTC-9 cargo test`), while the lock still serializes this
        /// test against concurrent [`TzGuard::new`] mutators.
        pub(crate) fn hold() -> Self {
            let _lock = TZ_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let prev_tz = std::env::var("TZ").ok();
            Self {
                _lock,
                prev_tz,
                mutated: false,
            }
        }
    }

    impl Drop for TzGuard {
        fn drop(&mut self) {
            if !self.mutated {
                return;
            }
            match self.prev_tz.as_deref() {
                Some(value) => std::env::set_var("TZ", value),
                None => std::env::remove_var("TZ"),
            }
            // `_lock` is released with the guard itself; `tzset()` inside
            // later day-key reads picks the restored `TZ` up again.
        }
    }
}

/// Bucket sessions' messages by local-calendar day.
pub fn bucket_sessions_by_day(
    sessions: &[StoredSession],
    messages: &dyn Fn(&str) -> Vec<StoredMessage>,
) -> Vec<(DayKey, Vec<SessionBucket>)> {
    let mut day_map: HashMap<DayKey, Vec<SessionBucket>> = HashMap::new();
    for session in sessions {
        let history = messages(&session.id);
        for message in history {
            if message.role != "user" && message.role != "assistant" {
                continue;
            }
            if message.content.trim().is_empty() {
                continue;
            }
            let day = format_local_day_key(message.created_at);
            let buckets = day_map.entry(day).or_default();
            if let Some(bucket) = buckets.iter_mut().find(|b| b.session.id == session.id) {
                bucket.messages.push(message.clone());
            } else {
                buckets.push(SessionBucket {
                    session: session.clone(),
                    messages: vec![message.clone()],
                });
            }
        }
    }
    let mut result: Vec<(DayKey, Vec<SessionBucket>)> = day_map.into_iter().collect();
    result.sort_by(|a, b| a.0.cmp(&b.0));
    result
}

/// The `characterId`/`universeId` scope stamped on a session's metadata by
/// `sessions.create` (import preserves them, fork copies verbatim).
/// Absent/empty/non-string keys read as `None` (unscoped session).
pub fn session_scope(session: &StoredSession) -> SummaryScope {
    let pick = |key: &str| {
        session
            .metadata
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    SummaryScope {
        character_id: pick("characterId"),
        universe_id: pick("universeId"),
    }
}

/// True when `session`'s own metadata scope agrees with `scope`: for each
/// dimension the session carries, it must equal the filter's value. An
/// unscoped session (no stamps) matches only the all-`None` scope — its
/// legacy counterpart, since scoped rebuilds must not sweep unscoped
/// sessions into a character's summary.
pub fn session_matches_scope(session: &StoredSession, scope: &SummaryScope) -> bool {
    let own = session_scope(session);
    let dim_ok = |own: &Option<String>, want: &Option<String>| match (own, want) {
        (Some(o), Some(w)) => o == w,
        (None, None) => true,
        _ => false,
    };
    dim_ok(&own.character_id, &scope.character_id) && dim_ok(&own.universe_id, &scope.universe_id)
}

/// True when `row` may be injected into a prompt for a session in `scope`.
///
/// Stricter than [`SummaryScope::matches`] (the store filter, where a
/// `None` scope dimension imposes no filter): here a missing scope
/// dimension admits only global (NULL) rows for that dimension — so an
/// unknown/unscoped session (`SummaryScope::all()`) sees only fully-global
/// summaries. For every dimension, a scoped row must equal the scope or
/// be NULL.
pub fn prompt_summary_matches(scope: &SummaryScope, row: &StoredSummary) -> bool {
    let dim_ok = |want: &Option<String>, got: &Option<String>| match got {
        None => true,
        Some(got) => want.as_deref() == Some(got.as_str()),
    };
    dim_ok(&scope.character_id, &row.character_id) && dim_ok(&scope.universe_id, &row.universe_id)
}

extern "C" {
    fn tzset();
}

/// Short-term memory service: daily summary generation, persistence, and
/// prompt-context assembly.
///
/// Cheap to clone; clones share the database, the provider table, and the
/// summary repository.
#[derive(Clone)]
pub struct ShortTermMemoryService {
    sessions: SessionRepo,
    summaries: SummaryRepo,
    messages: MessageRepo,
    /// LLM clients by provider id (shared with the chat pipeline when built
    /// with [`ShortTermMemoryService::with_shared_providers`]); checked
    /// before the static registry.
    pub providers: Arc<Mutex<HashMap<String, Arc<dyn ChatProvider>>>>,
    registry: ProviderRegistry,
    config: ShortTermMemoryConfig,
}
/// Counts returned by [`ShortTermMemoryService::rebuild_today`], mirroring the
/// daemon `stmm.rebuild` reply shape (today-only subset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RebuildResult {
    /// Number of day blocks created.
    pub created: u32,
    /// Number of existing day blocks replaced.
    pub updated: u32,
    /// Number of day buckets skipped (no content or provider failure).
    pub skipped: u32,
    /// Number of stale blocks pruned.
    pub pruned: u32,
}

impl ShortTermMemoryService {
    /// Create a service with its own (empty) provider table; providers are
    /// then resolved through the static `anima_llm` registry.
    pub fn new(db: Database) -> Self {
        Self::with_shared_providers(db, Arc::new(Mutex::new(HashMap::new())), Default::default())
    }

    /// Create a service sharing an existing provider table and using an
    /// explicit configuration.
    pub fn with_shared_providers(
        db: Database,
        providers: Arc<Mutex<HashMap<String, Arc<dyn ChatProvider>>>>,
        config: ShortTermMemoryConfig,
    ) -> Self {
        Self {
            sessions: SessionRepo::new(db.clone()),
            summaries: SummaryRepo::new(db.clone()),
            messages: MessageRepo::new(db),
            providers,
            registry: ProviderRegistry::new(),
            config,
        }
    }

    /// Register an LLM client under a provider id (replacing any previous
    /// one), mirroring [`crate::chat::ChatService::register_client`].
    pub fn register_client(&self, provider_id: impl Into<String>, client: Arc<dyn ChatProvider>) {
        self.providers
            .lock()
            .expect("providers mutex poisoned")
            .insert(provider_id.into(), client);
    }

    /// The configuration this service was built with.
    pub fn config(&self) -> ShortTermMemoryConfig {
        self.config
    }

    /// Summarize one local-calendar day and persist the resulting block.
    ///
    /// `sessions` are the sessions attributed to `day` by the caller (the
    /// Electron side buckets sessions by day via
    /// `collectCharacterDayBuckets`; bucketing lives outside this service).
    /// Messages are filtered to `user`/`assistant` with non-empty trimmed
    /// content; the transcript is capped at [`MAX_SOURCE_CHARS_PER_DAY`].
    ///
    /// The summary is generated through `provider_id` (registered client
    /// first, registry fallback) and truncated to
    /// [`ShortTermMemoryConfig::token_budget_per_day`]. An empty provider
    /// response, a day with no summarizable content, or an unknown provider
    /// are errors.
    /// The persisted block carries `scope.character_id`/`scope.universe_id`
    /// verbatim (`None` stays NULL = legacy/global).
    pub async fn summarize_day_scoped(
        &self,
        day: &str,
        sessions: &[StoredSession],
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
        scope: &SummaryScope,
    ) -> Result<StoredSummary> {
        validate_day(day)?;

        let mut lines = Vec::new();
        let mut session_ids = Vec::new();
        for session in sessions {
            let history = self.messages.list(&session.id)?;
            let mut count_for_session = 0usize;
            for message in &history {
                if message.role != "user" && message.role != "assistant" {
                    continue;
                }
                let text = message.content.trim();
                if text.is_empty() {
                    continue;
                }

                let label = if message.role == "user" {
                    "User"
                } else {
                    "Assistant"
                };
                lines.push(format!("{label}: {text}"));
                count_for_session += 1;
            }
            if count_for_session > 0 {
                session_ids.push(session.id.clone());
            }
        }

        let transcript_full = lines.join("\n");
        let transcript: String = transcript_full
            .chars()
            .take(MAX_SOURCE_CHARS_PER_DAY)
            .collect();
        if transcript.trim().is_empty() {
            bail!("no summarizable user/assistant content for day {day}");
        }

        let budget = self.config.token_budget_per_day;
        let request = ChatRequest {
            model: model.to_string(),
            messages: build_summarizer_messages(day, &transcript, budget),
            system: None,
            temperature: None,
            top_p: None,
            max_tokens: None,
            tools: Vec::new(),
        };
        let client =
            // No settings store handle here; the native llama-cpp-local
            // provider resolves through env (AIRI_QT_LLAMA_MODEL) plus the
            // default settings blob.
            crate::chat::resolve_provider(&self.providers, &self.registry, provider_id, config, None)
                .await
                .with_context(|| format!("summarizer provider unavailable: {provider_id}"))?;
        let raw = collect_completion(&*client, request).await?;
        let summary = sanitize_summary(&raw, budget);
        if summary.is_empty() {
            bail!("provider returned an empty summary for day {day}");
        }

        let estimate = estimate_tokens_by_words(&summary);
        let record = StoredSummary {
            id: new_id(),
            day: day.to_string(),
            content: summary,
            source_session_ids: session_ids,
            token_estimate: i64::try_from(estimate).unwrap_or(i64::MAX),
            created_at: now_ms(),
            character_id: scope.character_id.clone(),
            universe_id: scope.universe_id.clone(),
        };
        self.summaries.insert(&record)?;
        Ok(record)
    }

    /// Format already-loaded summary rows as prompt context, applying the
    /// same chronological order and combined budget. Callers load each
    /// day's rows once, filter with [`prompt_summary_matches`] (PROMPT
    /// semantics: per dimension NULL or equal to scope; an absent scope
    /// dimension admits only NULL rows), and pass them here.
    /// `rows_by_day[i]` holds the (already scope-filtered) summaries for
    /// `days[i]`; lengths are zipped, so a shorter rows slice simply yields
    /// fewer blocks. Lets prompt assembly load each day's rows once and
    /// reuse them for both continuity and recent-topics instead of
    /// querying twice.
    pub fn build_context_from_day_rows(
        &self,
        days: &[String],
        rows_by_day: &[Vec<StoredSummary>],
    ) -> String {
        let mut order: Vec<usize> = (0..days.len().min(rows_by_day.len())).collect();
        order.sort_by(|&a, &b| days[a].cmp(&days[b]));
        order.dedup_by(|a, b| days[*a] == days[*b]);
        if order.is_empty() {
            return String::new();
        }

        let mut budget = (order.len() as u64) * self.config.token_budget_per_day;
        let mut blocks: Vec<String> = Vec::new();
        for &i in &order {
            for summary in &rows_by_day[i] {
                let block = format!("Date: {}\n{}", summary.day, summary.content);
                let cost = estimate_tokens_by_words(&block);
                if cost > budget {
                    continue;
                }
                budget = budget.saturating_sub(cost);
                blocks.push(block);
            }
        }
        if blocks.is_empty() {
            return String::new();
        }

        let mut parts = vec![
            "[PAST CONTINUITY / DAILY SUMMARIES]".to_string(),
            "The following daily continuity blocks were distilled from recent chat history from previous days. Use them as background continuity context:".to_string(),
        ];
        parts.extend(blocks);
        parts.join("\n\n")
    }

    /// Rebuild only today's daily summary block.
    ///
    /// Lists all sessions, buckets them by local day, and summarizes only the
    /// bucket whose day matches today. Returns counts in the same shape as the
    /// daemon `stmm.rebuild` reply (`created`/`updated`/`skipped`/`pruned`).
    pub async fn rebuild_today(
        &self,
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
    ) -> Result<RebuildResult> {
        self.rebuild_today_scoped(provider_id, config, model, &SummaryScope::all())
            .await
    }

    /// [`Self::rebuild_today`] restricted to one scope (R-047): only
    /// sessions whose metadata scope matches `scope` are summarized, and
    /// the written row carries that scope.
    pub async fn rebuild_today_scoped(
        &self,
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
        scope: &SummaryScope,
    ) -> Result<RebuildResult> {
        let sessions = self.sessions.list().unwrap_or_default();
        let sessions: Vec<StoredSession> = sessions
            .into_iter()
            .filter(|s| session_matches_scope(s, scope))
            .collect();
        let messages_repo = &self.messages;
        let buckets = crate::memory::bucket_sessions_by_day(&sessions, &|id| {
            messages_repo.list(id).unwrap_or_default()
        });

        let today = format_local_day_key(now_ms());

        let mut created: u32 = 0;
        let mut updated: u32 = 0;
        let mut skipped: u32 = 0;

        if provider_id.trim().is_empty() {
            skipped = buckets.iter().filter(|(day, _)| day == &today).count() as u32;
        } else {
            for (day, bucket) in &buckets {
                if day != &today {
                    continue;
                }
                let had_existing = self
                    .summaries
                    .list_by_day(day)
                    .map(|v| v.iter().any(|row| scope.matches(row)))
                    .unwrap_or(false);
                let day_sessions: Vec<StoredSession> =
                    bucket.iter().map(|b| b.session.clone()).collect();
                let result = self
                    .summarize_day_scoped(
                        day,
                        &day_sessions,
                        provider_id,
                        config.clone(),
                        model,
                        scope,
                    )
                    .await;
                match result {
                    Ok(_) => {
                        if had_existing {
                            updated += 1;
                        } else {
                            created += 1;
                        }
                    }
                    Err(_) => skipped += 1,
                }
            }
        }

        let pruned = self.prune().unwrap_or(0) as u32;
        Ok(RebuildResult {
            created,
            updated,
            skipped,
            pruned,
        })
    }

    /// Ensure yesterday's daily summary block exists, generating it when a
    /// bucket and provider are available. Returns `true` when a block was
    /// created.
    pub async fn ensure_yesterday(
        &self,
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
    ) -> bool {
        self.ensure_yesterday_scoped(provider_id, config, model, &SummaryScope::all())
            .await
    }

    /// [`Self::ensure_yesterday`] restricted to one scope (R-047).
    pub async fn ensure_yesterday_scoped(
        &self,
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
        scope: &SummaryScope,
    ) -> bool {
        let yesterday = previous_local_day_key(now_ms());
        let existing = self
            .summaries
            .list_by_day(&yesterday)
            .map(|v| v.iter().any(|row| scope.matches(row)))
            .unwrap_or(false);
        if existing {
            return false;
        }
        if provider_id.trim().is_empty() {
            return false;
        }
        let sessions = self.sessions.list().unwrap_or_default();
        let sessions: Vec<StoredSession> = sessions
            .into_iter()
            .filter(|s| session_matches_scope(s, scope))
            .collect();
        let messages_repo = &self.messages;
        let buckets = crate::memory::bucket_sessions_by_day(&sessions, &|id| {
            messages_repo.list(id).unwrap_or_default()
        });
        let bucket = buckets.iter().find(|(day, _)| day == &yesterday);
        let Some((_, bucket)) = bucket else {
            return false;
        };
        let day_sessions: Vec<StoredSession> = bucket.iter().map(|b| b.session.clone()).collect();
        self.summarize_day_scoped(&yesterday, &day_sessions, provider_id, config, model, scope)
            .await
            .is_ok()
    }

    /// Prune summaries older than [`ShortTermMemoryConfig::max_days`]
    /// distinct days; returns the number of deleted rows.
    pub fn prune(&self) -> Result<usize> {
        self.summaries.prune_over_days(self.config.max_days)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_llm::{ChatChunk, ChatStream, ModelInfo};
    use anima_store::{MessageRepo, SessionRepo};
    use async_trait::async_trait;
    use tempfile::tempdir;
    use tz::TzGuard;

    /// Scripted mock provider (same shape as the chat.rs test mock).
    struct MockChatClient {
        deltas: Vec<String>,
    }

    impl MockChatClient {
        fn scripted(deltas: &[&str]) -> Self {
            Self {
                deltas: deltas.iter().map(|d| d.to_string()).collect(),
            }
        }
    }

    #[async_trait]
    impl ChatProvider for MockChatClient {
        fn id(&self) -> &str {
            "mock"
        }

        async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
            Ok(vec![ModelInfo {
                id: "mock-model".to_string(),
                owned_by: None,
            }])
        }

        async fn stream(&self, _req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
            let mut events: Vec<Result<ChatChunk, anima_llm::LlmError>> = self
                .deltas
                .iter()
                .map(|d| Ok(ChatChunk::text(d.clone())))
                .collect();
            events.push(Ok(ChatChunk::finish("stop")));
            Ok(Box::pin(futures_util::stream::iter(events)))
        }
    }

    fn test_db() -> (tempfile::TempDir, Database) {
        let dir = tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("stm.sqlite")).expect("open db");
        (dir, db)
    }

    /// Live prompt-continuity surface (chat.rs): load each day's rows,
    /// filter with prompt semantics, format via build_context_from_day_rows.
    fn scoped_context(
        svc: &ShortTermMemoryService,
        db: &Database,
        days: &[String],
        scope: &SummaryScope,
    ) -> String {
        let repo = SummaryRepo::new(db.clone());
        let rows_by_day: Vec<Vec<StoredSummary>> = days
            .iter()
            .map(|day| {
                repo.list_by_day(day)
                    .unwrap()
                    .into_iter()
                    .filter(|row| prompt_summary_matches(scope, row))
                    .collect()
            })
            .collect();
        svc.build_context_from_day_rows(days, &rows_by_day)
    }

    fn seed_session(
        db: &Database,
        id: &str,
        title: &str,
        messages: &[(&str, &str)],
    ) -> StoredSession {
        let sessions = SessionRepo::new(db.clone());
        let session = sessions.create(id, title).expect("create session");
        let repo = MessageRepo::new(db.clone());
        for (i, (role, content)) in messages.iter().enumerate() {
            repo.insert(&anima_store::StoredMessage {
                id: format!("{id}-m{i}"),
                session_id: id.to_string(),
                role: role.to_string(),
                content: content.to_string(),
                created_at: (i as i64 + 1) * 1_000,
                metadata: serde_json::json!({}),
            })
            .expect("insert message");
        }
        session
    }

    #[test]
    fn estimate_tokens_by_words_counts_words() {
        assert_eq!(estimate_tokens_by_words(""), 0);
        assert_eq!(estimate_tokens_by_words("   "), 0);
        assert_eq!(estimate_tokens_by_words("hello"), 2); // 1 * 1.33 -> 2
        assert_eq!(estimate_tokens_by_words("one two three four"), 6); // 4 * 1.33 -> 6
    }

    #[test]
    fn sanitize_summary_truncates_to_budget() {
        let raw = "word ".repeat(500);
        let out = sanitize_summary(&raw, 10);
        assert!(estimate_tokens_by_words(&out) <= 10);
        assert!(out.ends_with('…'));
        assert_eq!(sanitize_summary("short text", 100), "short text");
        assert_eq!(sanitize_summary("   ", 100), "");
    }

    #[test]
    fn sanitize_summary_exact_budget_boundary_is_not_truncated() {
        // `estimate_tokens_by_words` for 4 words is 6; at the exact per-day budget
        // the summary is kept verbatim (no ellipsis), just below it truncates.
        assert_eq!(
            sanitize_summary("one two three four", 6),
            "one two three four"
        );
        assert_eq!(sanitize_summary("one two three four", 5), "one two three…");
    }

    #[test]
    fn validate_day_shape() {
        assert!(validate_day("2026-11-10").is_ok());
        assert!(validate_day("2026-1-1").is_err());
        assert!(validate_day("not-a-day").is_err());
        assert!(validate_day("20261110").is_err());
    }

    // R-047: a scoped summary persists its character/universe; an unscoped
    // session matches only the all-None scope.
    #[tokio::test]
    async fn summarize_day_scoped_stamps_scope_and_session_matching() {
        let (_dir, db) = test_db();
        let mut session = seed_session(
            &db,
            "s1",
            "Scoped",
            &[("user", "scoped conversation about orchards")],
        );
        session.metadata = serde_json::json!({ "characterId": "hero", "universeId": "u1" });
        SessionRepo::new(db.clone())
            .update(&session.id, None, Some(&session.metadata))
            .unwrap();

        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        assert!(session_matches_scope(&session, &hero_u1));
        assert!(!session_matches_scope(&session, &SummaryScope::all()));

        let svc = ShortTermMemoryService::new(db.clone());
        svc.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&["- orchard notes"])),
        );
        let summary = svc
            .summarize_day_scoped(
                "2026-11-10",
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &hero_u1,
            )
            .await
            .unwrap();
        assert_eq!(summary.character_id.as_deref(), Some("hero"));
        assert_eq!(summary.universe_id.as_deref(), Some("u1"));

        let stored: Vec<_> = SummaryRepo::new(db)
            .list_by_day("2026-11-10")
            .unwrap()
            .into_iter()
            .filter(|row| hero_u1.matches(row))
            .collect();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].id, summary.id);
    }

    #[tokio::test]
    async fn overlapping_rebuild_preserves_other_universe() {
        let (_dir, db) = test_db();
        let session = seed_session(
            &db,
            "s1",
            "Overlap",
            &[("user", "overlapping rebuild conversation")],
        );
        let repo = SummaryRepo::new(db.clone());
        let universe_a = SummaryScope {
            character_id: None,
            universe_id: Some("u-a".to_string()),
        };
        let universe_b = SummaryScope {
            character_id: None,
            universe_id: Some("u-b".to_string()),
        };
        for day in ["2026-11-01", "2026-11-02", "2026-11-03"] {
            repo.insert(&StoredSummary {
                id: format!("b-{day}"),
                day: day.to_string(),
                content: format!("b-content-{day}"),
                source_session_ids: vec![],
                token_estimate: 1,
                created_at: 1,
                character_id: None,
                universe_id: Some("u-b".to_string()),
            })
            .unwrap();
        }
        let b_before: Vec<Vec<StoredSummary>> = ["2026-11-01", "2026-11-02", "2026-11-03"]
            .iter()
            .map(|day| {
                repo.list_by_day(day)
                    .unwrap()
                    .into_iter()
                    .filter(|row| universe_b.matches(row))
                    .collect()
            })
            .collect();

        let svc = ShortTermMemoryService::new(db.clone());
        svc.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&["rebuild-a-v1"])),
        );
        for day in ["2026-11-01", "2026-11-02"] {
            svc.summarize_day_scoped(
                day,
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &universe_a,
            )
            .await
            .unwrap();
        }

        svc.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&["rebuild-a-v2"])),
        );
        for day in ["2026-11-02", "2026-11-03"] {
            svc.summarize_day_scoped(
                day,
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &universe_a,
            )
            .await
            .unwrap();
        }

        let a_day1: Vec<_> = repo
            .list_by_day("2026-11-01")
            .unwrap()
            .into_iter()
            .filter(|row| universe_a.matches(row))
            .collect();
        assert_eq!(a_day1.len(), 1);
        assert!(a_day1[0].content.contains("rebuild-a-v1"));
        let a_day2: Vec<_> = repo
            .list_by_day("2026-11-02")
            .unwrap()
            .into_iter()
            .filter(|row| universe_a.matches(row))
            .collect();
        assert_eq!(a_day2.len(), 2);
        assert!(a_day2
            .iter()
            .any(|row| row.content.contains("rebuild-a-v1")));
        assert!(a_day2
            .iter()
            .any(|row| row.content.contains("rebuild-a-v2")));
        let a_day3: Vec<_> = repo
            .list_by_day("2026-11-03")
            .unwrap()
            .into_iter()
            .filter(|row| universe_a.matches(row))
            .collect();
        assert_eq!(a_day3.len(), 1);
        assert!(a_day3[0].content.contains("rebuild-a-v2"));

        let b_after: Vec<Vec<StoredSummary>> = ["2026-11-01", "2026-11-02", "2026-11-03"]
            .iter()
            .map(|day| {
                repo.list_by_day(day)
                    .unwrap()
                    .into_iter()
                    .filter(|row| universe_b.matches(row))
                    .collect()
            })
            .collect();
        assert_eq!(b_before, b_after);
    }

    #[tokio::test]
    async fn summarize_day_generates_persists_and_feeds_context() {
        let (_dir, db) = test_db();
        let session = seed_session(
            &db,
            "s1",
            "Weekend plans",
            &[
                ("user", "I want to rebuild the deck this weekend"),
                ("assistant", "Sounds good — I'll reserve Saturday morning."),
            ],
        );

        let svc = ShortTermMemoryService::new(db.clone());
        svc.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&[
                "- User plans a deck rebuild this weekend\n",
                "- Assistant reserved Saturday morning\n",
            ])),
        );

        let summary = svc
            .summarize_day_scoped(
                "2026-11-10",
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .unwrap();

        assert_eq!(summary.day, "2026-11-10");
        assert!(summary.content.contains("deck rebuild"));
        assert_eq!(summary.source_session_ids, vec!["s1".to_string()]);
        assert!(summary.token_estimate > 0);

        // Persisted and retrievable.
        let stored = SummaryRepo::new(db.clone())
            .list_by_day("2026-11-10")
            .unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].id, summary.id);

        // A second day summarizes through the same service.
        svc.summarize_day_scoped(
            "2026-11-09",
            std::slice::from_ref(&session),
            "mock",
            ProviderConfig::default(),
            "mock-model",
            &SummaryScope::all(),
        )
        .await
        .unwrap();

        let ctx = scoped_context(
            &svc,
            &db,
            &["2026-11-10".to_string(), "2026-11-09".to_string()],
            &SummaryScope::all(),
        );
        assert!(ctx.contains("[PAST CONTINUITY / DAILY SUMMARIES]"));
        assert!(ctx.contains("Date: 2026-11-09"));
        assert!(ctx.contains("Date: 2026-11-10"));
        assert!(ctx.contains("deck rebuild"));
        // Chronological order, regardless of argument order.
        assert!(ctx.find("Date: 2026-11-09").unwrap() < ctx.find("Date: 2026-11-10").unwrap());
    }

    #[tokio::test]
    async fn summarize_day_errors_without_summarizable_content() {
        let (_dir, db) = test_db();
        let session = seed_session(
            &db,
            "empty",
            "Nothing",
            &[("system", "ignored role"), ("tool", "also ignored")],
        );
        let svc = ShortTermMemoryService::new(db.clone());
        svc.register_client("mock", Arc::new(MockChatClient::scripted(&["unused"])));
        let err = svc
            .summarize_day_scoped(
                "2026-11-10",
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("no summarizable"));
    }

    #[tokio::test]
    async fn whitespace_completion_leaves_no_blank_and_preserves_sibling_then_retry() {
        let (_dir, db) = test_db();
        let session_b = seed_session(
            &db,
            "sb",
            "Bravo",
            &[("user", "bravo lighthouse conversation")],
        );
        let scope_a = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        let scope_b = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u2".to_string()),
        };
        let repo = SummaryRepo::new(db.clone());
        let sibling = StoredSummary {
            id: "sibling-a".to_string(),
            day: "2026-11-10".to_string(),
            content: "alpha-scope-summary".to_string(),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: 1,
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        repo.insert(&sibling).unwrap();

        let svc = ShortTermMemoryService::new(db.clone());

        svc.register_client("mock", Arc::new(MockChatClient::scripted(&["  \n\t  "])));
        let err = svc
            .summarize_day_scoped(
                "2026-11-10",
                std::slice::from_ref(&session_b),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &scope_b,
            )
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("provider returned an empty summary"),
            "{err:#}"
        );

        assert!(
            repo.list_by_day("2026-11-10")
                .unwrap()
                .into_iter()
                .filter(|row| scope_b.matches(row))
                .collect::<Vec<_>>()
                .is_empty(),
            "failed whitespace completion must write no blank row"
        );
        let all_day = repo.list_by_day("2026-11-10").unwrap();
        assert_eq!(all_day, [sibling]);

        svc.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&["bravo-scope-summary"])),
        );
        svc.summarize_day_scoped(
            "2026-11-10",
            std::slice::from_ref(&session_b),
            "mock",
            ProviderConfig::default(),
            "mock-model",
            &scope_b,
        )
        .await
        .unwrap();

        let days = ["2026-11-10".to_string()];
        let ctx_a = scoped_context(&svc, &db, &days, &scope_a);
        assert!(ctx_a.contains("alpha-scope-summary"), "{ctx_a}");
        assert!(!ctx_a.contains("bravo-scope-summary"), "{ctx_a}");
        let ctx_b = scoped_context(&svc, &db, &days, &scope_b);
        assert!(ctx_b.contains("bravo-scope-summary"), "{ctx_b}");
        assert!(!ctx_b.contains("alpha-scope-summary"), "{ctx_b}");
    }

    #[tokio::test]
    async fn summarize_day_rejects_bad_day_and_unknown_provider() {
        struct RecordingClient {
            inner: MockChatClient,
            calls: Mutex<usize>,
            requests: Mutex<Vec<ChatRequest>>,
        }

        #[async_trait]
        impl ChatProvider for RecordingClient {
            fn id(&self) -> &str {
                *self.calls.lock().unwrap() += 1;
                self.inner.id()
            }

            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                *self.calls.lock().unwrap() += 1;
                self.inner.models().await
            }

            async fn stream(&self, req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
                *self.calls.lock().unwrap() += 1;
                self.requests.lock().unwrap().push(req.clone());
                self.inner.stream(req).await
            }
        }

        let (_dir, db) = test_db();
        let session = seed_session(&db, "s", "t", &[("user", "hi")]);
        let repo = SummaryRepo::new(db.clone());
        let existing = StoredSummary {
            id: "existing-summary".to_string(),
            day: "2026-11-10".to_string(),
            content: "preserve this summary".to_string(),
            source_session_ids: vec![session.id.clone()],
            token_estimate: 4,
            created_at: 1,
            character_id: None,
            universe_id: None,
        };
        repo.insert(&existing).unwrap();
        let before_count = repo.count().unwrap();
        let client = Arc::new(RecordingClient {
            inner: MockChatClient::scripted(&["must not be generated"]),
            calls: Mutex::new(0),
            requests: Mutex::new(Vec::new()),
        });
        let svc = ShortTermMemoryService::new(db.clone());
        svc.register_client("mock", client.clone());
        let err = svc
            .summarize_day_scoped(
                "11-10",
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "m",
                &SummaryScope::all(),
            )
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("day must be a YYYY-MM-DD key"),
            "{err:#}"
        );
        assert_eq!(
            *client.calls.lock().unwrap(),
            0,
            "malformed day must be rejected before calling the provider"
        );
        assert!(client.requests.lock().unwrap().is_empty());
        assert_eq!(repo.count().unwrap(), before_count);
        assert_eq!(repo.list_by_day("2026-11-10").unwrap(), [existing]);
        assert!(repo.list_by_day("11-10").unwrap().is_empty());

        let session2 = seed_session(&db, "s2", "t", &[("user", "hi")]);
        let err = svc
            .summarize_day_scoped(
                "2026-11-10",
                std::slice::from_ref(&session2),
                "no-such-provider",
                ProviderConfig::default(),
                "m",
                &SummaryScope::all(),
            )
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("no-such-provider"));
    }

    #[tokio::test]
    async fn build_context_respects_combined_budget() {
        let (_dir, db) = test_db();
        let session = seed_session(
            &db,
            "s",
            "t",
            &[("user", "token talk"), ("assistant", "token token")],
        );
        let svc = ShortTermMemoryService::with_shared_providers(
            db.clone(),
            Arc::new(Mutex::new(HashMap::new())),
            ShortTermMemoryConfig {
                window_size: 3,
                token_budget_per_day: 1_000_000,
                max_days: 365,
            },
        );
        svc.register_client(
            "mock",
            Arc::new(MockChatClient::scripted(&["alpha fact", "beta fact"])),
        );
        for day in ["2026-11-09", "2026-11-10"] {
            svc.summarize_day_scoped(
                day,
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .unwrap();
        }

        // A one-token-per-day combined budget cannot fit any block.
        let tight = ShortTermMemoryService::with_shared_providers(
            db.clone(),
            Arc::new(Mutex::new(HashMap::new())),
            ShortTermMemoryConfig {
                window_size: 3,
                token_budget_per_day: 1,
                max_days: 365,
            },
        );
        let ctx = scoped_context(
            &tight,
            &db,
            &["2026-11-09".to_string(), "2026-11-10".to_string()],
            &SummaryScope::all(),
        );
        assert_eq!(ctx, "");
    }

    #[test]
    fn build_context_empty_days_is_empty() {
        let (_dir, db) = test_db();
        let svc = ShortTermMemoryService::new(db.clone());
        assert_eq!(scoped_context(&svc, &db, &[], &SummaryScope::all()), "");
    }

    // Wave63 slices 19/22: scoped prompt context must keep the active
    // character/universe plus NULL/global rows, and exclude other scopes.
    #[test]
    fn build_context_scoped_excludes_other_character_and_universe() {
        let (_dir, db) = test_db();
        let repo = SummaryRepo::new(db.clone());
        let seed =
            |id: &str, content: &str, character_id: Option<&str>, universe_id: Option<&str>| {
                repo.insert(&StoredSummary {
                    id: id.to_string(),
                    day: "2026-11-10".to_string(),
                    content: content.to_string(),
                    source_session_ids: vec![],
                    token_estimate: 1,
                    created_at: 1,
                    character_id: character_id.map(str::to_string),
                    universe_id: universe_id.map(str::to_string),
                })
                .unwrap();
            };
        seed("a", "alpha-scope-fact", Some("hero"), Some("u1"));
        seed("b", "bravo-scope-fact", Some("villain"), Some("u2"));
        seed("global", "global-fact", None, None);

        let svc = ShortTermMemoryService::new(db.clone());
        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        let ctx = scoped_context(&svc, &db, &["2026-11-10".to_string()], &hero_u1);
        assert!(ctx.contains("alpha-scope-fact"), "A must be present: {ctx}");
        assert!(
            ctx.contains("global-fact"),
            "NULL/global must be present: {ctx}"
        );
        assert!(!ctx.contains("bravo-scope-fact"), "B must be absent: {ctx}");
    }

    // Regression: the public scoped loader must use PROMPT semantics, not
    // store (GOE) semantics — an absent scope dimension admits only NULL
    // rows for that dimension, never every row.
    #[test]
    fn build_context_scoped_absent_dimension_admits_only_global_rows() {
        let (_dir, db) = test_db();
        let repo = SummaryRepo::new(db.clone());
        let seed =
            |id: &str, content: &str, character_id: Option<&str>, universe_id: Option<&str>| {
                repo.insert(&StoredSummary {
                    id: id.to_string(),
                    day: "2026-11-10".to_string(),
                    content: content.to_string(),
                    source_session_ids: vec![],
                    token_estimate: 1,
                    created_at: 1,
                    character_id: character_id.map(str::to_string),
                    universe_id: universe_id.map(str::to_string),
                })
                .unwrap();
            };
        seed("global", "global-fact", None, None);
        seed("hero-u1", "hero-u1-fact", Some("hero"), Some("u1"));
        seed("hero-null", "hero-global-uni-fact", Some("hero"), None);
        seed("null-u1", "global-char-u1-fact", None, Some("u1"));
        seed("villain", "villain-fact", Some("villain"), Some("u2"));

        let svc = ShortTermMemoryService::new(db.clone());
        let days = ["2026-11-10".to_string()];

        // (a)+(c): fully absent scope admits only the NULL/NULL row, and
        // the all-None scope is global-only.
        for ctx in [scoped_context(&svc, &db, &days, &SummaryScope::all())] {
            assert!(ctx.contains("global-fact"), "global must be present: {ctx}");
            for leaked in [
                "hero-u1-fact",
                "hero-global-uni-fact",
                "global-char-u1-fact",
                "villain-fact",
            ] {
                assert!(!ctx.contains(leaked), "{leaked} must be absent: {ctx}");
            }
        }

        // (a)+(b)+(c): absent universe admits only NULL-universe rows for
        // the (matching or global) character; scoped-universe rows leak not.
        let hero_only = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: None,
        };
        let ctx = scoped_context(&svc, &db, &days, &hero_only);
        assert!(ctx.contains("global-fact"), "global must be present: {ctx}");
        assert!(
            ctx.contains("hero-global-uni-fact"),
            "hero/NULL row must be present: {ctx}"
        );
        for leaked in ["hero-u1-fact", "global-char-u1-fact", "villain-fact"] {
            assert!(!ctx.contains(leaked), "{leaked} must be absent: {ctx}");
        }

        // (b)+(c): fully scoped admits equal-or-NULL per dimension only;
        // cross-character/universe rows are excluded.
        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        let ctx = scoped_context(&svc, &db, &days, &hero_u1);
        for present in [
            "global-fact",
            "hero-u1-fact",
            "hero-global-uni-fact",
            "global-char-u1-fact",
        ] {
            assert!(ctx.contains(present), "{present} must be present: {ctx}");
        }
        assert!(
            !ctx.contains("villain-fact"),
            "villain must be absent: {ctx}"
        );
    }

    #[test]
    fn prompt_summary_matches_missing_dimension_admits_only_global() {
        use serde_json::json;
        use std::time::Duration;

        struct RecordingClient {
            inner: MockChatClient,
            systems: Mutex<Vec<Option<String>>>,
        }

        #[async_trait]
        impl ChatProvider for RecordingClient {
            fn id(&self) -> &str {
                self.inner.id()
            }

            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                self.inner.models().await
            }

            async fn stream(&self, req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
                self.systems.lock().unwrap().push(req.system.clone());
                self.inner.stream(req).await
            }
        }

        let row = |character_id: Option<&str>, universe_id: Option<&str>| StoredSummary {
            id: "r".to_string(),
            day: "2026-11-10".to_string(),
            content: "x".to_string(),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: 1,
            character_id: character_id.map(str::to_string),
            universe_id: universe_id.map(str::to_string),
        };
        // Unknown/unscoped session: only fully-global rows.
        let unknown = SummaryScope::all();
        assert!(prompt_summary_matches(&unknown, &row(None, None)));
        assert!(!prompt_summary_matches(&unknown, &row(Some("hero"), None)));
        assert!(!prompt_summary_matches(&unknown, &row(None, Some("u1"))));
        // A missing universe dimension admits only NULL-universe rows.
        let hero_only = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: None,
        };
        assert!(prompt_summary_matches(&hero_only, &row(Some("hero"), None)));
        assert!(prompt_summary_matches(&hero_only, &row(None, None)));
        assert!(!prompt_summary_matches(
            &hero_only,
            &row(Some("hero"), Some("u1"))
        ));
        assert!(!prompt_summary_matches(
            &hero_only,
            &row(Some("villain"), None)
        ));
        // Fully scoped: each dimension equal or NULL.
        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        assert!(prompt_summary_matches(
            &hero_u1,
            &row(Some("hero"), Some("u1"))
        ));
        assert!(prompt_summary_matches(&hero_u1, &row(Some("hero"), None)));
        assert!(prompt_summary_matches(&hero_u1, &row(None, Some("u1"))));
        assert!(!prompt_summary_matches(
            &hero_u1,
            &row(Some("hero"), Some("u2"))
        ));
        assert!(!prompt_summary_matches(
            &hero_u1,
            &row(Some("villain"), Some("u1"))
        ));

        let (_dir, db) = test_db();
        let day = time::OffsetDateTime::now_utc().date().to_string();
        let repo = SummaryRepo::new(db.clone());
        let summaries = [
            ("global", "amber-lantern", None, None),
            ("hero", "silver-orchid", Some("hero"), None),
            ("u1", "cedar-bridge", None, Some("u1")),
            ("both", "violet-cove", Some("hero"), Some("u1")),
            ("other-world", "cobalt-meadow", Some("hero"), Some("u2")),
            (
                "other-character",
                "crimson-peak",
                Some("villain"),
                Some("u1"),
            ),
        ];
        for (id, marker, character, universe) in summaries {
            repo.insert(&StoredSummary {
                id: id.to_string(),
                day: day.clone(),
                content: marker.to_string(),
                source_session_ids: vec![],
                token_estimate: 2,
                created_at: 1,
                character_id: character.map(str::to_string),
                universe_id: universe.map(str::to_string),
            })
            .unwrap();
        }
        let persisted = repo.list_by_day(&day).unwrap();
        assert_eq!(persisted.len(), summaries.len());
        for (id, marker, character, universe) in summaries {
            let saved = persisted.iter().find(|saved| saved.id == id).unwrap();
            assert_eq!(saved.content, marker);
            assert_eq!(saved.character_id.as_deref(), character);
            assert_eq!(saved.universe_id.as_deref(), universe);
        }

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let sessions = SessionRepo::new(db.clone());
        let chat = crate::chat::ChatService::new(db.clone());
        let client = Arc::new(RecordingClient {
            inner: MockChatClient::scripted(&["Hello"]),
            systems: Mutex::new(Vec::new()),
        });
        chat.register_client("mock", client.clone());
        for (id, metadata, expected) in [
            (
                "universe-only",
                json!({"universeId": "u1"}),
                &["global", "u1"][..],
            ),
            (
                "character-only",
                json!({"characterId": "hero"}),
                &["global", "hero"][..],
            ),
            (
                "fully-scoped",
                json!({"characterId": "hero", "universeId": "u1"}),
                &["global", "hero", "u1", "both"][..],
            ),
        ] {
            let session = seed_session(&db, id, id, &[]);
            sessions.update(&session.id, None, Some(&metadata)).unwrap();
            runtime.block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(5),
                    chat.send_message_with_options_for_test(Some(&session.id), vec![], None),
                )
                .await
                .expect("scoped chat timed out")
                .unwrap();
            });
            let mut systems = client.systems.lock().unwrap();
            assert_eq!(systems.len(), 1, "{id}");
            let system = systems.pop().unwrap().expect("chat system prompt");
            drop(systems);
            assert!(system.contains("[PAST CONTINUITY / DAILY SUMMARIES]"));
            for (summary_id, marker, _, _) in summaries {
                assert_eq!(
                    system.contains(marker),
                    expected.contains(&summary_id),
                    "session {id}, summary {summary_id}"
                );
            }
        }
    }

    #[test]
    fn prune_uses_configured_max_days() {
        let (_dir, db) = test_db();
        let repo = SummaryRepo::new(db.clone());
        // Backfill older days later so write order opposes calendar order.
        for i in (0..5).rev() {
            repo.insert(&StoredSummary {
                id: format!("s{i}"),
                day: format!("2026-11-{:02}", 10 + i),
                content: format!("day {i}"),
                source_session_ids: vec![],
                token_estimate: 1,
                created_at: i64::from(4 - i),
                character_id: None,
                universe_id: None,
            })
            .unwrap();
        }
        let svc = ShortTermMemoryService::with_shared_providers(
            db.clone(),
            Arc::new(Mutex::new(HashMap::new())),
            ShortTermMemoryConfig {
                window_size: 3,
                token_budget_per_day: 1000,
                max_days: 2,
            },
        );
        let deleted = svc.prune().unwrap();
        assert_eq!(deleted, 3);
        assert_eq!(repo.count().unwrap(), 2);
        for (id, day, content) in [("s4", "2026-11-14", "day 4"), ("s3", "2026-11-13", "day 3")] {
            let rows = repo.list_by_day(day).unwrap();
            assert_eq!(rows.len(), 1, "expected one summary for {day}");
            assert_eq!(rows[0].id, id);
            assert_eq!(rows[0].day, day);
            assert_eq!(rows[0].content, content);
        }
        for day in ["2026-11-10", "2026-11-11", "2026-11-12"] {
            assert!(repo.list_by_day(day).unwrap().is_empty(), "retained {day}");
        }
    }

    #[test]
    fn format_local_day_key_parity_and_timezone_edge() {
        // Alias parity (under whatever timezone the environment provides).
        // Held under the shared TZ lock so it cannot race with the day-key
        // mutators in the other bucketing tests.
        {
            let _tz = TzGuard::hold();
            assert_eq!(
                local_day_key(1700010000000),
                format_local_day_key(1700010000000)
            );
        }

        // In UTC this timestamp is 2023-11-15.
        {
            let _tz = TzGuard::new(Some("UTC"));
            assert_eq!(format_local_day_key(1700010000000), "2023-11-15");
        }

        // In America/New_York the same instant is still 2023-11-14 (timezone edge).
        {
            let _tz = TzGuard::new(Some("America/New_York"));
            assert_eq!(format_local_day_key(1700010000000), "2023-11-14");
        }
    }

    #[test]
    fn bucket_sessions_by_day_groups_and_empty() {
        let _tz = TzGuard::new(Some("UTC"));

        let (_dir, db) = test_db();
        let sessions = SessionRepo::new(db.clone());
        let s1 = sessions.create("s1", "t1").expect("s1");
        let s2 = sessions.create("s2", "t2").expect("s2");
        let msgs = MessageRepo::new(db.clone());
        msgs.insert(&anima_store::StoredMessage {
            id: "s1-m0".into(),
            session_id: "s1".into(),
            role: "user".into(),
            content: "hi".into(),
            created_at: 1700000000000,
            metadata: serde_json::json!({}),
        })
        .expect("insert");
        msgs.insert(&anima_store::StoredMessage {
            id: "s1-m1".into(),
            session_id: "s2".into(),
            role: "assistant".into(),
            content: "yo".into(),
            created_at: 1700010000000,
            metadata: serde_json::json!({}),
        })
        .expect("insert");
        msgs.insert(&anima_store::StoredMessage {
            id: "s2-m0".into(),
            session_id: "s2".into(),
            role: "user".into(),
            content: "hey".into(),
            created_at: 1700000000000,
            metadata: serde_json::json!({}),
        })
        .expect("insert");

        let buckets = bucket_sessions_by_day(&[s1, s2], &|id| {
            MessageRepo::new(db.clone()).list(id).unwrap_or_default()
        });
        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[0].0, "2023-11-14");
        assert_eq!(buckets[0].1.len(), 2);
        assert_eq!(buckets[1].0, "2023-11-15");
        assert_eq!(buckets[1].1.len(), 1);
        assert_eq!(buckets[1].1[0].messages.len(), 1);

        // Empty input yields empty.
        assert!(bucket_sessions_by_day(&[], &|_| Vec::new()).is_empty());
    }
}

#[cfg(test)]
mod tdd_w076_tests {
    use super::*;
    use crate::memory::short_term::tz::TzGuard;
    use anima_llm::{ChatChunk, ChatStream, LlmError, ModelInfo};
    use async_trait::async_trait;

    /// Capturing/failing mock provider: records every request, then either
    /// streams the scripted deltas or fails the stream call outright.
    struct CaptureClient {
        deltas: Vec<String>,
        fail: bool,
        captured: Arc<Mutex<Vec<ChatRequest>>>,
    }

    impl CaptureClient {
        fn scripted(deltas: &[&str]) -> (Self, Arc<Mutex<Vec<ChatRequest>>>) {
            let captured = Arc::new(Mutex::new(Vec::new()));
            (
                Self {
                    deltas: deltas.iter().map(|d| d.to_string()).collect(),
                    fail: false,
                    captured: captured.clone(),
                },
                captured,
            )
        }

        fn failing() -> Self {
            Self {
                deltas: Vec::new(),
                fail: true,
                captured: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    #[async_trait]
    impl ChatProvider for CaptureClient {
        fn id(&self) -> &str {
            "mock"
        }

        async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
            Ok(vec![ModelInfo {
                id: "mock-model".to_string(),
                owned_by: None,
            }])
        }

        async fn stream(&self, req: ChatRequest) -> Result<ChatStream, LlmError> {
            self.captured.lock().unwrap().push(req);
            if self.fail {
                return Err(LlmError::Provider("boom".to_string()));
            }
            let mut events: Vec<Result<ChatChunk, LlmError>> = self
                .deltas
                .iter()
                .map(|d| Ok(ChatChunk::text(d.clone())))
                .collect();
            events.push(Ok(ChatChunk::finish("stop")));
            Ok(Box::pin(futures_util::stream::iter(events)))
        }
    }

    fn test_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("tdd-stm.sqlite")).expect("open db");
        (dir, db)
    }

    fn seed(db: &Database, id: &str, messages: &[(&str, &str, i64)]) -> StoredSession {
        let session = SessionRepo::new(db.clone())
            .create(id, id)
            .expect("create session");
        let repo = MessageRepo::new(db.clone());
        for (i, (role, content, ts)) in messages.iter().enumerate() {
            repo.insert(&StoredMessage {
                id: format!("{id}-m{i}"),
                session_id: id.to_string(),
                role: (*role).to_string(),
                content: (*content).to_string(),
                created_at: *ts,
                metadata: serde_json::json!({}),
            })
            .expect("insert message");
        }
        session
    }

    fn set_metadata(db: &Database, session: &mut StoredSession, metadata: serde_json::Value) {
        session.metadata = metadata;
        SessionRepo::new(db.clone())
            .update(&session.id, None, Some(&session.metadata))
            .expect("update metadata");
    }

    fn bare_session(id: &str, metadata: serde_json::Value) -> StoredSession {
        StoredSession {
            id: id.to_string(),
            title: id.to_string(),
            created_at: 0,
            updated_at: 0,
            metadata,
        }
    }

    fn bare_row(day: &str, content: &str) -> StoredSummary {
        StoredSummary {
            id: format!("row-{day}"),
            day: day.to_string(),
            content: content.to_string(),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: 1,
            character_id: None,
            universe_id: None,
        }
    }

    fn ctx_service(budget_per_day: u64) -> (tempfile::TempDir, ShortTermMemoryService) {
        let (dir, db) = test_db();
        let svc = ShortTermMemoryService::with_shared_providers(
            db,
            Arc::new(Mutex::new(HashMap::new())),
            ShortTermMemoryConfig {
                window_size: 3,
                token_budget_per_day: budget_per_day,
                max_days: 365,
            },
        );
        (dir, svc)
    }

    // --- config defaults / registration ---------------------------------

    #[tokio::test]
    async fn config_defaults_and_accessors() {
        let d = ShortTermMemoryConfig::default();
        assert_eq!(d.window_size, 3);
        assert_eq!(d.token_budget_per_day, 1000);
        assert_eq!(d.max_days, 365);
        assert_eq!(MAX_SOURCE_CHARS_PER_DAY, 24_000);

        let (_dir, db) = test_db();
        let svc = ShortTermMemoryService::new(db);
        assert_eq!(svc.config(), d);

        let custom = ShortTermMemoryConfig {
            window_size: 7,
            token_budget_per_day: 42,
            max_days: 9,
        };
        let (_dir2, db2) = test_db();
        let shared = Arc::new(Mutex::new(HashMap::new()));
        let svc2 =
            ShortTermMemoryService::with_shared_providers(db2.clone(), shared.clone(), custom);
        assert_eq!(svc2.config(), custom);

        // register_client writes into the shared table; re-registering the
        // same id replaces rather than duplicates.
        let (client_a, _) = CaptureClient::scripted(&["a"]);
        svc2.register_client("mock", Arc::new(client_a));
        // 40 words: over the custom 42-token budget (31 whole words), far
        // under the default 1000-token budget.
        let long = vec!["a"; 40].join(" ");
        let (client_b, captured) = CaptureClient::scripted(&[long.as_str()]);
        svc2.register_client("mock", Arc::new(client_b));
        let table = shared.lock().unwrap();
        assert_eq!(table.len(), 1);
        assert!(table.contains_key("mock"));
        drop(table);

        // The configured budget, not the default, is what governs the stored
        // summary and the prompt request.
        let session = seed(&db2, "s1", &[("user", "hello", 1)]);
        let summary = svc2
            .summarize_day_scoped(
                "2026-11-10",
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .expect("summarize with custom budget");
        assert_eq!(
            summary.content,
            format!("{}…", vec!["a"; 31].join(" ")),
            "the configured 42-token budget truncates a 40-word summary"
        );
        assert!(
            captured.lock().unwrap()[0].messages[0]
                .content
                .contains("roughly 42 tokens"),
            "summarizer must be told the configured budget"
        );

        // The default-budget service keeps the same completion untruncated.
        let (_dir3, db3) = test_db();
        let svc3 = ShortTermMemoryService::new(db3.clone());
        let (client_c, _) = CaptureClient::scripted(&[long.as_str()]);
        svc3.register_client("mock", Arc::new(client_c));
        let session3 = seed(&db3, "s1", &[("user", "hello", 1)]);
        let full = svc3
            .summarize_day_scoped(
                "2026-11-10",
                std::slice::from_ref(&session3),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .expect("summarize with default budget");
        assert_eq!(full.content, long);
    }

    // --- pure helpers: token estimate / sanitize / validate / prompt ----

    #[test]
    fn estimate_tokens_by_words_whitespace_variants() {
        assert_eq!(estimate_tokens_by_words("hello world"), 3); // ceil(2*1.33)
        assert_eq!(estimate_tokens_by_words("a\tb\nc"), 4); // ceil(3*1.33)
        assert_eq!(estimate_tokens_by_words("  hello   world  "), 3);
        assert_eq!(estimate_tokens_by_words("x"), 2); // ceil(1.33), min 1
        assert_eq!(estimate_tokens_by_words("\n\t "), 0);
    }

    #[test]
    fn sanitize_summary_whitespace_and_zero_budget_edges() {
        // Untruncated output is trimmed only; internal spacing/newlines kept.
        assert_eq!(sanitize_summary("  a  b  ", 100), "a  b");
        assert_eq!(sanitize_summary("a\nb", 100), "a\nb");
        // Zero budget still keeps one whole word plus the ellipsis.
        assert_eq!(sanitize_summary("one two three", 0), "one…");
        // Truncation rejoins kept words with single spaces.
        assert_eq!(sanitize_summary("a   b\tc d e", 4), "a b c…");
        assert_eq!(sanitize_summary("", 0), "");
    }

    #[test]
    fn validate_day_shape_edges() {
        // Ranges are deliberately unchecked (shape only).
        assert!(validate_day("2026-13-45").is_ok());
        assert!(validate_day("0000-00-00").is_ok());
        assert!(validate_day("").is_err());
        assert!(validate_day("2026/11/10").is_err());
        assert!(validate_day("202a-11-10").is_err());
        assert!(validate_day("2026-11-1x").is_err());
        assert!(validate_day("2026-11-10 ").is_err());
        assert!(validate_day(" 2026-11-10").is_err());
        assert!(validate_day("2026-111-10").is_err());
    }

    #[tokio::test]
    async fn build_summarizer_messages_shape() {
        let msgs = build_summarizer_messages("2026-11-10", "User: hi", 777);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, Role::System);
        assert_eq!(msgs[1].role, Role::User);
        assert!(
            msgs[0].content.contains("roughly 777 tokens"),
            "{}",
            msgs[0].content
        );
        assert!(msgs[0].content.contains("Do not invent facts"));
        assert!(
            msgs[1].content.contains("Date: 2026-11-10"),
            "{}",
            msgs[1].content
        );
        assert!(
            msgs[1].content.contains("Transcript:\nUser: hi"),
            "{}",
            msgs[1].content
        );
        assert!(msgs[1]
            .content
            .contains("single dense markdown summary block"));
        assert!(msgs[0].tool_call_id.is_none() && msgs[0].tool_calls.is_empty());
        assert!(msgs[1].images.is_empty());

        let (_dir, db) = test_db();
        let session = seed(&db, "s1", &[("user", "hi", 1)]);
        let svc = ShortTermMemoryService::with_shared_providers(
            db,
            Arc::new(Mutex::new(HashMap::new())),
            ShortTermMemoryConfig {
                token_budget_per_day: 777,
                ..ShortTermMemoryConfig::default()
            },
        );
        let (client, captured) = CaptureClient::scripted(&["The user said hello."]);
        svc.register_client("mock", Arc::new(client));
        let summary = svc
            .summarize_day_scoped(
                "2026-11-10",
                &[session],
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .unwrap();
        assert_eq!(summary.day, "2026-11-10");
        assert_eq!(summary.content, "The user said hello.");

        let requests = captured.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.model, "mock-model");
        assert!(request.system.is_none());
        assert!(request.tools.is_empty());
        assert_eq!(request.messages.len(), 2);
        let system = &request.messages[0];
        let user = &request.messages[1];
        assert_eq!(system.role, Role::System);
        assert!(system.content.contains("roughly 777 tokens"));
        assert!(system.content.contains("Do not invent facts"));
        assert!(!system.content.contains("Transcript:"));
        assert!(!system.content.contains("User: hi"));
        assert_eq!(user.role, Role::User);
        assert!(user.content.contains("Date: 2026-11-10"));
        assert!(user.content.contains("Transcript:\nUser: hi"));
        assert!(user.content.contains("single dense markdown summary block"));
        for message in [system, user] {
            assert!(message.images.is_empty());
            assert!(message.tool_calls.is_empty());
            assert!(message.tool_call_id.is_none());
        }
    }

    // --- scope helpers ---------------------------------------------------

    #[test]
    fn session_scope_reads_trims_and_rejects_bad_values() {
        let scoped = |meta: serde_json::Value| session_scope(&bare_session("s", meta));
        assert_eq!(scoped(serde_json::json!({})), SummaryScope::all());
        assert_eq!(scoped(serde_json::Value::Null), SummaryScope::all());
        assert_eq!(
            scoped(serde_json::json!({"characterId": " hero ", "universeId": "u1"})),
            SummaryScope {
                character_id: Some("hero".to_string()),
                universe_id: Some("u1".to_string()),
            }
        );
        // Empty-after-trim and non-string values read as absent.
        assert_eq!(
            scoped(serde_json::json!({"characterId": "  ", "universeId": 42})),
            SummaryScope::all()
        );
        assert_eq!(
            scoped(serde_json::json!({"characterId": ["hero"]})),
            SummaryScope::all()
        );
    }

    #[tokio::test]
    async fn session_matches_scope_partial_dimension_matrix() {
        let scope = |c: Option<&str>, u: Option<&str>| SummaryScope {
            character_id: c.map(str::to_string),
            universe_id: u.map(str::to_string),
        };
        let char_only = bare_session("s", serde_json::json!({"characterId": "hero"}));
        assert!(session_matches_scope(
            &char_only,
            &scope(Some("hero"), None)
        ));
        // A dimension the session carries must equal the filter's value:
        // absent filter dimension rejects a stamped session.
        assert!(!session_matches_scope(&char_only, &SummaryScope::all()));
        assert!(!session_matches_scope(
            &char_only,
            &scope(Some("hero"), Some("u1"))
        ));
        assert!(!session_matches_scope(
            &char_only,
            &scope(Some("villain"), None)
        ));

        let both = bare_session(
            "s",
            serde_json::json!({"characterId": "hero", "universeId": "u1"}),
        );
        assert!(session_matches_scope(
            &both,
            &scope(Some("hero"), Some("u1"))
        ));
        assert!(!session_matches_scope(&both, &scope(Some("hero"), None)));
        assert!(!session_matches_scope(&both, &scope(None, Some("u1"))));

        let unscoped = bare_session("s", serde_json::json!({}));
        assert!(session_matches_scope(&unscoped, &SummaryScope::all()));
        assert!(!session_matches_scope(
            &unscoped,
            &scope(Some("hero"), None)
        ));
        assert!(!session_matches_scope(&unscoped, &scope(None, Some("u1"))));

        let (_dir, db) = test_db();
        let _tz = TzGuard::hold();
        let now = crate::now_ms();
        let today = format_local_day_key(now);
        for (id, text, metadata) in [
            ("character", "hero alone", char_only.metadata),
            (
                "universe",
                "world alone",
                serde_json::json!({"universeId": "u1"}),
            ),
            ("both", "hero in world", both.metadata),
            ("plain", "global chat", unscoped.metadata),
            (
                "other-character",
                "villain alone",
                serde_json::json!({"characterId": "villain"}),
            ),
            (
                "other-universe",
                "foreign world",
                serde_json::json!({"universeId": "u2"}),
            ),
        ] {
            let mut session = seed(&db, id, &[("user", text, now)]);
            set_metadata(&db, &mut session, metadata);
        }

        let svc = ShortTermMemoryService::new(db.clone());
        let repo = SummaryRepo::new(db);
        for (owner, source, transcript, summary) in [
            (
                scope(Some("hero"), None),
                "character",
                "User: hero alone",
                "hero summary",
            ),
            (
                scope(None, Some("u1")),
                "universe",
                "User: world alone",
                "world summary",
            ),
        ] {
            let (client, captured) = CaptureClient::scripted(&[summary]);
            svc.register_client("mock", Arc::new(client));
            svc.rebuild_today_scoped("mock", ProviderConfig::default(), "mock-model", &owner)
                .await
                .unwrap();

            let requests = captured.lock().unwrap();
            assert_eq!(requests.len(), 1);
            let prompt = &requests[0].messages[1].content;
            let (_, body) = prompt.split_once("Transcript:\n").unwrap();
            let (admitted, _) = body.rsplit_once("\n\n").unwrap();
            assert_eq!(admitted, transcript);

            let rows = repo.list_by_day(&today).unwrap();
            let row = rows.iter().find(|row| row.content == summary).unwrap();
            assert_eq!(row.source_session_ids, [source]);
            assert_eq!(row.character_id, owner.character_id);
            assert_eq!(row.universe_id, owner.universe_id);
        }
        assert_eq!(repo.list_by_day(&today).unwrap().len(), 2);
    }

    #[tokio::test]
    async fn prompt_summary_matches_empty_string_scope_dimension() {
        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        let mut row = bare_row("2026-11-10", "x");
        row.character_id = Some(String::new());
        assert!(!prompt_summary_matches(&hero_u1, &row));
        row.character_id = None;
        assert!(prompt_summary_matches(&hero_u1, &row));

        let (_dir, db) = test_db();
        let mut session = seed(&db, "hero-in-u1", &[]);
        set_metadata(
            &db,
            &mut session,
            serde_json::json!({"characterId": "hero", "universeId": "u1"}),
        );
        let day = time::OffsetDateTime::now_utc().date().to_string();
        let repo = SummaryRepo::new(db.clone());
        let summaries = [
            ("empty", "empty-character-fact", Some(""), None),
            ("global", "global-fact", None, None),
            ("exact", "hero-u1-fact", Some("hero"), Some("u1")),
        ];
        for (id, content, character, universe) in summaries {
            let mut summary = bare_row(&day, content);
            summary.id = id.to_string();
            summary.character_id = character.map(str::to_string);
            summary.universe_id = universe.map(str::to_string);
            repo.insert(&summary).unwrap();
        }
        let persisted = repo.list_by_day(&day).unwrap();
        for (id, content, character, universe) in summaries {
            let saved = persisted.iter().find(|row| row.id == id).unwrap();
            assert_eq!(saved.content, content);
            assert_eq!(saved.character_id.as_deref(), character);
            assert_eq!(saved.universe_id.as_deref(), universe);
        }

        let chat = crate::chat::ChatService::new(db);
        let (client, captured) = CaptureClient::scripted(&["Hello"]);
        chat.register_client("mock", Arc::new(client));
        chat.send_message_with_options_for_test(Some(&session.id), vec![], None)
            .await
            .unwrap();

        let requests = captured.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let system = requests[0].system.as_deref().expect("chat system prompt");
        assert!(system.contains("global-fact"));
        assert!(system.contains("hero-u1-fact"));
        assert!(!system.contains("empty-character-fact"));
    }

    // --- day bucketing ----------------------------------------------------

    #[test]
    fn bucket_filters_roles_blanks_merges_and_sorts() {
        // Day-key assertions below depend on the process timezone, so this
        // test must hold the shared TZ lock even though it never mutates TZ.
        let _tz = TzGuard::hold();
        let t0 = 1_700_000_000_000i64;
        let t1 = t0 + 86_400_000;
        let t2 = t0 + 172_800_000;
        let msg = |id: &str, role: &str, content: &str, ts: i64| StoredMessage {
            id: id.to_string(),
            session_id: "s1".to_string(),
            role: role.to_string(),
            content: content.to_string(),
            created_at: ts,
            metadata: serde_json::json!({}),
        };
        let mut by_session: HashMap<String, Vec<StoredMessage>> = HashMap::new();
        by_session.insert(
            "s1".to_string(),
            vec![
                msg("a", "system", "sys-text", t0),
                msg("b", "user", "first", t0),
                msg("c", "assistant", "second", t0),
                msg("d", "user", "next-day", t1),
                msg("e", "user", "   ", t1),
            ],
        );
        by_session.insert(
            "s2".to_string(),
            vec![
                msg("f", "tool", "tool-text", t2),
                msg("g", "user", "third-day", t2),
            ],
        );
        let s1 = bare_session("s1", serde_json::json!({}));
        let s2 = bare_session("s2", serde_json::json!({}));
        // Reversed session input order: output must still be day-sorted.
        let buckets = bucket_sessions_by_day(&[s2, s1], &|id| {
            by_session.get(id).cloned().unwrap_or_default()
        });

        assert_eq!(buckets.len(), 3);
        assert_eq!(buckets[0].0, format_local_day_key(t0));
        assert_eq!(buckets[0].1.len(), 1);
        assert_eq!(buckets[0].1[0].session.id, "s1");
        let day0: Vec<&str> = buckets[0].1[0]
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect();
        assert_eq!(day0, vec!["first", "second"]);

        assert_eq!(buckets[1].0, format_local_day_key(t1));
        assert_eq!(buckets[1].1[0].session.id, "s1");
        assert_eq!(buckets[1].1[0].messages.len(), 1);
        assert_eq!(buckets[1].1[0].messages[0].content, "next-day");

        assert_eq!(buckets[2].0, format_local_day_key(t2));
        assert_eq!(buckets[2].1[0].session.id, "s2");
        assert_eq!(buckets[2].1[0].messages[0].content, "third-day");

        // Sessions with no messages and unknown ids contribute nothing.
        let ghost = bare_session("ghost", serde_json::json!({}));
        let only_ghost = bucket_sessions_by_day(&[ghost], &|id| {
            by_session.get(id).cloned().unwrap_or_default()
        });
        assert!(only_ghost.is_empty());
    }

    // Launch with TZ already set: mutating it in a multithreaded test process
    // would also move the day boundary for unrelated tests.
    fn isolated_timezone(test: &str, timezone: &str) -> Option<TzGuard> {
        const CHILD: &str = "ANIMA_TEST_LOCAL_DAY_CHILD";
        if std::env::var(CHILD).as_deref() == Ok(test) {
            return Some(TzGuard::hold());
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test, "--format=terse", "--color=never"])
            .env(CHILD, test)
            .env("TZ", timezone)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "{timezone} child: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        None
    }

    #[test]
    fn previous_local_day_key_tracks_short_and_long_days() {
        let Some(_tz) = isolated_timezone(
            "memory::short_term::tdd_w076_tests::previous_local_day_key_tracks_short_and_long_days",
            "EST5EDT,M3.2.0/2,M11.1.0/2",
        ) else {
            return;
        };
        for (instant, today, yesterday) in [
            // 00:30 after a 23-hour Sunday; 23:30 on a 25-hour Sunday.
            (1_710_131_400_000, "2024-03-11", "2024-03-10"),
            (1_730_694_600_000, "2024-11-03", "2024-11-02"),
            // Local midnight at the start of March and of a new year.
            (1_709_269_200_000, "2024-03-01", "2024-02-29"),
            (1_704_085_200_000, "2024-01-01", "2023-12-31"),
        ] {
            assert_eq!(format_local_day_key(instant), today);
            assert_eq!(previous_local_day_key(instant), yesterday);
        }
    }

    #[test]
    fn local_day_key_alias_matches_primary() {
        let Some(_tz) = isolated_timezone(
            "memory::short_term::tdd_w076_tests::local_day_key_alias_matches_primary",
            "UTC",
        ) else {
            return;
        };
        assert_eq!(std::env::var("TZ").as_deref(), Ok("UTC"));
        for (ts, expected) in [
            (-86_400_000, "1969-12-31"),
            (-1, "1969-12-31"),
            (0, "1970-01-01"),
            (86_399_999, "1970-01-01"),
            (86_400_000, "1970-01-02"),
            (1_700_000_000_000, "2023-11-14"),
        ] {
            let key = format_local_day_key(ts);
            assert_eq!(local_day_key(ts), key, "ts={ts}");
            assert_eq!(key, expected, "ts={ts}");
        }
        // Negative (pre-epoch) timestamps still produce a shaped key.
        let key = format_local_day_key(-1);
        assert_eq!(key.len(), 10, "{key}");
        assert_eq!(&key[4..5], "-");
        assert_eq!(&key[7..8], "-");
    }

    // --- build_context_from_day_rows -------------------------------------

    #[test]
    fn build_context_zip_dedup_and_empty_rows() {
        let (_dir, svc) = ctx_service(1000);
        let days = vec![
            "2026-11-09".to_string(),
            "2026-11-10".to_string(),
            "2026-11-11".to_string(),
        ];
        // Rows shorter than days: only the zipped prefix is emitted.
        let ctx = svc
            .build_context_from_day_rows(&days, &[vec![bare_row("2026-11-09", "only-row-fact")]]);
        assert!(ctx.contains("only-row-fact"), "{ctx}");
        assert!(!ctx.contains("2026-11-10\n"), "{ctx}");

        // Rows longer than days: surplus rows are ignored.
        let ctx = svc.build_context_from_day_rows(
            &days[..1],
            &[
                vec![bare_row("2026-11-09", "first-row-fact")],
                vec![bare_row("2026-11-10", "surplus-row-fact")],
            ],
        );
        assert!(ctx.contains("first-row-fact"), "{ctx}");
        assert!(!ctx.contains("surplus-row-fact"), "{ctx}");

        // Duplicate days collapse to the first occurrence after sorting.
        let dup_days = vec![
            "2026-11-10".to_string(),
            "2026-11-10".to_string(),
            "2026-11-11".to_string(),
        ];
        let ctx = svc.build_context_from_day_rows(
            &dup_days,
            &[
                vec![bare_row("2026-11-10", "kept-dup-fact")],
                vec![bare_row("2026-11-10", "dropped-dup-fact")],
                vec![bare_row("2026-11-11", "next-day-fact")],
            ],
        );
        assert!(ctx.contains("kept-dup-fact"), "{ctx}");
        assert!(!ctx.contains("dropped-dup-fact"), "{ctx}");
        assert!(ctx.contains("next-day-fact"), "{ctx}");

        // Days present but every row list empty -> empty string, no header.
        let ctx = svc.build_context_from_day_rows(&days, &[vec![], vec![], vec![]]);
        assert_eq!(ctx, "");
    }

    #[test]
    fn build_context_budget_skip_continue_and_exact_fit() {
        // Budget = 2 days * 10 = 20 tokens. The oversized first block is
        // skipped (continue), the small second block still fits.
        let (_dir, svc) = ctx_service(10);
        let days = vec!["2026-11-09".to_string(), "2026-11-10".to_string()];
        let big = "big ".repeat(30);
        let ctx = svc.build_context_from_day_rows(
            &days,
            &[
                vec![bare_row("2026-11-09", &big)],
                vec![bare_row("2026-11-10", "beta fact")],
            ],
        );
        assert!(ctx.contains("[PAST CONTINUITY / DAILY SUMMARIES]"), "{ctx}");
        assert!(ctx.contains("beta fact"), "{ctx}");
        assert!(!ctx.contains("big big"), "{ctx}");

        // Exact fit is included; one token less excludes it entirely.
        let row = bare_row("2026-11-10", "exact fit fact");
        let block = format!("Date: {}\n{}", row.day, row.content);
        let cost = estimate_tokens_by_words(&block);
        let one_day = vec!["2026-11-10".to_string()];
        let (_d1, svc_fit) = ctx_service(cost);
        let ctx = svc_fit.build_context_from_day_rows(&one_day, &[vec![row.clone()]]);
        assert!(ctx.contains("exact fit fact"), "cost={cost} ctx={ctx}");
        let (_d2, svc_tight) = ctx_service(cost - 1);
        let ctx = svc_tight.build_context_from_day_rows(&one_day, &[vec![row]]);
        assert_eq!(ctx, "");
    }

    #[test]
    fn build_context_multiple_rows_same_day_preserve_order() {
        let (_dir, svc) = ctx_service(1000);
        let days = vec!["2026-11-10".to_string()];
        let ctx = svc.build_context_from_day_rows(
            &days,
            &[vec![
                bare_row("2026-11-10", "aaa-first-row"),
                bare_row("2026-11-10", "bbb-second-row"),
            ]],
        );
        let a = ctx.find("aaa-first-row").expect("first row present");
        let b = ctx.find("bbb-second-row").expect("second row present");
        assert!(a < b, "{ctx}");
        assert!(ctx.contains("Date: 2026-11-10\naaa-first-row"), "{ctx}");
    }

    // --- summarize_day_scoped ---------------------------------------------

    #[tokio::test]
    async fn summarize_captures_transcript_filtering_and_labels() {
        let (_dir, db) = test_db();
        let session = seed(
            &db,
            "s1",
            &[
                ("user", "  hello world  ", 1),
                ("system", "secret-system-text", 2),
                ("assistant", "hi there", 3),
                ("user", "   ", 4),
                ("tool", "tool-noise", 5),
            ],
        );
        let svc = ShortTermMemoryService::with_shared_providers(
            db.clone(),
            Arc::new(Mutex::new(HashMap::new())),
            ShortTermMemoryConfig {
                window_size: 3,
                token_budget_per_day: 42,
                max_days: 365,
            },
        );
        let (client, captured) = CaptureClient::scripted(&["captured summary"]);
        svc.register_client("mock", Arc::new(client));

        svc.summarize_day_scoped(
            "2026-11-10",
            std::slice::from_ref(&session),
            "mock",
            ProviderConfig::default(),
            "mock-model",
            &SummaryScope::all(),
        )
        .await
        .unwrap();

        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].model, "mock-model");
        assert_eq!(reqs[0].messages.len(), 2);
        assert!(reqs[0].messages[0].content.contains("roughly 42 tokens"));
        let user = &reqs[0].messages[1].content;
        assert!(user.contains("User: hello world"), "{user}");
        assert!(user.contains("Assistant: hi there"), "{user}");
        assert!(user.find("User:").unwrap() < user.find("Assistant:").unwrap());
        assert!(!user.contains("secret-system-text"), "{user}");
        assert!(!user.contains("tool-noise"), "{user}");
    }

    #[tokio::test]
    async fn summarize_source_ids_exclude_sessions_without_content() {
        let (_dir, db) = test_db();
        let good = seed(&db, "good", &[("user", "good content", 1)]);
        let sys_only = seed(&db, "sysonly", &[("system", "ignored", 1)]);
        let blank = seed(&db, "blank", &[("user", "   ", 1)]);
        let good2 = seed(&db, "good2", &[("assistant", "more good", 1)]);
        let svc = ShortTermMemoryService::new(db.clone());
        let (client, _) = CaptureClient::scripted(&["ok summary"]);
        svc.register_client("mock", Arc::new(client));

        let summary = svc
            .summarize_day_scoped(
                "2026-11-10",
                &[sys_only, good.clone(), blank, good2],
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .unwrap();
        assert_eq!(
            summary.source_session_ids,
            vec!["good".to_string(), "good2".to_string()]
        );
    }

    #[tokio::test]
    async fn summarize_empty_session_slice_errors_without_provider_call() {
        let (_dir, db) = test_db();
        let svc = ShortTermMemoryService::new(db);
        let (client, captured) = CaptureClient::scripted(&["unused"]);
        svc.register_client("mock", Arc::new(client));
        let err = svc
            .summarize_day_scoped(
                "2026-11-10",
                &[],
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("no summarizable"), "{err:#}");
        assert!(captured.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn summarize_provider_stream_failure_leaves_no_row() {
        let (_dir, db) = test_db();
        let session = seed(&db, "s1", &[("user", "some real content", 1)]);
        let svc = ShortTermMemoryService::new(db.clone());
        svc.register_client("mock", Arc::new(CaptureClient::failing()));
        let err = svc
            .summarize_day_scoped(
                "2026-11-10",
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("boom"), "{err:#}");
        assert!(SummaryRepo::new(db)
            .list_by_day("2026-11-10")
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn summarize_truncates_to_custom_budget_and_estimates() {
        let (_dir, db) = test_db();
        let session = seed(&db, "s1", &[("user", "long day of chat", 1)]);
        let svc = ShortTermMemoryService::with_shared_providers(
            db.clone(),
            Arc::new(Mutex::new(HashMap::new())),
            ShortTermMemoryConfig {
                window_size: 3,
                token_budget_per_day: 5,
                max_days: 365,
            },
        );
        let (client, _) = CaptureClient::scripted(&["one two three four five six"]);
        svc.register_client("mock", Arc::new(client));
        let summary = svc
            .summarize_day_scoped(
                "2026-11-10",
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .unwrap();
        assert_eq!(summary.content, "one two three…");
        assert!(summary.token_estimate <= 5);
        assert_eq!(
            summary.token_estimate,
            i64::try_from(estimate_tokens_by_words(&summary.content)).unwrap()
        );
        let stored = SummaryRepo::new(db).list_by_day("2026-11-10").unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].content, "one two three…");
    }

    #[tokio::test]
    async fn summarize_transcript_is_capped_at_max_source_chars() {
        let (_dir, db) = test_db();
        let huge = "a".repeat(30_000);
        let session = seed(&db, "s1", &[("user", &huge, 1)]);
        let svc = ShortTermMemoryService::new(db);
        let (client, captured) = CaptureClient::scripted(&["capped summary"]);
        svc.register_client("mock", Arc::new(client));
        svc.summarize_day_scoped(
            "2026-11-10",
            std::slice::from_ref(&session),
            "mock",
            ProviderConfig::default(),
            "mock-model",
            &SummaryScope::all(),
        )
        .await
        .unwrap();
        let user = captured.lock().unwrap()[0].messages[1].content.clone();
        // Transcript is "User: " + 30k a's capped to 24_000 chars total:
        // exactly 23_994 consecutive a's survive, never 23_995.
        assert!(user.contains(&"a".repeat(23_994)), "cap run missing");
        assert!(!user.contains(&"a".repeat(23_995)), "cap exceeded");
    }

    #[tokio::test]
    async fn register_client_replacement_wins_for_summary() {
        let (_dir, db) = test_db();
        let session = seed(&db, "s1", &[("user", "replace me", 1)]);
        let svc = ShortTermMemoryService::new(db);
        let (a, _) = CaptureClient::scripted(&["alpha-version"]);
        svc.register_client("mock", Arc::new(a));
        let (b, _) = CaptureClient::scripted(&["bravo-version"]);
        svc.register_client("mock", Arc::new(b));
        let summary = svc
            .summarize_day_scoped(
                "2026-11-10",
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .unwrap();
        assert_eq!(summary.content, "bravo-version");
    }

    // --- prune -------------------------------------------------------------

    #[test]
    fn prune_counts_distinct_days_not_rows() {
        let (_dir, db) = test_db();
        let repo = SummaryRepo::new(db.clone());
        let mk = |id: &str, day: &str, uni: Option<&str>| StoredSummary {
            id: id.to_string(),
            day: day.to_string(),
            content: "x".to_string(),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: 1,
            character_id: None,
            universe_id: uni.map(str::to_string),
        };
        // Two rows share the oldest day (different scopes): pruning to the
        // newest 2 distinct days must delete both rows of that day.
        repo.insert(&mk("d10-a", "2026-11-10", None)).unwrap();
        repo.insert(&mk("d10-b", "2026-11-10", Some("u1"))).unwrap();
        repo.insert(&mk("d11", "2026-11-11", None)).unwrap();
        repo.insert(&mk("d12", "2026-11-12", None)).unwrap();
        let oldest = repo.list_by_day("2026-11-10").unwrap();
        assert_eq!(oldest.len(), 2);
        for (id, universe) in [("d10-a", None), ("d10-b", Some("u1"))] {
            assert!(oldest
                .iter()
                .any(|row| row.id == id && row.universe_id.as_deref() == universe));
        }

        let svc = ShortTermMemoryService::with_shared_providers(
            db.clone(),
            Arc::new(Mutex::new(HashMap::new())),
            ShortTermMemoryConfig {
                window_size: 3,
                token_budget_per_day: 1000,
                max_days: 2,
            },
        );
        // Pruning to the newest 2 distinct days deletes BOTH rows on the
        // oldest day (the cap counts distinct days, not rows).
        assert_eq!(svc.prune().unwrap(), 2);
        let remaining = repo.count().unwrap();
        assert_eq!(remaining, 2);
        assert!(repo.list_by_day("2026-11-10").unwrap().is_empty());
        for (id, day) in [("d11", "2026-11-11"), ("d12", "2026-11-12")] {
            let rows = repo.list_by_day(day).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].id, id);
            assert_eq!(rows[0].day, day);
        }

        let svc0 = ShortTermMemoryService::with_shared_providers(
            db.clone(),
            Arc::new(Mutex::new(HashMap::new())),
            ShortTermMemoryConfig {
                window_size: 3,
                token_budget_per_day: 1000,
                max_days: 0,
            },
        );
        let deleted_all = svc0.prune().unwrap();
        assert_eq!(deleted_all as u64, remaining);
        assert_eq!(repo.count().unwrap(), 0);
        for day in ["2026-11-11", "2026-11-12"] {
            assert!(repo.list_by_day(day).unwrap().is_empty());
        }
        // Pruning an empty table is a no-op success.
        assert_eq!(svc0.prune().unwrap(), 0);
    }

    #[test]
    fn prune_exactly_at_cap_deletes_nothing() {
        let (_dir, db) = test_db();
        let repo = SummaryRepo::new(db.clone());
        for (i, day) in ["2026-11-11", "2026-11-12"].iter().enumerate() {
            repo.insert(&StoredSummary {
                id: format!("s{i}"),
                day: day.to_string(),
                content: "x".to_string(),
                source_session_ids: vec![],
                token_estimate: 1,
                created_at: 1,
                character_id: None,
                universe_id: None,
            })
            .unwrap();
        }
        let svc = ShortTermMemoryService::with_shared_providers(
            db.clone(),
            Arc::new(Mutex::new(HashMap::new())),
            ShortTermMemoryConfig {
                window_size: 3,
                token_budget_per_day: 1000,
                max_days: 2,
            },
        );
        assert_eq!(svc.prune().unwrap(), 0);
        assert_eq!(repo.count().unwrap(), 2);
    }

    // --- rebuild_today / ensure_yesterday ----------------------------------

    #[tokio::test]
    async fn rebuild_today_counters_empty_provider_created_updated() {
        // Day keys computed inside rebuild_today and below depend on the
        // process timezone; hold the shared TZ lock so a concurrent TZ
        // mutator cannot shift the local day mid-test.
        let _tz = TzGuard::hold();
        let (_dir, db) = test_db();
        let now = crate::now_ms();
        let _session = seed(&db, "today-s", &[("user", "today conversation", now)]);
        let svc = ShortTermMemoryService::new(db.clone());
        let today = format_local_day_key(now);
        let repo = SummaryRepo::new(db);

        // Empty provider: today's bucket is counted skipped, nothing written.
        let r = svc
            .rebuild_today_scoped(
                "",
                ProviderConfig::default(),
                "mock-model",
                &SummaryScope::all(),
            )
            .await
            .unwrap();
        assert_eq!(
            r,
            RebuildResult {
                created: 0,
                updated: 0,
                skipped: 1,
                pruned: 0,
            }
        );

        assert!(repo.list_by_day(&today).unwrap().is_empty());

        let check_source = |row: &StoredSummary| {
            assert_eq!(row.day, today);
            assert_eq!(row.source_session_ids, ["today-s"]);
            assert_eq!(row.character_id, None);
            assert_eq!(row.universe_id, None);
        };
        let (client, _) = CaptureClient::scripted(&["today-summary"]);
        svc.register_client("mock", Arc::new(client));
        let r = svc
            .rebuild_today("mock", ProviderConfig::default(), "mock-model")
            .await
            .unwrap();
        assert_eq!(r.created, 1);
        assert_eq!(r.updated, 0);
        assert_eq!(r.skipped, 0);

        let first = repo.list_by_day(&today).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].content, "today-summary");
        check_source(&first[0]);
        let first_id = &first[0].id;
        assert!(!first_id.is_empty());

        // An existing day counts as updated, but the new summary is appended.
        let (client, _) = CaptureClient::scripted(&["revised-summary"]);
        svc.register_client("mock", Arc::new(client));
        let r = svc
            .rebuild_today("mock", ProviderConfig::default(), "mock-model")
            .await
            .unwrap();
        assert_eq!(r.created, 0);
        assert_eq!(r.updated, 1);
        assert_eq!(r.skipped, 0);

        let rows = repo.list_by_day(&today).unwrap();
        assert_eq!(rows.len(), 2);
        let original = rows
            .iter()
            .find(|row| row.content == "today-summary")
            .unwrap();
        let revised = rows
            .iter()
            .find(|row| row.content == "revised-summary")
            .unwrap();
        assert_eq!(&original.id, first_id);
        assert!(!revised.id.is_empty());
        assert_ne!(&revised.id, first_id);
        check_source(original);
        check_source(revised);
    }

    #[tokio::test]
    async fn rebuild_today_scoped_only_summarizes_matching_sessions() {
        let _tz = TzGuard::hold();
        let (_dir, db) = test_db();
        let now = crate::now_ms();
        let mut hero = seed(&db, "hero-s", &[("user", "hero today chat", now)]);
        set_metadata(
            &db,
            &mut hero,
            serde_json::json!({"characterId": "hero", "universeId": "u1"}),
        );
        let _plain = seed(&db, "plain-s", &[("user", "plain today chat", now)]);
        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        let svc = ShortTermMemoryService::new(db.clone());

        // Empty provider under the hero scope: only the hero bucket counts.
        let r = svc
            .rebuild_today_scoped("", ProviderConfig::default(), "mock-model", &hero_u1)
            .await
            .unwrap();
        assert_eq!(r.skipped, 1);
        assert_eq!(r.created, 0);

        let (client, _) = CaptureClient::scripted(&["hero-summary"]);
        svc.register_client("mock", Arc::new(client));
        let r = svc
            .rebuild_today_scoped("mock", ProviderConfig::default(), "mock-model", &hero_u1)
            .await
            .unwrap();
        assert_eq!(r.created, 1);

        let today = format_local_day_key(crate::now_ms());
        let rows = SummaryRepo::new(db).list_by_day(&today).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source_session_ids, vec!["hero-s".to_string()]);
        assert_eq!(rows[0].character_id.as_deref(), Some("hero"));
    }

    fn yesterday_fixture(test: &str) -> Option<(TzGuard, i64, DayKey)> {
        // The service reads the wall clock. Pick a fixed offset near local
        // noon so the date cannot roll over between seeding and generation.
        let now = crate::now_ms();
        let utc_hour = now / 3_600_000 % 24;
        let guard = isolated_timezone(test, &format!("UTC{}", utc_hour - 12))?;
        let timestamp = now - 86_400_000;
        Some((guard, timestamp, format_local_day_key(timestamp)))
    }

    #[tokio::test]
    async fn ensure_yesterday_gates_existing_scope_and_provider() {
        let Some((_tz, y_ts, yesterday)) = yesterday_fixture(
            "memory::short_term::tdd_w076_tests::ensure_yesterday_gates_existing_scope_and_provider",
        ) else {
            return;
        };
        let (_dir, db) = test_db();
        let _session = seed(&db, "y-s", &[("user", "yesterday conversation", y_ts)]);
        let repo = SummaryRepo::new(db.clone());
        let svc = ShortTermMemoryService::new(db.clone());

        // No provider yet: returns false and writes nothing.
        assert!(
            !svc.ensure_yesterday("", ProviderConfig::default(), "mock-model")
                .await
        );
        assert!(repo.list_by_day(&yesterday).unwrap().is_empty());

        // Scoped ensure against a session outside that scope also refuses.
        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        let (client, _) = CaptureClient::scripted(&["yesterday-summary"]);
        svc.register_client("mock", Arc::new(client));
        assert!(
            !svc.ensure_yesterday_scoped(
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &hero_u1,
            )
            .await
        );
        assert!(repo.list_by_day(&yesterday).unwrap().is_empty());

        // Unscoped ensure generates once, then reports already-existing.
        assert!(
            svc.ensure_yesterday("mock", ProviderConfig::default(), "mock-model")
                .await
        );
        assert_eq!(repo.list_by_day(&yesterday).unwrap().len(), 1);
        assert!(
            !svc.ensure_yesterday("mock", ProviderConfig::default(), "mock-model")
                .await
        );
        assert_eq!(repo.list_by_day(&yesterday).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn ensure_yesterday_other_scope_row_does_not_block() {
        let Some((_tz, y_ts, yesterday)) = yesterday_fixture(
            "memory::short_term::tdd_w076_tests::ensure_yesterday_other_scope_row_does_not_block",
        ) else {
            return;
        };
        let (_dir, db) = test_db();
        let mut hero = seed(&db, "hero-y", &[("user", "hero yesterday chat", y_ts)]);
        set_metadata(
            &db,
            &mut hero,
            serde_json::json!({"characterId": "hero", "universeId": "u1"}),
        );
        let repo = SummaryRepo::new(db.clone());
        repo.insert(&StoredSummary {
            id: "villain-row".to_string(),
            day: yesterday.clone(),
            content: "villain-summary".to_string(),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: 1,
            character_id: Some("villain".to_string()),
            universe_id: Some("u2".to_string()),
        })
        .unwrap();

        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        let svc = ShortTermMemoryService::new(db.clone());
        let (client, _) = CaptureClient::scripted(&["hero-yesterday-summary"]);
        svc.register_client("mock", Arc::new(client));

        assert!(
            svc.ensure_yesterday_scoped("mock", ProviderConfig::default(), "mock-model", &hero_u1,)
                .await
        );
        let rows = repo.list_by_day(&yesterday).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|r| r.content == "hero-yesterday-summary"));
        assert!(rows.iter().any(|r| r.content == "villain-summary"));

        // Same-scope row now exists: second call is a no-op false.
        assert!(
            !svc.ensure_yesterday_scoped(
                "mock",
                ProviderConfig::default(),
                "mock-model",
                &hero_u1,
            )
            .await
        );
    }

    #[tokio::test]
    async fn ensure_yesterday_no_bucket_returns_false() {
        let Some((_tz, _, yesterday)) = yesterday_fixture(
            "memory::short_term::tdd_w076_tests::ensure_yesterday_no_bucket_returns_false",
        ) else {
            return;
        };
        let (_dir, db) = test_db();
        let svc = ShortTermMemoryService::new(db.clone());
        let (client, _) = CaptureClient::scripted(&["unused"]);
        svc.register_client("mock", Arc::new(client));
        // No sessions at all: no yesterday bucket to summarize.
        assert!(
            !svc.ensure_yesterday("mock", ProviderConfig::default(), "mock-model")
                .await
        );
        assert!(SummaryRepo::new(db)
            .list_by_day(&yesterday)
            .unwrap()
            .is_empty());
    }
}
