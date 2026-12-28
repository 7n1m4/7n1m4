// SPDX-License-Identifier: MIT

//! Profile-owned memory operations over the existing core services and SQLite
//! repositories. There is no view-side memory cache or automatic producer here.

use anima_core::memory::embedding::Embedder;
use anima_core::memory::retrieval::{MemoryRetrieval, RetrievedMemory};
use anima_core::memory::{JournalKind, TextJournalService};
use anima_store::{EchoChipRepo, StoredEchoChip, StoredJournalEntry, StoredSummary, params};
use std::sync::Arc;
use tokio::sync::watch;

const MAX_SCOPE_CHARS: usize = 128;
const MAX_ID_BYTES: usize = 256;
const MAX_BATCH: usize = 100;
const MAX_SUMMARY_BYTES: usize = 64 * 1024;
const MAX_SOURCE_SESSIONS: usize = 32;
const MAX_EMBEDDING_DIM: usize = 4096;
const MAX_LIST: usize = 500;
const JOURNAL_SCAN_ROWS: usize = 100_000;
const JOURNAL_SCAN_BYTES: u64 = 8 * 1024 * 1024;

/// A normalized memory owner/filter, with an explicit legacy/global owner.
///
/// An absent character never means "all characters" in this API. Journal
/// searches select that character exactly (NULL for the legacy owner); an
/// absent universe leaves that owner's universes unfiltered. Summary and echo
/// lists additionally admit their existing NULL-global rows. Mutations always
/// require an exact owner, including both NULL values.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryScope {
    character_id: Option<String>,
    universe_id: Option<String>,
}

impl MemoryScope {
    /// Normalize optional identifiers, retaining NULL for empty legacy values.
    pub fn new(character_id: Option<&str>, universe_id: Option<&str>) -> Result<Self, MemoryError> {
        fn identifier(value: Option<&str>) -> Result<Option<String>, MemoryError> {
            let value = value.map(str::trim).filter(|value| !value.is_empty());
            if value.is_some_and(|value| value.chars().count() > MAX_SCOPE_CHARS) {
                return Err(MemoryError::InvalidScope);
            }
            Ok(value.map(str::to_owned))
        }
        Ok(Self {
            character_id: identifier(character_id)?,
            universe_id: identifier(universe_id)?,
        })
    }

    /// Character owner, or NULL for legacy/global records.
    pub fn character_id(&self) -> Option<&str> {
        self.character_id.as_deref()
    }

    /// Universe filter/owner, or NULL for legacy/global writes.
    pub fn universe_id(&self) -> Option<&str> {
        self.universe_id.as_deref()
    }

    fn journal_scope(self) -> anima_store::JournalScope {
        anima_store::JournalScope {
            character_id: self.character_id,
            universe_id: self.universe_id,
        }
    }

    fn prompt_scope(self) -> anima_store::SummaryScope {
        anima_store::SummaryScope {
            character_id: self.character_id,
            universe_id: self.universe_id,
        }
    }
}

/// One-shot cancellation shared by the caller and one memory query.
///
/// Cancelling does not delete durable records. Start a new query with a new
/// token; an empty query explicitly reloads the selected journal scope.
#[derive(Clone, Debug)]
pub struct MemoryCancellation {
    signal: watch::Sender<bool>,
}

impl Default for MemoryCancellation {
    fn default() -> Self {
        let (signal, _) = watch::channel(false);
        Self { signal }
    }
}

impl MemoryCancellation {
    /// Stop an outstanding query without replacing its result with empty data.
    pub fn cancel(&self) {
        self.signal.send_replace(true);
    }

    fn check(&self) -> Result<(), MemoryError> {
        if *self.signal.borrow() {
            Err(MemoryError::Cancelled)
        } else {
            Ok(())
        }
    }

    async fn cancelled(&self) {
        let mut signal = self.signal.subscribe();
        loop {
            if *signal.borrow_and_update() {
                return;
            }
            if signal.changed().await.is_err() {
                return;
            }
        }
    }
}

/// Bounded journal results, with scan truncation distinct from no matches.
#[derive(Debug)]
pub struct JournalSearch {
    /// Authoritative stored values; embedding vectors are not loaded for views.
    pub entries: Vec<StoredJournalEntry>,
    /// The row/byte scan ceiling was reached before search completed.
    pub truncated: bool,
}

/// Source kinds understood by the existing core retrieval service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemorySource {
    /// Append-only journal entries.
    Journal,
    /// Daily summaries with an existing, current retrieval index entry.
    Summary,
}

