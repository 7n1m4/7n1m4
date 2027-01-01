// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! AIRI SQLite persistence layer.
//!
//! `Mutex<Connection>` wrapper around `rusqlite` with WAL mode, migrations via
//! `PRAGMA user_version`, and typed repositories for settings, providers, cards,
//! sessions, messages, daily summaries, and the append-only journal.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OptionalExtension};

/// Re-exported for callers that write rows inside a shared transaction.
pub use rusqlite::params;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// Current database schema version (user_version).
/// v2: lane ① (p7-memory-journal) — summaries/journal tables.
/// v3: lane ② (p7-retrieval) — `memory_embeddings` retrieval index.
/// v4: wave ④ (p9-data-vault) — `scrub_runs` optimization log.
/// v5: drop day-keyed summary embeddings (collided across summaries per day).
/// v6: local card metadata (liked/bookmarked flags owned by the daemon).
/// v7: character card documents (`cards`).
/// v8: journal entries gain nullable `character_id`/`universe_id` scoping columns.
/// v9: additive instance columns on `providers`; `dating_sim_state` + `echo_chips`.
/// v10: wave-6 `stickers` (daemon-owned sticker bytes).
/// v11: summaries gain nullable `character_id`/`universe_id` scoping columns.
/// v12: stickers gain nullable `label`/`character_id`/`mime_type` columns.
/// v13: echo_chips gain nullable `universe_id` scoping column (artifact
/// retagging on universe switch, T3-5b :56).
/// v14: ordered message and memory scans without sorting payloads.
/// v15: rebuild `providers` with composite `primary key (id, instance_id)` so
/// named instances coexist cleanly alongside the default `""` instance.
pub const SCHEMA_VERSION: i32 = 15;

/// Thread-safe SQLite database handle.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    /// Open or create the database at a specific file path.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
                | rusqlite::OpenFlags::SQLITE_OPEN_URI
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
                | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .with_context(|| format!("failed to open database {}", path.display()))?;
        // Concurrent openers (multi-process tests, second instance) race on the
        // WAL lock: `busy_timeout` makes SQLite retry instead of failing with
        // `database is locked`.
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .context("failed to set SQLite busy timeout")?;
        let current: i32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .context("failed to read SQLite schema version")?;
        if !(0..=SCHEMA_VERSION).contains(&current) {
            bail!(
                "unsupported SQLite schema version {current}; expected 0 through {SCHEMA_VERSION}"
            );
        }
        conn.pragma_update(None, "journal_mode", "WAL")
            .context("failed to enable WAL mode")?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .context("failed to enable foreign keys")?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate(current)?;
        Ok(db)
    }

    fn migrate(&self, current: i32) -> Result<()> {
        let conn = self.conn.lock().expect("database mutex poisoned");
        if current >= SCHEMA_VERSION {
            return Ok(());
        }

        let tx = conn.unchecked_transaction()?;
        if current < 1 {
            tx.execute_batch(
                r#"
                create table if not exists settings (
                    key text primary key,
                    value text not null,
                    updated_at integer not null
                );
                create table if not exists providers (
                    id text primary key,
                    kind text not null,
                    config text not null,
                    enabled integer not null default 1,
                    updated_at integer not null
                );
                create table if not exists sessions (
                    id text primary key,
                    title text not null default '',
                    created_at integer not null,
                    updated_at integer not null,
                    metadata text not null default '{}'
                );
                create table if not exists messages (
                    id text primary key,
                    session_id text not null references sessions(id) on delete cascade,
                    role text not null,
                    content text not null,
                    created_at integer not null,
                    metadata text not null default '{}'
                );
                create index if not exists idx_messages_session_id on messages(session_id);
                create index if not exists idx_messages_created_at on messages(created_at);
                "#,
            )?;
        }
        if current < 2 {
            tx.execute_batch(
                r#"
                create table if not exists summaries (
                    id text primary key,
                    day text not null,
                    content text not null,
                    source_session_ids text not null default '[]',
                    token_estimate integer not null default 0,
                    created_at integer not null
                );
                create index if not exists idx_summaries_day on summaries(day);
                create table if not exists journal_entries (
                    id text primary key,
                    kind text not null default 'note',
                    content text not null,
                    embedding text,
                    created_at integer not null,
                    updated_at integer not null,
                    character_id text,
                    universe_id text
                );
                create index if not exists idx_journal_created on journal_entries(created_at);
                "#,
            )?;
        }
        if current < 3 {
            tx.execute_batch(
                r#"
                create table if not exists memory_embeddings (
                    id text primary key,
                    kind text not null,
                    content text not null,
                    vector text not null,
                    created_at integer not null
                );
                create index if not exists idx_mem_emb_kind on memory_embeddings(kind);
                "#,
            )?;
        }
        if current < 4 {
            tx.execute_batch(
                r#"
                create table if not exists scrub_runs (
                    id text primary key,
                    started_at integer not null,
                    sessions_scanned integer not null default 0,
                    images_extracted integer not null default 0,
                    bytes_extracted integer not null default 0,
                    backup_path text
                );
                create index if not exists idx_scrub_runs_started on scrub_runs(started_at);
                "#,
            )?;
        }
        if current < 5 {
            // Old builds keyed summary embeddings by day; multiple summaries
            // on one day collided. Drop them so backfill re-embeds under
            // `summaries.id`, leaving no stale duplicates in retrieval.
            tx.execute_batch(
                "delete from memory_embeddings
                 where kind = 'summary'
                   and id in (select 'summary:' || day from summaries);",
            )?;
        }
        if current < 6 {
            // Local card metadata owned by the daemon. There is exactly one
            // row per card; an absent row means both flags are false.
            //
            // Beta builds may have created a differently-shaped table at this
            // version. Validate the actual columns before trusting
            // `IF NOT EXISTS`: create the canonical table when missing, and
            // rebuild it (preserving usable flags) when the shape is wrong.
            let table_exists: bool = tx.query_row(
                "select exists(select 1 from sqlite_master where type = 'table' and name = 'card_metadata')",
                [],
                |row| row.get::<_, i32>(0).map(|v| v != 0),
            )?;
            let mut columns = Vec::new();
            if table_exists {
                let mut stmt = tx.prepare("pragma table_info(card_metadata)")?;
                // Column name and declared type both matter: a beta table
                // with a `liked` TEXT column passed the old name-only check,
                // then rewrote flags via SQLite's lossy text→integer cast.
                let rows = stmt.query_map([], |row| {
                    Ok((
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?.to_ascii_lowercase(),
                    ))
                })?;
                for column in rows {
                    columns.push(column?);
                }
            }
            let canonical = [
                ("card_id", "text"),
                ("liked", "integer"),
                ("bookmarked", "integer"),
                ("updated_at", "integer"),
            ];
            let shape_ok = table_exists
                && columns.len() == canonical.len()
                && columns
                    .iter()
                    .all(|c| canonical.iter().any(|(n, t)| n == &c.0 && t == &c.1));
            if !shape_ok {
                if table_exists {
                    tx.execute_batch("alter table card_metadata rename to card_metadata_legacy;")?;
                }
                tx.execute_batch(
                    r#"
                    create table card_metadata (
                        card_id text primary key,
                        liked integer not null default 0,
                        bookmarked integer not null default 0,
                        updated_at integer not null
                    );
                    "#,
                )?;
                if table_exists {
                    // Copy rows whenever the legacy table can identify a card
                    // and holds at least one flag; a beta table with only
                    // `updated_at` still keeps its timestamps, and a table
                    // with unrelated columns is dropped. Missing columns are
                    // defaulted instead of dropping otherwise-usable rows.
                    let has_card_id = columns.iter().any(|c| c.0 == "card_id");
                    let has_liked = columns.iter().any(|c| c.0 == "liked");
                    let has_bookmarked = columns.iter().any(|c| c.0 == "bookmarked");
                    let has_updated_at = columns.iter().any(|c| c.0 == "updated_at");
                    if has_card_id && (has_liked || has_bookmarked) {
                        // Beta builds declared the flags as TEXT; cast safely
                        // so a non-numeric legacy value becomes false instead
                        // of aborting the migration or poisoning reads.
                        let liked_expr = if has_liked {
                            "case when typeof(liked) = 'integer' then liked else 0 end"
                        } else {
                            "0"
                        };
                        let bookmarked_expr = if has_bookmarked {
                            "case when typeof(bookmarked) = 'integer' then bookmarked else 0 end"
                        } else {
                            "0"
                        };
                        let updated_expr = if has_updated_at {
                            "coalesce(updated_at, 0)"
                        } else {
                            "0"
                        };
                        tx.execute_batch(&format!(
                            "insert into card_metadata (card_id, liked, bookmarked, updated_at)
                             select card_id, {liked_expr}, {bookmarked_expr}, {updated_expr}
                             from card_metadata_legacy;
                             drop table card_metadata_legacy;",
                        ))?;
                    } else {
                        tx.execute_batch("drop table card_metadata_legacy;")?;
                    }
                }
            }
        }
        if current < 7 {
            // Cards authored locally in the daemon. The document column stores
            // the AiriCard JSON verbatim for full fidelity (so nothing is lost
            // on round-trip), while `name` is a denormalized copy for listing.
            tx.execute_batch(
                r#"
                create table if not exists cards (
                    id text primary key,
                    name text not null,
                    document text not null,
                    created_at integer not null,
                    updated_at integer not null
                );
                create index if not exists idx_cards_updated_at on cards(updated_at);
                "#,
            )?;
        }
        if current < 8 {
            // Add nullable character/universe scoping columns to journal_entries.
            // Existing rows keep NULLs (no backfill, no data loss). Guard against
            // a missing table or pre-existing columns so a re-run is safe.
            let table_exists: bool = tx.query_row(
                "select exists(select 1 from sqlite_master where type = 'table' and name = 'journal_entries')",
                [],
                |row| row.get::<_, i32>(0).map(|v| v != 0),
            )?;
            if table_exists {
                let mut cols: Vec<String> = Vec::new();
                let mut stmt = tx.prepare("pragma table_info(journal_entries)")?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
                for c in rows {
                    cols.push(c?);
                }
                if !cols.iter().any(|c| c == "character_id") {
                    tx.execute_batch("alter table journal_entries add column character_id text;")?;
                }
                if !cols.iter().any(|c| c == "universe_id") {
                    tx.execute_batch("alter table journal_entries add column universe_id text;")?;
                }
            }
        }
        if current < 9 {
            // Additive instance columns on `providers`.
            let table_exists: bool = tx.query_row(
                "select exists(select 1 from sqlite_master where type = 'table' and name = 'providers')",
                [],
                |row| row.get::<_, i32>(0).map(|v| v != 0),
            )?;
            if table_exists {
                let mut cols: Vec<String> = Vec::new();
                let mut stmt = tx.prepare("pragma table_info(providers)")?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
                for c in rows {
                    cols.push(c?);
                }
                if !cols.iter().any(|c| c == "instance_id") {
                    tx.execute_batch(
                        "alter table providers add column instance_id text not null default '';",
                    )?;
                }
                if !cols.iter().any(|c| c == "label") {
                    tx.execute_batch(
                        "alter table providers add column label text not null default '';",
                    )?;
                }
                if !cols.iter().any(|c| c == "is_primary") {
                    tx.execute_batch(
                        "alter table providers add column is_primary integer not null default 0;",
                    )?;
                }
            }
            // Dating sim state (key/value, JSON-opaque values).
            tx.execute_batch(
                r#"
                create table if not exists dating_sim_state (
                    key text primary key,
                    value text not null
                );
                "#,
            )?;
            // Echo chips.
            tx.execute_batch(
                r#"
                create table if not exists echo_chips (
                    id text primary key,
                    character_id text not null default '',
                    chip_json text not null,
                    created_at integer not null default 0,
                    universe_id text
                );
                create index if not exists idx_echo_chips_character on echo_chips(character_id);
                "#,
            )?;
        }
        if current < 10 {
            // Wave-6 stickers: daemon owns the bytes (BLOB); clients cross
            // the wire with base64 at the API boundary only.
            tx.execute_batch(
                r#"
                create table if not exists stickers (
                    id text primary key,
                    name text not null default '',
                    data blob not null,
                    created_at integer not null default 0,
                    updated_at integer not null default 0
                );
                "#,
            )?;
        }
        if current < 11 {
            // Add nullable character/universe scoping columns to summaries
            // (journal-v8 precedent, R-047). Existing rows keep NULLs
            // (legacy/global, readable by every scope). Guarded so a re-run
            // is safe.
            let table_exists: bool = tx.query_row(
                "select exists(select 1 from sqlite_master where type = 'table' and name = 'summaries')",
                [],
                |row| row.get::<_, i32>(0).map(|v| v != 0),
            )?;
            if table_exists {
                let mut cols: Vec<String> = Vec::new();
                let mut stmt = tx.prepare("pragma table_info(summaries)")?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
                for c in rows {
                    cols.push(c?);
                }
                if !cols.iter().any(|c| c == "character_id") {
                    tx.execute_batch("alter table summaries add column character_id text;")?;
                }
                if !cols.iter().any(|c| c == "universe_id") {
                    tx.execute_batch("alter table summaries add column universe_id text;")?;
                }
            }
        }
        if current < 12 {
            // Add nullable label/character/mime metadata columns to stickers
            // (summaries-v11 precedent). Existing rows keep NULLs
            // (legacy/global, readable by every scope). Guarded so a re-run
            // is safe.
            let table_exists: bool = tx.query_row(
                "select exists(select 1 from sqlite_master where type = 'table' and name = 'stickers')",
                [],
                |row| row.get::<_, i32>(0).map(|v| v != 0),
            )?;
            if table_exists {
                let mut cols: Vec<String> = Vec::new();
                let mut stmt = tx.prepare("pragma table_info(stickers)")?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
                for c in rows {
                    cols.push(c?);
                }
                if !cols.iter().any(|c| c == "label") {
                    tx.execute_batch("alter table stickers add column label text;")?;
                }
                if !cols.iter().any(|c| c == "character_id") {
                    tx.execute_batch("alter table stickers add column character_id text;")?;
                }
                if !cols.iter().any(|c| c == "mime_type") {
                    tx.execute_batch("alter table stickers add column mime_type text;")?;
                }
            }
        }
        if current < 13 {
            // Add nullable universe scoping column to echo_chips
            // (journal-v8/summaries-v11 precedent, T3-5b :56 retagging).
            // Existing rows keep NULLs (legacy/global). Guarded so a
            // re-run is safe.
            let table_exists: bool = tx.query_row(
                "select exists(select 1 from sqlite_master where type = 'table' and name = 'echo_chips')",
                [],
                |row| row.get::<_, i32>(0).map(|v| v != 0),
            )?;
            if table_exists {
                let mut cols: Vec<String> = Vec::new();
                let mut stmt = tx.prepare("pragma table_info(echo_chips)")?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
                for c in rows {
                    cols.push(c?);
                }
                if !cols.iter().any(|c| c == "universe_id") {
                    tx.execute_batch("alter table echo_chips add column universe_id text;")?;
                }
            }
        }
        if current < 14 {
            // Some legacy databases contain only a subset of the tables.
            let has_table = |name: &str| {
                tx.query_row(
                    "select exists(select 1 from sqlite_master where type = 'table' and name = ?1)",
                    [name],
                    |row| row.get::<_, bool>(0),
                )
            };
            if has_table("messages")? {
                tx.execute_batch(
                    "create index if not exists idx_messages_session_created
                     on messages(session_id, created_at);
                     drop index if exists idx_messages_session_id;",
                )?;
            }
            if has_table("memory_embeddings")? {
                tx.execute_batch(
                    "create index if not exists idx_mem_emb_created on memory_embeddings(created_at);",
                )?;
            }
        }
        if current < 15 {
            // Rebuild `providers` with composite `primary key (id, instance_id)`
            // so named instances coexist alongside the default `""` instance.
            // Guarded on `pragma table_info(providers)` so re-runs are idempotent.
            let table_exists: bool = tx.query_row(
                "select exists(select 1 from sqlite_master where type = 'table' and name = 'providers')",
                [],
                |row| row.get::<_, i32>(0).map(|v| v != 0),
            )?;
            if table_exists {
                let mut pk_cols: Vec<(String, i32)> = Vec::new();
                let mut col_names: Vec<String> = Vec::new();
                {
                    let mut stmt = tx.prepare("pragma table_info(providers)")?;
                    let rows = stmt.query_map([], |row| {
                        Ok((row.get::<_, String>(1)?, row.get::<_, i32>(5)?))
                    })?;
                    for r in rows {
                        let (name, pk) = r?;
                        col_names.push(name.clone());
                        if pk > 0 {
                            pk_cols.push((name, pk));
                        }
                    }
                }
                pk_cols.sort_by_key(|(_, pk)| *pk);
                let pk_names: Vec<&str> = pk_cols.iter().map(|(n, _)| n.as_str()).collect();
                if pk_names != ["id", "instance_id"] {
                    let instance_expr = if col_names.iter().any(|c| c == "instance_id") {
                        "coalesce(instance_id, '')"
                    } else {
                        "''"
                    };
                    let label_expr = if col_names.iter().any(|c| c == "label") {
                        "coalesce(label, '')"
                    } else {
                        "''"
                    };
                    let primary_expr = if col_names.iter().any(|c| c == "is_primary") {
                        "coalesce(is_primary, 0)"
                    } else {
                        "0"
                    };
                    tx.execute_batch(&format!(
                        "alter table providers rename to providers_legacy_v15;
                         create table providers (
                             id text not null,
                             kind text not null,
                             config text not null,
                             enabled integer not null default 1,
                             updated_at integer not null,
                             instance_id text not null default '',
                             label text not null default '',
                             is_primary integer not null default 0,
                             primary key (id, instance_id)
                         );
                         insert into providers (id, kind, config, enabled, updated_at, instance_id, label, is_primary)
                         select id, kind, config, enabled, updated_at, {instance_expr}, {label_expr}, {primary_expr}
                         from providers_legacy_v15;
                         drop table providers_legacy_v15;"
                    ))?;
                }
            }
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        Ok(())
    }

    /// Access the inner connection under the mutex.
    pub fn with_connection<F, R>(&self, f: F) -> Result<R>
    where
        F: FnOnce(&Connection) -> Result<R>,
    {
        let conn = self.conn.lock().expect("database mutex poisoned");
        f(&conn)
    }

    /// Insert a card and upsert one settings row in a single transaction.
    ///
    /// Either both writes commit or neither does: a failure of the settings
    /// upsert (including a stale `updated_at` guard) rolls back the card
    /// insert, so callers cannot strand an orphan card beside a missing
    /// settings flag. `setting_value` is the already-serialized JSON blob.
    pub fn create_card_and_set_setting(
        &self,
        card_id: &str,
        document: &str,
        name: &str,
        setting_key: &str,
        setting_value: &str,
    ) -> Result<StoredCard> {
        let ts = now_ms();
        let card = StoredCard {
            id: card_id.to_string(),
            name: name.to_string(),
            document: document.to_string(),
            created_at: ts,
            updated_at: ts,
        };
        self.with_connection(|conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "insert into cards (id, name, document, created_at, updated_at) values (?1, ?2, ?3, ?4, ?5)",
                params![card.id, card.name, card.document, card.created_at, card.updated_at],
            )?;
            let affected = tx.execute(
                "insert into settings (key, value, updated_at) values (?1, ?2, ?3)
                 on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at
                 where excluded.updated_at >= settings.updated_at",
                params![setting_key, setting_value, ts],
            )?;
            anyhow::ensure!(
                affected > 0,
                "setting `{setting_key}` was not written: a newer value already exists"
            );
            tx.commit()?;
            Ok(card)
        })
    }
}

/// Artifact rows moved by [`retag_universe`], per table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetaggedArtifacts {
    /// `journal_entries` rows retagged.
    pub journal_entries: usize,
    /// `summaries` rows retagged.
    pub summaries: usize,
    /// `echo_chips` rows retagged.
    pub echo_chips: usize,
}

/// Retag every universe-scoped artifact row from `from_id` to `to_id`
/// (T3-5b :56): `journal_entries`, `summaries`, and `echo_chips` rows whose
/// `universe_id` equals `from_id` are moved to `to_id`, one statement per
/// table. Only the scoping column is touched — journal content and
/// timestamps stay untouched, preserving the append-only invariant
/// (`updated_at == created_at`). Rows in other universes and NULL-scoped
/// (legacy/global, R-047) rows are untouched, so a re-run matches nothing
/// and is a no-op success.
///
/// Executes on the caller's connection without opening a transaction of its
/// own, so it composes inside the caller's transaction (the
/// `sessions.universe.set` handler runs it in the session-metadata
/// transaction). Wrap in a transaction for standalone atomicity.
pub fn retag_universe(conn: &Connection, from_id: &str, to_id: &str) -> Result<RetaggedArtifacts> {
    if from_id == to_id {
        return Ok(RetaggedArtifacts::default());
    }
    let journal_entries = conn.execute(
        "update journal_entries set universe_id = ?2 where universe_id = ?1",
        params![from_id, to_id],
    )?;
    let summaries = conn.execute(
        "update summaries set universe_id = ?2 where universe_id = ?1",
        params![from_id, to_id],
    )?;
    let echo_chips = conn.execute(
        "update echo_chips set universe_id = ?2 where universe_id = ?1",
        params![from_id, to_id],
    )?;
    Ok(RetaggedArtifacts {
        journal_entries,
        summaries,
        echo_chips,
    })
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// Escape `LIKE` metacharacters so a query string matches literally.
///
/// Paired with `LIKE ... ESCAPE '\'` in SQL. `%` and `_` are wildcards and
/// `\` is the escape character itself.
fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("\\%"),
            '_' => out.push_str("\\_"),
            _ => out.push(ch),
        }
    }
    out
}

// ============================================================================
// Settings
// ============================================================================

/// Typed key-value settings repository.
#[derive(Clone)]
pub struct SettingsRepo {
    db: Database,
}

