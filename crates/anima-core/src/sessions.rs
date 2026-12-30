// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Session export/import helpers.
//!
//! JSON Lines (JSONL) snapshots of a session and its messages. Pure SQLite
//! access: no file or network I/O (callers decide where the payload goes).

use anima_store::{Database, StoredMessage, StoredSession};
use anyhow::{Context, Result};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use std::collections::HashMap;
use std::io::Write;

/// Parse a stored metadata column, rejecting corrupt JSON instead of
/// silently treating it as empty metadata (which would misreport a
/// duplicate as a conflict or overwrite data on a newer revision).
fn parse_metadata(raw: &str, what: &str) -> Result<serde_json::Value> {
    serde_json::from_str(raw).with_context(|| format!("invalid {what} metadata"))
}

fn metadata_from_row(
    raw: &str,
    what: &str,
    column: usize,
) -> std::result::Result<serde_json::Value, rusqlite::Error> {
    parse_metadata(raw, what).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            )),
        )
    })
}

/// Compare metadata as JSON values, ignoring object key order. `Value`'s
/// derived `Eq` on the default (B-tree) backend is insertion-order sensitive,
/// so semantically identical metadata could otherwise be reported as a
/// conflict.
fn metadata_eq(left: &serde_json::Value, right: &serde_json::Value) -> bool {
    fn canonical(value: &serde_json::Value) -> serde_json::Value {
        match value {
            serde_json::Value::Object(map) => {
                let mut entries: Vec<_> = map.iter().collect();
                entries.sort_by_key(|(a, _)| *a);
                serde_json::Value::Object(
                    entries
                        .into_iter()
                        .map(|(k, v)| (k.clone(), canonical(v)))
                        .collect(),
                )
            }
            serde_json::Value::Array(items) => {
                serde_json::Value::Array(items.iter().map(canonical).collect())
            }
            other => other.clone(),
        }
    }

    canonical(left) == canonical(right)
}

/// Hard ceiling on the bytes one [`export_bounded`] call may return.
pub const EXPORT_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Error returned when a session snapshot exceeds [`EXPORT_MAX_BYTES`].
pub const EXPORT_TOO_LARGE: &str = "session export exceeds the 8 MiB limit";

/// Outcome of a bounded export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportOutcome {
    /// Complete snapshot.
    Complete(String),
    /// Snapshot is larger than [`EXPORT_MAX_BYTES`]; nothing is returned.
    TooLarge {
        /// Lower bound on the snapshot size at the first overflow.
        bytes: u64,
    },
}

/// Compare full snapshot state for the duplicate/conflict decision.
fn snapshots_equal(
    incoming: &Snapshot,
    existing_session: &StoredSession,
    existing_messages: &[StoredMessage],
) -> bool {
    let session = &incoming.session;
    if session.id != existing_session.id
        || session.title != existing_session.title
        || session.created_at != existing_session.created_at
        || session.updated_at != existing_session.updated_at
        || !metadata_eq(&session.metadata, &existing_session.metadata)
        || incoming.messages.len() != existing_messages.len()
    {
        return false;
    }
    // Compare by message id: snapshot lines and the local `order by
    // created_at, rowid` query may order the same messages differently.
    existing_messages.iter().all(|existing_message| {
        let Some(&idx) = incoming.index_by_id.get(&existing_message.id) else {
            return false;
        };
        let incoming_message = &incoming.messages[idx];
        incoming_message.session_id == existing_message.session_id
            && incoming_message.role == existing_message.role
            && incoming_message.content == existing_message.content
            && incoming_message.created_at == existing_message.created_at
            && metadata_eq(&incoming_message.metadata, &existing_message.metadata)
    })
}

/// Stop serialization at the first overflowing chunk, including JSON escapes.
#[derive(Default)]
struct ExportBuffer {
    data: Vec<u8>,
    bytes: u64,
}

impl Write for ExportBuffer {
    fn write(&mut self, chunk: &[u8]) -> std::io::Result<usize> {
        self.bytes += chunk.len() as u64;
        if self.bytes > EXPORT_MAX_BYTES as u64 {
            return Err(std::io::Error::other(EXPORT_TOO_LARGE));
        }
        self.data.extend_from_slice(chunk);
        Ok(chunk.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(serde::Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum ExportLine<'a> {
    Session { session: StoredSession },
    Message { message: ExportMessage<'a> },
}

#[derive(serde::Serialize)]
struct ExportMessage<'a> {
    id: &'a str,
    session_id: &'a str,
    role: &'a str,
    content: &'a str,
    created_at: i64,
    metadata: serde_json::Value,
}

impl ExportBuffer {
    fn line(&mut self, line: ExportLine<'_>) -> Result<bool> {
        if let Err(err) = serde_json::to_writer(&mut *self, &line) {
            if self.bytes <= EXPORT_MAX_BYTES as u64 {
                return Err(err.into());
            }
            return Ok(false);
        }
        Ok(self.write_all(b"\n").is_ok())
    }
}

/// Export a session and its messages as JSON Lines, never a partial payload.
/// Read one SQLite row at a time and borrow its text until serialization ends.
pub fn export_bounded(db: &Database, session_id: &str) -> Result<ExportOutcome> {
    db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        let session = tx
            .query_row(
                "select id, title, created_at, updated_at, metadata from sessions where id = ?1",
                [session_id],
                |row| {
                    Ok(StoredSession {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        created_at: row.get(2)?,
                        updated_at: row.get(3)?,
                        metadata: metadata_from_row(&row.get::<_, String>(4)?, "session", 4)?,
                    })
                },
            )
            .optional()?
            .with_context(|| format!("session not found: {session_id}"))?;
        let mut out = ExportBuffer::default();
        if !out.line(ExportLine::Session { session })? {
            return Ok(ExportOutcome::TooLarge { bytes: out.bytes });
        }
        let mut stmt = tx.prepare(
            "select id, role, content, created_at, metadata from messages
             where session_id = ?1 order by created_at, rowid",
        )?;
        let mut rows = stmt.query([session_id])?;
        while let Some(row) = rows.next()? {
            let content = row.get_ref(2)?.as_str()?;
            let bytes = out.bytes + content.len() as u64;
            if bytes > EXPORT_MAX_BYTES as u64 {
                return Ok(ExportOutcome::TooLarge { bytes });
            }
            let message = ExportMessage {
                id: row.get_ref(0)?.as_str()?,
                session_id,
                role: row.get_ref(1)?.as_str()?,
                content,
                created_at: row.get(3)?,
                metadata: parse_metadata(row.get_ref(4)?.as_str()?, "message")?,
            };
            if !out.line(ExportLine::Message { message })? {
                return Ok(ExportOutcome::TooLarge { bytes: out.bytes });
            }
        }
        Ok(ExportOutcome::Complete(String::from_utf8(out.data)?))
    })
}

/// Outcome of importing a JSONL session snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportStatus {
    /// Snapshot applied (new session or newer revision).
    Applied,
    /// Local session already has the same revision and content.
    Duplicate,
    /// Incoming revision is older than the local session.
    Older,
    /// Same revision but divergent content; local stays canonical.
    Conflict,
}

