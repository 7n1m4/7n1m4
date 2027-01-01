// SPDX-License-Identifier: MIT
//! Deterministic multi-client WebSocket integration tests against a real
//! in-process `anima-daemon` gateway on `127.0.0.1:0`.
//!
//! Covers:
//! - isolated RPC correlation across concurrent authenticated clients
//! - bad auth token rejection vs valid auth success
//! - event subscription delivery to all subscribed clients
//! - disconnect / reconnect recovery
//! - unauthenticated RPC rejection

mod common;

use std::time::Duration;

use common::{TestDaemon, WsClient, WsFrame};
use serde_json::{json, Value};

/// Send a raw RPC frame with `id`, without waiting for a reply.
async fn send_rpc_id(client: &mut WsClient, action: &str, id: Value) {
    client
        .send_raw(json!({ "type": "rpc", "action": action, "id": id }))
        .await;
}

/// Read frames until an RPC reply frame carrying `expected_id` is found,
/// skipping event/other frames. Panics on timeout or close.
async fn read_rpc_reply_id(client: &mut WsClient, expected_id: &str) -> Value {
    let expected = json!(expected_id);
    loop {
        match client
            .recv_frame(Duration::from_secs(5))
            .await
            .expect("ws frame while reading rpc reply")
        {
            WsFrame::Json(v) => {
                if v.get("type").and_then(Value::as_str) == Some("rpc")
                    && v.get("id") == Some(&expected)
                {
                    return v;
                }
                // skip events and unrelated frames
            }
            WsFrame::Close(code, reason) => {
                panic!("socket closed ({code:?}, {reason:?}) waiting for rpc reply {expected_id}")
            }
        }
    }
}

#[tokio::test]
async fn ws_concurrent_clients_isolated_rpc_correlation() {
    let daemon = TestDaemon::start();
    let mut alice = daemon.connect().await;
    let mut bob = daemon.connect().await;

    // Interleave: both clients send before either reads. Replies are matched
    // by id on each client's own connection; no cross-client contamination.
    send_rpc_id(&mut alice, "runtime.ping", json!("alice-1")).await;
    send_rpc_id(&mut bob, "runtime.ping", json!("bob-1")).await;
    send_rpc_id(&mut alice, "runtime.ping", json!("alice-2")).await;
    send_rpc_id(&mut bob, "runtime.ping", json!("bob-2")).await;

    let a1 = read_rpc_reply_id(&mut alice, "alice-1").await;
    let b1 = read_rpc_reply_id(&mut bob, "bob-1").await;
    let a2 = read_rpc_reply_id(&mut alice, "alice-2").await;
    let b2 = read_rpc_reply_id(&mut bob, "bob-2").await;

    for (label, reply) in [
        ("alice-1", &a1),
        ("bob-1", &b1),
        ("alice-2", &a2),
        ("bob-2", &b2),
    ] {
        assert_eq!(reply["ok"], true, "{label} should succeed");
        assert_eq!(reply["data"]["pong"], true, "{label} pong");
    }
    assert_eq!(a1["id"], "alice-1");
    assert_eq!(b1["id"], "bob-1");
    assert_eq!(a2["id"], "alice-2");
    assert_eq!(b2["id"], "bob-2");

    alice.close().await;
    bob.close().await;
}

#[tokio::test]
async fn ws_bad_auth_rejected_vs_valid_success() {
    let daemon = TestDaemon::start();

    // Bad token -> invalid_token error then close 1008.
    {
        let mut raw = WsClient::connect_raw(&daemon.ws_url()).await;
        raw.send_raw(json!({
            "type": "auth",
            "authToken": "00000000-0000-4000-8000-000000000000"
        }))
        .await;
        match raw
            .recv_frame(Duration::from_secs(5))
            .await
            .expect("error frame")
        {
            WsFrame::Json(v) => {
                assert_eq!(v["type"], "error");
                assert_eq!(v["error"]["code"], "invalid_token");
            }
            other => panic!("expected error json on invalid token, got {other:?}"),
        }
        match raw
            .recv_frame(Duration::from_secs(5))
            .await
            .expect("close frame")
        {
            WsFrame::Close(code, _) => assert_eq!(code, Some(1008)),
            other => panic!("expected close 1008, got {other:?}"),
        }
    }

    // Valid token -> auth ack + runtime.ping succeeds.
    {
        let mut client = daemon.connect().await;
        let reply = client.rpc_expect_ok("runtime.ping", json!({})).await;
        assert_eq!(reply["pong"], true);
        client.close().await;
    }
}

