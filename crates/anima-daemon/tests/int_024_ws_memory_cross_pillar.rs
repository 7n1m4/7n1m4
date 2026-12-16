// SPDX-License-Identifier: MIT
//! Live-daemon WebSocket integration tests for cross-pillar memory workflows
//! and universe/character scope isolation over real WS RPCs.

mod common;

use common::{TestDaemon, WsClient};
use serde_json::json;

/// Two distinct (universe_id, character_id) scopes used across every test.
const SCOPE_A_UNIV: &str = "univ-alpha";
const SCOPE_A_CHAR: &str = "char-aria";
const SCOPE_B_UNIV: &str = "univ-beta";
const SCOPE_B_CHAR: &str = "char-boreas";

/// Connect a fresh client to a fresh daemon.
async fn harness() -> (TestDaemon, WsClient) {
    let daemon = TestDaemon::start();
    let client = daemon.connect().await;
    (daemon, client)
}

// ---------------------------------------------------------------------------
// Test 1: journal cross-scope isolation (append + search)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ws_memory_journal_cross_scope_isolation() {
    let (_daemon, mut client) = harness().await;

    // Append entries in both scopes.
    let a1 = client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Alpha scope: constellations over the hilltop",
                "kind": "milestone",
                "characterId": SCOPE_A_CHAR,
                "universeId": SCOPE_A_UNIV,
                "embedding": [1.0, 0.0, 0.0]
            }),
        )
        .await;
    let a1_id = a1["id"].as_str().expect("journal id a1").to_string();

    let a2 = client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Alpha scope: matcha tea at the observatory",
                "kind": "note",
                "characterId": SCOPE_A_CHAR,
                "universeId": SCOPE_A_UNIV,
                "embedding": [0.0, 1.0, 0.0]
            }),
        )
        .await;
    let a2_id = a2["id"].as_str().expect("journal id a2").to_string();

    let b1 = client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Beta scope: river stones under moonlight",
                "kind": "milestone",
                "characterId": SCOPE_B_CHAR,
                "universeId": SCOPE_B_UNIV,
                "embedding": [0.0, 0.0, 1.0]
            }),
        )
        .await;
    let b1_id = b1["id"].as_str().expect("journal id b1").to_string();

    // Scope A search must return only scope A entries.
    let a_search = client
        .rpc_expect_ok(
            "journal.search",
            json!({
                "query": "",
                "characterId": SCOPE_A_CHAR,
                "universeId": SCOPE_A_UNIV,
            }),
        )
        .await;
    let a_entries = a_search["entries"].as_array().unwrap();
    assert_eq!(a_entries.len(), 2);
    assert!(
        a_entries.iter().any(|e| e["id"] == a1_id),
        "scope A must contain a1_id"
    );
    assert!(
        a_entries.iter().any(|e| e["id"] == a2_id),
        "scope A must contain a2_id"
    );
    assert!(
        !a_entries.iter().any(|e| e["id"] == b1_id),
        "scope A must not leak b1_id"
    );

    // Scope B search must return only scope B entries.
    let b_search = client
        .rpc_expect_ok(
            "journal.search",
            json!({
                "query": "",
                "characterId": SCOPE_B_CHAR,
                "universeId": SCOPE_B_UNIV,
            }),
        )
        .await;
    let b_entries = b_search["entries"].as_array().unwrap();
    assert_eq!(b_entries.len(), 1);
    assert_eq!(b_entries[0]["id"], b1_id);

    // Substring search within scope A must not surface scope B text.
    let a_substr = client
        .rpc_expect_ok(
            "journal.search",
            json!({
                "query": "constellations",
                "characterId": SCOPE_A_CHAR,
                "universeId": SCOPE_A_UNIV,
            }),
        )
        .await;
    let a_sub_entries = a_substr["entries"].as_array().unwrap();
    assert_eq!(a_sub_entries.len(), 1);
    assert_eq!(a_sub_entries[0]["id"], a1_id);

    client.close().await;
}

