// SPDX-License-Identifier: MIT
//! Typed, profile-local session operations and bounded keyset history.
//!
//! Rows remain the store's authoritative types. Cursors are opaque positions,
//! bound to their originating runtime (and, for history, conversation); they
//! are not serialized transport objects. Manual snapshots belong to transfer.

use std::future::Future;
use std::sync::Weak;
use std::time::{SystemTime, UNIX_EPOCH};

use anima_store::{SessionRepo, StoredMessage, StoredSession};
use rusqlite::{Connection, OptionalExtension, Row};
use serde_json::{json, Value};

use crate::{AppEvent, RuntimeError, RuntimeHandle};

mod images;
mod preview;
mod search;

pub use preview::SessionPreview;
pub use search::{SessionSearch, SessionSearchCancellation, SessionSearchHit};

const CHAT_SETTINGS: &str = "settings/chat";

/// Maximum number of records materialized by one paged request.
pub const MAX_PAGE_SIZE: usize = 200;

/// A nonzero page size with a fixed upper bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageSize(usize);

impl PageSize {
    /// Accept a size in `1..=MAX_PAGE_SIZE`; reject unbounded requests.
    pub const fn new(size: usize) -> Option<Self> {
        if size == 0 || size > MAX_PAGE_SIZE {
            None
        } else {
            Some(Self(size))
        }
    }

    /// Return the maximum number of records in the page.
    pub const fn get(self) -> usize {
        self.0
    }
}

impl Default for PageSize {
    fn default() -> Self {
        Self(50)
    }
}

#[derive(Clone)]
struct CursorOrigin(Weak<crate::RuntimeOwner>);

impl std::fmt::Debug for CursorOrigin {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RuntimeProfile")
    }
}

/// Profile-local history watermark for one read of the conversation list.
#[derive(Clone, Debug)]
pub struct SessionsRevision {
    origin: CursorOrigin,
    epoch: u64,
}

/// The exact conversation and original title reviewed in a picker.
#[derive(Clone)]
pub struct SessionTitleTarget {
    id: String,
    original: ReviewedTitle,
}

#[derive(Clone)]
struct ReviewedTitle {
    revision: SessionsRevision,
    title: String,
    created_at: i64,
    character: Option<String>,
}

impl SessionTitleTarget {
    /// Stored identifier, including any surrounding whitespace.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Original stored title, before display fallbacks or editing.
    pub fn title(&self) -> &str {
        &self.original.title
    }
}

/// Position after the last session already returned, newest first.
#[derive(Clone, Debug)]
pub struct SessionCursor {
    origin: CursorOrigin,
    updated_at: i64,
    row_id: i64,
}

/// Position before the oldest message already returned for one conversation.
#[derive(Clone, Debug)]
pub struct HistoryCursor {
    origin: CursorOrigin,
    session_id: String,
    revision: u64,
    created_at: i64,
    row_id: i64,
}

/// A bounded set of stored sessions in descending update/insertion order.
#[derive(Debug)]
pub struct SessionPage {
    /// Authoritative stored rows, without a second session representation.
    pub sessions: Vec<StoredSession>,
    /// Position for older rows, absent when the collection is exhausted.
    pub next: Option<SessionCursor>,
}

/// A bounded suffix of stored history, in chronological display order.
#[derive(Debug)]
pub struct HistoryPage {
    /// Authoritative stored rows, with their original identities and metadata.
    pub messages: Vec<StoredMessage>,
    /// Position for earlier messages, absent when history is exhausted.
    pub next: Option<HistoryCursor>,
}

/// The exact portion of a source conversation to copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForkPoint {
    /// Copy the entire stored history.
    All,
    /// Copy this many messages from the start; zero creates an empty fork.
    Prefix(usize),
    /// Copy through this source message inclusively, including timestamp ties.
    ThroughMessage(String),
}

