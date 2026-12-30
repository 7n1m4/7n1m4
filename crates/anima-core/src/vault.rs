// SPDX-License-Identifier: MIT

//! Data vault (P9 wave ④): export/import of local user data as a plain,
//! human-readable ZIP archive, plus the chat-history "session media scrub".
//!
//! The daemon stores user data as:
//!
//! - **chats** — `sessions` / `messages` (SQLite),
//! - **memory** — `summaries` / `journal_entries` / `memory_embeddings` (SQLite),
//! - **providers** — `providers` (SQLite; **contains API keys**, see manifest),
//! - **characters** — CCv2/CCv3 card files under `<profile>/cards` plus the
//!   daemon's SQLite `cards` table (exported as `characters/sqlite_cards.json`).
//!
//! Backgrounds are Flutter client-local state (`scenes.json` in the app
//! support directory, written by the former Vue background gallery's
//! successor); the daemon keeps no background store, so `backgrounds` is not
//! an exportable vault domain and is rejected rather than silently omitted.
//!
//! The archive format is a *stored* (uncompressed) ZIP with human-readable
//! JSON documents, matching the deleted Vue app's "selective, human-readable
//! ZIP archives" promise. No compression is used because the consumers here
//! are in-process: the format stays byte-simple and debuggable by hand.
//!
//! Restore semantics ([`commit_archive`]) are deliberately narrow: sessions,
//! messages, summaries, journal entries, and SQLite-backed character cards
//! are inserted with `INSERT OR IGNORE` (existing rows win). Raw filesystem
//! card files and provider credentials are **not** applied by commit in this
//! build; the report lists them under `not_applied` so callers can surface
//! that honestly.
//!
//! Scrubbing ([`scrub_session_media`]) scans `messages` for inline
//! `data:image/*;base64,…` payloads (and the raw tool-payload variant the Vue
//! app targets — both look like base64 image data URLs to this scanner),
//! writes each decoded image to `<backgrounds>/scrubbed/<fnv-hash>.<ext>`,
//! and replaces the payload in the message with a compact
//! `![image](airi-asset://<fnv-hash>.<ext>)` pointer. A pre-scrub backup
//! archive is written to `<backgrounds>/scrub-backups/` when requested
//! (default `true` for UI-driven flows) and is **not** skipped by any UI that
//! asks for a backup; `create_backup = false` exists for the explicit
//! "scrub without backup" path.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{bail, Context, Result};
use base64::Engine;
use serde::{Deserialize, Serialize};

use anima_store::{
    MessageRepo, ScrubRunRepo, StoredCard, StoredEchoChip, StoredJournalEntry, StoredScrubRun,
    StoredSession, StoredSummary,
};

// ============================================================================
// Stored ZIP writer/reader (uncompressed; PKZIP APPNOTE 4.5 subset)
// ============================================================================

fn crc32(data: &[u8]) -> u32 {
    use std::sync::OnceLock;
    static TABLE: OnceLock<[u32; 256]> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    (c >> 1) ^ 0xEDB8_8320
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        t
    });
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc = table[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

/// Write a stored (uncompressed) ZIP archive containing `files`.
///
/// `files` is `(name, contents)` in insertion order. Names must use `/`
/// separators and must not be absolute or contain `..` (rejected).
pub fn zip_stored(files: &[(&str, &[u8])]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        if name.is_empty() || name.starts_with('/') || name.split('/').any(|seg| seg == "..") {
            bail!("zip entry name rejected: {name:?}");
        }
        let offset = u32::try_from(out.len()).context("archive exceeds 4 GiB")?;
        let crc = crc32(data);
        let size = u32::try_from(data.len()).context("zip entry exceeds 4 GiB")?;
        let name_bytes = name.as_bytes();
        let name_len = u16::try_from(name_bytes.len()).context("zip entry name too long")?;

        let (dos_time, dos_date) = dos_time_date();
        out.write_all(b"PK\x03\x04")?;
        out.write_all(&20u16.to_le_bytes())?; // version needed
        out.write_all(&0u16.to_le_bytes())?; // flags
        out.write_all(&0u16.to_le_bytes())?; // stored
        out.write_all(&dos_time.to_le_bytes())?;
        out.write_all(&dos_date.to_le_bytes())?;
        out.write_all(&crc.to_le_bytes())?;
        out.write_all(&size.to_le_bytes())?; // compressed size
        out.write_all(&size.to_le_bytes())?; // uncompressed size
        out.write_all(&name_len.to_le_bytes())?;
        out.write_all(&0u16.to_le_bytes())?; // extra len
        out.write_all(name_bytes)?;
        out.write_all(data)?;

        central.write_all(b"PK\x01\x02")?;
        central.write_all(&20u16.to_le_bytes())?; // version made by
        central.write_all(&20u16.to_le_bytes())?; // version needed
        central.write_all(&0u16.to_le_bytes())?; // flags
        central.write_all(&0u16.to_le_bytes())?; // method: stored
        central.write_all(&dos_time.to_le_bytes())?;
        central.write_all(&dos_date.to_le_bytes())?;
        central.write_all(&crc.to_le_bytes())?;
        central.write_all(&size.to_le_bytes())?;
        central.write_all(&size.to_le_bytes())?;
        central.write_all(&name_len.to_le_bytes())?;
        central.write_all(&0u16.to_le_bytes())?; // extra len
        central.write_all(&0u16.to_le_bytes())?; // comment len
        central.write_all(&0u16.to_le_bytes())?; // disk number
        central.write_all(&0u16.to_le_bytes())?; // internal attrs
        central.write_all(&0u32.to_le_bytes())?; // external attrs
        central.write_all(&offset.to_le_bytes())?;
        central.write_all(name_bytes)?;
    }

    let central_offset = u32::try_from(out.len()).context("archive exceeds 4 GiB")?;
    out.write_all(&central)?;
    let central_len = u32::try_from(central.len()).context("central directory too large")?;
    let entry_count = u16::try_from(files.len()).context("too many zip entries")?;

    out.write_all(b"PK\x05\x06")?;
    out.write_all(&0u16.to_le_bytes())?; // disk number
    out.write_all(&0u16.to_le_bytes())?; // central dir start disk
    out.write_all(&entry_count.to_le_bytes())?;
    out.write_all(&entry_count.to_le_bytes())?;
    out.write_all(&central_len.to_le_bytes())?;
    out.write_all(&central_offset.to_le_bytes())?;
    out.write_all(&0u16.to_le_bytes())?; // comment len
    Ok(out)
}

fn dos_time_date() -> (u16, u16) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // Convert UTC epoch seconds to a DOS date/time pair.
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    let dos_time = ((second / 2) | (minute << 5) | (hour << 11)) as u16;
    let dos_date = ((d as u64) | ((m as u64) << 5) | ((y as u64 - 1980) << 9)) as u16;
    (dos_time, dos_date)
}

/// Howard Hinnant's civil_from_days algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub(crate) struct ZipEntry {
    pub(crate) name: String,
    pub(crate) data: Vec<u8>,
}

/// Read a stored ZIP archive produced by [`zip_stored`] (and compatible
/// stored archives). Rejects anything compressed or with `..` names.
pub(crate) fn zip_read(bytes: &[u8]) -> Result<Vec<ZipEntry>> {
    // Locate the end-of-central-directory record by scanning from the tail.
    let eocd_pos = find_eocd(bytes).context("not a ZIP archive (no end-of-central-directory)")?;
    let eocd = &bytes[eocd_pos..];
    if eocd.len() < 22 {
        bail!("truncated end-of-central-directory");
    }
    let count = u16::from_le_bytes(eocd[10..12].try_into().unwrap()) as usize;
    let cd_size = u32::from_le_bytes(eocd[12..16].try_into().unwrap()) as usize;
    let cd_offset = u32::from_le_bytes(eocd[16..20].try_into().unwrap()) as usize;
    // `cd_offset`/`cd_size` come straight from the untrusted EOCD, so use checked
    // arithmetic: a hand-edited archive can make the sum wrap and slip past the
    // `bytes.len()` check below.
    let cd_end = cd_offset
        .checked_add(cd_size)
        .context("central-directory offset overflow")?;
    if cd_end > bytes.len() {
        bail!("central directory extends past end of archive");
    }

    let mut entries = Vec::new();
    let mut pos = cd_offset;
    for _ in 0..count {
        // Every slice below is derived from attacker-controlled offsets/lengths;
        // each is bounds-checked before use so a truncated or hand-edited archive
        // returns an error instead of panicking across the native boundary.
        let entry_end = pos
            .checked_add(46)
            .context("central-directory entry offset overflow")?;
        if entry_end > bytes.len() {
            bail!("truncated central-directory entry at offset {pos}");
        }
        if bytes[pos..pos + 4] != b"PK\x01\x02"[..] {
            bail!("bad central-directory signature at offset {pos}");
        }
        let method = u16::from_le_bytes(bytes[pos + 10..pos + 12].try_into().unwrap());
        let crc = u32::from_le_bytes(bytes[pos + 16..pos + 20].try_into().unwrap());
        let size = u32::from_le_bytes(bytes[pos + 24..pos + 28].try_into().unwrap()) as usize;
        let name_len = u16::from_le_bytes(bytes[pos + 28..pos + 30].try_into().unwrap()) as usize;
        let extra_len = u16::from_le_bytes(bytes[pos + 30..pos + 32].try_into().unwrap()) as usize;
        let comment_len =
            u16::from_le_bytes(bytes[pos + 32..pos + 34].try_into().unwrap()) as usize;
        let local_offset =
            u32::from_le_bytes(bytes[pos + 42..pos + 46].try_into().unwrap()) as usize;
        // `pos + 46` is already known in range from `entry_end`, so only the
        // name length can push the slice out of bounds.
        let name_end = entry_end
            .checked_add(name_len)
            .context("central-directory entry name length overflow")?;
        if name_end > bytes.len() {
            bail!("truncated central-directory entry name at offset {pos}");
        }
        let name = std::str::from_utf8(&bytes[pos + 46..name_end])
            .context("zip entry name is not UTF-8")?
            .to_string();

        if method != 0 {
            bail!(
                "unsupported compression method {method} for entry {name:?} (stored archives only)"
            );
        }
        if name.split('/').any(|seg| seg == "..") {
            bail!("zip entry name rejected: {name:?}");
        }

        // Read the local header to find the data range.
        let local_end = local_offset
            .checked_add(30)
            .context("local-file-header offset overflow")?;
        if local_end > bytes.len() {
            bail!("truncated local file header for entry {name:?} at offset {local_offset}");
        }
        if bytes[local_offset..local_offset + 4] != b"PK\x03\x04"[..] {
            bail!("bad local-file-header signature for entry {name:?}");
        }
        let local_name_len = u16::from_le_bytes(
            bytes[local_offset + 26..local_offset + 28]
                .try_into()
                .unwrap(),
        ) as usize;
        let local_extra_len = u16::from_le_bytes(
            bytes[local_offset + 28..local_offset + 30]
                .try_into()
                .unwrap(),
        ) as usize;
        let data_start = local_end
            .checked_add(local_name_len)
            .and_then(|p| p.checked_add(local_extra_len))
            .context("local-file-header data offset overflow")?;
        let data_end = data_start
            .checked_add(size)
            .context("zip entry size overflow")?;
        if data_end > bytes.len() {
            bail!("entry {name:?} extends past end of archive");
        }
        if crc32(&bytes[data_start..data_end]) != crc {
            bail!("entry {name:?} has a bad CRC-32");
        }
        entries.push(ZipEntry {
            name,
            data: bytes[data_start..data_end].to_vec(),
        });
        // `entry_end` already advanced past the fixed 46-byte record; the record
        // is only bounds-checked against `bytes.len()`, not `cd_end`, because a
        // valid archive's EOCD may under-report the directory size.
        pos = entry_end
            .checked_add(name_len)
            .and_then(|p| p.checked_add(extra_len))
            .and_then(|p| p.checked_add(comment_len))
            .context("central-directory entry length overflow")?;
    }
    Ok(entries)
}

fn find_eocd(bytes: &[u8]) -> Option<usize> {
    let end = bytes.len().checked_sub(22)?;
    let min = bytes.len().saturating_sub(22 + 65_535);
    (min..=end)
        .rev()
        .find(|&i| bytes[i..i + 4] == b"PK\x05\x06"[..])
}

// ============================================================================
// Vault API
// ============================================================================

/// Which data domains a vault operation covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaultSelection {
    /// Character cards (card files on disk).
    pub characters: bool,
    /// Chat sessions + messages (SQLite).
    pub chats: bool,
    /// Memory: summaries, journal entries, embeddings index (SQLite).
    pub memory: bool,
    /// AI provider configuration, **including credentials** (SQLite).
    pub providers: bool,
}

impl VaultSelection {
    /// Everything, or only the given ids (`characters|chats|memory|providers`).
    /// Unknown ids (including the unsupported `backgrounds`) are ignored here;
    /// the gateway validates domain ids before parsing so an unsupported
    /// selection is an explicit error, never a silently empty archive.
    pub fn parse(ids: &[&str]) -> Self {
        Self {
            characters: ids.contains(&"characters"),
            chats: ids.contains(&"chats"),
            memory: ids.contains(&"memory"),
            providers: ids.contains(&"providers"),
        }
    }

    /// All domains enabled.
    pub fn all() -> Self {
        Self::parse(&["characters", "chats", "memory", "providers"])
    }
}

/// Per-domain statistics for the Data page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainStats {
    /// Domain id (`characters` / `chats` / `memory` / `providers`).
    pub id: String,
    /// Logical entry count (sessions for chats, files for characters, …).
    pub count: u64,
    /// Estimated bytes on disk / in SQLite.
    pub bytes: u64,
}

/// Vault statistics snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultStats {
    /// Per-domain rows.
    pub domains: Vec<DomainStats>,
    /// Sum of domain bytes.
    pub total_bytes: u64,
    /// Sum of domain counts.
    pub total_count: u64,
}

fn message_and_session_bytes(db: &anima_store::Database) -> Result<(u64, u64, u64)> {
    db.with_connection(|conn| {
        let (sessions, sess_bytes): (u64, u64) = conn.query_row(
            "select count(*), coalesce(sum(length(metadata) + length(title)), 0) from sessions",
            [],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
        )?;
        let (messages, msg_bytes): (u64, u64) = conn.query_row(
            "select count(*), coalesce(sum(length(content) + length(metadata)), 0) from messages",
            [],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
        )?;
        Ok((sessions, messages, sess_bytes + msg_bytes))
    })
}

/// Row counts used by vault status, separate from the serialized domain totals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VaultRowCounts {
    /// Individual messages, excluding sessions.
    pub messages: u64,
    /// Daily summaries.
    pub summaries: u64,
    /// Journal entries, excluding standalone embeddings.
    pub journal_entries: u64,
}

fn memory_domain_bytes(db: &anima_store::Database) -> Result<(u64, u64, u64, u64)> {
    db.with_connection(|conn| {
        let (a, ab): (u64, u64) = conn.query_row(
            "select count(*), coalesce(sum(length(content) + length(source_session_ids)), 0) from summaries",
            [],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
        )?;
        let (b, bb): (u64, u64) = conn.query_row(
            "select count(*), coalesce(sum(length(content) + coalesce(length(embedding), 0)), 0) from journal_entries",
            [],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
        )?;
        let (c, cb): (u64, u64) = conn.query_row(
            "select count(*), coalesce(sum(length(content) + length(vector)), 0) from memory_embeddings",
            [],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
        )?;
        Ok((a, b, c, ab + bb + cb))
    })
}

fn provider_domain_bytes(db: &anima_store::Database) -> Result<(u64, u64)> {
    db.with_connection(|conn| {
        let (count, bytes): (u64, u64) = conn.query_row(
            "select count(*), coalesce(sum(length(config)), 0) from providers",
            [],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
        )?;
        Ok((count, bytes))
    })
}

