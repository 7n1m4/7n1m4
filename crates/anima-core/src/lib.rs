// SPDX-License-Identifier: MIT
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
//! - [`single_instance`]: named-lock-file single-instance guard.

pub mod acting;
mod attachments;
pub mod cards;
pub mod chat;
pub mod compaction;
pub mod dating_sim;
pub mod dating_sim_choices;
pub mod event_log;
pub mod grounding;
pub mod intrusions;
pub mod memory;
pub mod prompt;
pub mod providers;
pub mod recent_topics;
pub mod sessions;
pub mod settings;
pub mod single_instance;
pub mod tool_bridge;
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

    /// Persist a user turn, creating its session on demand in the same
    /// transaction. Emits `SessionCreated`/`MessageAppended` so existing
    /// subscribers see an identical turn.
    pub fn append_user_turn_with_session(
        &self,
        session_id: &str,
        content: &str,
    ) -> Result<StoredMessage> {
        self.append_user_turn(session_id, content, serde_json::json!({}))
    }

    /// Like [`Self::append_user_turn_with_session`], but records the decoded
    /// attachment descriptors in the user turn's metadata so an acknowledged
    /// attachment is never silently dropped when no provider is configured.
    pub fn append_user_turn_with_attachments(
        &self,
        session_id: &str,
        content: &str,
        attachments: &[anima_types::AttachmentDescriptor],
    ) -> Result<StoredMessage> {
        self.append_user_turn(
            session_id,
            content,
            crate::attachments::persisted_metadata(attachments)?,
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
            .chat
            .provider(provider_id)
            .with_context(|| format!("provider not registered: {provider_id}"))?;
        Ok(provider.stream(req).await?)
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
        let path = dir.path().join("test.sqlite");
        let core = AppCore::new(anima_store::Database::open(&path).unwrap());
        let mut session = core.create_session("Demo").unwrap();
        let mut sibling = core.create_session("Sibling").unwrap();
        assert_ne!(session.id, sibling.id);
        assert_eq!(session.title, "Demo");
        assert_eq!(sibling.title, "Sibling");

        let later = session.updated_at.max(sibling.updated_at) + 1;
        let control = StoredMessage {
            id: new_id(),
            session_id: sibling.id.clone(),
            role: "assistant".to_string(),
            content: "sibling reply".to_string(),
            created_at: later,
            metadata: serde_json::json!({"source": {"name": "sibling", "index": 2}}),
        };
        core.messages.insert(&control).unwrap();
        let msg = StoredMessage {
            id: new_id(),
            session_id: session.id.clone(),
            role: "user".to_string(),
            content: "hello".to_string(),
            created_at: later + 1,
            metadata: serde_json::json!({}),
        };
        core.messages.insert(&msg).unwrap();
        assert_eq!(msg.content, "hello");
        drop(core);

        let db = anima_store::Database::open(&path).unwrap();
        let sessions = SessionRepo::new(db.clone());
        let messages = MessageRepo::new(db);
        assert_eq!(messages.list(&session.id).unwrap(), [msg]);
        assert_eq!(messages.list(&sibling.id).unwrap(), [control]);
        session.updated_at = later + 1;
        sibling.updated_at = later;
        assert_eq!(sessions.list().unwrap(), [session, sibling]);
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
    fn append_user_turn_with_attachments_stores_legacy_metadata_and_raw_bytes() {
        use base64::Engine as _;

        let dir = tempdir().unwrap();
        let db = anima_store::Database::open(&dir.path().join("test.sqlite")).unwrap();
        let core = AppCore::new(db.clone());
        let raw = [0x00, 0x80, 0xff];
        let attachments = vec![anima_types::AttachmentDescriptor {
            mime_type: "Image/PNG".into(),
            data: Arc::from(&raw[..]),
            file_name: Some("猫.png".into()),
            url: Some("file:///tmp/猫.png".into()),
        }];
        core.append_user_turn_with_attachments("s1", "look", &attachments)
            .unwrap();
        let msg = anima_store::MessageRepo::new(db.clone())
            .list("s1")
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        assert_eq!(msg.role, "user");
        assert_eq!(
            msg.metadata,
            serde_json::json!({
                "attachments": [{
                    "mimeType": "Image/PNG",
                    "data": "AID/",
                    "fileName": "猫.png",
                    "url": "file:///tmp/猫.png",
                }]
            })
        );
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(msg.metadata["attachments"][0]["data"].as_str().unwrap())
                .unwrap(),
            raw.to_vec()
        );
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

    #[tokio::test]
    async fn appcore_chat_shares_provider_table() {
        use anima_llm::{
            ChatChunk, ChatProvider, ChatRequest, ChatStream, ModelInfo, ProviderConfig, Role,
        };
        use anima_types::{LlmCompleteMessage, LlmCompleteRequest};

        struct RecordingProvider {
            id: &'static str,
            reply: &'static str,
            seen: Arc<Mutex<Vec<ChatRequest>>>,
        }

        #[async_trait::async_trait]
        impl ChatProvider for RecordingProvider {
            fn id(&self) -> &str {
                self.id
            }
            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                Ok(vec![ModelInfo {
                    id: "tc99-model".to_string(),
                    owned_by: None,
                }])
            }
            async fn stream(&self, req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
                self.seen.lock().unwrap().push(req);
                let chunks = vec![
                    Ok(ChatChunk::text(self.reply)),
                    Ok(ChatChunk::finish("stop")),
                ];
                Ok(Box::pin(futures_util::stream::iter(chunks)))
            }
        }

        let dir = tempdir().unwrap();
        let db = anima_store::Database::open(&dir.path().join("test.sqlite")).unwrap();
        let core = AppCore::new(db);
        // The chat service must observe providers registered on the AppCore table.
        assert!(Arc::ptr_eq(&core.chat.providers, &core.providers));

        let key = "tc99-recording-provider";
        let seen = Arc::new(Mutex::new(Vec::new()));
        core.providers.lock().unwrap().insert(
            key.to_string(),
            Arc::new(RecordingProvider {
                id: key,
                reply: "tc99 reply",
                seen: seen.clone(),
            }),
        );

        let request = LlmCompleteRequest {
            provider_id: None,
            model: None,
            messages: vec![LlmCompleteMessage {
                role: "user".to_string(),
                content: "tc99 user message".to_string(),
            }],
            schema: None,
            response_format: None,
            temperature: None,
            max_tokens: None,
            timeout_ms: None,
        };
        let reply = core
            .chat
            .complete(
                key,
                ProviderConfig::default(),
                "tc99-distinctive-model",
                request.clone(),
            )
            .await
            .expect("registered provider should resolve");
        assert_eq!(reply.text, "tc99 reply");
        assert_eq!(reply.provider_id, key);
        assert_eq!(reply.model, "tc99-distinctive-model");
        {
            let recorded = seen.lock().unwrap();
            assert_eq!(recorded.len(), 1);
            assert_eq!(recorded[0].model, "tc99-distinctive-model");
            assert_eq!(recorded[0].messages.len(), 1);
            assert_eq!(recorded[0].messages[0].role, Role::User);
            assert_eq!(recorded[0].messages[0].content, "tc99 user message");
        }

        assert!(core.providers.lock().unwrap().remove(key).is_some());
        let err = core
            .chat
            .complete(
                key,
                ProviderConfig::default(),
                "tc99-distinctive-model",
                request,
            )
            .await
            .expect_err("removed provider must fail resolution");
        assert!(
            format!("{err:#}").contains("provider not registered and unknown to registry"),
            "unexpected error: {err:#}"
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn failed_append_to_missing_session_leaves_unrelated_history_intact() {
        let dir = tempdir().unwrap();
        let db = anima_store::Database::open(&dir.path().join("test.sqlite")).unwrap();
        let core = AppCore::new(db.clone());
        let session = core.create_session("Keep").unwrap();
        let messages = anima_store::MessageRepo::new(db.clone());
        let kept_msg = StoredMessage {
            id: new_id(),
            session_id: session.id.clone(),
            role: "user".to_string(),
            content: "keep-me".to_string(),
            created_at: now_ms(),
            metadata: serde_json::json!({}),
        };
        messages.insert(&kept_msg).unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        let session_count = sessions.list().unwrap().len();

        // Foreign keys reject a message for a nonexistent session.
        let lost_msg = StoredMessage {
            id: new_id(),
            session_id: "missing".to_string(),
            ..kept_msg.clone()
        };
        assert_ne!(lost_msg.id, kept_msg.id);
        assert!(messages.insert(&lost_msg).is_err());

        let kept = messages.list(&session.id).unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].id, kept_msg.id);
        assert_eq!(kept[0].session_id, kept_msg.session_id);
        assert_eq!(kept[0].role, kept_msg.role);
        assert_eq!(kept[0].content, "keep-me");
        assert_eq!(kept[0].created_at, kept_msg.created_at);
        assert_eq!(kept[0].metadata, kept_msg.metadata);
        assert!(messages.list("missing").unwrap().is_empty());
        assert_eq!(sessions.list().unwrap().len(), session_count);
        assert_eq!(anima_store::SessionRepo::new(db).list().unwrap().len(), 1);
    }
}

