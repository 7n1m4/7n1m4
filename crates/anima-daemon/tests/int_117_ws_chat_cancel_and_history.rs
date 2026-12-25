// SPDX-License-Identifier: MIT
//! Deterministic live-daemon WebSocket integration tests for the chat verb
//! trio: `chat.history`, `chat.cancel`, and session transcript persistence.
//!
//! Every test drives the real compiled `anima-daemon` binary through the
//! shared `TestDaemon` harness (isolated tempdir, private session D-Bus,
//! loopback port) plus a loopback `MockOpenAiServer` that scripts the SSE
//! stream, so all assertions are deterministic: fixed chunk sets, gated
//! continuation, bounded waits, no host state, no internet.

mod common;

use std::time::Duration;

use common::{MockOpenAiServer, TestDaemon};
use serde_json::{json, Value};

/// Point the daemon at the loopback mock as the primary chat provider.
async fn configure_mock_provider(client: &mut common::WsClient, mock: &MockOpenAiServer) {
    client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "openai",
                "definitionId": "openai",
                "kind": "open-ai-compatible",
                "baseUrl": mock.base_url(),
                "apiKey": "sk-int-117-key",
                "model": "mock-gpt-4o",
                "enabled": true,
                "setPrimary": true,
            }),
        )
        .await;
}

/// Collect `token.delta` events for one session until the terminal marker.
/// Returns `(non_final_deltas, terminal_event)`.
async fn drain_turn(client: &mut common::WsClient, session_id: &str) -> (Vec<Value>, Value) {
    let mut partials = Vec::new();
    for _ in 0..64 {
        let ev = client
            .next_event_matching(
                "token.delta",
                |v| v["data"]["session_id"] == *session_id,
                Duration::from_secs(10),
            )
            .await;
        if ev["data"]["final"].as_bool() == Some(true) {
            return (partials, ev);
        }
        partials.push(ev);
    }
    panic!("turn for session {session_id} never emitted a terminal token.delta");
}

/// 1. `chat.history` contract on a fresh session: empty transcript, missing
///    and unknown session ids.
#[tokio::test]
async fn chat_history_empty_session_and_validation_errors() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let created = client
        .rpc_expect_ok("sessions.create", json!({ "title": "Empty history" }))
        .await;
    let session_id = created["sessionId"]
        .as_str()
        .expect("sessionId")
        .to_string();
    assert!(!session_id.is_empty());

    let history = client
        .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
        .await;
    assert_eq!(history["sessionId"], session_id);
    assert_eq!(history["messages"], json!([]));
    assert_eq!(history["truncated"], false);
    assert!(history["cursor"].is_null(), "fresh session must not page");

    // Missing session id is an honest error.
    client
        .rpc_expect_err("chat.history", json!({}), "rpc_handler_error")
        .await;
    client
        .rpc_expect_err(
            "chat.history",
            json!({ "session_id": "" }),
            "rpc_handler_error",
        )
        .await;

    // An unknown session id is not an error: it returns an empty transcript.
    let unknown = client
        .rpc_expect_ok(
            "chat.history",
            json!({ "session_id": "no-such-session-117" }),
        )
        .await;
    assert_eq!(unknown["sessionId"], "no-such-session-117");
    assert_eq!(unknown["messages"], json!([]));
    assert_eq!(unknown["truncated"], false);

    client.close().await;
}