/// User-safe failure from a typed session action.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// Runtime lifetime, blocking worker, or storage failure.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    /// The requested session or source message does not exist in this profile.
    #[error("no such session or source message")]
    NotFound,
    /// The conversation or title no longer matches the reviewed row.
    #[error("The conversation changed. Review it before renaming.")]
    Changed,
    /// A session identifier was empty.
    #[error("session identifier is required")]
    InvalidId,
    /// A cursor belongs to another runtime or conversation.
    #[error("paging position belongs to another profile or conversation")]
    InvalidCursor,
    /// A scope identifier was empty or exceeded 128 Unicode characters.
    #[error("scope identifier must contain between 1 and 128 characters")]
    InvalidScope,
    /// The raw message query exceeds the supported length.
    #[error("Search for up to 256 characters at a time.")]
    InvalidQuery,
    /// The caller retired the message search before it completed.
    #[error("Conversation search cancelled.")]
    Cancelled,
    /// Metadata being edited is not an object.
    #[error("session metadata is not an object")]
    InvalidMetadata,
    /// Re-encoding an existing row could silently change an opaque number.
    #[error("Saved data contains a number that cannot be safely rewritten.")]
    UnsafeRewrite,
    /// An accepted turn still owns this conversation.
    #[error("retry deletion when the current turn has finished")]
    Busy,
    /// More than 200 session identifiers were requested in one call.
    #[error("Too many conversations requested at once.")]
    TooManySessions,
}

impl From<anyhow::Error> for SessionError {
    fn from(error: anyhow::Error) -> Self {
        match error.downcast::<Self>() {
            Ok(error) => error,
            Err(_) => Self::Runtime(RuntimeError::Store),
        }
    }
}

impl RuntimeHandle {
    /// Read all sessions, newest first. Use [`Self::sessions_page`] for a view.
    pub async fn sessions(&self) -> Result<Vec<StoredSession>, RuntimeError> {
        self.read(read_sessions).await
    }

    /// Read picker rows and their history watermark on the same side of any
    /// import, deletion or scrub. Keep the watermark with this list only.
    pub async fn sessions_with_revision(
        &self,
    ) -> Result<(Vec<StoredSession>, SessionsRevision), RuntimeError> {
        let origin = CursorOrigin(self.owner.clone());
        self.write(move |services| {
            let rows = read_sessions(services)?;
            let revision = SessionsRevision {
                origin,
                epoch: services.turns.history_epoch(),
            };
            Ok((rows, revision))
        })
        .await
    }

    /// Open an edit from a row and its [`Self::sessions_with_revision`] watermark.
    /// Never sample a new revision here: a replacement may already have committed
    /// while the old row is still on screen.
    pub fn session_title_target(
        &self,
        row: &StoredSession,
        revision: &SessionsRevision,
    ) -> Result<SessionTitleTarget, SessionError> {
        valid_id(&row.id)?;
        if !Weak::ptr_eq(&self.owner, &revision.origin.0) {
            return Err(SessionError::Changed);
        }
        Ok(SessionTitleTarget {
            id: row.id.clone(),
            original: ReviewedTitle {
                revision: revision.clone(),
                title: row.title.clone(),
                created_at: row.created_at,
                character: session_character(row).map(str::to_owned),
            },
        })
    }

    /// Get one stored session from this profile without changing selection.
    pub async fn session(&self, session_id: &str) -> Result<Option<StoredSession>, RuntimeError> {
        let session_id = session_id.to_owned();
        self.read(move |services| {
            valid_id(&session_id).map_err(|_| RuntimeError::Store)?;
            services
                .core
                .db
                .with_connection(|connection| load_session(connection, &session_id))
                .map_err(Into::into)
        })
        .await
    }

    /// Read complete chronological history. Use [`Self::history_page`] for a view.
    pub async fn history(&self, session_id: &str) -> Result<Vec<StoredMessage>, RuntimeError> {
        let session_id = session_id.to_owned();
        self.read(move |services| {
            valid_id(&session_id).map_err(|_| RuntimeError::Store)?;
            services.core.db.with_connection(|connection| {
                let mut statement = connection.prepare(
                    "select id, session_id, role, content, created_at, metadata from messages where session_id = ?1 order by created_at asc, rowid asc",
                )?;
                let rows = statement.query_map([&session_id], message_row)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
            }).map_err(Into::into)
        }).await
    }