impl ImportStatus {
    /// Stable wire/status string.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Duplicate => "duplicate",
            Self::Older => "older",
            Self::Conflict => "conflict",
        }
    }
}

/// Result of importing a JSONL session snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOutcome {
    /// Applied status.
    pub status: ImportStatus,
    /// Revision (`sessions.updated_at`, ms) stored locally.
    pub revision: i64,
}

/// Parsed JSONL snapshot with deterministic message-ID dedupe.
#[derive(Debug)]
struct Snapshot {
    session: StoredSession,
    messages: Vec<StoredMessage>,
    index_by_id: HashMap<String, usize>,
}

/// Import a JSONL snapshot produced by [`export_bounded`].
///
/// Conflict policy: LWW by `session.updated_at`. A newer revision replaces
/// the local snapshot atomically; an identical equal-revision snapshot is a
/// no-op; an older or divergent equal-revision snapshot is rejected and the
/// local session stays canonical.
pub fn import_jsonl(db: &Database, jsonl: &str) -> Result<ImportOutcome> {
    import_jsonl_checked(db, jsonl, |_| Ok(())).map(|(_, outcome)| outcome)
}

/// Import under the caller's admission gate, returning the parsed session identity.
///
/// Check permission before taking the SQLite lock: a finishing turn can hold its
/// state lock while writing its final message. Only a mutation requires permission;
/// older, duplicate and conflicting snapshots still report the canonical revision.
pub fn import_jsonl_checked(
    db: &Database,
    jsonl: &str,
    check: impl FnOnce(&str) -> Result<()>,
) -> Result<(String, ImportOutcome)> {
    let snapshot = parse_snapshot(jsonl)?;
    let permission = check(&snapshot.session.id);
    let outcome = import_inner(db, &snapshot, permission)?;
    Ok((snapshot.session.id, outcome))
}

/// Parse and normalize JSONL, deduplicating repeated message IDs.
///
/// If multiple lines have the same message ID, the last occurrence wins
/// (matching TS `new Map(entries)` semantics), preserving first-seen order.
fn parse_snapshot(jsonl: &str) -> Result<Snapshot> {
    let mut lines = jsonl.lines().filter(|line| !line.trim().is_empty());
    let header_line = lines.next().context("missing session header")?;
    let header: serde_json::Value =
        serde_json::from_str(header_line).context("invalid session header")?;
    if header.get("type").and_then(|v| v.as_str()) != Some("session") {
        anyhow::bail!("first line must be a session header");
    }
    let session: StoredSession = serde_json::from_value(
        header
            .get("session")
            .cloned()
            .context("missing session header body")?,
    )
    .context("invalid session header body")?;

    let mut messages = Vec::new();
    let mut index_by_id: HashMap<String, usize> = HashMap::new();
    for line in lines {
        let value: serde_json::Value =
            serde_json::from_str(line).context("invalid message line")?;
        if value.get("type").and_then(|v| v.as_str()) != Some("message") {
            anyhow::bail!("expected message line");
        }
        let message: StoredMessage = serde_json::from_value(
            value
                .get("message")
                .cloned()
                .context("missing message body")?,
        )
        .context("invalid message body")?;
        if message.session_id != session.id {
            anyhow::bail!("message session_id does not match header session");
        }
        if let Some(&idx) = index_by_id.get(&message.id) {
            messages[idx] = message;
        } else {
            index_by_id.insert(message.id.clone(), messages.len());
            messages.push(message);
        }
    }

    Ok(Snapshot {
        session,
        messages,
        index_by_id,
    })
}

fn import_inner(
    db: &Database,
    snapshot: &Snapshot,
    permission: Result<()>,
) -> Result<ImportOutcome> {
    let session = &snapshot.session;

    db.with_connection(|conn| {
        let tx = rusqlite::Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;

        // Read existing session row for LWW comparison.
        let existing: Option<StoredSession> = tx
            .query_row(
                "select id, title, created_at, updated_at, metadata from sessions where id = ?1",
                params![session.id],
                |row| {
                    let metadata_str: String = row.get(4)?;
                    Ok(StoredSession {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        created_at: row.get(2)?,
                        updated_at: row.get(3)?,
                        metadata: metadata_from_row(&metadata_str, "session", 4)?,
                    })
                },
            )
            .optional()?;

        let Some(existing) = existing else {
            permission?;
            tx.execute(
                "insert into sessions (id, title, created_at, updated_at, metadata) values (?1, ?2, ?3, ?4, ?5)",
                params![
                    session.id,
                    session.title,
                    session.created_at,
                    session.updated_at,
                    serde_json::to_string(&session.metadata)?,
                ],
            )?;
            insert_messages(&tx, &snapshot.messages)?;
            tx.commit()?;
            return Ok(ImportOutcome {
                status: ImportStatus::Applied,
                revision: session.updated_at,
            });
        };

        if session.updated_at < existing.updated_at {
            return Ok(ImportOutcome {
                status: ImportStatus::Older,
                revision: existing.updated_at,
            });
        }

        if session.updated_at == existing.updated_at {
            // Content equality ignores JSON object key order: semantically
            // identical metadata must not be reported as a conflict.
            let existing_messages = load_messages(&tx, &session.id)?;
            if snapshots_equal(snapshot, &existing, &existing_messages) {
                return Ok(ImportOutcome {
                    status: ImportStatus::Duplicate,
                    revision: existing.updated_at,
                });
            }
            return Ok(ImportOutcome {
                status: ImportStatus::Conflict,
                revision: existing.updated_at,
            });
        }

        permission?;
        // Newer revision: guarded update on observed updated_at.
        let changed = tx.execute(
            "update sessions set title = ?1, created_at = ?2, updated_at = ?3, metadata = ?4 \
             where id = ?5 and updated_at = ?6",
            params![
                session.title,
                session.created_at,
                session.updated_at,
                serde_json::to_string(&session.metadata)?,
                session.id,
                existing.updated_at,
            ],
        )?;
        if changed == 0 {
            anyhow::bail!("concurrent session modification detected");
        }

        tx.execute(
            "delete from messages where session_id = ?1",
            params![session.id],
        )?;
        insert_messages(&tx, &snapshot.messages)?;
        tx.commit()?;

        Ok(ImportOutcome {
            status: ImportStatus::Applied,
            revision: session.updated_at,
        })
    })
}