/// 2. A completed streamed turn persists both transcript rows; the terminal
///    `token.delta` marker carries `final: true, reason: "complete"` with
///    sequential zero-based indices.
#[tokio::test]
async fn chat_turn_persists_transcript_and_terminal_delta() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;
    configure_mock_provider(&mut client, &mock).await;
    client.subscribe(&["token.delta"]).await;

    mock.set_chat_chunks(vec![
        "The stars ".to_string(),
        "are bright ".to_string(),
        "tonight.".to_string(),
    ]);

    let ack = client
        .rpc_expect_ok(
            "chat.send",
            json!({ "sessionId": "", "content": "How is the sky?" }),
        )
        .await;
    assert_eq!(ack["accepted"], true);
    let session_id = ack["sessionId"].as_str().expect("sessionId").to_string();
    let message_id = ack["messageId"].as_str().expect("messageId").to_string();
    assert!(!session_id.is_empty());
    assert!(!message_id.is_empty());

    let (partials, terminal) = drain_turn(&mut client, &session_id).await;

    // Streaming deltas: sequential zero-based indices, joined text exact.
    assert_eq!(partials.len(), 3, "expected 3 scripted chunks");
    let mut streamed = String::new();
    for (expected_index, ev) in partials.iter().enumerate() {
        assert_eq!(ev["data"]["message_id"], message_id);
        assert_eq!(ev["data"]["index"], expected_index as u64);
        assert_eq!(ev["data"]["final"], false);
        streamed.push_str(ev["data"]["delta"].as_str().expect("delta string"));
    }
    assert_eq!(streamed, "The stars are bright tonight.");

    // Terminal marker: complete, empty delta, index past the last partial.
    assert_eq!(terminal["data"]["final"], true);
    assert_eq!(terminal["data"]["reason"], "complete");
    assert_eq!(terminal["data"]["delta"], "");
    assert_eq!(terminal["data"]["index"], 3);

    // Transcript persistence: exactly the user turn + the assistant reply.
    let history = client
        .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
        .await;
    let messages = history["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 2, "history: {history}");
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "How is the sky?");
    assert_eq!(messages[0]["sessionId"], session_id);
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["id"], message_id);
    assert_eq!(messages[1]["content"], "The stars are bright tonight.");
    assert_eq!(messages[1]["sessionId"], session_id);
    assert_eq!(
        messages[1]["metadata"]["finishReason"], "stop",
        "assistant row must carry the stream finish reason"
    );
    assert!(messages[0]["createdAt"].as_i64().unwrap_or(0) > 0);
    assert!(messages[1]["createdAt"].as_i64().unwrap_or(0) > 0);
    assert_eq!(history["truncated"], false);
    assert!(
        history["cursor"].is_object(),
        "history must page from rowId"
    );

    client.close().await;
}

/// 3. Mid-stream `chat.cancel`: one session-level terminal marker, the
///    exact visible assistant prefix sealed as cancelled, user turn intact.
#[tokio::test]
async fn chat_cancel_mid_stream_stops_stream_and_persistence() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;
    configure_mock_provider(&mut client, &mock).await;
    client.subscribe(&["token.delta"]).await;

    mock.set_chat_chunks(vec!["chunk-0 ".into(), "must not arrive".into()]);
    let resume = mock.pause_after_first_chat_chunk();

    let ack = client
        .rpc_expect_ok(
            "chat.send",
            json!({ "sessionId": "", "content": "Count slowly please." }),
        )
        .await;
    let session_id = ack["sessionId"].as_str().expect("sessionId").to_string();

    let message_id = ack["messageId"].as_str().expect("messageId");
    assert!(!message_id.is_empty());
    // Wait for the first partial so the generation is actively streaming.
    let first_chunk = client
        .next_event_matching(
            "token.delta",
            |v| {
                v["data"]["session_id"] == session_id && v["data"]["final"].as_bool() == Some(false)
            },
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(first_chunk["data"]["index"], 0);
    assert_eq!(first_chunk["data"]["message_id"], message_id);
    assert_eq!(first_chunk["data"]["delta"], "chunk-0 ");

    let cancel_reply = client
        .rpc_expect_ok("chat.cancel", json!({ "sessionId": session_id }))
        .await;
    assert_eq!(cancel_reply["cancelled"], true);

    // The handler publishes exactly one session-level terminal marker:
    // `final: true, reason: "cancelled"` with an empty message id.
    let cancelled = client
        .next_event_matching(
            "token.delta",
            |v| v["data"]["session_id"] == session_id && v["data"]["final"].as_bool() == Some(true),
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(cancelled["data"]["reason"], "cancelled");
    assert_eq!(cancelled["data"]["message_id"], "");
    assert_eq!(cancelled["data"]["delta"], "");

    // The gateway announces Stop before core seals the prefix. Keep the
    // provider stalled until the acknowledged answer is durable, not merely
    // until the socket reports a session-level cancellation.
    let history =
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let history = client
                    .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
                    .await;
                if history["messages"].as_array().unwrap().iter().any(|row| {
                    row["id"] == message_id && row["metadata"]["turnOutcome"] == "cancelled"
                }) {
                    break history;
                }
            }
        })
        .await
        .expect("cancelled answer must be sealed while the provider is stalled");
    resume.send(()).expect("release the stalled provider");
    let messages = history["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 2, "cancelled turn: {history}");
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "Count slowly please.");
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(messages[1]["id"], message_id);
    assert_eq!(messages[1]["content"], "chunk-0 ");
    assert_eq!(messages[1]["metadata"]["turnOutcome"], "cancelled");

    // Read through a subsequent independent terminal on the same subscription.
    // Events for the cancelled session stay buffered while we await this one.
    mock.set_chat_chunks(vec!["next reply".into()]);
    let next = client
        .rpc_expect_ok("chat.send", json!({ "sessionId": "", "content": "Next?" }))
        .await;
    let next_session = next["sessionId"].as_str().expect("next sessionId");
    assert_ne!(next_session, session_id);
    let (_, terminal) = drain_turn(&mut client, next_session).await;
    assert_eq!(terminal["data"]["reason"], "complete");
    assert_eq!(terminal["data"]["message_id"], next["messageId"]);
    for event in client.drain_buffered_events() {
        assert!(
            event["topic"] != "token.delta" || event["data"]["session_id"] != session_id,
            "unexpected token or second terminal after cancellation: {event}"
        );
    }

    client.close().await;
}