    /// Read a bounded page of sessions in descending `(updated_at, rowid)` order.
    pub async fn sessions_page(
        &self,
        size: PageSize,
        after: Option<SessionCursor>,
    ) -> Result<SessionPage, SessionError> {
        let origin = CursorOrigin(self.owner.clone());
        self.read(move |services| {
            if after
                .as_ref()
                .is_some_and(|cursor| !Weak::ptr_eq(&origin.0, &cursor.origin.0))
            {
                return Err(SessionError::InvalidCursor);
            }
            let (at, row_id) = after.map_or((None, None), |cursor| {
                (Some(cursor.updated_at), Some(cursor.row_id))
            });
            services
                .core
                .db
                .with_connection(|connection| {
                    let mut statement = connection.prepare(
                        "select id, title, created_at, updated_at, metadata, rowid from sessions
                     where (?1 is null or updated_at < ?1 or (updated_at = ?1 and rowid < ?2))
                     order by updated_at desc, rowid desc limit ?3",
                    )?;
                    let mut rows = statement.query(anima_store::params![
                        at,
                        row_id,
                        (size.get() + 1) as i64
                    ])?;
                    let mut sessions = Vec::with_capacity(size.get());
                    let mut last = None;
                    let mut more = false;
                    while let Some(row) = rows.next()? {
                        if sessions.len() == size.get() {
                            more = true;
                            break;
                        }
                        let session = session_row(row)?;
                        last = Some((session.updated_at, row.get(5)?));
                        sessions.push(session);
                    }
                    let next = if more {
                        last.map(|(updated_at, row_id)| SessionCursor {
                            origin,
                            updated_at,
                            row_id,
                        })
                    } else {
                        None
                    };
                    Ok(SessionPage { sessions, next })
                })
                .map_err(Into::into)
        })
        .await
    }

    /// Read the newest messages before `before`, in chronological display order.
    ///
    /// One reverse keyset query reads at most `size + 1` rows, even for a long
    /// history. Equal timestamps use insertion rowids rather than message IDs.
    pub async fn history_page(
        &self,
        session_id: &str,
        size: PageSize,
        before: Option<HistoryCursor>,
    ) -> Result<HistoryPage, SessionError> {
        let session_id = session_id.to_owned();
        let origin = CursorOrigin(self.owner.clone());
        // The revision and SQLite rows must describe the same side of any
        // replacement. Import publishes the new revision under this gate.
        self.write(move |services| {
            valid_id(&session_id)?;
            let revision = services.turns.history_revision(&session_id);
            if before.as_ref().is_some_and(|cursor| {
                cursor.session_id != session_id || cursor.revision != revision || !Weak::ptr_eq(&origin.0, &cursor.origin.0)
            }) {
                return Err(SessionError::InvalidCursor);
            }
            let (at, row_id) = before.map_or((None, None), |cursor| (Some(cursor.created_at), Some(cursor.row_id)));
            services.core.db.with_connection(|connection| {
                let mut statement = connection.prepare(
                    "select id, session_id, role, content, created_at, metadata, rowid from messages
                     where session_id = ?1 and (?2 is null or created_at < ?2 or (created_at = ?2 and rowid < ?3))
                     order by created_at desc, rowid desc limit ?4",
                )?;
                let mut rows = statement.query(anima_store::params![session_id, at, row_id, (size.get() + 1) as i64])?;
                let mut messages = Vec::with_capacity(size.get());
                let mut last = None;
                let mut more = false;
                while let Some(row) = rows.next()? {
                    if messages.len() == size.get() {
                        more = true;
                        break;
                    }
                    let message = message_row(row)?;
                    last = Some((message.created_at, row.get(6)?));
                    messages.push(message);
                }
                let next = if more {
                    last.map(|(created_at, row_id)| HistoryCursor { origin, session_id, revision, created_at, row_id })
                } else {
                    None
                };
                messages.reverse();
                Ok(HistoryPage { messages, next })
            }).map_err(Into::into)
        }).await
    }

    /// Create an empty session through the shared core and publish its change.
    pub async fn create_session(&self, title: &str) -> Result<StoredSession, RuntimeError> {
        let title = session_title(title);
        self.write(move |services| {
            let session = services.core.create_session(&title)?;
            services.publish(AppEvent::SessionsChanged);
            Ok(session)
        })
        .await
    }