impl MemorySource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Journal => "journal",
            Self::Summary => "summary",
        }
    }
}

/// Retrieval availability is independent of whether a search found records.
#[derive(Debug)]
pub enum RetrievalResult {
    /// No embedding backend was supplied; no provider is selected implicitly.
    Unavailable,
    /// The existing core retrieval ran successfully, possibly finding no rows.
    Available(Vec<RetrievedMemory>),
}

/// User-safe memory failures, never raw database, content, or provider errors.
#[derive(Debug, thiserror::Error)]
pub enum MemoryError {
    /// Runtime lifecycle or local persistence failure.
    #[error(transparent)]
    Runtime(#[from] crate::RuntimeError),
    /// A scope identifier exceeded its character limit.
    #[error("invalid memory scope")]
    InvalidScope,
    /// A row identifier is empty or exceeds its byte limit.
    #[error("invalid memory identifier")]
    InvalidId,
    /// Summary batches contain between one and one hundred rows.
    #[error("invalid summary batch size")]
    InvalidBatch,
    /// A summary was invalid; index identifies the row without echoing content.
    #[error("invalid summary at index {index}")]
    InvalidSummary {
        /// Zero-based position in the rejected batch.
        index: usize,
    },
    /// Blank journal content or an invalid caller-supplied vector.
    #[error("invalid journal entry")]
    InvalidJournal,
    /// Echo chips require a character owner.
    #[error("select a character for echo chips")]
    CharacterRequired,
    /// A write would overwrite or relabel another scope's record.
    #[error("memory belongs to another scope")]
    ForeignScope,
    /// Explicit cancellation, not a successful empty result.
    #[error("memory query cancelled")]
    Cancelled,
}

impl From<anyhow::Error> for MemoryError {
    fn from(error: anyhow::Error) -> Self {
        error
            .downcast::<Self>()
            .unwrap_or(Self::Runtime(crate::RuntimeError::Store))
    }
}

impl crate::RuntimeHandle {
    /// Append verbatim text and an optional precomputed vector atomically.
    ///
    /// No provider runs on append, and no update operation exists. Corrections
    /// are new entries. Deletion is the separate explicit user action below.
    pub async fn append_journal(
        &self,
        scope: MemoryScope,
        kind: JournalKind,
        content: String,
        embedding: Option<Vec<f32>>,
    ) -> Result<String, MemoryError> {
        if content.trim().is_empty()
            || embedding.as_ref().is_some_and(|vector| {
                vector.len() > MAX_EMBEDDING_DIM || vector.iter().any(|value| !value.is_finite())
            })
        {
            return Err(MemoryError::InvalidJournal);
        }
        self.write(move |services| {
            let journal = TextJournalService::new(services.core.db.clone());
            let scope = scope.journal_scope();
            let id = match embedding {
                Some(vector) => {
                    journal.append_with_embedding_scoped(kind, &content, vector, &scope)
                }
                None => journal.append_scoped(kind, &content, &scope),
            }?;
            services.publish(crate::AppEvent::MemoryChanged);
            Ok(id)
        })
        .await
    }

    /// Search one journal owner, filtering scope before the bounded scan.
    ///
    /// Query text is trimmed and lowercased for Unicode substring matching.
    /// Blank text explicitly lists that scope again; no previous hits survive
    /// in the runtime. The default result limit is 50, capped at 500.
    pub async fn search_journal(
        &self,
        scope: MemoryScope,
        query: &str,
        limit: Option<usize>,
        cancellation: MemoryCancellation,
    ) -> Result<JournalSearch, MemoryError> {
        let query = query.trim().to_lowercase();
        let limit = list_limit(limit);
        self.read(move |services| {
            cancellation.check()?;
            let result = services.core.db.with_connection(|conn| {
                let mut statement = conn.prepare(
                    "select length(cast(content as blob)), id, kind, content, created_at, updated_at, character_id, universe_id
                     from journal_entries
                     where character_id is ?1 and (?2 is null or universe_id = ?2)
                     order by created_at desc, rowid desc limit ?3",
                )?;
                let mut rows = statement.query(params![
                    scope.character_id,
                    scope.universe_id,
                    (JOURNAL_SCAN_ROWS + 1) as i64,
                ])?;
                let mut entries = Vec::new();
                let mut scanned = 0usize;
                let mut bytes = 0u64;
                let mut truncated = false;
                while let Some(row) = rows.next()? {
                    cancellation.check()?;
                    scanned += 1;
                    bytes = bytes.saturating_add(row.get::<_, u64>(0)?);
                    if scanned > JOURNAL_SCAN_ROWS || bytes > JOURNAL_SCAN_BYTES {
                        truncated = true;
                        break;
                    }
                    let content: String = row.get(3)?;
                    if !query.is_empty() && !content.to_lowercase().contains(&query) {
                        continue;
                    }
                    entries.push(StoredJournalEntry {
                        id: row.get(1)?,
                        kind: row.get(2)?,
                        content,
                        embedding: None,
                        created_at: row.get(4)?,
                        updated_at: row.get(5)?,
                        character_id: row.get(6)?,
                        universe_id: row.get(7)?,
                    });
                    if entries.len() == limit {
                        break;
                    }
                }
                Ok(JournalSearch { entries, truncated })
            })?;
            cancellation.check()?;
            Ok(result)
        })
        .await
    }