impl SettingsRepo {
    /// Create a settings repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Get a setting by key.
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let value: Option<String> = conn
            .query_row(
                "select value from settings where key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        match value {
            Some(v) => Ok(Some(serde_json::from_str(&v)?)),
            None => Ok(None),
        }
    }

    /// Get a setting together with its `updated_at` stamp in one read.
    ///
    /// Both columns come from a single query, so a concurrent writer cannot
    /// land between reading the value and reading the stamp: the pair is a
    /// consistent snapshot suitable for a later [`Self::set_if_unchanged`]
    /// compare-and-swap.
    pub fn get_with_updated_at<T: DeserializeOwned>(&self, key: &str) -> Result<Option<(T, i64)>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let row: Option<(String, i64)> = conn
            .query_row(
                "select value, updated_at from settings where key = ?1",
                params![key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match row {
            Some((value, updated_at)) => Ok(Some((serde_json::from_str(&value)?, updated_at))),
            None => Ok(None),
        }
    }

    /// Set a setting value.
    ///
    /// A write older than the stored row's `updated_at` is rejected with an
    /// error instead of being silently skipped: two processes can hold the
    /// same `airi.sqlite` open and the slower writer must not revert the other
    /// one's value, but the caller must learn that nothing was written.
    /// Same millisecond is last-writer-wins.
    pub fn set<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let json = serde_json::to_string(value)?;
        let ts = now_ms();
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let affected = conn.execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, ?3)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at
             where excluded.updated_at >= settings.updated_at",
            params![key, json, ts],
        )?;
        anyhow::ensure!(
            affected > 0,
            "setting `{key}` was not written: a newer value already exists"
        );
        Ok(())
    }

    /// Write a setting only while its stored `updated_at` still matches a
    /// snapshot obtained from [`Self::get_with_updated_at`].
    ///
    /// The comparison and the write are a single atomic upsert, so a stale
    /// writer fails loudly instead of reverting a newer concurrent value (a
    /// guard inside SQLite, not just this process's mutex). The new stamp is
    /// forced strictly past `expected_updated_at` so two consecutive CAS
    /// writes cannot collide on the same millisecond or reuse a future stamp.
    pub fn set_if_unchanged<T: Serialize>(
        &self,
        key: &str,
        value: &T,
        expected_updated_at: i64,
    ) -> Result<()> {
        let json = serde_json::to_string(value)?;
        let ts = now_ms().max(expected_updated_at.saturating_add(1));
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let affected = conn.execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, ?3)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at
             where settings.updated_at = ?4",
            params![key, json, ts, expected_updated_at],
        )?;
        anyhow::ensure!(
            affected > 0,
            "setting `{key}` was not written: stale snapshot (expected updated_at = {expected_updated_at})"
        );
        Ok(())
    }

    /// Delete a setting.
    pub fn delete(&self, key: &str) -> Result<bool> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n = conn.execute("delete from settings where key = ?1", params![key])?;
        Ok(n > 0)
    }

    /// List all keys with an optional prefix.
    ///
    /// LIKE metacharacters (`\`, `%`, `_`) in `prefix` are escaped so the
    /// prefix matches literally; the pattern is bound as a parameter.
    pub fn list_keys(&self, prefix: Option<&str>) -> Result<Vec<String>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        if let Some(prefix) = prefix {
            let escaped = escape_like(prefix);
            let mut stmt = conn
                .prepare("select key from settings where key like ?1 escape '\\' order by key")?;
            let rows = stmt.query_map(params![format!("{escaped}%")], |row| row.get(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(Into::into)
        } else {
            let mut stmt = conn.prepare("select key from settings order by key")?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(Into::into)
        }
    }
}

// ============================================================================
// Providers
// ============================================================================

/// Provider kind tag stored in DB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    /// OpenAI-compatible HTTP API.
    OpenAiCompatible,
    /// Anthropic Messages API.
    Anthropic,
    /// Google Gemini API.
    GoogleGemini,
    /// AWS Bedrock.
    AwsBedrock,
    /// Local server (Ollama/LM Studio/etc).
    LocalServer,
}

/// Stored provider record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredProvider {
    /// Provider id.
    pub id: String,
    /// Provider kind.
    pub kind: ProviderKind,
    /// JSON configuration blob (typed at higher layers later).
    pub config: serde_json::Value,
    /// Whether enabled.
    pub enabled: bool,
    /// Last update timestamp (ms).
    pub updated_at: i64,
    /// Instance id within a provider (`""` = default instance).
    #[serde(default)]
    pub instance_id: String,
    /// Human-readable label for this instance.
    #[serde(default)]
    pub label: String,
    /// Whether this instance is the primary one for its provider id.
    #[serde(default)]
    pub is_primary: bool,
}

/// Provider repository.
#[derive(Clone)]
pub struct ProviderRepo {
    db: Database,
}

impl ProviderRepo {
    /// Create provider repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// List providers, newest first.
    pub fn list(&self) -> Result<Vec<StoredProvider>> {
        self.db.with_connection(Self::list_on)
    }

    /// List providers newest first within the caller's snapshot.
    pub fn list_on(conn: &Connection) -> Result<Vec<StoredProvider>> {
        let mut stmt = conn.prepare(
            "select id, kind, config, enabled, updated_at, instance_id, label, is_primary from providers order by updated_at desc",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(ProviderRow {
                id: row.get(0)?,
                kind: row.get(1)?,
                config: row.get(2)?,
                enabled: row.get::<_, i64>(3)?,
                updated_at: row.get(4)?,
                instance_id: row.get(5)?,
                label: row.get(6)?,
                is_primary: row.get::<_, i64>(7)?,
            })
        })?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_provider))
            .collect()
    }

    /// Get a provider by id (prefers the primary instance, then default `""`, then newest).
    pub fn get(&self, id: &str) -> Result<Option<StoredProvider>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let row = conn
            .query_row(
                "select id, kind, config, enabled, updated_at, instance_id, label, is_primary
                 from providers
                 where id = ?1
                 order by is_primary desc, case when instance_id = '' then 0 else 1 end asc, updated_at desc
                 limit 1",
                params![id],
                |row| {
                    Ok(ProviderRow {
                        id: row.get(0)?,
                        kind: row.get(1)?,
                        config: row.get(2)?,
                        enabled: row.get::<_, i64>(3)?,
                        updated_at: row.get(4)?,
                        instance_id: row.get(5)?,
                        label: row.get(6)?,
                        is_primary: row.get::<_, i64>(7)?,
                    })
                },
            )
            .optional()?;
        row.map(row_to_provider).transpose()
    }

    /// Upsert a provider keyed by `(id, instance_id)`.
    pub fn upsert(&self, provider: &StoredProvider) -> Result<()> {
        let ts = if provider.updated_at > 0 {
            provider.updated_at
        } else {
            now_ms()
        };
        self.db
            .with_connection(|conn| Self::upsert_on(conn, provider, ts))
    }

    /// Save an account and demote its former primary in one transaction. `observed`
    /// is the revision used to merge private fields, or `None` for a new account.
    /// Return a revision newer than all changed rows and the caller's deletion floor.
    pub fn save_instance_if_unchanged(
        &self,
        provider: &StoredProvider,
        observed: Option<i64>,
        floor: i64,
    ) -> Result<i64> {
        self.db.with_connection(|conn| {
            let tx = conn.unchecked_transaction()?;
            let (current, newest): (Option<i64>, Option<i64>) = tx.query_row(
                "select max(case when instance_id = ?2 then updated_at end), max(updated_at)
                 from providers where id = ?1 and (instance_id = ?2 or (?3 and is_primary <> 0))",
                params![provider.id, provider.instance_id, provider.is_primary],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            anyhow::ensure!(current == observed, "provider account changed");
            let next = floor
                .max(newest.unwrap_or_default())
                .checked_add(1)
                .context("provider revision exhausted")?;
            let stamp = now_ms().max(next);
            if provider.is_primary {
                tx.execute(
                    "update providers set is_primary = 0, updated_at = ?3
                     where id = ?1 and instance_id <> ?2 and is_primary <> 0",
                    params![provider.id, provider.instance_id, stamp],
                )?;
            }
            Self::upsert_on(&tx, provider, stamp)?;
            tx.commit()?;
            Ok(stamp)
        })
    }

    fn upsert_on(conn: &Connection, provider: &StoredProvider, ts: i64) -> Result<()> {
        let kind = serde_json::to_string(&provider.kind)?;
        // serde_json::to_string on string-enum yields quoted string; store plain for readability.
        let kind_plain = kind.trim_matches('"');
        let config = serde_json::to_string(&provider.config)?;
        conn.execute(
            "insert into providers (id, kind, config, enabled, updated_at, instance_id, label, is_primary) values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             on conflict(id, instance_id) do update set kind = excluded.kind, config = excluded.config,
             enabled = excluded.enabled, updated_at = excluded.updated_at,
             label = excluded.label, is_primary = excluded.is_primary",
            params![provider.id, kind_plain, config, provider.enabled as i64, ts, provider.instance_id, provider.label, provider.is_primary as i64],
        )?;
        Ok(())
    }

    /// Upsert a provider instance (instance-aware variant of [`Self::upsert`]).
    pub fn upsert_instance(&self, provider: &StoredProvider) -> Result<()> {
        self.upsert(provider)
    }

    /// Get a specific provider instance by id + instance_id.
    pub fn get_instance(&self, id: &str, instance_id: &str) -> Result<Option<StoredProvider>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let row = conn
            .query_row(
                "select id, kind, config, enabled, updated_at, instance_id, label, is_primary from providers where id = ?1 and instance_id = ?2",
                params![id, instance_id],
                |row| {
                    Ok(ProviderRow {
                        id: row.get(0)?,
                        kind: row.get(1)?,
                        config: row.get(2)?,
                        enabled: row.get::<_, i64>(3)?,
                        updated_at: row.get(4)?,
                        instance_id: row.get(5)?,
                        label: row.get(6)?,
                        is_primary: row.get::<_, i64>(7)?,
                    })
                },
            )
            .optional()?;
        row.map(row_to_provider).transpose()
    }

    /// Mark the given instance as primary for its provider id.
    pub fn set_primary(&self, id: &str, instance_id: &str) -> Result<()> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "update providers set is_primary = 0 where id = ?1",
            params![id],
        )?;
        conn.execute(
            "update providers set is_primary = 1 where id = ?1 and instance_id = ?2",
            params![id, instance_id],
        )?;
        Ok(())
    }

    /// Delete all instances of a provider by id.
    pub fn delete(&self, id: &str) -> Result<bool> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n = conn.execute("delete from providers where id = ?1", params![id])?;
        Ok(n > 0)
    }

    /// Delete one specific provider instance by `(id, instance_id)`.
    pub fn delete_instance(&self, id: &str, instance_id: &str) -> Result<bool> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n = conn.execute(
            "delete from providers where id = ?1 and instance_id = ?2",
            params![id, instance_id],
        )?;
        Ok(n > 0)
    }
}

struct ProviderRow {
    id: String,
    kind: String,
    config: String,
    enabled: i64,
    updated_at: i64,
    instance_id: String,
    label: String,
    is_primary: i64,
}

fn row_to_provider(row: ProviderRow) -> Result<StoredProvider> {
    // Accept both quoted json string and plain token for robustness.
    let kind: ProviderKind = serde_json::from_str(&format!("\"{}\"", row.kind.trim_matches('"')))
        .or_else(|_| serde_json::from_str(&row.kind))
        .with_context(|| format!("invalid provider kind '{}'", row.kind))?;
    let config: serde_json::Value = serde_json::from_str(&row.config)
        .with_context(|| format!("invalid provider config for '{}'", row.id))?;
    Ok(StoredProvider {
        id: row.id,
        kind,
        config,
        enabled: row.enabled != 0,
        updated_at: row.updated_at,
        instance_id: row.instance_id,
        label: row.label,
        is_primary: row.is_primary != 0,
    })
}

// ============================================================================
// Dating sim state (JSON-opaque key/value)
// ============================================================================

/// Repository for `dating_sim_state`.
#[derive(Clone)]
pub struct DatingSimStateRepo {
    db: Database,
}

impl DatingSimStateRepo {
    /// Create repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Get a value by key.
    pub fn get(&self, key: &str) -> Result<Option<String>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let v: Option<String> = conn
            .query_row(
                "select value from dating_sim_state where key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(v)
    }

    /// Set a value by key.
    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into dating_sim_state (key, value) values (?1, ?2)
             on conflict(key) do update set value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

// ============================================================================
// Echo chips
// ============================================================================

/// Stored echo chip row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredEchoChip {
    /// Chip id.
    pub id: String,
    /// Character id.
    pub character_id: String,
    /// Owning universe id; `None` = legacy/global row readable by every scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe_id: Option<String>,
    /// Chip JSON payload.
    pub chip_json: String,
    /// Created timestamp (ms).
    pub created_at: i64,
}

/// Repository for `echo_chips`.
#[derive(Clone)]
pub struct EchoChipRepo {
    db: Database,
}

impl EchoChipRepo {
    /// Create repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Insert an echo chip.
    pub fn insert(&self, id: &str, character_id: &str, chip_json: &str) -> Result<()> {
        let ts = now_ms();
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into echo_chips (id, character_id, chip_json, created_at) values (?1, ?2, ?3, ?4)
             on conflict(id) do update set character_id = excluded.character_id, chip_json = excluded.chip_json, created_at = excluded.created_at",
            params![id, character_id, chip_json, ts],
        )?;
        Ok(())
    }

    /// Insert an echo chip from a stored struct.
    pub fn insert_chip(&self, chip: &StoredEchoChip) -> Result<()> {
        let ts = if chip.created_at > 0 {
            chip.created_at
        } else {
            now_ms()
        };
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into echo_chips (id, character_id, chip_json, created_at, universe_id) values (?1, ?2, ?3, ?4, ?5)
             on conflict(id) do update set character_id = excluded.character_id, chip_json = excluded.chip_json, created_at = excluded.created_at, universe_id = excluded.universe_id",
            params![chip.id, chip.character_id, chip.chip_json, ts, chip.universe_id],
        )?;
        Ok(())
    }

    /// List echo chips for a character visible under an optional universe
    /// scope (R-047 summaries semantics): a `Some` scope admits rows tagged
    /// with it plus NULL-scoped (legacy/global) rows; `None` admits all rows
    /// for the character.
    pub fn list_by_character_scoped(
        &self,
        character_id: &str,
        universe_id: Option<&str>,
    ) -> Result<Vec<StoredEchoChip>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select id, character_id, chip_json, created_at, universe_id from echo_chips
             where character_id = ?1 and (?2 is null or universe_id is null or universe_id = ?2)
             order by created_at desc",
        )?;
        let rows = stmt.query_map(params![character_id, universe_id], |row| {
            Ok(StoredEchoChip {
                id: row.get(0)?,
                character_id: row.get(1)?,
                chip_json: row.get(2)?,
                created_at: row.get(3)?,
                universe_id: row.get(4)?,
            })
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(Into::into)
    }

    /// List echo chips for a character.
    pub fn list_by_character(&self, character_id: &str) -> Result<Vec<StoredEchoChip>> {
        self.list_by_character_scoped(character_id, None)
    }

    /// Alias for [`Self::list_by_character`].
    pub fn list(&self, character_id: &str) -> Result<Vec<StoredEchoChip>> {
        self.list_by_character(character_id)
    }

    /// Delete an echo chip.
    pub fn delete(&self, id: &str) -> Result<bool> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n = conn.execute("delete from echo_chips where id = ?1", params![id])?;
        Ok(n > 0)
    }
}

// ============================================================================
// Sessions
// ============================================================================

/// Stored chat session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSession {
    /// Session id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Created timestamp (ms).
    pub created_at: i64,
    /// Updated timestamp (ms).
    pub updated_at: i64,
    /// Metadata JSON.
    pub metadata: serde_json::Value,
}

/// Session repository.
#[derive(Clone)]
pub struct SessionRepo {
    db: Database,
}

impl SessionRepo {
    /// Create session repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// List sessions, newest first.
    pub fn list(&self) -> Result<Vec<StoredSession>> {
        self.db.with_connection(Self::list_on)
    }

    /// List sessions newest first within the caller's snapshot.
    pub fn list_on(conn: &Connection) -> Result<Vec<StoredSession>> {
        let mut stmt = conn.prepare(
            "select id, title, created_at, updated_at, metadata from sessions order by updated_at desc",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(SessionRow {
                id: row.get(0)?,
                title: row.get(1)?,
                created_at: row.get(2)?,
                updated_at: row.get(3)?,
                metadata: row.get(4)?,
            })
        })?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_session))
            .collect()
    }

    /// List the most recent sessions by `updated_at`, capped by `limit`.
    pub fn list_recent(&self, limit: usize) -> Result<Vec<StoredSession>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select id, title, created_at, updated_at, metadata from sessions order by updated_at desc, rowid desc limit ?1",
        )?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok(SessionRow {
                id: row.get(0)?,
                title: row.get(1)?,
                created_at: row.get(2)?,
                updated_at: row.get(3)?,
                metadata: row.get(4)?,
            })
        })?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_session))
            .collect()
    }

    /// Get a session by id.
    pub fn get(&self, id: &str) -> Result<Option<StoredSession>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let row = conn
            .query_row(
                "select id, title, created_at, updated_at, metadata from sessions where id = ?1",
                params![id],
                |row| {
                    Ok(SessionRow {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        created_at: row.get(2)?,
                        updated_at: row.get(3)?,
                        metadata: row.get(4)?,
                    })
                },
            )
            .optional()?;
        row.map(row_to_session).transpose()
    }

    /// Create a session.
    pub fn create(&self, id: &str, title: &str) -> Result<StoredSession> {
        let ts = now_ms();
        let session = StoredSession {
            id: id.to_string(),
            title: title.to_string(),
            created_at: ts,
            updated_at: ts,
            metadata: serde_json::json!({}),
        };
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into sessions (id, title, created_at, updated_at, metadata) values (?1, ?2, ?3, ?4, ?5)",
            params![
                session.id,
                session.title,
                session.created_at,
                session.updated_at,
                serde_json::to_string(&session.metadata)?
            ],
        )?;
        Ok(session)
    }

    /// Change only the title if it still exactly matches `expected`.
    /// Missing sessions, stale titles and identical replacements return `false`.
    pub fn update_title_if_unchanged(&self, id: &str, expected: &str, title: &str) -> Result<bool> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let changed = conn.execute(
            "update sessions set title = ?1, updated_at = max(updated_at, ?2) \
             where id = ?3 and title = ?4 and title <> ?1",
            params![title, now_ms(), id, expected],
        )?;
        Ok(changed > 0)
    }

    /// Update session title and/or metadata.
    /// The read-modify-write runs inside a single IMMEDIATE transaction so a
    /// concurrent writer cannot interleave between the read and the write.
    pub fn update(
        &self,
        id: &str,
        title: Option<&str>,
        metadata: Option<&serde_json::Value>,
    ) -> Result<bool> {
        let mut conn = self.db.conn.lock().expect("database mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                "select id, title, created_at, updated_at, metadata from sessions where id = ?1",
                params![id],
                |row| {
                    Ok(SessionRow {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        created_at: row.get(2)?,
                        updated_at: row.get(3)?,
                        metadata: row.get(4)?,
                    })
                },
            )
            .optional()?;
        let Some(existing) = existing else {
            tx.commit()?;
            return Ok(false);
        };
        let mut s = row_to_session(existing)?;
        if let Some(t) = title {
            s.title = t.to_string();
        }
        if let Some(m) = metadata {
            s.metadata = m.clone();
        }
        s.updated_at = now_ms();
        let n = tx.execute(
            "update sessions set title = ?1, updated_at = ?2, metadata = ?3 where id = ?4",
            params![
                s.title,
                s.updated_at,
                serde_json::to_string(&s.metadata)?,
                id
            ],
        )?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// Delete a session (cascades to messages).
    pub fn delete(&self, id: &str) -> Result<bool> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n = conn.execute("delete from sessions where id = ?1", params![id])?;
        Ok(n > 0)
    }

    /// Search sessions by title, case-insensitive substring match.
    ///
    /// LIKE special characters (`\`, `%`, `_`) in the query are escaped; the
    /// pattern is bound as a parameter. Returns at most 50 rows, newest
    /// (most recently updated) first. An empty or whitespace-only query
    /// returns no rows. Case-insensitivity follows SQLite `LIKE` semantics
    /// (ASCII case folding).
    pub fn search(&self, query: &str) -> Result<Vec<StoredSession>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let escaped = escape_like(trimmed);
        let pattern = format!("%{escaped}%");
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select id, title, created_at, updated_at, metadata from sessions \
             where title like ?1 escape '\\' order by updated_at desc limit 50",
        )?;
        let rows = stmt.query_map(params![pattern], |row| {
            Ok(SessionRow {
                id: row.get(0)?,
                title: row.get(1)?,
                created_at: row.get(2)?,
                updated_at: row.get(3)?,
                metadata: row.get(4)?,
            })
        })?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_session))
            .collect()
    }
}

struct SessionRow {
    id: String,
    title: String,
    created_at: i64,
    updated_at: i64,
    metadata: String,
}

fn row_to_session(row: SessionRow) -> Result<StoredSession> {
    Ok(StoredSession {
        id: row.id,
        title: row.title,
        created_at: row.created_at,
        updated_at: row.updated_at,
        metadata: serde_json::from_str(&row.metadata).unwrap_or_else(|_| serde_json::json!({})),
    })
}

// ============================================================================
// Messages
// ============================================================================

/// Stored chat message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredMessage {
    /// Message id.
    pub id: String,
    /// Session id.
    pub session_id: String,
    /// Role (user/assistant/system/tool/etc).
    pub role: String,
    /// Content payload.
    pub content: String,
    /// Created timestamp (ms).
    pub created_at: i64,
    /// Metadata JSON.
    pub metadata: serde_json::Value,
}

/// Message repository.
#[derive(Clone)]
pub struct MessageRepo {
    db: Database,
}