    /// Atomically create a session with its complete metadata object.
    ///
    /// Character/universe associations use the existing `characterId` and
    /// `universeId` keys; all other metadata is preserved as supplied.
    pub async fn create_session_with_metadata(
        &self,
        title: &str,
        metadata: Value,
    ) -> Result<StoredSession, SessionError> {
        let title = session_title(title);
        self.write(move |services| {
            let session = services
                .core
                .db
                .with_connection(|connection| insert_session(connection, title, metadata))?;
            services.publish(AppEvent::SessionsChanged);
            Ok(session)
        })
        .await
    }

    /// Prepare a first conversation for a pending send. If Stop won while
    /// waiting for the writer or database, return `None` without creating it.
    /// The same admission must accompany the subsequent send.
    pub async fn create_session_for_admission(
        &self,
        title: &str,
        metadata: Value,
        admission: &crate::chat::TurnAdmission,
    ) -> Result<Option<StoredSession>, SessionError> {
        let title = session_title(title);
        let admission = admission.clone();
        self.write(move |services| {
            let session = services.core.db.with_connection(|connection| {
                if admission.cancelled() {
                    return Ok(None);
                }
                insert_session(connection, title, metadata).map(Some)
            })?;
            if session.is_some() {
                services.publish(AppEvent::SessionsChanged);
            }
            Ok(session)
        })
        .await
    }

    /// Rename one session without rewriting its metadata, ID, or creation time.
    pub async fn rename_session(
        &self,
        session_id: &str,
        title: &str,
    ) -> Result<StoredSession, SessionError> {
        self.rename_session_inner(session_id.to_owned(), title, None)
            .await
    }

    /// Rename only the conversation reviewed in the picker, without activating it.
    /// A missing row returns [`SessionError::NotFound`]; a replacement, changed
    /// recipient or competing title edit returns [`SessionError::Changed`].
    pub async fn rename_session_if_unchanged(
        &self,
        target: SessionTitleTarget,
        title: &str,
    ) -> Result<StoredSession, SessionError> {
        if !Weak::ptr_eq(&self.owner, &target.original.revision.origin.0) {
            return Err(SessionError::Changed);
        }
        self.rename_session_inner(target.id, title, Some(target.original))
            .await
    }

    async fn rename_session_inner(
        &self,
        session_id: String,
        title: &str,
        original: Option<ReviewedTitle>,
    ) -> Result<StoredSession, SessionError> {
        let title = session_title(title);
        self.write(move |services| {
            valid_id(&session_id)?;
            // Only this ID's invalidations matter. Message appends can change
            // updated_at without invalidating the reviewed title.
            let replaced = original.as_ref().is_some_and(|source| {
                services.turns.history_revision(&session_id) > source.revision.epoch
            });
            let (session, changed) = services.core.db.with_connection(|connection| {
                let transaction = connection.unchecked_transaction()?;
                let mut session =
                    load_session(connection, &session_id)?.ok_or(SessionError::NotFound)?;
                if replaced
                    || original.is_some_and(|source| {
                        source.title != session.title
                            || source.created_at != session.created_at
                            || source.character.as_deref() != session_character(&session)
                    })
                {
                    return Err(SessionError::Changed.into());
                }
                let changed = update_title(connection, &mut session, title)?;
                transaction.commit()?;
                Ok((session, changed))
            })?;
            if changed {
                services.publish(AppEvent::SessionsChanged);
            }
            Ok(session)
        })
        .await
    }

