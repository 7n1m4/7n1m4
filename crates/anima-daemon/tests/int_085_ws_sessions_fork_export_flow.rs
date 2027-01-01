// SPDX-License-Identifier: MIT
//! Deterministic live-daemon WebSocket integration tests for the session
//! fork/export/import flow.
//!
//! Exercises `sessions.create`, `sessions.activate`, `sessions.fork`,
//! `sessions.export`, `sessions.import`, `sessions.universe.set` (retag),
//! `sessions.character.set`, `chat.history`, and `sessions.delete` end-to-end
//! against the real compiled `anima-daemon` binary through the shared
//! `TestDaemon` harness.

mod common;

use common::TestDaemon;
use serde_json::{json, Value};

fn seed_jsonl(session_id: &str, title: &str, messages: &[Value]) -> String {
    let mut lines = Vec::new();
    lines.push(
        json!({
            "type": "session",
            "session": {
                "id": session_id,
                "title": title,
                "created_at": 1_700_000_100_000i64,
                "updated_at": 1_700_000_200_000i64,
                "metadata": {}
            }
        })
        .to_string(),
    );
    for msg in messages {
        lines.push(msg.to_string());
    }
    lines.join("\n") + "\n"
}

fn user_msg(id: &str, session_id: &str, content: &str, created_at: i64) -> Value {
    json!({
        "type": "message",
        "message": {
            "id": id,
            "session_id": session_id,
            "role": "user",
            "content": content,
            "created_at": created_at,
            "metadata": {}
        }
    })
}

fn assistant_msg(id: &str, session_id: &str, content: &str, created_at: i64) -> Value {
    json!({
        "type": "message",
        "message": {
            "id": id,
            "session_id": session_id,
            "role": "assistant",
            "content": content,
            "created_at": created_at,
            "metadata": {}
        }
    })
}

#[tokio::test]
async fn ws_session_create_activate_list_and_delete_round_trip() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    // Create two sessions with distinct stamps.
    let created_a = client
        .rpc_expect_ok(
            "sessions.create",
            json!({
                "title": "Alpha",
                "characterId": "char-a",
                "universeId": "univ-a",
                "metadata": { "tag": "a" }
            }),
        )
        .await;
    let id_a = created_a["sessionId"]
        .as_str()
        .expect("sessionId a")
        .to_string();
    assert_eq!(created_a["title"], "Alpha");
    assert_eq!(created_a["metadata"]["characterId"], "char-a");
    assert_eq!(created_a["metadata"]["universeId"], "univ-a");
    assert_eq!(created_a["metadata"]["tag"], "a");

    let created_b = client
        .rpc_expect_ok(
            "sessions.create",
            json!({ "title": "Beta", "metadata": { "tag": "b" } }),
        )
        .await;
    let id_b = created_b["sessionId"]
        .as_str()
        .expect("sessionId b")
        .to_string();
    assert_eq!(created_b["title"], "Beta");

    // sessions.list surfaces both.
    let listed = client.rpc_expect_ok("sessions.list", json!({})).await;
    let ids: Vec<String> = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["id"].as_str().map(str::to_string))
        .collect();
    assert!(ids.contains(&id_a));
    assert!(ids.contains(&id_b));

    // sessions.activate + error on unknown.
    let act = client
        .rpc_expect_ok("sessions.activate", json!({ "session_id": &id_a }))
        .await;
    assert_eq!(act["ok"], true);
    assert_eq!(act["session_id"], id_a);
    client
        .rpc_expect_err(
            "sessions.activate",
            json!({ "session_id": "does-not-exist" }),
            "rpc_handler_error",
        )
        .await;

    // Delete both; second delete of each reports false.
    for id in [&id_a, &id_b] {
        let del = client
            .rpc_expect_ok("sessions.delete", json!({ "sessionId": id }))
            .await;
        assert_eq!(del["deleted"], true);
        let del_again = client
            .rpc_expect_ok("sessions.delete", json!({ "sessionId": id }))
            .await;
        assert_eq!(del_again["deleted"], false);
    }

    // Both gone from the list.
    let listed2 = client.rpc_expect_ok("sessions.list", json!({})).await;
    let ids2: Vec<String> = listed2["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["id"].as_str().map(str::to_string))
        .collect();
    assert!(!ids2.contains(&id_a));
    assert!(!ids2.contains(&id_b));

    client.close().await;
}