impl MessageRepo {
    /// Create message repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// List messages for a session, oldest first.
    pub fn list(&self, session_id: &str) -> Result<Vec<StoredMessage>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select id, session_id, role, content, created_at, metadata
             from messages where session_id = ?1 order by created_at asc, rowid asc",
        )?;
        let rows = stmt.query_map(params![session_id], |row| {
            Ok(MessageRow {
                id: row.get(0)?,
                session_id: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                created_at: row.get(4)?,
                metadata: row.get(5)?,
                rowid: None,
            })
        })?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_message))
            .collect()
    }

    /// Paginate messages for a session, oldest first.
    ///
    /// `before` is the `(created_at, rowid)` cursor of the last row of the
    /// previous page; paging never skips or repeats a row even when timestamps
    /// tie.
    pub fn list_page(
        &self,
        session_id: &str,
        limit: usize,
        before: Option<(i64, i64)>,
    ) -> Result<Vec<(StoredMessage, i64)>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut out = Vec::new();
        match before {
            Some((created_at_cursor, rowid_cursor)) => {
                let mut stmt = conn.prepare(
                    "select id, session_id, role, content, created_at, metadata, rowid
                     from messages where session_id = ?1
                       and (created_at > ?2 or (created_at = ?2 and rowid > ?3))
                     order by created_at asc, rowid asc limit ?4",
                )?;
                let rows = stmt.query_map(
                    params![session_id, created_at_cursor, rowid_cursor, limit],
                    |row| {
                        Ok(MessageRow {
                            id: row.get(0)?,
                            session_id: row.get(1)?,
                            role: row.get(2)?,
                            content: row.get(3)?,
                            created_at: row.get(4)?,
                            metadata: row.get(5)?,
                            rowid: Some(row.get(6)?),
                        })
                    },
                )?;
                for row in rows {
                    let mr: MessageRow = row?;
                    let rowid = mr.rowid.unwrap_or(0);
                    let msg = row_to_message(mr)?;
                    out.push((msg, rowid));
                }
            }
            None => {
                let mut stmt = conn.prepare(
                    "select id, session_id, role, content, created_at, metadata, rowid
                     from messages where session_id = ?1
                     order by created_at asc, rowid asc limit ?2",
                )?;
                let rows = stmt.query_map(params![session_id, limit], |row| {
                    Ok(MessageRow {
                        id: row.get(0)?,
                        session_id: row.get(1)?,
                        role: row.get(2)?,
                        content: row.get(3)?,
                        created_at: row.get(4)?,
                        metadata: row.get(5)?,
                        rowid: Some(row.get(6)?),
                    })
                })?;
                for row in rows {
                    let mr: MessageRow = row?;
                    let rowid = mr.rowid.unwrap_or(0);
                    let msg = row_to_message(mr)?;
                    out.push((msg, rowid));
                }
            }
        }
        Ok(out)
    }

    /// List all messages oldest first across sessions.
    pub fn list_all(&self) -> Result<Vec<StoredMessage>> {
        self.db.with_connection(Self::list_all_on)
    }

    /// Scan all messages oldest first within the caller's snapshot.
    pub fn list_all_on(conn: &Connection) -> Result<Vec<StoredMessage>> {
        let mut stmt = conn.prepare(
            "select id, session_id, role, content, created_at, metadata
             from messages order by created_at asc, rowid asc",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(MessageRow {
                id: row.get(0)?,
                session_id: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                created_at: row.get(4)?,
                metadata: row.get(5)?,
                rowid: None,
            })
        })?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_message))
            .collect()
    }

    /// Get a message by id.
    pub fn get(&self, id: &str) -> Result<Option<StoredMessage>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let row = conn
            .query_row(
                "select id, session_id, role, content, created_at, metadata from messages where id = ?1",
                params![id],
                |row| {
                    Ok(MessageRow {
                        id: row.get(0)?,
                        session_id: row.get(1)?,
                        role: row.get(2)?,
                        content: row.get(3)?,
                        created_at: row.get(4)?,
                        metadata: row.get(5)?,
                        rowid: None,
                    })
                },
            )
            .optional()?;
        row.map(row_to_message).transpose()
    }

    /// Insert a message and touch session updated_at atomically.
    pub fn insert(&self, msg: &StoredMessage) -> Result<()> {
        let metadata = serde_json::to_string(&msg.metadata)?;
        let mut conn = self.db.conn.lock().expect("database mutex poisoned");
        let tx = conn.transaction()?;
        let inserted = tx.execute(
            "insert into messages (id, session_id, role, content, created_at, metadata)
             values (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                msg.id,
                msg.session_id,
                msg.role,
                msg.content,
                msg.created_at,
                metadata
            ],
        )?;
        anyhow::ensure!(inserted == 1, "message was not recorded");
        let touched = tx.execute(
            "update sessions set updated_at = max(created_at, updated_at, ?1) where id = ?2",
            params![msg.created_at, msg.session_id],
        )?;
        anyhow::ensure!(touched == 1, "session revision was not recorded");
        tx.commit()?;
        Ok(())
    }

    /// Insert a message, creating its session first when absent, in one
    /// transaction. A failed insert leaves neither a stray session nor a
    /// half-written message.
    pub fn insert_with_session(&self, title: &str, msg: &StoredMessage) -> Result<()> {
        let metadata = serde_json::to_string(&msg.metadata)?;
        let mut conn = self.db.conn.lock().expect("database mutex poisoned");
        let tx = conn.transaction()?;
        tx.execute(
            "insert or ignore into sessions (id, title, created_at, updated_at, metadata)
             values (?1, ?2, ?3, ?3, '{}')",
            params![msg.session_id, title, msg.created_at],
        )?;
        tx.execute(
            "insert into messages (id, session_id, role, content, created_at, metadata)
             values (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                msg.id,
                msg.session_id,
                msg.role,
                msg.content,
                msg.created_at,
                metadata
            ],
        )?;
        tx.execute(
            "update sessions set updated_at = max(created_at, updated_at, ?1) where id = ?2",
            params![msg.created_at, msg.session_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Delete a message.
    pub fn delete(&self, id: &str) -> Result<bool> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n = conn.execute("delete from messages where id = ?1", params![id])?;
        Ok(n > 0)
    }
}

struct MessageRow {
    id: String,
    session_id: String,
    role: String,
    content: String,
    created_at: i64,
    metadata: String,
    /// Only the paging query selects `rowid`, so the other queries leave it `None`.
    rowid: Option<i64>,
}

fn row_to_message(row: MessageRow) -> Result<StoredMessage> {
    Ok(StoredMessage {
        id: row.id,
        session_id: row.session_id,
        role: row.role,
        content: row.content,
        created_at: row.created_at,
        metadata: serde_json::from_str(&row.metadata).unwrap_or_else(|_| serde_json::json!({})),
    })
}

// ============================================================================
// Summaries (short-term memory daily blocks)
// ============================================================================

/// A daily short-term-memory summary block.
///
/// One row per summarization run; `day` is a local-calendar `YYYY-MM-DD`
/// key. `source_session_ids` records which sessions fed the summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSummary {
    /// Summary id.
    pub id: String,
    /// Local day key (`YYYY-MM-DD`).
    pub day: String,
    /// Summary body (markdown).
    pub content: String,
    /// Session ids distilled into this summary.
    pub source_session_ids: Vec<String>,
    /// Estimated token count of `content`.
    pub token_estimate: i64,
    /// Created timestamp (ms since epoch).
    pub created_at: i64,
    /// Owning character id; `None` = legacy/global row readable by every scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character_id: Option<String>,
    /// Owning universe id; `None` = legacy/global row readable by every scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub universe_id: Option<String>,
}

/// Scope filter for summary rows (R-047, mirrors [`JournalScope`]).
///
/// A `Some` field matches rows whose column equals it **or** is NULL
/// (legacy/global rows stay readable by every scope). A `None` field
/// imposes no filter. Unlike journal search (exact match, NULL excluded
/// under a `Some` filter), summaries treat NULL as global per R-047.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SummaryScope {
    /// Optional character scope filter.
    pub character_id: Option<String>,
    /// Optional universe scope filter.
    pub universe_id: Option<String>,
}

impl SummaryScope {
    /// Both fields `None`: matches every row.
    pub fn all() -> Self {
        Self {
            character_id: None,
            universe_id: None,
        }
    }

    /// True when `row` belongs to this scope: for each `Some` filter the
    /// row column must be equal or NULL (global).
    pub fn matches(&self, row: &StoredSummary) -> bool {
        let char_ok = match &self.character_id {
            None => true,
            Some(want) => match &row.character_id {
                None => true,
                Some(got) => got == want,
            },
        };
        let uni_ok = match &self.universe_id {
            None => true,
            Some(want) => match &row.universe_id {
                None => true,
                Some(got) => got == want,
            },
        };
        char_ok && uni_ok
    }
}

/// Summary repository (short-term memory daily blocks).
#[derive(Clone)]
pub struct SummaryRepo {
    db: Database,
}

impl SummaryRepo {
    /// Create summary repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Insert a summary row, failing on a duplicate `id`.
    ///
    /// Use [`SummaryRepo::upsert`] for idempotent re-sends.
    pub fn insert(&self, summary: &StoredSummary) -> Result<()> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into summaries (id, day, content, source_session_ids, token_estimate, created_at, character_id, universe_id)
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                summary.id,
                summary.day,
                summary.content,
                serde_json::to_string(&summary.source_session_ids)?,
                summary.token_estimate,
                summary.created_at,
                summary.character_id,
                summary.universe_id,
            ],
        )?;
        Ok(())
    }

    /// Upsert a summary row keyed by `id`.
    ///
    /// Mirrors [`MemoryEmbeddingRepo::upsert`]: a same-id block replaces the
    /// stored row instead of failing on the primary-key conflict, so a thin
    /// client can re-send a block without a read-modify-write.
    pub fn upsert(&self, summary: &StoredSummary) -> Result<()> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into summaries (id, day, content, source_session_ids, token_estimate, created_at, character_id, universe_id)
             values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             on conflict(id) do update set day = excluded.day, content = excluded.content,
             source_session_ids = excluded.source_session_ids,
             token_estimate = excluded.token_estimate, created_at = excluded.created_at,
             character_id = excluded.character_id, universe_id = excluded.universe_id",
            params![
                summary.id,
                summary.day,
                summary.content,
                serde_json::to_string(&summary.source_session_ids)?,
                summary.token_estimate,
                summary.created_at,
                summary.character_id,
                summary.universe_id,
            ],
        )?;
        Ok(())
    }

    /// List all summaries for one day, oldest first.
    pub fn list_by_day(&self, day: &str) -> Result<Vec<StoredSummary>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select id, day, content, source_session_ids, token_estimate, created_at, character_id, universe_id
             from summaries where day = ?1 order by created_at asc, rowid asc",
        )?;
        let rows = stmt.query_map(params![day], |row| {
            Ok(SummaryRow {
                id: row.get(0)?,
                day: row.get(1)?,
                content: row.get(2)?,
                source_session_ids: row.get(3)?,
                token_estimate: row.get(4)?,
                created_at: row.get(5)?,
                character_id: row.get(6)?,
                universe_id: row.get(7)?,
            })
        })?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_summary))
            .collect()
    }

    /// List the most recent summaries, newest day first (ties: newest
    /// `created_at` first).
    pub fn list_recent(&self, limit: usize) -> Result<Vec<StoredSummary>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select id, day, content, source_session_ids, token_estimate, created_at, character_id, universe_id
             from summaries order by day desc, created_at desc, rowid desc limit ?1",
        )?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok(SummaryRow {
                id: row.get(0)?,
                day: row.get(1)?,
                content: row.get(2)?,
                source_session_ids: row.get(3)?,
                token_estimate: row.get(4)?,
                created_at: row.get(5)?,
                character_id: row.get(6)?,
                universe_id: row.get(7)?,
            })
        })?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_summary))
            .collect()
    }

    /// List the most recent summaries visible under `scope`, newest day
    /// first. NULL-scoped (legacy/global) rows match every scope (R-047).
    pub fn list_recent_scoped(
        &self,
        limit: usize,
        scope: &SummaryScope,
    ) -> Result<Vec<StoredSummary>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select id, day, content, source_session_ids, token_estimate, created_at, character_id, universe_id
             from summaries
             where (?1 is null or character_id is null or character_id = ?1)
               and (?2 is null or universe_id is null or universe_id = ?2)
             order by day desc, created_at desc, rowid desc limit ?3",
        )?;
        let rows = stmt.query_map(
            params![scope.character_id, scope.universe_id, limit],
            |row| {
                Ok(SummaryRow {
                    id: row.get(0)?,
                    day: row.get(1)?,
                    content: row.get(2)?,
                    source_session_ids: row.get(3)?,
                    token_estimate: row.get(4)?,
                    created_at: row.get(5)?,
                    character_id: row.get(6)?,
                    universe_id: row.get(7)?,
                })
            },
        )?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_summary))
            .collect()
    }

    /// Number of stored summaries.
    pub fn count(&self) -> Result<u64> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n: i64 = conn.query_row("select count(*) from summaries", [], |row| row.get(0))?;
        Ok(u64::try_from(n).unwrap_or(0))
    }

    /// Delete one summary by id. Returns `true` when a row was removed.
    ///
    /// The user-initiated delete path needs a durable daemon-side remove:
    /// re-upserting the surviving snapshot cannot distinguish an intentionally
    /// deleted id from a row that simply was not sent.
    pub fn delete(&self, id: &str) -> Result<bool> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n = conn.execute("delete from summaries where id = ?1", params![id])?;
        Ok(n > 0)
    }

    /// Delete summaries whose day falls outside the newest `max_days`
    /// distinct days.
    ///
    /// `DISTINCT` keeps the newest `max_days` *days*, not the newest
    /// `max_days` rows. Returns the number of deleted rows. `max_days` of
    /// `0` deletes every summary.
    pub fn prune_over_days(&self, max_days: u32) -> Result<usize> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let limit = i64::from(max_days);
        let n = conn.execute(
            "delete from summaries where day not in (
                select distinct day from summaries order by day desc limit ?1
            )",
            params![limit],
        )?;
        Ok(n)
    }
}

struct SummaryRow {
    id: String,
    day: String,
    content: String,
    source_session_ids: String,
    token_estimate: i64,
    created_at: i64,
    character_id: Option<String>,
    universe_id: Option<String>,
}

fn row_to_summary(row: SummaryRow) -> Result<StoredSummary> {
    Ok(StoredSummary {
        id: row.id,
        day: row.day,
        content: row.content,
        source_session_ids: serde_json::from_str(&row.source_session_ids).unwrap_or_default(),
        token_estimate: row.token_estimate,
        created_at: row.created_at,
        character_id: row.character_id,
        universe_id: row.universe_id,
    })
}

// ============================================================================
// Journal entries (append-only text journal)
// ============================================================================

/// A stored journal entry.
///
/// `embedding` is the raw JSON array carried as text in the `embedding`
/// column; `None` means "not embedded". Lane ② (retrieval) may read it;
/// the write path owned by lane ① stores `NULL` unless the caller supplies
/// a vector.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredJournalEntry {
    /// Entry id.
    pub id: String,
    /// Entry kind: `note` | `dream` | `milestone` | `summary`.
    pub kind: String,
    /// Entry body.
    pub content: String,
    /// Embedding vector, when one was supplied at append time.
    pub embedding: Option<Vec<f32>>,
    /// Created timestamp (ms since epoch).
    pub created_at: i64,
    /// Updated timestamp (ms since epoch). Never exceeds `created_at`;
    /// append-only rows are never mutated after insert.
    pub updated_at: i64,
    /// Optional character scope (NULL for legacy/global rows).
    pub character_id: Option<String>,
    /// Optional universe scope (NULL for legacy/global rows).
    pub universe_id: Option<String>,
}

/// Append-only text journal repository.
///
/// Entries are immutable once written: no update method exists. The only
/// delete is [`JournalRepo::delete`], reserved for an explicit user action —
/// automated loops and assistant tools must stay append-only. `updated_at` is
/// stored equal to `created_at` at insert time for consumers that order by
/// recency across both columns.
#[derive(Clone)]
pub struct JournalRepo {
    db: Database,
}

/// Whitelisted values for the `kind` column.
const JOURNAL_KINDS: [&str; 4] = ["note", "dream", "milestone", "summary"];

/// Scope filter for journal entries.
///
/// `None` on either field means "no filter" (all rows match). `all()`
/// constructs the fully-unfiltered scope.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JournalScope {
    /// Optional character scope filter.
    pub character_id: Option<String>,
    /// Optional universe scope filter.
    pub universe_id: Option<String>,
}

impl JournalScope {
    /// Both fields `None`: matches every row.
    pub fn all() -> Self {
        Self {
            character_id: None,
            universe_id: None,
        }
    }
}

impl JournalRepo {
    /// Create journal repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Append an entry; returns the new entry id.
    ///
    /// `kind` must be one of `note` | `dream` | `milestone` | `summary`.
    /// Empty or whitespace-only content is rejected; the content is stored
    /// verbatim otherwise. `created_at` and `updated_at` are set to the
    /// current time. Scope fields default to `None` (unscoped/global).
    pub fn append(&self, kind: &str, content: &str, embedding: Option<&[f32]>) -> Result<String> {
        self.append_scoped(kind, content, embedding, &JournalScope::all())
    }

    /// Append an entry with an explicit scope; returns the new entry id.
    ///
    /// `kind` must be one of `note` | `dream` | `milestone` | `summary`.
    /// Empty or whitespace-only content is rejected; the content is stored
    /// verbatim otherwise. `created_at` and `updated_at` are set to the
    /// current time. Scope fields are taken from `scope`.
    pub fn append_scoped(
        &self,
        kind: &str,
        content: &str,
        embedding: Option<&[f32]>,
        scope: &JournalScope,
    ) -> Result<String> {
        if !JOURNAL_KINDS.contains(&kind) {
            return Err(anyhow::anyhow!(
                "invalid journal entry kind {kind:?} (expected one of: note, dream, milestone, summary)"
            ));
        }
        if content.trim().is_empty() {
            return Err(anyhow::anyhow!("journal entry content must not be empty"));
        }
        let id = new_row_id();
        let ts = now_ms();
        let embedding_json = embedding
            .map(serde_json::to_string)
            .transpose()
            .context("failed to serialize journal embedding")?;
        let mut conn = self.db.conn.lock().expect("database mutex poisoned");
        let tx = conn.transaction()?;
        tx.execute(
            "insert into journal_entries (id, kind, content, embedding, created_at, updated_at, character_id, universe_id)
             values (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7)",
            params![id, kind, content, embedding_json, ts, scope.character_id, scope.universe_id],
        )?;
        // A plain note participates in lexical recall immediately. Never send
        // journal text to a provider implicitly, or recompute a supplied vector.
        tx.execute(
            "insert into memory_embeddings (id, kind, content, vector, created_at)
             values (?1, 'journal', ?2, coalesce(?3, '[]'), ?4)",
            params![id, content, embedding_json, ts],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Delete one journal entry by id. Returns `true` when a row was removed.
    ///
    /// User-initiated only: callers must not invoke this from assistant tools
    /// or background workers (Sacred Journal Rule).
    pub fn delete(&self, id: &str) -> Result<bool> {
        let mut conn = self.db.conn.lock().expect("database mutex poisoned");
        let tx = conn.transaction()?;
        let n = tx.execute("delete from journal_entries where id = ?1", params![id])?;
        tx.execute(
            "delete from memory_embeddings where id = ?1 and kind = 'journal'",
            params![id],
        )?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// List entries created within `[from_ms, to_ms]` (inclusive), oldest first.
    pub fn list_between(
        &self,
        from_ms: i64,
        to_ms: i64,
        limit: usize,
    ) -> Result<Vec<StoredJournalEntry>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select id, kind, content, embedding, created_at, updated_at, character_id, universe_id
             from journal_entries
             where created_at >= ?1 and created_at <= ?2
             order by created_at asc, rowid asc limit ?3",
        )?;
        let rows = stmt.query_map(params![from_ms, to_ms, limit], |row| {
            Ok(JournalRow {
                id: row.get(0)?,
                kind: row.get(1)?,
                content: row.get(2)?,
                embedding: row.get(3)?,
                created_at: row.get(4)?,
                updated_at: row.get(5)?,
                character_id: row.get(6)?,
                universe_id: row.get(7)?,
            })
        })?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_journal_entry))
            .collect()
    }

    /// List the most recent entries, newest first.
    pub fn list_recent(&self, limit: usize) -> Result<Vec<StoredJournalEntry>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select id, kind, content, embedding, created_at, updated_at, character_id, universe_id
             from journal_entries order by created_at desc, rowid desc limit ?1",
        )?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok(JournalRow {
                id: row.get(0)?,
                kind: row.get(1)?,
                content: row.get(2)?,
                embedding: row.get(3)?,
                created_at: row.get(4)?,
                updated_at: row.get(5)?,
                character_id: row.get(6)?,
                universe_id: row.get(7)?,
            })
        })?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_journal_entry))
            .collect()
    }

    /// Search entries matching the given scope, newest first.
    ///
    /// A `Some` field on `scope` filters by exact match on that column; a
    /// `None` field is ignored (all rows match). Legacy rows with NULL
    /// scope columns are therefore returned by an all-`None` scope and
    /// excluded by any `Some` filter.
    pub fn search_scoped(
        &self,
        scope: &JournalScope,
        limit: usize,
    ) -> Result<Vec<StoredJournalEntry>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select id, kind, content, embedding, created_at, updated_at, character_id, universe_id
             from journal_entries
             where (?1 is null or character_id = ?1)
               and (?2 is null or universe_id = ?2)
             order by created_at desc, rowid desc limit ?3",
        )?;
        let rows = stmt.query_map(
            params![scope.character_id, scope.universe_id, limit],
            |row| {
                Ok(JournalRow {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    content: row.get(2)?,
                    embedding: row.get(3)?,
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
                    character_id: row.get(6)?,
                    universe_id: row.get(7)?,
                })
            },
        )?;
        rows.map(|r| r.map_err(Into::into).and_then(row_to_journal_entry))
            .collect()
    }

    /// Number of stored journal entries.
    pub fn count(&self) -> Result<u64> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n: i64 =
            conn.query_row("select count(*) from journal_entries", [], |row| row.get(0))?;
        Ok(u64::try_from(n).unwrap_or(0))
    }
}

fn new_row_id() -> String {
    // Time + pid keeps ids roughly sortable; the atomic counter guarantees
    // uniqueness even when two ids are minted within the same clock tick
    // (same scheme as anima-core::new_id).
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:x}{:x}-{:x}", n, std::process::id(), counter)
}

struct JournalRow {
    id: String,
    kind: String,
    content: String,
    embedding: Option<String>,
    created_at: i64,
    updated_at: i64,
    character_id: Option<String>,
    universe_id: Option<String>,
}

fn row_to_journal_entry(row: JournalRow) -> Result<StoredJournalEntry> {
    let embedding = match row.embedding.as_deref() {
        Some(raw) => {
            Some(serde_json::from_str(raw).context("journal embedding is not valid JSON")?)
        }
        None => None,
    };
    Ok(StoredJournalEntry {
        id: row.id,
        kind: row.kind,
        content: row.content,
        embedding,
        created_at: row.created_at,
        updated_at: row.updated_at,
        character_id: row.character_id,
        universe_id: row.universe_id,
    })
}

// ============================================================================
// Memory embeddings (retrieval index, migration v3 — p7-retrieval lane ②)
// ============================================================================

/// A stored embedding row in `memory_embeddings`.
///
/// `id` is the source row id: `journal_entries.id` for journal memories, or
/// `'summary:' || summaries.id` for daily summaries. Vectors are stored as
/// JSON arrays. An empty array means the text is available for lexical
/// matching until an explicit embedding backfill supplies a vector.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryEmbeddingRecord {
    /// Source row id (`journal_entries.id` or `'summary:' || summaries.id`).
    pub id: String,
    /// `'journal'` | `'summary'`.
    pub kind: String,
    /// Text as indexed. Prompt retrieval requires an exact live source match.
    pub content: String,
    /// Embedding vector.
    pub vector: Vec<f32>,
    /// Insert timestamp (ms).
    pub created_at: i64,
}