    /// Delete one exact stored message from the reviewed history, without
    /// cancelling a turn. Imported message IDs may be empty or contain spaces.
    /// Returns the new history revision, or `None` for a stale or missing row.
    pub async fn delete_message(
        &self,
        session_id: &str,
        message_id: &str,
        expected_revision: u64,
    ) -> Result<Option<u64>, SessionError> {
        let session_id = session_id.to_owned();
        let message_id = message_id.to_owned();
        self.write(move |services| {
            valid_id(&session_id)?;
            if services.turns.history_revision(&session_id) != expected_revision {
                return Ok(None);
            }
            if services.turns.has_active(&session_id) {
                return Err(SessionError::Busy);
            }
            let deleted = services.core.db.with_connection(|connection| {
                let transaction = connection.unchecked_transaction()?;
                if transaction.execute(
                    "delete from messages where session_id = ?1 and id = ?2",
                    anima_store::params![session_id, message_id],
                )? == 0
                {
                    return Ok(false);
                }
                // JSONL compares updated_at, not the runtime history revision.
                // Guard the increment so SQLite cannot promote overflow to REAL.
                let touched = transaction.execute(
                    "update sessions set updated_at = max(created_at, updated_at + 1, ?2)
                     where id = ?1 and updated_at < ?3",
                    anima_store::params![session_id, now_ms()?, i64::MAX],
                )?;
                anyhow::ensure!(touched == 1, "session revision was not advanced");
                transaction.commit()?;
                Ok(true)
            })?;
            if !deleted {
                return Ok(None);
            }
            services.turns.invalidate_history(&session_id);
            let revision = services.turns.history_revision(&session_id);
            services.publish(AppEvent::SessionsChanged);
            Ok(Some(revision))
        })
        .await
    }

    /// Delete one session and its FK-cascaded messages, idempotently.
    ///
    /// An accepted turn is cancelled first and makes this return `Busy` until
    /// terminal. The write gate prevents admission from recreating a deleted
    /// session, without holding that gate while waiting for inference.
    pub async fn delete_session(&self, session_id: &str) -> Result<bool, SessionError> {
        let session_id = session_id.to_owned();
        self.write(move |services| {
            valid_id(&session_id)?;
            if services.turns.cancel_session(&session_id) {
                return Err(SessionError::Busy);
            }
            let deleted = SessionRepo::new(services.core.db.clone()).delete(&session_id)?;
            if deleted {
                services.turns.invalidate_history(&session_id);
                services.publish(AppEvent::SessionsChanged);
            }
            Ok(deleted)
        })
        .await
    }

