// SPDX-License-Identifier: GPL-3.0-or-later
#![deny(missing_docs)]

//! AIRI core domain services, state, events, and character-card handling.
//!
//! P1 delivers:
//!
//! - [`settings`]: typed settings sections persisted as one JSON blob per
//!   section through `airi-store`'s `SettingsRepo`, with change broadcasts.
//!   Section keys reuse the Electron app's `settings/<group>` namespace.
//! - [`chat`]: [`ChatService`](chat::ChatService), a streaming chat pipeline
//!   that persists user/assistant messages and emits typed
//!   [`ChatEvent`](chat::ChatEvent)s on a broadcast channel. Transport goes
//!   through `airi-llm` providers (registered clients or `build_client`).
//! - [`cards`]: character card schema types (CC v2 / v3, AIRI `airi`
//!   extension) and `.png` card import via tEXt/iTXt/zTXt chunk extraction.
//! - [`AppCore`]: aggregate state wiring the store, the provider registry,
//!   and the event bus together.
//!
//! Cross-thread notification uses Tokio broadcast channels; UI bindings pump
//! these into UI signals on the UI thread (P2). One-way flow only:
//! core → broadcast → the UI.
//!
//! Not yet implemented (later phases): tool calling and the `WaitingOnTool`
//! round trip, incremental assistant-message persistence while streaming
//! (`airi-store`'s `MessageRepo` has no update path yet), provider secret
//! management, and 1:1 migration of the Electron localStorage flat keys into
//! section blobs (desktop-only port; no migration).
//! - [`memory`]: memory services. Lane ① (`memory::short_term`, `memory::journal`):
//!   short-term daily summaries via a `ChatProvider`-backed summarizer and the
//!   append-only text journal (tables `summaries` / `journal_entries`, migration v2).
//!   Lane ② (`memory::retrieval`, `memory::embedding`): embeddings over
//!   OpenAI-compatible `/embeddings`, the hybrid semantic + lexical retrieval
//!   index (migration v3), 5W query hooks, and the chat-context prompt-block
//!   builder.
//! - [`sessions`]: session export helpers (JSONL). Search lives on
//!   `anima_store::SessionRepo`; auto-titling of default-titled sessions runs
//!   best-effort in `chat` after the assistant's first reply completes.
//! - [`update`]: check-only updater against GitHub Releases (P8 stage:
//!   check + notify; no self-replacement).
//! - [`single_instance`]: named-lock-file single-instance guard.
//! - [`crashlog`]: panic hook that records crash metadata under
//!   `<data>/logs/` before chaining to the default hook.

pub mod cards;
pub mod chat;
pub mod compaction;
pub mod crashlog;
pub mod dating_sim;
pub mod dating_sim_choices;
pub mod event_log;
pub mod grounding;
/// Live2D DSL: manifest capture, instruction parsing, and VM execution.
pub mod live2d_dsl;
pub mod memory;
pub mod onboarding_rules;
pub mod pacing;
pub mod providers;
pub mod recent_topics;
pub mod sessions;
pub mod settings;
pub mod single_instance;
pub mod storylines;
pub mod tool_bridge;
pub mod update;
pub mod util;
pub mod vault;

pub use chat::{ChatService, ChatStatus};
pub use dating_sim::DatingSimService;
pub use event_log::{AiriSystemEvent, EventCategory, EventLogService};
pub use settings::SettingsStore;

use anima_llm::ChatRequest;
use anima_store::{MessageRepo, SessionRepo, StoredMessage, StoredSession};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::Mutex;
use tokio::sync::broadcast;

/// Lightweight core events emitted across the app.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum CoreEvent {
    /// Session was created.
    SessionCreated {
        /// session id
        id: String,
    },
    /// Message was appended.
    MessageAppended {
        /// session id
        session_id: String,
        /// message id
        id: String,
    },
    /// Provider registry was updated.
    ProvidersChanged,
    /// Settings changed.
    SettingsChanged {
        /// setting key
        key: String,
    },
}
/// Application state aggregator.
///
/// Holds the store repositories, the shared provider table (LLM clients by
/// id), the core broadcast bus, and a ready-to-use [`ChatService`](chat::ChatService)
/// wired to the same store and provider table.
#[derive(Clone)]
pub struct AppCore {
    /// SQLite database handle (public for daemon RPC access).
    pub db: anima_store::Database,
    sessions: SessionRepo,
    messages: MessageRepo,
    bus: broadcast::Sender<CoreEvent>,
    /// LLM providers by id.
    pub providers: Arc<Mutex<std::collections::HashMap<String, Arc<dyn anima_llm::ChatProvider>>>>,
    /// Streaming chat service sharing the store and provider table.
    pub chat: chat::ChatService,
}