#[tokio::test]
async fn ws_session_import_export_fork_prefix_flow() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let session_id = "sess-ief-1";
    let jsonl = seed_jsonl(
        session_id,
        "IEF Chat",
        &[
            user_msg("m1", session_id, "Hello there", 1_700_000_101_000),
            assistant_msg("m2", session_id, "Hi back at you", 1_700_000_102_000),
            user_msg("m3", session_id, "What is the plan?", 1_700_000_103_000),
        ],
    );

    // Import applies fresh content.
    let imp = client
        .rpc_expect_ok("sessions.import", json!({ "jsonl": &jsonl }))
        .await;
    assert_eq!(imp["status"], "applied");

    // Re-importing identical content is a duplicate.
    let imp_dup = client
        .rpc_expect_ok("sessions.import", json!({ "jsonl": &jsonl }))
        .await;
    assert_eq!(imp_dup["status"], "duplicate");

    // Full history: header + 3 messages (ordering not guaranteed).
    let hist = client
        .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
        .await;
    let msgs = hist["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3);
    assert_eq!(hist["truncated"], false);

    // Export round-trips the same 4 JSONL lines (1 session header + 3 messages).
    let exported = client
        .rpc_expect_ok("sessions.export", json!({ "session_id": session_id }))
        .await;
    let exported_jsonl = exported["jsonl"].as_str().expect("jsonl string");
    let lines: Vec<&str> = exported_jsonl
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(
        lines.len(),
        4,
        "exported jsonl must be 1 session header + 3 messages"
    );

    // Fork at index 2 keeps exactly the first 2 messages under a new id.
    let forked = client
        .rpc_expect_ok(
            "sessions.fork",
            json!({ "session_id": session_id, "at_index": 2 }),
        )
        .await;
    let forked_id = forked["session_id"]
        .as_str()
        .expect("forked id")
        .to_string();
    assert_ne!(forked_id, session_id);

    let fork_hist = client
        .rpc_expect_ok("chat.history", json!({ "session_id": &forked_id }))
        .await;
    let fork_msgs = fork_hist["messages"].as_array().unwrap();
    assert_eq!(fork_msgs.len(), 2);

    // Original session retains all 3 messages (fork does not truncate source).
    let hist_after_fork = client
        .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
        .await;
    assert_eq!(hist_after_fork["messages"].as_array().unwrap().len(), 3);

    // Clean up both.
    for id in [&forked_id, session_id] {
        let del = client
            .rpc_expect_ok("sessions.delete", json!({ "sessionId": id }))
            .await;
        assert_eq!(del["deleted"], true);
    }

    client.close().await;
}

#[tokio::test]
async fn ws_session_universe_and_character_retag_flow() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let created = client
        .rpc_expect_ok(
            "sessions.create",
            json!({
                "title": "Retag Session",
                "characterId": "char-orig",
                "universeId": "univ-orig",
                "metadata": { "extra": "keep" }
            }),
        )
        .await;
    let id = created["sessionId"]
        .as_str()
        .expect("sessionId")
        .to_string();

    // Retag universe: universe.set moves universe-scoped artifacts.
    let set_u = client
        .rpc_expect_ok(
            "sessions.universe.set",
            json!({ "session_id": &id, "universe_id": "univ-new" }),
        )
        .await;
    assert_eq!(set_u["ok"], true);
    assert_eq!(set_u["universe_id"], "univ-new");

    // Confirm metadata persisted.
    let listed = client.rpc_expect_ok("sessions.list", json!({})).await;
    let row = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id)
        .expect("session row in list");
    assert_eq!(row["metadata"]["universeId"], "univ-new");
    assert_eq!(row["metadata"]["extra"], "keep"); // other keys preserved

    // Set character.
    let set_c = client
        .rpc_expect_ok(
            "sessions.character.set",
            json!({ "session_id": &id, "character_id": "char-new" }),
        )
        .await;
    assert_eq!(set_c["ok"], true);
    assert_eq!(set_c["character_id"], "char-new");

    // Unknown session errors.
    client
        .rpc_expect_err(
            "sessions.universe.set",
            json!({ "session_id": "nope", "universe_id": "univ-x" }),
            "rpc_handler_error",
        )
        .await;
    client
        .rpc_expect_err(
            "sessions.character.set",
            json!({ "session_id": "nope", "character_id": "char-x" }),
            "rpc_handler_error",
        )
        .await;

    let del = client
        .rpc_expect_ok("sessions.delete", json!({ "sessionId": &id }))
        .await;
    assert_eq!(del["deleted"], true);

    client.close().await;
}