    /// Fork a source atomically, assigning fresh session/message IDs only.
    ///
    /// Source title, metadata and ordered message payloads are unchanged. A
    /// selected message belongs to the source, not to a visible page's index.
    pub fn fork_session(
        &self,
        session_id: &str,
        point: ForkPoint,
    ) -> impl Future<Output = Result<StoredSession, SessionError>> + Send + '_ {
        // Sample the reviewed history revision now, before any await, so an
        // interleaved import, deletion or scrub is rejected under the gate.
        let reviewed = self.history_revision(session_id);
        let session_id = session_id.to_owned();
        async move {
            let reviewed = reviewed?;
            self.write(move |services| {
            valid_id(&session_id)?;
            if services.turns.history_revision(&session_id) != reviewed {
                return Err(SessionError::Changed);
            }
            let fork = services.core.db.with_connection(|connection| {
                let transaction = connection.unchecked_transaction()?;
                let source = load_session(connection, &session_id)?.ok_or(SessionError::NotFound)?;
                let (cutoff, row_id, limit) = match point {
                    ForkPoint::All => (None, None, -1),
                    ForkPoint::Prefix(count) => (None, None, i64::try_from(count).unwrap_or(i64::MAX)),
                    ForkPoint::ThroughMessage(id) => {
                        let anchor: Option<(i64, i64)> = connection.query_row(
                            "select created_at, rowid from messages where session_id = ?1 and id = ?2",
                            anima_store::params![session_id, id],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        ).optional()?;
                        let (at, row_id) = anchor.ok_or(SessionError::NotFound)?;
                        (Some(at), Some(row_id), -1)
                    }
                };
                let at = now_ms()?;
                let fork = StoredSession {
                    id: uuid::Uuid::new_v4().to_string(), title: source.title,
                    created_at: at, updated_at: at, metadata: source.metadata,
                };
                // Preserve the original metadata bytes, including integers that
                // cannot be represented exactly in the returned JSON projection.
                connection.execute(
                    "insert into sessions (id, title, created_at, updated_at, metadata)
                     select ?1, title, ?2, ?2, metadata from sessions where id = ?3",
                    anima_store::params![fork.id, at, session_id],
                )?;
                {
                    let mut select = connection.prepare(
                        "select role, content, created_at, metadata from messages where session_id = ?1
                         and (?2 is null or created_at < ?2 or (created_at = ?2 and rowid <= ?3))
                         order by created_at asc, rowid asc limit ?4",
                    )?;
                    let mut insert = connection.prepare(
                        "insert into messages (id, session_id, role, content, created_at, metadata) values (?1, ?2, ?3, ?4, ?5, ?6)",
                    )?;
                    let mut rows = select.query(anima_store::params![session_id, cutoff, row_id, limit])?;
                    while let Some(row) = rows.next()? {
                        // Borrow large payloads from this SQLite row rather than
                        // materializing a second copy of the entire transcript.
                        insert.execute(anima_store::params![
                            uuid::Uuid::new_v4().to_string(),
                            fork.id,
                            rusqlite::types::ToSqlOutput::Borrowed(row.get_ref(0)?),
                            rusqlite::types::ToSqlOutput::Borrowed(row.get_ref(1)?),
                            rusqlite::types::ToSqlOutput::Borrowed(row.get_ref(2)?),
                            rusqlite::types::ToSqlOutput::Borrowed(row.get_ref(3)?),
                        ])?;
                    }
                }
                transaction.commit()?;
                Ok(fork)
            })?;
            services.publish(AppEvent::SessionsChanged);
            Ok(fork)
        }).await
        }
    }

    /// Read the persisted active session, treating a blank or orphaned choice as absent.
    pub async fn active_session(&self) -> Result<Option<StoredSession>, SessionError> {
        self.read(|services| {
            let settings: Option<Value> = services.core.settings().load_opt(CHAT_SETTINGS)?;
            if settings.as_ref().is_some_and(|value| !value.is_object()) {
                return Err(SessionError::InvalidMetadata);
            }
            let Some(id) = settings
                .as_ref()
                .and_then(|value| value.get("activeSessionId"))
                .and_then(Value::as_str)
                .filter(|id| valid_id(id).is_ok())
            else {
                return Ok(None);
            };
            services
                .core
                .db
                .with_connection(|connection| load_session(connection, id))
                .map_err(Into::into)
        })
        .await
    }

    /// Activate an existing session, or recover the stored/busiest choice.
    ///
    /// Explicit missing IDs fail before any setting changes. Recovery prefers
    /// a valid stored choice; otherwise it selects the most populated session
    /// with a usable ID, breaking ties by update time and insertion order.
    pub async fn activate_session(
        &self,
        session_id: Option<&str>,
    ) -> Result<Option<StoredSession>, SessionError> {
        let session_id = session_id.map(str::to_owned);
        self.write(move |services| {
            let settings = services.core.settings();
            let mut blob: Value = settings.load_opt(CHAT_SETTINGS)?.unwrap_or_else(|| json!({}));
            let map = blob.as_object_mut().ok_or(SessionError::InvalidMetadata)?;
            let stored = map
                .get("activeSessionId")
                .and_then(Value::as_str)
                .filter(|id| valid_id(id).is_ok());
            let selected = services.core.db.with_connection(|connection| {
                if let Some(id) = session_id.as_deref() {
                    valid_id(id)?;
                    return load_session(connection, id)?.map(Some).ok_or_else(|| SessionError::NotFound.into());
                }
                if let Some(id) = stored {
                    if let Some(session) = load_session(connection, id)? {
                        return Ok(Some(session));
                    }
                }
                // Imported rows may have blank IDs. SQLite's trim() does not
                // share the Unicode whitespace rules of explicit activation.
                let mut candidates = connection.prepare(
                    "select s.id from sessions s
                     left join (select session_id, count(*) as total from messages group by session_id) m on m.session_id = s.id
                     order by coalesce(m.total, 0) desc, s.updated_at desc, s.rowid desc",
                )?;
                let mut rows = candidates.query([])?;
                while let Some(row) = rows.next()? {
                    let id = row.get_ref(0)?.as_str()?;
                    if valid_id(id).is_ok() {
                        return load_session(connection, id);
                    }
                }
                Ok(None)
            })?;
            if let Some(session) = &selected {
                if stored != Some(session.id.as_str()) {
                    require_lossless_rewrite(map)?;
                    map.insert("activeSessionId".into(), json!(session.id));
                    settings.save(CHAT_SETTINGS, &blob)?;
                    services.publish(AppEvent::SessionsChanged);
                }
            }
            Ok(selected)
        }).await
    }

    /// Change only the session's character association, preserving history.
    pub async fn set_session_character(
        &self,
        session_id: &str,
        character_id: &str,
    ) -> Result<StoredSession, SessionError> {
        self.set_session_scope(session_id, Scope::Character, character_id)
            .await
    }

    /// Change universe and atomically retag only the previous universe's artifacts.
    pub async fn set_session_universe(
        &self,
        session_id: &str,
        universe_id: &str,
    ) -> Result<StoredSession, SessionError> {
        self.set_session_scope(session_id, Scope::Universe, universe_id)
            .await
    }

    async fn set_session_scope(
        &self,
        session_id: &str,
        scope: Scope,
        value: &str,
    ) -> Result<StoredSession, SessionError> {
        let session_id = session_id.to_owned();
        let value = value.trim().to_owned();
        self.write(move |services| {
            valid_id(&session_id)?;
            valid_scope(&value)?;
            let (session, changed, retagged) = services.core.db.with_connection(|connection| {
                let transaction = connection.unchecked_transaction()?;
                let mut session =
                    load_session(connection, &session_id)?.ok_or(SessionError::NotFound)?;
                let map = session
                    .metadata
                    .as_object_mut()
                    .ok_or(SessionError::InvalidMetadata)?;
                let key = match scope {
                    Scope::Character => "characterId",
                    Scope::Universe => "universeId",
                };
                if map.get(key).and_then(Value::as_str) == Some(value.as_str()) {
                    transaction.commit()?;
                    return Ok((session, false, false));
                }
                require_lossless_rewrite(map)?;
                let previous = map
                    .get(key)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned);
                map.insert(key.into(), json!(value));
                session.updated_at = now_ms()?.max(session.created_at).max(session.updated_at);
                connection.execute(
                    "update sessions set metadata = ?2, updated_at = ?3 where id = ?1",
                    anima_store::params![
                        session.id,
                        serde_json::to_string(&session.metadata)?,
                        session.updated_at
                    ],
                )?;
                let retagged = if matches!(scope, Scope::Universe) {
                    if let Some(previous) = previous {
                        anima_store::retag_universe(connection, &previous, &value)?
                            != anima_store::RetaggedArtifacts::default()
                    } else {
                        false
                    }
                } else {
                    false
                };
                transaction.commit()?;
                Ok((session, true, retagged))
            })?;
            if changed {
                services.publish(AppEvent::SessionsChanged);
            }
            if retagged {
                services.publish(AppEvent::MemoryChanged);
            }
            Ok(session)
        })
        .await
    }

    /// Derive a local title from the first user message, then assistant fallback.
    ///
    /// At most forty Unicode scalar values are used; empty history preserves a
    /// custom title. The selected session's scope and message rows are untouched.
    pub async fn auto_title_session(
        &self,
        session_id: &str,
    ) -> Result<StoredSession, SessionError> {
        let session_id = session_id.to_owned();
        self.write(move |services| {
            valid_id(&session_id)?;
            let (session, changed) = services.core.db.with_connection(|connection| {
                let transaction = connection.unchecked_transaction()?;
                let mut session = load_session(connection, &session_id)?.ok_or(SessionError::NotFound)?;
                let mut title = String::new();
                for role in ["user", "assistant"] {
                    let candidate: Option<String> = connection.query_row(
                        "select content from messages where session_id = ?1 and role = ?2 order by created_at asc, rowid asc limit 1",
                        anima_store::params![session_id, role], message_title,
                    ).optional()?;
                    if let Some(candidate) = candidate {
                        title = candidate;
                        if !title.is_empty() {
                            break;
                        }
                    }
                }
                if title.is_empty() {
                    title = session_title(&session.title);
                }
                let changed = update_title(connection, &mut session, title)?;
                transaction.commit()?;
                Ok((session, changed))
            })?;
            if changed {
                services.publish(AppEvent::SessionsChanged);
            }
            Ok(session)
        }).await
    }
}