impl AppCore {
    /// Build core state from store handles.
    pub fn new(store: anima_store::Database) -> Self {
        let (bus, _) = broadcast::channel(64);
        let providers = Arc::new(Mutex::new(std::collections::HashMap::new()));
        Self {
            db: store.clone(),
            sessions: SessionRepo::new(store.clone()),
            messages: MessageRepo::new(store.clone()),
            bus,
            providers: providers.clone(),
            chat: chat::ChatService::with_shared_providers(store, providers),
        }
    }

    /// Subscribe to core events.
    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.bus.subscribe()
    }

    /// Build a settings store bound to the core's event bus.
    pub fn settings(&self) -> settings::SettingsStore {
        settings::SettingsStore::new(self.db.clone(), self.bus.clone())
    }

    /// Build a provider repository bound to the core's database.
    pub fn provider_repo(&self) -> anima_store::ProviderRepo {
        anima_store::ProviderRepo::new(self.db.clone())
    }

    /// Create a session and emit event.
    pub fn create_session(&self, title: &str) -> Result<StoredSession> {
        let id = new_id();
        let s = self.sessions.create(&id, title)?;
        let _ = self
            .bus
            .send(CoreEvent::SessionCreated { id: s.id.clone() });
        Ok(s)
    }

    /// Append a message to a session and emit event.
    pub fn append_message(
        &self,
        session_id: &str,
        role: &str,
        content: &str,
    ) -> Result<StoredMessage> {
        let id = new_id();
        let m = StoredMessage {
            id,
            session_id: session_id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            created_at: now_ms(),
            metadata: serde_json::json!({}),
        };
        self.messages.insert(&m)?;
        let _ = self.bus.send(CoreEvent::MessageAppended {
            session_id: session_id.to_string(),
            id: m.id.clone(),
        });
        Ok(m)
    }

    /// Persist a user turn, creating its session on demand in the same
    /// transaction. Emits the same core events as `create_session` +
    /// `append_message` so existing subscribers see an identical turn.
    pub fn append_user_turn_with_session(
        &self,
        session_id: &str,
        content: &str,
    ) -> Result<StoredMessage> {
        self.append_user_turn(session_id, content, serde_json::json!({}))
    }

    /// Like [`Self::append_user_turn_with_session`], but records the validated
    /// attachment descriptors in the user turn's metadata so an acknowledged
    /// attachment is never silently dropped when no provider is configured.
    pub fn append_user_turn_with_attachments(
        &self,
        session_id: &str,
        content: &str,
        attachments: &[anima_channel::wire::AttachmentDescriptor],
    ) -> Result<StoredMessage> {
        self.append_user_turn(
            session_id,
            content,
            serde_json::json!({ "attachments": attachments }),
        )
    }

    fn append_user_turn(
        &self,
        session_id: &str,
        content: &str,
        metadata: serde_json::Value,
    ) -> Result<StoredMessage> {
        let id = new_id();
        let m = StoredMessage {
            id,
            session_id: session_id.to_string(),
            role: "user".to_string(),
            content: content.to_string(),
            created_at: now_ms(),
            metadata,
        };
        self.messages.insert_with_session(session_id, &m)?;
        let _ = self.bus.send(CoreEvent::MessageAppended {
            session_id: session_id.to_string(),
            id: m.id.clone(),
        });
        Ok(m)
    }

    /// Start a streaming chat completion using a registered provider.
    pub async fn stream_chat(
        &self,
        provider_id: &str,
        req: ChatRequest,
    ) -> Result<anima_llm::ChatStream> {
        let provider = self
            .providers
            .lock()
            .expect("providers mutex poisoned")
            .get(provider_id)
            .cloned()
            .with_context(|| format!("provider not registered: {provider_id}"))?;
        let request = req;
        let stream = provider.stream(request).await?;
        Ok(stream)
    }
}

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub(crate) fn new_id() -> String {
    // Time + pid keeps ids roughly sortable; the atomic counter guarantees
    // uniqueness even when two ids are minted within the same clock tick.
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:x}{:x}-{:x}", n, std::process::id(), counter)
}