fn card_domain_bytes(card_dirs: &[PathBuf]) -> (u64, u64) {
    let mut count = 0u64;
    let mut bytes = 0u64;
    for dir in card_dirs {
        count_card_files(dir, &mut count, &mut bytes);
    }
    (count, bytes)
}

fn count_card_files(dir: &Path, count: &mut u64, bytes: &mut u64) {
    if !std::fs::symlink_metadata(dir).is_ok_and(|metadata| metadata.is_dir()) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            count_card_files(&path, count, bytes);
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(ext.to_ascii_lowercase().as_str(), "png" | "json") {
            continue;
        }
        if let Ok(meta) = std::fs::metadata(&path) {
            *count += 1;
            *bytes += meta.len();
        }
    }
}

fn sqlite_table_exists(conn: &rusqlite::Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "select exists(select 1 from sqlite_master where type = 'table' and name = ?1)",
        [table],
        |r| r.get::<_, i32>(0).map(|v| v != 0),
    )
}

/// Whether a `settings` table key must be excluded from unencrypted vault
/// export and import. Combines [`crate::providers::is_secret_key`] with the
/// daemon's `settings/mcp` section (whose `env`/`headers` maps carry arbitrary
/// credentials).
fn is_vault_secret_setting_key(key: &str) -> bool {
    crate::providers::is_secret_key(key) || key.eq_ignore_ascii_case("settings/mcp")
}

/// Parse a setting's JSON payload and strip any nested secret-shaped config
/// keys (e.g. `token`, `apiKey`) before exporting or importing.
fn sanitize_setting_value_json(key: &str, raw: &str) -> Result<String> {
    let parsed: serde_json::Value = serde_json::from_str(raw)?;
    sanitize_setting_value(key, &parsed)
}

fn sanitize_setting_value(key: &str, value: &serde_json::Value) -> Result<String> {
    let cleaned = crate::providers::strip_secret_config_keys(value);
    let cleaned = if key.eq_ignore_ascii_case("settings/mcp/server-args") {
        sanitize_vault_argv(cleaned)
    } else {
        cleaned
    };
    Ok(serde_json::to_string(&cleaned)?)
}

fn sanitize_vault_argv(value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::Array(mut items) => {
            for item in &mut items {
                if !item.is_string() {
                    *item = sanitize_vault_argv(std::mem::take(item));
                }
            }
            Value::Array(crate::providers::mask_argv(&items, Clone::clone))
        }
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| (key, sanitize_vault_argv(value)))
                .collect(),
        ),
        Value::String(raw) => {
            if let Ok(items) = serde_json::from_str::<Vec<Value>>(&raw) {
                // Preserve the legacy string container when its contents are
                // unambiguously a JSON argv array; never invent shell quoting.
                Value::String(sanitize_vault_argv(Value::Array(items)).to_string())
            } else if raw.is_empty() {
                Value::String(raw)
            } else {
                Value::String(crate::providers::MCP_SECRET_MASK.into())
            }
        }
        other => other,
    }
}

#[derive(Deserialize)]
struct ArchiveMemoryEmbeddingRow {
    id: String,
    kind: String,
    content: String,
    vector: Vec<f32>,
    created_at: i64,
}

#[derive(Serialize, Deserialize)]
struct ArchiveSettingRow {
    key: String,
    value: serde_json::Value,
    #[serde(default)]
    updated_at: i64,
}

fn sanitize_archive_setting_value(key: &str, value: &serde_json::Value) -> Result<String> {
    match value {
        serde_json::Value::String(raw) => sanitize_setting_value_json(key, raw),
        other => sanitize_setting_value(key, other),
    }
}

/// Character cards stored in the daemon's SQLite `cards` table, oldest first.
///
/// Returns an empty vec when the `cards` table does not exist so pre-v7
/// databases still export the filesystem `card_dirs` alone.
fn sqlite_card_documents(conn: &rusqlite::Connection) -> Result<Vec<StoredCard>> {
    if !sqlite_table_exists(conn, "cards")? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "select id, name, document, created_at, updated_at
         from cards order by updated_at asc, rowid asc",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(StoredCard {
            id: r.get(0)?,
            name: r.get(1)?,
            document: r.get(2)?,
            created_at: r.get(3)?,
            updated_at: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// `(count, document bytes)` for SQLite `cards` rows; `(0, 0)` when the table
/// is absent so pre-v7 databases still report characters from `card_dirs`.
fn sqlite_card_domain_stats(db: &anima_store::Database) -> Result<(u64, u64)> {
    db.with_connection(|conn| {
        let exists: bool = conn.query_row(
            "select exists(select 1 from sqlite_master where type = 'table' and name = 'cards')",
            [],
            |r| r.get::<_, i32>(0).map(|v| v != 0),
        )?;
        if !exists {
            return Ok((0, 0));
        }
        let (count, bytes): (u64, u64) = conn.query_row(
            "select count(*), coalesce(sum(length(document)), 0) from cards",
            [],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
        )?;
        Ok((count, bytes))
    })
}

/// Compute per-domain stats for the vault. `card_dirs` are scanned for card
/// files and the SQLite `cards` table is counted (characters domain); pass an
/// empty slice to skip the filesystem scan.
pub fn stats(db: &anima_store::Database, card_dirs: &[PathBuf]) -> Result<VaultStats> {
    stats_with_counts(db, card_dirs).map(|(stats, _)| stats)
}

/// Collect the domain totals and their component counts in one pass.
pub fn stats_with_counts(
    db: &anima_store::Database,
    card_dirs: &[PathBuf],
) -> Result<(VaultStats, VaultRowCounts)> {
    let (sessions, messages, chat_bytes) = message_and_session_bytes(db)?;
    let (summaries, journal_entries, embeddings, memory_bytes) = memory_domain_bytes(db)?;
    let (provider_count, provider_bytes) = provider_domain_bytes(db)?;
    let (fs_count, fs_bytes) = card_domain_bytes(card_dirs);
    let (db_count, db_bytes) = sqlite_card_domain_stats(db)?;
    let (card_count, card_bytes) = (fs_count + db_count, fs_bytes + db_bytes);

    let domains = vec![
        DomainStats {
            id: "chats".into(),
            count: sessions,
            bytes: chat_bytes,
        },
        DomainStats {
            id: "memory".into(),
            count: summaries + journal_entries + embeddings,
            bytes: memory_bytes,
        },
        DomainStats {
            id: "providers".into(),
            count: provider_count,
            bytes: provider_bytes,
        },
        DomainStats {
            id: "characters".into(),
            count: card_count,
            bytes: card_bytes,
        },
    ];
    let total_bytes = domains.iter().map(|d| d.bytes).sum();
    let total_count = domains.iter().map(|d| d.count).sum();
    Ok((
        VaultStats {
            domains,
            total_bytes,
            total_count,
        },
        VaultRowCounts {
            messages,
            summaries,
            journal_entries,
        },
    ))
}

#[derive(Serialize)]
struct Manifest {
    format: &'static str,
    version: u8,
    created_at: i64,
    includes_secrets: bool,
    domains: Vec<String>,
    counts: serde_json::Map<String, serde_json::Value>,
    notes: Vec<String>,
}

/// Process-local counter appended to the millisecond timestamp so two scrub
/// runs in the same millisecond still get distinct, human-readable ids.
static SCRUB_RUN_SEQ: AtomicU64 = AtomicU64::new(0);

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn card_documents(card_dirs: &[PathBuf]) -> Result<Vec<(PathBuf, serde_json::Value, Vec<u8>)>> {
    let mut out = Vec::new();
    for dir in card_dirs {
        collect_cards_in(dir, &mut out)?;
    }
    Ok(out)
}

fn collect_cards_in(
    dir: &Path,
    out: &mut Vec<(PathBuf, serde_json::Value, Vec<u8>)>,
) -> Result<()> {
    if !std::fs::symlink_metadata(dir).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(());
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect_cards_in(&path, out)?;
            continue;
        }
        // Card discovery stays within the caller's profile, never following
        // links into credentials, recovery images, or another profile.
        if !kind.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if !matches!(ext.as_deref(), Some("png") | Some("json")) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let card = if ext.as_deref() == Some("png") {
            crate::cards::extract_card_from_png(&bytes)
        } else {
            crate::cards::parse_card_json(&bytes)
        };
        let Ok(card) = card else { continue };
        // Store the raw file alongside the parsed card so a restore can choose
        // either representation.
        out.push((
            path,
            serde_json::json!({"name": card.name(), "spec": card.spec.to_string()}),
            bytes,
        ));
    }
    Ok(())
}

#[derive(Default)]
struct ArchiveRows {
    sessions: Vec<StoredSession>,
    messages: Vec<anima_store::StoredMessage>,
    summaries: Vec<StoredSummary>,
    journals: Vec<StoredJournalEntry>,
    embeddings: Vec<serde_json::Value>,
    echo_chips: Vec<StoredEchoChip>,
    providers: Vec<anima_store::StoredProvider>,
    sqlite_cards: Vec<StoredCard>,
    settings: Vec<(String, String, i64)>,
}