fn insert_messages(tx: &rusqlite::Transaction<'_>, messages: &[StoredMessage]) -> Result<()> {
    for message in messages {
        tx.execute(
            "insert into messages (id, session_id, role, content, created_at, metadata) values (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                message.id,
                message.session_id,
                message.role,
                message.content,
                message.created_at,
                serde_json::to_string(&message.metadata)?,
            ],
        )?;
    }
    Ok(())
}

fn load_messages(tx: &rusqlite::Transaction<'_>, session_id: &str) -> Result<Vec<StoredMessage>> {
    let mut stmt = tx.prepare(
        "select id, session_id, role, content, created_at, metadata \
         from messages where session_id = ?1 order by created_at asc, rowid asc",
    )?;
    let rows = stmt.query_map(params![session_id], |row| {
        let metadata_str: String = row.get(5)?;
        Ok(StoredMessage {
            id: row.get(0)?,
            session_id: row.get(1)?,
            role: row.get(2)?,
            content: row.get(3)?,
            created_at: row.get(4)?,
            metadata: metadata_from_row(&metadata_str, "message", 5)?,
        })
    })?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row?);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_store::{MessageRepo, SessionRepo};
    use tempfile::tempdir;

    fn export_complete(db: &Database, session_id: &str) -> String {
        match export_bounded(db, session_id).expect("export") {
            ExportOutcome::Complete(jsonl) => jsonl,
            ExportOutcome::TooLarge { bytes } => {
                panic!("export too large: {EXPORT_TOO_LARGE} (at least {bytes} bytes)")
            }
        }
    }

    #[test]
    fn held_session_refuses_writes_without_hiding_duplicate_conflict_or_older() {
        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("held.sqlite")).unwrap();
        let original = r#"{"type":"session","session":{"id":"held","title":"local","created_at":1,"updated_at":7,"metadata":{}}}"#;
        import_jsonl(&db, original).unwrap();
        let local = export_complete(&db, "held");
        let blocked = |id: &str| {
            assert_eq!(id, "held");
            anyhow::bail!("busy")
        };
        for (input, status) in [
            (original.to_owned(), ImportStatus::Duplicate),
            (original.replace("local", "other"), ImportStatus::Conflict),
            (original.replace(":7", ":6"), ImportStatus::Older),
        ] {
            let (_, result) = import_jsonl_checked(&db, &input, blocked).unwrap();
            assert_eq!(
                result,
                ImportOutcome {
                    status,
                    revision: 7
                }
            );
        }
        let newer = original.replace(":7", ":8");
        assert_eq!(
            import_jsonl_checked(&db, &newer, blocked)
                .unwrap_err()
                .to_string(),
            "busy"
        );
        assert_eq!(export_complete(&db, "held"), local);
        let (id, result) = import_jsonl_checked(&db, &newer, |_| Ok(())).unwrap();
        assert_eq!(id, "held");
        assert_eq!(
            result,
            ImportOutcome {
                status: ImportStatus::Applied,
                revision: 8
            }
        );
        assert_eq!(export_complete(&db, &id), format!("{newer}\n"));
    }

    #[test]
    fn export_stops_on_escaped_overflow_before_decoding_later_rows() {
        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("bounded.sqlite")).unwrap();
        SessionRepo::new(db.clone()).create("s", "bounded").unwrap();
        db.with_connection(|conn| {
            conn.execute(
                "insert into messages (id, session_id, role, content, created_at)
                          values ('big', 's', 'user', ?1, 1)",
                ["\0".repeat(EXPORT_MAX_BYTES / 6 + 1)],
            )?;
            // Not UTF-8. Eagerly reading a page would return a decode error.
            conn.execute_batch(
                "insert into messages (id, session_id, role, content, created_at)
                                values ('later', 's', 'user', cast(x'ff' as text), 2);",
            )?;
            Ok(())
        })
        .unwrap();
        assert!(matches!(export_bounded(&db, "s").unwrap(),
            ExportOutcome::TooLarge { bytes } if bytes > EXPORT_MAX_BYTES as u64));
    }

    #[test]
    fn export_bounded_completes_when_escaped_newline_lands_exactly_on_byte_limit() {
        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("exact.sqlite")).unwrap();
        SessionRepo::new(db.clone()).create("s", "exact").unwrap();
        let set_content = |content: &str| {
            db.with_connection(|conn| {
                conn.execute(
                    "insert into messages (id, session_id, role, content, created_at)
                     values ('m1', 's', 'user', ?1, 1)
                     on conflict(id) do update set content = excluded.content",
                    [content],
                )?;
                Ok(())
            })
            .unwrap();
        };
        set_content("\n\u{8336}");
        let small = match export_bounded(&db, "s").unwrap() {
            ExportOutcome::Complete(jsonl) => jsonl,
            ExportOutcome::TooLarge { bytes } => panic!("unexpected TooLarge: {bytes}"),
        };
        // Pad with plain bytes so the complete JSONL (escaped `\n` plus
        // U+8336, session header, and trailing line newline) reaches exactly
        // EXPORT_MAX_BYTES.
        let pad = EXPORT_MAX_BYTES - small.len();
        set_content(&format!("{}\n\u{8336}", "a".repeat(pad)));
        let exact = match export_bounded(&db, "s").unwrap() {
            ExportOutcome::Complete(jsonl) => jsonl,
            ExportOutcome::TooLarge { bytes } => panic!("exact-limit export too large: {bytes}"),
        };
        assert_eq!(exact.len(), EXPORT_MAX_BYTES);
        assert!(exact.contains("\\n\u{8336}\""));
        assert!(exact.ends_with('\n'));

        // One additional byte pushes the same escaped-newline content over.
        set_content(&format!("{}\n\u{8336}", "a".repeat(pad + 1)));
        assert!(matches!(export_bounded(&db, "s").unwrap(),
            ExportOutcome::TooLarge { bytes } if bytes > EXPORT_MAX_BYTES as u64));
    }

    #[test]
    fn export_bounded_emits_session_header_then_messages() {
        let dir = tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("export.sqlite")).expect("open db");
        let sessions = SessionRepo::new(db.clone());
        sessions.create("s1", "Export me").expect("create session");
        let messages = MessageRepo::new(db.clone());
        messages
            .insert(&anima_store::StoredMessage {
                id: "m1".to_string(),
                session_id: "s1".to_string(),
                role: "user".to_string(),
                content: "hello".to_string(),
                created_at: 10,
                metadata: serde_json::json!({}),
            })
            .expect("insert m1");
        messages
            .insert(&anima_store::StoredMessage {
                id: "m2".to_string(),
                session_id: "s1".to_string(),
                role: "assistant".to_string(),
                content: "hi there".to_string(),
                created_at: 20,
                metadata: serde_json::json!({"finishReason": "stop"}),
            })
            .expect("insert m2");

        let jsonl = export_complete(&db, "s1");
        let lines: Vec<&str> = jsonl.lines().collect();
        assert_eq!(lines.len(), 3);

        let header: serde_json::Value = serde_json::from_str(lines[0]).expect("header parses");
        assert_eq!(header["type"], "session");
        assert_eq!(header["session"]["id"], "s1");
        assert_eq!(header["session"]["title"], "Export me");

        let first: serde_json::Value = serde_json::from_str(lines[1]).expect("message parses");
        assert_eq!(first["type"], "message");
        assert_eq!(first["message"]["role"], "user");
        assert_eq!(first["message"]["content"], "hello");

        let second: serde_json::Value = serde_json::from_str(lines[2]).expect("message parses");
        assert_eq!(second["message"]["role"], "assistant");
        assert_eq!(second["message"]["id"], "m2");

        assert!(jsonl.ends_with('\n'));
    }

    #[test]
    fn export_bounded_errors_for_missing_session() {
        let dir = tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("export.sqlite")).expect("open db");
        let err = export_bounded(&db, "nope").expect_err("missing session must error");
        assert!(format!("{err:#}").contains("nope"));
    }

    #[test]
    fn import_jsonl_round_trip_duplicate_older_and_newer() {
        let dir = tempdir().expect("tempdir");
        let source = Database::open(&dir.path().join("source.sqlite")).expect("source db");
        MessageRepo::new(source.clone())
            .insert_with_session(
                "Snapshot",
                &StoredMessage {
                    id: "m1".to_string(),
                    session_id: "s1".to_string(),
                    role: "user".to_string(),
                    content: "hello".to_string(),
                    created_at: 10,
                    metadata: serde_json::json!({}),
                },
            )
            .expect("insert source message");
        let snapshot = export_complete(&source, "s1");

        let dest = Database::open(&dir.path().join("dest.sqlite")).expect("dest db");
        let imported = import_jsonl(&dest, &snapshot).expect("import new session");
        assert_eq!(imported.status, ImportStatus::Applied);
        assert_eq!(export_complete(&dest, "s1"), snapshot);

        let duplicate = import_jsonl(&dest, &snapshot).expect("duplicate import");
        assert_eq!(duplicate.status, ImportStatus::Duplicate);

        let older = format!(
            "{}\n",
            serde_json::json!({
                "type": "session",
                "session": {
                    "id": "s1",
                    "title": "Older",
                    "created_at": 5,
                    "updated_at": 5,
                    "metadata": {},
                },
            })
        );
        let older = import_jsonl(&dest, &older).expect("older import");
        assert_eq!(older.status, ImportStatus::Older);
        assert_eq!(
            SessionRepo::new(dest.clone())
                .get("s1")
                .unwrap()
                .unwrap()
                .title,
            "Snapshot"
        );

        let newer = format!(
            "{}\n{}",
            serde_json::json!({
                "type": "session",
                "session": {
                    "id": "s1",
                    "title": "Newer",
                    "created_at": 10,
                    "updated_at": 20,
                    "metadata": {},
                },
            }),
            serde_json::json!({
                "type": "message",
                "message": {
                    "id": "m2",
                    "session_id": "s1",
                    "role": "assistant",
                    "content": "new content",
                    "created_at": 20,
                    "metadata": {},
                },
            }),
        );
        let newer = import_jsonl(&dest, &newer).expect("newer import");
        assert_eq!(newer.status, ImportStatus::Applied);
        assert_eq!(newer.revision, 20);
        assert_eq!(
            SessionRepo::new(dest.clone())
                .get("s1")
                .unwrap()
                .unwrap()
                .title,
            "Newer"
        );
        assert_eq!(
            MessageRepo::new(dest)
                .list("s1")
                .unwrap()
                .iter()
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>(),
            vec!["new content"]
        );
    }

    fn session_jsonl(session_id: &str, revision: i64, ids: &[&str]) -> String {
        let header = serde_json::json!({
            "type": "session",
            "session": {
                "id": session_id, "title": format!("Revision {revision}"),
                "created_at": 1, "updated_at": revision, "metadata": {"revision": revision},
            },
        });
        let mut jsonl = format!("{header}\n");
        for id in ids {
            let line = serde_json::json!({
                "type": "message",
                "message": {
                    "id": id, "session_id": session_id, "role": "user", "content": id,
                    "created_at": 1, "metadata": {"source": session_id},
                },
            });
            jsonl.push_str(&line.to_string());
            jsonl.push('\n');
        }
        jsonl
    }

    fn assert_collision_and_retry(db: &Database, original: Option<&str>) {
        import_jsonl(db, &session_jsonl("owner", 10, &["taken"])).unwrap();
        let owner = export_complete(db, "owner");
        let collision = session_jsonl("target", 20, &["first", "second", "taken"]);
        let err = import_jsonl(db, &collision).expect_err("message ID belongs to owner");
        assert_eq!(
            err.downcast_ref::<rusqlite::Error>()
                .and_then(rusqlite::Error::sqlite_error_code),
            Some(rusqlite::ErrorCode::ConstraintViolation)
        );
        assert_eq!(export_complete(db, "owner"), owner);
        if let Some(before) = original {
            assert_eq!(export_complete(db, "target"), before);
        } else {
            assert!(SessionRepo::new(db.clone())
                .get("target")
                .unwrap()
                .is_none());
            assert!(MessageRepo::new(db.clone())
                .list("target")
                .unwrap()
                .is_empty());
        }

        let retry = session_jsonl("target", 20, &["first", "second", "third"]);
        let result = import_jsonl(db, &retry).expect("retry with available ID");
        assert_eq!(result.status, ImportStatus::Applied);
        assert_eq!(result.revision, 20);
        let messages = MessageRepo::new(db.clone()).list("target").unwrap();
        assert!(messages
            .iter()
            .map(|message| message.id.as_str())
            .eq(["first", "second", "third"]));
        assert_eq!(
            import_jsonl(db, &retry).unwrap().status,
            ImportStatus::Duplicate
        );
        assert_eq!(export_complete(db, "owner"), owner);
    }

    #[test]
    fn import_jsonl_newer_collision_rolls_back_update_delete_and_inserts() {
        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("replace.sqlite")).unwrap();
        import_jsonl(&db, &session_jsonl("target", 10, &["old1", "old2"])).unwrap();
        let original = export_complete(&db, "target");
        assert_collision_and_retry(&db, Some(&original));
    }

    #[test]
    fn import_jsonl_new_session_collision_rolls_back_header_and_inserts() {
        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("create.sqlite")).unwrap();
        assert_collision_and_retry(&db, None);
    }

    #[test]
    fn import_jsonl_reversed_equal_revision_detects_late_metadata_conflict() {
        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("reversed.sqlite")).unwrap();
        let seed = session_jsonl("s1", 10, &["a", "b", "c", "d", "e"]);
        import_jsonl(&db, &seed).unwrap();
        let original = export_complete(&db, "s1");
        let mut lines: Vec<_> = original.lines().collect();
        lines[1..].reverse();
        let reversed = lines.join("\n");
        assert_eq!(
            import_jsonl(&db, &reversed).unwrap().status,
            ImportStatus::Duplicate
        );
        assert_eq!(export_complete(&db, "s1"), original);

        let mut late: serde_json::Value = serde_json::from_str(lines[4]).unwrap();
        late["message"]["metadata"]["source"] = serde_json::json!("changed");
        let changed = late.to_string();
        lines[4] = &changed;
        let conflict = import_jsonl(&db, &lines.join("\n")).unwrap();
        assert_eq!(conflict.status, ImportStatus::Conflict);
        assert_eq!(conflict.revision, 10);
        assert_eq!(export_complete(&db, "s1"), original);
    }

    #[test]
    fn import_jsonl_equal_revision_divergent_snapshot_is_conflict() {
        let dir = tempdir().expect("tempdir");
        let source = Database::open(&dir.path().join("source.sqlite")).expect("source db");
        MessageRepo::new(source.clone())
            .insert_with_session(
                "Snapshot",
                &StoredMessage {
                    id: "m1".to_string(),
                    session_id: "s1".to_string(),
                    role: "user".to_string(),
                    content: "hello".to_string(),
                    created_at: 10,
                    metadata: serde_json::json!({}),
                },
            )
            .expect("insert source message");
        let snapshot = export_complete(&source, "s1");

        let dest = Database::open(&dir.path().join("dest.sqlite")).expect("dest db");
        import_jsonl(&dest, &snapshot).expect("seed dest");

        let divergent = snapshot.replace("hello", "divergent");
        let conflict = import_jsonl(&dest, &divergent).expect("conflict import");
        assert_eq!(conflict.status, ImportStatus::Conflict);
        assert_eq!(export_complete(&dest, "s1"), snapshot);
    }

    #[test]
    fn import_jsonl_rejects_malformed_snapshot() {
        let dir = tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("bad.sqlite")).expect("db");
        let err = import_jsonl(&db, "not json\n").expect_err("malformed snapshot");
        assert!(format!("{err:#}").contains("invalid session header"));
    }

    #[test]
    fn import_jsonl_dedupes_repeated_message_ids() {
        let dir = tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("dedupe.sqlite")).expect("db");
        let snapshot = format!(
            "{}\n{}\n{}\n",
            serde_json::json!({
                "type": "session",
                "session": {
                    "id": "s1",
                    "title": "Dedupe",
                    "created_at": 10,
                    "updated_at": 20,
                    "metadata": {},
                },
            }),
            serde_json::json!({
                "type": "message",
                "message": {
                    "id": "m1",
                    "session_id": "s1",
                    "role": "user",
                    "content": "first",
                    "created_at": 10,
                    "metadata": {},
                },
            }),
            serde_json::json!({
                "type": "message",
                "message": {
                    "id": "m1",
                    "session_id": "s1",
                    "role": "user",
                    "content": "second",
                    "created_at": 10,
                    "metadata": {},
                },
            }),
        );
        let result = import_jsonl(&db, &snapshot).expect("import dedupes");
        assert_eq!(result.status, ImportStatus::Applied);

        let messages = MessageRepo::new(db).list("s1").expect("list messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "second", "last occurrence wins");
    }

    #[test]
    fn import_jsonl_equal_revision_repeated_id_last_wins_status() {
        let dir = tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("repeated.sqlite")).expect("db");
        import_jsonl(&db, &session_jsonl("s1", 10, &["m1"])).expect("seed");
        let original = export_complete(&db, "s1");
        let mut lines = original.lines();
        let header = lines.next().unwrap();
        let canonical = lines.next().unwrap();
        let mut divergent_value: serde_json::Value = serde_json::from_str(canonical).unwrap();
        divergent_value["message"]["content"] = serde_json::json!("divergent");
        let divergent = divergent_value.to_string();
        let canonical_last = format!("{header}\n{divergent}\n{canonical}\n");
        let divergent_last = format!("{header}\n{canonical}\n{divergent}\n");
        for (replay, status) in [
            (&canonical_last, ImportStatus::Duplicate),
            (&divergent_last, ImportStatus::Conflict),
            (&canonical_last, ImportStatus::Duplicate),
        ] {
            let result = import_jsonl(&db, replay).expect("equal-revision replay");
            assert_eq!(result.status, status);
            assert_eq!(result.revision, 10);
            assert_eq!(export_complete(&db, "s1"), original);
        }
    }

    #[test]
    fn import_jsonl_detects_reformatted_identical_snapshot() {
        let dir = tempdir().expect("tempdir");
        let source = Database::open(&dir.path().join("source.sqlite")).expect("source db");
        SessionRepo::new(source.clone())
            .create("s1", "Reformatted")
            .expect("create session");
        MessageRepo::new(source.clone())
            .insert(&StoredMessage {
                id: "m1".to_string(),
                session_id: "s1".to_string(),
                role: "user".to_string(),
                content: "test".to_string(),
                created_at: 10,
                metadata: serde_json::json!({}),
            })
            .expect("insert");
        let snapshot = export_complete(&source, "s1");

        let dest = Database::open(&dir.path().join("dest.sqlite")).expect("dest db");
        import_jsonl(&dest, &snapshot).expect("seed dest");

        // Reformat: add extra whitespace and rewrap header.
        let lines: Vec<&str> = snapshot.lines().collect();
        let header: serde_json::Value = serde_json::from_str(lines[0]).expect("parse header");
        let message: serde_json::Value = serde_json::from_str(lines[1]).expect("parse message");
        let reformatted = format!(
            "{}\n{}\n",
            serde_json::to_string(&header).expect("pretty header"),
            serde_json::to_string(&message).expect("pretty message"),
        );
        let result = import_jsonl(&dest, &reformatted).expect("import reformatted");
        assert_eq!(
            result.status,
            ImportStatus::Duplicate,
            "reformatted but content-identical snapshot should be duplicate, not conflict"
        );
    }

    #[test]
    fn import_jsonl_persists_across_reopen() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("persist.sqlite");
        let snapshot = {
            let source = Database::open(&dir.path().join("source.sqlite")).expect("source");
            SessionRepo::new(source.clone())
                .create("s1", "Persist")
                .expect("create");
            MessageRepo::new(source.clone())
                .insert(&StoredMessage {
                    id: "m1".to_string(),
                    session_id: "s1".to_string(),
                    role: "user".to_string(),
                    content: "durable".to_string(),
                    created_at: 10,
                    metadata: serde_json::json!({}),
                })
                .expect("insert");
            export_complete(&source, "s1")
        };

        {
            let db = Database::open(&path).expect("open db");
            import_jsonl(&db, &snapshot).expect("import");
        }

        let reopened = Database::open(&path).expect("reopen db");
        let sessions = SessionRepo::new(reopened.clone());
        assert_eq!(sessions.list().expect("list").len(), 1);

        let messages = MessageRepo::new(reopened)
            .list("s1")
            .expect("list messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "durable");
    }

    #[test]
    fn import_jsonl_ignores_message_order() {
        let dir = tempdir().expect("tempdir");
        let source = Database::open(&dir.path().join("source.sqlite")).expect("source db");
        SessionRepo::new(source.clone())
            .create("s1", "Order")
            .expect("create");
        let messages = MessageRepo::new(source.clone());
        for (id, created_at) in [("m1", 10), ("m2", 20)] {
            messages
                .insert(&StoredMessage {
                    id: id.to_string(),
                    session_id: "s1".to_string(),
                    role: "user".to_string(),
                    content: id.to_string(),
                    created_at,
                    metadata: serde_json::json!({}),
                })
                .expect("insert");
        }
        let snapshot = export_complete(&source, "s1");

        let dest = Database::open(&dir.path().join("dest.sqlite")).expect("dest db");
        import_jsonl(&dest, &snapshot).expect("seed dest");

        let mut lines: Vec<&str> = snapshot.lines().collect();
        lines.swap(1, 2);
        let reversed = format!("{}\n", lines.join("\n"));
        let result = import_jsonl(&dest, &reversed).expect("reordered import");
        assert_eq!(
            result.status,
            ImportStatus::Duplicate,
            "message order should not affect content equality"
        );
    }

    #[test]
    fn import_jsonl_rejects_corrupt_stored_metadata() {
        let dir = tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("corrupt-stored.sqlite")).expect("db");
        db.with_connection(|conn| {
            conn.execute(
                "insert into sessions (id, title, created_at, updated_at, metadata) \
                 values ('s1', 'Corrupt', 10, 20, ?1)",
                params!["{not json"],
            )?;
            conn.execute(
                "insert into messages (id, session_id, role, content, created_at, metadata) \
                 values ('m1', 's1', 'user', 'hello', 10, ?1)",
                params!["{not json"],
            )?;
            Ok(())
        })
        .expect("seed corrupt rows");

        let snapshot = format!(
            "{}\n{}\n",
            serde_json::json!({
                "type": "session",
                "session": {
                    "id": "s1",
                    "title": "Corrupt",
                    "created_at": 10,
                    "updated_at": 20,
                    "metadata": {},
                },
            }),
            serde_json::json!({
                "type": "message",
                "message": {
                    "id": "m1",
                    "session_id": "s1",
                    "role": "user",
                    "content": "hello",
                    "created_at": 10,
                    "metadata": {},
                },
            })
        );
        let err = import_jsonl(&db, &snapshot).expect_err("corrupt local session metadata");
        assert!(
            format!("{err:#}").contains("invalid session metadata"),
            "unexpected error: {err:#}"
        );
    }

    #[test]
    fn import_jsonl_ignores_metadata_object_key_order() {
        let dir = tempdir().expect("tempdir");
        let source = Database::open(&dir.path().join("source.sqlite")).expect("source db");
        SessionRepo::new(source.clone())
            .create("s1", "Key order")
            .expect("create");
        MessageRepo::new(source.clone())
            .insert(&StoredMessage {
                id: "m1".to_string(),
                session_id: "s1".to_string(),
                role: "user".to_string(),
                content: "hello".to_string(),
                created_at: 10,
                metadata: serde_json::json!({"a": 1, "b": {"x": true, "y": [1, 2]}}),
            })
            .expect("insert");
        let snapshot = export_complete(&source, "s1");

        let dest = Database::open(&dir.path().join("dest.sqlite")).expect("dest db");
        import_jsonl(&dest, &snapshot).expect("seed dest");

        let reordered = snapshot.replace(
            r#"{"a":1,"b":{"x":true,"y":[1,2]}}"#,
            r#"{"b":{"y":[1,2],"x":true},"a":1}"#,
        );
        let result = import_jsonl(&dest, &reordered).expect("reordered import");
        assert_eq!(
            result.status,
            ImportStatus::Duplicate,
            "reordered metadata keys should not cause a conflict"
        );
    }

    #[test]
    fn unicode_multiline_session_roundtrip() {
        let dir = tempdir().expect("tempdir");
        let source = Database::open(&dir.path().join("source.sqlite")).expect("source db");
        SessionRepo::new(source.clone())
            .create("s1", "Unicode")
            .expect("create session");
        let texts = ["雨\n茶", "café"];
        for (i, content) in texts.iter().enumerate() {
            MessageRepo::new(source.clone())
                .insert(&StoredMessage {
                    id: format!("m{}", i + 1),
                    session_id: "s1".to_string(),
                    role: "user".to_string(),
                    content: content.to_string(),
                    created_at: 10 * (i as i64 + 1),
                    metadata: serde_json::json!({}),
                })
                .expect("insert message");
        }
        let snapshot = export_complete(&source, "s1");

        let dest = Database::open(&dir.path().join("dest.sqlite")).expect("dest db");
        let result = import_jsonl(&dest, &snapshot).expect("import");
        assert_eq!(result.status, ImportStatus::Applied);

        let messages = MessageRepo::new(dest).list("s1").expect("list messages");
        assert!(messages.iter().map(|m| m.content.as_str()).eq(texts));
    }
}