fn insert_session(
    connection: &Connection,
    title: String,
    metadata: Value,
) -> anyhow::Result<StoredSession> {
    let object = metadata.as_object().ok_or(SessionError::InvalidMetadata)?;
    for key in ["characterId", "universeId"] {
        if let Some(value) = object.get(key) {
            valid_scope(value.as_str().ok_or(SessionError::InvalidScope)?)?;
        }
    }
    let at = now_ms()?;
    let id = uuid::Uuid::new_v4().to_string();
    connection.execute(
        "insert into sessions (id, title, created_at, updated_at, metadata) values (?1, ?2, ?3, ?3, ?4)",
        anima_store::params![id, title, at, serde_json::to_string(&metadata)?],
    )?;
    Ok(StoredSession {
        id,
        title,
        created_at: at,
        updated_at: at,
        metadata,
    })
}

#[derive(Clone, Copy)]
enum Scope {
    Character,
    Universe,
}

fn require_lossless_rewrite(object: &serde_json::Map<String, Value>) -> Result<(), SessionError> {
    if object.values().any(crate::models::ambiguous_number) {
        return Err(SessionError::UnsafeRewrite);
    }
    Ok(())
}

fn valid_id(id: &str) -> Result<(), SessionError> {
    if id.trim().is_empty() {
        Err(SessionError::InvalidId)
    } else {
        Ok(())
    }
}