/// 4. Cancelling an idle session and an unknown session returns
///    `cancelled: false` with no side effects.
#[tokio::test]
async fn chat_cancel_idle_and_unknown_sessions_are_honest() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let idle_cancel = client
        .rpc_expect_ok(
            "chat.cancel",
            json!({ "sessionId": "no-such-active-session" }),
        )
        .await;
    assert_eq!(idle_cancel["cancelled"], false);

    // A created-but-idle session has no registered generation either.
    let created = client
        .rpc_expect_ok("sessions.create", json!({ "title": "Idle cancel" }))
        .await;
    let idle_cancel = client
        .rpc_expect_ok("chat.cancel", json!({ "sessionId": created["sessionId"] }))
        .await;
    assert_eq!(idle_cancel["cancelled"], false);

    // A malformed cancel payload is a typed decode error, never a silent
    // empty cancel.
    client
        .rpc_expect_err(
            "chat.cancel",
            json!({ "sessionId": 42 }),
            "rpc_handler_error",
        )
        .await;

    client.close().await;
}

/// 5. `chat.history` keyset paging: the newest `limit` rows come back with a
///    composite cursor, and paging with that cursor returns the older rows
///    exactly once, in oldest-first order.
#[tokio::test]
async fn chat_history_pages_backwards_with_composite_cursor() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;
    configure_mock_provider(&mut client, &mock).await;
    client.subscribe(&["token.delta"]).await;

    // Three scripted turns in one session give six rows with distinct
    // timestamps.
    let mut session_id = String::new();
    let mut turn = 0;
    for reply in [
        "First answer text.",
        "Second answer text.",
        "Third answer text.",
    ] {
        turn += 1;
        mock.set_chat_chunks(vec![reply.to_string()]);
        let ack = client
            .rpc_expect_ok(
                "chat.send",
                json!({ "sessionId": session_id, "content": format!("question-{turn}") }),
            )
            .await;
        if session_id.is_empty() {
            session_id = ack["sessionId"].as_str().expect("sessionId").to_string();
        } else {
            assert_eq!(ack["sessionId"], session_id, "turn must reuse the session");
        }
        let (_partials, terminal) = drain_turn(&mut client, &session_id).await;
        assert_eq!(terminal["data"]["reason"], "complete");
    }
    assert!(!session_id.is_empty());

    // Full history: 6 rows, oldest first.
    let full = client
        .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
        .await;
    let full_msgs = full["messages"].as_array().expect("messages array");
    assert_eq!(full_msgs.len(), 6, "full history: {full}");
    assert_eq!(full["truncated"], false);
    for window in full_msgs.windows(2) {
        assert!(
            window[0]["createdAt"].as_i64().unwrap() <= window[1]["createdAt"].as_i64().unwrap(),
            "history must be oldest-first: {full}"
        );
    }

    // Page 1: newest 4 rows + composite cursor; page 2: the older 2 rows.
    let page1 = client
        .rpc_expect_ok(
            "chat.history",
            json!({ "session_id": session_id, "limit": 4 }),
        )
        .await;
    let page1_msgs = page1["messages"].as_array().expect("page1 messages");
    assert_eq!(page1_msgs.len(), 4, "page1: {page1}");
    assert_eq!(page1["truncated"], true);
    assert_eq!(page1_msgs[0]["content"], full_msgs[2]["content"]);
    assert_eq!(page1_msgs[3]["content"], full_msgs[5]["content"]);
    let cursor = page1["cursor"].clone();
    assert!(cursor.is_object(), "cursor must be a composite object");
    assert!(cursor["createdAt"].is_i64());
    assert!(cursor["rowId"].is_i64());

    let page2 = client
        .rpc_expect_ok(
            "chat.history",
            json!({ "session_id": session_id, "limit": 4, "cursor": cursor }),
        )
        .await;
    let page2_msgs = page2["messages"].as_array().expect("page2 messages");
    assert_eq!(page2_msgs.len(), 2, "page2: {page2}");
    assert_eq!(page2["truncated"], false);
    assert_eq!(page2_msgs[0]["content"], full_msgs[0]["content"]);
    assert_eq!(page2_msgs[1]["content"], full_msgs[1]["content"]);
    // The pages must not overlap: every row of page 2 is strictly older.
    assert!(
        page2_msgs[1]["createdAt"].as_i64().unwrap() < page1_msgs[0]["createdAt"].as_i64().unwrap()
    );

    client.close().await;
}