#[tokio::test]
async fn ws_event_subscription_delivery_to_both_clients() {
    let daemon = TestDaemon::start();
    let mut alice = daemon.connect().await;
    let mut bob = daemon.connect().await;

    alice.subscribe(&["settings.changed"]).await;
    bob.subscribe(&["settings.changed"]).await;

    // Alice changes a general setting; both subscribed clients receive it.
    alice
        .rpc_expect_ok(
            "settings.set",
            json!({ "section": "general", "settings": { "language": "de" } }),
        )
        .await;

    let ev_a = alice
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("general"),
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(ev_a["topic"], "settings.changed");

    let ev_b = bob
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("general"),
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(ev_b["topic"], "settings.changed");

    alice.close().await;
    bob.close().await;
}

#[tokio::test]
async fn ws_disconnect_reconnect_recovery() {
    let daemon = TestDaemon::start();

    let mut client = daemon.connect().await;
    assert_eq!(
        client.rpc_expect_ok("runtime.ping", json!({})).await["pong"],
        true
    );
    client.subscribe(&["status.changed"]).await;
    client.close().await;

    // Fresh connection, re-authenticate, RPC still works.
    let mut client2 = daemon.connect().await;
    assert_eq!(
        client2.rpc_expect_ok("runtime.ping", json!({})).await["pong"],
        true
    );
    client2.subscribe(&["status.changed"]).await;
    client2.close().await;
}

#[tokio::test]
async fn ws_unauthenticated_rpc_rejected() {
    let daemon = TestDaemon::start();
    let mut raw = WsClient::connect_raw(&daemon.ws_url()).await;

    raw.send_raw(json!({ "type": "rpc", "action": "runtime.ping", "id": 1 }))
        .await;
    match raw
        .recv_frame(Duration::from_secs(5))
        .await
        .expect("auth_required frame")
    {
        WsFrame::Json(v) => {
            assert_eq!(v["type"], "error");
            assert_eq!(v["error"]["code"], "auth_required");
        }
        other => panic!("expected auth_required json, got {other:?}"),
    }
    match raw
        .recv_frame(Duration::from_secs(5))
        .await
        .expect("close frame")
    {
        WsFrame::Close(code, _) => assert_eq!(code, Some(1008)),
        other => panic!("expected close 1008, got {other:?}"),
    }
}

#[tokio::test]
async fn ws_concurrent_settings_from_both_clients_deliver_events() {
    let daemon = TestDaemon::start();
    let mut alice = daemon.connect().await;
    let mut bob = daemon.connect().await;

    alice.subscribe(&["settings.changed"]).await;
    bob.subscribe(&["settings.changed"]).await;

    // Both connected clients mutate the same section concurrently.
    alice
        .rpc_expect_ok(
            "settings.set",
            json!({ "section": "general", "settings": { "language": "pt" } }),
        )
        .await;
    bob.rpc_expect_ok(
        "settings.set",
        json!({ "section": "general", "settings": { "disableTransitions": true } }),
    )
    .await;

    // Both subscribed clients observe both settings.changed events.
    for _ in 0..2 {
        let _ = alice
            .next_event_matching(
                "settings.changed",
                |ev| ev["data"]["section"].as_str() == Some("general"),
                Duration::from_secs(5),
            )
            .await;
        let _ = bob
            .next_event_matching(
                "settings.changed",
                |ev| ev["data"]["section"].as_str() == Some("general"),
                Duration::from_secs(5),
            )
            .await;
    }

    alice.close().await;
    bob.close().await;
}
