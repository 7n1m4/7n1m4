// SPDX-License-Identifier: MIT

//! Contract tests for the gated `stmm.upsert` verb.
//!
//! These call `Gateway::renderer_handlers` directly, so the tests fail if the
//! verb is renamed, removed, ungated, or its wire payload changes shape.

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Mutex;

    use anima_channel::dispatch::RendererHandlers;
    use tempfile::tempdir;

    use crate::core::CoreService;
    use crate::gateway::Gateway;
    use std::sync::Arc;
    const STMM_UPSERT_MAX_BLOCKS: usize = 100;
    const STMM_UPSERT_MAX_CONTENT_BYTES: usize = 64 * 1024;
    const STMM_UPSERT_MAX_ID_BYTES: usize = 256;
    const STMM_UPSERT_MAX_SOURCE_SESSION_IDS: usize = 32;
    struct MockRebuildProvider {
        deltas: Vec<String>,
    }
    impl MockRebuildProvider {
        fn scripted(deltas: &[&str]) -> Self {
            Self {
                deltas: deltas.iter().map(|d| d.to_string()).collect(),
            }
        }
    }
    #[async_trait::async_trait]
    impl anima_llm::ChatProvider for MockRebuildProvider {
        fn id(&self) -> &str {
            "mock"
        }
        async fn models(&self) -> Result<Vec<anima_llm::ModelInfo>, anima_llm::LlmError> {
            Ok(vec![])
        }
        async fn stream(
            &self,
            _req: anima_llm::ChatRequest,
        ) -> Result<anima_llm::ChatStream, anima_llm::LlmError> {
            let mut events: Vec<Result<anima_llm::ChatChunk, anima_llm::LlmError>> = self
                .deltas
                .iter()
                .map(|d| Ok(anima_llm::ChatChunk::text(d.clone())))
                .collect();
            events.push(Ok(anima_llm::ChatChunk::finish("stop")));
            Ok(Box::pin(futures_util::stream::iter(events)))
        }
    }

    struct Fixture {
        gateway: Gateway,
        core: CoreService,
        config_path: std::path::PathBuf,
        _tmp: tempfile::TempDir,
        _env_guard: std::sync::MutexGuard<'static, ()>,
    }

    /// `AIRI_SERVER_CHANNEL_CONFIG` is process-global; serialize fixtures that
    /// set it so parallel tests cannot steal each other's config path.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn isolated_gateway() -> Fixture {
        let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempdir().unwrap();
        let dir = tmp.path().join("server-channel");
        fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.json");
        let mut config = anima_channel::ChannelConfig::healed();
        config.allow_actions = None;
        fs::write(&config_path, serde_json::to_string_pretty(&config).unwrap()).unwrap();

        std::env::set_var("AIRI_SERVER_CHANNEL_CONFIG", &config_path);
        let core = CoreService::open(Some(tmp.path().to_path_buf()));
        let gateway = Gateway::start_with_core(Some(0), None, core.clone());
        Fixture {
            gateway,
            core,
            config_path,
            _tmp: tmp,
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

    // Contract: `stmm.upsert` persists daily summary blocks through the
    // daemon-owned store and reports how many landed.
    #[test]
    fn stmm_upsert_inserts_blocks_and_reports_count() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let handlers = verbs(&fixture);
        let upsert = handlers.get("stmm.upsert").unwrap();

        let reply = upsert(
            "stmm.upsert",
            &serde_json::json!({
                "blocks": [
                    {
                        "id": "sum-1",
                        "day": "2026-11-10",
                        "content": "discussed Miso",
                        "sourceSessionIds": ["s1"],
                        "tokenEstimate": 4,
                        "createdAt": 10
                    },
                    { "id": "sum-2", "day": "2026-11-10", "content": "second block" }
                ]
            }),
        )
        .unwrap();
        assert_eq!(reply["upserted"], 2);

        let listed =
            handlers.get("stmm.list").unwrap()("stmm.list", &serde_json::json!({ "limit": 10 }))
                .unwrap();
        let summaries = listed["summaries"].as_array().unwrap();
        assert_eq!(summaries.len(), 2);
        let first = summaries
            .iter()
            .find(|s| s["id"] == "sum-1")
            .expect("sum-1 stored");
        assert_eq!(first["day"], "2026-11-10");
        assert_eq!(first["content"], "discussed Miso");
        assert_eq!(first["token_estimate"], 4);
        assert_eq!(first["created_at"], 10);
        assert_eq!(first["source_session_ids"], serde_json::json!(["s1"]));
    }

    // Contract: malformed blocks are a typed boundary failure, never a
    // partial write, and oversized payloads are refused.
    #[test]
    fn stmm_upsert_rejects_invalid_blocks() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let handlers = verbs(&fixture);
        let upsert = handlers.get("stmm.upsert").unwrap();

        let many_blocks: Vec<serde_json::Value> = (0..STMM_UPSERT_MAX_BLOCKS + 1)
            .map(|i| {
                serde_json::json!({
                    "id": format!("s{i}"),
                    "day": "2026-11-10",
                    "content": "x"
                })
            })
            .collect();
        let cases: Vec<serde_json::Value> = vec![
            serde_json::json!({ "blocks": [{ "day": "2026-11-10", "content": "x" }] }),
            serde_json::json!({ "blocks": [{ "id": "  ", "day": "2026-11-10", "content": "x" }] }),
            serde_json::json!({ "blocks": [{ "id": "s", "day": "2026-11", "content": "x" }] }),
            serde_json::json!({ "blocks": [{ "id": "s", "day": "2026-11-10" }] }),
            serde_json::json!({ "blocks": [{ "id": "s", "day": "2026-11-10", "content": "   " }] }),
            serde_json::json!({ "blocks": [{ "id": "s", "day": "2026-11-10", "content": "x".repeat(STMM_UPSERT_MAX_CONTENT_BYTES + 1) }] }),
            serde_json::json!({ "blocks": [{ "id": "x".repeat(STMM_UPSERT_MAX_ID_BYTES + 1), "day": "2026-11-10", "content": "x" }] }),
            serde_json::json!({}),
            serde_json::json!({ "blocks": [] }),
            serde_json::json!({ "blocks": many_blocks }),
        ];
        for case in cases {
            assert!(
                upsert("stmm.upsert", &case).is_err(),
                "expected error, got ok for {case}"
            );
        }

        // Nothing was written by any rejected request.
        let listed =
            handlers.get("stmm.list").unwrap()("stmm.list", &serde_json::json!({ "limit": 10 }))
                .unwrap();
        assert!(listed["summaries"].as_array().unwrap().is_empty());
    }

    // ROOT CAUSE:
    //
    // The old handler wrote each parsed block immediately, so a valid first
    // block followed by an invalid second block left the first committed.
    // Validate the whole batch first, then commit it in one transaction.
    #[test]
    fn stmm_upsert_late_invalid_block_writes_nothing() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let handlers = verbs(&fixture);
        let upsert = handlers.get("stmm.upsert").unwrap();

        let err = upsert(
            "stmm.upsert",
            &serde_json::json!({
                "blocks": [
                    { "id": "valid-first", "day": "2026-11-10", "content": "should not land" },
                    { "id": "invalid-second", "day": "2026-11", "content": "bad day" },
                ]
            }),
        )
        .expect_err("late invalid block must reject the whole batch");
        assert!(
            err.contains("block 1"),
            "error must name the bad block: {err}"
        );
        assert!(
            !err.contains("2026-11"),
            "error must not echo payload content: {err}"
        );
        assert!(
            !err.contains("should not land"),
            "error must not echo payload content: {err}"
        );

        let listed =
            handlers.get("stmm.list").unwrap()("stmm.list", &serde_json::json!({ "limit": 10 }))
                .unwrap();
        assert!(
            listed["summaries"].as_array().unwrap().is_empty(),
            "a rejected batch must not leave earlier rows committed"
        );
    }

    // Contract: a rejected update batch must not partially overwrite an
    // existing row when a later block in the same batch is invalid.
    #[test]
    fn stmm_upsert_failed_update_preserves_existing_row() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let handlers = verbs(&fixture);
        let upsert = handlers.get("stmm.upsert").unwrap();

        upsert(
            "stmm.upsert",
            &serde_json::json!({
                "blocks": [{
                    "id": "sum-1",
                    "day": "2026-11-10",
                    "content": "original",
                    "sourceSessionIds": ["s1"],
                    "tokenEstimate": 4,
                    "createdAt": 10
                }]
            }),
        )
        .unwrap();

        let err = upsert(
            "stmm.upsert",
            &serde_json::json!({
                "blocks": [
                    {
                        "id": "sum-1",
                        "day": "2026-11-11",
                        "content": "must not land",
                        "sourceSessionIds": ["s2"],
                        "tokenEstimate": 9,
                        "createdAt": 20
                    },
                    { "id": "bad", "day": "2026-11", "content": "bad day" },
                ]
            }),
        )
        .expect_err("late invalid block must reject the update batch");
        assert!(
            err.contains("block 1"),
            "error must name the bad block: {err}"
        );

        let listed =
            handlers.get("stmm.list").unwrap()("stmm.list", &serde_json::json!({ "limit": 10 }))
                .unwrap();
        let summaries = listed["summaries"].as_array().unwrap();
        assert_eq!(summaries.len(), 1, "rejected batch must not add rows");
        assert_eq!(summaries[0]["id"], "sum-1");
        assert_eq!(summaries[0]["day"], "2026-11-10");
        assert_eq!(summaries[0]["content"], "original");
        assert_eq!(
            summaries[0]["source_session_ids"],
            serde_json::json!(["s1"])
        );
        assert_eq!(summaries[0]["token_estimate"], 4);
        assert_eq!(summaries[0]["created_at"], 10);
    }

    #[test]
    fn stmm_delete_removes_a_block_durably() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let handlers = verbs(&fixture);
        handlers.get("stmm.upsert").unwrap()(
            "stmm.upsert",
            &serde_json::json!({
                "blocks": [
                    { "id": "gone", "day": "2026-11-10", "content": "delete me" },
                    { "id": "kept", "day": "2026-11-10", "content": "keep me" },
                ]
            }),
        )
        .unwrap();

        let deleted = handlers.get("stmm.delete").unwrap()(
            "stmm.delete",
            &serde_json::json!({ "id": "gone" }),
        )
        .unwrap();
        assert_eq!(deleted["deleted"], true);
        assert_eq!(
            handlers.get("stmm.delete").unwrap()(
                "stmm.delete",
                &serde_json::json!({ "id": "gone" }),
            )
            .unwrap()["deleted"],
            false,
            "delete must be idempotent"
        );
        assert!(handlers.get("stmm.delete").unwrap()(
            "stmm.delete",
            &serde_json::json!({ "id": "  " }),
        )
        .is_err());

        let listed =
            handlers.get("stmm.list").unwrap()("stmm.list", &serde_json::json!({ "limit": 10 }))
                .unwrap();
        let ids: Vec<_> = listed["summaries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["kept"]);
        // A prune-only rebuild must not resurrect the deleted row.
        handlers.get("stmm.rebuild").unwrap()("stmm.rebuild", &serde_json::json!({})).unwrap();
        let after =
            handlers.get("stmm.list").unwrap()("stmm.list", &serde_json::json!({})).unwrap();
        let ids: Vec<_> = after["summaries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["kept"]);
    }

    #[test]
    fn stmm_delete_is_action_gated() {
        let fixture = isolated_gateway();
        let handlers = verbs(&fixture);
        let err =
            handlers.get("stmm.delete").unwrap()("stmm.delete", &serde_json::json!({ "id": "x" }))
                .expect_err("delete must be gated");
        assert!(
            err.starts_with(crate::gateway::ACTIONS_DISABLED_PREFIX),
            "{err}"
        );
    }

    // Contract: numeric fields are clamped, never trusted, and the source
    // session id list is bounded.
    #[test]
    fn stmm_upsert_clamps_numeric_fields() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let handlers = verbs(&fixture);
        let upsert = handlers.get("stmm.upsert").unwrap();

        let many: Vec<String> = (0..STMM_UPSERT_MAX_SOURCE_SESSION_IDS + 5)
            .map(|i| format!("s{i}"))
            .collect();
        let reply = upsert(
            "stmm.upsert",
            &serde_json::json!({
                "blocks": [
                    {
                        "id": "clamp-1",
                        "day": "2026-11-10",
                        "content": "big",
                        "tokenEstimate": u64::MAX,
                        "createdAt": u64::MAX,
                        "sourceSessionIds": many,
                    },
                    {
                        "id": "clamp-2",
                        "day": "2026-11-10",
                        "content": "negative",
                        "tokenEstimate": -5,
                        "createdAt": "not-a-number",
                    }
                ]
            }),
        )
        .unwrap();
        assert_eq!(reply["upserted"], 2);

        let listed =
            handlers.get("stmm.list").unwrap()("stmm.list", &serde_json::json!({ "limit": 10 }))
                .unwrap();
        let summaries = listed["summaries"].as_array().unwrap();
        let one = summaries
            .iter()
            .find(|s| s["id"] == "clamp-1")
            .expect("clamp-1 stored");
        assert_eq!(one["token_estimate"], i64::MAX);
        assert_eq!(one["created_at"], i64::MAX);
        assert_eq!(
            one["source_session_ids"].as_array().unwrap().len(),
            STMM_UPSERT_MAX_SOURCE_SESSION_IDS
        );
        let two = summaries
            .iter()
            .find(|s| s["id"] == "clamp-2")
            .expect("clamp-2 stored");
        assert_eq!(two["token_estimate"], 0);
        assert_eq!(two["created_at"], 0);
    }

    // Contract: `stmm.upsert` is a write, so it stays denied until the
    // operator opts in with `allowActions`.
    #[test]
    fn stmm_upsert_is_denied_without_actions_opt_in() {
        let fixture = isolated_gateway();
        let handlers = verbs(&fixture);
        let upsert = handlers
            .get("stmm.upsert")
            .expect("stmm.upsert must stay registered");
        let err = upsert(
            "stmm.upsert",
            &serde_json::json!({
                "blocks": [{ "id": "s", "day": "2026-11-10", "content": "x" }]
            }),
        )
        .expect_err("upsert must be denied by default");
        assert!(
            err.starts_with(crate::gateway::ACTIONS_DISABLED_PREFIX),
            "{err}"
        );
    }

    // Contract: re-sending a block with the same id replaces the stored row
    // (idempotent upsert), never a duplicate or a primary-key error.
    #[test]
    fn stmm_upsert_same_id_replaces_row() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let handlers = verbs(&fixture);
        let upsert = handlers.get("stmm.upsert").unwrap();

        let first = upsert(
            "stmm.upsert",
            &serde_json::json!({
                "blocks": [{
                    "id": "sum-1",
                    "day": "2026-11-10",
                    "content": "first",
                    "sourceSessionIds": ["s1"],
                    "tokenEstimate": 4,
                    "createdAt": 10
                }]
            }),
        )
        .unwrap();
        assert_eq!(first["upserted"], 1);

        // Same id, new body: must succeed and replace, not conflict.
        let second = upsert(
            "stmm.upsert",
            &serde_json::json!({
                "blocks": [{
                    "id": "sum-1",
                    "day": "2026-11-10",
                    "content": "second",
                    "tokenEstimate": 9,
                    "createdAt": 20
                }]
            }),
        )
        .unwrap();
        assert_eq!(second["upserted"], 1);

        let listed =
            handlers.get("stmm.list").unwrap()("stmm.list", &serde_json::json!({ "limit": 10 }))
                .unwrap();
        let summaries = listed["summaries"].as_array().unwrap();
        assert_eq!(summaries.len(), 1, "same id must not duplicate");
        assert_eq!(summaries[0]["content"], "second");
        assert_eq!(summaries[0]["token_estimate"], 9);
        assert_eq!(summaries[0]["created_at"], 20);
    }

    // Contract: repeated mixed batches (one update of an existing id plus
    // one new id) stay idempotent — each id lists exactly once, holding the
    // latest values, never duplicates.
    #[test]
    fn repeated_mixed_upsert_lists_unique_blocks() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let handlers = verbs(&fixture);
        let upsert = handlers.get("stmm.upsert").unwrap();

        let seed = upsert(
            "stmm.upsert",
            &serde_json::json!({
                "blocks": [{
                    "id": "block-a",
                    "day": "2026-11-10",
                    "content": "A original",
                    "sourceSessionIds": ["s1"],
                    "tokenEstimate": 1,
                    "createdAt": 10
                }]
            }),
        )
        .unwrap();
        assert_eq!(seed["upserted"], 1);

        let mixed = serde_json::json!({
            "blocks": [
                {
                    "id": "block-a",
                    "day": "2026-11-10",
                    "content": "A updated",
                    "sourceSessionIds": ["s2"],
                    "tokenEstimate": 2,
                    "createdAt": 20
                },
                {
                    "id": "block-b",
                    "day": "2026-11-10",
                    "content": "B new",
                    "sourceSessionIds": ["s3"],
                    "tokenEstimate": 3,
                    "createdAt": 30
                }
            ]
        });
        for _ in 0..2 {
            let reply = upsert("stmm.upsert", &mixed).unwrap();
            assert_eq!(reply["upserted"], 2);
        }

        let listed =
            handlers.get("stmm.list").unwrap()("stmm.list", &serde_json::json!({ "limit": 10 }))
                .unwrap();
        let summaries = listed["summaries"].as_array().unwrap();
        assert_eq!(summaries.len(), 2, "each block must list exactly once");
        let mut ids: Vec<&str> = summaries
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, vec!["block-a", "block-b"]);

        let a = summaries
            .iter()
            .find(|s| s["id"] == "block-a")
            .expect("block-a stored");
        assert_eq!(a["content"], "A updated");
        assert_eq!(a["token_estimate"], 2);
        assert_eq!(a["created_at"], 20);
        assert_eq!(a["source_session_ids"], serde_json::json!(["s2"]));

        let b = summaries
            .iter()
            .find(|s| s["id"] == "block-b")
            .expect("block-b stored");
        assert_eq!(b["content"], "B new");
        assert_eq!(b["token_estimate"], 3);
        assert_eq!(b["created_at"], 30);
        assert_eq!(b["source_session_ids"], serde_json::json!(["s3"]));
    }

    // Contract: the whole eight-frame STMM authority trace replays against the
    // REAL handlers. Every reply is compared byte-for-byte to the fixture with
    // zero normalization, so field renames or casing drift fail the test.
    #[test]
    fn stmm_authority_trace_replays_through_real_handlers() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let handlers = verbs(&fixture);

        let trace_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../anima-channel/fixtures/golden/trace.stmm.authority.json");
        let trace: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&trace_path).unwrap()).unwrap();
        let frames = trace["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 8, "authority trace must hold 8 frames");

        // Seed summary-1 through the REAL upsert handler using frame[2]'s
        // camelCase block BEFORE m1. The fixture's m1 already lists the row, so
        // a fresh store would otherwise answer with an empty list.
        let seed =
            handlers.get("stmm.upsert").unwrap()("stmm.upsert", &frames[2]["payload"]).unwrap();
        assert_eq!(seed["upserted"], 1);

        let m1 = handlers.get("stmm.list").unwrap()("stmm.list", &frames[0]["payload"]).unwrap();
        assert_eq!(m1, frames[1]["data"], "m1 reply must match fixture exactly");
        let row = &m1["summaries"][0];
        assert_eq!(row["token_estimate"], 3);
        assert_eq!(row["created_at"], 1764000000000000i64);
        assert_eq!(row["source_session_ids"], serde_json::json!(["s1"]));

        let m2 =
            handlers.get("stmm.upsert").unwrap()("stmm.upsert", &frames[2]["payload"]).unwrap();
        assert_eq!(m2, frames[3]["data"], "m2 reply must match fixture exactly");
        assert_eq!(m2["upserted"], 1);

        let m3 =
            handlers.get("stmm.delete").unwrap()("stmm.delete", &frames[4]["payload"]).unwrap();
        assert_eq!(m3, frames[5]["data"], "m3 reply must match fixture exactly");
        assert_eq!(m3["deleted"], true);

        let m4 = handlers.get("stmm.list").unwrap()("stmm.list", &frames[6]["payload"]).unwrap();
        assert_eq!(m4, frames[7]["data"], "m4 reply must match fixture exactly");
        assert!(
            m4["summaries"].as_array().unwrap().is_empty(),
            "delete must not resurrect"
        );
    }

    // Semantic reuse: this module owns the only isolated_gateway() /
    // enable_actions() / verbs() handler fixture, so the cards golden execution
    // proof lives here despite the STMM-named file (same handler-contract test).
    #[test]
    fn cards_golden_execution_replays_through_real_handlers() {
        let load = |name: &str| -> serde_json::Value {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../anima-channel/fixtures/golden")
                .join(name);
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
        };

        let fixture = isolated_gateway();
        let handlers = verbs(&fixture);

        // Fail-closed: a write verb is denied until the operator opts in.
        let err = handlers.get("cards.create").unwrap()(
            "cards.create",
            &load("cards.create.request.json"),
        )
        .expect_err("cards.create must be action-gated");
        assert!(
            err.starts_with(crate::gateway::ACTIONS_DISABLED_PREFIX),
            "{err}"
        );

        enable_actions(&fixture);
        let handlers = verbs(&fixture);

        // Seed through the REAL cards.create handler with the golden request.
        let created = handlers.get("cards.create").unwrap()(
            "cards.create",
            &load("cards.create.request.json"),
        )
        .unwrap();
        // PRE-projection invariant (a) on the REAL frame: the daemon mints a
        // non-empty string id (time + pid + counter, so never the golden card-7).
        let minted = created["id"]
            .as_str()
            .expect("cards.create must mint a string id");
        assert!(!minted.is_empty(), "cards.create id must not be empty");
        assert_ne!(minted, "card-7");
        // Projection (a): bind the minted id, then compare the reply exactly.
        let mut expected_create = load("cards.create.reply.json");
        expected_create["id"] = serde_json::json!(minted);
        assert_eq!(
            created, expected_create,
            "cards.create reply shape must match golden"
        );

        // cards.get is ungated and returns the stored document verbatim.
        let got =
            handlers.get("cards.get").unwrap()("cards.get", &serde_json::json!({ "id": minted }))
                .unwrap();
        assert_eq!(
            got,
            load("cards.get.reply.json"),
            "cards.get must return the stored document verbatim"
        );

        // cards.list: PRE-projection invariant (b) on the REAL frame: every
        // non-empty page carries a well-formed keyset cursor even when
        // truncated:false (gateway.rs list_next_cursor). Assert its shape on
        // the real frame, then bind the runtime-minted cursor VALUES into the
        // golden — updatedAt/rowId are generated at insert time, so they
        // cannot be static — and require exact equality with no projection.
        let listed =
            handlers.get("cards.list").unwrap()("cards.list", &serde_json::json!({ "limit": 50 }))
                .unwrap();
        assert_eq!(listed["truncated"], false, "golden page is not truncated");
        let cursor = listed
            .get("cursor")
            .expect("a non-empty cards page must carry a keyset cursor");
        assert!(
            cursor["updatedAt"].is_i64() && cursor["rowId"].is_i64(),
            "keyset cursor shape drifted: {cursor}"
        );
        let mut expected_list = load("cards.list.reply.json");
        expected_list["cards"][0]["id"] = serde_json::json!(minted);
        expected_list["cursor"]["updatedAt"] = cursor["updatedAt"].clone();
        expected_list["cursor"]["rowId"] = cursor["rowId"].clone();
        assert_eq!(
            listed, expected_list,
            "cards.list reply must match golden after id + cursor value binding"
        );

        // cards.update: bind the minted id into the golden request; the reply
        // has no projection and must match byte-for-byte.
        let mut update_req = load("cards.update.request.json");
        update_req["id"] = serde_json::json!(minted);
        let updated = handlers.get("cards.update").unwrap()("cards.update", &update_req).unwrap();
        assert_eq!(
            updated,
            load("cards.update.reply.json"),
            "cards.update reply must match golden exactly"
        );
        assert_eq!(updated["updated"], true);

        // cards.delete: same id binding; reply asserted exactly.
        let mut delete_req = load("cards.delete.request.json");
        delete_req["id"] = serde_json::json!(minted);
        let deleted = handlers.get("cards.delete").unwrap()("cards.delete", &delete_req).unwrap();
        assert_eq!(
            deleted,
            load("cards.delete.reply.json"),
            "cards.delete reply must match golden exactly"
        );
        assert_eq!(deleted["deleted"], true);
    }
    #[test]
    fn stmm_rebuild_reports_reply_shape_and_counts() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let handlers = verbs(&fixture);
        let db = fixture.core.db().unwrap();
        let sessions = anima_store::SessionRepo::new(db.clone());
        let messages = anima_store::MessageRepo::new(db.clone());
        sessions.create("s1", "one").unwrap();
        sessions.create("s2", "two").unwrap();
        messages
            .insert(&anima_store::StoredMessage {
                id: "m1".into(),
                session_id: "s1".into(),
                role: "user".into(),
                content: "hi".into(),
                created_at: 1_700_000_000_000,
                metadata: serde_json::json!({}),
            })
            .unwrap();
        messages
            .insert(&anima_store::StoredMessage {
                id: "m2".into(),
                session_id: "s2".into(),
                role: "user".into(),
                content: "hello".into(),
                created_at: 1_700_086_400_000,
                metadata: serde_json::json!({}),
            })
            .unwrap();

        let svc = fixture.core.stmm_service().unwrap();
        svc.register_client(
            "mock",
            Arc::new(MockRebuildProvider::scripted(&["summary"])),
        );

        let rebuild = handlers.get("stmm.rebuild").unwrap();
        let reply = rebuild(
            "stmm.rebuild",
            &serde_json::json!({ "provider_id": "mock", "model": "mock-model" }),
        )
        .unwrap();
        assert!(reply.get("created").is_some());
        assert!(reply.get("updated").is_some());
        assert!(reply.get("skipped").is_some());
        assert!(reply.get("pruned").is_some());
        assert!(reply["created"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn card_metadata_flags_do_not_leak_into_exported_document() {
        let fixture = isolated_gateway();
        enable_actions(&fixture);
        let handlers = verbs(&fixture);
        let document = serde_json::json!({
            "name": "Opaque Vendor Card",
            "data": {
                "name": "Opaque Vendor Card",
                "description": "kept verbatim",
                "extensions": {
                    "vendor": { "opaque": [1, "two", { "nested": true }], "liked": "vendor-value" }
                }
            },
            "vendor_top_level": { "nested": [true, 42, "x"] }
        });
        let created = handlers.get("cards.create").unwrap()(
            "cards.create",
            &serde_json::json!({ "name": "Opaque Vendor Card", "document": document }),
        )
        .unwrap();
        let id = created["id"].as_str().expect("minted id").to_string();
        let set = handlers.get("cards.metadata.set").unwrap()(
            "cards.metadata.set",
            &serde_json::json!({ "id": id, "liked": true, "bookmarked": true }),
        )
        .unwrap();
        assert_eq!(
            set,
            serde_json::json!({ "id": id, "liked": true, "bookmarked": true })
        );
        let metadata = handlers.get("cards.metadata").unwrap()(
            "cards.metadata",
            &serde_json::json!({ "id": id }),
        )
        .unwrap();
        assert_eq!(
            metadata,
            serde_json::json!({ "id": id, "liked": true, "bookmarked": true })
        );
        let exported =
            handlers.get("cards.export").unwrap()("cards.export", &serde_json::json!({ "id": id }))
                .unwrap();
        assert_eq!(
            exported["card"], document,
            "export must equal the created document"
        );
        let decoded: serde_json::Value =
            serde_json::from_str(exported["json"].as_str().expect("export json")).unwrap();
        assert_eq!(
            decoded, document,
            "decoded export json must equal the original"
        );
        assert_eq!(
            decoded.pointer("/data/extensions/vendor/liked"),
            Some(&serde_json::json!("vendor-value"))
        );
    }
}
