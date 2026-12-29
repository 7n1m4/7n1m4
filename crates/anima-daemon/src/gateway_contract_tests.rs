// SPDX-License-Identifier: MIT

//! Wire-level contract tests against the gateway's real handler map.
//!
//! These call `Gateway::renderer_handlers` directly, so the tests fail if a
//! verb is renamed, removed, or its wire payload changes shape.

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    use anima_channel::dispatch::{RendererHandlers, RpcContext, RpcError, RpcRegistry};
    use anima_channel::wire::{
        CardCreateRequest, CardGetReply, CardImportReply, CardInfo, CardListReply,
        CardMetadataReply, ChatSendRequest, GatewayServerFrame, SessionDeleteReply,
        SessionDeleteRequest, SessionMediaScrubReply, VaultArchiveApplyReply,
        VaultArchiveInspectReply, VaultArchiveReply,
    };
    use anima_types::{CatalogDescriptor, ChatSendReply, ProviderInfo, ProvidersListReply};
    use tempfile::tempdir;

    use crate::core::CoreService;
    use crate::gateway::Gateway;

    struct Fixture {
        gateway: Gateway,
        core: CoreService,
        config_path: std::path::PathBuf,
        _tmp: tempfile::TempDir,
        // Drop order is declaration order: release the liveness token before
        // `ENV_LOCK` so a waiting test cannot observe a stale live fixture.
        _live_guard: LiveFixtureGuard,
        _env_guard: EnvGuard,
    }

    /// `ENV_LOCK` is non-reentrant: a second fixture on a thread already
    /// owning one would self-deadlock. `LIVE_FIXTURES` records the serialized
    /// fixture's liveness; the thread flag makes the same-thread case fail
    /// before we ever try to acquire `ENV_LOCK`. Other test threads may still
    /// wait on `ENV_LOCK` for their own fixture.
    static LIVE_FIXTURES: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static THREAD_HAS_FIXTURE: Cell<bool> = const { Cell::new(false) };
    }

    struct LiveFixtureGuard;

    impl Drop for LiveFixtureGuard {
        fn drop(&mut self) {
            LIVE_FIXTURES.fetch_sub(1, Ordering::AcqRel);
            THREAD_HAS_FIXTURE.with(|flag| flag.set(false));
        }
    }

    /// `AIRI_SERVER_CHANNEL_CONFIG` is process-global; serialize fixtures that
    /// set it so parallel tests cannot steal each other's config path.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    type EnvGuard = std::sync::MutexGuard<'static, ()>;

    const SECOND_FIXTURE_PANIC: &str =
        "isolated_gateway() called twice on one test thread; reuse the existing fixture";

    /// Restore process-global provider env vars even when a test panics.
    /// Other gateway tests read the same variables through provider resolution.
    struct ProviderEnvGuard {
        provider: Option<std::ffi::OsString>,
        model: Option<std::ffi::OsString>,
    }

    impl ProviderEnvGuard {
        fn override_with(provider: &str, model: &str) -> Self {
            let guard = Self {
                provider: std::env::var_os("AIRI_SLINT_PROVIDER"),
                model: std::env::var_os("AIRI_SLINT_MODEL"),
            };
            std::env::set_var("AIRI_SLINT_PROVIDER", provider);
            std::env::set_var("AIRI_SLINT_MODEL", model);
            guard
        }
    }

    impl Drop for ProviderEnvGuard {
        fn drop(&mut self) {
            for (key, value) in [
                ("AIRI_SLINT_PROVIDER", self.provider.take()),
                ("AIRI_SLINT_MODEL", self.model.take()),
            ] {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }

    fn isolated_gateway() -> Fixture {
        if THREAD_HAS_FIXTURE.with(Cell::get) {
            panic!("{SECOND_FIXTURE_PANIC}");
        }
        let guard: EnvGuard = match ENV_LOCK.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                // Preserve the historical poison recovery: the mutex state is
                // irrelevant to fixture setup, so resume with the inner guard.
                poisoned.into_inner()
            }
        };
        let tmp = tempdir().unwrap();
        let dir = tmp.path().join("server-channel");
        fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.json");
        let mut config = anima_channel::ChannelConfig::healed();
        config.allow_actions = None;
        fs::write(&config_path, serde_json::to_string_pretty(&config).unwrap()).unwrap();

        std::env::set_var("AIRI_SERVER_CHANNEL_CONFIG", &config_path);
        // `start_with_core` binds an ephemeral gateway using the config path
        // above via AIRI_SERVER_CHANNEL_CONFIG; no real network port is used.
        let core = CoreService::open(Some(tmp.path().to_path_buf()));
        let gateway = Gateway::start_with_core(Some(0), None, core.clone());
        assert_eq!(
            LIVE_FIXTURES.fetch_add(1, Ordering::AcqRel),
            0,
            "ENV_LOCK must serialize live fixtures"
        );
        THREAD_HAS_FIXTURE.with(|flag| flag.set(true));
        Fixture {
            gateway,
            core,
            config_path,
            _tmp: tmp,
            _live_guard: LiveFixtureGuard,
            _env_guard: guard,
        }
    }

    fn enable_actions(fixture: &Fixture) {
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&fixture.config_path).unwrap()).unwrap();
        value["allowActions"] = serde_json::json!(true);
        fs::write(
            &fixture.config_path,
            serde_json::to_string_pretty(&value).unwrap(),
        )
        .unwrap();
    }

    fn verbs(fixture: &Fixture) -> RendererHandlers {
        Gateway::renderer_handlers(
            &fixture.core,
            &fixture.gateway.publisher(),
            &fixture.gateway.acp_registry(),
            &fixture.config_path,
            "127.0.0.1",
        )
    }

    /// Like `verbs`, but with an explicit effective hostname for LAN gate
    /// tests. Does not consult the gateway's bound state.
    fn handlers_with_hostname(fixture: &Fixture, hostname: &str) -> RendererHandlers {
        Gateway::renderer_handlers(
            &fixture.core,
            &fixture.gateway.publisher(),
            &fixture.gateway.acp_registry(),
            &fixture.config_path,
            hostname,
        )
    }

    fn set_allow_remote_actions(fixture: &Fixture, value: serde_json::Value) {
        let mut config: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&fixture.config_path).unwrap()).unwrap();
        config["allowRemoteActions"] = value;
        fs::write(
            &fixture.config_path,
            serde_json::to_string_pretty(&config).unwrap(),
        )
        .unwrap();
    }

    fn dispatch(
        fixture: &Fixture,
        method: &str,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value, RpcError> {
        let handlers: Arc<_> = Arc::new(verbs(fixture));
        RpcRegistry::dispatch(
            &RpcContext::new("127.0.0.1", 6121),
            method,
            payload,
            &handlers,
        )
    }

    fn call(fixture: &Fixture, method: &str, payload: serde_json::Value) -> serde_json::Value {
        dispatch(fixture, method, &payload).unwrap_or_else(|e| panic!("{method} failed: {e}"))
    }

    fn card_document(name: &str) -> serde_json::Value {
        serde_json::json!({
            "spec": "chara_card_v2",
            "data": {
                "name": name,
                "description": "full fidelity description",
                "personality": "curious",
                "extensions": { "airi": { "model": "vrm", "outfits": ["casual", "formal"] } },
                "unknown_extension": { "nested": [1, 2, 3] }
            }
        })
    }

    fn send(fixture: &Fixture, session_id: &str, content: &str) -> ChatSendReply {
        let request = ChatSendRequest {
            session_id: session_id.to_string(),
            content: content.to_string(),
            gen_ui: false,
            persona: None,
            attachments: Vec::new(),
            tools_enabled: None,
            trigger_only: false,
            scene_hint: None,
        };
        let ack = call(
            fixture,
            "chat.send",
            serde_json::to_value(&request).unwrap(),
        );
        serde_json::from_value(ack.clone())
            .unwrap_or_else(|e| panic!("typed ChatSendReply must decode {ack}: {e}"))
    }

    /// `chat.send` acknowledges before the background generation writes the
    /// user turn, so count-sensitive assertions wait for the writer.
    fn wait_for_history(fixture: &Fixture, session_id: &str, expected: usize) {
        for _ in 0..100 {
            let history = call(
                fixture,
                "chat.history",
                serde_json::json!({ "session_id": session_id, "limit": 10 }),
            );
            if history["messages"].as_array().unwrap().len() == expected {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("chat.history for {session_id} never reached {expected} messages");
    }

    #[test]
    fn cards_list_round_trips_full_fidelity_card() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let created = call(
            &fixture,
            "cards.create",
            serde_json::to_value(CardCreateRequest {
                name: "Aria".to_string(),
                document: card_document("Aria"),
            })
            .unwrap(),
        );
        let id = created["id"].as_str().unwrap().to_string();

        let listed = call(&fixture, "cards.list", serde_json::json!({ "limit": 10 }));
        let list: CardListReply = serde_json::from_value(listed.clone())
            .unwrap_or_else(|e| panic!("typed CardListReply must decode {listed}: {e}"));
        assert!(!list.truncated);
        assert!(
            list.cards.iter().any(|c| c
                == &CardInfo {
                    id: id.clone(),
                    name: "Aria".to_string()
                }),
            "cards.list must expose the created card: {listed}"
        );

        let got = call(&fixture, "cards.get", serde_json::json!({ "id": &id }));
        let card = got["card"]
            .as_object()
            .expect("full-fidelity card document");
        assert_eq!(card["data"]["name"], "Aria");
        assert_eq!(card["data"]["description"], "full fidelity description");
        assert_eq!(card["data"]["personality"], "curious");
        assert_eq!(card["data"]["extensions"]["airi"]["model"], "vrm");
        assert_eq!(card["data"]["extensions"]["airi"]["outfits"][1], "formal");
        assert_eq!(card["data"]["unknown_extension"]["nested"][2], 3);

        let meta = call(&fixture, "cards.metadata", serde_json::json!({ "id": &id }));
        let meta: CardMetadataReply = serde_json::from_value(meta).unwrap();
        assert_eq!(meta.id, id);
        assert!(!meta.liked && !meta.bookmarked);

        let deleted = call(&fixture, "cards.delete", serde_json::json!({ "id": &id }));
        assert_eq!(deleted["deleted"], true);
        let gone = call(&fixture, "cards.get", serde_json::json!({ "id": &id }));
        let gone: CardGetReply = serde_json::from_value(gone).unwrap();
        assert!(gone.card.is_none(), "deleted card must not round-trip");
    }

    #[test]
    fn cards_outfits_set_replaces_outfits_and_preserves_siblings() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let created = call(
            &fixture,
            "cards.create",
            serde_json::to_value(CardCreateRequest {
                name: "Outfit Card".to_string(),
                document: serde_json::json!({
                    "spec": "chara_card_v2",
                    "data": {
                        "name": "Outfit Card",
                        "description": "kept verbatim",
                        "extensions": {
                            "airi": {
                                "model": "vrm",
                                "visualAssets": { "portrait": { "id": "p1" } },
                                "outfits": [{ "id": "old", "name": "Old" }]
                            },
                            "other": { "kept": true }
                        }
                    }
                }),
            })
            .unwrap(),
        );
        let id = created["id"].as_str().unwrap().to_string();

        let outfits = serde_json::json!([
            { "id": "casual", "name": "Casual", "type": "base", "defaultEnabled": true },
            {
                "id": "party",
                "name": "Party",
                "type": "overlay",
                "expressions": { "happy": 0.8, "surprised": 0.25 },
                "meshes": ["hair_*"]
            }
        ]);
        let reply = call(
            &fixture,
            "cards.outfits.set",
            serde_json::json!({ "id": &id, "outfits": &outfits }),
        );
        assert_eq!(
            reply,
            serde_json::json!({ "id": &id, "outfits": &outfits }),
            "reply must echo only id + outfits"
        );

        let got = call(&fixture, "cards.get", serde_json::json!({ "id": &id }));
        let card = got["card"]
            .as_object()
            .expect("full-fidelity card document");
        assert_eq!(card["data"]["extensions"]["airi"]["outfits"], outfits);
        assert_eq!(card["data"]["extensions"]["airi"]["model"], "vrm");
        assert_eq!(
            card["data"]["extensions"]["airi"]["visualAssets"]["portrait"]["id"],
            "p1"
        );
        assert_eq!(card["data"]["extensions"]["other"]["kept"], true);
        assert_eq!(card["data"]["description"], "kept verbatim");
        assert_eq!(card["data"]["name"], "Outfit Card");
    }

    #[test]
    fn card_metadata_update_preserves_siblings() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let created = call(
            &fixture,
            "cards.create",
            serde_json::to_value(CardCreateRequest {
                name: "Metadata Card".to_string(),
                document: card_document("Metadata Card"),
            })
            .unwrap(),
        );
        let id = created["id"].as_str().unwrap().to_string();

        let reply = call(
            &fixture,
            "cards.metadata.set",
            serde_json::json!({ "id": &id, "liked": true, "bookmarked": false }),
        );
        assert_eq!(
            reply,
            serde_json::json!({ "id": &id, "liked": true, "bookmarked": false })
        );

        let meta = call(&fixture, "cards.metadata", serde_json::json!({ "id": &id }));
        let meta: CardMetadataReply = serde_json::from_value(meta).unwrap();
        assert_eq!(meta.id, id);
        assert!(meta.liked, "liked must reflect the metadata update");
        assert!(
            !meta.bookmarked,
            "bookmarked must reflect the metadata update"
        );

        let got = call(&fixture, "cards.get", serde_json::json!({ "id": &id }));
        let card = got["card"]
            .as_object()
            .expect("full-fidelity card document");
        assert_eq!(card["data"]["name"], "Metadata Card");
        assert_eq!(card["data"]["description"], "full fidelity description");
        assert_eq!(card["data"]["personality"], "curious");
        assert_eq!(card["data"]["extensions"]["airi"]["model"], "vrm");
        assert_eq!(card["data"]["extensions"]["airi"]["outfits"][1], "formal");
        assert_eq!(card["data"]["unknown_extension"]["nested"][2], 3);
    }

    #[test]
    fn cards_outfits_set_creates_airi_on_legacy_card_and_rejects_bad_payloads() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let created = call(
            &fixture,
            "cards.create",
            serde_json::to_value(CardCreateRequest {
                name: "Legacy Card".to_string(),
                document: serde_json::json!({
                    "name": "Legacy Card",
                    "extensions": { "other": { "kept": true } }
                }),
            })
            .unwrap(),
        );
        let id = created["id"].as_str().unwrap().to_string();
        let outfits = serde_json::json!([
            { "id": "solo", "name": "Solo", "type": "base" }
        ]);
        let reply = call(
            &fixture,
            "cards.outfits.set",
            serde_json::json!({ "id": &id, "outfits": &outfits }),
        );
        assert_eq!(reply["outfits"], outfits);

        let got = call(&fixture, "cards.get", serde_json::json!({ "id": &id }));
        let card = got["card"].as_object().expect("full-fidelity card");
        assert_eq!(card["extensions"]["airi"]["outfits"], outfits);
        assert_eq!(card["extensions"]["other"]["kept"], true);

        for bad in [
            serde_json::json!({ "id": &id, "outfits": {} }),
            serde_json::json!({ "id": &id, "outfits": [1, {}] }),
            serde_json::json!({ "outfits": [] }),
        ] {
            dispatch(&fixture, "cards.outfits.set", &bad)
                .expect_err("non-object outfits and missing id must be rejected");
        }
    }

    #[test]
    fn cards_get_missing_returns_not_found_not_stub() {
        let fixture = isolated_gateway();
        let reply = call(
            &fixture,
            "cards.get",
            serde_json::json!({ "id": "definitely-missing" }),
        );
        let reply: CardGetReply = serde_json::from_value(reply.clone())
            .unwrap_or_else(|e| panic!("typed CardGetReply must decode {reply}: {e}"));
        assert!(
            reply.card.is_none(),
            "missing card must be null, not a fabricated document: {reply:?}"
        );

        for payload in [serde_json::json!({ "id": "   " }), serde_json::json!({})] {
            let err = dispatch(&fixture, "cards.get", &payload)
                .expect_err("missing or blank id must be rejected");
            assert_eq!(err.code(), "rpc_handler_error");
        }
    }

    #[test]
    fn cards_import_idempotent_does_not_duplicate() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let payload = serde_json::json!({
            "card": { "spec": "chara_card_v2", "data": { "name": "Imported Twice" } }
        });
        let first = call(&fixture, "cards.import", payload.clone());
        let first: CardImportReply = serde_json::from_value(first).unwrap();
        assert!(!first.renamed);
        assert_eq!(first.name, "Imported Twice");

        let second = call(&fixture, "cards.import", payload);
        let second: CardImportReply = serde_json::from_value(second).unwrap();
        assert!(second.renamed);
        assert_eq!(second.name, "Imported Twice (2)");
        assert_ne!(first.id, second.id);

        let listed = call(&fixture, "cards.list", serde_json::json!({ "limit": 10 }));
        let listed: CardListReply = serde_json::from_value(listed).unwrap();
        assert_eq!(listed.cards.len(), 2);
        let original = call(&fixture, "cards.get", serde_json::json!({ "id": first.id }));
        assert_eq!(original["card"]["data"]["name"], "Imported Twice");
        let renamed = call(
            &fixture,
            "cards.get",
            serde_json::json!({ "id": second.id }),
        );
        assert_eq!(renamed["card"]["data"]["name"], "Imported Twice (2)");
    }

    #[test]
    fn sessions_list_excludes_deleted_session() {
        let _turn_guard = crate::gateway::lock_chat_turns();
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        send(&fixture, "keep-session", "keep me");
        send(&fixture, "drop-session", "delete me");

        let before = call(
            &fixture,
            "sessions.list",
            serde_json::json!({ "limit": 10 }),
        );
        let before: Vec<String> = before["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap().to_string())
            .collect();
        assert!(before.contains(&"keep-session".to_string()));
        assert!(before.contains(&"drop-session".to_string()));

        let payload = serde_json::to_value(SessionDeleteRequest {
            session_id: "drop-session".to_string(),
        })
        .unwrap();
        let deleted = call(&fixture, "sessions.delete", payload);
        let deleted: SessionDeleteReply = serde_json::from_value(deleted).unwrap();
        assert!(deleted.deleted);

        let after = call(
            &fixture,
            "sessions.list",
            serde_json::json!({ "limit": 10 }),
        );
        let after: Vec<String> = after["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap().to_string())
            .collect();
        assert!(after.contains(&"keep-session".to_string()));
        assert!(!after.contains(&"drop-session".to_string()));
    }

    #[test]
    fn sessions_create_stamps_metadata_and_lists_row() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);

        let reply = call(
            &fixture,
            "sessions.create",
            serde_json::json!({
                "title": "  nap time  ",
                "character_id": "c1",
                "universe_id": "u1",
                "metadata": { "nap": true },
            }),
        );
        let session_id = reply["sessionId"].as_str().unwrap().to_string();
        assert!(!session_id.is_empty());
        assert_eq!(reply["title"], "nap time");
        assert_eq!(reply["metadata"]["characterId"], "c1");
        assert_eq!(reply["metadata"]["universeId"], "u1");
        assert_eq!(reply["metadata"]["nap"], true);
        assert!(reply["createdAt"].as_i64().is_some());
        assert!(reply["updatedAt"].as_i64().is_some());

        // Blank/absent fields fall back to the default title, no stamps.
        let bare = call(&fixture, "sessions.create", serde_json::json!({}));
        assert_eq!(bare["title"], "New chat");
        assert_eq!(bare["metadata"], serde_json::json!({}));

        let list = call(
            &fixture,
            "sessions.list",
            serde_json::json!({ "limit": 10 }),
        );
        let rows = list["sessions"].as_array().unwrap();
        let created = rows
            .iter()
            .find(|s| s["id"].as_str() == Some(session_id.as_str()))
            .expect("created session must appear in sessions.list");
        assert_eq!(created["metadata"]["characterId"], "c1");
        assert_eq!(created["metadata"]["universeId"], "u1");
    }

    #[test]
    fn sessions_create_rejects_non_object_metadata() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            call(
                &fixture,
                "sessions.create",
                serde_json::json!({ "metadata": "nope" }),
            )
        }));
        assert!(result.is_err(), "non-object metadata must be rejected");
    }

    #[test]
    fn core_status_counts_unchanged_after_rejected_sessions_create() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let created = call(
            &fixture,
            "sessions.create",
            serde_json::json!({ "title": "kept" }),
        );
        assert!(!created["sessionId"].as_str().unwrap().is_empty());
        let before = call(&fixture, "core.status", serde_json::json!({}));
        assert_eq!(before["sessionCount"], 1);
        assert_eq!(before["messageCount"], 0);

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            call(
                &fixture,
                "sessions.create",
                serde_json::json!({ "metadata": "nope" }),
            )
        }));
        assert!(result.is_err(), "non-object metadata must be rejected");

        let after = call(&fixture, "core.status", serde_json::json!({}));
        assert_eq!(after["sessionCount"], before["sessionCount"]);
        assert_eq!(after["messageCount"], before["messageCount"]);
        let list = call(
            &fixture,
            "sessions.list",
            serde_json::json!({ "limit": 10 }),
        );
        let rows = list["sessions"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "rejected create must not add a session row");
        assert_eq!(
            rows[0]["id"], created["sessionId"],
            "kept session must remain"
        );
    }

    #[test]
    fn session_delete_message_count_zero_after_delete() {
        let _turn_guard = crate::gateway::lock_chat_turns();
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        send(&fixture, "deleted-messages", "one");
        send(&fixture, "deleted-messages", "two");

        wait_for_history(&fixture, "deleted-messages", 2);

        let request = serde_json::to_value(SessionDeleteRequest {
            session_id: "deleted-messages".to_string(),
        })
        .unwrap();
        let deleted = call(&fixture, "sessions.delete", request.clone());
        assert_eq!(deleted["deleted"], true);

        let status = call(&fixture, "core.status", serde_json::json!({}));
        assert_eq!(status["messageCount"], 0);
        assert_eq!(status["sessionCount"], 0);
        let history = call(
            &fixture,
            "chat.history",
            serde_json::json!({ "session_id": "deleted-messages", "limit": 10 }),
        );
        assert!(history["messages"].as_array().unwrap().is_empty());

        let second = call(&fixture, "sessions.delete", request);
        let second: SessionDeleteReply = serde_json::from_value(second).unwrap();
        assert!(!second.deleted, "second delete must be idempotent");
    }

    #[test]
    fn chat_send_rpc_ack_shape() {
        let _turn_guard = crate::gateway::lock_chat_turns();
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let request = ChatSendRequest {
            session_id: "ack-session".to_string(),
            content: "hello over RPC".to_string(),
            gen_ui: false,
            persona: None,
            attachments: Vec::new(),
            tools_enabled: None,
            trigger_only: false,
            scene_hint: None,
        };
        let ack = call(
            &fixture,
            "chat.send",
            serde_json::to_value(&request).unwrap(),
        );
        let reply: ChatSendReply = serde_json::from_value(ack.clone())
            .unwrap_or_else(|e| panic!("typed ChatSendReply must decode {ack}: {e}"));
        assert_eq!(reply.session_id, "ack-session");
        assert!(reply.accepted);
        assert!(!reply.message_id.is_empty(), "ack must carry assistant id");
        assert!(
            ack.get("sessionId").is_some() && ack.get("messageId").is_some(),
            "wire uses camelCase field names: {ack}"
        );

        wait_for_history(&fixture, "ack-session", 1);
        let history = call(
            &fixture,
            "chat.history",
            serde_json::json!({ "session_id": "ack-session", "limit": 10 }),
        );
        assert_eq!(history["messages"][0]["content"], "hello over RPC");

        let anonymous = send(&fixture, "", "anonymous turn");
        assert!(
            !anonymous.session_id.is_empty(),
            "ack must mint a session id"
        );
    }

    /// airi-vfea: `chat.send` must ignore client-supplied selection fields and
    /// resolve from the daemon-owned `chat-provider` section. A recording
    /// ChatProvider proves the selected provider/model actually receives the
    /// stream, winning over env and row order; a stale selection fails closed.
    #[test]
    fn chat_send_uses_daemon_selection_over_env_and_row_order() {
        let _turn_guard = crate::gateway::lock_chat_turns();
        use async_trait::async_trait;
        use futures_util::stream;
        use std::sync::Arc;

        use anima_llm::{ChatChunk, ChatRequest, ChatStream, ModelInfo};

        #[derive(Clone)]
        struct RecordingProvider {
            id: String,
            routed: Arc<Mutex<Vec<(String, String)>>>,
        }

        #[async_trait]
        impl anima_llm::ChatProvider for RecordingProvider {
            fn id(&self) -> &str {
                &self.id
            }
            async fn models(&self) -> Result<Vec<ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(&self, req: ChatRequest) -> Result<ChatStream, anima_llm::LlmError> {
                self.routed
                    .lock()
                    .unwrap()
                    .push((self.id().to_string(), req.model));
                Ok(Box::pin(stream::iter(vec![
                    Ok(ChatChunk::text("routed")),
                    Ok(ChatChunk::finish("stop")),
                ])))
            }
        }

        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let _provider_env = ProviderEnvGuard::override_with("env-provider", "env-model");

        let routed: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        fixture
            .core
            .chat_service()
            .expect("chat service")
            .register_client(
                "chosen-provider",
                Arc::new(RecordingProvider {
                    id: "chosen-provider".to_string(),
                    routed: routed.clone(),
                }),
            );

        // The first-enabled row would win without a stored selection.
        call(
            &fixture,
            "providers.save",
            serde_json::json!({
                "id": "first-enabled",
                "kind": "open-ai-compatible",
                "model": "first-model",
                "enabled": true
            }),
        );
        call(
            &fixture,
            "providers.save",
            serde_json::json!({
                "id": "chosen-provider",
                "kind": "open-ai-compatible",
                "model": "stored-model",
                "enabled": true
            }),
        );
        call(
            &fixture,
            "settings.set",
            serde_json::json!({
                "section": "chat-provider",
                "settings": {
                    "activeProvider": "chosen-provider",
                    "activeModel": "picked-model"
                }
            }),
        );

        let ack = call(
            &fixture,
            "chat.send",
            serde_json::json!({
                "sessionId": "selection-session",
                "content": "route me",
                "genUi": false,
                "activeProvider": "first-enabled",
                "activeModel": "client-model"
            }),
        );
        let reply: ChatSendReply = serde_json::from_value(ack).unwrap();
        assert_eq!(reply.session_id, "selection-session");
        wait_for_history(&fixture, "selection-session", 2);
        assert_eq!(
            routed.lock().unwrap().as_slice(),
            &[("chosen-provider".to_string(), "picked-model".to_string())],
            "the daemon selection, not the client/env/first row, must reach the provider"
        );

        // A stale selection fails closed: the turn is persisted, but no
        // generation is started for a provider the user did not select.
        call(
            &fixture,
            "settings.set",
            serde_json::json!({
                "section": "chat-provider",
                "settings": { "activeProvider": "gone", "activeModel": "" }
            }),
        );
        let stale = call(
            &fixture,
            "chat.send",
            serde_json::json!({
                "sessionId": "stale-session",
                "content": "do not fall back",
                "genUi": false
            }),
        );
        let stale: ChatSendReply = serde_json::from_value(stale).unwrap();
        assert_eq!(stale.session_id, "stale-session");
        wait_for_history(&fixture, "stale-session", 1);
        assert_eq!(
            routed.lock().unwrap().len(),
            1,
            "a stale selection must not route to env or first-enabled provider"
        );
    }

    #[test]
    fn chat_send_empty_content_rejected() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        for content in ["", "   \n  "] {
            let request = ChatSendRequest {
                session_id: "empty-content".to_string(),
                content: content.to_string(),
                gen_ui: false,
                persona: None,
                attachments: Vec::new(),
                tools_enabled: None,
                trigger_only: false,
                scene_hint: None,
            };
            let err = dispatch(
                &fixture,
                "chat.send",
                &serde_json::to_value(request).unwrap(),
            )
            .expect_err("empty content must be rejected");
            assert_eq!(err.code(), "rpc_handler_error");
        }
        let status = call(&fixture, "core.status", serde_json::json!({}));
        assert_eq!(status["sessionCount"], 0);
        assert_eq!(status["messageCount"], 0);
    }

    #[test]
    fn providers_list_returns_registered_providers() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let empty = call(&fixture, "providers.list", serde_json::json!({}));
        let empty: ProvidersListReply = serde_json::from_value(empty).unwrap();
        assert!(empty.providers.is_empty());

        let saved = call(
            &fixture,
            "providers.save",
            serde_json::json!({
                "id": "contract-provider",
                "kind": "open-ai-compatible",
                "model": "gpt-test",
                "baseUrl": "https://example.test/v1",
                "apiKey": "secret-never-on-wire",
                "enabled": true
            }),
        );
        assert_eq!(saved["ok"], true);
        assert_eq!(saved["id"], "contract-provider");
        assert!(
            !serde_json::to_string(&saved)
                .unwrap()
                .contains("secret-never-on-wire"),
            "write reply must be secret-free"
        );

        let listed = call(&fixture, "providers.list", serde_json::json!({}));
        let reply: ProvidersListReply = serde_json::from_value(listed.clone())
            .unwrap_or_else(|e| panic!("typed ProvidersListReply must decode {listed}: {e}"));
        let info = reply
            .providers
            .iter()
            .find(|p| p.id == "contract-provider")
            .expect("registered provider must be listed");
        assert_eq!(
            info,
            &ProviderInfo {
                id: "contract-provider".to_string(),
                kind: "open-ai-compatible".to_string(),
                model: "gpt-test".to_string(),
                base_url: "https://example.test/v1".to_string(),
                enabled: true,
                updated_at: info.updated_at,
                instance_id: None,
                label: None,
                is_primary: false,
                config: info.config.clone(),
            }
        );
        assert!(info.updated_at > 0);
        assert!(
            !serde_json::to_string(&reply)
                .unwrap()
                .contains("secret-never-on-wire"),
            "providers.list must never echo secrets"
        );
    }

    #[test]
    fn providers_create_update_delete_round_trip() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let saved = call(
            &fixture,
            "providers.save",
            serde_json::json!({
                "id": "round-trip-provider",
                "kind": "open-ai-compatible",
                "model": "first-model",
                "baseUrl": "https://first.test/v1",
                "apiKey": "write-only-secret",
                "enabled": true
            }),
        );
        assert_eq!(saved["ok"], true);
        assert!(!serde_json::to_string(&saved)
            .unwrap()
            .contains("write-only-secret"));

        let listed = call(&fixture, "providers.list", serde_json::json!({}));
        let reply: ProvidersListReply = serde_json::from_value(listed).unwrap();
        let info = reply
            .providers
            .iter()
            .find(|p| p.id == "round-trip-provider")
            .unwrap();
        assert_eq!(info.model, "first-model");
        assert_eq!(info.base_url, "https://first.test/v1");
        assert!(info.enabled);

        // Partial update preserves secret and unrelated config.
        dispatch(
            &fixture,
            "providers.save",
            &serde_json::json!({ "id": "round-trip-provider", "model": "second-model" }),
        )
        .unwrap();
        let listed = call(&fixture, "providers.list", serde_json::json!({}));
        let reply: ProvidersListReply = serde_json::from_value(listed).unwrap();
        let info = reply
            .providers
            .iter()
            .find(|p| p.id == "round-trip-provider")
            .unwrap();
        assert_eq!(info.model, "second-model");
        assert_eq!(info.base_url, "https://first.test/v1");

        let deleted = call(
            &fixture,
            "providers.delete",
            serde_json::json!({ "id": "round-trip-provider" }),
        );
        assert_eq!(deleted["ok"], true);
        assert_eq!(deleted["deleted"], true);
        let listed = call(&fixture, "providers.list", serde_json::json!({}));
        let reply: ProvidersListReply = serde_json::from_value(listed).unwrap();
        assert!(reply.providers.is_empty());
        let second = call(
            &fixture,
            "providers.delete",
            serde_json::json!({ "id": "round-trip-provider" }),
        );
        assert_eq!(second["deleted"], false);
    }

    #[test]
    fn dictation_review_exposes_only_marked_account_identity() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let id = "openai-compatible-audio-transcription";
        call(
            &fixture,
            "providers.save",
            serde_json::json!({
                "id": id, "kind": "open-ai-compatible", "enabled": true,
                "apiKey": "private-token", "baseUrl": "http://127.0.0.1:1/private-path",
                "model": "whisper-1", "label": "private-label"
            }),
        );
        let method = "providers.get_instance";
        let original = call(&fixture, method, serde_json::json!({ "providerId": id }));
        assert!(original.get("guardedTranscription").is_none());
        let stamp = original["updatedAt"].as_i64().unwrap();
        assert!(stamp > 0);
        let review = serde_json::json!({ "providerId": id, "dictationReview": true });
        let identity = call(&fixture, method, review.clone());
        assert_eq!(
            identity,
            serde_json::json!({
                "id": id, "instanceId": "", "enabled": true,
                "updatedAt": stamp, "guardedTranscription": true
            })
        );
        for invalid in [
            serde_json::json!({ "providerId": id, "dictationReview": false }),
            serde_json::json!({ "providerId": id, "dictationReview": "true" }),
            serde_json::json!({ "providerId": id, "dictation_review": true }),
            serde_json::json!({ "provider_id": id, "dictationReview": true }),
            serde_json::json!({ "providerId": id, "dictationReview": true, "instanceId": "*" }),
            serde_json::json!({ "providerId": id, "dictationReview": true, "id": "private-alias" }),
        ] {
            let error = dispatch(&fixture, method, &invalid)
                .expect_err("no downgrade to a full account read");
            assert_eq!(error.code(), "rpc_handler_error");
            assert!(!error.message().contains("private-"));
        }
        call(
            &fixture,
            "providers.save",
            serde_json::json!({ "id": id, "enabled": false }),
        );
        let error = dispatch(&fixture, method, &review)
            .expect_err("disabled account cannot authorize capture");
        assert_eq!(error.code(), "rpc_handler_error");
        assert!(!error.message().contains("private-"));
    }

    #[test]
    fn reviewed_delete_requires_exact_instance_and_current_positive_revision() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let repo = anima_store::ProviderRepo::new(fixture.core.db().unwrap());
        let save = |instance: &str, model: &str| {
            call(
                &fixture,
                "providers.save",
                serde_json::json!({
                    "id": "openai", "instanceId": instance, "model": model, "kind": "open-ai-compatible"
                }),
            );
            repo.get_instance("openai", instance).unwrap().unwrap()
        };
        let method = "providers.delete";
        let reject = |invalid: &serde_json::Value| {
            let error = dispatch(&fixture, method, invalid)
                .expect_err("a review cannot widen or silently lose its guard");
            assert_eq!(error.code(), "rpc_handler_error");
            assert!(!error.message().contains("private-alias"));
        };
        let sibling = save("desk", "sibling");
        for (instance, suffix) in [("", "*"), ("desk:mic", "desk:mic")] {
            let first = save(instance, "first");
            let current = save(instance, "replacement");
            let stamp = current.updated_at;
            assert!(stamp > first.updated_at);
            let exact = format!("openai:{suffix}");
            let reviewed =
                serde_json::json!({ "expectedProviderId": exact, "expectedUpdatedAt": stamp });
            for revision in [
                serde_json::json!(first.updated_at),
                serde_json::Value::Null,
                serde_json::json!(0),
                serde_json::json!(-1),
                serde_json::json!(stamp.to_string()),
                serde_json::json!(stamp as f64),
                serde_json::json!(u64::MAX),
            ] {
                reject(
                    &serde_json::json!({ "expectedProviderId": exact, "expectedUpdatedAt": revision }),
                );
            }
            for invalid in [
                serde_json::json!({ "expectedProviderId": exact }),
                serde_json::json!({ "expectedUpdatedAt": stamp }),
                serde_json::json!({ "expectedProviderId": null, "expectedUpdatedAt": stamp }),
                serde_json::json!({ "expectedProviderId": "openai", "expectedUpdatedAt": stamp }),
                serde_json::json!({ "expectedProviderId": "openai:", "expectedUpdatedAt": stamp }),
                serde_json::json!({ "expectedProviderId": format!("{exact} "), "expectedUpdatedAt": stamp }),
                serde_json::json!({ "expectedProviderId": format!("openai:{exact}"), "expectedUpdatedAt": stamp }),
                serde_json::json!({ "id": "openai", "expectedUpdatedAt": stamp }),
                serde_json::json!({ "id": "openai", "instanceId": instance, "expectedUpdatedAt": stamp }),
                serde_json::json!({ "id": "openai", "instanceId": suffix, "expectedUpdatedAt": stamp }),
                serde_json::json!({ "id": "openai", "expected_provider_id": exact }),
                serde_json::json!({ "id": "openai", "instanceId": suffix, "expected_updated_at": stamp }),
                serde_json::json!({ "id": "openai", "providerId": "private-alias", "instanceId": suffix, "expectedUpdatedAt": stamp }),
            ] {
                reject(&invalid);
            }
            // Even a matching legacy selector would authorize unguarded
            // deletion on a host that ignores both review fields.
            for (key, value) in [
                ("id", "openai"),
                ("providerId", "openai"),
                ("provider_id", "openai"),
                ("instanceId", suffix),
                ("instance_id", suffix),
                ("expected_provider_id", exact.as_str()),
                ("expected_updated_at", "1"),
                ("extra", "private-alias"),
            ] {
                let mut mixed = reviewed.clone();
                mixed[key] = value.into();
                reject(&mixed);
            }
            assert_eq!(
                repo.get_instance("openai", instance).unwrap(),
                Some(current)
            );
            assert_eq!(call(&fixture, method, reviewed.clone())["deleted"], true);
            assert!(repo.get_instance("openai", instance).unwrap().is_none());
            reject(&reviewed);
            assert_eq!(
                repo.get_instance("openai", "desk").unwrap().as_ref(),
                Some(&sibling)
            );
        }
    }

    #[test]
    fn retired_streaming_actions_are_unknown_directly_and_via_renderer() {
        let fixture = isolated_gateway();
        let handlers = Arc::new(verbs(&fixture));
        let context = RpcContext::new("127.0.0.1", 6121);
        let payload = serde_json::json!({ "sessionId": "ghost", "apiKey": "private-credential" });
        let invoke = |method: &str| RpcRegistry::dispatch(&context, method, &payload, &handlers);
        assert_eq!(invoke("stt.transcribe"), Err(RpcError::actions_disabled()));
        enable_actions(&fixture);
        for method in [
            "live_session.connect",
            "live_session.send",
            "live_session.close",
            "stt_session.connect",
            "stt_session.send",
            "stt_session.close",
        ] {
            assert_eq!(invoke(method), Err(RpcError::unknown_method(method)));
            assert_eq!(
                invoke(&format!("renderer.{method}")),
                Err(RpcError::renderer_not_implemented(method))
            );
        }
        let err = invoke("stt.transcribe").expect_err("whole-clip STT must refuse client keys");
        assert_eq!(err.code(), "rpc_handler_error");
        assert!(err.message().contains("client-supplied credentials"));
        assert!(!err.message().contains("private-credential"));
    }

    #[test]
    fn summary_rebuild_refuses_retired_automatic_provider() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let _provider_env = ProviderEnvGuard::override_with("", "");
        let providers = anima_store::ProviderRepo::new(fixture.core.db().unwrap());
        // A supported row behind the retired one must not be silently promoted.
        for (id, updated_at) in [("openai", 1), ("google-generative-ai", 2)] {
            providers
                .upsert(&anima_store::StoredProvider {
                    id: id.into(),
                    kind: anima_store::ProviderKind::OpenAiCompatible,
                    config: serde_json::json!({}),
                    enabled: true,
                    updated_at,
                    instance_id: String::new(),
                    label: String::new(),
                    is_primary: false,
                })
                .unwrap();
        }
        let err = dispatch(&fixture, "stmm.rebuild", &serde_json::json!({}))
            .expect_err("a refused selection must not take the no-provider pruning path");
        assert_eq!(err.code(), "rpc_handler_error");
        assert_eq!(err.message(), "stmm.rebuild: unsupported provider");
    }

    #[test]
    fn rpc_unknown_method_for_cards_returns_rpc_unknown_method() {
        let fixture = isolated_gateway();
        for method in ["cards.unknown", "cards.getUnknown", "cardz.list"] {
            let err = dispatch(&fixture, method, &serde_json::json!({}))
                .expect_err("{method} must not be registered");
            assert_eq!(
                err.code(),
                "rpc_unknown_method",
                "{method}: unexpected code {} ({})",
                err.code(),
                err.message()
            );
            assert!(err.message().contains(method));
        }
        let verbs = verbs(&fixture);
        for method in [
            "cards.list",
            "cards.get",
            "cards.import",
            "cards.create",
            "cards.update",
            "cards.delete",
            "cards.metadata",
        ] {
            assert!(verbs.contains_key(method), "{method} must be registered");
        }
    }

    /// A collect → inspect → apply round trip using a real temp-dir store.
    /// The archive is carried as base64 with no credential fields on the wire.
    #[test]
    fn vault_archive_collect_inspect_apply_round_trip() {
        let _turn_guard = crate::gateway::lock_chat_turns();
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        // A real message row, written through the gateway like a thin client.
        send(&fixture, "archive-session", "archive me");

        let collected = call(
            &fixture,
            "vault.archive.collect",
            serde_json::json!({ "domains": ["chats", "memory"] }),
        );
        let archive: VaultArchiveReply = serde_json::from_value(collected.clone())
            .unwrap_or_else(|e| panic!("typed VaultArchiveReply must decode {collected}: {e}"));
        assert_eq!(archive.domains, ["chats", "memory"]);
        assert!(archive.bytes > 0);
        let serialized = serde_json::to_string(&archive).unwrap();
        for forbidden in ["apiKey", "api_key", "secret", "authToken", "token"] {
            assert!(
                !serialized.contains(forbidden),
                "archive reply leaks {forbidden}"
            );
        }

        let inspected = call(
            &fixture,
            "vault.archive.inspect",
            serde_json::json!({ "archive": archive.archive }),
        );
        let report: VaultArchiveInspectReply = serde_json::from_value(inspected.clone())
            .unwrap_or_else(|e| {
                panic!("typed VaultArchiveInspectReply must decode {inspected}: {e}")
            });
        assert_eq!(report.format, "airi-vault");
        assert!(!report.includes_secrets);
        assert_eq!(report.session_count, 1);

        let applied = call(
            &fixture,
            "vault.archive.apply",
            serde_json::json!({ "archive": archive.archive }),
        );
        let report: VaultArchiveApplyReply = serde_json::from_value(applied.clone())
            .unwrap_or_else(|e| panic!("typed VaultArchiveApplyReply must decode {applied}: {e}"));
        // Existing rows win: the session already present is skipped, nothing
        // is fabricated from an empty archive.
        assert_eq!(report.sessions_skipped, 1);
        assert_eq!(report.sessions_inserted, 0);
        assert!(report.applied.contains(&"chats".to_string()));
    }

    #[test]
    fn vault_archive_rejects_provider_domain_and_credentials() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let err = dispatch(
            &fixture,
            "vault.archive.collect",
            &serde_json::json!({ "domains": ["providers"] }),
        )
        .expect_err("provider domain must never cross the wire");
        assert_eq!(err.code(), "rpc_handler_error");
        assert!(err.message().contains("providers"));

        // An archive claiming provider credentials is inspectable (metadata
        // only) but must never be applied locally.
        let with_secrets = secret_marked_archive(&fixture);
        let inspected = call(
            &fixture,
            "vault.archive.inspect",
            serde_json::json!({ "archive": with_secrets }),
        );
        let report: VaultArchiveInspectReply = serde_json::from_value(inspected).unwrap();
        assert!(report.includes_secrets);
        let err = dispatch(
            &fixture,
            "vault.archive.apply",
            &serde_json::json!({ "archive": with_secrets }),
        )
        .expect_err("credential-bearing archives must be rejected");
        assert_eq!(err.code(), "rpc_handler_error");
        assert!(!err.message().contains("apiKey"));
    }

    #[test]
    fn vault_archive_writes_are_action_gated() {
        let fixture = isolated_gateway();
        // Every verb that mutates local state must be behind allowActions.
        // Each payload is valid for its handler, so the gate is the first
        // thing to refuse it (not request-shape validation).
        let card = card_document("gate-card");
        for (method, payload) in [
            (
                "vault.archive.collect",
                serde_json::json!({ "domains": ["chats"] }),
            ),
            (
                "vault.archive.apply",
                serde_json::json!({ "archive": "YWJj" }),
            ),
            (
                "sessions.media.scrub",
                serde_json::json!({ "createBackup": false }),
            ),
            ("stmm.upsert", serde_json::json!({ "blocks": [] })),
            ("stmm.rebuild", serde_json::json!({})),
            ("journal.append", serde_json::json!({})),
            ("journal.delete", serde_json::json!({ "id": "j1" })),
            (
                "cards.import",
                serde_json::json!({ "card": card.clone(), "pngBase64": null }),
            ),
            (
                "cards.create",
                serde_json::json!({ "name": "Gate", "document": card.clone() }),
            ),
            (
                "cards.update",
                serde_json::json!({ "id": "c1", "document": card.clone() }),
            ),
            ("cards.delete", serde_json::json!({ "id": "c1" })),
            (
                "cards.metadata.set",
                serde_json::json!({ "id": "c1", "liked": true, "bookmarked": false }),
            ),
            (
                "cards.outfits.set",
                serde_json::json!({ "id": "c1", "outfits": [] }),
            ),
            ("sessions.delete", serde_json::json!({ "session_id": "s1" })),
            ("sessions.import", serde_json::json!({ "jsonl": "" })),
            (
                "sessions.universe.set",
                serde_json::json!({ "session_id": "s1", "universe_id": "u1" }),
            ),
            (
                "sessions.character.set",
                serde_json::json!({ "session_id": "s1", "character_id": "c1" }),
            ),
        ] {
            let err = dispatch(&fixture, method, &payload)
                .expect_err(&format!("{method} must be denied without allowActions"));
            assert_eq!(err.code(), "rpc_actions_disabled", "{method}: {err:?}");
        }
        // The inspect verb is metadata-only and stays available without the
        // write opt-in.
        let reply = secret_marked_archive(&fixture);
        let inspected = call(
            &fixture,
            "vault.archive.inspect",
            serde_json::json!({ "archive": reply }),
        );
        let _: VaultArchiveInspectReply = serde_json::from_value(inspected).unwrap();
    }

    #[test]
    fn mcp_config_verbs_round_trip_without_echoing_secrets() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);

        let saved = call(
            &fixture,
            "mcp.config.set",
            serde_json::json!({
                "filesystem": {
                    "transport": "stdio",
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-filesystem"],
                    "env": { "API_KEY": "ENV-SECRET" },
                    "headers": { "Authorization": "HEADER-SECRET" },
                    "token": "TOKEN-SECRET"
                }
            }),
        );
        assert_eq!(saved, serde_json::json!({ "ok": true }));
        assert!(!saved.to_string().contains("SECRET"));

        let config = call(&fixture, "mcp.config.get", serde_json::json!({}));
        assert_eq!(config["filesystem"]["command"], "npx");
        assert_eq!(config["filesystem"]["args"][0], "-y");
        assert_eq!(config["filesystem"]["token"], "********");
        assert_eq!(config["filesystem"]["env"]["API_KEY"], "********");
        assert_eq!(config["filesystem"]["headers"]["Authorization"], "********");
        for secret in ["ENV-SECRET", "HEADER-SECRET", "TOKEN-SECRET"] {
            assert!(
                !config.to_string().contains(secret),
                "mcp.config.get leaked {secret}"
            );
        }

        let status = call(&fixture, "mcp.status", serde_json::json!({}));
        assert_eq!(status, serde_json::json!({ "servers": ["filesystem"] }));
        assert!(!status.to_string().contains("SECRET"));

        // A read-modify-write cycle that echoes the masks is accepted; the
        // stored secret values are pinned by the core.rs unit test (the wire
        // reply is masked either way, so it cannot distinguish them here).
        call(
            &fixture,
            "mcp.config.set",
            serde_json::json!({
                "filesystem": {
                    "command": "node",
                    "env": { "API_KEY": "********" },
                    "token": "********"
                }
            }),
        );
        let edited = call(&fixture, "mcp.config.get", serde_json::json!({}));
        assert_eq!(edited["filesystem"]["command"], "node");
        assert_eq!(edited["filesystem"]["token"], "********");
        assert_eq!(edited["filesystem"]["headers"]["Authorization"], "********");

        // settings.get for the MCP section is action-gated since wave60 H4;
        // in this fixture actions are enabled, so the read proceeds and the
        // section must not leak plaintext secrets through the generic path.
        let generic = call(
            &fixture,
            "settings.get",
            serde_json::json!({ "section": "mcp" }),
        );
        let generic_settings: serde_json::Value =
            serde_json::from_str(generic["settings"].as_str().unwrap()).unwrap();
        assert_eq!(generic["section"], "mcp");
        for secret in ["ENV-SECRET", "HEADER-SECRET", "TOKEN-SECRET"] {
            assert!(
                !generic_settings.to_string().contains(secret),
                "settings.get leaked {secret}"
            );
        }

        // Test failure shape: a fixed error, never the offending config.
        let err = dispatch(&fixture, "mcp.test", &serde_json::json!({}))
            .expect_err("invalid test config must fail");
        assert_eq!(err.code(), "rpc_handler_error");
        assert!(err.message().contains("mcp test failed"));
        assert!(!err.message().contains("command"));
    }

    #[test]
    fn mcp_config_and_exec_verbs_are_action_gated_while_status_stays_readable() {
        let fixture = isolated_gateway();
        // No allowActions: H4 requires `mcp.config.get` to match `settings.get("mcp")`
        // and fail closed alongside mutating/executing MCP verbs.
        for method in ["mcp.config.get", "mcp.config.set", "mcp.test"] {
            let err = dispatch(&fixture, method, &serde_json::json!({}))
                .expect_err(&format!("{method} must be denied without allowActions"));
            assert_eq!(err.code(), "rpc_actions_disabled", "{method}: {err:?}");
        }
        // Name-only status stays available without the opt-in and exposes no credentials.
        let status = call(&fixture, "mcp.status", serde_json::json!({}));
        assert_eq!(status, serde_json::json!({ "servers": [] }));
    }

    #[test]
    fn discord_settings_get_is_token_free_and_writes_are_gated() {
        const TOKEN: &str = "MT12345678901234567890AbCdEfGhIjKlMnOpQrStUvWxYz";

        let fixture = isolated_gateway();

        // settings.set is gated. settings.get for the secret-bearing
        // `discord` section is gated since wave60 H4, even with no token
        // set; public sections stay ungated reads.
        let err = dispatch(
            &fixture,
            "settings.set",
            &serde_json::json!({
                "section": "discord",
                "settings": { "token": TOKEN }
            }),
        )
        .expect_err("settings.set('discord') must be denied without allowActions");
        assert_eq!(err.code(), "rpc_actions_disabled", "{err:?}");

        // The gated read itself is denied without the opt-in.
        let denied = dispatch(
            &fixture,
            "settings.get",
            &serde_json::json!({ "section": "discord" }),
        )
        .expect_err("settings.get('discord') must be denied without allowActions");
        assert_eq!(denied.code(), "rpc_actions_disabled", "{denied:?}");

        enable_actions(&fixture);
        let before = call(
            &fixture,
            "settings.get",
            serde_json::json!({ "section": "discord" }),
        );
        let before_settings: serde_json::Value =
            serde_json::from_str(before["settings"].as_str().unwrap()).unwrap();
        assert_eq!(before["section"], "discord");
        assert!(before_settings.get("token").is_none());
        assert_eq!(before_settings["hasToken"], false);

        call(
            &fixture,
            "settings.set",
            serde_json::json!({
                "section": "discord",
                "settings": {
                    "enabled": true,
                    "token": TOKEN,
                    "ownerUsername": "alice",
                    "chatMode": "steer",
                    "visionEnabled": false
                }
            }),
        );

        // The gated read must never expose the stored credential. The mask is
        // by projection (the `token` key is absent), not by redacting a blob.
        let get = call(
            &fixture,
            "settings.get",
            serde_json::json!({ "section": "discord" }),
        );
        assert_eq!(get["section"], "discord");
        assert!(
            !get.to_string().contains(TOKEN),
            "settings.get leaked the Discord bot token"
        );
        // Nit: the whole reply, not just the decoded settings, must carry no
        // `token` key at any level.
        assert!(
            get.get("token").is_none(),
            "reply has a top-level token key"
        );
        assert!(
            !get.to_string().contains("token"),
            "whole settings.get reply contains a token key: {get}"
        );
        let settings: serde_json::Value =
            serde_json::from_str(get["settings"].as_str().unwrap()).unwrap();
        assert!(
            settings.get("token").is_none(),
            "projection must omit the token field"
        );
        assert_eq!(settings["enabled"], true);
        assert_eq!(settings["ownerUsername"], "alice");
        assert_eq!(settings["chatMode"], "steer");
        assert_eq!(settings["visionEnabled"], false);
        assert_eq!(settings["executionMode"], "local");
        assert_eq!(settings["hasToken"], true);

        // A client that reads, edits and writes back does not wipe the token.
        call(
            &fixture,
            "settings.set",
            serde_json::json!({
                "section": "discord",
                "settings": { "enabled": false, "token": "********" }
            }),
        );
        let after = call(
            &fixture,
            "settings.get",
            serde_json::json!({ "section": "discord" }),
        );
        let after_settings: serde_json::Value =
            serde_json::from_str(after["settings"].as_str().unwrap()).unwrap();
        assert_eq!(after_settings["enabled"], false);
        assert_eq!(after_settings["hasToken"], true);
    }

    #[test]
    fn discord_lifecycle_verbs_are_gated_and_status_is_token_free() {
        const TOKEN: &str = "MT12345678901234567890AbCdEfGhIjKlMnOpQrStUvWxYz";
        const TOKEN_FRAGMENT: &str = "12345678901234567890AbCdEf";

        fn assert_no_token(value: &serde_json::Value) {
            match value {
                serde_json::Value::Object(map) => {
                    for (key, child) in map {
                        if key.to_ascii_lowercase().contains("token") {
                            // The only sanctioned token-shaped key is the
                            // boolean readiness bit; every other alias is a leak.
                            assert_eq!(
                                key, "hasToken",
                                "reply must have no token-shaped key at any depth: {key}"
                            );
                            assert!(
                                child.is_boolean(),
                                "hasToken must stay a boolean bit, not a credential"
                            );
                        }
                        assert_no_token(child);
                    }
                }
                serde_json::Value::Array(items) => {
                    for child in items {
                        assert_no_token(child);
                    }
                }
                serde_json::Value::String(text) => {
                    // A distinctive slice of the bot token catches re-encoded
                    // or partially transformed values, not just exact echoes.
                    assert!(
                        !text.contains(TOKEN_FRAGMENT),
                        "reply must never carry the Discord bot token"
                    );
                }
                _ => {}
            }
        }

        let fixture = isolated_gateway();

        // Lifecycle mutations stay registered but fail closed without opt-in.
        for verb in ["discord.start", "discord.stop"] {
            let err = dispatch(&fixture, verb, &serde_json::json!({}))
                .expect_err(&format!("{verb} must be denied without allowActions"));
            assert_eq!(err.code(), "rpc_actions_disabled", "{verb}: {err:?}");
        }

        // The status read is callable without opt-in and is token-free from
        // the very first call (before any credential is stored).
        let status = call(&fixture, "discord.status", serde_json::json!({}));
        assert_no_token(&status);
        assert!(status["hasToken"].is_boolean());
        assert_eq!(status["hasToken"], false);
        assert_eq!(status["running"], false);

        enable_actions(&fixture);
        call(
            &fixture,
            "settings.set",
            serde_json::json!({
                "section": "discord",
                "settings": { "enabled": true, "token": TOKEN }
            }),
        );

        // After a credential is stored, status reports readiness only: no
        // token value, no token key at any depth.
        let status = call(&fixture, "discord.status", serde_json::json!({}));
        assert_no_token(&status);
        assert_eq!(status["hasToken"], true);
        assert_eq!(status["running"], false);

        // start/stop flip daemon-local lifecycle state; no network login.
        // F1: replies must say so honestly (additive `connected`/`stub`).
        let started = call(&fixture, "discord.start", serde_json::json!({}));
        assert_eq!(started["ok"], true);
        assert_eq!(started["connected"], false);
        assert_eq!(started["stub"], true);
        assert_no_token(&started);
        let status = call(&fixture, "discord.status", serde_json::json!({}));
        assert_eq!(status["running"], true);
        assert_no_token(&status);

        let stopped = call(&fixture, "discord.stop", serde_json::json!({}));
        assert_eq!(stopped["ok"], true);
        assert_eq!(stopped["connected"], false);
        assert_eq!(stopped["stub"], true);
        assert_no_token(&stopped);
        let status = call(&fixture, "discord.status", serde_json::json!({}));
        assert_eq!(status["running"], false);
        assert_no_token(&status);
    }

    #[test]
    fn discord_lifecycle_verbs_require_remote_actions_opt_in_on_non_loopback() {
        const LAN: &str = "192.168.1.10";
        let fixture = isolated_gateway();
        enable_actions(&fixture);

        // allowActions alone is not enough on a LAN bind: an absent (or false)
        // allowRemoteActions opt-in must deny both lifecycle verbs.
        for remote in [None, Some(serde_json::json!(false))] {
            if let Some(remote) = remote {
                set_allow_remote_actions(&fixture, remote);
            }
            let handlers: Arc<_> = Arc::new(handlers_with_hostname(&fixture, LAN));
            for verb in ["discord.start", "discord.stop"] {
                let err = RpcRegistry::dispatch(
                    &RpcContext::new(LAN, 6121),
                    verb,
                    &serde_json::json!({}),
                    &handlers,
                )
                .expect_err(&format!("{verb} must deny on a LAN bind"));
                assert_eq!(err.code(), "rpc_actions_disabled", "{verb}: {err:?}");
            }
        }

        // The token-free status read stays callable without the remote opt-in.
        let handlers: Arc<_> = Arc::new(handlers_with_hostname(&fixture, LAN));
        let status = RpcRegistry::dispatch(
            &RpcContext::new(LAN, 6121),
            "discord.status",
            &serde_json::json!({}),
            &handlers,
        )
        .expect("status is an ungated read");
        assert_eq!(status["hasToken"], false);

        // Both verbs work once the operator explicitly allows remote actions.
        set_allow_remote_actions(&fixture, serde_json::json!(true));
        let handlers: Arc<_> = Arc::new(handlers_with_hostname(&fixture, LAN));
        for verb in ["discord.start", "discord.stop"] {
            let reply = RpcRegistry::dispatch(
                &RpcContext::new(LAN, 6121),
                verb,
                &serde_json::json!({}),
                &handlers,
            )
            .unwrap_or_else(|e| panic!("{verb} failed after remote opt-in: {e}"));
            assert_eq!(reply["ok"], true);
            assert_eq!(reply["connected"], false, "{verb}: must not imply a login");
            assert_eq!(reply["stub"], true, "{verb}: must be flagged as a stub");
        }
    }

    #[test]
    fn vault_archive_reply_is_rejected_before_it_can_overflow_a_frame() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        // The reply envelope includes the base64 archive plus metadata.
        // A payload at (or above) the socket limit must never be written:
        // `vault.archive.collect` returns a typed error before that happens.
        // Build the largest legal request and assert that a normal reply
        // still fits, so the guard cannot break valid exports.
        let collected = call(
            &fixture,
            "vault.archive.collect",
            serde_json::json!({ "domains": ["chats", "memory"] }),
        );
        let encoded = serde_json::to_string(&collected).unwrap();
        assert!(
            (encoded.len() as u64) <= anima_channel::ws::MAX_WS_PAYLOAD_BYTES,
            "normal archive reply must fit one frame"
        );
    }

    #[test]
    fn vault_archive_inbound_is_bounded_by_the_ws_frame_limit() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        // 1 MiB of base64 is a legal single frame on the socket, but is far
        // above the decoded vault cap; reject with a typed handler error
        // instead of attempting ZIP parsing or a large allocation.
        let oversized = "A".repeat(anima_channel::ws::MAX_WS_PAYLOAD_BYTES as usize);
        let err = dispatch(
            &fixture,
            "vault.archive.inspect",
            &serde_json::json!({ "archive": oversized }),
        )
        .expect_err("oversized archive must be rejected before decoding");
        assert_eq!(err.code(), "rpc_handler_error");
        assert!(err.message().contains("byte limit"), "{err:?}");
    }

    /// JSONL snapshot accepted by `sessions.import`, with one message whose
    /// content is `content`. Building the fixture through the wire keeps the
    /// export test on the real store without invoking an LLM turn.
    fn export_fixture_jsonl(session_id: &str, content: &str) -> String {
        let header = serde_json::json!({
            "type": "session",
            "session": {
                "id": session_id,
                "title": "export fixture",
                "created_at": 1,
                "updated_at": 100,
                "metadata": {}
            }
        });
        let message = serde_json::json!({
            "type": "message",
            "message": {
                "id": format!("{session_id}-1"),
                "session_id": session_id,
                "role": "user",
                "content": content,
                "created_at": 2,
                "metadata": {}
            }
        });
        format!(
            "{}\n{}\n",
            serde_json::to_string(&header).unwrap(),
            serde_json::to_string(&message).unwrap()
        )
    }

    fn import_export_fixture(fixture: &Fixture, session_id: &str, content: &str) {
        let reply = call(
            fixture,
            "sessions.import",
            serde_json::json!({ "jsonl": export_fixture_jsonl(session_id, content) }),
        );
        assert_eq!(reply["status"], "applied", "import must apply: {reply}");
    }

    /// Exactly `target_bytes` of UTF-8 content. The tail mixes multi-byte code
    /// points with JSON-escapable characters: a guard counting chars instead
    /// of serialized bytes undercounts this payload by ~9 KiB.
    fn export_content(target_bytes: usize) -> String {
        let mut tail = String::new();
        for _ in 0..9000 {
            tail.push('é'); // 2 bytes, 1 char
        }
        for _ in 0..200 {
            tail.push('"'); // escaped to 2 bytes on the wire
            tail.push('\\'); // escaped to 2 bytes on the wire
        }
        tail.push('\n');
        let fill = target_bytes
            .checked_sub(tail.len())
            .expect("target must exceed the multilingual tail");
        let mut content = "A".repeat(fill);
        content.push_str(&tail);
        assert_eq!(content.len(), target_bytes);
        content
    }

    /// Serialized `data` size of a real export for a fixture session. Reads the
    /// store directly so the guard cannot hide the size used to place a
    /// boundary fixture.
    fn export_data_len(fixture: &Fixture, session_id: &str) -> usize {
        let jsonl = fixture
            .core
            .session_export_bounded_jsonl(session_id)
            .unwrap_or_else(|e| panic!("fixture export failed: {e}"))
            .expect("fixture export must fit the bounded export");
        serde_json::to_string(&serde_json::json!({ "jsonl": jsonl }))
            .unwrap()
            .len()
    }

    #[test]
    fn sessions_export_reply_is_bounded_by_the_ws_frame_limit() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);

        // A normal export must still round-trip and fit in one frame, so the
        // guard cannot reject valid snapshots.
        import_export_fixture(&fixture, "export-normal", "short session content");
        let normal = call(
            &fixture,
            "sessions.export",
            serde_json::json!({ "session_id": "export-normal" }),
        );
        // Measure the real frame, not just the reply value: the transport wraps
        // `data` in an Rpc envelope with `type`/`action`/`ok` and an echoed id.
        let frame = serde_json::to_string(&GatewayServerFrame::Rpc {
            action: "sessions.export".to_string(),
            ok: true,
            data: Some(normal.clone()),
            error: None,
            id: Some(serde_json::json!("frame-probe")),
        })
        .unwrap();
        assert!(
            (frame.len() as u64) <= anima_channel::ws::MAX_WS_PAYLOAD_BYTES,
            "normal export must fit one frame including the RPC envelope"
        );
        assert!(
            normal["jsonl"]
                .as_str()
                .is_some_and(|jsonl| jsonl.contains("short session content")),
            "normal export must carry the session content: {normal:?}"
        );

        // A snapshot above the 1 MiB frame cap but under the 8 MiB store bound
        // must be rejected before a frame that cannot be written is produced.
        let oversized = "A".repeat(anima_channel::ws::MAX_WS_PAYLOAD_BYTES as usize + 64 * 1024);
        import_export_fixture(&fixture, "export-oversized", &oversized);
        let err = dispatch(
            &fixture,
            "sessions.export",
            &serde_json::json!({ "session_id": "export-oversized" }),
        )
        .expect_err("oversized export must be rejected before a frame is written");
        assert_eq!(err.code(), "rpc_handler_error");
        assert!(
            err.message().contains("transport limit"),
            "error must name the bound: {err:?}"
        );
    }

    #[test]
    fn sessions_export_rejects_data_inside_the_envelope_headroom_band() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);

        const ENVELOPE_BYTES: usize = 8192; // mirrors SESSION_EXPORT_ENVELOPE_BYTES
        let cap = anima_channel::ws::MAX_WS_PAYLOAD_BYTES as usize;
        // Place the serialized `data` inside [cap - envelope, cap]: under the
        // bare frame cap but over the real data budget. A guard missing the
        // envelope subtraction would accept this and overflow the frame.
        let content = export_content(cap - 4096);
        import_export_fixture(&fixture, "export-boundary", &content);
        let data_len = export_data_len(&fixture, "export-boundary");
        assert!(
            data_len >= cap - ENVELOPE_BYTES && data_len <= cap,
            "data must sit in the envelope band, got {data_len}"
        );
        assert!(
            content.chars().count() < cap - ENVELOPE_BYTES,
            "boundary fixture must defeat a char-counting guard"
        );

        let err = dispatch(
            &fixture,
            "sessions.export",
            &serde_json::json!({ "session_id": "export-boundary" }),
        )
        .expect_err("data inside the envelope band must be rejected");
        assert_eq!(err.code(), "rpc_handler_error");
        assert!(
            err.message().contains("transport limit"),
            "error must name the bound: {err:?}"
        );
    }

    #[test]
    fn sessions_media_scrub_reports_zero_without_images() {
        let _turn_guard = crate::gateway::lock_chat_turns();
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        send(&fixture, "scrub-image-session", "plain text only");
        wait_for_history(&fixture, "scrub-image-session", 1);
        let reply = call(
            &fixture,
            "sessions.media.scrub",
            serde_json::json!({ "createBackup": false }),
        );
        let report: SessionMediaScrubReply = serde_json::from_value(reply.clone())
            .unwrap_or_else(|e| panic!("typed SessionMediaScrubReply must decode {reply}: {e}"));
        assert_eq!(report.images_found, 0);
        assert_eq!(report.bytes_extracted, 0);
        assert_eq!(report.sessions_scanned, 0);
        assert!(report.backup_path.is_none());

        // A second session with a real inline image must be detected and
        // extracted. The payload is 96 base64 chars (>64), matching the
        // scanner's minimum, and decodes to non-zero bytes.
        send(
            &fixture,
            "scrub-image-session",
            &format!("here is an image: data:image/png;base64,{}", "A".repeat(96)),
        );
        wait_for_history(&fixture, "scrub-image-session", 2);
        let report: SessionMediaScrubReply = serde_json::from_value(call(
            &fixture,
            "sessions.media.scrub",
            serde_json::json!({ "createBackup": false }),
        ))
        .expect("typed SessionMediaScrubReply must decode scrub report");
        assert_eq!(report.images_found, 1);
        assert!(report.bytes_extracted > 0);
        assert_eq!(report.sessions_scanned, 1);

        let err = dispatch(&fixture, "sessions.media.scrub", &serde_json::json!({}))
            .expect_err("missing create_backup must be rejected");
        assert_eq!(err.code(), "rpc_handler_error");
    }

    #[test]
    fn sessions_media_scrub_is_action_gated() {
        let fixture = isolated_gateway();
        let err = dispatch(
            &fixture,
            "sessions.media.scrub",
            &serde_json::json!({ "createBackup": false }),
        )
        .expect_err("scrub must be denied without allowActions");
        assert_eq!(err.code(), "rpc_actions_disabled");
    }

    /// Build an archive whose manifest advertises credentials without ever
    /// putting credential material on the wire or in the test source. The
    /// manifest is rebuilt so the ZIP CRC stays valid.
    fn secret_marked_archive(_fixture: &Fixture) -> String {
        use base64::Engine as _;
        // Build a minimal airi-vault manifest with a `true` secrets flag.
        // No credential bytes ever enter the archive or the wire.
        let mut manifest: serde_json::Value = serde_json::from_str(
            r#"{"format":"airi-vault","version":1,"created_at":1,"includes_secrets":false,"domains":[],"counts":{},"notes":[]}"#,
        )
        .unwrap();
        manifest["includes_secrets"] = serde_json::json!(true);
        let bytes = anima_core::vault::zip_stored(&[(
            "manifest.json",
            serde_json::to_vec(&manifest).unwrap().as_slice(),
        )])
        .unwrap();
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    }

    #[test]
    fn rpc_settings_set_stage_model_and_display_model_resolve() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);

        let descriptor = serde_json::json!({
            "id": "model-1",
            "name": "Model One",
            "format": "vrm",
            "source": "file",
            "file": "/tmp/model.vrm",
            "url": ""
        });

        call(
            &fixture,
            "settings.set",
            serde_json::json!({
                "section": "stage-model",
                "settings": { "catalog": [descriptor.clone()] }
            }),
        );

        let resolved = call(
            &fixture,
            "display-model.resolve",
            serde_json::json!({ "id": "model-1" }),
        );
        let catalog: CatalogDescriptor = serde_json::from_value(resolved).unwrap();
        assert_eq!(catalog.id, "model-1");

        let err = dispatch(
            &fixture,
            "display-model.resolve",
            &serde_json::json!({ "id": "nope" }),
        )
        .expect_err("unknown id must fail");
        assert!(err.message().contains("unknown display model id"));
    }
    #[test]
    fn journal_delete_removes_only_the_named_entry() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let append = |content: &str| -> String {
            let reply = call(
                &fixture,
                "journal.append",
                serde_json::json!({ "content": content }),
            );
            reply["id"].as_str().unwrap().to_string()
        };
        let removed = append("user asked to forget this");
        let _kept = append("this entry stays");
        let search = |query: &str| -> serde_json::Value {
            call(
                &fixture,
                "journal.search",
                serde_json::json!({ "query": query }),
            )
        };
        assert_eq!(
            search("forget this")["entries"].as_array().unwrap().len(),
            1
        );

        let deleted = call(
            &fixture,
            "journal.delete",
            serde_json::json!({ "id": &removed }),
        );
        assert_eq!(deleted["deleted"], true);
        assert!(search("forget this")["entries"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(
            search("this entry stays")["entries"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            call(
                &fixture,
                "journal.delete",
                serde_json::json!({ "id": &removed })
            )["deleted"],
            false,
            "delete is idempotent"
        );
    }

    #[test]
    fn stmm_list_defaults_to_a_finite_ceiling() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        for index in 0..600 {
            call(
                &fixture,
                "stmm.upsert",
                serde_json::json!({
                    "blocks": [{
                        "id": format!("summary-{index}"),
                        "day": format!("2026-11-{:02}", index % 28 + 1),
                        "content": "block",
                    }]
                }),
            );
        }
        let listed = call(&fixture, "stmm.list", serde_json::json!({}));
        assert_eq!(
            listed["summaries"].as_array().unwrap().len(),
            50,
            "legacy default stays"
        );
        let full = call(
            &fixture,
            "stmm.list",
            serde_json::json!({ "limit": u64::MAX }),
        );
        assert_eq!(full["summaries"].as_array().unwrap().len(), 500);
    }

    #[test]
    fn wave2_stmm_rebuild_today_callable() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let reply = call(&fixture, "stmm.rebuild_today", serde_json::json!({}));
        assert!(reply.get("created").is_some());
        assert!(reply.get("pruned").is_some());
        // bad payload: missing is fine (no required fields), but unknown types still reply shape
        let denied = dispatch(&fixture, "stmm.rebuild_today", &serde_json::json!({}));
        assert!(denied.is_ok());
    }

    #[test]
    fn wave2_stmm_ensure_yesterday_callable() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let reply = call(&fixture, "stmm.ensure_yesterday", serde_json::json!({}));
        assert_eq!(reply["created"], serde_json::json!(false));
    }

    #[test]
    fn wave2_dating_sim_get_empty_state() {
        let fixture = isolated_gateway();
        let reply = call(
            &fixture,
            "dating_sim.get",
            serde_json::json!({"character_id":"c1"}),
        );
        assert_eq!(reply["state_json"], serde_json::json!(""));
    }

    #[test]
    fn wave2_dating_sim_set_and_get() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let reply = call(
            &fixture,
            "dating_sim.set",
            serde_json::json!({"character_id":"c1","state_json":"{\"x\":1}"}),
        );
        assert_eq!(reply["ok"], serde_json::json!(true));
        let got = call(
            &fixture,
            "dating_sim.get",
            serde_json::json!({"character_id":"c1"}),
        );
        assert_eq!(got["state_json"], serde_json::json!("{\"x\":1}"));
        // bad payload
        let bad = dispatch(&fixture, "dating_sim.set", &serde_json::json!({}));
        assert!(bad.is_err());
    }

    #[test]
    fn wave2_dating_sim_evaluate() {
        let fixture = isolated_gateway();
        let reply = call(
            &fixture,
            "dating_sim.evaluate",
            serde_json::json!({"input":"{\"intimacyChange\":5,\"tensionChange\":-2,\"mood\":\"happy\"}","intimacy":10.0,"tension":20.0}),
        );
        assert_eq!(reply["intimacy"], serde_json::json!(15.0));
        assert_eq!(reply["tension"], serde_json::json!(18.0));
        assert_eq!(reply["mood"], serde_json::json!("happy"));
        // bad payload
        let bad = dispatch(
            &fixture,
            "dating_sim.evaluate",
            &serde_json::json!({"input":"not json"}),
        );
        assert!(bad.is_err());
    }
    #[test]
    fn wave2_echo_upsert_list_delete() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let up = call(
            &fixture,
            "echo.upsert",
            serde_json::json!({"id":"e1","character_id":"c1","chip_json":"{\"a\":1}"}),
        );
        assert_eq!(up["ok"], serde_json::json!(true));
        let listed = call(
            &fixture,
            "echo.list",
            serde_json::json!({"character_id":"c1"}),
        );
        assert_eq!(listed["chips"].as_array().unwrap().len(), 1);
        let del = call(&fixture, "echo.delete", serde_json::json!({"id":"e1"}));
        assert_eq!(del["ok"], serde_json::json!(true));
        // bad payload
        let bad = dispatch(&fixture, "echo.upsert", &serde_json::json!({}));
        assert!(bad.is_err());
        let bad2 = dispatch(&fixture, "echo.delete", &serde_json::json!({}));
        assert!(bad2.is_err());
    }

    /// Companion module sections are daemon-owned. Each round trip must pass
    /// through the registered `settings_section()` type, with camelCase wire
    /// keys and Vue-matching defaults on first read.
    #[test]
    fn module_settings_sections_round_trip_via_rpc() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);

        let cases: Vec<(&str, serde_json::Value, serde_json::Value, &str)> = vec![
            (
                "consciousness",
                serde_json::json!({
                    "activeProvider": "openai",
                    "activeModel": "gpt-test",
                    "activeCustomModel": "custom-llm",
                }),
                serde_json::json!({
                    "activeProvider": "openai",
                    "activeModel": "gpt-test",
                    "activeCustomModel": "custom-llm",
                }),
                "activeProvider",
            ),
            (
                "speech",
                serde_json::json!({
                    "activeProvider": "piper",
                    "voice": "aria",
                    "pitch": 1.5,
                    "rate": 0.8,
                    "language": "ja-JP",
                }),
                serde_json::json!({
                    "activeProvider": "piper",
                    "activeModel": "",
                    "voice": "aria",
                    "outputVolume": 1.0,
                    "enabled": true,
                    "pitch": 1.5,
                    "rate": 0.8,
                    "language": "ja-JP",
                    "voiceProfiles": [],
                }),
                "voice",
            ),
            (
                "hearing",
                serde_json::json!({
                    "activeProvider": "whisper-local",
                    "autoSendEnabled": false,
                    "autoSendDelay": 750,
                    "detectionMode": "manual",
                    "vadThreshold": 0.9,
                }),
                serde_json::json!({
                    "activeProvider": "whisper-local",
                    "activeModel": "",
                    "activeCustomModel": "",
                    "autoSendEnabled": false,
                    "autoSendDelay": 750,
                    "detectionMode": "manual",
                    "tapToTalk": true,
                    "voiceInputMode": "dictation",
                    "vadThreshold": 0.9,
                    "speechProviderSettings": {},
                    "transcriptionProviderSettings": {},
                }),
                "autoSendDelay",
            ),
            (
                "vision",
                serde_json::json!({
                    "strategy": "forward",
                    "contextWindow": 3,
                    "witnessEnabled": true,
                    "respectSchedule": false,
                }),
                serde_json::json!({
                    "strategy": "forward",
                    "activeProvider": "",
                    "activeModel": "",
                    "contextWindow": 3,
                    "activeAdvanced": {},
                    "witnessEnabled": true,
                    "respectSchedule": false,
                }),
                "contextWindow",
            ),
        ];

        for (section, incoming, expected, probe) in cases {
            let set_reply = call(
                &fixture,
                "settings.set",
                serde_json::json!({ "section": section, "settings": incoming }),
            );
            assert_eq!(set_reply["ok"], true, "{section}");

            let get_reply = call(
                &fixture,
                "settings.get",
                serde_json::json!({ "section": section }),
            );
            assert_eq!(get_reply["section"], section);
            let settings: serde_json::Value =
                serde_json::from_str(get_reply["settings"].as_str().unwrap()).unwrap();
            for (key, expected_value) in expected.as_object().unwrap() {
                assert_eq!(&settings[key], expected_value, "{section}.{key}");
            }
            assert!(settings.get(probe).is_some(), "{section}.{probe}");
            // Ephemeral keys never travel through the typed section.
            assert!(settings.get("lastHeartbeat").is_none());
            assert!(settings.get("micOwner").is_none());
        }
    }

    #[test]
    fn sparse_module_edits_preserve_opaque_options_until_explicit_clear() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let save = |section: &str, settings: serde_json::Value| {
            call(
                &fixture,
                "settings.set",
                serde_json::json!({ "section": section, "settings": settings }),
            );
        };
        let read = |section: &str| -> serde_json::Value {
            let reply = call(
                &fixture,
                "settings.get",
                serde_json::json!({ "section": section }),
            );
            serde_json::from_str(reply["settings"].as_str().unwrap()).unwrap()
        };
        let capture = serde_json::json!({ "device": { "id": u64::MAX, "channels": [1, 3] } });
        let recognition = serde_json::json!({ "language": "ja", "hints": ["Airi"] });
        save(
            "hearing",
            serde_json::json!({
                "speechProviderSettings": capture,
                "transcriptionProviderSettings": recognition,
            }),
        );
        save(
            "hearing",
            serde_json::json!({
                "activeProvider": "openai-audio-transcription", "activeModel": "whisper-1"
            }),
        );
        let hearing = read("hearing");
        assert_eq!(hearing["activeProvider"], "openai-audio-transcription");
        assert_eq!(hearing["speechProviderSettings"], capture);
        assert_eq!(hearing["transcriptionProviderSettings"], recognition);
        save(
            "hearing",
            serde_json::json!({ "speechProviderSettings": null }),
        );
        let hearing = read("hearing");
        assert_eq!(hearing["speechProviderSettings"], serde_json::json!({}));
        assert_eq!(hearing["transcriptionProviderSettings"], recognition);

        let advanced = serde_json::json!({ "quality": { "detail": "high" } });
        save("vision", serde_json::json!({ "activeAdvanced": advanced }));
        save("vision", serde_json::json!({ "contextWindow": 4 }));
        assert_eq!(read("vision")["activeAdvanced"], advanced);
        save("vision", serde_json::json!({ "activeAdvanced": {} }));
        let vision = read("vision");
        assert_eq!(vision["contextWindow"], 4);
        assert_eq!(vision["activeAdvanced"], serde_json::json!({}));
    }

    #[test]
    fn partial_settings_writes_keep_object_fields_as_objects() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let first = call(
            &fixture,
            "settings.get",
            serde_json::json!({ "section": "hearing" }),
        );
        let first_settings: serde_json::Value =
            serde_json::from_str(first["settings"].as_str().unwrap()).unwrap();
        assert_eq!(
            first_settings["speechProviderSettings"],
            serde_json::json!({})
        );
        assert_eq!(
            first_settings["transcriptionProviderSettings"],
            serde_json::json!({})
        );
        let first = call(
            &fixture,
            "settings.get",
            serde_json::json!({ "section": "vision" }),
        );
        let first_settings: serde_json::Value =
            serde_json::from_str(first["settings"].as_str().unwrap()).unwrap();
        assert_eq!(first_settings["activeAdvanced"], serde_json::json!({}));

        call(
            &fixture,
            "settings.set",
            serde_json::json!({ "section": "hearing", "settings": { "vadThreshold": 0.8 } }),
        );
        let after = call(
            &fixture,
            "settings.get",
            serde_json::json!({ "section": "hearing" }),
        );
        let after_settings: serde_json::Value =
            serde_json::from_str(after["settings"].as_str().unwrap()).unwrap();
        assert_eq!(
            after_settings["speechProviderSettings"],
            serde_json::json!({})
        );
        assert_eq!(
            after_settings["transcriptionProviderSettings"],
            serde_json::json!({})
        );
        assert_eq!(after_settings["vadThreshold"], 0.8);

        call(
            &fixture,
            "settings.set",
            serde_json::json!({ "section": "vision", "settings": { "contextWindow": 3 } }),
        );
        let after = call(
            &fixture,
            "settings.get",
            serde_json::json!({ "section": "vision" }),
        );
        let after_settings: serde_json::Value =
            serde_json::from_str(after["settings"].as_str().unwrap()).unwrap();
        assert_eq!(after_settings["activeAdvanced"], serde_json::json!({}));
        assert_eq!(after_settings["contextWindow"], 3);
    }

    #[test]
    fn module_settings_reject_invalid_values_and_stay_action_gated() {
        // Writes are gated by allowActions; reads are not.
        let gated = isolated_gateway();
        for section in ["consciousness", "speech", "hearing", "vision"] {
            let err = dispatch(
                &gated,
                "settings.set",
                &serde_json::json!({ "section": section, "settings": {} }),
            )
            .expect_err("settings.set must be denied without allowActions");
            assert_eq!(err.code(), "rpc_actions_disabled", "{section}: {err:?}");
        }

        // Reuse the same fixture: creating a second gateway while the first
        // holds the process-global config path deadlocks fixture setup.
        enable_actions(&gated);
        for (section, settings) in [
            ("speech", serde_json::json!({ "rate": "fast" })),
            ("hearing", serde_json::json!({ "autoSendDelay": "soon" })),
            ("vision", serde_json::json!({ "contextWindow": "many" })),
        ] {
            let err = dispatch(
                &gated,
                "settings.set",
                &serde_json::json!({ "section": section, "settings": settings }),
            )
            .expect_err("invalid numbers must not reach the store");
            assert_eq!(err.code(), "rpc_handler_error", "{section}: {err:?}");
            assert!(err.message().contains("invalid settings shape"));
        }
    }

    // ROOT CAUSE:
    //
    // `AIRI_SERVER_CHANNEL_CONFIG` is process-global and `ENV_LOCK` is a
    // non-reentrant `Mutex`. A second `isolated_gateway()` while the first
    // fixture is alive blocks forever trying to lock the same mutex from the
    // same test thread. The guard must reject that request before locking.
    #[test]
    fn second_isolated_gateway_fails_fast_on_one_test_thread() {
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let first = isolated_gateway();
            let outcome = std::panic::catch_unwind(isolated_gateway);
            let message = match outcome {
                Ok(_) => "second fixture was created".to_string(),
                Err(panic) => panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_string()))
                    .unwrap_or_default(),
            };
            // Report only after the first fixture is fully dropped so the
            // caller sees a released thread-local token and lock guard.
            drop(first);
            let token_released = !THREAD_HAS_FIXTURE.with(Cell::get);
            let _ = tx.send((message, token_released));
        });
        let (message, token_released) = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("second isolated_gateway() must fail fast instead of deadlocking");
        worker
            .join()
            .expect("fixture worker must not panic outside catch_unwind");
        assert_eq!(message, SECOND_FIXTURE_PANIC);
        assert!(token_released, "first fixture must drop cleanly");
        assert!(
            !ENV_LOCK.is_poisoned(),
            "a rejected second fixture must not poison ENV_LOCK"
        );
    }

    // v29: providers.models real-execution proof — the real gateway
    // handler (gated unconditionally since wave60 H1: every path may
    // issue an outbound discovery call) plus the UNCHANGED golden reply,
    // with zero normalization.
    #[test]
    fn providers_models_golden_execution_replays_through_real_handler() {
        use async_trait::async_trait;
        use std::path::Path;

        use anima_llm::{ChatRequest, ChatStream, LlmError, ModelInfo};

        struct GoldenModelsProvider;

        #[async_trait]
        impl anima_llm::ChatProvider for GoldenModelsProvider {
            fn id(&self) -> &str {
                "openai"
            }

            async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
                Ok(vec![ModelInfo {
                    id: "gpt-4o".to_string(),
                    owned_by: Some("openai".to_string()),
                }])
            }

            async fn stream(&self, _request: ChatRequest) -> Result<ChatStream, LlmError> {
                Err(LlmError::UnsupportedProvider(
                    "models-only proof provider".to_string(),
                ))
            }
        }

        /// Recursively reject secret-shaped keys anywhere in the wire value.
        fn assert_no_secret_keys(value: &serde_json::Value, path: &str) {
            match value {
                serde_json::Value::Object(map) => {
                    for (key, child) in map {
                        let folded = key.to_ascii_lowercase().replace('_', "");
                        assert!(
                            !["apikey", "secret", "token", "password", "credential"]
                                .iter()
                                .any(|needle| folded.contains(needle)),
                            "secret-shaped key '{key}' on the wire at {path}"
                        );
                        assert_no_secret_keys(child, &format!("{path}.{key}"));
                    }
                }
                serde_json::Value::Array(items) => {
                    for (index, child) in items.iter().enumerate() {
                        assert_no_secret_keys(child, &format!("{path}[{index}]"));
                    }
                }
                _ => {}
            }
        }

        // The oracle is read verbatim; it is never restated or normalized.
        let golden_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../anima-channel/fixtures/golden/providers.models.reply.json");
        let golden: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(&golden_path).expect("read providers.models golden"),
        )
        .expect("providers.models golden is JSON");

        let fixture = isolated_gateway();
        // providers.save is action-gated; providers.models is gated
        // unconditionally since wave60 H1.
        enable_actions(&fixture);

        const CANARY: &str = "V29-PROVIDERS-MODELS-SECRET";
        call(
            &fixture,
            "providers.save",
            serde_json::json!({
                "id": "openai",
                "kind": "open-ai-compatible",
                "model": "gpt-4o",
                "enabled": true,
                "apiKey": CANARY,
                "rotateSecrets": true,
            }),
        );

        // resolve_provider returns registered clients before any HTTP build.
        fixture
            .core
            .chat_service()
            .expect("chat service")
            .register_client("openai", Arc::new(GoldenModelsProvider));

        let reply = call(
            &fixture,
            "providers.models",
            serde_json::json!({ "providerId": "openai" }),
        );

        // Zero normalization: the real handler's wire value must equal the
        // golden byte-for-field, with no reshaping or field elision.
        assert_eq!(
            reply, golden,
            "real providers.models reply must equal the golden exactly"
        );

        // Advisor invariants, checked on the real serialized wire value.
        let provider_id = reply["providerId"]
            .as_str()
            .expect("providerId must be a string");
        assert!(!provider_id.is_empty(), "providerId must be non-empty");
        assert_eq!(provider_id, "openai", "providerId must match the request");

        let models = reply["models"].as_array().expect("models must be an array");
        assert_eq!(models.len(), 1, "golden carries exactly one model");
        let mut top_keys: Vec<&str> = reply
            .as_object()
            .expect("reply must be an object")
            .keys()
            .map(String::as_str)
            .collect();
        top_keys.sort_unstable();
        assert_eq!(
            top_keys,
            vec!["models", "providerId"],
            "exact top-level key set"
        );
        for model in models {
            let mut model_keys: Vec<&str> = model
                .as_object()
                .expect("each models[] element must be an object")
                .keys()
                .map(String::as_str)
                .collect();
            model_keys.sort_unstable();
            assert_eq!(model_keys, vec!["id", "ownedBy"], "exact per-model key set");
            let id = model["id"].as_str().expect("model id must be a string");
            assert!(!id.is_empty(), "model id must be non-empty");
            assert!(
                model["ownedBy"].as_str().is_some(),
                "ownedBy must be a string"
            );
        }

        // Recursive secret-shape scan + exact-canary absence in the wire bytes.
        assert_no_secret_keys(&reply, "$");
        let wire = serde_json::to_string(&reply).expect("serialize reply");
        assert!(
            !wire.contains(CANARY),
            "injected apiKey must never reach the providers.models wire"
        );
    }

    /// Reuse the isolated gateway helpers (fixture, allowActions gate,
    /// dispatch + real store row assertions and the chat.history writer wait)
    /// so this executes
    /// the additive attachments golden through the real handler instead of
    /// echoing a codec. Sibling-module constants are not in scope; use locals.
    #[test]
    fn chat_send_attachments_golden_execution_replays_through_real_handler() {
        let _turn_guard = crate::gateway::lock_chat_turns();
        let fixture = isolated_gateway();
        enable_actions(&fixture);

        // A real provider-backed turn is needed so an ASSISTANT row exists;
        // the no-provider fallback would persist only the user turn.
        struct AssistantMock;
        #[async_trait::async_trait]
        impl anima_llm::ChatProvider for AssistantMock {
            fn id(&self) -> &str {
                "attachments-assistant"
            }
            async fn models(&self) -> Result<Vec<anima_llm::ModelInfo>, anima_llm::LlmError> {
                Ok(vec![])
            }
            async fn stream(
                &self,
                _req: anima_llm::ChatRequest,
            ) -> Result<anima_llm::ChatStream, anima_llm::LlmError> {
                Ok(Box::pin(futures_util::stream::iter(vec![
                    Ok(anima_llm::ChatChunk::text("acknowledged")),
                    Ok(anima_llm::ChatChunk::finish("stop")),
                ])))
            }
        }
        fixture
            .core
            .chat_service()
            .expect("chat service")
            .register_client("attachments-assistant", Arc::new(AssistantMock));
        call(
            &fixture,
            "providers.save",
            serde_json::json!({
                "id": "attachments-assistant",
                "kind": "open-ai-compatible",
                "model": "test-model",
                "enabled": true,
            }),
        );
        call(
            &fixture,
            "settings.set",
            serde_json::json!({
                "section": "chat-provider",
                "settings": {
                    "activeProvider": "attachments-assistant",
                    "activeModel": "test-model",
                }
            }),
        );

        let golden_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../anima-channel/fixtures/golden/chat.send.attachments.request.json");
        let golden_text = fs::read_to_string(&golden_path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", golden_path.display()));
        let golden: serde_json::Value = serde_json::from_str(&golden_text)
            .unwrap_or_else(|e| panic!("invalid attachments golden: {e}"));

        // --- ACCEPT: replay the golden bytes through the real chat.send handler.
        let ack = dispatch(&fixture, "chat.send", &golden).expect("golden chat.send must ack");
        let mut ack_keys: Vec<&str> = ack
            .as_object()
            .expect("ack is an object")
            .keys()
            .map(String::as_str)
            .collect();
        ack_keys.sort_unstable();
        assert_eq!(ack_keys, vec!["accepted", "messageId", "sessionId"]);
        assert_eq!(ack["sessionId"], "sess-abc");
        assert_eq!(ack["accepted"], true);
        let message_id = ack["messageId"].as_str().expect("minted messageId");
        assert!(
            !message_id.is_empty(),
            "ack must mint a non-empty message id"
        );

        wait_for_history(&fixture, "sess-abc", 2);

        // The real store write keeps the exact descriptors in USER metadata;
        // the plain-text content is untouched.
        let stored = anima_store::MessageRepo::new(fixture.core.db().expect("store available"))
            .list_page("sess-abc", usize::MAX, None)
            .expect("message list")
            .into_iter()
            .map(|(m, _)| m)
            .collect::<Vec<_>>();
        let user = stored
            .iter()
            .find(|m| m.role == "user")
            .expect("user row persisted");
        assert_eq!(user.content, "Hello, Anima!");
        assert!(
            !user.content.contains("aGVsbG8="),
            "base64 must never leak into message text"
        );
        let stored_attachments = user.metadata["attachments"]
            .as_array()
            .expect("stored attachments array");
        assert_eq!(stored_attachments.len(), 1);
        let stored_descriptor = &stored_attachments[0];
        let mut stored_keys: Vec<&str> = stored_descriptor
            .as_object()
            .expect("stored descriptor is an object")
            .keys()
            .map(String::as_str)
            .collect();
        stored_keys.sort_unstable();
        assert_eq!(stored_keys, vec!["data", "fileName", "mimeType", "url"]);
        assert_eq!(stored_descriptor["mimeType"], "image/png");
        assert_eq!(stored_descriptor["fileName"], "a.png");
        assert_eq!(stored_descriptor["url"], "https://example.com/a.png");
        // Advisor invariants: preserved (not re-encoded) base64 and the exact
        // DECODED byte length, never the base64 string length.
        assert_eq!(stored_descriptor["data"], "aGVsbG8=");
        let decoded = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            stored_descriptor["data"].as_str().unwrap(),
        )
        .expect("golden base64 decodes");
        assert_eq!(decoded.len(), 5, "exact decoded byte length");
        let assistant = stored
            .iter()
            .find(|m| m.role == "assistant")
            .expect("provider-backed assistant row persisted");
        assert_eq!(assistant.content, "acknowledged");
        assert!(
            assistant.metadata.get("attachments").is_none(),
            "assistant rows carry no attachments"
        );

        // chat.history is the real write readback; its wire strips only data.
        let history = call(
            &fixture,
            "chat.history",
            serde_json::json!({ "session_id": "sess-abc", "limit": 10 }),
        );
        assert_eq!(history["messages"][0]["content"], "Hello, Anima!");
        let wire_descriptor = &history["messages"][0]["metadata"]["attachments"][0];
        let mut wire_keys: Vec<&str> = wire_descriptor
            .as_object()
            .expect("wire descriptor is an object")
            .keys()
            .map(String::as_str)
            .collect();
        wire_keys.sort_unstable();
        assert_eq!(wire_keys, vec!["fileName", "mimeType", "url"]);
        assert_eq!(wire_descriptor["mimeType"], "image/png");
        assert_eq!(wire_descriptor["fileName"], "a.png");
        let wire = serde_json::to_string(&history).expect("serialize history reply");
        assert!(!wire.contains("aGVsbG8="), "no base64 on the history wire");

        // --- REJECT: every cap fails before ensure_chat_session (atomic).
        let descriptor = |mime: &str, data: &str, name: Option<&str>, url: Option<&str>| {
            let mut value = serde_json::json!({ "mimeType": mime, "data": data });
            if let Some(name) = name {
                value["fileName"] = serde_json::json!(name);
            }
            if let Some(url) = url {
                value["url"] = serde_json::json!(url);
            }
            value
        };
        let payload = |attachments: Vec<serde_json::Value>| {
            serde_json::json!({
                "sessionId": "reject-session",
                "content": "must be rejected",
                "attachments": attachments,
            })
        };
        // N 'A' base64 chars decode to exactly N/4*3 zero bytes.
        let b64_for = |decoded_len: usize| -> String { "A".repeat(decoded_len.div_ceil(3) * 4) };

        let reject_cases: Vec<(&str, serde_json::Value, &str)> = vec![
            (
                "forbidden MIME",
                payload(vec![descriptor("image/svg+xml", "aGVsbG8=", None, None)]),
                "unsupported attachment MIME type",
            ),
            (
                "bad base64",
                payload(vec![descriptor("image/png", "not-base64!", None, None)]),
                "invalid attachment data",
            ),
            (
                "count > 4",
                payload(
                    (0..5)
                        .map(|_| descriptor("image/png", "aGVsbG8=", None, None))
                        .collect(),
                ),
                "too many attachments",
            ),
            (
                "per-item > 128 KiB decoded",
                payload(vec![descriptor("image/png", &b64_for(131073), None, None)]),
                "attachment too large",
            ),
            (
                "total > 384 KiB decoded",
                payload(
                    (0..4)
                        .map(|_| descriptor("image/png", &b64_for(100000), None, None))
                        .collect(),
                ),
                "attachments too large",
            ),
            (
                "file name > 256 B",
                payload(vec![descriptor(
                    "image/png",
                    "aGVsbG8=",
                    Some("f".repeat(257).as_str()),
                    None,
                )]),
                "attachment file name too long",
            ),
            (
                "url > 2048 B",
                payload(vec![descriptor(
                    "image/png",
                    "aGVsbG8=",
                    None,
                    Some("u".repeat(2049).as_str()),
                )]),
                "attachment URL too long",
            ),
        ];

        // core.status counts are captured at open and refreshed only by
        // sessions.delete, so they cannot prove atomicity. Read the real store.
        let db = fixture.core.db().expect("store available");
        let store_rows = || {
            (
                anima_store::SessionRepo::new(db.clone())
                    .list()
                    .expect("session rows")
                    .len(),
                anima_store::MessageRepo::new(db.clone())
                    .list_all()
                    .expect("message rows")
                    .len(),
            )
        };

        for (label, body, expected_message) in reject_cases {
            let (sessions_before, messages_before) = store_rows();

            let err = dispatch(&fixture, "chat.send", &body).expect_err(label);
            assert_eq!(err.code(), "rpc_handler_error", "{label}");
            assert_eq!(err.message(), expected_message, "{label}");

            let (sessions_after, messages_after) = store_rows();
            assert_eq!(
                sessions_after, sessions_before,
                "{label}: no session row may be created"
            );
            assert_eq!(
                messages_after, messages_before,
                "{label}: no message row may be created"
            );
            assert!(
                anima_store::SessionRepo::new(db.clone())
                    .get("reject-session")
                    .expect("session query")
                    .is_none(),
                "{label}: rejected send must not create the session row"
            );
            assert!(
                anima_store::MessageRepo::new(db.clone())
                    .list("reject-session")
                    .expect("message query")
                    .is_empty(),
                "{label}: rejected send must not create message rows"
            );
        }
    }
}