fn archive_rows(
    conn: &rusqlite::Connection,
    selection: VaultSelection,
    read_messages: impl FnOnce(&rusqlite::Connection) -> Result<Vec<anima_store::StoredMessage>>,
) -> Result<ArchiveRows> {
    let mut snapshot = ArchiveRows::default();
    if selection.chats {
        snapshot.sessions = anima_store::SessionRepo::list_on(conn)?;
        snapshot.messages = read_messages(conn)?;
    }
    if selection.memory {
        {
            let mut stmt = conn.prepare(
                "select id, day, content, source_session_ids, token_estimate, created_at, character_id, universe_id
                 from summaries order by created_at asc",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(StoredSummary {
                        id: r.get(0)?,
                        day: r.get(1)?,
                        content: r.get(2)?,
                        source_session_ids: serde_json::from_str(&r.get::<_, String>(3)?)
                            .unwrap_or_default(),
                        token_estimate: r.get(4)?,
                        created_at: r.get(5)?,
                        character_id: r.get(6)?,
                        universe_id: r.get(7)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            snapshot.summaries = rows;
        }
        {
            let mut stmt = conn.prepare(
                "select id, kind, content, embedding, created_at, updated_at, character_id, universe_id
                 from journal_entries order by created_at asc",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    let embedding: Option<String> = r.get(3)?;
                    Ok(StoredJournalEntry {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        content: r.get(2)?,
                        embedding: embedding.and_then(|e| serde_json::from_str(&e).ok()),
                        created_at: r.get(4)?,
                        updated_at: r.get(5)?,
                        character_id: r.get(6)?,
                        universe_id: r.get(7)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            snapshot.journals = rows;
        }
        if sqlite_table_exists(conn, "memory_embeddings")? {
            let mut stmt = conn.prepare(
                "select id, kind, content, vector, created_at from memory_embeddings order by created_at asc",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(serde_json::json!({
                        "id": r.get::<_, String>(0)?,
                        "kind": r.get::<_, String>(1)?,
                        "content": r.get::<_, String>(2)?,
                        "vector": serde_json::from_str::<Vec<f32>>(&r.get::<_, String>(3)?).unwrap_or_default(),
                        "created_at": r.get::<_, i64>(4)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            snapshot.embeddings = rows;
        }
        if sqlite_table_exists(conn, "echo_chips")? {
            let mut stmt = conn.prepare(
                "select id, character_id, chip_json, created_at, universe_id
                 from echo_chips order by created_at asc, rowid asc",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(StoredEchoChip {
                        id: r.get(0)?,
                        character_id: r.get(1)?,
                        chip_json: r.get(2)?,
                        created_at: r.get(3)?,
                        universe_id: r.get(4)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            snapshot.echo_chips = rows;
        }
    }
    if selection.providers {
        snapshot.providers = anima_store::ProviderRepo::list_on(conn)?;
    }
    if selection.characters {
        snapshot.sqlite_cards = sqlite_card_documents(conn)?;
    }
    if (selection.chats || selection.memory || selection.characters)
        && sqlite_table_exists(conn, "settings")?
    {
        let mut stmt =
            conn.prepare("select key, value, updated_at from settings order by key asc")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        for row in rows {
            let row: (String, String, i64) = row?;
            if !is_vault_secret_setting_key(&row.0) {
                snapshot.settings.push(row);
            }
        }
    }
    Ok(snapshot)
}

/// Build the export archive for `selection`.
pub fn collect_archive(
    db: &anima_store::Database,
    card_dirs: &[PathBuf],
    selection: VaultSelection,
) -> Result<Vec<u8>> {
    collect_archive_with_messages(db, card_dirs, selection, MessageRepo::list_all_on)
}

fn collect_archive_with_messages(
    db: &anima_store::Database,
    card_dirs: &[PathBuf],
    selection: VaultSelection,
    read_messages: impl FnOnce(&rusqlite::Connection) -> Result<Vec<anima_store::StoredMessage>>,
) -> Result<Vec<u8>> {
    // Use one SQLite snapshot even across independent WAL writers. Release
    // the connection before filesystem scans, JSON serialization and packing.
    let ArchiveRows {
        sessions,
        messages,
        summaries,
        journals,
        embeddings,
        echo_chips,
        providers,
        sqlite_cards,
        settings,
    } = db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        let rows = archive_rows(&tx, selection, read_messages)?;
        tx.commit()?;
        Ok(rows)
    })?;
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut counts = serde_json::Map::new();
    if selection.chats {
        counts.insert("sessions".into(), sessions.len().into());
        counts.insert("messages".into(), messages.len().into());
        files.push((
            "chats/sessions.json".into(),
            serde_json::to_vec_pretty(&sessions)?,
        ));
        files.push((
            "chats/messages.json".into(),
            serde_json::to_vec_pretty(&messages)?,
        ));
        drop((sessions, messages));
    }
    if selection.memory {
        counts.insert("summaries".into(), summaries.len().into());
        counts.insert("journal_entries".into(), journals.len().into());
        counts.insert("memory_embeddings".into(), embeddings.len().into());
        counts.insert("echo_chips".into(), echo_chips.len().into());
        files.push((
            "memory/summaries.json".into(),
            serde_json::to_vec_pretty(&summaries)?,
        ));
        files.push((
            "memory/journal_entries.json".into(),
            serde_json::to_vec_pretty(&journals)?,
        ));
        files.push((
            "memory/memory_embeddings.json".into(),
            serde_json::to_vec_pretty(&embeddings)?,
        ));
        files.push((
            "memory/echo_chips.json".into(),
            serde_json::to_vec_pretty(&echo_chips)?,
        ));
        drop((summaries, journals, embeddings, echo_chips));
    }

    if selection.providers {
        counts.insert("providers".into(), providers.len().into());
        files.push((
            "providers/providers.json".into(),
            serde_json::to_vec_pretty(&providers)?,
        ));
        drop(providers);
    }

    if selection.characters {
        let docs = card_documents(card_dirs)?;
        counts.insert(
            "characters".into(),
            (docs.len() + sqlite_cards.len()).into(),
        );
        let mut names = Vec::with_capacity(docs.len() + sqlite_cards.len());
        for (path, meta, bytes) in docs {
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "card.bin".into());
            files.push((format!("characters/cards/{file_name}"), bytes));
            names.push(
                meta.get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned(),
            );
        }
        if !sqlite_cards.is_empty() {
            files.push((
                "characters/sqlite_cards.json".into(),
                serde_json::to_vec_pretty(&sqlite_cards)?,
            ));
        }
        names.extend(sqlite_cards.into_iter().map(|card| card.name));
        files.push((
            "characters/manifest.json".into(),
            serde_json::to_vec_pretty(&names)?,
        ));
    }

    if !settings.is_empty() {
        let mut non_secret_settings = Vec::with_capacity(settings.len());
        for (key, value, updated_at) in settings {
            let cleaned = sanitize_setting_value_json(&key, &value)?;
            non_secret_settings.push(ArchiveSettingRow {
                key,
                value: serde_json::Value::String(cleaned),
                updated_at,
            });
        }
        counts.insert("settings".into(), non_secret_settings.len().into());
        files.push((
            "settings/settings.json".into(),
            serde_json::to_vec_pretty(&non_secret_settings)?,
        ));
    }

    let mut domain_ids: Vec<String> = Vec::new();
    if selection.chats {
        domain_ids.push("chats".into());
    }
    if selection.memory {
        domain_ids.push("memory".into());
    }
    if selection.providers {
        domain_ids.push("providers".into());
    }
    if selection.characters {
        domain_ids.push("characters".into());
    }

    let manifest = Manifest {
        format: "airi-vault",
        version: 1,
        created_at: now_millis(),
        includes_secrets: selection.providers,
        domains: domain_ids,
        counts,
        notes: vec![
            "airi-vault stored-ZIP archive; chats/memory restore with existing-row-wins semantics.".into(),
            "providers/providers.json contains API credentials when the providers domain is selected.".into(),
        ],
    };
    files.push((
        "manifest.json".into(),
        serde_json::to_vec_pretty(&manifest)?,
    ));

    let files_ref: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    zip_stored(&files_ref)
}

/// What a vault archive contains, without writing anything.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InspectionReport {
    /// Format marker (`airi-vault`).
    pub format: String,
    /// Format version.
    pub version: u8,
    /// Archive creation time (ms), when the manifest carries it.
    pub created_at: Option<i64>,
    /// Whether the archive includes provider credentials.
    pub includes_secrets: bool,
    /// Per-domain entry counts: `[{ "id": "chats", "entries": n, "bytes": n }]`.
    pub domains: Vec<serde_json::Value>,
    /// Session count inside the archive.
    pub session_count: u64,
    /// Message count inside the archive.
    pub message_count: u64,
    /// Companion (card) names found in the archive.
    pub companion_names: Vec<String>,
}

/// Inspect a vault archive produced by [`collect_archive`]. Reads only.
pub fn inspect_archive(bytes: &[u8]) -> Result<InspectionReport> {
    let entries = zip_read(bytes)?;
    let by_name = |needle: &str| entries.iter().find(|e| e.name == needle);

    let manifest_bytes = by_name("manifest.json").context("archive has no manifest.json")?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&manifest_bytes.data).context("manifest.json is not valid JSON")?;
    let format = manifest
        .get("format")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if format != "airi-vault" {
        bail!("not an airi-vault archive (manifest format is {format:?})");
    }
    let version = manifest
        .get("version")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u8;
    let created_at = manifest.get("created_at").and_then(|v| v.as_i64());
    let includes_secrets = manifest
        .get("includes_secrets")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut domains = Vec::new();
    let mut session_count = 0u64;
    let mut message_count = 0u64;
    if let Some(s) = by_name("chats/sessions.json") {
        let sessions: serde_json::Value = serde_json::from_slice(&s.data)?;
        session_count = sessions.as_array().map_or(0, Vec::len) as u64;
        domains.push(
            serde_json::json!({"id": "chats", "sessions": session_count, "bytes": s.data.len()}),
        );
    }
    if let Some(m) = by_name("chats/messages.json") {
        let messages: serde_json::Value = serde_json::from_slice(&m.data)?;
        message_count = messages.as_array().map_or(0, Vec::len) as u64;
        if let Some(chats) = domains
            .iter_mut()
            .find(|d| d.get("id").and_then(|v| v.as_str()) == Some("chats"))
        {
            chats["messages"] = message_count.into();
            chats["bytes"] = (chats["bytes"].as_u64().unwrap_or(0) + m.data.len() as u64).into();
        }
    }
    for name in [
        "summaries.json",
        "journal_entries.json",
        "memory_embeddings.json",
        "echo_chips.json",
    ] {
        if let Some(m) = by_name(&format!("memory/{name}")) {
            let values: serde_json::Value = serde_json::from_slice(&m.data)?;
            let entries_n = values.as_array().map_or(0, Vec::len) as u64;
            domains.push(serde_json::json!({"id": format!("memory/{name}"), "entries": entries_n, "bytes": m.data.len()}));
        }
    }
    if let Some(s) = by_name("settings/settings.json") {
        let values: serde_json::Value = serde_json::from_slice(&s.data)?;
        let entries_n = values.as_array().map_or(0, Vec::len) as u64;
        domains.push(
            serde_json::json!({"id": "settings", "entries": entries_n, "bytes": s.data.len()}),
        );
    } else {
        let section_entries: Vec<&ZipEntry> = entries
            .iter()
            .filter(|e| e.name.starts_with("settings/") && e.name.ends_with(".json"))
            .collect();
        if !section_entries.is_empty() {
            let bytes: u64 = section_entries.iter().map(|e| e.data.len() as u64).sum();
            domains.push(serde_json::json!({
                "id": "settings",
                "entries": section_entries.len() as u64,
                "bytes": bytes
            }));
        }
    }
    if let Some(p) = by_name("providers/providers.json") {
        let providers: serde_json::Value = serde_json::from_slice(&p.data)?;
        let n = providers.as_array().map_or(0, Vec::len) as u64;
        domains.push(serde_json::json!({"id": "providers", "entries": n, "bytes": p.data.len()}));
    }
    let card_entries = entries
        .iter()
        .filter(|e| e.name.starts_with("characters/cards/"))
        .count() as u64;
    if card_entries > 0 {
        let bytes: u64 = entries
            .iter()
            .filter(|e| e.name.starts_with("characters/cards/"))
            .map(|e| e.data.len() as u64)
            .sum();
        domains
            .push(serde_json::json!({"id": "characters", "entries": card_entries, "bytes": bytes}));
    }

    let sqlite_cards: Vec<StoredCard> = match by_name("characters/sqlite_cards.json") {
        Some(s) => serde_json::from_slice(&s.data)?,
        None => Vec::new(),
    };
    if !sqlite_cards.is_empty() {
        let bytes: u64 = by_name("characters/sqlite_cards.json")
            .map(|s| s.data.len() as u64)
            .unwrap_or(0);
        if let Some(chars) = domains
            .iter_mut()
            .find(|d| d.get("id").and_then(|v| v.as_str()) == Some("characters"))
        {
            chars["entries"] =
                (chars["entries"].as_u64().unwrap_or(0) + sqlite_cards.len() as u64).into();
            chars["bytes"] = (chars["bytes"].as_u64().unwrap_or(0) + bytes).into();
        } else {
            domains.push(
                serde_json::json!({"id": "characters", "entries": sqlite_cards.len(), "bytes": bytes}),
            );
        }
    }

    let mut companion_names: Vec<String> = by_name("characters/manifest.json")
        .and_then(|m| serde_json::from_slice::<Vec<String>>(&m.data).ok())
        .unwrap_or_default();
    for card in &sqlite_cards {
        if !companion_names.contains(&card.name) {
            companion_names.push(card.name.clone());
        }
    }

    Ok(InspectionReport {
        format,
        version,
        created_at,
        includes_secrets,
        domains,
        session_count,
        message_count,
        companion_names,
    })
}

/// Outcome of applying an archive to the local store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitReport {
    /// Sessions inserted.
    pub sessions_inserted: u64,
    /// Sessions skipped because the id already exists.
    pub sessions_skipped: u64,
    /// Messages inserted.
    pub messages_inserted: u64,
    /// Messages skipped because the id already exists.
    pub messages_skipped: u64,
    /// Summaries inserted.
    pub summaries_inserted: u64,
    /// Journal entries inserted.
    pub journal_entries_inserted: u64,
    /// Domains that were applied (`chats`, `memory`).
    pub applied: Vec<String>,
    /// Domains present in the archive but intentionally not applied by this build.
    pub not_applied: Vec<String>,
}

/// Apply a vault archive to the local store.
///
/// Existing rows win (`INSERT OR IGNORE`); nothing is ever deleted or
/// overwritten. All domains commit together; any error rolls back the archive.
/// `chats`, `memory`, and SQLite-backed `characters` (via
/// `characters/sqlite_cards.json`) are applied; `providers` and raw
/// filesystem card files are reported in `not_applied`.
pub fn commit_archive(db: &anima_store::Database, bytes: &[u8]) -> Result<CommitReport> {
    commit_archive_with_settings(db, bytes, |_key, _value| Ok(()))
}

/// Apply an archive while validating each newly inserted, sanitized setting.
/// The callback runs inside the same transaction as every other domain write;
/// an error rolls back the complete restore.
pub fn commit_archive_with_settings<F>(
    db: &anima_store::Database,
    bytes: &[u8],
    mut validate_setting: F,
) -> Result<CommitReport>
where
    F: FnMut(&str, &str) -> Result<()>,
{
    let entries = zip_read(bytes)?;
    let by_name = |needle: &str| entries.iter().find(|e| e.name == needle);

    // Validate the manifest before writing anything.
    let manifest_bytes = by_name("manifest.json").context("archive has no manifest.json")?;
    let manifest: serde_json::Value =
        serde_json::from_slice(&manifest_bytes.data).context("manifest.json is not valid JSON")?;
    if manifest.get("format").and_then(|v| v.as_str()) != Some("airi-vault") {
        bail!("not an airi-vault archive");
    }
    let domain_names = |name: &str| entries.iter().any(|entry| entry.name.starts_with(name));

    // One archive is one decision: a bad later domain or SQL constraint must
    // roll back earlier domains too, not leave a partially restored profile.
    db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        let mut report = CommitReport {
            sessions_inserted: 0,
            sessions_skipped: 0,
            messages_inserted: 0,
            messages_skipped: 0,
            summaries_inserted: 0,
            journal_entries_inserted: 0,
            applied: Vec::new(),
            not_applied: Vec::new(),
        };

        if domain_names("chats/") {
            let sessions: Vec<StoredSession> = by_name("chats/sessions.json")
                .map(|entry| serde_json::from_slice(&entry.data))
                .transpose()?
                .unwrap_or_default();
            let messages: Vec<anima_store::StoredMessage> = by_name("chats/messages.json")
                .map(|entry| serde_json::from_slice(&entry.data))
                .transpose()?
                .unwrap_or_default();
            for session in &sessions {
                let inserted = tx.execute(
                    "insert or ignore into sessions (id, title, created_at, updated_at, metadata)
                     values (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![
                        session.id, session.title, session.created_at, session.updated_at,
                        serde_json::to_string(&session.metadata)?,
                    ],
                )?;
                if inserted > 0 { report.sessions_inserted += 1; }
                else { report.sessions_skipped += 1; }
            }
            for message in &messages {
                let inserted = tx.execute(
                    "insert or ignore into messages (id, session_id, role, content, created_at, metadata)
                     values (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![
                        message.id, message.session_id, message.role, message.content,
                        message.created_at, serde_json::to_string(&message.metadata)?,
                    ],
                )?;
                if inserted > 0 { report.messages_inserted += 1; }
                else { report.messages_skipped += 1; }
            }
            report.applied.push("chats".into());
        }

        if domain_names("memory/") {
            if let Some(entry) = by_name("memory/summaries.json") {
                let summaries: Vec<StoredSummary> = serde_json::from_slice(&entry.data)?;
                for summary in &summaries {
                    report.summaries_inserted += tx.execute(
                        "insert or ignore into summaries (id, day, content, source_session_ids, token_estimate, created_at, character_id, universe_id)
                         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        rusqlite::params![
                            summary.id, summary.day, summary.content,
                            serde_json::to_string(&summary.source_session_ids)?,
                            summary.token_estimate, summary.created_at,
                            summary.character_id, summary.universe_id,
                        ],
                    )? as u64;
                }
            }
            if let Some(entry) = by_name("memory/journal_entries.json") {
                let journals: Vec<StoredJournalEntry> = serde_json::from_slice(&entry.data)?;
                for journal in &journals {
                    report.journal_entries_inserted += tx.execute(
                        "insert or ignore into journal_entries (id, kind, content, embedding, created_at, updated_at, character_id, universe_id)
                         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        rusqlite::params![
                            journal.id, journal.kind, journal.content,
                            journal.embedding.as_ref().map(serde_json::to_string).transpose()?,
                            journal.created_at, journal.updated_at,
                            journal.character_id, journal.universe_id,
                        ],
                    )? as u64;
                }
            }
            if let Some(entry) = by_name("memory/memory_embeddings.json") {
                let embeddings: Vec<ArchiveMemoryEmbeddingRow> = serde_json::from_slice(&entry.data)?;
                if sqlite_table_exists(&tx, "memory_embeddings")? {
                    for embedding in &embeddings {
                        tx.execute(
                            "insert or ignore into memory_embeddings (id, kind, content, vector, created_at)
                             values (?1, ?2, ?3, ?4, ?5)",
                            rusqlite::params![
                                embedding.id, embedding.kind, embedding.content,
                                serde_json::to_string(&embedding.vector)?, embedding.created_at,
                            ],
                        )?;
                    }
                }
            }
            if let Some(entry) = by_name("memory/echo_chips.json") {
                let chips: Vec<StoredEchoChip> = serde_json::from_slice(&entry.data)?;
                if sqlite_table_exists(&tx, "echo_chips")? {
                    for chip in &chips {
                        tx.execute(
                            "insert or ignore into echo_chips (id, character_id, chip_json, created_at, universe_id)
                             values (?1, ?2, ?3, ?4, ?5)",
                            rusqlite::params![chip.id, chip.character_id, chip.chip_json, chip.created_at, chip.universe_id],
                        )?;
                    }
                }
            }
            report.applied.push("memory".into());
        }

        if domain_names("settings/") {
            let mut to_restore: Vec<(String, String, i64)> = Vec::new();
            if let Some(entry) = by_name("settings/settings.json") {
                let rows: Vec<ArchiveSettingRow> = serde_json::from_slice(&entry.data)?;
                for row in rows {
                    if !is_vault_secret_setting_key(&row.key) {
                        let cleaned = sanitize_archive_setting_value(&row.key, &row.value)?;
                        to_restore.push((row.key, cleaned, row.updated_at));
                    }
                }
            }
            for entry in &entries {
                if entry.name == "settings/settings.json"
                    || !entry.name.starts_with("settings/")
                    || !entry.name.ends_with(".json")
                {
                    continue;
                }
                let Some(key) = entry.name.strip_suffix(".json") else { continue };
                if !is_vault_secret_setting_key(key) {
                    let value: serde_json::Value = serde_json::from_slice(&entry.data)?;
                    to_restore.push((key.into(), sanitize_archive_setting_value(key, &value)?, 0));
                }
            }
            if sqlite_table_exists(&tx, "settings")? {
                for (key, value, updated_at) in &to_restore {
                    let inserted = tx.execute(
                        "insert or ignore into settings (key, value, updated_at) values (?1, ?2, ?3)",
                        rusqlite::params![key, value, updated_at],
                    )?;
                    if inserted != 0 {
                        validate_setting(key, value)?;
                    }
                }
            }
            report.applied.push("settings".into());
        }

        if domain_names("providers/") {
            report.not_applied.push("providers".into());
        }
        if domain_names("characters/") {
            if let Some(entry) = by_name("characters/sqlite_cards.json") {
                let cards: Vec<StoredCard> = serde_json::from_slice(&entry.data)?;
                if sqlite_table_exists(&tx, "cards")? {
                    for card in &cards {
                        tx.execute(
                            "insert or ignore into cards (id, name, document, created_at, updated_at)
                             values (?1, ?2, ?3, ?4, ?5)",
                            rusqlite::params![card.id, card.name, card.document, card.created_at, card.updated_at],
                        )?;
                    }
                }
                report.applied.push("characters".into());
            }
            if entries.iter().any(|entry| entry.name.starts_with("characters/cards/"))
                || by_name("characters/sqlite_cards.json").is_none()
            {
                report.not_applied.push("characters".into());
            }
        }

        tx.commit()?;
        Ok(report)
    })
}

/// What one scrub pass did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScrubReport {
    /// Inline images found (and extracted).
    pub images_found: u64,
    /// Total decoded bytes written to the backgrounds store.
    pub bytes_extracted: u64,
    /// Sessions that contained at least one extracted image.
    pub sessions_scanned: u64,
    /// Path of the pre-scrub backup archive, when one was requested and written.
    pub backup_path: Option<String>,
}

/// FNV-1a 64-bit hash, used for content-addressed scrub asset names.
fn fnv1a(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in data {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

fn base64_image_spans(content: &str) -> Vec<(usize, usize, String)> {
    // Returns (start, end, extension) for each contiguous
    // `data:image/<ext>;base64,<payload>` span. Malformed candidates are
    // skipped without consuming text that may contain a later valid image.
    let needle = "data:image/";
    let mut spans = Vec::new();
    let mut candidates = content.match_indices(needle).peekable();
    while let Some((start, _)) = candidates.next() {
        let after_prefix = start + needle.len();
        let limit = candidates.peek().map_or(content.len(), |(index, _)| *index);
        // Keep legacy slash-containing extensions for filename sanitization,
        // but never cross whitespace, a second URL's colon, or parameters.
        let token_len = content[after_prefix..limit]
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-/".contains(b))
            .count();
        let semi = after_prefix + token_len;
        if token_len == 0 || !content[semi..limit].starts_with(";base64,") {
            continue;
        }
        let payload_start = semi + ";base64,".len();
        let mut payload_end = payload_start;
        while payload_end < limit {
            let b = content.as_bytes()[payload_end];
            if b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=' {
                payload_end += 1;
            } else {
                break;
            }
        }
        if payload_end - payload_start > 64 {
            spans.push((
                start,
                payload_end,
                content[after_prefix..semi].to_ascii_lowercase(),
            ));
        }
    }
    spans
}

/// Scan `messages` for inline base64 images, extract them into
/// `<backgrounds_dir>/scrubbed/<hash>.<ext>`, and re-point those message
/// contents at the extracted asset. When `create_backup` is true a full
/// pre-scrub archive is written under `<backgrounds_dir>/scrub-backups/`
/// first.
pub fn scrub_session_media(
    db: &anima_store::Database,
    backgrounds_dir: &Path,
    card_dirs: &[PathBuf],
    create_backup: bool,
) -> Result<ScrubReport> {
    if create_backup {
        let archive = collect_archive(
            db,
            card_dirs,
            VaultSelection {
                characters: false,
                chats: true,
                memory: true,
                providers: false,
            },
        )?;
        let backup_dir = backgrounds_dir.join("scrub-backups");
        std::fs::create_dir_all(&backup_dir)
            .with_context(|| format!("failed to create {}", backup_dir.display()))?;
        let path = backup_dir.join(format!(
            "pre-scrub-{}-{}.zip",
            now_millis(),
            SCRUB_RUN_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        stage_file(&backup_dir, &archive)?
            .persist_noclobber(&path)
            .with_context(|| format!("failed to write {}", path.display()))?;
        #[cfg(unix)]
        std::fs::File::open(&backup_dir)?.sync_all()?;
        return scrub_session_media_from_backup(db, backgrounds_dir, &path, &archive);
    }

    scrub_session_media_after_backup(db, backgrounds_dir, None)
}

/// Scrub session media after the caller persisted an optional recovery archive.
///
/// This does not create a backup: the caller can enforce its own document bound
/// and atomically persist a secret-free archive before any content is rewritten.
/// The supplied backup path is recorded with the same scrub run as the counts.
pub fn scrub_session_media_after_backup(
    db: &anima_store::Database,
    backgrounds_dir: &Path,
    backup_path: Option<&Path>,
) -> Result<ScrubReport> {
    if let Some(path) = backup_path {
        return scrub_session_media_from_backup(db, backgrounds_dir, path, &std::fs::read(path)?);
    }
    let messages = MessageRepo::new(db.clone()).list_all()?;
    scrub_messages(db, backgrounds_dir, None, &messages)
}

/// Scrub exactly the messages contained in the caller's completed recovery
/// archive. A later change to any candidate prevents every rewrite.
pub fn scrub_session_media_from_backup(
    db: &anima_store::Database,
    backgrounds_dir: &Path,
    backup_path: &Path,
    archive: &[u8],
) -> Result<ScrubReport> {
    let messages: Vec<anima_store::StoredMessage> = {
        let entries = zip_read(archive)?;
        let entry = entries
            .iter()
            .find(|entry| entry.name == "chats/messages.json")
            .context("scrub backup contains no chat messages")?;
        serde_json::from_slice(&entry.data)?
    };
    scrub_messages(db, backgrounds_dir, Some(backup_path), &messages)
        .with_context(|| format!("scrub failed; backup retained at {}", backup_path.display()))
}

// Close each file after syncing so a long history doesn't keep one descriptor
// per image. TempPath removes unpublished files on any early return.
fn stage_file(dir: &Path, bytes: &[u8]) -> Result<tempfile::TempPath> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file.into_temp_path())
}

fn stage_scrub_asset(
    staged: &mut BTreeMap<PathBuf, tempfile::TempPath>,
    dir: &Path,
    name: &str,
    decoded: &[u8],
) -> Result<()> {
    let target = dir.join(name);
    let existing: &Path = staged
        .get(&target)
        .map_or(target.as_path(), |path| path.as_ref());
    match std::fs::symlink_metadata(existing) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            staged.insert(target, stage_file(dir, decoded)?);
            return Ok(());
        }
        Err(error) => return Err(error.into()),
        Ok(meta) if !meta.is_file() || meta.len() != decoded.len() as u64 => {
            bail!("scrubbed asset {name} conflicts with an existing file");
        }
        Ok(_) => {}
    }
    // A matching content hash alone cannot establish that reuse is safe.
    let mut file = std::fs::File::open(existing)?;
    let mut buf = [0; 8192];
    for chunk in decoded.chunks(buf.len()) {
        file.read_exact(&mut buf[..chunk.len()])?;
        if chunk != &buf[..chunk.len()] {
            bail!("scrubbed asset {name} differs from the payload");
        }
    }
    Ok(())
}

fn scrub_messages(
    db: &anima_store::Database,
    backgrounds_dir: &Path,
    backup_path: Option<&Path>,
    messages: &[anima_store::StoredMessage],
) -> Result<ScrubReport> {
    let backup_path = backup_path.map(|path| path.to_string_lossy().into_owned());
    let scrub_dir = backgrounds_dir.join("scrubbed");
    std::fs::create_dir_all(&scrub_dir)
        .with_context(|| format!("failed to create {}", scrub_dir.display()))?;

    let mut images_found = 0u64;
    let mut bytes_extracted = 0u64;
    let mut sessions = BTreeSet::new();
    let mut rewrites = Vec::new();
    let mut staged = BTreeMap::new();

    for msg in messages {
        let spans = base64_image_spans(&msg.content);
        if spans.is_empty() {
            continue;
        }
        let mut new_content = String::new();
        let mut copied = 0;
        for (start, end, ext) in spans {
            let Some(payload_range) = payload_range_of(&msg.content, start, end) else {
                continue;
            };
            let payload = &msg.content[payload_range.0..payload_range.1];
            let decoded = match base64::engine::general_purpose::STANDARD.decode(payload.trim()) {
                Ok(d) => d,
                Err(_) => continue,
            };
            let hash = fnv1a(&decoded);
            let safe_ext: String = ext
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(8)
                .collect();
            let ext = if safe_ext.is_empty() {
                "bin".to_string()
            } else {
                safe_ext
            };
            let file_name = format!("{hash:016x}.{ext}");
            stage_scrub_asset(&mut staged, &scrub_dir, &file_name, &decoded)?;
            new_content.push_str(&msg.content[copied..start]);
            new_content.push_str("![image](airi-asset://");
            new_content.push_str(&file_name);
            new_content.push(')');
            copied = end;
            images_found += 1;
            bytes_extracted += decoded.len() as u64;
            sessions.insert(msg.session_id.as_str());
        }
        if copied != 0 {
            new_content.push_str(&msg.content[copied..]);
            rewrites.push((msg, new_content));
        }
    }

    let report = ScrubReport {
        images_found,
        bytes_extracted,
        sessions_scanned: sessions.len() as u64,
        backup_path,
    };
    db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        for (msg, new_content) in &rewrites {
            let changed = tx.execute(
                "update messages set content = ?1
                 where id = ?2 and session_id = ?3 and content = ?4",
                rusqlite::params![new_content, msg.id, msg.session_id, msg.content],
            )?;
            if changed != 1 {
                bail!("message changed during media scrub");
            }
        }
        ScrubRunRepo::insert_on(
            &tx,
            &StoredScrubRun {
                id: format!(
                    "scrub-{}-{}",
                    now_millis(),
                    SCRUB_RUN_SEQ.fetch_add(1, Ordering::Relaxed)
                ),
                started_at: now_millis(),
                sessions_scanned: report.sessions_scanned,
                images_extracted: report.images_found,
                bytes_extracted: report.bytes_extracted,
                backup_path: report.backup_path.clone(),
            },
        )?;
        // Publish only after every SQL statement succeeds. Never overwrite an
        // existing asset, or delete a published file on a late commit error:
        // another message may already reference the same content.
        if !staged.is_empty() {
            for (target, temp) in staged {
                temp.persist_noclobber(target)?;
            }
            #[cfg(unix)]
            std::fs::File::open(&scrub_dir)?.sync_all()?;
        }
        tx.commit()?;
        Ok(())
    })?;
    Ok(report)
}