// ---------------------------------------------------------------------------
// Test 2: STMM cross-scope isolation (upsert + list + delete)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ws_memory_stmm_cross_scope_isolation() {
    let (_daemon, mut client) = harness().await;

    // Upsert daily summaries in both scopes.
    let upserted = client
        .rpc_expect_ok(
            "stmm.upsert",
            json!({
                "blocks": [
                    {
                        "id": "stmm-a-1",
                        "day": "2026-12-15",
                        "content": "Alpha daily summary one",
                        "characterId": SCOPE_A_CHAR,
                        "universeId": SCOPE_A_UNIV,
                        "tokenEstimate": 12,
                    },
                    {
                        "id": "stmm-a-2",
                        "day": "2026-12-16",
                        "content": "Alpha daily summary two",
                        "characterId": SCOPE_A_CHAR,
                        "universeId": SCOPE_A_UNIV,
                        "tokenEstimate": 18,
                    },
                    {
                        "id": "stmm-b-1",
                        "day": "2026-12-15",
                        "content": "Beta daily summary one",
                        "characterId": SCOPE_B_CHAR,
                        "universeId": SCOPE_B_UNIV,
                        "tokenEstimate": 9,
                    }
                ]
            }),
        )
        .await;
    assert_eq!(upserted["upserted"], 3);

    // List scope A → exactly two blocks.
    let a_list = client
        .rpc_expect_ok(
            "stmm.list",
            json!({ "characterId": SCOPE_A_CHAR, "universeId": SCOPE_A_UNIV }),
        )
        .await;
    let a_summaries = a_list["summaries"].as_array().unwrap();
    assert_eq!(a_summaries.len(), 2);
    assert!(
        a_summaries.iter().any(|s| s["id"] == "stmm-a-1"),
        "scope A must contain stmm-a-1"
    );
    assert!(
        a_summaries.iter().any(|s| s["id"] == "stmm-a-2"),
        "scope A must contain stmm-a-2"
    );
    assert!(
        !a_summaries.iter().any(|s| s["id"] == "stmm-b-1"),
        "scope A must not leak stmm-b-1"
    );

    // List scope B → exactly one block.
    let b_list = client
        .rpc_expect_ok(
            "stmm.list",
            json!({ "characterId": SCOPE_B_CHAR, "universeId": SCOPE_B_UNIV }),
        )
        .await;
    let b_summaries = b_list["summaries"].as_array().unwrap();
    assert_eq!(b_summaries.len(), 1);
    assert_eq!(b_summaries[0]["id"], "stmm-b-1");

    // Deleting a scope-A block must not affect scope B.
    let del_a = client
        .rpc_expect_ok("stmm.delete", json!({ "id": "stmm-a-1" }))
        .await;
    assert_eq!(del_a["deleted"], true);

    let a_list_after = client
        .rpc_expect_ok(
            "stmm.list",
            json!({ "characterId": SCOPE_A_CHAR, "universeId": SCOPE_A_UNIV }),
        )
        .await;
    assert_eq!(a_list_after["summaries"].as_array().unwrap().len(), 1);

    let b_list_after = client
        .rpc_expect_ok(
            "stmm.list",
            json!({ "characterId": SCOPE_B_CHAR, "universeId": SCOPE_B_UNIV }),
        )
        .await;
    assert_eq!(b_list_after["summaries"].as_array().unwrap().len(), 1);
    assert_eq!(b_list_after["summaries"][0]["id"], "stmm-b-1");

    client.close().await;
}

