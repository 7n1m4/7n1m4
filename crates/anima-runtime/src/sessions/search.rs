// SPDX-License-Identifier: MIT

//! Search the saved transcript, never the live draft, provider or attachment data.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rusqlite::{params, Connection};
use serde_json::Value;

use super::{valid_scope, PageSize, SessionError};
use crate::{display, RuntimeHandle};

const MAX_QUERY_CHARS: usize = 256;
const MAX_SESSION_ROWS: usize = 100_000;
const MAX_METADATA_BYTES: usize = 64 * 1024;
const MAX_ID_BYTES: usize = 4096;
const MAX_MESSAGE_ROWS: usize = 100_000;
const MAX_MESSAGE_BYTES: usize = 256 * 1024;
// Discovery and transcript reads have independent budgets. A foreign history
// cannot exhaust the bytes available to the selected character's messages.
const SCAN_BYTES: usize = 8 * 1024 * 1024;

/// One search lifetime. Use a fresh token for each request, even on a retry.
#[derive(Clone, Debug, Default)]
pub struct SessionSearchCancellation(Arc<AtomicBool>);

impl SessionSearchCancellation {
    /// Stop the blocking scan without interrupting other profile operations.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    fn check(&self) -> Result<(), SessionError> {
        if self.0.load(Ordering::Acquire) {
            Err(SessionError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// One conversation's newest matching message, as bounded plain text.
#[derive(Debug)]
pub struct SessionSearchHit {
    /// Exact stored identifier; titles are not unique.
    pub session_id: String,
    /// Whether the matched message was written by the user rather than the assistant.
    pub from_user: bool,
    /// Up to sixteen preceding characters, with an ellipsis for omitted text.
    pub before: String,
    /// The first literal match, preserving the source case and joining whitespace.
    pub matched: String,
    /// Up to eighty following characters, with an ellipsis for omitted text.
    pub after: String,
}

/// Message matches in conversation update order, newest first.
#[derive(Debug, Default)]
pub struct SessionSearch {
    /// At most one match per explicitly assigned conversation.
    pub hits: Vec<SessionSearchHit>,
    /// A scan, field or result limit was reached. Even an empty list may be incomplete.
    pub truncated: bool,
}

impl RuntimeHandle {
    /// Find saved user and assistant text across all universes for one assigned character.
    ///
    /// The query may contain up to 256 Unicode characters. Whitespace is joined,
    /// case is ignored and a blank query matches nothing. Check [`SessionSearch::truncated`]
    /// before reporting that no conversations match.
    pub async fn search_session_messages(
        &self,
        character_id: &str,
        query: &str,
        size: PageSize,
        cancellation: SessionSearchCancellation,
    ) -> Result<SessionSearch, SessionError> {
        cancellation.check()?;
        let character_id = character_id.trim();
        valid_scope(character_id)?;
        if query.chars().nth(MAX_QUERY_CHARS).is_some() {
            return Err(SessionError::InvalidQuery);
        }
        let character_id = character_id.to_owned();
        let mut normalized = String::new();
        collapse(query, &mut normalized);
        let needle = normalized.to_lowercase();
        self.read(move |services| {
            cancellation.check()?;
            let mut result = SessionSearch::default();
            if !needle.is_empty() {
                services.core.db.with_connection(|connection| {
                    let sessions = discover(connection, &character_id, &cancellation, &mut result)?;
                    search_histories(
                        connection,
                        sessions,
                        &character_id,
                        &needle,
                        size,
                        &cancellation,
                        &mut result,
                    )
                })?;
            }
            cancellation.check()?;
            Ok(result)
        })
        .await
    }
}

fn discover(
    connection: &Connection,
    character_id: &str,
    cancellation: &SessionSearchCancellation,
    result: &mut SessionSearch,
) -> anyhow::Result<Vec<(i64, i64)>> {
    cancellation.check()?;
    // No update-time index: walk the rowid index, then sort only the bounded
    // matching keys. Project a single top-level string; duplicate assignments
    // are ambiguous (SQLite and serde can choose different occurrences).
    let mut statement = connection.prepare(
        "select updated_at, rowid, octet_length(metadata),
                case when octet_length(metadata) <= ?1 then
                    case when json_valid(metadata) then
                        (select case when count(*) = 1 and max(type) = 'text' then max(atom) end
                         from json_each(s.metadata) where key = 'characterId')
                    end
                end
         from sessions s order by rowid desc limit ?2",
    )?;
    let mut rows = statement.query(params![MAX_METADATA_BYTES, MAX_SESSION_ROWS + 1])?;
    let mut remaining = SCAN_BYTES;
    let mut sessions = Vec::new();
    let mut scanned = 0;
    while let Some(row) = rows.next()? {
        cancellation.check()?;
        scanned += 1;
        let bytes: usize = row.get(2)?;
        if scanned > MAX_SESSION_ROWS {
            result.truncated = true;
            break;
        }
        if bytes > MAX_METADATA_BYTES {
            result.truncated = true;
            continue;
        }
        if bytes > remaining {
            result.truncated = true;
            break;
        }
        remaining -= bytes;
        if row
            .get_ref(3)?
            .as_str_or_null()?
            .is_some_and(|owner| owner.trim() == character_id)
        {
            sessions.push((row.get(0)?, row.get(1)?));
        }
    }
    cancellation.check()?;
    sessions.sort_unstable_by(|a, b| b.cmp(a));
    Ok(sessions)
}

// SQLite can accept JSON (e.g. an out-of-range exponent) that the session
// reader rejects. Recheck the bounded candidate with its canonical decoder;
// drop the parsed metadata before looking at any messages.
fn assigned_to(metadata: &str, character_id: &str) -> bool {
    serde_json::from_str::<Value>(metadata).is_ok_and(|value| {
        value
            .get("characterId")
            .and_then(Value::as_str)
            .map(str::trim)
            == Some(character_id)
    })
}

fn search_histories(
    connection: &Connection,
    sessions: Vec<(i64, i64)>,
    character_id: &str,
    needle: &str,
    size: PageSize,
    cancellation: &SessionSearchCancellation,
    result: &mut SessionSearch,
) -> anyhow::Result<()> {
    let mut candidates = connection.prepare(
        "select case when octet_length(id) <= ?2 then id end, metadata
         from sessions where rowid = ?1",
    )?;
    // Use idx_messages_session_created backwards, including rowid as the tie
    // breaker. Count every row, even roles whose text must never be read.
    let mut history = connection.prepare(
        "select rowid, case when octet_length(role) <= 9 then role end, octet_length(content)
         from messages where session_id = ?1 order by created_at desc, rowid desc",
    )?;
    let mut bodies = connection.prepare("select content from messages where rowid = ?1")?;
    let mut normalized = String::new();
    let mut remaining = SCAN_BYTES;
    let mut id_bytes = SCAN_BYTES;
    let mut scanned = 0;
    for (_, session_rowid) in sessions {
        cancellation.check()?;
        let mut rows = candidates.query(params![session_rowid, MAX_ID_BYTES])?;
        let row = rows.next()?.ok_or(SessionError::NotFound)?;
        let Some(id) = row.get_ref(0)?.as_str_or_null()? else {
            result.truncated = true;
            continue;
        };
        if id.len() > id_bytes {
            result.truncated = true;
            break;
        }
        id_bytes -= id.len();
        if id.trim().is_empty() || !assigned_to(row.get_ref(1)?.as_str()?, character_id) {
            continue;
        }
        let mut messages = history.query([id])?;
        while let Some(message) = messages.next()? {
            cancellation.check()?;
            scanned += 1;
            if scanned > MAX_MESSAGE_ROWS {
                result.truncated = true;
                return Ok(());
            }
            let from_user = match message.get_ref(1)?.as_str_or_null()? {
                Some("user") => true,
                Some("assistant") => false,
                _ => continue,
            };
            let bytes: usize = message.get(2)?;
            if bytes > MAX_MESSAGE_BYTES {
                result.truncated = true;
                continue;
            }
            if bytes > remaining {
                result.truncated = true;
                return Ok(());
            }
            remaining -= bytes;
            let mut body = bodies.query([message.get::<_, i64>(0)?])?;
            let raw = body
                .next()?
                .ok_or(SessionError::NotFound)?
                .get_ref(0)?
                .as_str()?;
            let source = if from_user {
                Cow::Borrowed(raw)
            } else {
                display::strip_markers(raw)
            };
            collapse(&source, &mut normalized);
            // Reuse the scratch buffer for ASCII misses. Restore case only for
            // returned hits; Unicode lowercasing may expand the source.
            let ascii = normalized.is_ascii();
            let found = if ascii {
                normalized.make_ascii_lowercase();
                normalized.find(needle)
            } else {
                normalized.to_lowercase().find(needle)
            };
            let Some(start) = found else {
                continue;
            };
            if result.hits.len() == size.get() {
                result.truncated = true;
                return Ok(());
            }
            if ascii {
                collapse(&source, &mut normalized);
            }
            result.hits.push(snippet(
                id,
                from_user,
                &normalized,
                start,
                start + needle.len(),
            ));
            break;
        }
    }
    Ok(())
}

pub(super) fn collapse(source: &str, target: &mut String) {
    target.clear();
    for word in source.split(|ch: char| ch.is_whitespace() || ch == '\u{feff}') {
        if !word.is_empty() {
            if !target.is_empty() {
                target.push(' ');
            }
            target.push_str(word);
        }
    }
}

fn snippet(id: &str, from_user: bool, text: &str, start: usize, end: usize) -> SessionSearchHit {
    // Lowercasing can change byte length or expand a scalar (e.g. İ). Project
    // both boundaries back to whole source characters, only on a hit.
    let mut left = 0;
    let mut right = 0;
    let mut offset = 0;
    for (index, ch) in text.char_indices() {
        if offset <= start {
            left = index;
        }
        offset += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
        if offset >= end {
            right = index + ch.len_utf8();
            break;
        }
    }
    let before = &text[..left];
    let after = &text[right..];
    SessionSearchHit {
        session_id: id.to_owned(),
        from_user,
        before: match before.char_indices().rev().nth(16) {
            Some((i, ch)) => format!("…{}", &before[i + ch.len_utf8()..]),
            None => before.to_owned(),
        },
        matched: text[left..right].to_owned(),
        after: match after.char_indices().nth(80) {
            Some((i, _)) => format!("{}…", &after[..i]),
            None => after.to_owned(),
        },
    }
}