#[tokio::test]
async fn ws_session_fork_at_zero_and_full_history() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let session_id = "sess-fork-edge";
    let jsonl = seed_jsonl(
        session_id,
        "Edge Fork",
        &[
            user_msg("e1", session_id, "one", 1_700_000_201_000),
            assistant_msg("e2", session_id, "two", 1_700_000_202_000),
        ],
    );
    client
        .rpc_expect_ok("sessions.import", json!({ "jsonl": &jsonl }))
        .await;

    // Fork at index 0 -> empty history (new session, no messages).
    let fork0 = client
        .rpc_expect_ok(
            "sessions.fork",
            json!({ "session_id": session_id, "at_index": 0 }),
        )
        .await;
    let fork0_id = fork0["session_id"].as_str().expect("fork0 id").to_string();
    assert_ne!(fork0_id, session_id);
    let h0 = client
        .rpc_expect_ok("chat.history", json!({ "session_id": &fork0_id }))
        .await;
    assert_eq!(h0["messages"].as_array().unwrap().len(), 0);

    // Fork without at_index -> full history copy.
    let full = client
        .rpc_expect_ok("sessions.fork", json!({ "session_id": session_id }))
        .await;
    let full_id = full["session_id"].as_str().expect("full id").to_string();
    assert_ne!(full_id, session_id);
    let hf = client
        .rpc_expect_ok("chat.history", json!({ "session_id": &full_id }))
        .await;
    assert_eq!(hf["messages"].as_array().unwrap().len(), 2);

    // Fork beyond last index -> also full history.
    let beyond = client
        .rpc_expect_ok(
            "sessions.fork",
            json!({ "session_id": session_id, "at_index": 999 }),
        )
        .await;
    let beyond_id = beyond["session_id"]
        .as_str()
        .expect("beyond id")
        .to_string();
    assert_ne!(beyond_id, session_id);
    let hb = client
        .rpc_expect_ok("chat.history", json!({ "session_id": &beyond_id }))
        .await;
    assert_eq!(hb["messages"].as_array().unwrap().len(), 2);

    for id in [&fork0_id, &full_id, &beyond_id, session_id] {
        let del = client
            .rpc_expect_ok("sessions.delete", json!({ "sessionId": id }))
            .await;
        assert_eq!(del["deleted"], true);
    }

    client.close().await;
}

#[tokio::test]
async fn ws_session_export_bounded_and_reimport_equivalence() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let session_id = "sess-bound";
    let jsonl = seed_jsonl(
        session_id,
        "Bounded Export",
        &[
            user_msg("b1", session_id, "alpha", 1_700_000_301_000),
            assistant_msg("b2", session_id, "beta", 1_700_000_302_000),
            user_msg("b3", session_id, "gamma", 1_700_000_303_000),
        ],
    );
    client
        .rpc_expect_ok("sessions.import", json!({ "jsonl": &jsonl }))
        .await;

    let exported = client
        .rpc_expect_ok("sessions.export", json!({ "session_id": session_id }))
        .await;
    let exported_jsonl = exported["jsonl"].as_str().expect("jsonl string");
    let lines: Vec<&str> = exported_jsonl
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), 4);

    // Re-import the exported payload into a fresh daemon; it must apply cleanly.
    let fresh = TestDaemon::start();
    let mut fresh_client = fresh.connect().await;
    let reimp = fresh_client
        .rpc_expect_ok("sessions.import", json!({ "jsonl": exported_jsonl }))
        .await;
    assert_eq!(reimp["status"], "applied");

    let hist = fresh_client
        .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
        .await;
    assert_eq!(hist["messages"].as_array().unwrap().len(), 3);

    let del = fresh_client
        .rpc_expect_ok("sessions.delete", json!({ "sessionId": session_id }))
        .await;
    assert_eq!(del["deleted"], true);

    fresh_client.close().await;
    client.close().await;
}

#[tokio::test]
async fn ws_session_import_then_delete_and_list_reflects_removal() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let session_id = "sess-del-list";
    let jsonl = seed_jsonl(
        session_id,
        "To Be Deleted",
        &[user_msg("d1", session_id, "bye", 1_700_000_401_000)],
    );
    client
        .rpc_expect_ok("sessions.import", json!({ "jsonl": &jsonl }))
        .await;

    let listed = client.rpc_expect_ok("sessions.list", json!({})).await;
    assert!(listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == session_id));

    let del = client
        .rpc_expect_ok("sessions.delete", json!({ "sessionId": session_id }))
        .await;
    assert_eq!(del["deleted"], true);

    let listed_after = client.rpc_expect_ok("sessions.list", json!({})).await;
    assert!(!listed_after["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == session_id));

    client.close().await;
}

#[tokio::test]
async fn ws_session_create_invalid_and_unknown_verbs_rejected() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    // sessions.create with a non-object payload is rejected (all fields are
    // optional with defaults, so `{}` is valid).
    client
        .rpc_expect_err("sessions.create", json!([1, 2, 3]), "rpc_bad_payload")
        .await;

    // sessions.delete with missing session id is rejected as rpc_handler_error
    // (typed boundary DTO failure); non-object payloads give rpc_bad_payload.
    client
        .rpc_expect_err("sessions.delete", json!({}), "rpc_handler_error")
        .await;
    client
        .rpc_expect_err("sessions.delete", json!([1, 2, 3]), "rpc_bad_payload")
        .await;

    // sessions.export for unknown session errors.
    client
        .rpc_expect_err(
            "sessions.export",
            json!({ "session_id": "unknown-session" }),
            "rpc_handler_error",
        )
        .await;

    // sessions.fork for unknown session errors.
    client
        .rpc_expect_err(
            "sessions.fork",
            json!({ "session_id": "unknown-session" }),
            "rpc_handler_error",
        )
        .await;

    client.close().await;
}