/// Repository for the `memory_embeddings` retrieval index (migration v3).
#[derive(Clone)]
pub struct MemoryEmbeddingRepo {
    db: Database,
}

impl MemoryEmbeddingRepo {
    /// Create the repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Upsert an embedding row (keyed by `id`).
    pub fn upsert(&self, record: &MemoryEmbeddingRecord) -> Result<()> {
        let vector = serde_json::to_string(&record.vector)
            .context("failed to serialize embedding vector")?;
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into memory_embeddings (id, kind, content, vector, created_at)
             values (?1, ?2, ?3, ?4, ?5)
             on conflict(id) do update set kind = excluded.kind, content = excluded.content,
             vector = excluded.vector, created_at = excluded.created_at",
            params![
                record.id,
                record.kind,
                record.content,
                vector,
                record.created_at
            ],
        )?;
        Ok(())
    }

    /// Newest prompt candidates, scoped before the scan cap. The live source
    /// owns scope, including after a retag. Missing sources and obsolete text
    /// cannot qualify. A missing session dimension admits only global rows.
    pub fn list_for_prompt(
        &self,
        limit: usize,
        kind: Option<&str>,
        scope: &SummaryScope,
    ) -> Result<Vec<MemoryEmbeddingRecord>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select e.id, e.kind, e.content, e.vector, e.created_at from memory_embeddings e
             where (?1 is null or e.kind = ?1) and (
               (e.kind = 'journal' and exists (
                 select 1 from journal_entries j where j.id = e.id and j.content = e.content
                   and (j.character_id is null or j.character_id = ?2)
                   and (j.universe_id is null or j.universe_id = ?3)))
               or (e.kind = 'summary' and substr(e.id, 1, 8) = 'summary:' and exists (
                 select 1 from summaries s where s.id = substr(e.id, 9) and s.content = e.content
                   and (s.character_id is null or s.character_id = ?2)
                   and (s.universe_id is null or s.universe_id = ?3)))
             ) order by e.created_at desc, e.rowid desc limit ?4",
        )?;
        let rows = stmt.query_map(
            params![kind, scope.character_id, scope.universe_id, limit],
            read_embedding_row,
        )?;
        rows.map(|row| row?).collect()
    }

    /// Delete an embedding row. Returns true when a row was deleted.
    pub fn delete(&self, id: &str) -> Result<bool> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n = conn.execute("delete from memory_embeddings where id = ?1", params![id])?;
        Ok(n > 0)
    }

    /// Number of stored embeddings.
    pub fn count(&self) -> Result<u64> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n: i64 = conn.query_row("select count(*) from memory_embeddings", [], |row| {
            row.get(0)
        })?;
        Ok(u64::try_from(n).unwrap_or(0))
    }
}