    /// Explicit user deletion of an exact-scope journal entry and its index.
    ///
    /// Missing or foreign IDs are misses and never delete an index belonging
    /// to another owner. Assistant tools/background loops remain append-only.
    pub async fn delete_journal(&self, scope: MemoryScope, id: &str) -> Result<bool, MemoryError> {
        let id = identifier(id)?;
        self.write(move |services| {
            let deleted = services.core.db.with_connection(|conn| {
                let tx = conn.unchecked_transaction()?;
                let deleted = tx.execute(
                    "delete from journal_entries where id = ?1 and character_id is ?2 and universe_id is ?3",
                    params![id, scope.character_id, scope.universe_id],
                )? > 0;
                if deleted {
                    tx.execute("delete from memory_embeddings where id = ?1 and kind = 'journal'", params![id])?;
                }
                tx.commit()?;
                Ok(deleted)
            })?;
            if deleted {
                services.publish(crate::AppEvent::MemoryChanged);
            }
            Ok(deleted)
        })
        .await
    }

    /// List daily summaries for a character plus legacy/global rows.
    ///
    /// A specified universe admits its matching and NULL-global rows, as in
    /// the existing summary repository. No character means NULL-character
    /// rows only, never an unfiltered cross-character scan. Ordering is newest
    /// day, creation time, then insertion order. Default 50; ceiling 500.
    pub async fn summaries(
        &self,
        scope: MemoryScope,
        limit: Option<usize>,
    ) -> Result<Vec<StoredSummary>, MemoryError> {
        let limit = list_limit(limit) as i64;
        self.read(move |services| {
            services.core.db.with_connection(|conn| {
                let mut statement = conn.prepare(
                    "select id, day, content, source_session_ids, token_estimate, created_at, character_id, universe_id
                     from summaries
                     where (character_id is null or character_id = ?1)
                       and (?2 is null or universe_id is null or universe_id = ?2)
                     order by day desc, created_at desc, rowid desc limit ?3",
                )?;
                let mut rows = statement.query(params![scope.character_id, scope.universe_id, limit])?;
                let mut summaries = Vec::new();
                while let Some(row) = rows.next()? {
                    let provenance: String = row.get(3)?;
                    summaries.push(StoredSummary {
                        id: row.get(0)?,
                        day: row.get(1)?,
                        content: row.get(2)?,
                        source_session_ids: serde_json::from_str(&provenance)?,
                        token_estimate: row.get(4)?,
                        created_at: row.get(5)?,
                        character_id: row.get(6)?,
                        universe_id: row.get(7)?,
                    });
                }
                Ok(summaries)
            }).map_err(MemoryError::from)
        })
        .await
    }