#[cfg(test)]
mod tdd_w064_tests {
    use super::*;
    use anima_llm::{ChatChunk, ChatMessage, ChatRequest, ChatStream, ModelInfo, Role};
    use std::collections::HashSet;
    use tempfile::tempdir;

    fn test_core() -> (tempfile::TempDir, AppCore, anima_store::Database) {
        let dir = tempdir().unwrap();
        let db = anima_store::Database::open(&dir.path().join("test.sqlite")).unwrap();
        let core = AppCore::new(db.clone());
        (dir, core, db)
    }

    struct EchoProvider {
        reply: String,
        fail: bool,
        seen: Arc<Mutex<Vec<ChatRequest>>>,
    }

    #[async_trait::async_trait]
    impl anima_llm::ChatProvider for EchoProvider {
        fn id(&self) -> &str {
            "echo"
        }
        async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
            Ok(vec![ModelInfo {
                id: "echo-model".to_string(),
                owned_by: None,
            }])
        }
        async fn stream(&self, req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
            self.seen.lock().unwrap().push(req);
            if self.fail {
                return Err(anima_llm::LlmError::Provider("echo boom".to_string()));
            }
            let chunks = vec![
                Ok(ChatChunk::text(self.reply.clone())),
                Ok(ChatChunk::finish("stop")),
            ];
            Ok(Box::pin(futures_util::stream::iter(chunks)))
        }
    }

    fn register_echo(core: &AppCore, reply: &str, fail: bool) -> Arc<Mutex<Vec<ChatRequest>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        core.providers.lock().unwrap().insert(
            "echo".to_string(),
            Arc::new(EchoProvider {
                reply: reply.to_string(),
                fail,
                seen: seen.clone(),
            }),
        );
        seen
    }

    #[test]
    fn subscribe_receives_session_created_and_late_subscriber_misses_it() {
        let (_d, core, _db) = test_core();
        let mut rx = core.subscribe();
        let s = core.create_session("Alpha").unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(CoreEvent::SessionCreated { ref id }) if id == &s.id
        ));
        let mut late = core.subscribe();
        assert!(late.try_recv().is_err());
    }

    #[test]
    fn cloned_core_shares_bus_providers_and_settings_db() {
        let (_d, core, _db) = test_core();
        let clone = core.clone();
        let mut rx = clone.subscribe();
        let s = core.create_session("Shared").unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(CoreEvent::SessionCreated { ref id }) if id == &s.id
        ));
        core.settings()
            .save("tdd/key", &serde_json::json!({"v": 7}))
            .unwrap();
        let loaded: serde_json::Value = clone.settings().load_opt("tdd/key").unwrap().unwrap();
        assert_eq!(loaded["v"], 7);
    }

    #[test]
    fn settings_save_load_delete_and_event() {
        let (_d, core, _db) = test_core();
        let mut rx = core.subscribe();
        let store = core.settings();
        assert_eq!(store.load_opt::<String>("tdd/missing").unwrap(), None);
        store.save("tdd/name", &"suki".to_string()).unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(CoreEvent::SettingsChanged { ref key }) if key == "tdd/name"
        ));
        assert_eq!(
            store.load_opt::<String>("tdd/name").unwrap().as_deref(),
            Some("suki")
        );
        // Overwrite replaces, does not accumulate.
        store.save("tdd/name", &"rin".to_string()).unwrap();
        assert_eq!(
            store.load_opt::<String>("tdd/name").unwrap().as_deref(),
            Some("rin")
        );
        assert!(store.delete("tdd/name").unwrap());
        assert!(!store.delete("tdd/name").unwrap());
        assert_eq!(store.load_opt::<String>("tdd/name").unwrap(), None);
    }

    #[test]
    fn provider_repo_upsert_get_list_and_update_in_place() {
        let (_d, core, _db) = test_core();
        let repo = core.provider_repo();
        assert!(repo.list().unwrap().is_empty());
        assert!(repo.get("p1").unwrap().is_none());
        let row = anima_store::StoredProvider {
            id: "p1".to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config: serde_json::json!({"baseUrl": "http://x"}),
            enabled: true,
            updated_at: 0,
            instance_id: String::new(),
            label: "Primary".to_string(),
            is_primary: true,
        };
        repo.upsert(&row).unwrap();
        let got = repo.get("p1").unwrap().unwrap();
        assert_eq!(got.kind, anima_store::ProviderKind::OpenAiCompatible);
        assert_eq!(got.config["baseUrl"], "http://x");
        assert!(got.enabled && got.is_primary);
        assert_eq!(got.label, "Primary");
        assert!(got.updated_at > 0);
        let mut updated = got.clone();
        updated.enabled = false;
        updated.label = "Renamed".to_string();
        repo.upsert(&updated).unwrap();
        let list = repo.list().unwrap();
        assert_eq!(list.len(), 1);
        assert!(!list[0].enabled);
        assert_eq!(list[0].label, "Renamed");
    }

    #[test]
    fn create_session_persists_title_unique_ids_and_events() {
        let (_d, core, db) = test_core();
        let mut rx = core.subscribe();
        let a = core.create_session("First").unwrap();
        let b = core.create_session("Second").unwrap();
        assert_ne!(a.id, b.id);
        assert!(!a.id.is_empty() && !b.id.is_empty());
        let listed = anima_store::SessionRepo::new(db).list().unwrap();
        assert_eq!(listed.len(), 2);
        let titles: HashSet<&str> = listed.iter().map(|s| s.title.as_str()).collect();
        assert!(titles.contains("First") && titles.contains("Second"));
        assert!(matches!(rx.try_recv(), Ok(CoreEvent::SessionCreated { ref id }) if id == &a.id));
        assert!(matches!(rx.try_recv(), Ok(CoreEvent::SessionCreated { ref id }) if id == &b.id));
    }

    #[test]
    fn append_user_turn_variants_persist_in_order_without_extra_sessions() {
        let (_d, core, db) = test_core();
        let first = core.append_user_turn_with_session("s1", "one").unwrap();
        let second = core.append_user_turn_with_session("s1", "two").unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!(first.metadata, serde_json::json!({}));
        assert_eq!(first.role, "user");
        assert!(second.created_at >= first.created_at);
        let msgs = anima_store::MessageRepo::new(db.clone())
            .list("s1")
            .unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].content, "one");
        assert_eq!(msgs[1].content, "two");
        assert_eq!(anima_store::SessionRepo::new(db).list().unwrap().len(), 1);
    }

    #[test]
    fn append_with_attachments_preserves_count_order_and_empty_case() {
        use base64::Engine as _;

        let (_d, core, db) = test_core();
        let empty = core
            .append_user_turn_with_attachments("sx", "plain", &[])
            .unwrap();
        assert_eq!(empty.metadata["attachments"], serde_json::json!([]));
        let mk = |name: &str| anima_types::AttachmentDescriptor {
            mime_type: "image/png".into(),
            data: format!("data-{name}").into_bytes().into(),
            file_name: Some(name.to_string()),
            url: None,
        };
        let atts = vec![
            mk("a.png"),
            anima_types::AttachmentDescriptor {
                mime_type: "image/png".into(),
                data: b"data-b.png".to_vec().into(),
                file_name: None,
                url: None,
            },
        ];
        core.append_user_turn_with_attachments("sx", "pics", &atts)
            .unwrap();
        let msgs = anima_store::MessageRepo::new(db).list("sx").unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[1].metadata["attachments"].as_array().unwrap().len(), 2);
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(msgs[1].metadata["attachments"][0]["data"].as_str().unwrap())
                .unwrap(),
            b"data-a.png".to_vec()
        );
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(msgs[1].metadata["attachments"][1]["data"].as_str().unwrap())
                .unwrap(),
            b"data-b.png".to_vec()
        );
        assert_eq!(msgs[1].metadata["attachments"][0]["fileName"], "a.png");
        assert!(msgs[1].metadata["attachments"][1].get("fileName").is_none());
        assert!(msgs[1].metadata["attachments"][0].get("url").is_none());
        assert!(msgs[1].metadata["attachments"][1].get("url").is_none());
    }

    #[tokio::test]
    async fn stream_chat_missing_provider_errors_naming_it() {
        let (_d, core, _db) = test_core();
        let req = ChatRequest::new("m", vec![ChatMessage::text(Role::User, "hi")]);
        let err = match core.stream_chat("nope", req).await {
            Ok(_) => panic!("expected missing-provider error"),
            Err(e) => e,
        };
        assert!(
            format!("{err:#}").contains("provider not registered: nope"),
            "unexpected error: {err:#}"
        );
    }

    #[tokio::test]
    async fn registered_client_cannot_override_retired_account_or_lend_its_key_to_a_sibling() {
        let (_dir, core, _db) = test_core();
        let seen = register_echo(&core, "not authorized", false);
        let mut row = anima_store::StoredProvider {
            id: "echo".into(),
            kind: anima_store::ProviderKind::GoogleGemini,
            config: serde_json::json!({}),
            enabled: true,
            updated_at: 0,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        };
        let request = || ChatRequest::new("m", vec![ChatMessage::text(Role::User, "private")]);
        let repo = core.provider_repo();
        repo.upsert_instance(&row).unwrap();
        assert!(core.stream_chat("echo", request()).await.is_err());
        row.kind = anima_store::ProviderKind::OpenAiCompatible;
        row.instance_id = "work".into();
        row.is_primary = true;
        repo.upsert_instance(&row).unwrap();
        assert!(core.stream_chat("echo", request()).await.is_err());
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn stream_chat_routes_request_to_registered_provider_and_streams_reply() {
        let (_d, core, _db) = test_core();
        let seen = register_echo(&core, "hello back", false);
        let req = ChatRequest::new("echo-model", vec![ChatMessage::text(Role::User, "ping")]);
        let mut stream = core.stream_chat("echo", req).await.unwrap();
        let mut text = String::new();
        let mut finish = None;
        while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
            let chunk = chunk.unwrap();
            text.push_str(&chunk.delta);
            if chunk.finish_reason.is_some() {
                finish = chunk.finish_reason;
            }
        }
        assert_eq!(text, "hello back");
        assert_eq!(finish.as_deref(), Some("stop"));
        let recorded = seen.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].model, "echo-model");
        assert_eq!(recorded[0].messages[0].content, "ping");
        assert_eq!(recorded[0].messages[0].role, Role::User);
    }

    #[tokio::test]
    async fn stream_chat_propagates_provider_error_and_records_attempt() {
        let (_d, core, _db) = test_core();
        let seen = register_echo(&core, "unused", true);
        let req = ChatRequest::new("m", vec![ChatMessage::text(Role::User, "hi")]);
        let err = match core.stream_chat("echo", req).await {
            Ok(_) => panic!("expected provider error"),
            Err(e) => e,
        };
        assert!(format!("{err:#}").contains("echo boom"), "got {err:#}");
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn now_ms_is_positive_and_non_decreasing() {
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let mut prev = 0i64;
        for _ in 0..100 {
            let t = now_ms();
            let after = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64;
            assert!(t >= prev, "now_ms went backwards: {t} < {prev}");
            assert!(t >= before);
            assert!(t <= after, "now_ms is in the future: {t} > {after}");
            prev = t;
        }
    }

    #[test]
    fn new_id_and_new_card_id_are_unique_nonempty_and_disjoint() {
        let ids: HashSet<String> = (0..2000).map(|_| new_id()).collect();
        let cards: HashSet<String> = (0..2000).map(|_| new_card_id()).collect();
        assert_eq!(ids.len(), 2000);
        assert_eq!(cards.len(), 2000);
        assert!(ids.iter().all(|i| !i.is_empty()));
        assert!(cards.iter().all(|i| !i.is_empty()));
        assert!(ids.is_disjoint(&cards));
        // No whitespace/format-breaking chars in minted ids.
        assert!(ids
            .iter()
            .chain(&cards)
            .all(|i| !i.contains(char::is_whitespace)));
    }
}