/// Mint a stable, roughly sortable id for a locally authored card.
pub fn new_card_id() -> String {
    new_id()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn create_session_and_append_message() {
        let dir = tempdir().unwrap();
        let db = anima_store::Database::open(&dir.path().join("test.sqlite")).unwrap();
        let core = AppCore::new(db);
        let session = core.create_session("Demo").unwrap();
        let msg = core.append_message(&session.id, "user", "hello").unwrap();
        assert_eq!(msg.content, "hello");
    }

    #[test]
    fn append_user_turn_creates_exactly_one_session_and_message() {
        let dir = tempdir().unwrap();
        let db = anima_store::Database::open(&dir.path().join("test.sqlite")).unwrap();
        let core = AppCore::new(db.clone());
        let mut events = core.subscribe();

        let msg = core.append_user_turn_with_session("s1", "hello").unwrap();
        assert_eq!(msg.role, "user");
        assert_eq!(msg.content, "hello");

        let sessions = anima_store::SessionRepo::new(db.clone());
        let messages = anima_store::MessageRepo::new(db);
        assert_eq!(sessions.list().unwrap().len(), 1);
        assert_eq!(messages.list("s1").unwrap().len(), 1);
        // Same event the old create + append path emitted.
        assert!(matches!(
            events.try_recv(),
            Ok(CoreEvent::MessageAppended { .. })
        ));
    }

    #[test]
    fn append_user_turn_with_attachments_stores_descriptors_in_metadata() {
        use anima_channel::wire::AttachmentDescriptor;

        let dir = tempdir().unwrap();
        let db = anima_store::Database::open(&dir.path().join("test.sqlite")).unwrap();
        let core = AppCore::new(db.clone());
        let attachments = vec![AttachmentDescriptor {
            mime_type: "image/png".into(),
            data: "aGVsbG8=".into(),
            file_name: Some("shot.png".into()),
            url: Some("file:///shot.png".into()),
        }];
        let msg = core
            .append_user_turn_with_attachments("s1", "look", &attachments)
            .unwrap();
        assert_eq!(msg.role, "user");
        assert_eq!(msg.metadata["attachments"][0]["mimeType"], "image/png");
        assert_eq!(msg.metadata["attachments"][0]["data"], "aGVsbG8=");
        assert_eq!(msg.metadata["attachments"][0]["fileName"], "shot.png");
        assert_eq!(msg.metadata["attachments"][0]["url"], "file:///shot.png");
        // Only the user turn is written, and its session is created atomically.
        assert_eq!(
            anima_store::MessageRepo::new(db.clone())
                .list("s1")
                .unwrap()
                .len(),
            1
        );
        assert_eq!(anima_store::SessionRepo::new(db).list().unwrap().len(), 1);
    }

    #[test]
    fn new_id_is_unique_in_a_tight_loop() {
        // Regression: the old time+pid scheme collided when two ids were
        // generated within a single clock tick (same nanos, same pid).
        use std::collections::HashSet;
        let ids: HashSet<String> = (0..20_000).map(|_| new_id()).collect();
        assert_eq!(ids.len(), 20_000, "new_id() produced duplicate ids");
    }

    #[test]
    fn new_card_id_is_unique_in_a_tight_loop() {
        use std::collections::HashSet;
        let ids: HashSet<String> = (0..20_000).map(|_| new_card_id()).collect();
        assert_eq!(ids.len(), 20_000, "new_card_id() produced duplicate ids");
    }

    #[test]
    fn appcore_chat_shares_provider_table() {
        let dir = tempdir().unwrap();
        let db = anima_store::Database::open(&dir.path().join("test.sqlite")).unwrap();
        let core = AppCore::new(db);
        // The chat service must observe providers registered on the AppCore table.
        assert!(Arc::ptr_eq(&core.chat.providers, &core.providers));
    }

    #[test]
    fn failed_append_to_missing_session_leaves_unrelated_history_intact() {
        let dir = tempdir().unwrap();
        let db = anima_store::Database::open(&dir.path().join("test.sqlite")).unwrap();
        let core = AppCore::new(db.clone());
        let session = core.create_session("Keep").unwrap();
        core.append_message(&session.id, "user", "keep-me").unwrap();

        // Foreign keys reject a message for a nonexistent session.
        assert!(core.append_message("missing", "user", "lost").is_err());

        let messages = anima_store::MessageRepo::new(db.clone());
        let kept = messages.list(&session.id).unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].content, "keep-me");
        assert!(messages.list("missing").unwrap().is_empty());
        assert_eq!(anima_store::SessionRepo::new(db).list().unwrap().len(), 1);
    }
}