#[cfg(test)]
mod tdd_w068_tests {
    use super::*;
    use anima_store::{MessageRepo, SessionRepo};
    use tempfile::tempdir;

    fn jsonl(session: serde_json::Value, msgs: &[serde_json::Value]) -> String {
        let mut s = format!(
            "{}\n",
            serde_json::json!({"type":"session","session":session})
        );
        for m in msgs {
            s.push_str(&format!(
                "{}\n",
                serde_json::json!({"type":"message","message":m})
            ));
        }
        s
    }
    fn sess(id: &str, rev: i64, title: &str) -> serde_json::Value {
        serde_json::json!({"id":id,"title":title,"created_at":1,"updated_at":rev,"metadata":{"b":2,"a":1}})
    }
    fn msg(id: &str, sid: &str, content: &str) -> serde_json::Value {
        serde_json::json!({"id":id,"session_id":sid,"role":"user","content":content,"created_at":1,"metadata":{}})
    }

    #[test]
    fn metadata_eq_ignores_key_order_but_not_values_or_array_order() {
        assert!(metadata_eq(
            &serde_json::json!({"a":1,"n":{"y":2,"x":1}}),
            &serde_json::json!({"n":{"x":1,"y":2},"a":1})
        ));
        assert!(!metadata_eq(
            &serde_json::json!({"a":1}),
            &serde_json::json!({"a":2})
        ));
        assert!(!metadata_eq(
            &serde_json::json!([1, 2]),
            &serde_json::json!([2, 1])
        ));
        assert!(metadata_eq(
            &serde_json::json!(null),
            &serde_json::json!(null)
        ));

        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("metadata.sqlite")).unwrap();
        let mut session = sess("s1", 10, "Metadata");
        session["metadata"] = serde_json::json!({"a":1,"n":{"x":1,"y":2}});
        let mut first = msg("m1", "s1", "first");
        first["metadata"] = serde_json::Value::Null;
        let mut second = msg("m2", "s1", "second");
        second["metadata"] = serde_json::json!([1, 2]);
        let original = jsonl(session, &[first, second]);
        assert_eq!(
            import_jsonl(&db, &original).unwrap().status,
            ImportStatus::Applied
        );
        let canonical = export_bounded(&db, "s1").unwrap();
        assert!(matches!(canonical, ExportOutcome::Complete(_)));