// ---------------------------------------------------------------------------
// Test 3: echo chip cross-scope isolation (upsert + list + delete)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ws_memory_echo_cross_scope_isolation() {
    let (_daemon, mut client) = harness().await;

    // Upsert echo chips in both scopes. Note: echo verbs use snake_case scope keys.
    client
        .rpc_expect_ok(
            "echo.upsert",
            json!({
                "id": "chip-a-1",
                "character_id": SCOPE_A_CHAR,
                "universe_id": SCOPE_A_UNIV,
                "chip_json": "{\"label\":\"stargazer\",\"weight\":0.9}",
                "created_at": 1_700_000_100_000i64
            }),
        )
        .await;

    client
        .rpc_expect_ok(
            "echo.upsert",
            json!({
                "id": "chip-b-1",
                "character_id": SCOPE_B_CHAR,
                "universe_id": SCOPE_B_UNIV,
                "chip_json": "{\"label\":\"riverwalker\",\"weight\":0.4}",
                "created_at": 1_700_000_200_000i64
            }),
        )
        .await;

    // List scope A → only chip-a-1.
    let a_list = client
        .rpc_expect_ok(
            "echo.list",
            json!({ "character_id": SCOPE_A_CHAR, "universe_id": SCOPE_A_UNIV }),
        )
        .await;
    let a_chips = a_list["chips"].as_array().unwrap();
    assert_eq!(a_chips.len(), 1);
    assert_eq!(a_chips[0]["id"], "chip-a-1");
    assert_eq!(a_chips[0]["universe_id"], SCOPE_A_UNIV);

    // List scope B → only chip-b-1.
    let b_list = client
        .rpc_expect_ok(
            "echo.list",
            json!({ "character_id": SCOPE_B_CHAR, "universe_id": SCOPE_B_UNIV }),
        )
        .await;
    let b_chips = b_list["chips"].as_array().unwrap();
    assert_eq!(b_chips.len(), 1);
    assert_eq!(b_chips[0]["id"], "chip-b-1");
    assert_eq!(b_chips[0]["universe_id"], SCOPE_B_UNIV);

    // Delete scope A chip; scope B must be untouched.
    let del_a = client
        .rpc_expect_ok("echo.delete", json!({ "id": "chip-a-1" }))
        .await;
    assert_eq!(del_a["ok"], true);

    let a_list_after = client
        .rpc_expect_ok(
            "echo.list",
            json!({ "character_id": SCOPE_A_CHAR, "universe_id": SCOPE_A_UNIV }),
        )
        .await;
    assert!(a_list_after["chips"].as_array().unwrap().is_empty());

    let b_list_after = client
        .rpc_expect_ok(
            "echo.list",
            json!({ "character_id": SCOPE_B_CHAR, "universe_id": SCOPE_B_UNIV }),
        )
        .await;
    assert_eq!(b_list_after["chips"].as_array().unwrap().len(), 1);
    assert_eq!(b_list_after["chips"][0]["id"], "chip-b-1");

    client.close().await;
}

// ---------------------------------------------------------------------------
// Test 4: event_log append + recent + clear
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ws_memory_event_log_append_recent_clear() {
    let (_daemon, mut client) = harness().await;

    client
        .rpc_expect_ok(
            "event_log.append",
            json!({
                "category": "chat",
                "type": "turn.complete",
                "source": "e2e",
                "textSummary": "Alpha scope event one"
            }),
        )
        .await;

    client
        .rpc_expect_ok(
            "event_log.append",
            json!({
                "category": "system",
                "type": "scene.change",
                "source": "e2e",
                "textSummary": "Beta scope event two"
            }),
        )
        .await;

    let recent = client
        .rpc_expect_ok("event_log.recent", json!({ "limit": 10 }))
        .await;
    let events = recent["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert!(recent["text"]
        .as_str()
        .unwrap()
        .contains("Alpha scope event one"));
    assert!(recent["text"]
        .as_str()
        .unwrap()
        .contains("Beta scope event two"));

    let cleared = client.rpc_expect_ok("event_log.clear", json!({})).await;
    assert_eq!(cleared["ok"], true);

    let recent_after = client
        .rpc_expect_ok("event_log.recent", json!({ "limit": 10 }))
        .await;
    assert!(recent_after["events"].as_array().unwrap().is_empty());
    assert!(recent_after["text"].as_str().unwrap().is_empty());

    client.close().await;
}