fn read_embedding_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<MemoryEmbeddingRecord>> {
    let id: String = row.get(0)?;
    let kind: String = row.get(1)?;
    let content: String = row.get(2)?;
    let vector_raw: String = row.get(3)?;
    let created_at: i64 = row.get(4)?;
    let vector = serde_json::from_str(&vector_raw)
        .with_context(|| format!("memory_embeddings row `{id}` has an invalid vector JSON"));
    Ok(vector.map(|vector| MemoryEmbeddingRecord {
        id,
        kind,
        content,
        vector,
        created_at,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn test_db() -> Database {
        let dir = tempdir().expect("tempdir");
        Database::open(&dir.path().join("test.sqlite")).expect("open db")
    }

    fn cards_recent(db: &Database, limit: usize) -> Result<Vec<StoredCard>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        db.with_connection(|conn| {
            let mut stmt = conn.prepare(
                "select id, name, document, created_at, updated_at from cards order by updated_at desc, rowid desc limit ?1",
            )?;
            let rows = stmt.query_map(params![limit], |row| {
                Ok(CardRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    document: row.get(2)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            })?;
            rows.map(|r| r.map_err(Into::into).and_then(row_to_card))
                .collect()
        })
    }

    #[test]
    fn settings_crud_and_json() {
        let db = test_db();
        let repo = SettingsRepo::new(db);

        repo.set("test.key", &"hello").unwrap();
        let val: Option<String> = repo.get("test.key").unwrap();
        assert_eq!(val.as_deref(), Some("hello"));

        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct Cfg {
            enabled: bool,
            count: i32,
        }
        let cfg = Cfg {
            enabled: true,
            count: 42,
        };
        repo.set("cfg", &cfg).unwrap();
        let loaded: Cfg = repo.get("cfg").unwrap().unwrap();
        assert_eq!(loaded, cfg);

        let keys = repo.list_keys(Some("test")).unwrap();
        assert_eq!(keys, vec!["test.key".to_string()]);
        assert!(repo.delete("test.key").unwrap());
        assert!(repo.get::<String>("test.key").unwrap().is_none());
    }

    #[test]
    fn settings_list_keys_matches_wildcard_characters_in_stored_keys_literally() {
        let repo = SettingsRepo::new(test_db());
        for key in ["a%b", "aXb", "a_b", "a\\b", "plain"] {
            repo.set(key, &"v").unwrap();
        }
        assert_eq!(repo.list_keys(Some("a%")).unwrap(), vec!["a%b".to_string()]);
        assert_eq!(repo.list_keys(Some("a_")).unwrap(), vec!["a_b".to_string()]);
        assert_eq!(
            repo.list_keys(Some("a\\")).unwrap(),
            vec!["a\\b".to_string()]
        );
        assert_eq!(
            repo.list_keys(Some("a")).unwrap(),
            vec![
                "a%b".to_string(),
                "aXb".to_string(),
                "a\\b".to_string(),
                "a_b".to_string(),
            ]
        );
    }

    #[test]
    fn settings_set_rejects_older_write_loudly() {
        let db = test_db();
        // Keep a handle for the raw connection; repos take ownership of their clone.
        let repo = SettingsRepo::new(db.clone());
        let conn = db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into settings (key, value, updated_at) values ('theme', '\"dark\"', ?1)",
            params![now_ms() + 60_000],
        )
        .unwrap();
        drop(conn);

        // The stored row is newer than this write: reject loudly instead of
        // silently succeeding with nothing written.
        let err = repo
            .set("theme", &"light")
            .expect_err("older write rejected");
        assert!(err.to_string().contains("theme"), "error: {err:#}");
        assert_eq!(
            repo.get::<String>("theme").unwrap().as_deref(),
            Some("dark")
        );
    }

    #[test]
    fn settings_set_if_unchanged_rejects_stale_snapshot() {
        let db = test_db();
        let repo = SettingsRepo::new(db.clone());
        let conn = db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into settings (key, value, updated_at) values ('cas', '\"kept\"', 2)",
            [],
        )
        .unwrap();
        drop(conn);

        // The caller's snapshot (1) is older than the stored stamp (2).
        let err = repo
            .set_if_unchanged("cas", &"replacement", 1)
            .expect_err("stale snapshot rejected");
        assert!(err.to_string().contains("stale"), "error: {err:#}");

        // Nothing was written: both the value and the stamp survive.
        let (value, updated_at): (String, i64) = repo
            .get_with_updated_at("cas")
            .unwrap()
            .expect("row exists");
        assert_eq!(value, "kept");
        assert_eq!(updated_at, 2);
    }

    #[test]
    fn settings_set_if_unchanged_succeeds_on_matching_snapshot() {
        let db = test_db();
        let repo = SettingsRepo::new(db.clone());
        let conn = db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into settings (key, value, updated_at) values ('cas-ok', '\"before\"', 10)",
            [],
        )
        .unwrap();
        drop(conn);

        repo.set_if_unchanged("cas-ok", &"after", 10).unwrap();
        let (value, updated_at): (String, i64) = repo
            .get_with_updated_at("cas-ok")
            .unwrap()
            .expect("row exists");
        assert_eq!(value, "after");
        assert!(updated_at > 10, "stamp must strictly advance: {updated_at}");
    }

    #[test]
    fn settings_set_if_unchanged_is_stale_across_database_handles() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("cas.sqlite");
        // Two independent handles onto the same file stand in for two processes.
        let first = SettingsRepo::new(Database::open(&path).expect("open first handle"));
        let second = SettingsRepo::new(Database::open(&path).expect("open second handle"));

        first.set("shared", &"initial").unwrap();
        let (_, expected): (String, i64) = second
            .get_with_updated_at("shared")
            .unwrap()
            .expect("row exists");

        // The other handle advances the stamp strictly past `expected`.
        second
            .set_if_unchanged("shared", &"newer", expected)
            .unwrap();

        // The first handle's snapshot is now stale: its CAS must fail and must
        // not revert the other handle's value. This is what the in-process
        // mutex cannot help with, so the guard must live in SQLite itself.
        let err = first
            .set_if_unchanged("shared", &"stale", expected)
            .expect_err("cross-handle stale snapshot rejected");
        assert!(err.to_string().contains("stale"), "error: {err:#}");

        let (value, _): (String, i64) = second
            .get_with_updated_at("shared")
            .unwrap()
            .expect("row exists");
        assert_eq!(value, "newer");
    }

    #[test]
    fn list_recent_returns_only_the_requested_rows() {
        let db = test_db();
        for i in 0..12 {
            SessionRepo::new(db.clone())
                .create(&format!("s{i}"), &format!("session {i}"))
                .unwrap();
        }
        let rows = SessionRepo::new(db).list_recent(5).unwrap();
        assert_eq!(rows.len(), 5);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["s11", "s10", "s9", "s8", "s7"]);
    }

    #[test]
    fn conditional_session_title_skips_stale_and_identical_writes() {
        let db = test_db();
        let sessions = SessionRepo::new(db.clone());
        db.conn
            .lock()
            .unwrap()
            .execute(
                "insert into sessions (id, title, created_at, updated_at) values ('s', 'New chat', 1, 2)",
                [],
            )
            .unwrap();
        let original = sessions.get("s").unwrap().unwrap();
        assert!(!sessions
            .update_title_if_unchanged("s", "New chat", "New chat")
            .unwrap());
        assert!(!sessions
            .update_title_if_unchanged("s", "new chat", "Generated")
            .unwrap());
        assert_eq!(sessions.get("s").unwrap().unwrap(), original);
    }

    #[test]
    fn conditional_session_title_preserves_newer_metadata_bytes_and_revision() {
        let db = test_db();
        let sessions = SessionRepo::new(db.clone());
        let session = sessions.create("s", "New chat").unwrap();
        let metadata = r#"{ "characterId": "hero", "vendor": 18446744073709551617 }"#;
        db.conn
            .lock()
            .unwrap()
            .execute(
                "update sessions set metadata = ?1, updated_at = ?2 where id = 's'",
                params![metadata, i64::MAX],
            )
            .unwrap();
        assert!(sessions
            .update_title_if_unchanged("s", &session.title, "Generated")
            .unwrap());
        let (title, updated_at, raw): (String, i64, String) = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "select title, updated_at, metadata from sessions where id = 's'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(title, "Generated");
        assert_eq!(updated_at, i64::MAX);
        assert_eq!(raw, metadata);
    }

    #[test]
    fn backdated_messages_preserve_session_chronology() {
        let db = test_db();
        let sessions = SessionRepo::new(db.clone());
        let messages = MessageRepo::new(db);
        let mut msg = StoredMessage {
            id: "first".into(),
            session_id: "delayed".into(),
            role: "user".into(),
            content: "queued".into(),
            created_at: now_ms() - 10_000,
            metadata: serde_json::json!({}),
        };
        messages.insert_with_session("queued", &msg).unwrap();
        let first = sessions.get("delayed").unwrap().unwrap();
        assert_eq!(first.created_at, msg.created_at);
        assert_eq!(first.updated_at, first.created_at);
        msg.created_at -= 1;
        msg.id = "older".into();
        messages.insert_with_session("queued", &msg).unwrap();
        assert_eq!(sessions.get("delayed").unwrap().unwrap(), first);
        msg.id = "oldest".into();
        messages.insert(&msg).unwrap();
        assert_eq!(sessions.get("delayed").unwrap().unwrap(), first);
    }

    #[test]
    fn insert_with_session_rolls_back_together() {
        let db = test_db();
        let sessions = SessionRepo::new(db.clone());
        let messages = MessageRepo::new(db);
        let msg = StoredMessage {
            id: "m1".to_string(),
            session_id: "new".to_string(),
            role: "user".to_string(),
            content: "hello".to_string(),
            created_at: now_ms(),
            metadata: serde_json::json!({}),
        };
        sessions.create("new", "new").unwrap();
        // A duplicate message id fails after the session insert; neither row
        // may survive the failed transaction.
        messages.insert(&msg).unwrap();
        let other = StoredMessage {
            id: "m1".to_string(),
            session_id: "new-other".to_string(),
            ..msg.clone()
        };
        assert!(messages.insert_with_session("new-other", &other).is_err());
        assert!(sessions.get("new-other").unwrap().is_none());
        assert!(messages.list("new-other").unwrap().is_empty());

        // A fresh turn into an existing session creates exactly one message.
        messages
            .insert_with_session(
                "fresh",
                &StoredMessage {
                    id: "m2".to_string(),
                    session_id: "fresh".to_string(),
                    ..msg
                },
            )
            .unwrap();
        assert!(sessions.get("fresh").unwrap().is_some());
        assert_eq!(messages.list("fresh").unwrap().len(), 1);
    }

    #[test]
    fn message_list_page_walks_every_row_without_repeats() {
        let db = test_db();
        let sessions = SessionRepo::new(db.clone());
        let messages = MessageRepo::new(db.clone());
        sessions.create("s1", "Test").unwrap();
        sessions.create("s2", "Other").unwrap();
        for i in 0..7 {
            messages
                .insert(&StoredMessage {
                    id: format!("m{i}"),
                    session_id: "s1".to_string(),
                    role: "user".to_string(),
                    content: format!("msg {i}"),
                    created_at: 10 + i,
                    metadata: serde_json::json!({}),
                })
                .unwrap();
        }
        messages
            .insert(&StoredMessage {
                id: "other".to_string(),
                session_id: "s2".to_string(),
                role: "user".to_string(),
                content: "other".to_string(),
                created_at: 10,
                metadata: serde_json::json!({}),
            })
            .unwrap();

        let expected: Vec<String> = messages
            .list("s1")
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();

        let mut collected: Vec<String> = Vec::new();
        let mut cursor: Option<(i64, i64)> = None;
        loop {
            let page = messages.list_page("s1", 3, cursor).unwrap();
            let short = page.len() < 3;
            for (msg, rowid) in page {
                collected.push(msg.id);
                cursor = Some((msg.created_at, rowid));
            }
            if short {
                break;
            }
        }
        assert_eq!(collected, expected);
        assert!(!collected.iter().any(|id| id == "other"));
    }

    #[test]
    fn provider_repo_crud() {
        let db = test_db();
        let repo = ProviderRepo::new(db);
        let p = StoredProvider {
            id: "openrouter".to_string(),
            kind: ProviderKind::OpenAiCompatible,
            config: serde_json::json!({"base_url":"https://openrouter.ai/api/v1","api_key":"sk-test"}),
            enabled: true,
            updated_at: 1,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        };
        repo.upsert(&p).unwrap();
        let loaded = repo.get("openrouter").unwrap().unwrap();
        assert_eq!(loaded.id, "openrouter");
        assert_eq!(loaded.kind, ProviderKind::OpenAiCompatible);
        assert_eq!(loaded.config["base_url"], "https://openrouter.ai/api/v1");
        assert_eq!(repo.list().unwrap().len(), 1);
        assert!(repo.delete("openrouter").unwrap());
        assert!(repo.get("openrouter").unwrap().is_none());
    }

    #[test]
    fn sessions_messages_cascade() {
        let db = test_db();
        let sessions = SessionRepo::new(db.clone());
        let messages = MessageRepo::new(db);

        let s = sessions.create("s1", "Test").unwrap();
        assert_eq!(s.title, "Test");
        assert!(sessions.get("s1").unwrap().is_some());

        messages
            .insert(&StoredMessage {
                id: "m1".to_string(),
                session_id: "s1".to_string(),
                role: "user".to_string(),
                content: "Hello".to_string(),
                created_at: 10,
                metadata: serde_json::json!({"a":1}),
            })
            .unwrap();
        messages
            .insert(&StoredMessage {
                id: "m2".to_string(),
                session_id: "s1".to_string(),
                role: "assistant".to_string(),
                content: "Hi".to_string(),
                created_at: 20,
                metadata: serde_json::json!({}),
            })
            .unwrap();

        let listed = messages.list("s1").unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].content, "Hello");
        assert_eq!(listed[1].role, "assistant");

        assert!(sessions.update("s1", Some("Renamed"), None).unwrap());
        assert_eq!(sessions.get("s1").unwrap().unwrap().title, "Renamed");

        assert!(sessions.delete("s1").unwrap());
        assert!(sessions.get("s1").unwrap().is_none());
        assert!(messages.list("s1").unwrap().is_empty());
    }

    #[test]
    fn message_insert_rejects_ignored_writes_without_advancing_the_session() {
        for target in ["insert on messages", "update on sessions"] {
            let db = test_db();
            let sessions = SessionRepo::new(db.clone());
            let messages = MessageRepo::new(db.clone());
            let session = sessions.create("s1", "Test").unwrap();
            db.with_connection(|conn| {
                conn.execute_batch(&format!(
                    "create trigger ignore_write before {target} begin select raise(ignore); end;"
                ))?;
                Ok(())
            })
            .unwrap();
            let result = messages.insert(&StoredMessage {
                id: "m1".into(),
                session_id: session.id.clone(),
                role: "assistant".into(),
                content: "answer".into(),
                created_at: session.updated_at + 1_000,
                metadata: serde_json::json!({"turnOutcome": "pending"}),
            });
            assert!(result.is_err(), "ignored {target} must fail");
            assert!(messages.get("m1").unwrap().is_none());
            assert_eq!(sessions.get("s1").unwrap(), Some(session));
        }
    }

    // ROOT CAUSE:
    //
    // `MessageRepo::insert` inserted the message in one autocommit statement and
    // touched `sessions.updated_at` in a second. If the touch failed, the
    // message survived without the revision bump, corrupting session ordering
    // and LWW conflict decisions.
    #[test]
    fn message_insert_rolls_back_when_session_touch_fails() {
        let db = test_db();
        let sessions = SessionRepo::new(db.clone());
        let messages = MessageRepo::new(db.clone());

        let session = sessions.create("s1", "Test").unwrap();
        // Fault injection at the persistence boundary: abort the session touch
        // after the message insert has had a chance to commit on its own.
        db.with_connection(|conn| {
            conn.execute_batch(
                "create trigger block_session_touch before update on sessions
                 begin
                     select raise(abort, 'session touch blocked');
                 end;",
            )?;
            Ok(())
        })
        .unwrap();

        let err = messages
            .insert(&StoredMessage {
                id: "m1".to_string(),
                session_id: "s1".to_string(),
                role: "user".to_string(),
                content: "Hello".to_string(),
                created_at: session.updated_at + 1_000,
                metadata: serde_json::json!({}),
            })
            .expect_err("session touch failure must propagate");
        assert!(
            err.to_string().contains("session touch blocked"),
            "unexpected error: {err:#}"
        );

        assert!(
            messages.get("m1").unwrap().is_none(),
            "message must not survive a failed session touch"
        );
        assert_eq!(
            sessions.get("s1").unwrap().unwrap().updated_at,
            session.updated_at,
            "session revision must not change when the touch fails"
        );
    }

    #[test]
    fn insert_with_new_session_rolls_back_when_final_touch_fails() {
        let db = test_db();
        let sessions = SessionRepo::new(db.clone());
        let messages = MessageRepo::new(db.clone());
        db.with_connection(|conn| {
            conn.execute_batch(
                "create trigger block_session_touch before update on sessions
                 begin
                     select raise(abort, 'session touch blocked');
                 end;",
            )?;
            Ok(())
        })
        .unwrap();
        let msg = StoredMessage {
            id: "m-final".to_string(),
            session_id: "s-final".to_string(),
            role: "user".to_string(),
            content: "Hello".to_string(),
            created_at: 1_700_000_000_000,
            metadata: serde_json::json!({}),
        };
        let err = messages
            .insert_with_session("Final title", &msg)
            .expect_err("final session touch failure must propagate");
        assert!(
            err.to_string().contains("session touch blocked"),
            "unexpected error: {err:#}"
        );
        assert!(sessions.get("s-final").unwrap().is_none());
        assert!(messages.get("m-final").unwrap().is_none());
        assert!(messages.list("s-final").unwrap().is_empty());

        db.with_connection(|conn| {
            conn.execute_batch("drop trigger block_session_touch;")?;
            Ok(())
        })
        .unwrap();
        messages.insert_with_session("Final title", &msg).unwrap();
        let session = sessions.get("s-final").unwrap().unwrap();
        assert_eq!(session.title, "Final title");
        assert_eq!(session.created_at, msg.created_at);
        assert_eq!(session.updated_at, msg.created_at);
        let stored = messages.list("s-final").unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].id, "m-final");
        assert_eq!(stored[0].content, "Hello");
        assert_eq!(stored[0].created_at, msg.created_at);
    }

    #[test]
    fn fresh_database_is_schema_v7_with_memory_and_scrub_tables() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("fresh.sqlite");
        let db = Database::open(&path).expect("open db");

        let version: i32 = db
            .with_connection(|c| Ok(c.query_row("PRAGMA user_version", [], |row| row.get(0))?))
            .expect("read user_version");
        assert_eq!(version, SCHEMA_VERSION);

        let summaries = SummaryRepo::new(db.clone());
        summaries
            .insert(&StoredSummary {
                id: "sum1".to_string(),
                day: "2026-11-10".to_string(),
                content: "did things".to_string(),
                source_session_ids: vec!["s1".to_string()],
                token_estimate: 4,
                created_at: 10,
                character_id: None,
                universe_id: None,
            })
            .unwrap();
        assert_eq!(summaries.count().unwrap(), 1);

        let journal = JournalRepo::new(db);
        let id = journal.append("note", "hello", None).unwrap();
        assert!(!id.is_empty());
        assert_eq!(journal.count().unwrap(), 1);
    }

    #[test]
    fn migration_from_v1_recreates_memory_tables_and_keeps_data() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("upgrade.sqlite");
        {
            let db = Database::open(&path).expect("open db");
            SessionRepo::new(db.clone())
                .create("keep-me", "Legacy session")
                .expect("seed session");
            // Simulate a v1 file: drop the v2 objects and reset user_version.
            db.with_connection(|c| {
                c.execute_batch(
                    "drop table if exists summaries;
                     drop table if exists journal_entries;
                     drop index if exists idx_summaries_day;
                     drop index if exists idx_journal_created;",
                )?;
                c.pragma_update(None, "user_version", 1_i32)?;
                Ok(())
            })
            .expect("downgrade to v1");
        }

        let db = Database::open(&path).expect("reopen and migrate");
        let version: i32 = db
            .with_connection(|c| Ok(c.query_row("PRAGMA user_version", [], |row| row.get(0))?))
            .expect("read user_version");
        assert_eq!(version, SCHEMA_VERSION);

        // v1 data survived the upgrade.
        let session = SessionRepo::new(db.clone());
        assert_eq!(
            session.get("keep-me").unwrap().unwrap().title,
            "Legacy session"
        );

        // v2 tables are usable.
        let summaries = SummaryRepo::new(db.clone());
        assert_eq!(summaries.count().unwrap(), 0);
        let journal = JournalRepo::new(db);
        assert_eq!(journal.count().unwrap(), 0);
    }

    #[test]
    fn migration_is_idempotent_on_reopen() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("reopen.sqlite");
        {
            let db = Database::open(&path).expect("open db");
            JournalRepo::new(db)
                .append("note", "persisted", None)
                .expect("append");
        }
        let db = Database::open(&path).expect("reopen");
        let version: i32 = db
            .with_connection(|c| Ok(c.query_row("PRAGMA user_version", [], |row| row.get(0))?))
            .expect("read user_version");
        assert_eq!(version, SCHEMA_VERSION);
        let entries = JournalRepo::new(db).list_recent(10).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].content, "persisted");
    }

    #[test]
    fn summary_repo_insert_list_recent_and_by_day() {
        let db = test_db();
        let repo = SummaryRepo::new(db);
        let summary = |id: &str, day: &str, created_at: i64| StoredSummary {
            id: id.to_string(),
            day: day.to_string(),
            content: format!("summary for {day}"),
            source_session_ids: vec!["s-a".to_string(), "s-b".to_string()],
            token_estimate: 42,
            created_at,
            character_id: None,
            universe_id: None,
        };
        repo.insert(&summary("a", "2026-11-08", 100)).unwrap();
        repo.insert(&summary("b", "2026-11-09", 200)).unwrap();
        repo.insert(&summary("c", "2026-11-09", 300)).unwrap();
        repo.insert(&summary("d", "2026-11-10", 400)).unwrap();

        assert_eq!(repo.count().unwrap(), 4);

        let recent = repo.list_recent(2).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].day, "2026-11-10");
        assert_eq!(recent[1].day, "2026-11-09");
        assert_eq!(recent[1].id, "c"); // newest created_at first within a day

        let by_day = repo.list_by_day("2026-11-09").unwrap();
        assert_eq!(by_day.len(), 2);
        assert_eq!(by_day[0].id, "b");
        assert_eq!(by_day[1].id, "c");
        assert_eq!(
            by_day[0].source_session_ids,
            vec!["s-a".to_string(), "s-b".to_string()]
        );
        assert_eq!(by_day[0].token_estimate, 42);

        assert!(repo.list_by_day("1999-01-01").unwrap().is_empty());
    }

    #[test]
    fn summary_repo_delete_removes_one_row_by_id() {
        let db = test_db();
        let repo = SummaryRepo::new(db);
        for id in ["a", "b"] {
            repo.upsert(&StoredSummary {
                id: id.to_string(),
                day: "2026-11-25".to_string(),
                content: "x".to_string(),
                source_session_ids: vec![],
                token_estimate: 0,
                created_at: 1,
                character_id: None,
                universe_id: None,
            })
            .unwrap();
        }
        assert!(repo.delete("a").unwrap());
        assert!(!repo.delete("a").unwrap());
        assert_eq!(repo.count().unwrap(), 1);
        assert_eq!(repo.list_recent(10).unwrap()[0].id, "b");
    }

    #[test]
    fn journal_repo_delete_only_removes_the_named_entry() {
        let db = test_db();
        let repo = JournalRepo::new(db);
        let gone = repo.append("note", "forget me", None).unwrap();
        let kept = repo.append("note", "keep me", None).unwrap();
        assert!(repo.delete(&gone).unwrap());
        assert!(!repo.delete(&gone).unwrap());
        assert_eq!(repo.count().unwrap(), 1);
        assert_eq!(repo.list_recent(10).unwrap()[0].id, kept);
    }

    #[test]
    fn summary_repo_prune_keeps_newest_365_distinct_days() {
        let db = test_db();
        let repo = SummaryRepo::new(db);
        // 400 distinct days: 2024-000 .. 2024-399 (fixed-width keys sort lexically).
        for i in 0..400 {
            repo.insert(&StoredSummary {
                id: format!("s-{i:03}"),
                day: format!("2024-{i:03}"),
                content: format!("day {i}"),
                source_session_ids: vec![],
                token_estimate: 1,
                created_at: i64::from(i),
                character_id: None,
                universe_id: None,
            })
            .unwrap();
        }
        // A second summary on the newest day must survive the prune.
        repo.insert(&StoredSummary {
            id: "dup".to_string(),
            day: "2024-399".to_string(),
            content: "dup".to_string(),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: 1000,
            character_id: None,
            universe_id: None,
        })
        .unwrap();
        assert_eq!(repo.count().unwrap(), 401);

        let deleted = repo.prune_over_days(365).unwrap();
        assert_eq!(deleted, 35);
        assert_eq!(repo.count().unwrap(), 366);
        assert_eq!(repo.list_by_day("2024-034").unwrap().len(), 0);
        assert_eq!(repo.list_by_day("2024-035").unwrap().len(), 1);
        assert_eq!(repo.list_by_day("2024-399").unwrap().len(), 2);
    }

    #[test]
    fn journal_repo_appends_and_reads_back() {
        let db = test_db();
        let repo = JournalRepo::new(db);

        assert!(repo.append("bogus", "x", None).is_err());
        assert!(repo.append("note", "   ", None).is_err());

        let id1 = repo.append("note", "first", None).unwrap();
        let id2 = repo
            .append("milestone", "second", Some(&[0.5_f32, 1.25, -0.75]))
            .unwrap();
        let id3 = repo.append("dream", "third", None).unwrap();
        let id4 = repo.append("summary", "fourth", None).unwrap();

        assert_eq!(repo.count().unwrap(), 4);

        let recent = repo.list_recent(2).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].id, id4);
        assert_eq!(recent[1].id, id3);

        let all = repo.list_between(0, i64::MAX, 10).unwrap();
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].id, id1);
        assert_eq!(all[1].id, id2);
        assert_eq!(all[3].id, id4);
        assert_eq!(all[1].embedding, Some(vec![0.5_f32, 1.25, -0.75]));
        assert_eq!(all[0].embedding, None);
        assert_eq!(all[0].kind, "note");
        // Append-only rows are never mutated: updated_at == created_at.
        assert!(all.iter().all(|e| e.updated_at == e.created_at));

        // Far-future window excludes everything.
        assert!(repo
            .list_between(i64::MAX - 1, i64::MAX, 10)
            .unwrap()
            .is_empty());
        // Limited windows respect the limit.
        assert_eq!(repo.list_between(0, i64::MAX, 2).unwrap().len(), 2);
    }

    #[test]
    fn new_row_id_is_unique_in_a_tight_loop() {
        // Regression: the old time+pid scheme collided within a single clock
        // tick, causing INSERT to fail UNIQUE and lose the row.
        use std::collections::HashSet;
        let ids: HashSet<String> = (0..20_000).map(|_| new_row_id()).collect();
        assert_eq!(ids.len(), 20_000, "new_row_id() produced duplicate ids");
    }

    #[test]
    fn journal_append_many_in_tight_loop_persists_every_row() {
        // End-to-end: rapid appends must not silently fail on a duplicate key.
        let repo = JournalRepo::new(test_db());
        for i in 0..500 {
            repo.append("note", &format!("entry {i}"), None).unwrap();
        }
        assert_eq!(repo.count().unwrap(), 500);
    }

    #[test]
    fn session_search_case_insensitive_escaped_and_limited() {
        let db = test_db();
        let sessions = SessionRepo::new(db);
        sessions.create("a", "Rust UI Megathread").unwrap();
        sessions.create("b", "rust notes").unwrap();
        sessions.create("c", "100% complete").unwrap();
        sessions.create("d", "under_score").unwrap();
        sessions.create("e", "unrelated").unwrap();

        assert_eq!(sessions.search("rust").unwrap().len(), 2);
        assert_eq!(sessions.search("RUST").unwrap().len(), 2);
        assert_eq!(sessions.search("").unwrap().len(), 0);
        assert_eq!(sessions.search("   ").unwrap().len(), 0);
        // LIKE wildcards in the query match literally.
        assert_eq!(sessions.search("100%").unwrap().len(), 1);
        assert_eq!(sessions.search("%").unwrap().len(), 1);
        assert_eq!(sessions.search("under_score").unwrap().len(), 1);
        assert_eq!(sessions.search("_").unwrap().len(), 1);
        assert_eq!(sessions.search("zzz").unwrap().len(), 0);
    }

    #[test]
    fn session_search_caps_at_50_rows() {
        let db = test_db();
        let sessions = SessionRepo::new(db);
        for i in 0..55 {
            sessions
                .create(&format!("s-{i:02}"), &format!("common topic {i:02}"))
                .unwrap();
        }
        assert_eq!(sessions.search("common topic").unwrap().len(), 50);
    }

    #[test]
    fn migration_v3_memory_embeddings_applies_and_is_idempotent() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("v3.sqlite");
        let vector_json = "[ 0.1, 0.2, 0.3 ]";
        {
            // Construct v3 directly: no scope columns, scrub log or later tables.
            let conn = Connection::open(&path).expect("create legacy db");
            conn.execute_batch(
                "create table settings (
                    key text primary key, value text not null, updated_at integer not null
                 );
                 create table providers (
                    id text primary key, kind text not null, config text not null,
                    enabled integer not null default 1, updated_at integer not null
                 );
                 create table sessions (
                    id text primary key, title text not null default '',
                    created_at integer not null, updated_at integer not null,
                    metadata text not null default '{}'
                 );
                 create table messages (
                    id text primary key,
                    session_id text not null references sessions(id) on delete cascade,
                    role text not null, content text not null, created_at integer not null,
                    metadata text not null default '{}'
                 );
                 create index idx_messages_session_id on messages(session_id);
                 create index idx_messages_created_at on messages(created_at);
                 create table summaries (
                    id text primary key, day text not null, content text not null,
                    source_session_ids text not null default '[]',
                    token_estimate integer not null default 0, created_at integer not null
                 );
                 create index idx_summaries_day on summaries(day);
                 create table journal_entries (
                    id text primary key, kind text not null default 'note',
                    content text not null, embedding text,
                    created_at integer not null, updated_at integer not null
                 );
                 create index idx_journal_created on journal_entries(created_at);
                 create table memory_embeddings (
                    id text primary key, kind text not null, content text not null,
                    vector text not null, created_at integer not null
                 );
                 create index idx_mem_emb_kind on memory_embeddings(kind);
                 PRAGMA user_version = 3;",
            )
            .expect("create v3 schema");
            conn.execute(
                "insert into journal_entries values ('j1', 'note', 'embedded', ?1, 5, 7)",
                [vector_json],
            )
            .expect("seed legacy journal");
            conn.execute(
                "insert into memory_embeddings values ('j1', 'journal', 'embedded', ?1, 5)",
                [vector_json],
            )
            .expect("seed legacy journal index");
            // v5 intentionally invalidates only obsolete day-keyed summary indexes.
            conn.execute_batch(
                "insert into summaries values ('s1', '2026-11-10', 'daily', '[]', 1, 9);
                 insert into memory_embeddings
                 values ('summary:2026-11-10', 'summary', 'daily', '[1.0]', 9);",
            )
            .expect("seed obsolete summary index");
        }
        for phase in ["migrate v3", "reopen migrated db"] {
            let db = Database::open(&path).expect(phase);
            let version: i32 = db
                .with_connection(|c| Ok(c.query_row("PRAGMA user_version", [], |row| row.get(0))?))
                .expect("read user_version");
            assert_eq!(version, SCHEMA_VERSION);
            let table_count: i64 = db
                .with_connection(|c| {
                    Ok(c.query_row(
                        "select count(*) from sqlite_master where type = 'table'
                         and name in ('memory_embeddings', 'journal_entries', 'summaries', 'scrub_runs')",
                        [],
                        |row| row.get(0),
                    )?)
                })
                .expect("inspect sqlite_master");
            assert_eq!(table_count, 4);
            db.with_connection(|conn| {
                let journal = conn.query_row(
                    "select id, kind, content, cast(embedding as blob), created_at, updated_at,
                            character_id, universe_id from journal_entries",
                    [],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, Vec<u8>>(3)?,
                            row.get::<_, i64>(4)?,
                            row.get::<_, i64>(5)?,
                            row.get::<_, Option<String>>(6)?,
                            row.get::<_, Option<String>>(7)?,
                        ))
                    },
                )?;
                assert_eq!(
                    journal,
                    (
                        "j1".to_string(),
                        "note".to_string(),
                        "embedded".to_string(),
                        vector_json.as_bytes().to_vec(),
                        5,
                        7,
                        None,
                        None,
                    ),
                    "{phase}"
                );
                let vector_bytes: Vec<u8> = conn.query_row(
                    "select cast(vector as blob) from memory_embeddings where id = 'j1'",
                    [],
                    |row| row.get(0),
                )?;
                assert_eq!(vector_bytes, vector_json.as_bytes(), "{phase}");
                let journal_count: i64 =
                    conn.query_row("select count(*) from journal_entries", [], |row| row.get(0))?;
                assert_eq!(journal_count, 1);
                let summary: (String, String, String, String, i64, i64) = conn.query_row(
                    "select id, day, content, source_session_ids, token_estimate, created_at
                     from summaries",
                    [],
                    |row| {
                        Ok((
                            row.get(0)?,
                            row.get(1)?,
                            row.get(2)?,
                            row.get(3)?,
                            row.get(4)?,
                            row.get(5)?,
                        ))
                    },
                )?;
                assert_eq!(
                    summary,
                    (
                        "s1".to_string(),
                        "2026-11-10".to_string(),
                        "daily".to_string(),
                        "[]".to_string(),
                        1,
                        9,
                    )
                );
                Ok(())
            })
            .expect("inspect preserved legacy fields and vector bytes");
            let rows: Vec<MemoryEmbeddingRecord> = db
                .with_connection(|conn| {
                    let mut stmt = conn.prepare(
                        "select id, kind, content, vector, created_at
                         from memory_embeddings order by created_at desc, rowid desc limit ?1",
                    )?;
                    let rows = stmt.query_map(params![10_i64], read_embedding_row)?;
                    let mut out = Vec::new();
                    for row in rows {
                        out.push(row?);
                    }
                    let collected: Result<Vec<MemoryEmbeddingRecord>> = out.into_iter().collect();
                    collected
                })
                .expect("list");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].id, "j1");
            assert_eq!(rows[0].kind, "journal");
            assert_eq!(rows[0].content, "embedded");
            assert_eq!(rows[0].vector, vec![0.1_f32, 0.2, 0.3]);
            assert_eq!(rows[0].created_at, 5);
        }
    }

    #[test]
    fn memory_embedding_repo_upsert_list_filter_delete() {
        let db = test_db();
        let repo = MemoryEmbeddingRepo::new(db.clone());
        let journal = JournalRepo::new(db.clone());
        let j1 = journal.append("note", "first journal", None).unwrap();
        let j2 = journal.append("note", "second journal", None).unwrap();
        SummaryRepo::new(db.clone())
            .insert(&StoredSummary {
                id: "2026-11-09".to_string(),
                day: "2026-11-09".to_string(),
                content: "daily summary".to_string(),
                source_session_ids: vec![],
                token_estimate: 2,
                created_at: 20,
                character_id: None,
                universe_id: None,
            })
            .unwrap();
        for (id, kind, content, created_at) in [
            (j1.as_str(), "journal", "first journal", 10_i64),
            ("summary:2026-11-09", "summary", "daily summary", 20_i64),
            (j2.as_str(), "journal", "second journal", 30_i64),
        ] {
            repo.upsert(&MemoryEmbeddingRecord {
                id: id.to_string(),
                kind: kind.to_string(),
                content: content.to_string(),
                vector: vec![1.0, 0.0],
                created_at,
            })
            .expect("upsert");
        }
        assert_eq!(repo.count().unwrap(), 3);
        let journals = repo
            .list_for_prompt(10, Some("journal"), &SummaryScope::all())
            .unwrap();
        assert_eq!(
            journals.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec![j2.as_str(), j1.as_str()]
        );
        let summaries = repo
            .list_for_prompt(10, Some("summary"), &SummaryScope::all())
            .unwrap();
        assert_eq!(
            summaries.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["summary:2026-11-09"]
        );
        let all = repo
            .list_for_prompt(10, None, &SummaryScope::all())
            .unwrap();
        assert_eq!(
            all.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec![j2.as_str(), "summary:2026-11-09", j1.as_str()]
        );
        // Prompt candidates must match live source text, including after an index overwrite.
        db.with_connection(|conn| {
            conn.execute(
                "update journal_entries set content = ?1 where id = ?2",
                params!["updated", j1],
            )?;
            Ok(())
        })
        .unwrap();
        // Upsert overwrites by id.
        repo.upsert(&MemoryEmbeddingRecord {
            id: j1.clone(),
            kind: "journal".to_string(),
            content: "updated".to_string(),
            vector: vec![0.0, 1.0],
            created_at: 40,
        })
        .unwrap();
        assert_eq!(repo.count().unwrap(), 3);
        let all = repo
            .list_for_prompt(10, None, &SummaryScope::all())
            .unwrap();
        assert_eq!(all[0].id, j1);
        assert_eq!(all[0].content, "updated");
        assert_eq!(all[0].vector, vec![0.0_f32, 1.0]);
        assert_eq!(all[0].created_at, 40);
        assert_eq!(
            all.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec![j1.as_str(), j2.as_str(), "summary:2026-11-09"]
        );
        assert!(repo.delete(&j1).unwrap());
        assert!(!repo.delete(&j1).unwrap());
        assert_eq!(repo.count().unwrap(), 2);
        let remaining = repo
            .list_for_prompt(10, None, &SummaryScope::all())
            .unwrap();
        assert_eq!(
            remaining.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec![j2.as_str(), "summary:2026-11-09"]
        );
    }

    #[test]
    fn prompt_scope_precedes_limit_and_tracks_source_lifetime() {
        let db = test_db();
        let journal = JournalRepo::new(db.clone());
        let index = MemoryEmbeddingRepo::new(db.clone());
        let global = journal.append("note", "global", None).unwrap();
        let private = journal
            .append_scoped(
                "note",
                "private",
                Some(&[0.5]),
                &JournalScope {
                    character_id: Some("a".into()),
                    universe_id: Some("u".into()),
                },
            )
            .unwrap();
        index
            .upsert(&MemoryEmbeddingRecord {
                id: "orphan".into(),
                kind: "journal".into(),
                content: "unknown".into(),
                vector: vec![1.0],
                created_at: i64::MAX,
            })
            .unwrap();
        let latest = |character: Option<&str>, universe: Option<&str>| {
            index
                .list_for_prompt(
                    1,
                    None,
                    &SummaryScope {
                        character_id: character.map(str::to_owned),
                        universe_id: universe.map(str::to_owned),
                    },
                )
                .unwrap()
                .pop()
                .unwrap()
                .id
        };
        assert_eq!(latest(None, None), global);
        assert_eq!(latest(None, Some("u")), global);
        assert_eq!(latest(Some("a"), None), global);
        assert_eq!(latest(Some("b"), Some("u")), global);
        assert_eq!(latest(Some("a"), Some("u")), private);
        db.with_connection(|c| retag_universe(c, "u", "v")).unwrap();
        assert_eq!(latest(Some("a"), Some("u")), global);
        assert_eq!(latest(Some("a"), Some("v")), private);
        journal.delete(&private).unwrap();
        assert_eq!(latest(Some("a"), Some("v")), global);
        assert_eq!(index.count().unwrap(), 2);

        // Recreate a residual index row after its source has been deleted.
        index
            .upsert(&MemoryEmbeddingRecord {
                id: private.clone(),
                kind: "journal".into(),
                content: "private".into(),
                vector: vec![0.5],
                created_at: i64::MAX,
            })
            .unwrap();
        let (source_exists, embedding_exists): (bool, bool) = db
            .with_connection(|conn| {
                Ok(conn.query_row(
                    "select exists(select 1 from journal_entries where id = ?1),
                            exists(select 1 from memory_embeddings where id = ?1)",
                    params![private],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .unwrap();
        assert!(!source_exists);
        assert!(embedding_exists);
        assert_eq!(index.count().unwrap(), 3);

        // Public retrieval excludes residual rows before applying its limit.
        assert_eq!(latest(Some("a"), Some("v")), global);
        let candidates = index
            .list_for_prompt(
                10,
                None,
                &SummaryScope {
                    character_id: Some("a".into()),
                    universe_id: Some("v".into()),
                },
            )
            .unwrap();
        assert_eq!(
            candidates
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec![global.as_str()]
        );
    }

    // Contract: `SummaryRepo::upsert` replaces a same-id block in place, so a
    // re-sent block never fails on the primary key and never duplicates.
    #[test]
    fn summary_repo_upsert_replaces_by_id() {
        let db = test_db();
        let repo = SummaryRepo::new(db);
        repo.upsert(&StoredSummary {
            id: "sum-1".to_string(),
            day: "2026-11-10".to_string(),
            content: "first".to_string(),
            source_session_ids: vec!["s1".to_string()],
            token_estimate: 4,
            created_at: 10,
            character_id: None,
            universe_id: None,
        })
        .expect("first upsert");
        repo.upsert(&StoredSummary {
            id: "sum-1".to_string(),
            day: "2026-11-10".to_string(),
            content: "second".to_string(),
            source_session_ids: vec![],
            token_estimate: 9,
            created_at: 20,
            character_id: None,
            universe_id: None,
        })
        .expect("same-id upsert replaces");

        assert_eq!(repo.count().unwrap(), 1);
        let rows = repo.list_by_day("2026-11-10").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].content, "second");
        assert_eq!(rows[0].token_estimate, 9);
        assert_eq!(rows[0].created_at, 20);
        assert!(rows[0].source_session_ids.is_empty());
    }

    // Contract (R-047): a scoped row round-trips its character/universe;
    // NULL rows (legacy/global) are visible under every scope, while a
    // non-NULL row is visible only to its own scope.
    #[test]
    fn summary_repo_scope_round_trips_and_global_rows_match_all() {
        let db = test_db();
        let repo = SummaryRepo::new(db);
        let mk = |id: &str, character_id: Option<&str>, universe_id: Option<&str>| StoredSummary {
            id: id.to_string(),
            day: "2026-11-10".to_string(),
            content: format!("body {id}"),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: 1,
            character_id: character_id.map(str::to_string),
            universe_id: universe_id.map(str::to_string),
        };
        repo.insert(&mk("global", None, None)).unwrap();
        repo.insert(&mk("hero-u1", Some("hero"), Some("u1")))
            .unwrap();
        repo.insert(&mk("hero-u2", Some("hero"), Some("u2")))
            .unwrap();
        repo.insert(&mk("villain-u1", Some("villain"), Some("u1")))
            .unwrap();

        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        let rows: Vec<_> = repo
            .list_by_day("2026-11-10")
            .unwrap()
            .into_iter()
            .filter(|row| hero_u1.matches(row))
            .collect();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["global", "hero-u1"]);
        assert_eq!(rows[1].character_id.as_deref(), Some("hero"));
        assert_eq!(rows[1].universe_id.as_deref(), Some("u1"));

        // Round-trip through serde (the stmm.list wire shape): scoped ids
        // survive, global rows omit the keys entirely.
        let scoped_json = serde_json::to_value(&rows[1]).unwrap();
        assert_eq!(scoped_json["character_id"], "hero");
        assert_eq!(scoped_json["universe_id"], "u1");
        let global_json = serde_json::to_value(&rows[0]).unwrap();
        assert!(global_json.get("character_id").is_none());
        assert!(global_json.get("universe_id").is_none());

        // Unscoped list sees everything; a character-only scope still
        // admits the global row plus both hero rows.
        assert_eq!(repo.list_by_day("2026-11-10").unwrap().len(), 4);
        let hero_only = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: None,
        };
        let rows = repo.list_recent_scoped(10, &hero_only).unwrap();
        assert_eq!(rows.len(), 3);

        // A partial summary is global only along its NULL dimension.
        let hero_partial = mk("hero-partial", Some("hero"), None);
        let u1_partial = mk("u1-partial", None, Some("u1"));
        let villain_partial = mk("villain-partial", Some("villain"), None);
        let u2_partial = mk("u2-partial", None, Some("u2"));
        for row in [&hero_partial, &u1_partial, &villain_partial, &u2_partial] {
            repo.insert(row).unwrap();
        }

        assert_eq!(
            repo.list_recent_scoped(10, &hero_u1).unwrap(),
            [
                u1_partial,
                hero_partial,
                mk("hero-u1", Some("hero"), Some("u1")),
                mk("global", None, None),
            ]
        );
        let villain_u2 = SummaryScope {
            character_id: Some("villain".to_string()),
            universe_id: Some("u2".to_string()),
        };
        assert_eq!(
            repo.list_recent_scoped(10, &villain_u2).unwrap(),
            [u2_partial, villain_partial, mk("global", None, None)]
        );
    }

    // Contract: `list_recent_scoped` applies the scope before LIMIT, so
    // an older scoped row is not crowded out by newer non-matching rows
    // (the `list_recent(limit)`-then-filter bug via `stmm.list`).
    #[test]
    fn list_recent_scoped_filters_before_limit() {
        let db = test_db();
        let repo = SummaryRepo::new(db);
        let mk = |id: &str, day: &str, created_at: i64| StoredSummary {
            id: id.to_string(),
            day: day.to_string(),
            content: format!("body {id}"),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at,
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        repo.insert(&mk("scoped-old", "2026-01-01", 10)).unwrap();
        for (id, day, created_at) in [
            ("other-1", "2026-02-01", 20),
            ("other-2", "2026-02-02", 30),
            ("other-3", "2026-02-03", 40),
        ] {
            let mut row = mk(id, day, created_at);
            row.character_id = Some("villain".to_string());
            repo.insert(&row).unwrap();
        }

        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        let rows = repo.list_recent_scoped(2, &hero_u1).unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["scoped-old"]);
    }

    // Contract (GOE / R-047): a `Some` scope still admits NULL (global)
    // rows when filtering before LIMIT; a `None` dimension imposes no
    // constraint, so an all-`None` scope admits every row.
    #[test]
    fn list_recent_scoped_admits_global_rows_and_none_scope_admits_all() {
        let db = test_db();
        let repo = SummaryRepo::new(db);
        let mk = |id: &str,
                  day: &str,
                  created_at: i64,
                  character_id: Option<&str>,
                  universe_id: Option<&str>| StoredSummary {
            id: id.to_string(),
            day: day.to_string(),
            content: format!("body {id}"),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at,
            character_id: character_id.map(str::to_string),
            universe_id: universe_id.map(str::to_string),
        };
        repo.insert(&mk("global-old", "2026-01-01", 10, None, None))
            .unwrap();
        repo.insert(&mk("hero-u2", "2026-01-15", 15, Some("hero"), Some("u2")))
            .unwrap();
        repo.insert(&mk("hero-mid", "2026-02-01", 20, Some("hero"), Some("u1")))
            .unwrap();
        repo.insert(&mk(
            "villain-1",
            "2026-03-01",
            30,
            Some("villain"),
            Some("u1"),
        ))
        .unwrap();
        repo.insert(&mk(
            "villain-2",
            "2026-03-02",
            40,
            Some("villain"),
            Some("u1"),
        ))
        .unwrap();

        let hero_u1 = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: Some("u1".to_string()),
        };
        // Filter-before-LIMIT + GOE: the global row survives alongside
        // the scoped row despite two newer villain rows; the hero/u2
        // row is excluded by the universe dimension.
        let rows = repo.list_recent_scoped(2, &hero_u1).unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["hero-mid", "global-old"]);
        assert_eq!(repo.list_recent_scoped(10, &hero_u1).unwrap().len(), 2);

        // `None` universe imposes no constraint: both hero rows plus
        // the global row match a character-only scope.
        let hero_only = SummaryScope {
            character_id: Some("hero".to_string()),
            universe_id: None,
        };
        let rows = repo.list_recent_scoped(10, &hero_only).unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["hero-mid", "hero-u2", "global-old"]);

        // All-`None` scope admits everything.
        assert_eq!(
            repo.list_recent_scoped(10, &SummaryScope::all())
                .unwrap()
                .len(),
            5
        );
    }

    // Contract (T3-5b :56, v13): retag_universe moves every row tagged
    // `u-old` to `u-new` across all three universe-scoped tables, leaves
    // other-universe and NULL-scoped rows untouched, preserves journal
    // timestamps (append-only invariant), and is idempotent.
    #[test]
    fn retag_universe_moves_only_matching_rows_and_is_idempotent() {
        let db = test_db();
        let journal = JournalRepo::new(db.clone());
        let old_id = journal
            .append_scoped(
                "note",
                "old universe entry",
                None,
                &JournalScope {
                    character_id: Some("hero".to_string()),
                    universe_id: Some("u-old".to_string()),
                },
            )
            .unwrap();
        journal
            .append_scoped(
                "note",
                "other universe entry",
                None,
                &JournalScope {
                    character_id: Some("hero".to_string()),
                    universe_id: Some("u-other".to_string()),
                },
            )
            .unwrap();
        journal.append("note", "global entry", None).unwrap();

        let summaries = SummaryRepo::new(db.clone());
        let mk_summary = |id: &str, universe_id: Option<&str>| StoredSummary {
            id: id.to_string(),
            day: "2026-11-10".to_string(),
            content: format!("body {id}"),
            source_session_ids: vec!["s1".to_string()],
            token_estimate: 1,
            created_at: 1,
            character_id: Some("hero".to_string()),
            universe_id: universe_id.map(str::to_string),
        };
        summaries
            .insert(&mk_summary("sum-old", Some("u-old")))
            .unwrap();
        summaries
            .insert(&mk_summary("sum-other", Some("u-other")))
            .unwrap();
        summaries.insert(&mk_summary("sum-global", None)).unwrap();

        let echoes = EchoChipRepo::new(db.clone());
        let mk_chip = |id: &str, universe_id: Option<&str>| StoredEchoChip {
            id: id.to_string(),
            character_id: "hero".to_string(),
            universe_id: universe_id.map(str::to_string),
            chip_json: format!("{{\"id\":\"{id}\"}}"),
            created_at: 1,
        };
        echoes
            .insert_chip(&mk_chip("chip-old", Some("u-old")))
            .unwrap();
        echoes
            .insert_chip(&mk_chip("chip-other", Some("u-other")))
            .unwrap();
        echoes.insert_chip(&mk_chip("chip-global", None)).unwrap();

        // Scoped echo reads (R-047 semantics): u-old sees old + global.
        let scoped = echoes
            .list_by_character_scoped("hero", Some("u-old"))
            .unwrap();
        let mut ids: Vec<&str> = scoped.iter().map(|c| c.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec!["chip-global", "chip-old"]);

        let counts = db
            .with_connection(|conn| retag_universe(conn, "u-old", "u-new"))
            .unwrap();
        assert_eq!(
            counts,
            RetaggedArtifacts {
                journal_entries: 1,
                summaries: 1,
                echo_chips: 1,
            }
        );

        let entries = journal.list_recent(10).unwrap();
        let moved = entries.iter().find(|e| e.id == old_id).unwrap();
        assert_eq!(moved.universe_id.as_deref(), Some("u-new"));
        assert_eq!(moved.content, "old universe entry");
        assert_eq!(
            moved.updated_at, moved.created_at,
            "retag must not mutate journal timestamps"
        );
        let by_content: Vec<(&str, Option<&str>)> = entries
            .iter()
            .map(|e| (e.content.as_str(), e.universe_id.as_deref()))
            .collect();
        assert!(by_content.contains(&("other universe entry", Some("u-other"))));
        assert!(by_content.contains(&("global entry", None)));

        let rows = summaries.list_by_day("2026-11-10").unwrap();
        let by_id: Vec<(&str, Option<&str>)> = rows
            .iter()
            .map(|r| (r.id.as_str(), r.universe_id.as_deref()))
            .collect();
        assert!(by_id.contains(&("sum-old", Some("u-new"))));
        assert!(by_id.contains(&("sum-other", Some("u-other"))));
        assert!(by_id.contains(&("sum-global", None)));

        let chips = echoes.list_by_character("hero").unwrap();
        let by_id: Vec<(&str, Option<&str>)> = chips
            .iter()
            .map(|c| (c.id.as_str(), c.universe_id.as_deref()))
            .collect();
        assert!(by_id.contains(&("chip-old", Some("u-new"))));
        assert!(by_id.contains(&("chip-other", Some("u-other"))));
        assert!(by_id.contains(&("chip-global", None)));

        // Idempotent: a second run (and a same-universe run) moves nothing.
        let again = db
            .with_connection(|conn| retag_universe(conn, "u-old", "u-new"))
            .unwrap();
        assert_eq!(again, RetaggedArtifacts::default());
        let same = db
            .with_connection(|conn| retag_universe(conn, "u-new", "u-new"))
            .unwrap();
        assert_eq!(same, RetaggedArtifacts::default());
    }

    #[test]
    fn create_card_and_set_setting_commits_both_rows_together() {
        let db = test_db();
        let card = db
            .create_card_and_set_setting(
                "starter-1",
                r#"{"spec":"chara_card_v2","data":{"name":"Aria"}}"#,
                "Aria",
                "settings/onboarding",
                r#"{"onboarding/v3-completed":true}"#,
            )
            .unwrap();
        assert_eq!(card.id, "starter-1");
        assert_eq!(card.name, "Aria");
        let stored = CardRepo::new(db.clone())
            .get("starter-1")
            .unwrap()
            .expect("card row persisted");
        assert_eq!(stored.name, "Aria");
        let setting: serde_json::Value = SettingsRepo::new(db)
            .get("settings/onboarding")
            .unwrap()
            .expect("settings row persisted");
        assert_eq!(setting["onboarding/v3-completed"], true);
    }

    #[test]
    fn create_card_and_set_setting_rolls_back_card_when_settings_write_aborts() {
        let db = test_db();
        db.with_connection(|conn| {
            conn.execute_batch(
                "create trigger onboarding_abort before insert on settings
                 when new.key = 'settings/onboarding'
                 begin select raise(abort, 'forced onboarding failure'); end",
            )?;
            Ok(())
        })
        .unwrap();
        let result = db.create_card_and_set_setting(
            "starter-orphan",
            r#"{"spec":"chara_card_v2"}"#,
            "Aria",
            "settings/onboarding",
            r#"{"onboarding/v3-completed":true}"#,
        );
        assert!(result.is_err(), "aborted settings write must fail the pair");
        assert!(
            CardRepo::new(db.clone())
                .get("starter-orphan")
                .unwrap()
                .is_none(),
            "card insert must roll back with the aborted settings write"
        );
        let setting: Option<serde_json::Value> =
            SettingsRepo::new(db).get("settings/onboarding").unwrap();
        assert!(setting.is_none(), "aborted settings row must not persist");
    }

    // Contract (v13): a pre-v13 echo_chips table (no universe_id column)
    // gains the column on reopen migration with existing rows intact.
    #[test]
    fn migration_v13_adds_echo_universe_column_to_existing_table() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("echo-v13.sqlite");
        {
            let db = Database::open(&path).expect("open db");
            db.with_connection(|c| {
                c.execute_batch(
                    "alter table echo_chips rename to echo_chips_v13_legacy;
                     create table echo_chips (
                         id text primary key,
                         character_id text not null default '',
                         chip_json text not null,
                         created_at integer not null default 0
                     );
                    insert into echo_chips (id, character_id, chip_json, created_at) values ('legacy-chip', 'hero', '{}', 1);
                    drop table echo_chips_v13_legacy;",
                )?;
                c.pragma_update(None, "user_version", 12_i32)?;
                Ok(())
            })
            .expect("downgrade echo table to v12 shape");
        }
        // Reopen migrates the downgraded file to v13.
        let db = Database::open(&path).expect("reopen and migrate");
        let version: i32 = db
            .with_connection(|c| Ok(c.query_row("PRAGMA user_version", [], |row| row.get(0))?))
            .expect("read user_version");
        assert_eq!(version, SCHEMA_VERSION);
        let cols: Vec<String> = db
            .with_connection(|c| {
                let mut stmt = c.prepare("pragma table_info(echo_chips)")?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(out)
            })
            .expect("read echo columns");
        assert!(cols.iter().any(|c| c == "universe_id"), "cols: {cols:?}");
        let chips = EchoChipRepo::new(db)
            .list_by_character("hero")
            .expect("list after migration");
        assert_eq!(chips.len(), 1);
        assert_eq!(chips[0].id, "legacy-chip");
        assert_eq!(chips[0].universe_id, None);
    }

    #[test]
    fn card_metadata_defaults_to_false_and_survives_reopen() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("card-metadata.sqlite");

        let db = Database::open(&path).expect("open db");
        let repo = CardMetadataRepo::new(db.clone());
        assert_eq!(repo.get("never-seen").unwrap(), CardMetadata::default());

        repo.set("card-1", true, false).unwrap();
        assert_eq!(
            repo.get("card-1").unwrap(),
            CardMetadata {
                liked: true,
                bookmarked: false,
            }
        );

        repo.set("card-1", false, true).unwrap();
        assert_eq!(
            repo.get("card-1").unwrap(),
            CardMetadata {
                liked: false,
                bookmarked: true,
            }
        );
        drop(db);

        let reopened = Database::open(&path).expect("reopen db");
        assert_eq!(
            CardMetadataRepo::new(reopened).get("card-1").unwrap(),
            CardMetadata {
                liked: false,
                bookmarked: true,
            },
            "flags must survive a restart of the daemon store"
        );
    }

    #[test]
    fn migration_v6_rebuilds_legacy_card_metadata_without_updated_at() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("legacy-card.sqlite");

        // Simulate a partially-migrated beta DB: card_metadata has card_id,
        // liked, bookmarked but NOT updated_at.
        {
            let conn = rusqlite::Connection::open(&path).expect("open raw conn");
            conn.execute_batch(
                "create table card_metadata (
                    card_id text primary key,
                    liked integer not null default 0,
                    bookmarked integer not null default 0
                 );",
            )
            .expect("create legacy table");
            conn.execute(
                "insert into card_metadata (card_id, liked, bookmarked) values (?1, ?2, ?3)",
                rusqlite::params!["legacy-card", 1_i64, 0_i64],
            )
            .expect("insert legacy row");
            conn.pragma_update(None, "user_version", 5_i32)
                .expect("set v5");
        }

        // Reopen with anima-store: migration v6 should rebuild the table.
        let db = Database::open(&path).expect("reopen and migrate");

        // Row is preserved with updated_at = 0.
        let repo = CardMetadataRepo::new(db.clone());
        let metadata = repo.get("legacy-card").expect("get legacy card");
        assert!(metadata.liked);
        assert!(!metadata.bookmarked);

        // Verify updated_at is 0.
        let updated_at: i64 = db
            .with_connection(|conn| {
                Ok(conn.query_row(
                    "select updated_at from card_metadata where card_id = ?1",
                    rusqlite::params!["legacy-card"],
                    |row| row.get(0),
                )?)
            })
            .expect("read updated_at");
        assert_eq!(updated_at, 0, "missing updated_at defaults to 0");
    }

    #[test]
    fn card_metadata_set_rejects_older_write_loudly() {
        let db = test_db();
        let repo = CardMetadataRepo::new(db.clone());
        repo.set_at("card-1", true, false, 1_000).unwrap();

        // An older event from another process must not revert the stored row.
        let err = repo
            .set_at("card-1", false, true, 999)
            .expect_err("older write rejected");
        assert!(err.to_string().contains("card-1"), "error: {err:#}");
        assert_eq!(
            repo.get("card-1").unwrap(),
            CardMetadata {
                liked: true,
                bookmarked: false,
            }
        );

        // Equal timestamp is last-writer-wins, like SettingsRepo::set.
        repo.set_at("card-1", false, true, 1_000).unwrap();
        assert_eq!(
            repo.get("card-1").unwrap(),
            CardMetadata {
                liked: false,
                bookmarked: true,
            }
        );
    }

    #[test]
    fn reopen_retains_winning_timestamped_write() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("timestamped-reopen.sqlite");
        {
            let db = Database::open(&path).expect("open db");
            let repo = CardMetadataRepo::new(db.clone());
            repo.set_at("card-1", true, false, 20).unwrap();
            let err = repo
                .set_at("card-1", false, true, 10)
                .expect_err("stale write rejected");
            assert!(err.to_string().contains("card-1"), "error: {err:#}");
            assert_eq!(
                repo.get("card-1").unwrap(),
                CardMetadata {
                    liked: true,
                    bookmarked: false,
                }
            );
        }

        let db = Database::open(&path).expect("reopen db");
        let repo = CardMetadataRepo::new(db);
        assert_eq!(
            repo.get("card-1").unwrap(),
            CardMetadata {
                liked: true,
                bookmarked: false,
            }
        );
        let updated_at: i64 = repo
            .db
            .with_connection(|conn| {
                Ok(conn.query_row(
                    "select updated_at from card_metadata where card_id = ?1",
                    rusqlite::params!["card-1"],
                    |row| row.get(0),
                )?)
            })
            .expect("read updated_at");
        assert_eq!(updated_at, 20);
    }

    #[test]
    fn migration_v6_preserves_legacy_rows_with_mixed_flag_columns() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("legacy-mixed-card.sqlite");
        {
            let conn = rusqlite::Connection::open(&path).expect("open raw conn");
            conn.execute_batch(
                "create table card_metadata (
                    card_id text primary key,
                    bookmarked integer not null default 0,
                    updated_at integer not null default 500
                 );",
            )
            .expect("create legacy table");
            conn.execute(
                "insert into card_metadata (card_id, bookmarked, updated_at) values (?1, ?2, ?3)",
                rusqlite::params!["legacy-card", 1_i64, 500_i64],
            )
            .expect("insert legacy row");
            conn.pragma_update(None, "user_version", 5_i32)
                .expect("set v5");
        }

        let db = Database::open(&path).expect("reopen and migrate");
        let repo = CardMetadataRepo::new(db.clone());
        let metadata = repo.get("legacy-card").expect("get legacy card");
        assert!(!metadata.liked, "missing flag defaults to false");
        assert!(metadata.bookmarked, "surviving flag is preserved");

        // The preserved timestamp still participates in the LWW guard.
        let err = repo
            .set_at("legacy-card", true, false, 499)
            .expect_err("older write rejected");
        assert!(err.to_string().contains("legacy-card"), "error: {err:#}");
        repo.set_at("legacy-card", true, false, 500).unwrap();
        assert_eq!(
            repo.get("legacy-card").unwrap(),
            CardMetadata {
                liked: true,
                bookmarked: false,
            }
        );
    }

    #[test]
    fn migration_v6_rebuilds_wrong_column_types_and_preserves_usable_flags() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("legacy-text-card.sqlite");
        {
            let conn = rusqlite::Connection::open(&path).expect("open raw conn");
            conn.execute_batch(
                "create table card_metadata (
                    card_id text primary key,
                    liked text not null default '0',
                    bookmarked integer not null default 0,
                    updated_at integer not null default 10
                 );",
            )
            .expect("create wrong-type table");
            conn.execute(
                "insert into card_metadata (card_id, liked, bookmarked, updated_at)
                 values (?1, ?2, ?3, ?4)",
                rusqlite::params!["legacy-card", "not-a-boolean", 1_i64, 10_i64],
            )
            .expect("insert legacy row");
            conn.pragma_update(None, "user_version", 5_i32)
                .expect("set v5");
        }

        let db = Database::open(&path).expect("reopen and migrate");
        let columns: Vec<(String, String)> = db
            .with_connection(|conn| {
                let mut stmt = conn.prepare("pragma table_info(card_metadata)")?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(1)?, row.get::<_, String>(2)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(rows)
            })
            .expect("read canonical schema");
        assert_eq!(columns[1], ("liked".to_string(), "INTEGER".to_string()));

        // A non-numeric legacy flag cannot be interpreted: the card and its
        // usable bookmark flag still survive instead of the whole row vanishing.
        let metadata = CardMetadataRepo::new(db.clone())
            .get("legacy-card")
            .expect("get legacy card");
        assert!(!metadata.liked);
        assert!(metadata.bookmarked);
    }

    #[test]
    fn card_repo_round_trips_document_verbatim() {
        let db = test_db();
        let repo = CardRepo::new(db.clone());
        let doc = r#"{"name":"Lain","extensions":{"airi":{"modules":{"memory":true}},"unknown":"x"},"unknownTopLevel":42}"#;
        let card = repo.insert("c1", doc, "Lain").unwrap();
        let got = repo.get("c1").unwrap().unwrap();
        assert_eq!(got.id, "c1");
        assert_eq!(got.name, "Lain");
        assert_eq!(got.document, doc);
        assert_eq!(got.created_at, card.created_at);
        assert_eq!(got.updated_at, card.updated_at);
        let recent = cards_recent(&db, 10).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].document, doc);
    }

    #[test]
    fn card_repo_list_recent_orders_newest_first_and_honours_limit() {
        let db = test_db();
        let repo = CardRepo::new(db.clone());
        for i in 1..=3 {
            repo.insert(&format!("c{i}"), &format!("doc {i}"), &format!("Card {i}"))
                .unwrap();
        }
        let recent = cards_recent(&db, 2).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].id, "c3");
        assert_eq!(recent[1].id, "c2");
        assert!(cards_recent(&db, 0).unwrap().is_empty());
    }

    #[test]
    fn card_repo_unique_name_appends_incrementing_suffix() {
        let db = test_db();
        let repo = CardRepo::new(db);
        assert_eq!(repo.unique_name("Lain").unwrap(), "Lain");
        assert!(!repo.name_exists("Lain").unwrap());
        repo.insert("a", "{}", "Lain").unwrap();
        repo.insert("b", "{}", "Lain (2)").unwrap();
        assert!(repo.name_exists("Lain").unwrap());
        assert!(repo.name_exists("Lain (2)").unwrap());
        assert_eq!(repo.unique_name("Lain").unwrap(), "Lain (3)");
    }

    #[test]
    fn card_repo_update_replaces_document_and_stamps_now() {
        let db = test_db();
        let repo = CardRepo::new(db);
        let card = repo.insert("c1", "old doc", "Old").unwrap();
        let new_doc = "new doc";
        assert!(repo.update("c1", new_doc, "New").unwrap());
        let got = repo.get("c1").unwrap().unwrap();
        assert_eq!(got.document, new_doc);
        assert_eq!(got.name, "New");
        assert!(got.updated_at >= got.created_at);
        assert!(got.updated_at >= card.updated_at);
        assert!(!repo.update("missing", "x", "X").unwrap());
    }

    #[test]
    fn card_repo_delete_is_idempotent() {
        let db = test_db();
        let repo = CardRepo::new(db);
        repo.insert("c1", "doc", "Card").unwrap();
        assert!(repo.delete("c1").unwrap());
        assert!(!repo.delete("c1").unwrap());
        assert!(repo.get("c1").unwrap().is_none());
    }

    #[test]
    fn migration_from_v6_adds_cards_and_keeps_metadata() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("v6.sqlite");
        {
            let conn = rusqlite::Connection::open(&path).expect("open raw conn");
            conn.execute_batch(
                "create table card_metadata (
                    card_id text primary key,
                    liked integer not null default 0,
                    bookmarked integer not null default 0,
                    updated_at integer not null
                );
                insert into card_metadata (card_id, liked, bookmarked, updated_at) values ('c1', 1, 0, 5);",
            )
            .expect("seed v6");
            conn.pragma_update(None, "user_version", 6_i32)
                .expect("set v6");
        }
        let db = Database::open(&path).expect("reopen and migrate");
        let version: i32 = db
            .with_connection(|c| Ok(c.query_row("PRAGMA user_version", [], |row| row.get(0))?))
            .expect("read user_version");
        assert_eq!(version, SCHEMA_VERSION);
        let exists: i64 = db
            .with_connection(|c| {
                Ok(c.query_row(
                    "select count(*) from sqlite_master where type='table' and name='cards'",
                    [],
                    |row| row.get(0),
                )?)
            })
            .expect("inspect");
        assert_eq!(exists, 1);
        assert!(cards_recent(&db, 10).unwrap().is_empty());
        assert!(CardMetadataRepo::new(db.clone()).get("c1").unwrap().liked);
        let read_metadata = |db: &Database| -> (String, bool, bool, i64) {
            db.with_connection(|conn| {
                Ok(conn.query_row(
                    "select card_id, liked, bookmarked, updated_at from card_metadata where card_id = ?1",
                    params!["c1"],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )?)
            })
            .expect("read complete migrated metadata")
        };
        let expected = ("c1".to_string(), true, false, 5_i64);
        assert_eq!(read_metadata(&db), expected);
        drop(db);
        let db = Database::open(&path).expect("reopen migrated database");
        assert_eq!(read_metadata(&db), expected);
    }

    #[test]
    fn cards_table_is_created_only_once_and_reopen_is_idempotent() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("reopen-cards.sqlite");
        let db = Database::open(&path).expect("open db");
        CardRepo::new(db.clone())
            .insert("c1", "doc", "Card")
            .unwrap();
        drop(db);
        let db = Database::open(&path).expect("reopen db");
        let version: i32 = db
            .with_connection(|c| Ok(c.query_row("PRAGMA user_version", [], |row| row.get(0))?))
            .expect("read user_version");
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(CardRepo::new(db).get("c1").unwrap().unwrap().name, "Card");
    }

    #[test]
    fn sticker_metadata_round_trips_and_survives_reopen() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("stickers.sqlite");
        let repo = StickerRepo::new(Database::open(&path).expect("open db"));
        let bytes = b"\x89PNG\x00\xff";
        let stored = repo
            .put(
                "s1",
                "cat",
                bytes,
                Some("Cat"),
                Some("hero"),
                Some("image/png"),
            )
            .unwrap();
        assert_eq!(stored.label.as_deref(), Some("Cat"));
        assert_eq!(stored.character_id.as_deref(), Some("hero"));
        assert_eq!(stored.mime_type.as_deref(), Some("image/png"));
        let global = repo
            .put("s2", "star", b"\x00\xfe\x01", None, None, None)
            .unwrap();
        drop(repo);

        let repo = StickerRepo::new(Database::open(&path).expect("reopen db"));
        let listed = repo.list().unwrap();
        assert_eq!(listed.len(), 2);
        assert!(listed.contains(&stored));
        assert!(listed.contains(&global));
        let got = repo.get("s1").unwrap().unwrap();
        assert_eq!(got, stored);
        assert_eq!(got.data.as_slice(), bytes);
        let json = serde_json::to_value(&got).unwrap();
        assert_eq!(json["data"], serde_json::json!([137, 80, 78, 71, 0, 255]));
        assert_eq!(json["label"], "Cat");
        assert_eq!(json["character_id"], "hero");
        assert_eq!(json["mime_type"], "image/png");

        let got = repo.get("s2").unwrap().unwrap();
        assert_eq!(got, global);
        assert_eq!(got.data.as_slice(), b"\x00\xfe\x01");
        let json = serde_json::to_value(&got).unwrap();
        assert_eq!(json["data"], serde_json::json!([0, 254, 1]));
        for key in ["label", "character_id", "mime_type"] {
            assert!(json.get(key).is_none(), "unexpected key {key}");
        }
    }

    #[test]
    fn migration_v12_sticker_columns_default_legacy_rows_to_null() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("v11-stickers.sqlite");
        {
            let conn = rusqlite::Connection::open(&path).expect("open raw conn");
            conn.execute_batch(
                "create table stickers (
                    id text primary key,
                    name text not null default '',
                    data blob not null,
                    created_at integer not null default 0,
                    updated_at integer not null default 0
                );
                insert into stickers (id, name, data, created_at, updated_at)
                values ('legacy', 'old', x'0102', 5, 5);",
            )
            .expect("seed v11 stickers");
            conn.pragma_update(None, "user_version", 11_i32)
                .expect("set v11");
        }
        let db = Database::open(&path).expect("reopen and migrate");
        let version: i32 = db
            .with_connection(|c| Ok(c.query_row("PRAGMA user_version", [], |row| row.get(0))?))
            .expect("read user_version");
        assert_eq!(version, SCHEMA_VERSION);
        let repo = StickerRepo::new(db);
        let got = repo.get("legacy").unwrap().unwrap();
        assert!(got.label.is_none());
        assert!(got.character_id.is_none());
        assert!(got.mime_type.is_none());
        let json = serde_json::to_value(&got).unwrap();
        assert!(json.get("label").is_none());
        assert!(json.get("character_id").is_none());
        assert!(json.get("mime_type").is_none());
    }
}

