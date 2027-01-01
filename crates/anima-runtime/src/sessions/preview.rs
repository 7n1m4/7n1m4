// SPDX-License-Identifier: MIT

//! Bounded saved-message excerpts and last-activity time for picker rows.

use std::borrow::Cow;
use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use super::search::collapse;
use super::SessionError;
use crate::{display, RuntimeHandle};

// One picker refresh addresses at most this many conversations.
const MAX_SESSIONS: usize = 200;
// Newest rows inspected per conversation before giving up on an excerpt.
const MAX_MESSAGES: usize = 8;
// Longest session identifier accepted by one request.
const MAX_ID_BYTES: usize = 4096;
// Longest saved message content read for an excerpt.
const MAX_CONTENT_BYTES: usize = 32 * 1024;
// Longest saved metadata read for an assistant outcome check.
const MAX_METADATA_BYTES: usize = 64 * 1024;
// Excerpt length in Unicode characters, before any ellipsis.
const MAX_EXCERPT_CHARS: usize = 120;

/// Newest displayable saved message and activity time for one conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionPreview {
    /// Exact stored session identifier.
    pub id: String,
    /// Newest displayable saved text, or absent when none qualifies.
    pub excerpt: Option<String>,
    /// Last update time of the conversation, in Unix milliseconds.
    pub last_active: i64,
}

impl RuntimeHandle {
    /// Read bounded picker previews for explicitly named conversations.
    ///
    /// At most 200 identifiers are accepted, each nonblank and at most 4096
    /// bytes. Missing conversations are skipped. Only saved rows are read:
    /// the newest 8 messages per conversation, using an assistant row only
    /// after a complete turn outcome and after removing display markers.
    /// Whitespace is collapsed and excerpts stop at 120 characters.
    pub async fn session_previews(
        &self,
        session_ids: &[String],
    ) -> Result<Vec<SessionPreview>, SessionError> {
        if session_ids.len() > MAX_SESSIONS {
            return Err(SessionError::TooManySessions);
        }
        for id in session_ids {
            if id.trim().is_empty() || id.len() > MAX_ID_BYTES {
                return Err(SessionError::InvalidId);
            }
        }
        let ids = session_ids.to_vec();
        self.read(move |services| {
            services
                .core
                .db
                .with_connection(|connection| read_previews(connection, &ids))
                .map_err(Into::into)
        })
        .await
    }
}

fn read_previews(connection: &Connection, ids: &[String]) -> anyhow::Result<Vec<SessionPreview>> {
    let mut seen = HashSet::new();
    let mut previews = Vec::new();
    let mut session = connection.prepare(
        "select case when octet_length(id) <= ?2 then updated_at end from sessions where id = ?1",
    )?;
    let mut history = connection.prepare(
        "select case when role = 'user' or role = 'assistant' then role end,
                case when octet_length(content) <= ?2 then content end,
                case when octet_length(metadata) <= ?3 then metadata end
         from messages where session_id = ?1 order by created_at desc, rowid desc limit ?4",
    )?;
    for id in ids {
        if !seen.insert(id.as_str()) {
            continue;
        }
        // A missing or unreadable session is skipped, never failing the batch.
        let last_active = session
            .query_row(params![id, MAX_ID_BYTES], |row| {
                row.get::<_, Option<i64>>(0)
            })
            .optional()
            .ok()
            .flatten()
            .flatten();
        let Some(last_active) = last_active else {
            continue;
        };
        previews.push(SessionPreview {
            id: id.clone(),
            excerpt: newest_excerpt(&mut history, id),
            last_active,
        });
    }
    Ok(previews)
}

fn newest_excerpt(statement: &mut rusqlite::Statement<'_>, id: &str) -> Option<String> {
    let mut rows = statement
        .query(params![
            id,
            MAX_CONTENT_BYTES,
            MAX_METADATA_BYTES,
            MAX_MESSAGES
        ])
        .ok()?;
    while let Ok(Some(row)) = rows.next() {
        let text = |index: usize| {
            row.get_ref(index)
                .ok()
                .and_then(|value| value.as_str_or_null().ok().flatten().map(str::to_owned))
        };
        let (Some(role), Some(content), Some(metadata)) = (text(0), text(1), text(2)) else {
            continue;
        };
        let source: Cow<'_, str> = match role.as_str() {
            "user" => Cow::Borrowed(content.as_str()),
            "assistant" if complete_assistant(&metadata) => display::strip_markers(&content),
            _ => continue,
        };
        if let Some(excerpt) = excerpt(&source) {
            return Some(excerpt);
        }
    }
    None
}

// A cancelled, failed or still-pending assistant row is an incomplete prefix.
fn complete_assistant(metadata: &str) -> bool {
    match serde_json::from_str::<Value>(metadata) {
        Ok(value) => match value.get("turnOutcome") {
            None => true,
            Some(outcome) => outcome.as_str() == Some("complete"),
        },
        Err(_) => false,
    }
}

fn excerpt(source: &str) -> Option<String> {
    let mut normalized = String::new();
    collapse(source, &mut normalized);
    if normalized.is_empty() {
        return None;
    }
    if normalized.chars().count() > MAX_EXCERPT_CHARS {
        let mut short: String = normalized.chars().take(MAX_EXCERPT_CHARS).collect();
        short.truncate(short.trim_end().len());
        short.push('…');
        Some(short)
    } else {
        Some(normalized)
    }
}