    /// Commit a validated, exact-owner batch atomically, keyed by row ID.
    ///
    /// Multiple summaries for one day remain distinct. Same-ID replacement
    /// never changes the owner. This stores supplied summaries, not generated
    /// content; it does not invent an embedding or a summarizer fallback.
    pub async fn upsert_summaries(
        &self,
        scope: MemoryScope,
        mut summaries: Vec<StoredSummary>,
    ) -> Result<usize, MemoryError> {
        if summaries.is_empty() || summaries.len() > MAX_BATCH {
            return Err(MemoryError::InvalidBatch);
        }
        for (index, summary) in summaries.iter_mut().enumerate() {
            normalize_summary(summary, &scope, index)?;
        }
        self.write(move |services| {
            services.core.db.with_connection(|conn| {
                let tx = conn.unchecked_transaction()?;
                for summary in &summaries {
                    require_owner(&tx, OwnedMemory::Summary, &summary.id, &scope)?;
                    invalidate_obsolete_summary_embedding(&tx, summary)?;
                    tx.execute(
                        "insert into summaries (id,day,content,source_session_ids,token_estimate,created_at,character_id,universe_id)
                         values (?1,?2,?3,?4,?5,?6,?7,?8)
                         on conflict(id) do update set day=excluded.day, content=excluded.content,
                         source_session_ids=excluded.source_session_ids, token_estimate=excluded.token_estimate,
                         created_at=excluded.created_at, character_id=excluded.character_id, universe_id=excluded.universe_id",
                        params![summary.id, summary.day, summary.content,
                            serde_json::to_string(&summary.source_session_ids)?, summary.token_estimate,
                            summary.created_at, summary.character_id, summary.universe_id],
                    )?;
                }
                tx.commit()?;
                Ok(())
            })?;
            services.publish(crate::AppEvent::MemoryChanged);
            Ok(summaries.len())
        })
        .await
    }

    /// Edit an exact-owner summary only while it still matches the displayed row.
    ///
    /// Returns the current row for an unchanged draft, the committed row for an
    /// edit, or `None` if the original changed or disappeared. Unlike a batch
    /// upsert, this never creates a row or normalizes imported metadata.
    pub async fn edit_summary(
        &self,
        scope: MemoryScope,
        mut original: StoredSummary,
        day: String,
        content: String,
    ) -> Result<Option<StoredSummary>, MemoryError> {
        self.write(move |services| {
            if original.character_id != scope.character_id || original.universe_id != scope.universe_id {
                return Err(MemoryError::ForeignScope);
            }
            if !valid_summary_day(&day) || !valid_summary_fields(&original.id, &content) {
                return Err(MemoryError::InvalidSummary { index: 0 });
            }
            let mut changed = false;
            let edited = services.core.db.with_connection(|conn| {
                let tx = conn.unchecked_transaction()?;
                if !summary_is_current(&tx, &original)? {
                    return Ok(None);
                }
                let content_changed = original.content != content;
                if !content_changed && original.day == day {
                    return Ok(Some(original));
                }
                original.day = day;
                let updated = if content_changed {
                    original.token_estimate = (content.chars().count() / 4) as i64;
                    original.content = content;
                    tx.execute(
                        "update summaries set day = ?2, content = ?3, token_estimate = ?4 where id = ?1",
                        params![original.id, original.day, original.content, original.token_estimate],
                    )?
                } else {
                    tx.execute("update summaries set day = ?2 where id = ?1", params![original.id, original.day])?
                };
                if updated == 0 {
                    return Ok(None);
                }
                if content_changed {
                    invalidate_obsolete_summary_embedding(&tx, &original)?;
                }
                tx.commit()?;
                changed = true;
                Ok(Some(original))
            })?;
            if changed {
                services.publish(crate::AppEvent::MemoryChanged);
            }
            Ok(edited)
        })
        .await
    }

    /// Delete the exact listed summary ID and its retrieval index for this owner.
    pub async fn delete_summary(&self, scope: MemoryScope, id: &str) -> Result<bool, MemoryError> {
        // Imported IDs can differ only by surrounding whitespace.
        if !valid_summary_id(id) {
            return Err(MemoryError::InvalidId);
        }
        let id = id.to_owned();
        self.write(move |services| {
            let deleted = services.core.db.with_connection(|conn| {
                let tx = conn.unchecked_transaction()?;
                let deleted = tx.execute(
                    "delete from summaries where id = ?1 and character_id is ?2 and universe_id is ?3",
                    params![id, scope.character_id, scope.universe_id],
                )? > 0;
                if deleted {
                    tx.execute("delete from memory_embeddings where id = 'summary:' || ?1 and kind = 'summary'", params![id])?;
                }
                tx.commit()?;
                Ok(deleted)
            })?;
            if deleted {
                services.publish(crate::AppEvent::MemoryChanged);
            }
            Ok(deleted)
        })
        .await
    }

    /// List a character's opaque echo chips using existing universe visibility.
    ///
    /// A specified universe admits NULL-global and equal-universe chips. With
    /// no universe filter all that character's chips are listed, newest first.
    pub async fn echo_chips(&self, scope: MemoryScope) -> Result<Vec<StoredEchoChip>, MemoryError> {
        self.read(move |services| {
            let character = scope
                .character_id
                .as_deref()
                .ok_or(MemoryError::CharacterRequired)?;
            EchoChipRepo::new(services.core.db.clone())
                .list_by_character_scoped(character, scope.universe_id.as_deref())
                .map_err(MemoryError::from)
        })
        .await
    }