// ============================================================================
// Scrub runs (data-vault session-media optimization log, migration v4)
// ============================================================================

/// A record of one scrub pass over the chat history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredScrubRun {
    /// Unique run id.
    pub id: String,
    /// Start timestamp (ms).
    pub started_at: i64,
    /// Sessions scanned that contained at least one inline image.
    pub sessions_scanned: u64,
    /// Number of inline images extracted to storage.
    pub images_extracted: u64,
    /// Total decoded bytes extracted.
    pub bytes_extracted: u64,
    /// Path of the pre-scrub backup archive, when one was requested.
    pub backup_path: Option<String>,
}

/// Repository for [`StoredScrubRun`].
#[derive(Clone)]
pub struct ScrubRunRepo {
    db: Database,
}

impl ScrubRunRepo {
    /// Create the repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Record a completed scrub run.
    pub fn insert(&self, run: &StoredScrubRun) -> Result<()> {
        self.db.with_connection(|conn| Self::insert_on(conn, run))
    }

    /// Record a completed scrub run in the same transaction as its message edits.
    pub fn insert_on(conn: &Connection, run: &StoredScrubRun) -> Result<()> {
        let inserted = conn.execute(
            "insert into scrub_runs (id, started_at, sessions_scanned, images_extracted, bytes_extracted, backup_path)
             values (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                run.id,
                run.started_at,
                run.sessions_scanned,
                run.images_extracted,
                run.bytes_extracted,
                run.backup_path,
            ],
        )?;
        anyhow::ensure!(inserted == 1, "scrub run not recorded");
        Ok(())
    }
}