        // Reorder the serialized keys so the JSON builder cannot sort them back.
        let reordered = original.replace(
            r#"{"a":1,"n":{"x":1,"y":2}}"#,
            r#"{"n":{"y":2,"x":1},"a":1}"#,
        );
        assert_ne!(reordered, original);
        let changed = original.replace(r#""x":1"#, r#""x":2"#);
        let reversed = original.replace("[1,2]", "[2,1]");
        for (incoming, status) in [
            (&original, ImportStatus::Duplicate),
            (&reordered, ImportStatus::Duplicate),
            (&changed, ImportStatus::Conflict),
            (&reversed, ImportStatus::Conflict),
        ] {
            assert_eq!(
                import_jsonl(&db, incoming).unwrap(),
                ImportOutcome {
                    status,
                    revision: 10
                }
            );
            assert_eq!(export_bounded(&db, "s1").unwrap(), canonical);
        }
    }

    #[test]
    fn parse_snapshot_rejects_missing_and_mistyped_header() {
        assert!(parse_snapshot("")
            .unwrap_err()
            .to_string()
            .contains("missing session header"));
        assert!(parse_snapshot("   \n")
            .unwrap_err()
            .to_string()
            .contains("missing session header"));
        assert!(parse_snapshot("not-json\n")
            .unwrap_err()
            .to_string()
            .contains("invalid session header"));
        let wrong = format!("{}\n", serde_json::json!({"type":"message","message":{}}));
        assert!(parse_snapshot(&wrong)
            .unwrap_err()
            .to_string()
            .contains("first line must be a session header"));
        let no_body = format!("{}\n", serde_json::json!({"type":"session"}));
        assert!(parse_snapshot(&no_body)
            .unwrap_err()
            .to_string()
            .contains("missing session header body"));
    }