    /// Store a manually supplied opaque chip without synthesizing content.
    ///
    /// Zero creation time is stamped by the store. Reusing an ID can replace
    /// its payload, but cannot take another character/universe's chip.
    pub async fn upsert_echo_chip(
        &self,
        scope: MemoryScope,
        mut chip: StoredEchoChip,
    ) -> Result<(), MemoryError> {
        let character = scope
            .character_id
            .as_deref()
            .ok_or(MemoryError::CharacterRequired)?;
        chip.id = identifier(&chip.id)?;
        let owner = MemoryScope::new(Some(&chip.character_id), chip.universe_id.as_deref())?;
        if owner != scope {
            return Err(MemoryError::ForeignScope);
        }
        chip.character_id = character.to_owned();
        chip.universe_id = scope.universe_id.clone();
        self.write(move |services| {
            // Keep the ownership check and replacement under one database
            // transaction, not a read-then-write across independent locks.
            services.core.db.with_connection(|conn| {
                let tx = conn.unchecked_transaction()?;
                require_owner(&tx, OwnedMemory::Echo, &chip.id, &scope)?;
                let created_at = if chip.created_at > 0 { chip.created_at } else { now_ms() };
                tx.execute(
                    "insert into echo_chips (id,character_id,chip_json,created_at,universe_id) values (?1,?2,?3,?4,?5)
                     on conflict(id) do update set character_id=excluded.character_id, chip_json=excluded.chip_json,
                     created_at=excluded.created_at, universe_id=excluded.universe_id",
                    params![chip.id, chip.character_id, chip.chip_json, created_at, chip.universe_id],
                )?;
                tx.commit()?;
                Ok(())
            })?;
            services.publish(crate::AppEvent::MemoryChanged);
            Ok(())
        })
        .await
    }

    /// Explicitly delete one exact-owner echo chip; foreign IDs are misses.
    pub async fn delete_echo_chip(
        &self,
        scope: MemoryScope,
        id: &str,
    ) -> Result<bool, MemoryError> {
        if scope.character_id.is_none() {
            return Err(MemoryError::CharacterRequired);
        }
        let id = identifier(id)?;
        self.write(move |services| {
            let deleted = services.core.db.with_connection(|conn| {
                Ok(conn.execute(
                    "delete from echo_chips where id = ?1 and character_id is ?2 and universe_id is ?3",
                    params![id, scope.character_id, scope.universe_id],
                )? > 0)
            })?;
            if deleted {
                services.publish(crate::AppEvent::MemoryChanged);
            }
            Ok(deleted)
        })
        .await
    }

    /// Run existing core retrieval with an explicitly supplied embedding seam.
    ///
    /// No backend is an unavailable result, not an empty library or a reason
    /// to select a model. With a backend, core owns hybrid scoring and its
    /// existing lexical degradation on embedding failure. Core prompt scope
    /// admits only equal/global dimensions, including NULL-only when absent.
    /// Cancellation drops the provider future; queries never write memory.
    pub async fn retrieve_memories(
        &self,
        scope: MemoryScope,
        query: &str,
        kind: Option<MemorySource>,
        limit: usize,
        backend: Option<Arc<dyn Embedder>>,
        cancellation: MemoryCancellation,
    ) -> Result<RetrievalResult, MemoryError> {
        // Core already moves its SQLite candidate read to a blocking worker.
        // Retain this counted permit throughout the asynchronous provider call
        // so shutdown cannot release the profile while retrieval still runs.
        let operation = self.acquire()?;
        cancellation.check()?;
        let Some(backend) = backend else {
            return Ok(RetrievalResult::Unavailable);
        };
        let retrieval = MemoryRetrieval::new(operation.core.db.clone(), backend);
        let scope = scope.prompt_scope();
        let result = tokio::select! {
            biased;
            _ = cancellation.cancelled() => Err(MemoryError::Cancelled),
            result = retrieval.search_scoped(query, kind.map(MemorySource::as_str), limit.min(MAX_LIST), &scope) => {
                result.map(RetrievalResult::Available).map_err(MemoryError::from)
            }
        };
        cancellation.check()?;
        drop(operation);
        result
    }
}

fn list_limit(limit: Option<usize>) -> usize {
    limit.unwrap_or(50).clamp(1, MAX_LIST)
}

fn identifier(id: &str) -> Result<String, MemoryError> {
    let id = id.trim();
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(MemoryError::InvalidId);
    }
    Ok(id.to_owned())
}