// ============================================================================
// Card metadata (local liked/bookmarked flags owned by the daemon)
// ============================================================================

/// Local, daemon-owned metadata for one card.
///
/// An absent row is equivalent to [`CardMetadata::default`]: both flags false.
/// There is deliberately no user id or social count here — likes/bookmarks are
/// one-local-user state, not a hosted community graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CardMetadata {
    /// Whether the local user liked the card.
    pub liked: bool,
    /// Whether the local user bookmarked the card.
    pub bookmarked: bool,
}

/// Repository for [`CardMetadata`].
#[derive(Clone)]
pub struct CardMetadataRepo {
    db: Database,
}

impl CardMetadataRepo {
    /// Create the repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Read a card's metadata; missing rows return the all-false default.
    pub fn get(&self, card_id: &str) -> Result<CardMetadata> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let row = conn
            .query_row(
                "select liked, bookmarked from card_metadata where card_id = ?1",
                params![card_id],
                |row| {
                    Ok(CardMetadata {
                        liked: row.get::<_, i64>(0)? != 0,
                        bookmarked: row.get::<_, i64>(1)? != 0,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    /// Upsert a card's metadata with explicit flag values, stamped with now.
    ///
    /// The booleans are applied verbatim: a stale client must never turn into
    /// an unintended toggle. Writes older than the row's `updated_at` are
    /// rejected loudly, matching [`SettingsRepo::set`]; same-millisecond
    /// writes are last-writer-wins. Callers with a source timestamp should use
    /// [`Self::set_at`] to make the ordering explicit.
    pub fn set(&self, card_id: &str, liked: bool, bookmarked: bool) -> Result<()> {
        self.set_at(card_id, liked, bookmarked, now_ms())
    }
    /// Update a card's metadata with an explicit logical timestamp.
    ///
    /// Mirrors [`SettingsRepo::set`]: a write older than the stored
    /// `updated_at` is rejected loudly instead of silently reverting a newer
    /// value written by another process sharing the same database. Equal
    /// timestamps are last-writer-wins. Use this overload when a caller has a
    /// timestamp from the source event; otherwise [`Self::set`] stamps now.
    pub fn set_at(
        &self,
        card_id: &str,
        liked: bool,
        bookmarked: bool,
        updated_at_ms: i64,
    ) -> Result<()> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let affected = conn.execute(
            "insert into card_metadata (card_id, liked, bookmarked, updated_at)
             values (?1, ?2, ?3, ?4)
             on conflict(card_id) do update set
                 liked = excluded.liked,
                 bookmarked = excluded.bookmarked,
                 updated_at = excluded.updated_at
             where excluded.updated_at >= card_metadata.updated_at",
            params![card_id, liked as i64, bookmarked as i64, updated_at_ms],
        )?;
        anyhow::ensure!(
            affected > 0,
            "card metadata `{card_id}` was not written: a newer value already exists"
        );
        Ok(())
    }
}

// ============================================================================
// Card documents (migration v7)
// ============================================================================

/// A locally authored character card document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCard {
    /// Card id.
    pub id: String,
    /// Denormalized card name for listing.
    pub name: String,
    /// Verbatim AiriCard JSON text.
    pub document: String,
    /// Created timestamp (ms).
    pub created_at: i64,
    /// Updated timestamp (ms).
    pub updated_at: i64,
}

/// Card repository.
#[derive(Clone)]
pub struct CardRepo {
    db: Database,
}

impl CardRepo {
    /// Create card repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// Get a card by id.
    pub fn get(&self, id: &str) -> Result<Option<StoredCard>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let row = conn
            .query_row(
                "select id, name, document, created_at, updated_at from cards where id = ?1",
                params![id],
                |row| {
                    Ok(CardRow {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        document: row.get(2)?,
                        created_at: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                },
            )
            .optional()?;
        row.map(row_to_card).transpose()
    }

    /// Insert a card document under a caller-minted id (`id` must be unique; a duplicate is a loud insert error).
    pub fn insert(&self, id: &str, document: &str, name: &str) -> Result<StoredCard> {
        let ts = now_ms();
        let card = StoredCard {
            id: id.to_string(),
            name: name.to_string(),
            document: document.to_string(),
            created_at: ts,
            updated_at: ts,
        };
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into cards (id, name, document, created_at, updated_at) values (?1, ?2, ?3, ?4, ?5)",
            params![card.id, card.name, card.document, card.created_at, card.updated_at],
        )?;
        Ok(card)
    }

    /// Replace a card's document and denormalized name, stamped with now.
    pub fn update(&self, id: &str, document: &str, name: &str) -> Result<bool> {
        let ts = now_ms();
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n = conn.execute(
            "update cards set name = ?1, document = ?2, updated_at = ?3 where id = ?4",
            params![name, document, ts, id],
        )?;
        Ok(n > 0)
    }

    /// Delete a card and its local metadata in one transaction.
    pub fn delete(&self, id: &str) -> Result<bool> {
        let mut conn = self.db.conn.lock().expect("database mutex poisoned");
        let tx = conn.transaction()?;
        let n = tx.execute("delete from cards where id = ?1", params![id])?;
        tx.execute("delete from card_metadata where card_id = ?1", params![id])?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// Whether a card with the given name already exists.
    pub fn name_exists(&self, name: &str) -> Result<bool> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n: i64 = conn.query_row(
            "select count(*) from cards where name = ?1",
            params![name],
            |row| row.get(0),
        )?;
        Ok(n > 0)
    }

    /// Produce a unique name, appending a suffix when needed.
    pub fn unique_name(&self, name: &str) -> Result<String> {
        if !self.name_exists(name)? {
            return Ok(name.to_string());
        }
        let mut i = 2;
        loop {
            let candidate = format!("{name} ({i})");
            if !self.name_exists(&candidate)? {
                return Ok(candidate);
            }
            i += 1;
        }
    }
}

struct CardRow {
    id: String,
    name: String,
    document: String,
    created_at: i64,
    updated_at: i64,
}

fn row_to_card(row: CardRow) -> Result<StoredCard> {
    Ok(StoredCard {
        id: row.id,
        name: row.name,
        document: row.document,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

// ============================================================================
// Stickers (wave-6 blob custody)
// ============================================================================

/// A stored sticker. Bytes live in the daemon store; the wire carries
/// base64 only at the API boundary (`stickers.*` handlers).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSticker {
    /// Sticker id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Raw sticker bytes.
    pub data: Vec<u8>,
    /// Created timestamp (ms).
    pub created_at: i64,
    /// Updated timestamp (ms).
    pub updated_at: i64,
    /// Display label; `None` = legacy/global row readable by every scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Owning character id; `None` = legacy/global row readable by every scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub character_id: Option<String>,
    /// MIME type of the payload; `None` when unknown (or legacy).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

/// Sticker repository.
#[derive(Clone)]
pub struct StickerRepo {
    db: Database,
}

impl StickerRepo {
    /// Create sticker repository.
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    /// List stickers newest-first (metadata + bytes).
    pub fn list(&self) -> Result<Vec<StoredSticker>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let mut stmt = conn.prepare(
            "select id, name, data, created_at, updated_at, label, character_id, mime_type from stickers order by updated_at desc, rowid desc",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, data, created_at, updated_at, label, character_id, mime_type) = row?;
            out.push(StoredSticker {
                id,
                name,
                data,
                created_at,
                updated_at,
                label,
                character_id,
                mime_type,
            });
        }
        Ok(out)
    }

    /// Get one sticker by id.
    pub fn get(&self, id: &str) -> Result<Option<StoredSticker>> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let row = conn
            .query_row(
                "select id, name, data, created_at, updated_at, label, character_id, mime_type from stickers where id = ?1",
                params![id],
                |row| {
                    Ok(StoredSticker {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        data: row.get(2)?,
                        created_at: row.get(3)?,
                        updated_at: row.get(4)?,
                        label: row.get(5)?,
                        character_id: row.get(6)?,
                        mime_type: row.get(7)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    /// Insert or replace a sticker (upsert on id).
    pub fn put(
        &self,
        id: &str,
        name: &str,
        data: &[u8],
        label: Option<&str>,
        character_id: Option<&str>,
        mime_type: Option<&str>,
    ) -> Result<StoredSticker> {
        let ts = now_ms();
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        conn.execute(
            "insert into stickers (id, name, data, created_at, updated_at, label, character_id, mime_type) values (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7)
             on conflict(id) do update set name = excluded.name, data = excluded.data, updated_at = excluded.updated_at, label = excluded.label, character_id = excluded.character_id, mime_type = excluded.mime_type",
            params![id, name, data, ts, label, character_id, mime_type],
        )?;
        Ok(StoredSticker {
            id: id.to_string(),
            name: name.to_string(),
            data: data.to_vec(),
            created_at: ts,
            updated_at: ts,
            label: label.map(str::to_string),
            character_id: character_id.map(str::to_string),
            mime_type: mime_type.map(str::to_string),
        })
    }

    /// Delete a sticker by id; returns whether a row was removed.
    pub fn delete(&self, id: &str) -> Result<bool> {
        let conn = self.db.conn.lock().expect("database mutex poisoned");
        let n = conn.execute("delete from stickers where id = ?1", params![id])?;
        Ok(n > 0)
    }
}

#[cfg(test)]
mod tdd_w087_tests {
    use super::*;
    use tempfile::tempdir;

    fn w087_db() -> Database {
        let dir = tempdir().expect("tempdir");
        Database::open(&dir.path().join("w087.sqlite")).expect("open db")
    }

    #[test]
    fn w087_database_open_creates_nested_parents_and_persists() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("nested").join("deeper").join("w087.sqlite");
        assert!(!path.parent().expect("parent").exists());
        {
            let db = Database::open(&path).expect("open creates parents");
            assert!(path.is_file());
            let repo = SettingsRepo::new(db.clone());
            repo.set("persist.key", &"kept").unwrap();
            assert_eq!(
                repo.get::<String>("persist.key").unwrap().as_deref(),
                Some("kept")
            );
        }
        let reopened = Database::open(&path).expect("reopen");
        let repo = SettingsRepo::new(reopened);
        assert_eq!(
            repo.get::<String>("persist.key").unwrap().as_deref(),
            Some("kept")
        );
    }

    #[test]
    fn w087_settings_missing_invalid_and_cas_create_branches() {
        let db = w087_db();
        let repo = SettingsRepo::new(db.clone());

        // Missing keys: both read shapes are None, delete reports false.
        assert!(repo.get::<String>("absent").unwrap().is_none());
        assert!(repo
            .get_with_updated_at::<String>("absent")
            .unwrap()
            .is_none());
        assert!(!repo.delete("absent").unwrap());

        // CAS against an absent key takes the insert path and stamps the
        // write strictly past the (future) snapshot it was given.
        let expected: i64 = 4_000_000_000_000_000_000;
        repo.set_if_unchanged("cas-fresh", &"created", expected)
            .unwrap();
        let (value, stamp): (String, i64) = repo
            .get_with_updated_at("cas-fresh")
            .unwrap()
            .expect("row exists");
        assert_eq!(value, "created");
        assert_eq!(stamp, expected + 1);

        // A stored number round-trips as i64 but cannot decode as String.
        repo.set("num", &42_i64).unwrap();
        assert_eq!(repo.get::<i64>("num").unwrap(), Some(42));
        assert!(repo.get::<String>("num").is_err());

        // Raw non-JSON stored under a key surfaces as a decode error, not
        // a silent None.
        {
            let conn = db.conn.lock().expect("database mutex poisoned");
            conn.execute(
                "insert into settings (key, value, updated_at) values (?1, ?2, ?3)",
                params!["raw-bad", "not json", 1_i64],
            )
            .unwrap();
        }
        assert!(repo.get::<serde_json::Value>("raw-bad").is_err());
        assert!(repo
            .get_with_updated_at::<serde_json::Value>("raw-bad")
            .is_err());

        // list_keys(None) returns every key, sorted.
        assert_eq!(
            repo.list_keys(None).unwrap(),
            vec![
                "cas-fresh".to_string(),
                "num".to_string(),
                "raw-bad".to_string()
            ]
        );
        assert!(repo.delete("num").unwrap());
        assert!(!repo.delete("num").unwrap());
    }

    #[test]
    fn w087_dating_sim_state_round_trip_overwrite_and_missing() {
        let repo = DatingSimStateRepo::new(w087_db());
        assert!(repo.get("mood").unwrap().is_none());

        repo.set("mood", r#"{"affection": 3}"#).unwrap();
        assert_eq!(
            repo.get("mood").unwrap().as_deref(),
            Some(r#"{"affection": 3}"#)
        );

        // Same key overwrites in place; other keys stay independent, and
        // an empty (but present) value is distinct from a missing key.
        repo.set("mood", r#"{"affection": 4}"#).unwrap();
        repo.set("route", "chapter-2").unwrap();
        repo.set("empty", "").unwrap();
        assert_eq!(
            repo.get("mood").unwrap().as_deref(),
            Some(r#"{"affection": 4}"#)
        );
        assert_eq!(repo.get("route").unwrap().as_deref(), Some("chapter-2"));
        assert_eq!(repo.get("empty").unwrap(), Some(String::new()));
        assert!(repo.get("never-set").unwrap().is_none());
    }

    #[test]
    fn w087_provider_instances_primary_ordering_and_overwrite() {
        let repo = ProviderRepo::new(w087_db());
        let prov_a = StoredProvider {
            id: "prov-a".to_string(),
            kind: ProviderKind::Anthropic,
            config: serde_json::json!({"model": "claude-test"}),
            enabled: true,
            updated_at: 100,
            instance_id: "inst-a".to_string(),
            label: "A".to_string(),
            is_primary: false,
        };
        let prov_b = StoredProvider {
            id: "prov-b".to_string(),
            kind: ProviderKind::LocalServer,
            config: serde_json::json!({"base_url": "http://127.0.0.1:11434"}),
            enabled: false,
            updated_at: 200,
            instance_id: "inst-b".to_string(),
            label: "B".to_string(),
            is_primary: false,
        };
        repo.upsert_instance(&prov_a).unwrap();
        repo.upsert(&prov_b).unwrap();

        // Newest explicit updated_at first.
        let listed = repo.list().unwrap();
        let ids: Vec<&str> = listed.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["prov-b", "prov-a"]);

        let got_a = repo
            .get_instance("prov-a", "inst-a")
            .unwrap()
            .expect("instance");
        assert_eq!(got_a.kind, ProviderKind::Anthropic);
        assert_eq!(got_a.label, "A");
        assert_eq!(got_a.config["model"], "claude-test");
        assert!(got_a.enabled);
        assert!(!got_a.is_primary);
        let got_b = repo
            .get_instance("prov-b", "inst-b")
            .unwrap()
            .expect("instance");
        assert_eq!(got_b.kind, ProviderKind::LocalServer);
        assert!(!got_b.enabled);

        // Wrong instance and unknown provider both miss.
        assert!(repo.get_instance("prov-a", "inst-b").unwrap().is_none());
        assert!(repo.get_instance("missing", "inst-a").unwrap().is_none());
        assert!(repo.get("missing").unwrap().is_none());

        repo.set_primary("prov-a", "inst-a").unwrap();
        assert!(
            repo.get_instance("prov-a", "inst-a")
                .unwrap()
                .expect("instance")
                .is_primary
        );
        assert!(!repo.get("prov-b").unwrap().expect("provider").is_primary);

        // Upserting the same provider id under a second named instance keeps
        // both instances coexisting under composite PK `(id, instance_id)`.
        let prov_a2 = StoredProvider {
            instance_id: "inst-a2".to_string(),
            label: "A2".to_string(),
            updated_at: 300,
            ..prov_a.clone()
        };
        repo.upsert_instance(&prov_a2).unwrap();
        assert!(
            repo.get_instance("prov-a", "inst-a")
                .unwrap()
                .expect("original instance must coexist")
                .is_primary
        );
        let got_a2 = repo
            .get_instance("prov-a", "inst-a2")
            .unwrap()
            .expect("second instance");
        assert_eq!(got_a2.label, "A2");
        assert!(!got_a2.is_primary);
        assert_eq!(repo.list().unwrap()[0].id, "prov-a");
        assert_eq!(repo.list().unwrap().len(), 3);

        // set_primary switches primary between instances, and a nonexistent
        // instance clears the id's primary flag without erroring.
        repo.set_primary("prov-a", "inst-a2").unwrap();
        let primary_a = repo.get("prov-a").unwrap().expect("provider");
        assert!(primary_a.is_primary);
        assert_eq!(primary_a.instance_id, "inst-a2");
        assert!(
            !repo
                .get_instance("prov-a", "inst-a")
                .unwrap()
                .unwrap()
                .is_primary
        );
        repo.set_primary("prov-a", "no-such-instance").unwrap();
        assert!(!repo.get("prov-a").unwrap().expect("provider").is_primary);

        assert!(repo.delete("prov-a").unwrap());
        assert!(!repo.delete("prov-a").unwrap());
        assert!(repo.get("prov-a").unwrap().is_none());
        assert_eq!(repo.list().unwrap().len(), 1);
    }

    #[test]
    fn w087_echo_chip_scoped_visibility_upsert_and_delete() {
        let repo = EchoChipRepo::new(w087_db());
        let chip = |id: &str, character_id: &str, universe_id: Option<&str>, created_at: i64| {
            StoredEchoChip {
                id: id.to_string(),
                character_id: character_id.to_string(),
                universe_id: universe_id.map(str::to_string),
                chip_json: format!("{{\"id\": \"{id}\"}}"),
                created_at,
            }
        };
        repo.insert_chip(&chip("chip-u1", "hero", Some("u1"), 300))
            .unwrap();
        repo.insert_chip(&chip("chip-global", "hero", None, 200))
            .unwrap();
        repo.insert_chip(&chip("chip-u2", "hero", Some("u2"), 400))
            .unwrap();
        repo.insert_chip(&chip("chip-other", "villain", Some("u1"), 500))
            .unwrap();

        let ids = |rows: Vec<StoredEchoChip>| rows.into_iter().map(|c| c.id).collect::<Vec<_>>();

        // A Some scope admits its own universe plus legacy NULL rows and
        // excludes other universes and other characters.
        assert_eq!(
            ids(repo.list_by_character_scoped("hero", Some("u1")).unwrap()),
            vec!["chip-u1".to_string(), "chip-global".to_string()]
        );
        // No scope admits every universe for the character, newest first.
        let all_hero = vec![
            "chip-u2".to_string(),
            "chip-u1".to_string(),
            "chip-global".to_string(),
        ];
        assert_eq!(ids(repo.list_by_character("hero").unwrap()), all_hero);
        assert_eq!(ids(repo.list("hero").unwrap()), all_hero);
        assert_eq!(
            ids(repo.list_by_character("villain").unwrap()),
            vec!["chip-other".to_string()]
        );
        assert!(repo.list_by_character("nobody").unwrap().is_empty());

        // The simple insert() path stores a NULL-scoped (global) chip that
        // is visible under any universe scope.
        repo.insert("chip-plain", "hero", "{}").unwrap();
        let plain_scoped = repo.list_by_character_scoped("hero", Some("u1")).unwrap();
        assert_eq!(plain_scoped[0].id, "chip-plain");
        assert!(plain_scoped[0].universe_id.is_none());

        // insert_chip on an existing id replaces payload and universe.
        let moved = StoredEchoChip {
            chip_json: "{\"moved\": true}".to_string(),
            universe_id: Some("u2".to_string()),
            created_at: 600,
            ..chip("chip-u1", "hero", Some("u1"), 300)
        };
        repo.insert_chip(&moved).unwrap();
        let u1_ids = ids(repo.list_by_character_scoped("hero", Some("u1")).unwrap());
        assert!(
            !u1_ids.iter().any(|id| id == "chip-u1"),
            "retagged chip leaves u1"
        );
        let u2_ids = ids(repo.list_by_character_scoped("hero", Some("u2")).unwrap());
        // chip-plain (NULL scope) has created_at = now via insert(), so it may be newest.
        assert!(
            u2_ids.iter().any(|id| id == "chip-u1"),
            "retagged chip appears in u2"
        );
        assert_eq!(
            repo.list_by_character("hero")
                .unwrap()
                .into_iter()
                .find(|c| c.id == "chip-u1")
                .expect("chip still listed")
                .chip_json,
            "{\"moved\": true}"
        );

        assert!(repo.delete("chip-u2").unwrap());
        assert!(!repo.delete("chip-u2").unwrap());
        let remaining = ids(repo.list_by_character("hero").unwrap());
        assert!(!remaining.iter().any(|id| id == "chip-u2"));
    }

    #[test]
    fn w087_journal_search_scoped_exact_match_excludes_nulls() {
        let repo = JournalRepo::new(w087_db());
        let scope = |character_id: Option<&str>, universe_id: Option<&str>| JournalScope {
            character_id: character_id.map(str::to_string),
            universe_id: universe_id.map(str::to_string),
        };
        let global = repo.append("note", "global entry", None).unwrap();
        let hero_u1 = repo
            .append_scoped("note", "hero u1", None, &scope(Some("hero"), Some("u1")))
            .unwrap();
        let hero_u2 = repo
            .append_scoped("dream", "hero u2", None, &scope(Some("hero"), Some("u2")))
            .unwrap();
        let villain_u1 = repo
            .append_scoped(
                "note",
                "villain u1",
                None,
                &scope(Some("villain"), Some("u1")),
            )
            .unwrap();

        let ids =
            |rows: Vec<StoredJournalEntry>| rows.into_iter().map(|e| e.id).collect::<Vec<_>>();

        // Unfiltered scope sees all rows, newest (last appended) first.
        assert_eq!(
            ids(repo.search_scoped(&JournalScope::all(), 10).unwrap()),
            vec![
                villain_u1.clone(),
                hero_u2.clone(),
                hero_u1.clone(),
                global.clone()
            ]
        );
        // Exact-match semantics: a Some filter excludes NULL-scoped legacy
        // rows (unlike summary scopes, which treat NULL as global).
        assert_eq!(
            ids(repo.search_scoped(&scope(Some("hero"), None), 10).unwrap()),
            vec![hero_u2.clone(), hero_u1.clone()]
        );
        assert_eq!(
            ids(repo
                .search_scoped(&scope(Some("hero"), Some("u1")), 10)
                .unwrap()),
            vec![hero_u1.clone()]
        );
        assert_eq!(
            ids(repo.search_scoped(&scope(None, Some("u1")), 10).unwrap()),
            vec![villain_u1.clone(), hero_u1.clone()]
        );
        assert!(repo
            .search_scoped(&scope(Some("ghost"), None), 10)
            .unwrap()
            .is_empty());
        // The limit caps the newest-first scan.
        assert_eq!(
            ids(repo.search_scoped(&JournalScope::all(), 2).unwrap()),
            vec![villain_u1, hero_u2]
        );
    }

    #[test]
    fn w087_message_list_all_get_and_delete_across_sessions() {
        let db = w087_db();
        let sessions = SessionRepo::new(db.clone());
        let messages = MessageRepo::new(db);
        sessions.create("s1", "One").unwrap();
        sessions.create("s2", "Two").unwrap();
        let msg = |id: &str, session_id: &str, created_at: i64| StoredMessage {
            id: id.to_string(),
            session_id: session_id.to_string(),
            role: "user".to_string(),
            content: format!("body {id}"),
            created_at,
            metadata: serde_json::json!({}),
        };
        messages.insert(&msg("m1", "s1", 10)).unwrap();
        messages.insert(&msg("m2", "s2", 20)).unwrap();
        messages.insert(&msg("m3", "s1", 10)).unwrap();

        // Global scan is chronological across sessions, rowid breaking ties.
        let all = messages.list_all().unwrap();
        let ids: Vec<&str> = all.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["m1", "m3", "m2"]);

        // get() returns the full stored row; metadata survives the trip.
        let m3 = messages.get("m3").unwrap().expect("message exists");
        assert_eq!(m3.session_id, "s1");
        assert_eq!(m3.content, "body m3");
        assert_eq!(m3.created_at, 10);
        assert!(messages.get("absent").unwrap().is_none());

        assert!(messages.delete("m3").unwrap());
        assert!(!messages.delete("m3").unwrap());
        assert!(messages.get("m3").unwrap().is_none());
        let remaining: Vec<String> = messages
            .list_all()
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(remaining, vec!["m1".to_string(), "m2".to_string()]);
        // Deleting a message leaves its session in place.
        assert!(sessions.get("s1").unwrap().is_some());
    }

    #[test]
    fn w087_session_update_branches_and_duplicate_create() {
        let sessions = SessionRepo::new(w087_db());
        let created = sessions.create("s1", "Original").unwrap();
        assert_eq!(created.title, "Original");
        assert_eq!(created.metadata, serde_json::json!({}));

        // A duplicate id is a loud insert error and keeps the first row.
        assert!(sessions.create("s1", "Impostor").is_err());
        assert_eq!(
            sessions.get("s1").unwrap().expect("session").title,
            "Original"
        );

        // Metadata-only update preserves the title and vice versa.
        let meta = serde_json::json!({"mood": "calm"});
        assert!(sessions.update("s1", None, Some(&meta)).unwrap());
        let after_meta = sessions.get("s1").unwrap().expect("session");
        assert_eq!(after_meta.title, "Original");
        assert_eq!(after_meta.metadata, meta);

        assert!(sessions.update("s1", Some("Renamed"), None).unwrap());
        let after_title = sessions.get("s1").unwrap().expect("session");
        assert_eq!(after_title.title, "Renamed");
        assert_eq!(after_title.metadata, meta);
        assert_eq!(after_title.created_at, created.created_at);
        assert!(after_title.updated_at >= created.updated_at);

        // Updating a missing session reports false instead of inserting.
        assert!(!sessions.update("ghost", Some("Nope"), None).unwrap());
        assert!(sessions.get("ghost").unwrap().is_none());
        assert!(!sessions.delete("ghost").unwrap());
    }

    #[test]
    fn w087_scrub_run_insert_persists_and_rejects_duplicate() {
        let db = w087_db();
        let repo = ScrubRunRepo::new(db.clone());
        repo.insert(&StoredScrubRun {
            id: "run-1".to_string(),
            started_at: 111,
            sessions_scanned: 3,
            images_extracted: 2,
            bytes_extracted: 4096,
            backup_path: Some("/tmp/backup.zip".to_string()),
        })
        .unwrap();
        repo.insert(&StoredScrubRun {
            id: "run-2".to_string(),
            started_at: 222,
            sessions_scanned: 0,
            images_extracted: 0,
            bytes_extracted: 0,
            backup_path: None,
        })
        .unwrap();

        // Duplicate id is a primary-key error, not a silent replace.
        assert!(repo
            .insert(&StoredScrubRun {
                id: "run-1".to_string(),
                started_at: 333,
                sessions_scanned: 9,
                images_extracted: 9,
                bytes_extracted: 9,
                backup_path: None,
            })
            .is_err());

        let conn = db.conn.lock().expect("database mutex poisoned");
        let count: i64 = conn
            .query_row("select count(*) from scrub_runs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
        let row1: (i64, i64, i64, Option<String>) = conn
            .query_row(
                "select sessions_scanned, images_extracted, bytes_extracted, backup_path from scrub_runs where id = ?1",
                params!["run-1"],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(row1, (3, 2, 4096, Some("/tmp/backup.zip".to_string())));
        let backup2: Option<String> = conn
            .query_row(
                "select backup_path from scrub_runs where id = ?1",
                params!["run-2"],
                |row| row.get(0),
            )
            .unwrap();
        drop(conn);
        assert!(backup2.is_none());
    }

    #[test]
    fn w087_sticker_put_upsert_replaces_blob_and_delete_is_idempotent() {
        let repo = StickerRepo::new(w087_db());
        assert!(repo.get("absent").unwrap().is_none());

        let first = repo
            .put("st1", "cat", &[1, 2, 3], None, None, None)
            .unwrap();
        assert_eq!(first.data, vec![1, 2, 3]);
        assert!(first.label.is_none());

        // Re-putting the same id replaces name, bytes and metadata and
        // does not create a second row.
        repo.put(
            "st1",
            "dog",
            &[9, 8],
            Some("Dog"),
            Some("hero"),
            Some("image/png"),
        )
        .unwrap();
        let listed = repo.list().unwrap();
        assert_eq!(listed.len(), 1);
        let got = repo.get("st1").unwrap().expect("sticker exists");
        assert_eq!(got.name, "dog");
        assert_eq!(got.data, vec![9, 8]);
        assert_eq!(got.label.as_deref(), Some("Dog"));
        assert_eq!(got.character_id.as_deref(), Some("hero"));
        assert_eq!(got.mime_type.as_deref(), Some("image/png"));

        assert!(repo.delete("st1").unwrap());
        assert!(!repo.delete("st1").unwrap());
        assert!(repo.get("st1").unwrap().is_none());
        assert!(repo.list().unwrap().is_empty());
    }

    #[test]
    fn w087_summary_scope_matches_and_escape_like_branches() {
        let summary = |character_id: Option<&str>, universe_id: Option<&str>| StoredSummary {
            id: "x".to_string(),
            day: "2026-01-01".to_string(),
            content: "body".to_string(),
            source_session_ids: vec![],
            token_estimate: 1,
            created_at: 1,
            character_id: character_id.map(str::to_string),
            universe_id: universe_id.map(str::to_string),
        };
        let scope = |character_id: Option<&str>, universe_id: Option<&str>| SummaryScope {
            character_id: character_id.map(str::to_string),
            universe_id: universe_id.map(str::to_string),
        };

        // Global rows (both NULL) are readable by every scope.
        let global = summary(None, None);
        assert!(SummaryScope::all().matches(&global));
        assert!(scope(Some("hero"), Some("u1")).matches(&global));
        assert!(scope(Some("anyone"), None).matches(&global));

        // Scoped rows: None filters admit all, Some filters must match
        // the row value exactly when the row carries one.
        let hero_u1 = summary(Some("hero"), Some("u1"));
        assert!(SummaryScope::all().matches(&hero_u1));
        assert!(scope(Some("hero"), None).matches(&hero_u1));
        assert!(!scope(Some("villain"), None).matches(&hero_u1));
        assert!(scope(None, Some("u1")).matches(&hero_u1));
        assert!(!scope(None, Some("u2")).matches(&hero_u1));
        assert!(scope(Some("hero"), Some("u1")).matches(&hero_u1));
        assert!(!scope(Some("hero"), Some("u2")).matches(&hero_u1));
        assert!(!scope(Some("villain"), Some("u1")).matches(&hero_u1));

        // Half-scoped rows: a NULL side admits any filter on that side.
        let hero_only = summary(Some("hero"), None);
        assert!(scope(Some("hero"), Some("u2")).matches(&hero_only));
        assert!(!scope(Some("villain"), Some("u2")).matches(&hero_only));

        // escape_like escapes every LIKE metacharacter and leaves the
        // rest (and the empty string) untouched.
        assert_eq!(escape_like(""), "");
        assert_eq!(escape_like("plain-key_1"), "plain-key\\_1");
        assert_eq!(escape_like("100%"), "100\\%");
        assert_eq!(escape_like("a\\b"), "a\\\\b");
        assert_eq!(escape_like("%_\\"), "\\%\\_\\\\");
    }

    #[test]
    fn provider_multi_instance_coexistence_and_delete_instance() {
        let db = w087_db();
        let repo = ProviderRepo::new(db);
        let primary = StoredProvider {
            id: "openai".to_string(),
            kind: ProviderKind::OpenAiCompatible,
            config: serde_json::json!({ "model": "gpt-4o", "api_key": "KEY-PRIMARY" }),
            enabled: true,
            updated_at: 100,
            instance_id: String::new(),
            label: "Primary".to_string(),
            is_primary: true,
        };
        let secondary = StoredProvider {
            id: "openai".to_string(),
            kind: ProviderKind::OpenAiCompatible,
            config: serde_json::json!({ "model": "gpt-4o-mini", "api_key": "KEY-SECONDARY" }),
            enabled: true,
            updated_at: 200,
            instance_id: "secondary".to_string(),
            label: "Secondary".to_string(),
            is_primary: false,
        };
        repo.upsert_instance(&primary).unwrap();
        repo.upsert_instance(&secondary).unwrap();

        let got_primary = repo
            .get_instance("openai", "")
            .unwrap()
            .expect("primary instance must coexist alongside secondary");
        let got_secondary = repo
            .get_instance("openai", "secondary")
            .unwrap()
            .expect("secondary instance must exist");
        assert_eq!(got_primary.config["api_key"], "KEY-PRIMARY");
        assert_eq!(got_secondary.config["api_key"], "KEY-SECONDARY");
        assert_eq!(repo.list().unwrap().len(), 2);

        // `get(id)` returns the primary instance deterministically.
        assert_eq!(repo.get("openai").unwrap().unwrap().instance_id, "");
        repo.set_primary("openai", "secondary").unwrap();
        assert_eq!(
            repo.get("openai").unwrap().unwrap().instance_id,
            "secondary"
        );
        assert!(!repo.get_instance("openai", "").unwrap().unwrap().is_primary);
        assert!(
            repo.get_instance("openai", "secondary")
                .unwrap()
                .unwrap()
                .is_primary
        );

        // `delete_instance` deletes only the named instance.
        assert!(repo.delete_instance("openai", "secondary").unwrap());
        assert!(!repo.delete_instance("openai", "secondary").unwrap());
        assert!(repo.get_instance("openai", "secondary").unwrap().is_none());
        assert!(repo.get_instance("openai", "").unwrap().is_some());
        // Only the named instance disappeared, and the primary lookup now
        // falls back to the surviving row.
        assert_eq!(repo.list().unwrap().len(), 1);
        assert_eq!(repo.get("openai").unwrap().unwrap().instance_id, "");
        assert_eq!(
            repo.get("openai").unwrap().unwrap().config["api_key"],
            "KEY-PRIMARY"
        );
    }

    #[test]
    fn migration_v15_rebuilds_providers_with_composite_primary_key_preserving_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy-v14.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "create table providers (
                     id text primary key,
                     kind text not null,
                     config text not null,
                     enabled integer not null default 1,
                     updated_at integer not null,
                     instance_id text not null default '',
                     label text not null default '',
                     is_primary integer not null default 0
                 );
                 insert into providers (id, kind, config, enabled, updated_at, instance_id, label, is_primary)
                 values ('openai', 'open-ai-compatible', '{\"model\":\"gpt-4o\",\"api_key\":\"LEGACY-KEY\"}', 1, 1000, '', 'Legacy', 1);
                 pragma user_version = 14;",
            )
            .unwrap();
        }

        let db = Database::open(&path).unwrap();
        let version: i32 = db
            .with_connection(|c| Ok(c.query_row("PRAGMA user_version", [], |row| row.get(0))?))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);

        let repo = ProviderRepo::new(db);
        let legacy = repo
            .get_instance("openai", "")
            .unwrap()
            .expect("legacy row must survive v15 migration");
        assert_eq!(legacy.config["api_key"], "LEGACY-KEY");
        assert_eq!(legacy.label, "Legacy");
        assert!(legacy.is_primary);

        // Now a second named instance for the same provider id must coexist.
        repo.upsert_instance(&StoredProvider {
            id: "openai".to_string(),
            kind: ProviderKind::OpenAiCompatible,
            config: serde_json::json!({ "model": "gpt-4o-mini" }),
            enabled: true,
            updated_at: 2000,
            instance_id: "secondary".to_string(),
            label: "Secondary".to_string(),
            is_primary: false,
        })
        .unwrap();
        assert_eq!(repo.list().unwrap().len(), 2);
        drop(repo);

        // Reopening must be idempotent and preserve both rows.
        let reopened = Database::open(&path).unwrap();
        let repo2 = ProviderRepo::new(reopened);
        assert_eq!(repo2.list().unwrap().len(), 2);
        assert!(repo2.get_instance("openai", "").unwrap().is_some());
        assert!(repo2.get_instance("openai", "secondary").unwrap().is_some());
    }
}