/// 6. A turn with no provider configured persists the user turn and ends the
///    stream honestly with a terminal `reason: "error"` marker.
#[tokio::test]
async fn chat_send_without_provider_persists_user_turn_and_errors() {
    let daemon = TestDaemon::start();
    // No MockOpenAiServer: the daemon has zero saved provider rows.
    let mut client = daemon.connect().await;
    client.subscribe(&["token.delta"]).await;

    let ack = client
        .rpc_expect_ok(
            "chat.send",
            json!({ "sessionId": "", "content": "Anyone there?" }),
        )
        .await;
    assert_eq!(ack["accepted"], true);
    let session_id = ack["sessionId"].as_str().expect("sessionId").to_string();
    let message_id = ack["messageId"].as_str().expect("messageId").to_string();

    let terminal = client
        .next_event_matching(
            "token.delta",
            |v| v["data"]["session_id"] == session_id && v["data"]["final"].as_bool() == Some(true),
            Duration::from_secs(10),
        )
        .await;
    assert_eq!(terminal["data"]["reason"], "error");
    assert_eq!(terminal["data"]["message_id"], message_id);
    assert_eq!(terminal["data"]["delta"], "");

    // The user turn still persisted; no assistant row exists.
    let history = client
        .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
        .await;
    let messages = history["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 1, "no-provider turn: {history}");
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "Anyone there?");

    client.close().await;
}

/// 7. Fail-closed and trust-gate behavior for the mutating chat verbs:
///    daemon-owned prompt keys are rejected, and with `allowActions: false`
///    the gated verbs return `rpc_actions_disabled` while read-only
///    `chat.history` keeps working.
#[tokio::test]
async fn chat_send_rejects_owned_keys_and_cancel_respects_actions_gate() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;
    configure_mock_provider(&mut client, &mock).await;
    mock.set_chat_chunks(vec!["Only reply.".to_string()]);

    // Daemon-owned prompt keys fail closed before any provider call.
    client
        .rpc_expect_err(
            "chat.send",
            json!({ "sessionId": "", "content": "hi", "system": "override" }),
            "rpc_handler_error",
        )
        .await;
    client
        .rpc_expect_err(
            "chat.send",
            json!({ "sessionId": "", "content": "hi", "a2ui": true }),
            "rpc_handler_error",
        )
        .await;

    // Empty content is rejected too.
    client
        .rpc_expect_err(
            "chat.send",
            json!({ "sessionId": "", "content": "   " }),
            "rpc_handler_error",
        )
        .await;

    // Create the gate-check session while the gate is still open:
    // `sessions.create` is a gated (mutating) verb.
    let created = client
        .rpc_expect_ok("sessions.create", json!({ "title": "Gate check" }))
        .await;
    let session_id = created["sessionId"]
        .as_str()
        .expect("sessionId")
        .to_string();

    // Flip the actions gate live: gated chat verbs answer with the typed
    // actions-disabled code; the ungated read-only verb keeps working.
    daemon.set_allow_actions(false);
    client
        .rpc_expect_err(
            "chat.send",
            json!({ "sessionId": "", "content": "hi" }),
            "rpc_actions_disabled",
        )
        .await;
    client
        .rpc_expect_err(
            "chat.cancel",
            json!({ "sessionId": "any-session" }),
            "rpc_actions_disabled",
        )
        .await;

    client
        .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
        .await;

    // Restore the gate and prove the cancelled-turn flow still works after
    // the gate round trip (cancel an idle session, honest false).
    daemon.set_allow_actions(true);
    let idle_cancel = client
        .rpc_expect_ok("chat.cancel", json!({ "sessionId": session_id }))
        .await;
    assert_eq!(idle_cancel["cancelled"], false);

    client.close().await;
}