fn payload_range_of(content: &str, span_start: usize, span_end: usize) -> Option<(usize, usize)> {
    let base64_marker = ";base64,";
    let marker = content[span_start..span_end].find(base64_marker)?;
    Some((span_start + marker + base64_marker.len(), span_end))
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use anima_store::{MessageRepo, SessionRepo};

    fn image_payload_bytes() -> Vec<u8> {
        // A deterministic pseudo-image body, long enough to pass the 64-byte floor.
        (0..200u32).map(|i| ((i * 37 + 11) % 251) as u8).collect()
    }

    fn image_data_url() -> String {
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(image_payload_bytes())
        )
    }

    fn fresh_db(dir: &tempfile::TempDir) -> anima_store::Database {
        anima_store::Database::open(&dir.path().join("test.sqlite")).expect("open test db")
    }

    fn scrub_runs_recent(db: &anima_store::Database, limit: usize) -> Result<Vec<StoredScrubRun>> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        db.with_connection(|conn| {
            let mut stmt = conn.prepare(
                "select id, started_at, sessions_scanned, images_extracted, bytes_extracted, backup_path
                 from scrub_runs order by started_at desc, rowid desc limit ?1",
            )?;
            let rows = stmt
                .query_map(rusqlite::params![limit], |row| {
                    Ok(StoredScrubRun {
                        id: row.get(0)?,
                        started_at: row.get(1)?,
                        sessions_scanned: row.get::<_, i64>(2)? as u64,
                        images_extracted: row.get::<_, i64>(3)? as u64,
                        bytes_extracted: row.get::<_, i64>(4)? as u64,
                        backup_path: row.get(5)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok::<Vec<StoredScrubRun>, anyhow::Error>(rows)
        })
    }

    fn seed_chat(db: &anima_store::Database, with_image: bool) -> anima_store::StoredSession {
        let session = SessionRepo::new(db.clone())
            .create("s1", "vault test")
            .expect("create session");
        let content = if with_image {
            format!("here is an image: {} ...and some text", image_data_url())
        } else {
            "plain message".to_string()
        };
        MessageRepo::new(db.clone())
            .insert(&anima_store::StoredMessage {
                id: "m1".into(),
                session_id: session.id.clone(),
                role: "user".into(),
                content,
                created_at: 1000,
                metadata: serde_json::json!({}),
            })
            .expect("insert message");
        session
    }

    fn write_card_json(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(format!("{name}.json"));
        std::fs::write(
            &path,
            serde_json::json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": { "name": name },
            })
            .to_string(),
        )
        .expect("write card");
        path
    }

    #[test]
    fn crc32_matches_png_spec_vector() {
        // CRC-32 of ASCII "123456789" is 0xCBF43926 (same vector the PNG writer uses).
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn zip_roundtrip_preserves_entries() {
        let entries = [
            ("a.txt", b"hello".as_slice()),
            ("dir/b.json", br#"{"k":"v"}"#.as_slice()),
            ("empty", b"".as_slice()),
        ];
        let archive = zip_stored(&entries).expect("write zip");
        let read_back = zip_read(&archive).expect("read zip");
        assert_eq!(read_back.len(), 3);
        assert_eq!(read_back[0].name, "a.txt");
        assert_eq!(read_back[0].data, b"hello");
        assert_eq!(read_back[1].name, "dir/b.json");
        assert_eq!(read_back[2].data, b"");
    }

    #[test]
    fn stats_reports_domains() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = fresh_db(&dir);
        seed_chat(&db, false);
        write_card_json(dir.path(), "TestMascot");

        let stats = stats(&db, &[dir.path().to_path_buf()]).expect("stats");
        let by_id = |id: &str| stats.domains.iter().find(|d| d.id == id).unwrap().clone();
        assert_eq!(by_id("chats").count, 1); // sessions count
        assert!(by_id("memory").count == 0);
        assert_eq!(by_id("characters").count, 1);
        assert_eq!(by_id("providers").count, 0);
        assert!(stats.domains.iter().all(|d| d.id != "backgrounds"));
    }

    #[test]
    fn collect_and_inspect_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = fresh_db(&dir);
        seed_chat(&db, false);
        write_card_json(dir.path(), "Mascot");

        let archive = collect_archive(&db, &[dir.path().to_path_buf()], VaultSelection::all())
            .expect("collect");
        let report = inspect_archive(&archive).expect("inspect");
        assert_eq!(report.format, "airi-vault");
        assert_eq!(report.version, 1);
        assert_eq!(report.session_count, 1);
        assert_eq!(report.message_count, 1);
        assert_eq!(report.companion_names, vec!["Mascot".to_string()]);
    }

    #[test]
    fn archive_restores_one_snapshot_when_a_first_send_commits_mid_export() {
        let source = tempfile::tempdir().unwrap();
        let db = fresh_db(&source);
        seed_chat(&db, false);
        let writer = fresh_db(&source);
        let archive = collect_archive_with_messages(&db, &[], VaultSelection::all(), |conn| {
            // A separate WAL connection can commit after the sessions scan
            // without waiting for this reader. No timing or scheduler race.
            writer.with_connection(|other| {
                let tx = other.unchecked_transaction()?;
                tx.execute_batch(
                    "insert into sessions (id, title, created_at, updated_at, metadata)
                       values ('late', 'first send', 2, 2, '{}');
                     insert into messages (id, session_id, role, content, created_at, metadata)
                       values ('late-msg', 'late', 'user', 'new message', 2, '{}');
                     insert into settings (key, value, updated_at)
                       values ('settings/theme', '{}', 2);",
                )?;
                tx.commit()?;
                Ok(())
            })?;
            MessageRepo::list_all_on(conn)
        })
        .unwrap();
        assert_eq!(
            MessageRepo::new(writer)
                .get("late-msg")
                .unwrap()
                .unwrap()
                .content,
            "new message"
        );
        let destination = tempfile::tempdir().unwrap();
        let restored = fresh_db(&destination);
        let report = commit_archive(&restored, &archive).unwrap();
        assert_eq!((report.sessions_inserted, report.messages_inserted), (1, 1));
        assert_eq!(
            MessageRepo::new(restored.clone())
                .get("m1")
                .unwrap()
                .unwrap()
                .content,
            "plain message"
        );
        assert!(anima_store::SettingsRepo::new(restored)
            .get::<serde_json::Value>("settings/theme")
            .unwrap()
            .is_none());
    }

    #[test]
    fn commit_inserts_then_skips_existing() {
        let dir_a = tempfile::tempdir().expect("tempdir a");
        let dir_b = tempfile::tempdir().expect("tempdir b");
        let db_a = fresh_db(&dir_a);
        seed_chat(&db_a, false);
        let archive = collect_archive(
            &db_a,
            &[],
            VaultSelection {
                characters: false,
                providers: false,
                ..VaultSelection::all()
            },
        )
        .expect("collect");

        let db_b = fresh_db(&dir_b);
        let first = commit_archive(&db_b, &archive).expect("first commit");
        assert_eq!(first.sessions_inserted, 1);
        assert_eq!(first.messages_inserted, 1);
        assert!(first.applied.contains(&"chats".to_string()));
        assert!(first.applied.contains(&"memory".to_string()));

        let second = commit_archive(&db_b, &archive).expect("second commit");
        assert_eq!(second.sessions_inserted, 0);
        assert_eq!(second.sessions_skipped, 1);
        assert_eq!(second.messages_inserted, 0);
        assert_eq!(second.messages_skipped, 1);
    }

    #[test]
    fn selection_parses_only_known_domains() {
        let selection = VaultSelection::parse(&["chats", "backgrounds", "bogus"]);
        assert!(selection.chats);
        assert!(!selection.characters);
        assert!(!selection.memory);
        assert!(!selection.providers);
        assert!(VaultSelection::all().characters);
        assert!(VaultSelection::all().providers);
    }

    #[test]
    fn scrub_extracts_inline_image_and_records_run() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = fresh_db(&dir);
        seed_chat(&db, true);

        let bg = dir.path().join("backgrounds");
        let report = scrub_session_media(&db, &bg, &[], true).expect("scrub");
        assert_eq!(report.images_found, 1);
        assert!(report.bytes_extracted > 100);
        assert_eq!(report.sessions_scanned, 1);
        assert!(report.backup_path.is_some());

        // The message now carries a pointer, not the payload.
        let messages = MessageRepo::new(db.clone())
            .list_all()
            .expect("list messages");
        assert!(messages[0].content.contains("airi-asset://"));
        assert!(!messages[0].content.contains("base64"));

        // The backup archive is a valid vault archive.
        let backup_bytes =
            std::fs::read(report.backup_path.as_ref().unwrap()).expect("read backup");
        let inspection = inspect_archive(&backup_bytes).expect("backup inspects");
        assert_eq!(inspection.session_count, 1);

        // The scrub run was recorded.
        let runs = scrub_runs_recent(&db, 10).expect("runs");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].images_extracted, 1);

        // A second pass finds nothing (and records a second, distinct run).
        let report2 = scrub_session_media(&db, &bg, &[], false).expect("second scrub");
        assert_eq!(report2.images_found, 0);
        assert_eq!(report2.backup_path, None);

        // Both immediate runs produced two distinct scrub_runs rows: a
        // same-millisecond id collision would have failed the second insert.
        let runs = scrub_runs_recent(&db, 10).expect("runs after second pass");
        assert_eq!(runs.len(), 2);
    }

    #[test]
    fn scrub_extracts_two_images_in_order_preserving_surrounding_text() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = fresh_db(&dir);
        let session = SessionRepo::new(db.clone())
            .create("s-multi", "multi image")
            .expect("create session");
        let first: Vec<u8> = (0..200u32).map(|i| ((i * 37 + 11) % 251) as u8).collect();
        let second: Vec<u8> = (0..210u32).map(|i| ((i * 91 + 7) % 253) as u8).collect();
        let enc = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
        let content = format!(
            "alpha-before data:image/png;base64,{} middle-distinctive-text data:image/jpeg;base64,{} omega-after",
            enc(&first),
            enc(&second)
        );
        MessageRepo::new(db.clone())
            .insert(&anima_store::StoredMessage {
                id: "m-multi".into(),
                session_id: session.id.clone(),
                role: "user".into(),
                content,
                created_at: 1000,
                metadata: serde_json::json!({}),
            })
            .expect("insert message");
        let bg = dir.path().join("backgrounds");
        let report = scrub_session_media(&db, &bg, &[], false).expect("scrub");
        assert_eq!(report.images_found, 2);
        assert_eq!(report.bytes_extracted, (first.len() + second.len()) as u64);
        let messages = MessageRepo::new(db.clone()).list_all().expect("list");
        let text = &messages[0].content;
        let files: Vec<&str> = text
            .split("airi-asset://")
            .skip(1)
            .map(|part| part.split(')').next().expect("pointer file"))
            .collect();
        assert_eq!(files.len(), 2, "{text}");
        assert_ne!(files[0], files[1]);
        assert_eq!(
            text,
            &format!(
                "alpha-before ![image](airi-asset://{}) middle-distinctive-text ![image](airi-asset://{}) omega-after",
                files[0], files[1]
            )
        );
        let scrub_dir = bg.join("scrubbed");
        assert_eq!(
            std::fs::read(scrub_dir.join(files[0])).expect("first file"),
            first
        );
        assert_eq!(
            std::fs::read(scrub_dir.join(files[1])).expect("second file"),
            second
        );
    }

    #[test]
    fn scrub_keeps_malformed_prefixes_and_prose_before_valid_images() {
        let dir = tempfile::tempdir().unwrap();
        let db = fresh_db(&dir);
        seed_chat(&db, false);
        let prefix = "Use data:image/png for examples. Keep this paragraph.\nActual: ";
        let middle = " and data:image/gif;utf8,not base64. 次: data:image/png";
        let tail = " malformed data:image/png;base64,";
        let url = image_data_url();
        let content = format!("{prefix}{url}{middle}{url}{tail}{url} end.");
        db.with_connection(|conn| {
            conn.execute(
                "update messages set content = ?1 where id = 'm1'",
                [&content],
            )?;
            Ok(())
        })
        .unwrap();
        let report = scrub_session_media(&db, dir.path(), &[], false).unwrap();
        let pointer = format!(
            "![image](airi-asset://{:016x}.png)",
            fnv1a(&image_payload_bytes())
        );
        assert_eq!(report.images_found, 3);
        assert_eq!(
            MessageRepo::new(db).get("m1").unwrap().unwrap().content,
            format!("{prefix}{pointer}{middle}{pointer}{tail}{pointer} end.")
        );
    }

    #[test]
    fn failed_scrub_ledger_preserves_history_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let db = fresh_db(&dir);
        seed_chat(&db, true);
        let original = MessageRepo::new(db.clone()).get("m1").unwrap().unwrap();
        db.with_connection(|conn| {
            conn.execute_batch(
                "create trigger reject_run before insert on scrub_runs
                 begin select raise(abort, 'cannot record scrub'); end;",
            )?;
            Ok(())
        })
        .unwrap();
        let error = scrub_session_media(&db, dir.path(), &[], false).unwrap_err();
        assert!(format!("{error:#}").contains("cannot record scrub"));
        assert_eq!(
            std::fs::read_dir(dir.path().join("scrubbed"))
                .unwrap()
                .count(),
            0
        );
        drop(db);
        let reopened = fresh_db(&dir);
        assert!(scrub_runs_recent(&reopened, 1).unwrap().is_empty());
        let loaded = MessageRepo::new(reopened).get("m1").unwrap().unwrap();
        assert_eq!(loaded, original);
    }

    #[test]
    fn ignored_scrub_ledger_insert_cannot_commit_unrecorded_rewrites() {
        let dir = tempfile::tempdir().unwrap();
        let db = fresh_db(&dir);
        seed_chat(&db, true);
        let messages = MessageRepo::new(db.clone());
        let original = messages.get("m1").unwrap().unwrap();
        db.with_connection(|conn| {
            conn.execute_batch(
                "create trigger skip_run before insert on scrub_runs
                 begin select raise(ignore); end;",
            )?;
            Ok(())
        })
        .unwrap();
        assert!(scrub_session_media(&db, dir.path(), &[], false).is_err());
        assert_eq!(messages.get("m1").unwrap().unwrap(), original);
        assert!(scrub_runs_recent(&db, 1).unwrap().is_empty());
    }

    #[test]
    fn stale_scrub_backup_rolls_back_every_rewrite_and_preserves_late_edit() {
        let dir = tempfile::tempdir().unwrap();
        let db = fresh_db(&dir);
        seed_chat(&db, true);
        let messages = MessageRepo::new(db.clone());
        let mut second = messages.get("m1").unwrap().unwrap();
        second.id = "m2".into();
        messages.insert(&second).unwrap();
        let bytes = collect_archive(&db, &[], VaultSelection::parse(&["chats"])).unwrap();
        let backup = dir.path().join("before.zip");
        std::fs::write(&backup, &bytes).unwrap();
        db.with_connection(|conn| {
            conn.execute(
                "update messages set content = 'late edit' where id = 'm2'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(scrub_session_media_from_backup(&db, dir.path(), &backup, &bytes).is_err());
        assert_eq!(messages.get("m1").unwrap().unwrap().content, second.content);
        assert_eq!(messages.get("m2").unwrap().unwrap().content, "late edit");
        assert!(scrub_runs_recent(&db, 1).unwrap().is_empty());
        assert_eq!(std::fs::read(backup).unwrap(), bytes);
    }

    #[test]
    fn later_asset_conflict_never_overwrites_files_or_rewrites_earlier_messages() {
        let dir = tempfile::tempdir().unwrap();
        let db = fresh_db(&dir);
        seed_chat(&db, true);
        let messages = MessageRepo::new(db.clone());
        let mut second = messages.get("m1").unwrap().unwrap();
        let first = second.content.clone();
        second.id = "m2".into();
        second.content = image_data_url().replace("image/png", "image/gif");
        messages.insert(&second).unwrap();
        let assets = dir.path().join("scrubbed");
        std::fs::create_dir(&assets).unwrap();
        let existing = assets.join(format!("{:016x}.gif", fnv1a(&image_payload_bytes())));
        std::fs::write(&existing, b"existing asset").unwrap();
        assert!(scrub_session_media(&db, dir.path(), &[], false).is_err());
        assert_eq!(std::fs::read(existing).unwrap(), b"existing asset");
        assert_eq!(std::fs::read_dir(assets).unwrap().count(), 1);
        assert_eq!(messages.get("m1").unwrap().unwrap().content, first);
        assert_eq!(messages.get("m2").unwrap().unwrap().content, second.content);
        assert!(scrub_runs_recent(&db, 1).unwrap().is_empty());
    }

    #[test]
    fn settings_validation_sees_only_new_sanitized_values_and_rolls_back_chats() {
        let dir = tempfile::tempdir().unwrap();
        let db = fresh_db(&dir);
        let repo = anima_store::SettingsRepo::new(db.clone());
        repo.set("settings/theme", &serde_json::json!({"mode": "dark"}))
            .unwrap();
        let archive = zip_stored(&[
            ("manifest.json", br#"{"format":"airi-vault","version":1}"#),
            (
                "chats/sessions.json",
                br#"[{"id":"new","title":"import","created_at":1,"updated_at":1,"metadata":{}}]"#,
            ),
            (
                "settings/settings.json",
                br#"[
                {"key":"settings/theme","value":{"mode":"light"}},
                {"key":"settings/general","value":{"language":false,"apiKey":"excluded"}}
            ]"#,
            ),
        ])
        .unwrap();
        let err = commit_archive_with_settings(&db, &archive, |key, value| {
            assert_eq!(key, "settings/general");
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(value)?,
                serde_json::json!({"language":false})
            );
            bail!("invalid language")
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "invalid language");
        assert!(SessionRepo::new(db).get("new").unwrap().is_none());
        assert!(repo
            .get::<serde_json::Value>("settings/general")
            .unwrap()
            .is_none());
        assert_eq!(
            repo.get::<serde_json::Value>("settings/theme").unwrap(),
            Some(serde_json::json!({"mode":"dark"}))
        );
    }

    #[test]
    fn inspect_rejects_non_vault_zip() {
        let archive = zip_stored(&[("random.txt", b"nope".as_slice())]).expect("zip");
        assert!(inspect_archive(&archive).is_err());
    }

    /// A central-directory entry whose name length runs past the end of the
    /// buffer must error, not panic. Only the `name_end` check can reject it:
    /// the fixed 46-byte record is intact, and the archive is long enough that
    /// the entry's declared end still fits inside `bytes`.
    #[test]
    fn zip_read_rejects_oversized_entry_name_len() {
        let archive = zip_stored(&[("a.txt", b"hello".as_slice())]).expect("zip");
        let cd_offset = archive.len() - 46 - 5 - 22;
        let mut tampered = archive[..cd_offset].to_vec();
        tampered.extend_from_slice(b"PK\x01\x02");
        tampered.extend_from_slice(&20u16.to_le_bytes()); // version made by
        tampered.extend_from_slice(&20u16.to_le_bytes()); // version needed
        tampered.extend_from_slice(&0u16.to_le_bytes()); // flags
        tampered.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        tampered.extend_from_slice(&0u16.to_le_bytes()); // dos time
        tampered.extend_from_slice(&0u16.to_le_bytes()); // dos date
        tampered.extend_from_slice(&0u32.to_le_bytes()); // crc
        tampered.extend_from_slice(&0u32.to_le_bytes()); // compressed size
        tampered.extend_from_slice(&0u32.to_le_bytes()); // uncompressed size
        tampered.extend_from_slice(&0x1000u16.to_le_bytes()); // name len: past EOF
        tampered.extend_from_slice(&0u16.to_le_bytes()); // extra len
        tampered.extend_from_slice(&0u16.to_le_bytes()); // comment len
        tampered.extend_from_slice(&0u16.to_le_bytes()); // disk number
        tampered.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        tampered.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        tampered.extend_from_slice(&0u32.to_le_bytes()); // local header offset

        let cd_size = (tampered.len() - cd_offset + 46) as u32;
        tampered.extend_from_slice(b"PK\x05\x06");
        tampered.extend_from_slice(&0u16.to_le_bytes());
        tampered.extend_from_slice(&0u16.to_le_bytes());
        tampered.extend_from_slice(&1u16.to_le_bytes());
        tampered.extend_from_slice(&1u16.to_le_bytes());
        tampered.extend_from_slice(&cd_size.to_le_bytes());
        tampered.extend_from_slice(&(cd_offset as u32).to_le_bytes());
        tampered.extend_from_slice(&0u16.to_le_bytes());

        assert!(zip_read(&tampered).is_err());
    }

    /// A central directory whose fixed 46-byte entry record is cut in half must
    /// be a typed error, not a slice-out-of-range panic.
    #[test]
    fn zip_read_rejects_truncated_central_directory() {
        let archive = zip_stored(&[("a.txt", b"hello".as_slice())]).expect("zip");
        // `find_eocd` only scans backwards, so keep the forged EOCD last: declare
        // a central directory that starts inside the original one and ends past
        // EOF, with a count that needs more bytes than remain.
        let cd_offset = archive.len() - 22 - 10;
        let mut truncated = archive[..archive.len() - 22].to_vec();
        truncated.extend_from_slice(b"PK\x05\x06");
        truncated.extend_from_slice(&0u16.to_le_bytes()); // disk number
        truncated.extend_from_slice(&0u16.to_le_bytes()); // central dir start disk
        truncated.extend_from_slice(&1u16.to_le_bytes()); // entries on this disk
        truncated.extend_from_slice(&1u16.to_le_bytes()); // total entries
        truncated.extend_from_slice(&10u32.to_le_bytes()); // central dir size
        truncated.extend_from_slice(&(cd_offset as u32).to_le_bytes()); // central dir offset
        truncated.extend_from_slice(&0u16.to_le_bytes()); // comment len

        assert!(zip_read(&truncated).is_err());
    }

    /// An entry whose local-header offset points past the end of the buffer must
    /// error, not panic.
    #[test]
    fn zip_read_rejects_out_of_range_local_header_offset() {
        let archive = zip_stored(&[("a.txt", b"hello".as_slice())]).expect("zip");
        assert!(zip_read(&archive).is_ok());
        let eocd_pos = find_eocd(&archive).expect("end-of-central-directory");
        let cd_offset =
            u32::from_le_bytes(archive[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;
        assert_eq!(&archive[cd_offset..cd_offset + 4], b"PK\x01\x02");
        // The verified central-directory entry's local-header offset lives at +42.
        let local_offset =
            u32::from_le_bytes(archive[cd_offset + 42..cd_offset + 46].try_into().unwrap())
                as usize;
        assert_eq!(&archive[local_offset..local_offset + 4], b"PK\x03\x04");
        let mut tampered = archive;
        tampered[cd_offset + 42..cd_offset + 46].copy_from_slice(&u32::MAX.to_le_bytes());

        let error = zip_read(&tampered)
            .err()
            .expect("out-of-range local header must be rejected")
            .to_string();
        assert!(
            error == "truncated local file header for entry \"a.txt\" at offset 4294967295"
                || error == "local-file-header offset overflow",
            "unexpected rejection: {error}"
        );
    }

    /// A central directory whose declared size runs past the end of the buffer
    /// must error, not panic. The trailing padding keeps the forged EOCD last so
    /// `find_eocd` cannot fall back to an earlier record.
    #[test]
    fn zip_read_rejects_oversized_central_directory_size() {
        let archive = zip_stored(&[("a.txt", b"hello".as_slice())]).expect("zip");
        let cd_offset = archive.len() - 46 - 5 - 22;
        let mut tampered = archive[..cd_offset].to_vec();
        tampered.extend_from_slice(&[0u8; 64]);
        tampered.extend_from_slice(b"PK\x05\x06");
        tampered.extend_from_slice(&0u16.to_le_bytes());
        tampered.extend_from_slice(&0u16.to_le_bytes());
        tampered.extend_from_slice(&1u16.to_le_bytes());
        tampered.extend_from_slice(&1u16.to_le_bytes());
        tampered.extend_from_slice(&4096u32.to_le_bytes()); // central dir size
        tampered.extend_from_slice(&(cd_offset as u32).to_le_bytes()); // central dir offset
        tampered.extend_from_slice(&0u16.to_le_bytes());

        assert!(zip_read(&tampered).is_err());
    }

    /// An archive whose declared `cd_offset + cd_size` wraps `usize` must error
    /// via `checked_add`, not slip past the range check.
    #[test]
    fn zip_read_rejects_wrapping_central_directory_offset() {
        let archive = zip_stored(&[("a.txt", b"hello".as_slice())]).expect("zip");
        let cd_offset = archive.len() - 46 - 5 - 22;
        let mut tampered = archive[..cd_offset].to_vec();
        tampered.extend_from_slice(&[0u8; 64]);
        tampered.extend_from_slice(b"PK\x05\x06");
        tampered.extend_from_slice(&0u16.to_le_bytes());
        tampered.extend_from_slice(&0u16.to_le_bytes());
        tampered.extend_from_slice(&1u16.to_le_bytes());
        tampered.extend_from_slice(&1u16.to_le_bytes());
        tampered.extend_from_slice(&u32::MAX.to_le_bytes()); // cd size
        tampered.extend_from_slice(&(cd_offset as u32).to_le_bytes()); // cd offset
        tampered.extend_from_slice(&0u16.to_le_bytes());

        assert!(zip_read(&tampered).is_err());
    }
}

#[cfg(test)]
mod tdd_w080_tests {
    use super::*;
    use anima_store::{MessageRepo, ProviderRepo, SessionRepo, SummaryRepo};

    fn w_db(dir: &tempfile::TempDir) -> anima_store::Database {
        anima_store::Database::open(&dir.path().join("w080.sqlite")).expect("open db")
    }

    fn w_count(db: &anima_store::Database, sql: &str) -> i64 {
        db.with_connection(|conn| {
            let n: i64 = conn.query_row(sql, [], |r| r.get::<_, i64>(0))?;
            Ok::<i64, anyhow::Error>(n)
        })
        .expect("count")
    }

    fn w_seed_msg(db: &anima_store::Database, sid: &str, mid: &str, content: &str) {
        SessionRepo::new(db.clone())
            .create(sid, "w080")
            .expect("session");
        MessageRepo::new(db.clone())
            .insert(&anima_store::StoredMessage {
                id: mid.into(),
                session_id: sid.into(),
                role: "user".into(),
                content: content.into(),
                created_at: 1000,
                metadata: serde_json::json!({}),
            })
            .expect("message");
    }

    fn w_manifest(version: u64, secrets: bool) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "format": "airi-vault",
            "version": version,
            "created_at": 12345i64,
            "includes_secrets": secrets,
            "domains": [],
            "counts": {},
        }))
        .expect("manifest json")
    }

    fn w_archive(files: Vec<(String, Vec<u8>)>) -> Vec<u8> {
        let refs: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        zip_stored(&refs).expect("zip")
    }

    fn w_cd_offset(archive: &[u8], name_len: usize) -> usize {
        archive.len() - 22 - 46 - name_len
    }

    fn w_long_payload(seed: u32) -> Vec<u8> {
        (0..200u32)
            .map(|i| ((i.wrapping_mul(53).wrapping_add(seed)) % 251) as u8)
            .collect()
    }

    fn w_data_url(ext: &str, bytes: &[u8]) -> String {
        format!(
            "data:image/{ext};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    }

    // ---- zip writer name validation / roundtrip edges ----

    #[test]
    fn w080_zip_stored_rejects_empty_absolute_and_traversal_names() {
        for bad in [
            "",
            "/abs.txt",
            "../escape.txt",
            "a/../b.txt",
            "..",
            "a/../../b",
        ] {
            assert!(
                zip_stored(&[(bad, b"x".as_slice())]).is_err(),
                "name {bad:?}"
            );
        }
    }

    #[test]
    fn w080_zip_stored_allows_dot_like_but_not_dotdot_segments() {
        let archive = zip_stored(&[
            (".../file.txt", b"a".as_slice()),
            ("a/..hidden", b"b".as_slice()),
            ("a/./c.txt", b"c".as_slice()),
        ])
        .expect("dot-like names allowed");
        let read = zip_read(&archive).expect("read");
        assert_eq!(read.len(), 3);
        assert_eq!(read[1].name, "a/..hidden");
    }

    #[test]
    fn w080_zip_empty_archive_roundtrips_and_inspect_rejects_it() {
        let archive = zip_stored(&[]).expect("empty zip");
        assert!(zip_read(&archive).expect("read empty").is_empty());
        assert!(inspect_archive(&archive).is_err());
    }

    #[test]
    fn w080_zip_read_rejects_garbage_and_truncated() {
        assert!(zip_read(b"this is definitely not a zip archive at all......").is_err());
        assert!(zip_read(b"short").is_err());
        let archive = zip_stored(&[("a.txt", b"hello".as_slice())]).expect("zip");
        assert!(zip_read(&archive[..10]).is_err());
        assert!(zip_read(&archive[..archive.len() - 5]).is_err());
        assert!(zip_read(&archive[..archive.len() - 22]).is_err());
    }

    #[test]
    fn w080_zip_read_rejects_bad_crc_and_non_stored_method() {
        let archive = zip_stored(&[("a.txt", b"hello world".as_slice())]).expect("zip");
        let cd = w_cd_offset(&archive, 5);
        // Flip first payload byte (local header 30 + name 5).
        let mut bad_crc = archive.clone();
        bad_crc[35] ^= 0xFF;
        let err = zip_read(&bad_crc).err().expect("crc");
        assert!(err.to_string().contains("CRC"), "{err}");
        // Patch central-directory method (+10) to deflate (8).
        let mut bad_method = archive.clone();
        bad_method[cd + 10..cd + 12].copy_from_slice(&8u16.to_le_bytes());
        let err = zip_read(&bad_method).err().expect("method");
        assert!(err.to_string().contains("compression"), "{err}");
    }

    #[test]
    fn w080_zip_read_rejects_bad_signatures_and_oversized_entry() {
        let archive = zip_stored(&[("a.txt", b"hello".as_slice())]).expect("zip");
        let cd = w_cd_offset(&archive, 5);
        let mut bad_cd = archive.clone();
        bad_cd[cd] = b'X';
        assert!(zip_read(&bad_cd).is_err());
        let mut bad_local = archive.clone();
        bad_local[0] = b'X';
        assert!(zip_read(&bad_local).is_err());
        // Declare an entry size (central +24) far beyond the buffer.
        let mut oversized = archive.clone();
        oversized[cd + 24..cd + 28].copy_from_slice(&999_999u32.to_le_bytes());
        assert!(zip_read(&oversized).is_err());
        // Corrupt local name length (+26) so data range runs past EOF.
        let mut bad_local_len = archive.clone();
        bad_local_len[26..28].copy_from_slice(&0xFFFFu16.to_le_bytes());
        assert!(zip_read(&bad_local_len).is_err());
    }

    #[test]
    fn w080_zip_read_rejects_non_utf8_and_traversal_names() {
        let archive = zip_stored(&[("abcd", b"hello".as_slice())]).expect("zip");
        let cd = w_cd_offset(&archive, 4);
        let mut non_utf8 = archive.clone();
        non_utf8[cd + 46] = 0xFF;
        assert!(zip_read(&non_utf8).is_err());
        let mut traversal = archive.clone();
        traversal[cd + 46..cd + 50].copy_from_slice(b"../a");
        let err = zip_read(&traversal).err().expect("traversal");
        assert!(err.to_string().contains("rejected"), "{err}");
    }

    #[test]
    fn w080_crc32_empty_and_fnv1a_known_vectors() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_ne!(fnv1a(b"a"), fnv1a(b"b"));
    }

    #[test]
    fn w080_civil_from_days_known_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(18_628), (2021, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
    }

    // ---- manifest / inspect validation ----

    #[test]
    fn w080_inspect_rejects_missing_malformed_and_wrong_format_manifest() {
        assert!(inspect_archive(&w_archive(vec![("x.txt".into(), b"hi".to_vec())])).is_err());
        let malformed = w_archive(vec![("manifest.json".into(), b"{not json".to_vec())]);
        assert!(inspect_archive(&malformed).is_err());
        let wrong = w_archive(vec![(
            "manifest.json".into(),
            serde_json::to_vec(&serde_json::json!({"format":"other","version":1})).unwrap(),
        )]);
        assert!(inspect_archive(&wrong).is_err());
        let no_format = w_archive(vec![(
            "manifest.json".into(),
            serde_json::to_vec(&serde_json::json!({"version":1})).unwrap(),
        )]);
        assert!(inspect_archive(&no_format).is_err());
    }

    #[test]
    fn w080_inspect_defaults_missing_manifest_fields_and_keeps_future_version() {
        let minimal = w_archive(vec![(
            "manifest.json".into(),
            serde_json::to_vec(&serde_json::json!({"format":"airi-vault"})).unwrap(),
        )]);
        let report = inspect_archive(&minimal).expect("inspect minimal");
        assert_eq!(report.version, 0);
        assert_eq!(report.created_at, None);
        assert!(!report.includes_secrets);
        assert!(report.domains.is_empty());
        assert_eq!(report.session_count, 0);

        let future = w_archive(vec![("manifest.json".into(), w_manifest(99, true))]);
        let report = inspect_archive(&future).expect("inspect future");
        assert_eq!(report.version, 99);
        assert!(report.includes_secrets);
        assert_eq!(report.created_at, Some(12345));
    }

    #[test]
    fn w080_inspect_messages_without_sessions_and_non_array_sessions() {
        let msgs_only = w_archive(vec![
            ("manifest.json".into(), w_manifest(1, false)),
            (
                "chats/messages.json".into(),
                serde_json::to_vec(&serde_json::json!([{"id":"m1"},{"id":"m2"}])).unwrap(),
            ),
        ]);
        let report = inspect_archive(&msgs_only).expect("inspect");
        assert_eq!(report.message_count, 2);
        assert_eq!(report.session_count, 0);
        // No chats domain row is synthesized from messages alone.
        assert!(report.domains.is_empty());

        let non_array = w_archive(vec![
            ("manifest.json".into(), w_manifest(1, false)),
            ("chats/sessions.json".into(), b"{}".to_vec()),
            ("chats/messages.json".into(), b"[]".to_vec()),
        ]);
        let report = inspect_archive(&non_array).expect("inspect non-array");
        assert_eq!(report.session_count, 0);
        assert_eq!(report.domains.len(), 1);
        assert_eq!(report.domains[0]["id"], "chats");
    }

    #[test]
    fn w080_inspect_rejects_malformed_domain_json_but_tolerates_bad_card_manifest() {
        for name in [
            "chats/sessions.json",
            "chats/messages.json",
            "memory/summaries.json",
            "memory/journal_entries.json",
            "memory/memory_embeddings.json",
            "providers/providers.json",
        ] {
            let archive = w_archive(vec![
                ("manifest.json".into(), w_manifest(1, false)),
                (name.into(), b"not json".to_vec()),
            ]);
            assert!(inspect_archive(&archive).is_err(), "{name}");
        }
        let bad_cards = w_archive(vec![
            ("manifest.json".into(), w_manifest(1, false)),
            ("characters/manifest.json".into(), b"not json".to_vec()),
            ("characters/cards/one.json".into(), b"{} ".to_vec()),
        ]);
        let report = inspect_archive(&bad_cards).expect("card manifest tolerated");
        assert!(report.companion_names.is_empty());
        assert_eq!(report.domains[0]["entries"], 1);
    }

    // ---- selection / partial export / secret handling ----

    #[test]
    fn w080_selection_parse_is_case_sensitive_and_dedups() {
        let s = VaultSelection::parse(&["Chats", "CHATS", "chats", "chats", ""]);
        assert!(s.chats);
        assert!(!s.memory && !s.providers && !s.characters);
        let empty = VaultSelection::parse(&[]);
        assert!(!empty.chats && !empty.memory && !empty.providers && !empty.characters);
        let uppercase = VaultSelection::parse(&["CHARACTERS", "CHATS", "MEMORY", "PROVIDERS"]);
        assert!(
            !uppercase.characters && !uppercase.chats && !uppercase.memory && !uppercase.providers
        );
        let lowercase = VaultSelection::parse(&["characters", "chats", "memory", "providers"]);
        assert!(lowercase.characters && lowercase.chats && lowercase.memory && lowercase.providers);
    }

    #[test]
    fn w080_collect_empty_selection_has_only_manifest_and_commits_noop() {
        let dir = tempfile::tempdir().expect("dir");
        let db = w_db(&dir);
        w_seed_msg(&db, "s1", "m1", "hello");
        let archive = collect_archive(&db, &[], VaultSelection::parse(&[])).expect("collect");
        let entries = zip_read(&archive).expect("read");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "manifest.json");
        let report = inspect_archive(&archive).expect("inspect");
        assert!(report.domains.is_empty());
        assert!(!report.includes_secrets);

        let dir2 = tempfile::tempdir().expect("dir2");
        let db2 = w_db(&dir2);
        let commit = commit_archive(&db2, &archive).expect("commit");
        assert_eq!(commit.sessions_inserted, 0);
        assert!(commit.applied.is_empty() && commit.not_applied.is_empty());
    }

    #[test]
    fn w080_collect_chats_only_excludes_secrets_and_memory() {
        let dir = tempfile::tempdir().expect("dir");
        let db = w_db(&dir);
        w_seed_msg(&db, "s1", "m1", "hello");
        ProviderRepo::new(db.clone())
            .upsert(&anima_store::StoredProvider {
                id: "p1".into(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({"api_key": "sk-w080-secret-999"}),
                enabled: true,
                updated_at: 1000,
                instance_id: String::new(),
                label: String::new(),
                is_primary: true,
            })
            .expect("provider");
        SummaryRepo::new(db.clone())
            .insert(&StoredSummary {
                id: "sum1".into(),
                day: "2026-01-01".into(),
                content: "daily".into(),
                source_session_ids: vec!["s1".into()],
                token_estimate: 3,
                created_at: 1000,
                character_id: None,
                universe_id: None,
            })
            .expect("summary");

        let chats_only = VaultSelection {
            characters: false,
            chats: true,
            memory: false,
            providers: false,
        };
        let archive = collect_archive(&db, &[], chats_only).expect("collect chats");
        let text = String::from_utf8_lossy(&archive);
        assert!(
            !text.contains("sk-w080-secret-999"),
            "secret leaked without providers"
        );
        assert!(
            !text.contains("summaries.json"),
            "memory leaked into chats-only"
        );
        let report = inspect_archive(&archive).expect("inspect");
        assert!(!report.includes_secrets);
        assert_eq!(report.session_count, 1);

        // Providers-selected export DOES carry the credential (stores are plain).
        let with_secrets = collect_archive(
            &db,
            &[],
            VaultSelection {
                characters: false,
                chats: false,
                memory: false,
                providers: true,
            },
        )
        .expect("collect providers");
        assert!(String::from_utf8_lossy(&with_secrets).contains("sk-w080-secret-999"));
        assert!(
            inspect_archive(&with_secrets)
                .expect("inspect")
                .includes_secrets
        );
        // Committing it applies nothing and reports the domain as not applied.
        let dir2 = tempfile::tempdir().expect("dir2");
        let db2 = w_db(&dir2);
        let commit = commit_archive(&db2, &with_secrets).expect("commit providers");
        assert!(commit.applied.is_empty());
        assert_eq!(commit.not_applied, vec!["providers".to_string()]);
        assert_eq!(ProviderRepo::new(db2).list().expect("list").len(), 0);
    }

    // ---- commit validation / idempotency / existing-row-wins ----

    #[test]
    fn w080_commit_rejects_missing_malformed_and_wrong_manifest_without_writes() {
        let dir = tempfile::tempdir().expect("dir");
        let db = w_db(&dir);
        assert!(commit_archive(&db, &w_archive(vec![("x.txt".into(), b"hi".to_vec())])).is_err());
        let malformed = w_archive(vec![("manifest.json".into(), b"nope".to_vec())]);
        assert!(commit_archive(&db, &malformed).is_err());
        let wrong = w_archive(vec![(
            "manifest.json".into(),
            serde_json::to_vec(&serde_json::json!({"format":"nope"})).unwrap(),
        )]);
        assert!(commit_archive(&db, &wrong).is_err());
        assert_eq!(w_count(&db, "select count(*) from sessions"), 0);
    }

    #[test]
    fn w080_commit_rejects_malformed_chats_and_memory_without_partial_writes() {
        let dir = tempfile::tempdir().expect("dir");
        let db = w_db(&dir);
        let bad_sessions = w_archive(vec![
            ("manifest.json".into(), w_manifest(1, false)),
            ("chats/sessions.json".into(), b"bad".to_vec()),
        ]);
        assert!(commit_archive(&db, &bad_sessions).is_err());
        let bad_summary = w_archive(vec![
            ("manifest.json".into(), w_manifest(1, false)),
            ("memory/summaries.json".into(), b"bad".to_vec()),
        ]);
        assert!(commit_archive(&db, &bad_summary).is_err());
        // Rollback / pre-validation: nothing landed from either attempt.
        assert_eq!(w_count(&db, "select count(*) from sessions"), 0);
        assert_eq!(w_count(&db, "select count(*) from summaries"), 0);
    }

    #[test]
    fn w080_commit_memory_only_and_existing_rows_win() {
        let src_dir = tempfile::tempdir().expect("src");
        let src = w_db(&src_dir);
        SummaryRepo::new(src.clone())
            .insert(&StoredSummary {
                id: "sum1".into(),
                day: "2026-01-01".into(),
                content: "archive content".into(),
                source_session_ids: vec![],
                token_estimate: 5,
                created_at: 1000,
                character_id: None,
                universe_id: None,
            })
            .expect("seed summary");
        let archive = collect_archive(
            &src,
            &[],
            VaultSelection {
                characters: false,
                chats: false,
                memory: true,
                providers: false,
            },
        )
        .expect("collect memory");

        let dst_dir = tempfile::tempdir().expect("dst");
        let dst = w_db(&dst_dir);
        SummaryRepo::new(dst.clone())
            .insert(&StoredSummary {
                id: "sum1".into(),
                day: "2026-01-01".into(),
                content: "original wins".into(),
                source_session_ids: vec![],
                token_estimate: 9,
                created_at: 999,
                character_id: None,
                universe_id: None,
            })
            .expect("pre-seed");

        let first = commit_archive(&dst, &archive).expect("commit");
        assert_eq!(
            first.summaries_inserted, 0,
            "INSERT OR IGNORE must skip existing id"
        );
        assert_eq!(first.applied, vec!["memory".to_string()]);
        assert_eq!(first.sessions_inserted, 0);
        let content: String = dst
            .with_connection(|conn| {
                let c: String =
                    conn.query_row("select content from summaries where id='sum1'", [], |r| {
                        r.get(0)
                    })?;
                Ok::<String, anyhow::Error>(c)
            })
            .expect("read summary");
        assert_eq!(content, "original wins");
    }

    #[test]
    fn w080_commit_characters_only_is_not_applied_and_journal_roundtrips() {
        let src_dir = tempfile::tempdir().expect("src");
        let src = w_db(&src_dir);
        let journal_id = anima_store::JournalRepo::new(src.clone())
            .append("note", "a memorable journal entry", None)
            .expect("append journal");
        // Characters domain present alongside memory via hand-built archive.
        let archive = w_archive(vec![
            ("manifest.json".into(), w_manifest(1, false)),
            ("characters/cards/c.json".into(), b"{}".to_vec()),
            (
                "memory/journal_entries.json".into(),
                serde_json::to_vec(&vec![serde_json::json!({
                    "id": journal_id, "kind": "note", "content": "a memorable journal entry",
                    "embedding": null, "created_at": 1000i64, "updated_at": 1000i64,
                    "character_id": null, "universe_id": null,
                })])
                .unwrap(),
            ),
        ]);
        let dst_dir = tempfile::tempdir().expect("dst");
        let dst = w_db(&dst_dir);
        let first = commit_archive(&dst, &archive).expect("commit");
        assert_eq!(first.journal_entries_inserted, 1);
        assert_eq!(first.not_applied, vec!["characters".to_string()]);
        let second = commit_archive(&dst, &archive).expect("recommit");
        assert_eq!(
            second.journal_entries_inserted, 0,
            "re-import must be idempotent"
        );
        assert_eq!(w_count(&dst, "select count(*) from journal_entries"), 1);
    }

    // ---- stats card scanning edges ----

    #[test]
    fn w080_stats_counts_nested_and_uppercase_cards_ignores_other_files() {
        let dir = tempfile::tempdir().expect("dir");
        let db = w_db(&dir);
        let nested = dir.path().join("sub/deep");
        std::fs::create_dir_all(&nested).expect("mkdir");
        std::fs::write(dir.path().join("A.PNG"), b"not really a png").expect("png");
        std::fs::write(nested.join("b.JSON"), b"{}").expect("json");
        std::fs::write(dir.path().join("notes.txt"), b"ignore me").expect("txt");
        std::fs::write(dir.path().join("noext"), b"ignore me too").expect("noext");
        let missing = dir.path().join("does-not-exist");
        let st = stats(&db, &[dir.path().to_path_buf(), missing]).expect("stats");
        let chars = st
            .domains
            .iter()
            .find(|d| d.id == "characters")
            .expect("chars domain");
        assert_eq!(chars.count, 2);
        assert!(chars.bytes > 0);
        let (_, counts) = stats_with_counts(&db, &[]).expect("counts");
        assert_eq!(counts.messages, 0);
        assert_eq!(counts.summaries, 0);
        assert_eq!(counts.journal_entries, 0);
    }

    #[test]
    fn w080_collect_skips_missing_dirs_and_unparseable_cards() {
        let dir = tempfile::tempdir().expect("dir");
        let db = w_db(&dir);
        std::fs::write(dir.path().join("broken.json"), b"not a card").expect("broken");
        std::fs::write(dir.path().join("junk.png"), b"not a png").expect("junk");
        let archive = collect_archive(
            &db,
            &[dir.path().to_path_buf(), dir.path().join("missing")],
            VaultSelection {
                characters: true,
                chats: false,
                memory: false,
                providers: false,
            },
        )
        .expect("collect");
        let report = inspect_archive(&archive).expect("inspect");
        assert!(report.companion_names.is_empty());
        assert!(report.domains.iter().all(|d| d["id"] != "characters"));
    }

    // ---- scrub edge cases ----

    #[test]
    fn w080_scrub_ignores_tiny_and_malformed_image_spans() {
        let dir = tempfile::tempdir().expect("dir");
        let db = w_db(&dir);
        let tiny = "see data:image/png;base64,aGVsbG8= here";
        // >64 chars of base64 alphabet but impossible length (65 % 4 == 1).
        let invalid = format!("data:image/png;base64,{}", "A".repeat(65));
        w_seed_msg(&db, "s1", "m1", tiny);
        w_seed_msg(&db, "s2", "m2", &invalid);
        let bg = dir.path().join("bg");
        let report = scrub_session_media(&db, &bg, &[], false).expect("scrub");
        assert_eq!(report.images_found, 0);
        assert_eq!(report.bytes_extracted, 0);
        assert_eq!(report.sessions_scanned, 0);
        assert_eq!(report.backup_path, None);
        assert!(!bg.join("scrub-backups").exists());
        let msgs = MessageRepo::new(db.clone()).list_all().expect("list");
        assert!(msgs.iter().any(|m| m.content.contains("aGVsbG8=")));
        assert!(msgs
            .iter()
            .any(|m| m.content.contains("data:image/png;base64,AAAA")));
        // A no-op pass still records a scrub run.
        assert_eq!(w_count(&db, "select count(*) from scrub_runs"), 1);
    }

    #[test]
    fn w080_scrub_on_empty_db_creates_backup_and_records_run() {
        let dir = tempfile::tempdir().expect("dir");
        let db = w_db(&dir);
        let bg = dir.path().join("bg");
        let report = scrub_session_media(&db, &bg, &[], true).expect("scrub");
        assert_eq!(report.images_found, 0);
        let backup = report.backup_path.expect("backup path");
        assert!(std::path::Path::new(&backup).exists());
        assert_eq!(w_count(&db, "select count(*) from scrub_runs"), 1);
    }

    #[test]
    fn w080_scrub_sanitizes_hostile_and_empty_extensions() {
        let dir = tempfile::tempdir().expect("dir");
        let db = w_db(&dir);
        let payload = w_long_payload(7);
        let hostile = w_data_url("x/../../evil", &payload);
        let empty_ext = w_data_url("---", &w_long_payload(9));
        w_seed_msg(&db, "s1", "m1", &hostile);
        w_seed_msg(&db, "s2", "m2", &empty_ext);
        let bg = dir.path().join("bg");
        let report = scrub_session_media(&db, &bg, &[], false).expect("scrub");
        assert_eq!(report.images_found, 2);
        let msgs = MessageRepo::new(db.clone()).list_all().expect("list");
        for m in &msgs {
            assert!(!m.content.contains(".."), "traversal leaked: {}", m.content);
            assert!(
                !m.content.contains("data:image"),
                "payload left: {}",
                m.content
            );
        }
        let hostile_msg = msgs.iter().find(|m| m.session_id == "s1").expect("s1 msg");
        assert!(
            hostile_msg.content.contains(".xevil)"),
            "{}",
            hostile_msg.content
        );
        let empty_msg = msgs.iter().find(|m| m.session_id == "s2").expect("s2 msg");
        assert!(empty_msg.content.contains(".bin)"), "{}", empty_msg.content);
        // Extracted files live inside scrubbed/, never outside it.
        let scrubbed = bg.join("scrubbed");
        assert_eq!(std::fs::read_dir(&scrubbed).expect("scrubbed").count(), 2);
        assert!(!bg.join("evil").exists());
    }

    #[test]
    fn w080_scrub_uppercase_extension_is_lowercased_and_duplicates_dedup_file() {
        let dir = tempfile::tempdir().expect("dir");
        let db = w_db(&dir);
        let payload = w_long_payload(3);
        let url = w_data_url("PNG", &payload);
        w_seed_msg(&db, "s1", "m1", &format!("a {url} b"));
        w_seed_msg(&db, "s2", "m2", &format!("c {url} d"));
        let bg = dir.path().join("bg");
        let report = scrub_session_media(&db, &bg, &[], false).expect("scrub");
        assert_eq!(report.images_found, 2);
        assert_eq!(report.bytes_extracted, (payload.len() * 2) as u64);
        assert_eq!(report.sessions_scanned, 2);
        let scrubbed = bg.join("scrubbed");
        let files: Vec<_> = std::fs::read_dir(&scrubbed)
            .expect("dir")
            .flatten()
            .collect();
        assert_eq!(
            files.len(),
            1,
            "same bytes must map to one content-addressed file"
        );
        assert_eq!(
            files[0].path().extension().and_then(|e| e.to_str()),
            Some("png")
        );
        assert_eq!(std::fs::read(files[0].path()).expect("bytes"), payload);
    }

    #[test]
    fn w080_base64_image_spans_edges() {
        assert!(base64_image_spans("no images here").is_empty());
        assert!(base64_image_spans("data:image/png").is_empty());
        assert!(base64_image_spans("data:image/png;base64").is_empty());
        assert!(base64_image_spans("data:image/png;utf8,QUJDRA==").is_empty());
        let long = base64::engine::general_purpose::STANDARD.encode(w_long_payload(1));
        let content = format!("x data:image/PNG;base64,{long} y");
        let spans = base64_image_spans(&content);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].2, "png");
        assert_eq!(&content[spans[0].0..spans[0].0 + 11], "data:image/");
        // A tiny span is skipped but scanning resumes after it.
        let mixed = format!("data:image/png;base64,aGVsbG8= mid data:image/gif;base64,{long}");
        let spans = base64_image_spans(&mixed);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].2, "gif");
    }

    #[test]
    fn w080_payload_range_of_present_and_absent_marker() {
        let content = "xx data:image/png;base64,QUJD yy";
        let start = content.find("data:image/").expect("start");
        let end = content.find(" yy").expect("end");
        let range = payload_range_of(content, start, end).expect("range");
        assert_eq!(&content[range.0..range.1], "QUJD");
        let no_marker = "data:image/png;utf8,QUJD";
        assert!(payload_range_of(no_marker, 0, no_marker.len()).is_none());
    }
}
#[cfg(test)]
mod tdd_lane_b2_tests {
    use super::*;
    use anima_store::{CardRepo, JournalRepo, JournalScope};