// ---------------------------------------------------------------------------
// Test 5: deletion isolation across all pillars (delete in scope A, scope B intact)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ws_memory_deletion_isolation_across_scopes() {
    let (_daemon, mut client) = harness().await;

    // Seed all three pillars in both scopes.
    let j_a = client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Alpha journal entry to be deleted",
                "kind": "note",
                "characterId": SCOPE_A_CHAR,
                "universeId": SCOPE_A_UNIV,
            }),
        )
        .await;
    let j_a_id = j_a["id"].as_str().expect("journal id j_a").to_string();

    let j_b = client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Beta journal entry that must survive",
                "kind": "note",
                "characterId": SCOPE_B_CHAR,
                "universeId": SCOPE_B_UNIV,
            }),
        )
        .await;
    let j_b_id = j_b["id"].as_str().expect("journal id j_b").to_string();

    client
        .rpc_expect_ok(
            "stmm.upsert",
            json!({
                "blocks": [
                    {
                        "id": "stmm-del-a",
                        "day": "2026-12-15",
                        "content": "Alpha STMM to be deleted",
                        "characterId": SCOPE_A_CHAR,
                        "universeId": SCOPE_A_UNIV,
                    },
                    {
                        "id": "stmm-del-b",
                        "day": "2026-12-15",
                        "content": "Beta STMM that must survive",
                        "characterId": SCOPE_B_CHAR,
                        "universeId": SCOPE_B_UNIV,
                    }
                ]
            }),
        )
        .await;

    client
        .rpc_expect_ok(
            "echo.upsert",
            json!({
                "id": "echo-del-a",
                "character_id": SCOPE_A_CHAR,
                "universe_id": SCOPE_A_UNIV,
                "chip_json": "{\"label\":\"alpha-delete\"}",
            }),
        )
        .await;

    client
        .rpc_expect_ok(
            "echo.upsert",
            json!({
                "id": "echo-del-b",
                "character_id": SCOPE_B_CHAR,
                "universe_id": SCOPE_B_UNIV,
                "chip_json": "{\"label\":\"beta-survive\"}",
            }),
        )
        .await;

    // Delete scope-A entries across all pillars.
    let j_del = client
        .rpc_expect_ok("journal.delete", json!({ "id": j_a_id }))
        .await;
    assert_eq!(j_del["deleted"], true);

    let stmm_del = client
        .rpc_expect_ok("stmm.delete", json!({ "id": "stmm-del-a" }))
        .await;
    assert_eq!(stmm_del["deleted"], true);

    let echo_del = client
        .rpc_expect_ok("echo.delete", json!({ "id": "echo-del-a" }))
        .await;
    assert_eq!(echo_del["ok"], true);

    // Scope A must now be empty across all pillars.
    let j_a_search = client
        .rpc_expect_ok(
            "journal.search",
            json!({ "query": "", "characterId": SCOPE_A_CHAR, "universeId": SCOPE_A_UNIV }),
        )
        .await;
    assert!(j_a_search["entries"].as_array().unwrap().is_empty());

    let stmm_a_list = client
        .rpc_expect_ok(
            "stmm.list",
            json!({ "characterId": SCOPE_A_CHAR, "universeId": SCOPE_A_UNIV }),
        )
        .await;
    assert!(stmm_a_list["summaries"].as_array().unwrap().is_empty());

    let echo_a_list = client
        .rpc_expect_ok(
            "echo.list",
            json!({ "character_id": SCOPE_A_CHAR, "universe_id": SCOPE_A_UNIV }),
        )
        .await;
    assert!(echo_a_list["chips"].as_array().unwrap().is_empty());

    // Scope B must be completely untouched.
    let j_b_search = client
        .rpc_expect_ok(
            "journal.search",
            json!({ "query": "", "characterId": SCOPE_B_CHAR, "universeId": SCOPE_B_UNIV }),
        )
        .await;
    let j_b_entries = j_b_search["entries"].as_array().unwrap();
    assert_eq!(j_b_entries.len(), 1);
    assert_eq!(j_b_entries[0]["id"], j_b_id);

    let stmm_b_list = client
        .rpc_expect_ok(
            "stmm.list",
            json!({ "characterId": SCOPE_B_CHAR, "universeId": SCOPE_B_UNIV }),
        )
        .await;
    let stmm_b_entries = stmm_b_list["summaries"].as_array().unwrap();
    assert_eq!(stmm_b_entries.len(), 1);
    assert_eq!(stmm_b_entries[0]["id"], "stmm-del-b");

    let echo_b_list = client
        .rpc_expect_ok(
            "echo.list",
            json!({ "character_id": SCOPE_B_CHAR, "universe_id": SCOPE_B_UNIV }),
        )
        .await;
    let echo_b_entries = echo_b_list["chips"].as_array().unwrap();
    assert_eq!(echo_b_entries.len(), 1);
    assert_eq!(echo_b_entries[0]["id"], "echo-del-b");

    client.close().await;
}

