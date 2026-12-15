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
//!   prompt injection via [`ShortTermMemoryService::build_context`].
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

/// Rough token estimate: whitespace-split words × 1.33, rounded up.
///
/// The Electron side uses a CJK-aware counter (`estimateTokens`); this keeps
/// the simpler plan-specified approximation. Non-empty text estimates at
/// least 1 token; empty text estimates 0.
pub fn estimate_tokens(text: &str) -> u64 {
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
    if estimate_tokens(trimmed) <= token_budget {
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
        if let Ok(odt) = time::OffsetDateTime::from_unix_timestamp(secs) {
            return format!(
                "{:04}-{:02}-{:02}",
                odt.year(),
                u8::from(odt.month()),
                odt.day()
            );
        }
        return "1970-01-01".to_string();
    }
    format!(
        "{:04}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday
    )
}

/// Alias matching the TypeScript helper name casing in snake_case.
pub fn local_day_key(timestamp_ms: i64) -> DayKey {
    format_local_day_key(timestamp_ms)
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
    pub async fn summarize_day(
        &self,
        day: &str,
        sessions: &[StoredSession],
        provider_id: &str,
        config: ProviderConfig,
        model: &str,
    ) -> Result<StoredSummary> {
        self.summarize_day_scoped(
            day,
            sessions,
            provider_id,
            config,
            model,
            &SummaryScope::all(),
        )
        .await
    }

    /// [`Self::summarize_day`] writing the row under `scope` (R-047): the
    /// persisted block carries `scope.character_id`/`scope.universe_id`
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

        let estimate = estimate_tokens(&summary);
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

    /// Build the prompt-injection context for the given days' summaries.
    ///
    /// Blocks are emitted chronologically (oldest day first) in the Electron
    /// `[PAST CONTINUITY / DAILY SUMMARIES]` format, one `Date: <day>`
    /// section per stored summary. The combined budget is
    /// `days.len() * token_budget_per_day`; a block that would exceed the
    /// remaining budget is skipped entirely (never partially injected).
    /// Returns an empty string when there is nothing worth injecting.
    ///
    /// Global-only compatibility wrapper over
    /// [`Self::build_context_scoped`] with [`SummaryScope::all`]: under
    /// PROMPT semantics an absent scope dimension admits only NULL
    /// (global) rows, so this injects fully-global summaries only.
    /// Production prompt assembly must use the scoped variant (or load
    /// rows unscoped and filter with [`prompt_summary_matches`]) so
    /// another character's or universe's summaries never leak into a turn.
    pub fn build_context(&self, days: &[String]) -> Result<String> {
        self.build_context_scoped(days, &SummaryScope::all())
    }

    /// [`Self::build_context`] restricted to `scope`, with PROMPT
    /// semantics (see [`prompt_summary_matches`]): a row is injected only
    /// when, per dimension, it is NULL (legacy/global) or equals the
    /// scope value; an absent (`None`) scope dimension admits only NULL
    /// rows for that dimension. This deliberately differs from the store
    /// filter ([`SummaryScope::matches`], where `None` imposes no filter)
    /// so an unscoped or partially-scoped caller cannot leak scoped rows
    /// into a wrong-scope prompt.
    pub fn build_context_scoped(&self, days: &[String], scope: &SummaryScope) -> Result<String> {
        let mut unique: Vec<String> = days.to_vec();
        unique.sort();
        unique.dedup();
        let mut day_rows: Vec<Vec<StoredSummary>> = Vec::with_capacity(unique.len());
        for day in &unique {
            let rows = self
                .summaries
                .list_by_day(day)?
                .into_iter()
                .filter(|row| prompt_summary_matches(scope, row))
                .collect();
            day_rows.push(rows);
        }
        Ok(self.build_context_from_day_rows(&unique, &day_rows))
    }

    /// Format already-loaded summary rows as prompt context, applying the
    /// same chronological order and combined budget as
    /// [`Self::build_context_scoped`]. `rows_by_day[i]` holds the (already
    /// scope-filtered) summaries for `days[i]`; lengths are zipped, so a
    /// shorter rows slice simply yields fewer blocks. Lets prompt assembly
    /// load each day's rows once and reuse them for both continuity and
    /// recent-topics instead of querying twice.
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
                let cost = estimate_tokens(&block);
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
        let yesterday = format_local_day_key(now_ms() - 24 * 60 * 60 * 1000);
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
    fn estimate_tokens_counts_words() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("   "), 0);
        assert_eq!(estimate_tokens("hello"), 2); // 1 * 1.33 -> 2
        assert_eq!(estimate_tokens("one two three four"), 6); // 4 * 1.33 -> 6
    }

    #[test]
    fn sanitize_summary_truncates_to_budget() {
        let raw = "word ".repeat(500);
        let out = sanitize_summary(&raw, 10);
        assert!(estimate_tokens(&out) <= 10);
        assert!(out.ends_with('…'));
        assert_eq!(sanitize_summary("short text", 100), "short text");
        assert_eq!(sanitize_summary("   ", 100), "");
    }

    #[test]
    fn sanitize_summary_exact_budget_boundary_is_not_truncated() {
        // `estimate_tokens` for 4 words is 6; at the exact per-day budget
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

        let stored = SummaryRepo::new(db)
            .list_by_day_scoped("2026-11-10", &hero_u1)
            .unwrap();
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
            .map(|day| repo.list_by_day_scoped(day, &universe_b).unwrap())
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

        let a_day1 = repo.list_by_day_scoped("2026-11-01", &universe_a).unwrap();
        assert_eq!(a_day1.len(), 1);
        assert!(a_day1[0].content.contains("rebuild-a-v1"));
        let a_day2 = repo.list_by_day_scoped("2026-11-02", &universe_a).unwrap();
        assert_eq!(a_day2.len(), 2);
        assert!(a_day2
            .iter()
            .any(|row| row.content.contains("rebuild-a-v1")));
        assert!(a_day2
            .iter()
            .any(|row| row.content.contains("rebuild-a-v2")));
        let a_day3 = repo.list_by_day_scoped("2026-11-03", &universe_a).unwrap();
        assert_eq!(a_day3.len(), 1);
        assert!(a_day3[0].content.contains("rebuild-a-v2"));

        let b_after: Vec<Vec<StoredSummary>> = ["2026-11-01", "2026-11-02", "2026-11-03"]
            .iter()
            .map(|day| repo.list_by_day_scoped(day, &universe_b).unwrap())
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
            .summarize_day(
                "2026-11-10",
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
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
        svc.summarize_day(
            "2026-11-09",
            std::slice::from_ref(&session),
            "mock",
            ProviderConfig::default(),
            "mock-model",
        )
        .await
        .unwrap();

        let ctx = svc
            .build_context(&["2026-11-10".to_string(), "2026-11-09".to_string()])
            .unwrap();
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
            .summarize_day(
                "2026-11-10",
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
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

        let svc = ShortTermMemoryService::new(db);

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
            repo.list_by_day_scoped("2026-11-10", &scope_b)
                .unwrap()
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
        let ctx_a = svc.build_context_scoped(&days, &scope_a).unwrap();
        assert!(ctx_a.contains("alpha-scope-summary"), "{ctx_a}");
        assert!(!ctx_a.contains("bravo-scope-summary"), "{ctx_a}");
        let ctx_b = svc.build_context_scoped(&days, &scope_b).unwrap();
        assert!(ctx_b.contains("bravo-scope-summary"), "{ctx_b}");
        assert!(!ctx_b.contains("alpha-scope-summary"), "{ctx_b}");
    }

    #[tokio::test]
    async fn summarize_day_rejects_bad_day_and_unknown_provider() {
        let (_dir, db) = test_db();
        let session = seed_session(&db, "s", "t", &[("user", "hi")]);
        let svc = ShortTermMemoryService::new(db.clone());
        assert!(svc
            .summarize_day(
                "11-10",
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "m"
            )
            .await
            .is_err());

        let session2 = seed_session(&db, "s2", "t", &[("user", "hi")]);
        let err = svc
            .summarize_day(
                "2026-11-10",
                std::slice::from_ref(&session2),
                "no-such-provider",
                ProviderConfig::default(),
                "m",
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
            svc.summarize_day(
                day,
                std::slice::from_ref(&session),
                "mock",
                ProviderConfig::default(),
                "mock-model",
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
        let ctx = tight
            .build_context(&["2026-11-09".to_string(), "2026-11-10".to_string()])
            .unwrap();
        assert_eq!(ctx, "");
    }

    #[test]
    fn build_context_empty_days_is_empty() {
        let (_dir, db) = test_db();
        let svc = ShortTermMemoryService::new(db);
        assert_eq!(svc.build_context(&[]).unwrap(), "");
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

        let svc = ShortTermMemoryService::new(db);
        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        let ctx = svc
            .build_context_scoped(&["2026-11-10".to_string()], &hero_u1)
            .unwrap();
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

        let svc = ShortTermMemoryService::new(db);
        let days = ["2026-11-10".to_string()];

        // (a)+(c): fully absent scope admits only the NULL/NULL row, and
        // the legacy build_context wrapper (all-None scope) is global-only.
        for ctx in [
            svc.build_context_scoped(&days, &SummaryScope::all())
                .unwrap(),
            svc.build_context(&days).unwrap(),
        ] {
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
        let ctx = svc.build_context_scoped(&days, &hero_only).unwrap();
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
        let ctx = svc.build_context_scoped(&days, &hero_u1).unwrap();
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
    }

    #[test]
    fn prune_uses_configured_max_days() {
        let (_dir, db) = test_db();
        let repo = SummaryRepo::new(db.clone());
        for i in 0..5 {
            repo.insert(&StoredSummary {
                id: format!("s{i}"),
                day: format!("2026-11-{:02}", 10 + i),
                content: format!("day {i}"),
                source_session_ids: vec![],
                token_estimate: 1,
                created_at: i64::from(i),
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
    }

    static TZ_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn format_local_day_key_parity_and_timezone_edge() {
        let _g = TZ_LOCK.lock().unwrap();
        // Alias parity.
        assert_eq!(
            local_day_key(1700010000000),
            format_local_day_key(1700010000000)
        );

        // In UTC this timestamp is 2023-11-15.
        std::env::set_var("TZ", "UTC");
        assert_eq!(format_local_day_key(1700010000000), "2023-11-15");

        // In America/New_York the same instant is still 2023-11-14 (timezone edge).
        std::env::set_var("TZ", "America/New_York");
        assert_eq!(format_local_day_key(1700010000000), "2023-11-14");

        std::env::remove_var("TZ");
    }

    #[test]
    fn bucket_sessions_by_day_groups_and_empty() {
        let _g = TZ_LOCK.lock().unwrap();
        std::env::set_var("TZ", "UTC");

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

        std::env::remove_var("TZ");
    }
}