    #[test]
    fn parse_snapshot_rejects_bad_message_lines_and_session_mismatch() {
        let h = format!(
            "{}\n",
            serde_json::json!({"type":"session","session":sess("s1",1,"T")})
        );
        assert!(parse_snapshot(&format!("{h}oops\n"))
            .unwrap_err()
            .to_string()
            .contains("invalid message line"));
        let wrong_type = format!(
            "{h}{}\n",
            serde_json::json!({"type":"session","session":sess("s1",1,"T")})
        );
        assert!(parse_snapshot(&wrong_type)
            .unwrap_err()
            .to_string()
            .contains("expected message line"));
        let no_body = format!("{h}{}\n", serde_json::json!({"type":"message"}));
        assert!(parse_snapshot(&no_body)
            .unwrap_err()
            .to_string()
            .contains("missing message body"));
        let mismatch = jsonl(sess("s1", 1, "T"), &[msg("m1", "other", "hi")]);
        assert!(parse_snapshot(&mismatch)
            .unwrap_err()
            .to_string()
            .contains("message session_id does not match header session"));
    }

    #[test]
    fn parse_snapshot_dedupes_last_wins_first_seen_order_and_skips_blanks() {
        let s = format!(
            "\n{}\n\n{}\n{}\n",
            serde_json::json!({"type":"session","session":sess("s1",1,"T")}),
            serde_json::json!({"type":"message","message":msg("m1","s1","first")}),
            serde_json::json!({"type":"message","message":msg("m1","s1","last")})
        );
        let snap = parse_snapshot(&s).unwrap();
        assert_eq!(snap.messages.len(), 1);
        assert_eq!(snap.messages[0].content, "last");
        assert_eq!(snap.index_by_id.get("m1"), Some(&0));
    }