// ---------------------------------------------------------------------------
// Test 6: journal semantic search respects scope (queryEmbedding)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ws_memory_journal_semantic_scope_respected() {
    let (_daemon, mut client) = harness().await;

    // Alpha scope entries with distinct embeddings.
    client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Alpha: astronomy and constellations",
                "kind": "note",
                "characterId": SCOPE_A_CHAR,
                "universeId": SCOPE_A_UNIV,
                "embedding": [1.0, 0.0, 0.0],
            }),
        )
        .await;
    client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Alpha: matcha and tea ceremony",
                "kind": "note",
                "characterId": SCOPE_A_CHAR,
                "universeId": SCOPE_A_UNIV,
                "embedding": [0.0, 1.0, 0.0],
            }),
        )
        .await;

    // Beta scope entry with an embedding close to the query vector.
    let b_entry = client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Beta: cosmos and stars",
                "kind": "note",
                "characterId": SCOPE_B_CHAR,
                "universeId": SCOPE_B_UNIV,
                "embedding": [0.9, 0.1, 0.0],
            }),
        )
        .await;
    let b_id = b_entry["id"].as_str().expect("journal id b").to_string();

    // Query in scope A with an embedding close to beta's entry — scope A must
    // still only return alpha entries even though beta's is semantically nearer.
    let a_search = client
        .rpc_expect_ok(
            "journal.search",
            json!({
                "query": "",
                "characterId": SCOPE_A_CHAR,
                "universeId": SCOPE_A_UNIV,
                "queryEmbedding": [1.0, 0.0, 0.0],
            }),
        )
        .await;
    let a_entries = a_search["entries"].as_array().unwrap();
    assert_eq!(a_entries.len(), 2);
    assert!(
        !a_entries.iter().any(|e| e["id"] == b_id),
        "scope A semantic search must not leak beta entry b_id"
    );

    // Query in scope B returns only the beta entry.
    let b_search = client
        .rpc_expect_ok(
            "journal.search",
            json!({
                "query": "",
                "characterId": SCOPE_B_CHAR,
                "universeId": SCOPE_B_UNIV,
                "queryEmbedding": [0.9, 0.1, 0.0],
            }),
        )
        .await;
    let b_entries = b_search["entries"].as_array().unwrap();
    assert_eq!(b_entries.len(), 1);
    assert_eq!(b_entries[0]["id"], b_id);

    client.close().await;
}