fn valid_scope(id: &str) -> Result<(), SessionError> {
    if id.trim().is_empty() || id.chars().count() > 128 {
        Err(SessionError::InvalidScope)
    } else {
        Ok(())
    }
}

fn session_title(title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        "New chat".into()
    } else {
        title.into()
    }
}

fn now_ms() -> anyhow::Result<i64> {
    Ok(i64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

fn metadata(row: &Row<'_>, index: usize) -> rusqlite::Result<Value> {
    let raw = row.get_ref(index)?;
    let raw = raw.as_str().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })?;
    serde_json::from_str(raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn message_title(row: &Row<'_>) -> rusqlite::Result<String> {
    let content = row.get_ref(0)?;
    let content = content.as_str().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let mut title: String = content.trim().chars().take(40).collect();
    title.truncate(title.trim_end().len());
    Ok(title)
}

fn session_row(row: &Row<'_>) -> rusqlite::Result<StoredSession> {
    Ok(StoredSession {
        id: row.get(0)?,
        title: row.get(1)?,
        created_at: row.get(2)?,
        updated_at: row.get(3)?,
        metadata: metadata(row, 4)?,
    })
}

fn message_row(row: &Row<'_>) -> rusqlite::Result<StoredMessage> {
    Ok(StoredMessage {
        id: row.get(0)?,
        session_id: row.get(1)?,
        role: row.get(2)?,
        content: row.get(3)?,
        created_at: row.get(4)?,
        metadata: metadata(row, 5)?,
    })
}

fn read_sessions(services: &crate::Services) -> Result<Vec<StoredSession>, RuntimeError> {
    services.core.db.with_connection(|connection| {
        let mut statement = connection.prepare(
            "select id, title, created_at, updated_at, metadata from sessions order by updated_at desc, rowid desc",
        )?;
        let rows = statement.query_map([], session_row)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }).map_err(Into::into)
}

fn session_character(session: &StoredSession) -> Option<&str> {
    session.metadata.get("characterId").and_then(Value::as_str)
}

fn load_session(connection: &Connection, id: &str) -> anyhow::Result<Option<StoredSession>> {
    connection
        .query_row(
            "select id, title, created_at, updated_at, metadata from sessions where id = ?1",
            [id],
            session_row,
        )
        .optional()
        .map_err(Into::into)
}

fn update_title(
    connection: &Connection,
    session: &mut StoredSession,
    title: String,
) -> anyhow::Result<bool> {
    if session.title == title {
        return Ok(false);
    }
    session.title = title;
    session.updated_at = now_ms()?.max(session.created_at).max(session.updated_at);
    let changed = connection.execute(
        "update sessions set title = ?2, updated_at = ?3 where id = ?1",
        anima_store::params![session.id, session.title, session.updated_at],
    )?;
    anyhow::ensure!(changed == 1, "session title was not recorded");
    Ok(true)
}