    #[test]
    fn import_outcome_conflict_keeps_canonical_and_status_strings() {
        assert_eq!(ImportStatus::Applied.as_str(), "applied");
        assert_eq!(ImportStatus::Duplicate.as_str(), "duplicate");
        assert_eq!(ImportStatus::Older.as_str(), "older");
        assert_eq!(ImportStatus::Conflict.as_str(), "conflict");
        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("c.sqlite")).unwrap();
        let first = import_jsonl(
            &db,
            &jsonl(sess("s1", 10, "Original"), &[msg("m1", "s1", "orig")]),
        )
        .unwrap();
        assert_eq!(
            first,
            ImportOutcome {
                status: ImportStatus::Applied,
                revision: 10
            }
        );
        let divergent = import_jsonl(
            &db,
            &jsonl(sess("s1", 10, "Changed"), &[msg("m1", "s1", "changed")]),
        )
        .unwrap();
        assert_eq!(
            divergent,
            ImportOutcome {
                status: ImportStatus::Conflict,
                revision: 10
            }
        );
        assert_eq!(
            SessionRepo::new(db.clone())
                .get("s1")
                .unwrap()
                .unwrap()
                .title,
            "Original"
        );
        assert_eq!(
            MessageRepo::new(db.clone()).list("s1").unwrap()[0].content,
            "orig"
        );
        // Same content, metadata keys reordered in source JSON text -> Duplicate not Conflict.
        let raw = "{\"type\":\"session\",\"session\":{\"id\":\"s1\",\"title\":\"Original\",\"created_at\":1,\"updated_at\":10,\"metadata\":{\"a\":1,\"b\":2}}}\n{\"type\":\"message\",\"message\":{\"id\":\"m1\",\"session_id\":\"s1\",\"role\":\"user\",\"content\":\"orig\",\"created_at\":1,\"metadata\":{}}}\n";
        let dup = import_jsonl(&db, raw).unwrap();
        assert_eq!(dup.status, ImportStatus::Duplicate);
        assert_eq!(dup.revision, 10);
    }

    #[test]
    fn export_bounded_too_large_by_content_and_missing_session() {
        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("big.sqlite")).unwrap();
        assert!(export_bounded(&db, "ghost")
            .unwrap_err()
            .to_string()
            .contains("ghost"));
        SessionRepo::new(db.clone()).create("s", "big").unwrap();
        MessageRepo::new(db.clone())
            .insert(&StoredMessage {
                id: "m1".into(),
                session_id: "s".into(),
                role: "user".into(),
                content: "x".repeat(EXPORT_MAX_BYTES + 1),
                created_at: 1,
                metadata: serde_json::json!({}),
            })
            .unwrap();
        match export_bounded(&db, "s").unwrap() {
            ExportOutcome::TooLarge { bytes } => {
                assert!(bytes > EXPORT_MAX_BYTES as u64, "{bytes}")
            }
            other => panic!("expected TooLarge, got {other:?}"),
        }
        assert_eq!(EXPORT_TOO_LARGE, "session export exceeds the 8 MiB limit");
    }

    #[test]
    fn import_jsonl_propagates_parse_errors_without_writing() {
        let dir = tempdir().unwrap();
        let db = Database::open(&dir.path().join("e.sqlite")).unwrap();
        let bad = jsonl(sess("s1", 1, "T"), &[msg("m1", "WRONG", "hi")]);
        assert!(import_jsonl(&db, &bad).is_err());
        assert!(SessionRepo::new(db).get("s1").unwrap().is_none());
    }
}