    fn b2_db(dir: &tempfile::TempDir) -> anima_store::Database {
        anima_store::Database::open(&dir.path().join("b2.sqlite")).expect("open db")
    }

    fn b2_memory_selection() -> VaultSelection {
        VaultSelection {
            characters: false,
            chats: false,
            memory: true,
            providers: false,
        }
    }

    #[test]
    fn b2_journal_export_preserves_character_and_universe_scope() {
        let dir = tempfile::tempdir().expect("dir");
        let db = b2_db(&dir);
        let jid = JournalRepo::new(db.clone())
            .append_scoped(
                "note",
                "scoped memory entry",
                None,
                &JournalScope {
                    character_id: Some("char-1".into()),
                    universe_id: Some("uni-9".into()),
                },
            )
            .expect("append scoped journal");
        let archive = collect_archive(&db, &[], b2_memory_selection()).expect("collect");
        let entries = zip_read(&archive).expect("read");
        let je = entries
            .iter()
            .find(|e| e.name == "memory/journal_entries.json")
            .expect("journal file");
        let vals: Vec<serde_json::Value> = serde_json::from_slice(&je.data).expect("json");
        let row = vals.iter().find(|v| v["id"] == jid).expect("row");
        assert_eq!(
            row["character_id"], "char-1",
            "journal scope lost on export: {row}"
        );
        assert_eq!(
            row["universe_id"], "uni-9",
            "journal scope lost on export: {row}"
        );
    }