fn valid_summary_id(id: &str) -> bool {
    id.len() <= MAX_ID_BYTES && !id.trim().is_empty()
}

fn valid_summary_fields(id: &str, content: &str) -> bool {
    valid_summary_id(id) && content.len() <= MAX_SUMMARY_BYTES && !content.trim().is_empty()
}

// Batch import accepts a formatted key; manual entry also requires a real date.
fn summary_day_format(day: &str) -> bool {
    day.len() == 10
        && day.bytes().enumerate().all(|(i, byte)| match i {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

/// Whether a manual daily summary has a valid `YYYY-MM-DD` calendar day.
pub fn valid_summary_day(value: &str) -> bool {
    if !summary_day_format(value) {
        return false;
    }
    let year = value[..4].parse::<u32>().unwrap_or(0);
    let month = value[5..7].parse::<u32>().unwrap_or(0);
    let day = value[8..].parse::<u32>().unwrap_or(0);
    let maximum = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) => {
            29
        }
        2 => 28,
        _ => 0,
    };
    year != 0 && day != 0 && day <= maximum
}

fn normalize_summary(
    summary: &mut StoredSummary,
    scope: &MemoryScope,
    index: usize,
) -> Result<(), MemoryError> {
    let invalid = || MemoryError::InvalidSummary { index };
    let id = summary.id.trim();
    let day = summary.day.trim();
    if !valid_summary_fields(id, &summary.content) || !summary_day_format(day) {
        return Err(invalid());
    }
    let owner = MemoryScope::new(
        summary.character_id.as_deref(),
        summary.universe_id.as_deref(),
    )
    .map_err(|_| invalid())?;
    if &owner != scope {
        return Err(MemoryError::ForeignScope);
    }
    if summary.id.len() != id.len() {
        summary.id = id.to_owned();
    }
    if summary.day.len() != day.len() {
        summary.day = day.to_owned();
    }
    summary.character_id = owner.character_id;
    summary.universe_id = owner.universe_id;
    summary.token_estimate = summary.token_estimate.max(0);
    summary.source_session_ids.truncate(MAX_SOURCE_SESSIONS);
    Ok(())
}

fn summary_is_current(
    tx: &rusqlite::Transaction<'_>,
    original: &StoredSummary,
) -> anyhow::Result<bool> {
    // Match the scalar fields in SQLite without copying the body. Imported
    // provenance can have different JSON spacing/escapes for the same IDs.
    let mut statement = tx.prepare(
        "select source_session_ids from summaries
         where id = ?1 and character_id is ?2 and universe_id is ?3
           and day = ?4 and content = ?5 and token_estimate = ?6 and created_at = ?7",
    )?;
    let mut rows = statement.query(params![
        original.id,
        original.character_id,
        original.universe_id,
        original.day,
        original.content,
        original.token_estimate,
        original.created_at,
    ])?;
    let Some(row) = rows.next()? else {
        return Ok(false);
    };
    let sources: Vec<String> = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
    Ok(sources == original.source_session_ids)
}

fn invalidate_obsolete_summary_embedding(
    tx: &rusqlite::Transaction<'_>,
    summary: &StoredSummary,
) -> rusqlite::Result<()> {
    // A precomputed vector belongs to its exact text, not the calendar day.
    tx.execute(
        "delete from memory_embeddings where kind = 'summary' and id = 'summary:' || ?1 and content <> ?2",
        params![summary.id, summary.content],
    )?;
    Ok(())
}

#[derive(Clone, Copy)]
enum OwnedMemory {
    Summary,
    Echo,
}

fn require_owner(
    conn: &rusqlite::Connection,
    table: OwnedMemory,
    id: &str,
    scope: &MemoryScope,
) -> anyhow::Result<()> {
    let query = match table {
        OwnedMemory::Summary => {
            "select exists(select 1 from summaries where id = ?1 and not (character_id is ?2 and universe_id is ?3))"
        }
        OwnedMemory::Echo => {
            "select exists(select 1 from echo_chips where id = ?1 and not (character_id is ?2 and universe_id is ?3))"
        }
    };
    let foreign: bool = conn.query_row(
        query,
        params![id, scope.character_id, scope.universe_id],
        |row| row.get(0),
    )?;
    if foreign {
        return Err(MemoryError::ForeignScope.into());
    }
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}