// ---------------------------------------------------------------------------
// Test 7: combined cross-pillar isolation across both scopes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn ws_memory_all_pillars_cross_scope_isolation() {
    let (_daemon, mut client) = harness().await;

    // --- Pillar 1: journal ---
    let ja = client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Alpha journal marker",
                "kind": "note",
                "characterId": SCOPE_A_CHAR,
                "universeId": SCOPE_A_UNIV,
            }),
        )
        .await;
    let jb = client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Beta journal marker",
                "kind": "note",
                "characterId": SCOPE_B_CHAR,
                "universeId": SCOPE_B_UNIV,
            }),
        )
        .await;

    // --- Pillar 2: STMM ---
    client
        .rpc_expect_ok(
            "stmm.upsert",
            json!({
                "blocks": [
                    {
                        "id": "stmm-all-a",
                        "day": "2026-12-16",
                        "content": "Alpha STMM marker",
                        "characterId": SCOPE_A_CHAR,
                        "universeId": SCOPE_A_UNIV,
                    },
                    {
                        "id": "stmm-all-b",
                        "day": "2026-12-16",
                        "content": "Beta STMM marker",
                        "characterId": SCOPE_B_CHAR,
                        "universeId": SCOPE_B_UNIV,
                    }
                ]
            }),
        )
        .await;

    // --- Pillar 3: echo chips ---
    client
        .rpc_expect_ok(
            "echo.upsert",
            json!({
                "id": "echo-all-a",
                "character_id": SCOPE_A_CHAR,
                "universe_id": SCOPE_A_UNIV,
                "chip_json": "{\"label\":\"alpha\"}",
            }),
        )
        .await;
    client
        .rpc_expect_ok(
            "echo.upsert",
            json!({
                "id": "echo-all-b",
                "character_id": SCOPE_B_CHAR,
                "universe_id": SCOPE_B_UNIV,
                "chip_json": "{\"label\":\"beta\"}",
            }),
        )
        .await;

    // --- Pillar 4: event_log (global, no scope) ---
    client
        .rpc_expect_ok(
            "event_log.append",
            json!({
                "category": "chat",
                "type": "turn.complete",
                "source": "combined",
                "textSummary": "combined isolation probe"
            }),
        )
        .await;

    // Verify each scope sees only its own entries for the scoped pillars.
    let a_journal = client
        .rpc_expect_ok(
            "journal.search",
            json!({ "query": "", "characterId": SCOPE_A_CHAR, "universeId": SCOPE_A_UNIV }),
        )
        .await;
    assert_eq!(a_journal["entries"].as_array().unwrap().len(), 1);
    assert_eq!(a_journal["entries"][0]["id"], ja["id"]);

    let b_journal = client
        .rpc_expect_ok(
            "journal.search",
            json!({ "query": "", "characterId": SCOPE_B_CHAR, "universeId": SCOPE_B_UNIV }),
        )
        .await;
    assert_eq!(b_journal["entries"].as_array().unwrap().len(), 1);
    assert_eq!(b_journal["entries"][0]["id"], jb["id"]);

    let a_stmm = client
        .rpc_expect_ok(
            "stmm.list",
            json!({ "characterId": SCOPE_A_CHAR, "universeId": SCOPE_A_UNIV }),
        )
        .await;
    assert_eq!(a_stmm["summaries"].as_array().unwrap().len(), 1);
    assert_eq!(a_stmm["summaries"][0]["id"], "stmm-all-a");

    let b_stmm = client
        .rpc_expect_ok(
            "stmm.list",
            json!({ "characterId": SCOPE_B_CHAR, "universeId": SCOPE_B_UNIV }),
        )
        .await;
    assert_eq!(b_stmm["summaries"].as_array().unwrap().len(), 1);
    assert_eq!(b_stmm["summaries"][0]["id"], "stmm-all-b");

    let a_echo = client
        .rpc_expect_ok(
            "echo.list",
            json!({ "character_id": SCOPE_A_CHAR, "universe_id": SCOPE_A_UNIV }),
        )
        .await;
    assert_eq!(a_echo["chips"].as_array().unwrap().len(), 1);
    assert_eq!(a_echo["chips"][0]["id"], "echo-all-a");

    let b_echo = client
        .rpc_expect_ok(
            "echo.list",
            json!({ "character_id": SCOPE_B_CHAR, "universe_id": SCOPE_B_UNIV }),
        )
        .await;
    assert_eq!(b_echo["chips"].as_array().unwrap().len(), 1);
    assert_eq!(b_echo["chips"][0]["id"], "echo-all-b");

    // event_log.clear empties the global log regardless of scope.
    let cleared = client.rpc_expect_ok("event_log.clear", json!({})).await;
    assert_eq!(cleared["ok"], true);
    let recent = client
        .rpc_expect_ok("event_log.recent", json!({ "limit": 10 }))
        .await;
    assert!(recent["events"].as_array().unwrap().is_empty());

    client.close().await;
}