    #[test]
    fn b2_commit_restores_scoped_summaries_and_journals() {
        let dir = tempfile::tempdir().expect("dir");
        let db = b2_db(&dir);
        let manifest = serde_json::to_vec(&serde_json::json!({
            "format": "airi-vault", "version": 1u8, "created_at": 1i64,
            "includes_secrets": false, "domains": ["memory"], "counts": {},
        }))
        .expect("manifest");
        let summaries = serde_json::to_vec(&vec![serde_json::json!({
            "id": "sum-scoped", "day": "2026-01-01", "content": "scoped",
            "source_session_ids": [], "token_estimate": 1i64, "created_at": 1000i64,
            "character_id": "char-7", "universe_id": "uni-3",
        })])
        .expect("summaries");
        let journals = serde_json::to_vec(&vec![serde_json::json!({
            "id": "j-scoped", "kind": "note", "content": "scoped journal",
            "embedding": null, "created_at": 1000i64, "updated_at": 1000i64,
            "character_id": "char-7", "universe_id": "uni-3",
        })])
        .expect("journals");
        let refs: Vec<(&str, &[u8])> = vec![
            ("manifest.json", &manifest),
            ("memory/summaries.json", &summaries),
            ("memory/journal_entries.json", &journals),
        ];
        let archive = zip_stored(&refs).expect("zip");
        let report = commit_archive(&db, &archive).expect("commit");
        assert_eq!(report.summaries_inserted, 1);
        assert_eq!(report.journal_entries_inserted, 1);
        let (cid, uid): (Option<String>, Option<String>) = db
            .with_connection(|conn| {
                let row: (Option<String>, Option<String>) = conn.query_row(
                    "select character_id, universe_id from summaries where id = 'sum-scoped'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                Ok::<_, anyhow::Error>(row)
            })
            .expect("read summary scope");
        assert_eq!(
            cid,
            Some("char-7".to_string()),
            "summary scope leaked to global"
        );
        assert_eq!(
            uid,
            Some("uni-3".to_string()),
            "summary scope leaked to global"
        );
        let (jcid, juid): (Option<String>, Option<String>) = db
            .with_connection(|conn| {
                let row: (Option<String>, Option<String>) = conn.query_row(
                    "select character_id, universe_id from journal_entries where id = 'j-scoped'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                Ok::<_, anyhow::Error>(row)
            })
            .expect("read journal scope");
        assert_eq!(
            jcid,
            Some("char-7".to_string()),
            "journal scope leaked to global"
        );
        assert_eq!(
            juid,
            Some("uni-3".to_string()),
            "journal scope leaked to global"
        );
    }

    #[test]
    fn b2_sqlite_cards_visible_to_stats_export_and_restore() {
        let dir = tempfile::tempdir().expect("dir");
        let db = b2_db(&dir);
        CardRepo::new(db.clone())
            .insert("card-1", r#"{"data":{"name":"SqliteHero"}}"#, "SqliteHero")
            .expect("insert card");
        // Stats must see SQLite cards even with no card dirs.
        let (stats, _) = stats_with_counts(&db, &[]).expect("stats");
        let chars = stats
            .domains
            .iter()
            .find(|d| d.id == "characters")
            .expect("characters domain");
        assert_eq!(chars.count, 1, "SQLite cards invisible to stats: {stats:?}");
        // Export must carry them with accurate companion names.
        let archive = collect_archive(&db, &[], VaultSelection::all()).expect("collect");
        let report = inspect_archive(&archive).expect("inspect");
        assert!(
            report.companion_names.contains(&"SqliteHero".to_string()),
            "companion names missing SQLite card: {:?}",
            report.companion_names
        );
        // Restore must bring the card back via INSERT OR IGNORE.
        let dir2 = tempfile::tempdir().expect("dir2");
        let db2 = b2_db(&dir2);
        commit_archive(&db2, &archive).expect("commit");
        let got = CardRepo::new(db2.clone())
            .get("card-1")
            .expect("get")
            .expect("card restored");
        assert_eq!(got.name, "SqliteHero");
        // Idempotent: a second commit into the same db inserts nothing new.
        let again = commit_archive(&db2, &archive).expect("recommit");
        assert_eq!(
            CardRepo::new(db2.clone())
                .get("card-1")
                .expect("get")
                .expect("card")
                .name,
            "SqliteHero"
        );
        let _ = again;
    }
}

#[cfg(test)]
mod tdd_tracka_a3b_tests {
    use super::*;
    use anima_store::{
        EchoChipRepo, MemoryEmbeddingRecord, MemoryEmbeddingRepo, SettingsRepo, StoredEchoChip,
    };

    fn a3b_db(dir: &tempfile::TempDir, name: &str) -> anima_store::Database {
        anima_store::Database::open(&dir.path().join(name)).expect("open db")
    }

    #[test]
    fn a3b_roundtrip_restores_embeddings_echo_chips_and_non_secret_settings() {
        let src_dir = tempfile::tempdir().expect("src");
        let src = a3b_db(&src_dir, "src.sqlite");

        MemoryEmbeddingRepo::new(src.clone())
            .upsert(&MemoryEmbeddingRecord {
                id: "j-emb-1".into(),
                kind: "journal".into(),
                content: "remember tea preference".into(),
                vector: vec![0.25, -0.5, 0.75],
                created_at: 1_700_000_001,
            })
            .expect("upsert embedding");

        EchoChipRepo::new(src.clone())
            .insert_chip(&StoredEchoChip {
                id: "chip-1".into(),
                character_id: "char-a".into(),
                universe_id: Some("uni-a".into()),
                chip_json: r#"{"topic":"oolong","weight":0.9}"#.into(),
                created_at: 1_700_000_002,
            })
            .expect("insert echo chip");

        let settings = SettingsRepo::new(src.clone());
        settings
            .set(
                "settings/theme",
                &serde_json::json!({"mode": "dark", "hue": 220}),
            )
            .expect("set theme");
        settings
            .set("settings/general", &serde_json::json!({"language": "en"}))
            .expect("set general");
        // Secret settings that MUST be excluded from export.
        settings
            .set(
                "settings/credentials/openai",
                &serde_json::json!({"apiKey": "sk-must-not-export"}),
            )
            .expect("set credentials");
        settings
            .set(
                "settings/mcp",
                &serde_json::json!({"srv": {"command": "npx", "token": "mcp-secret-tok", "env": {"API": "secret-env"}}}),
            )
            .expect("set mcp");
        settings
            .set(
                "settings/discord",
                &serde_json::json!({"enabled": true, "token": "discord-secret-tok"}),
            )
            .expect("set discord");

        let archive = collect_archive(
            &src,
            &[],
            VaultSelection {
                characters: false,
                chats: true,
                memory: true,
                providers: false,
            },
        )
        .expect("collect archive");

        let raw_text = String::from_utf8_lossy(&archive);
        assert!(
            !raw_text.contains("sk-must-not-export"),
            "credentials setting leaked into vault archive"
        );
        assert!(
            !raw_text.contains("mcp-secret-tok"),
            "mcp token leaked into vault archive"
        );
        assert!(
            !raw_text.contains("secret-env"),
            "mcp env leaked into vault archive"
        );
        assert!(
            !raw_text.contains("discord-secret-tok"),
            "discord token leaked into vault archive"
        );

        let dst_dir = tempfile::tempdir().expect("dst");
        let dst = a3b_db(&dst_dir, "dst.sqlite");
        // Pre-seed one existing setting to verify INSERT OR IGNORE (existing wins).
        SettingsRepo::new(dst.clone())
            .set("settings/general", &serde_json::json!({"language": "ja"}))
            .expect("pre-seed general");

        let report = commit_archive(&dst, &archive).expect("commit archive");
        assert!(report.applied.contains(&"memory".to_string()));
        assert!(report.applied.contains(&"settings".to_string()));

        // Verify memory_embeddings restored losslessly.
        let (kind, content, vec_raw, created_at): (String, String, String, i64) = dst
            .with_connection(|conn| {
                conn.query_row(
                    "select kind, content, vector, created_at from memory_embeddings where id = 'j-emb-1'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .map_err(anyhow::Error::from)
            })
            .expect("restored memory_embeddings row");
        assert_eq!(kind, "journal");
        assert_eq!(content, "remember tea preference");
        assert_eq!(created_at, 1_700_000_001);
        let parsed_vec: Vec<f32> = serde_json::from_str(&vec_raw).expect("vector json");
        assert_eq!(parsed_vec, vec![0.25, -0.5, 0.75]);

        // Verify echo_chips restored losslessly including universe_id scope.
        let chips = EchoChipRepo::new(dst.clone())
            .list_by_character_scoped("char-a", Some("uni-a"))
            .expect("list echo chips");
        assert_eq!(chips.len(), 1);
        assert_eq!(chips[0].id, "chip-1");
        assert_eq!(chips[0].universe_id.as_deref(), Some("uni-a"));
        assert_eq!(chips[0].chip_json, r#"{"topic":"oolong","weight":0.9}"#);
        assert_eq!(chips[0].created_at, 1_700_000_002);

        // Verify non-secret settings restored and existing row won.
        let dst_settings = SettingsRepo::new(dst.clone());
        let theme: serde_json::Value = dst_settings
            .get("settings/theme")
            .expect("get theme")
            .expect("theme restored");
        assert_eq!(theme, serde_json::json!({"mode": "dark", "hue": 220}));
        let general: serde_json::Value = dst_settings
            .get("settings/general")
            .expect("get general")
            .expect("general present");
        assert_eq!(general, serde_json::json!({"language": "ja"}));
        let discord: serde_json::Value = dst_settings
            .get("settings/discord")
            .expect("get discord")
            .expect("discord non-secret fields restored");
        assert_eq!(discord, serde_json::json!({"enabled": true}));

        // Secret keys must never have been imported.
        assert!(dst_settings
            .get::<serde_json::Value>("settings/credentials/openai")
            .expect("get creds")
            .is_none());
        assert!(dst_settings
            .get::<serde_json::Value>("settings/mcp")
            .expect("get mcp")
            .is_none());
    }

    #[test]
    fn a3b_commit_blocks_secret_settings_even_in_handcrafted_archive() {
        let dir = tempfile::tempdir().expect("dir");
        let db = a3b_db(&dir, "dst.sqlite");
        let manifest = serde_json::to_vec(&serde_json::json!({
            "format": "airi-vault",
            "version": 1u8,
            "created_at": 1i64,
            "includes_secrets": false,
            "domains": ["settings"],
            "counts": {},
        }))
        .expect("manifest");
        let settings_rows = serde_json::to_vec(&serde_json::json!([
            {"key": "settings/theme", "value": "{\"mode\":\"light\",\"apiKey\":\"leak-1\"}", "updated_at": 100i64},
            {"key": "settings/credentials/openai", "value": "{\"apiKey\":\"leak-2\"}", "updated_at": 100i64},
            {"key": "settings/free-hub/key", "value": "\"leak-3\"", "updated_at": 100i64},
            {"key": "settings/mcp/config", "value": "{\"token\":\"leak-4\"}", "updated_at": 100i64},
            {"key": "settings/mcp", "value": "{\"s\":{\"env\":{\"K\":\"leak-5\"}}}", "updated_at": 100i64},
            {"key": "settings/oauth/token", "value": "\"leak-6\"", "updated_at": 100i64},
            {"key": "local:providers", "value": "{}", "updated_at": 100i64},
            {"key": "local:peers/device-keypair", "value": "{}", "updated_at": 100i64},
        ]))
        .expect("settings rows");
        let section_file = serde_json::to_vec(&serde_json::json!({
            "fontSize": 120,
            "secretToken": "leak-7"
        }))
        .expect("captions section");
        let secret_section_file = serde_json::to_vec(&serde_json::json!({
            "apiKey": "leak-8"
        }))
        .expect("secret section");

        let archive = zip_stored(&[
            ("manifest.json", manifest.as_slice()),
            ("settings/settings.json", settings_rows.as_slice()),
            ("settings/captions.json", section_file.as_slice()),
            (
                "settings/credentials/extra.json",
                secret_section_file.as_slice(),
            ),
        ])
        .expect("zip");

        let report = commit_archive(&db, &archive).expect("commit");
        assert!(report.applied.contains(&"settings".to_string()));

        let repo = SettingsRepo::new(db);
        assert_eq!(
            repo.get::<serde_json::Value>("settings/theme")
                .expect("theme")
                .expect("theme exists"),
            serde_json::json!({"mode": "light"})
        );
        assert_eq!(
            repo.get::<serde_json::Value>("settings/captions")
                .expect("captions")
                .expect("captions exists"),
            serde_json::json!({"fontSize": 120})
        );
        for blocked in [
            "settings/credentials/openai",
            "settings/credentials/extra",
            "settings/free-hub/key",
            "settings/mcp/config",
            "settings/mcp",
            "settings/oauth/token",
            "local:providers",
            "local:peers/device-keypair",
        ] {
            assert!(
                repo.get::<serde_json::Value>(blocked)
                    .expect("query blocked")
                    .is_none(),
                "secret key {blocked} must never be imported"
            );
        }
    }

    #[test]
    fn a3b_commit_guards_missing_tables_on_minimal_db() {
        let dir = tempfile::tempdir().expect("dir");
        let db = a3b_db(&dir, "minimal.sqlite");
        // Drop the optional tables to simulate a minimal pre-migration DB.
        db.with_connection(|conn| {
            conn.execute_batch(
                "drop table if exists memory_embeddings;
                 drop table if exists echo_chips;
                 drop table if exists settings;",
            )?;
            Ok::<(), anyhow::Error>(())
        })
        .expect("drop tables");
        let retained_metadata = r#"{ "opaque": 18446744073709551617, "fraction": 0.1000 }"#;
        db.with_connection(|conn| {
            conn.execute(
                "insert into sessions (id, title, created_at, updated_at, metadata)
                 values (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    "retained",
                    "Keep this session",
                    17i64,
                    29i64,
                    retained_metadata
                ],
            )?;
            Ok::<(), anyhow::Error>(())
        })
        .expect("seed available table");

        let manifest = serde_json::to_vec(&serde_json::json!({
            "format": "airi-vault",
            "version": 1u8,
            "created_at": 1i64,
            "includes_secrets": false,
            "domains": ["memory", "settings"],
            "counts": {},
        }))
        .expect("manifest");
        let embeddings = serde_json::to_vec(&serde_json::json!([
            {"id": "e1", "kind": "journal", "content": "hi", "vector": [1.0], "created_at": 1i64}
        ]))
        .expect("embeddings");
        let chips = serde_json::to_vec(&serde_json::json!([
            {"id": "c1", "character_id": "ch1", "chip_json": "{}", "created_at": 1i64}
        ]))
        .expect("chips");
        let settings_rows = serde_json::to_vec(&serde_json::json!([
            {"key": "settings/theme", "value": "{}", "updated_at": 1i64}
        ]))
        .expect("settings");
        let archive = zip_stored(&[
            ("manifest.json", manifest.as_slice()),
            ("memory/memory_embeddings.json", embeddings.as_slice()),
            ("memory/echo_chips.json", chips.as_slice()),
            ("settings/settings.json", settings_rows.as_slice()),
        ])
        .expect("zip");

        let report = commit_archive(&db, &archive).expect("minimal db must not error");
        assert!(report.applied.contains(&"memory".to_string()));
        assert!(report.applied.contains(&"settings".to_string()));
        assert_eq!(
            (
                report.sessions_inserted,
                report.sessions_skipped,
                report.messages_inserted,
                report.messages_skipped,
                report.summaries_inserted,
                report.journal_entries_inserted,
            ),
            (0, 0, 0, 0, 0, 0)
        );
        db.with_connection(|conn| {
            let mut statement = conn.prepare(
                "select id, title, created_at, updated_at, metadata from sessions order by id",
            )?;
            let sessions = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            assert_eq!(
                sessions,
                vec![(
                    "retained".to_string(),
                    "Keep this session".to_string(),
                    17,
                    29,
                    retained_metadata.to_string(),
                )]
            );
            let recreated: i64 = conn.query_row(
                "select count(*) from sqlite_master where type = 'table'
                 and name in ('memory_embeddings', 'echo_chips', 'settings')",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(recreated, 0, "missing optional tables must stay absent");
            Ok::<(), anyhow::Error>(())
        })
        .expect("inspect retained data and skipped imports");
    }
}
