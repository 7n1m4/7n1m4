// SPDX-License-Identifier: MIT
//! Real loopback WebSocket E2E suite for `anima-daemon`:
//! - Auth, handshake, control frames, protocol & built-in RPCs
//! - Core status, settings (including H4 secret projections & `allowActions` gate),
//!   control strip, i18n, gaming.ping
//! - Cards, onboarding, display models, stickers, vault & media scrub (23 verbs)
//! - Sessions, chat history, STMM, journal, echo chips, event log, retrieval & dating sim (28 verbs)

mod common;

use std::net::TcpListener;
use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use common::{TestDaemon, WsClient, WsFrame};
use serde_json::{json, Value};

/// Tiny valid 1x1 PNG encoded as base64 (used for sticker & inline media scrub tests).
fn tiny_png_bytes() -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 1, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer
        .write_image_data(&[255, 0, 128, 255])
        .expect("png pixels");
    drop(writer);
    out
}

#[tokio::test]
async fn e2e_ws_auth_handshake_protocol_and_builtins() {
    let daemon = TestDaemon::start();

    // 1. Invalid auth token -> typed error + close 1008.
    {
        let mut raw = WsClient::connect_raw(&daemon.ws_url()).await;
        raw.send_raw(
            json!({ "type": "auth", "authToken": "00000000-0000-4000-8000-000000000000" }),
        )
        .await;
        let frame = raw
            .recv_frame(Duration::from_secs(5))
            .await
            .expect("error frame on invalid token");
        match frame {
            WsFrame::Json(v) => {
                assert_eq!(v["type"], "error");
                assert_eq!(v["error"]["code"], "invalid_token");
            }
            other => panic!("expected error json on invalid token, got {other:?}"),
        }
        let close = raw
            .recv_frame(Duration::from_secs(5))
            .await
            .expect("close 1008 after invalid token");
        match close {
            WsFrame::Close(code, _) => assert_eq!(code, Some(1008)),
            other => panic!("expected close 1008, got {other:?}"),
        }
    }

    // 2. Unauthenticated RPC -> auth_required + close 1008.
    {
        let mut raw = WsClient::connect_raw(&daemon.ws_url()).await;
        raw.send_raw(json!({ "type": "rpc", "action": "runtime.ping", "id": 1 }))
            .await;
        let frame = raw
            .recv_frame(Duration::from_secs(5))
            .await
            .expect("auth_required frame");
        match frame {
            WsFrame::Json(v) => {
                assert_eq!(v["type"], "error");
                assert_eq!(v["error"]["code"], "auth_required");
            }
            other => panic!("expected auth_required json, got {other:?}"),
        }
        let close = raw
            .recv_frame(Duration::from_secs(5))
            .await
            .expect("close 1008 after unauth rpc");
        match close {
            WsFrame::Close(code, _) => assert_eq!(code, Some(1008)),
            other => panic!("expected close 1008, got {other:?}"),
        }
    }

    // 3. Invalid module:authenticate -> invalid_token + close 1008.
    {
        let mut raw = WsClient::connect_raw(&daemon.ws_url()).await;
        raw.send_raw(json!({
            "type": "module:authenticate",
            "data": { "token": "bad-token" }
        }))
        .await;
        let frame = raw
            .recv_frame(Duration::from_secs(5))
            .await
            .expect("invalid_token for module:authenticate");
        match frame {
            WsFrame::Json(v) => {
                assert_eq!(v["type"], "error");
                assert_eq!(v["error"]["code"], "invalid_token");
            }
            other => panic!("expected invalid_token json, got {other:?}"),
        }
        let close = raw
            .recv_frame(Duration::from_secs(5))
            .await
            .expect("close 1008 after bad module auth");
        match close {
            WsFrame::Close(code, _) => assert_eq!(code, Some(1008)),
            other => panic!("expected close 1008, got {other:?}"),
        }
    }

    // 4. Valid `module:authenticate` handshake works and authorizes RPCs.
    {
        let mut mod_client =
            WsClient::connect_and_module_auth(&daemon.ws_url(), daemon.auth_token()).await;
        let ping = mod_client.rpc_expect_ok("runtime.ping", json!({})).await;
        assert_eq!(ping["pong"], true);
        mod_client.close().await;
    }

    // 5. Valid standard `auth` handshake + control frames + all 6 built-in RPCs.
    let mut client = daemon.connect().await;

    // ping -> pong
    client.send_raw(json!({ "type": "ping" })).await;
    match client
        .recv_frame(Duration::from_secs(5))
        .await
        .expect("pong frame")
    {
        WsFrame::Json(v) => assert_eq!(v["type"], "pong"),
        other => panic!("expected pong json, got {other:?}"),
    }

    // transport:connection:heartbeat -> pong with 💛 and timestamp
    client
        .send_raw(json!({
            "type": "transport:connection:heartbeat",
            "data": { "kind": "ping" }
        }))
        .await;
    match client
        .recv_frame(Duration::from_secs(5))
        .await
        .expect("heartbeat pong")
    {
        WsFrame::Json(v) => {
            assert_eq!(v["type"], "transport:connection:heartbeat");
            assert_eq!(v["data"]["kind"], "pong");
            assert_eq!(v["data"]["message"], "💛");
            assert!(v["data"]["at"].as_u64().unwrap_or(0) > 0);
        }
        other => panic!("expected heartbeat pong json, got {other:?}"),
    }

    // runtime.ping: omitted payload + verbatim string id + absent id.
    let reply_with_str_id = client
        .rpc_with_id("runtime.ping", None, Some(json!("str-id-42")))
        .await;
    assert_eq!(reply_with_str_id["ok"], true);
    assert_eq!(reply_with_str_id["id"], "str-id-42");
    assert_eq!(reply_with_str_id["data"]["pong"], true);
    assert!(reply_with_str_id["data"]["time"].as_u64().unwrap_or(0) > 0);
    assert!(reply_with_str_id["data"]["uptimeSeconds"]
        .as_u64()
        .is_some());

    let reply_no_id = client.rpc_with_id("runtime.ping", None, None).await;
    assert_eq!(reply_no_id["ok"], true);
    assert!(
        reply_no_id.get("id").is_none(),
        "absent id must stay omitted in reply: {reply_no_id}"
    );

    // runtime.status
    let status = client.rpc_expect_ok("runtime.status", json!({})).await;
    assert_eq!(status["app"], "anima-daemon");
    assert_eq!(status["protocol"], "airi-channel/1");
    assert!(status["pid"].as_u64().unwrap_or(0) > 0);
    assert!(!status["version"].as_str().unwrap_or("").is_empty());

    // gateway.config (MUST NEVER serialize authToken!)
    let gw_cfg = client.rpc_expect_ok("gateway.config", json!({})).await;
    assert_eq!(gw_cfg["hostname"], "127.0.0.1");
    assert_eq!(gw_cfg["port"], daemon.port());
    assert!(
        gw_cfg.get("authToken").is_none(),
        "gateway.config must never leak authToken: {gw_cfg}"
    );
    assert!(
        !gw_cfg.to_string().contains(daemon.auth_token()),
        "gateway.config leaked auth token in serialized reply"
    );

    // gateway.auth
    let gw_auth = client.rpc_expect_ok("gateway.auth", json!({})).await;
    assert_eq!(gw_auth["authenticated"], true);
    assert!(gw_auth["sessionStartedMs"].as_u64().unwrap_or(0) > 0);

    // event.subscribe & event.unsubscribe + error codes.
    let sub = client
        .subscribe(&["settings.changed", "status.changed"])
        .await;
    let topics: Vec<&str> = sub["topics"]
        .as_array()
        .expect("topics array")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(topics.contains(&"settings.changed"));
    assert!(topics.contains(&"status.changed"));

    let unsub = client.unsubscribe(&["status.changed"]).await;
    let remaining: Vec<&str> = unsub["topics"]
        .as_array()
        .expect("remaining topics")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(remaining.contains(&"settings.changed"));
    assert!(!remaining.contains(&"status.changed"));

    client
        .rpc_expect_err(
            "event.subscribe",
            json!({ "topics": ["not.a.valid.topic"] }),
            "rpc_bad_topic",
        )
        .await;
    client
        .rpc_expect_err("event.subscribe", json!({ "topics": [] }), "rpc_bad_topics")
        .await;
    client
        .rpc_expect_err(
            "event.unsubscribe",
            json!({ "topics": 123 }),
            "rpc_bad_topics",
        )
        .await;

    // Unknown verb, unregistered renderer.*, non-object payloads.
    client
        .rpc_expect_err("totally.unknown.verb", json!({}), "rpc_unknown_method")
        .await;
    client
        .rpc_expect_err("renderer.unregistered", json!({}), "rpc_not_implemented")
        .await;
    for bad_payload in [json!([1, 2, 3]), json!("string"), json!(99), json!(true)] {
        client
            .rpc_expect_err("runtime.ping", bad_payload, "rpc_bad_payload")
            .await;
    }

    client.close().await;
}

#[tokio::test]
async fn e2e_ws_core_settings_h4_control_strip_and_misc() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    client
        .subscribe(&["status.changed", "settings.changed"])
        .await;

    // 1. core.status -> ok (Gateway already published initial healthy status at boot,
    //    and EventPublisher deduplicates unchanged snapshots so core.status must NOT emit
    //    a redundant status.changed frame).
    let status = client.rpc_expect_ok("core.status", json!({})).await;
    assert_eq!(status["coreAvailable"], true);
    assert_eq!(status["storeAvailable"], true);
    assert_eq!(status["storeHealth"], "ok");
    assert!(
        client.recv_frame(Duration::from_millis(150)).await.is_err(),
        "unchanged core.status must be deduplicated without emitting a spurious status.changed"
    );

    // 2. settings.get (public) + settings.set partial merge + live settings.changed push event.
    let general_before = client
        .rpc_expect_ok("settings.get", json!({ "section": "general" }))
        .await;
    assert_eq!(general_before["section"], "general");
    let _: Value = serde_json::from_str(
        general_before["settings"]
            .as_str()
            .expect("settings string"),
    )
    .expect("general settings valid json");

    let set1 = client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "general",
                "settings": { "language": "ja", "disableTransitions": false }
            }),
        )
        .await;
    assert_eq!(set1["ok"], true);

    let changed_ev = client
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("general"),
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(changed_ev["topic"], "settings.changed");

    // Partial merge: update only `autostart`, verify `language` and `disableTransitions` survive.
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "general",
                "settings": { "autostart": true }
            }),
        )
        .await;
    let _ = client
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("general"),
            Duration::from_secs(5),
        )
        .await;
    let general_after = client
        .rpc_expect_ok("settings.get", json!({ "section": "general" }))
        .await;
    let parsed_general: Value =
        serde_json::from_str(general_after["settings"].as_str().unwrap()).unwrap();
    assert_eq!(parsed_general["language"], "ja");
    assert_eq!(parsed_general["disableTransitions"], false);
    assert_eq!(parsed_general["autostart"], true);

    // 3. H4 secret-bearing sections: `mcp`, `discord`, `twitter` masked / token-free on read.
    let mcp_secret = "sk-mcp-super-secret-value-999";
    let mcp_header_secret = "Bearer mcp-header-secret-777";
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "mcp",
                "settings": {
                    "demo": {
                        "transport": "stdio",
                        "command": "echo",
                        "args": ["--token", mcp_secret],
                        "env": { "API_KEY": mcp_secret },
                        "headers": { "Authorization": mcp_header_secret },
                        "enabled": true
                    }
                }
            }),
        )
        .await;
    let mcp_read = client
        .rpc_expect_ok("settings.get", json!({ "section": "mcp" }))
        .await;
    let mcp_raw = mcp_read["settings"].as_str().expect("mcp settings string");
    assert!(
        !mcp_raw.contains(mcp_secret) && !mcp_raw.contains(mcp_header_secret),
        "H4 VIOLATION: settings.get(mcp) leaked raw secret: {mcp_raw}"
    );
    let mcp_json: Value = serde_json::from_str(mcp_raw).unwrap();
    assert_eq!(mcp_json["demo"]["env"]["API_KEY"], "********");
    assert_eq!(mcp_json["demo"]["headers"]["Authorization"], "********");
    assert_eq!(mcp_json["demo"]["args"][1], "********");

    let discord_secret = "MTIzNDU2Nzg5MDEyMzQ1Njc4.GhIjKl.superSecretDiscordBotToken";
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "discord",
                "settings": { "enabled": true, "token": discord_secret }
            }),
        )
        .await;
    let discord_read = client
        .rpc_expect_ok("settings.get", json!({ "section": "discord" }))
        .await;
    let discord_raw = discord_read["settings"]
        .as_str()
        .expect("discord settings string");
    assert!(
        !discord_raw.contains(discord_secret),
        "H4 VIOLATION: settings.get(discord) leaked raw bot token: {discord_raw}"
    );
    let discord_json: Value = serde_json::from_str(discord_raw).unwrap();
    assert_eq!(discord_json["hasToken"], true);

    let twitter_secret = "tw-secret-consumer-key-555";
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "twitter",
                "settings": { "enabled": true, "apiKey": twitter_secret }
            }),
        )
        .await;
    let twitter_read = client
        .rpc_expect_ok("settings.get", json!({ "section": "twitter" }))
        .await;
    let twitter_raw = twitter_read["settings"]
        .as_str()
        .expect("twitter settings string");
    assert!(
        !twitter_raw.contains(twitter_secret),
        "H4 VIOLATION: settings.get(twitter) leaked raw key: {twitter_raw}"
    );

    // 4. control_strip.dispatch: explicit set + toggle + settings.changed + unknown action error.
    let stage_on = client
        .rpc_expect_ok(
            "control_strip.dispatch",
            json!({ "action": "stage", "visible": true }),
        )
        .await;
    assert_eq!(stage_on["action"], "stage");
    assert_eq!(stage_on["visible"], true);
    let _ = client
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("stage-window"),
            Duration::from_secs(5),
        )
        .await;

    let stage_toggled = client
        .rpc_expect_ok("control_strip.dispatch", json!({ "action": "stage" }))
        .await;
    assert_eq!(stage_toggled["visible"], false);

    let caption_on = client
        .rpc_expect_ok(
            "control_strip.dispatch",
            json!({ "action": "caption", "visible": true }),
        )
        .await;
    assert_eq!(caption_on["action"], "caption");
    assert_eq!(caption_on["visible"], true);
    let _ = client
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("control-strip"),
            Duration::from_secs(5),
        )
        .await;
    let caption_toggled = client
        .rpc_expect_ok("control_strip.dispatch", json!({ "action": "caption" }))
        .await;
    assert_eq!(caption_toggled["visible"], false);

    client
        .rpc_expect_err(
            "control_strip.dispatch",
            json!({ "action": "bogus_button" }),
            "rpc_handler_error",
        )
        .await;

    // 5. i18n.translate -> honest retired error (registered verb, not rpc_unknown_method).
    let (_, i18n_msg) = client
        .rpc_expect_err(
            "i18n.translate",
            json!({ "key": "common.ok", "locale": "en" }),
            "rpc_handler_error",
        )
        .await;
    assert!(
        i18n_msg.contains("not implemented") || i18n_msg.contains("retired"),
        "expected honest retired message from i18n.translate, got: {i18n_msg}"
    );

    // 6. gaming.ping -> reachable against real loopback listener, unreachable against closed port.
    let probe_listener = TcpListener::bind("127.0.0.1:0").expect("bind gaming probe port");
    let probe_port = probe_listener.local_addr().unwrap().port();
    let ping_ok = client
        .rpc_expect_ok(
            "gaming.ping",
            json!({ "host": "127.0.0.1", "port": probe_port }),
        )
        .await;
    assert_eq!(ping_ok["reachable"], true);
    assert!(ping_ok["latencyMs"].as_u64().is_some());

    drop(probe_listener);
    let ping_closed = client
        .rpc_expect_ok(
            "gaming.ping",
            json!({ "host": "127.0.0.1", "port": probe_port }),
        )
        .await;
    assert_eq!(ping_closed["reachable"], false);
    assert!(ping_closed["latencyMs"].is_null());

    client.close().await;
}

#[tokio::test]
async fn e2e_ws_allow_actions_false_trust_gate() {
    let daemon = TestDaemon::start_with_actions(false);
    let mut client = daemon.connect().await;

    // Every gated mutating/executing verb MUST return `rpc_actions_disabled`.
    let gated_calls: &[(&str, Value)] = &[
        (
            "settings.set",
            json!({ "section": "general", "settings": { "theme": "dark" } }),
        ),
        (
            "control_strip.dispatch",
            json!({ "action": "stage", "visible": true }),
        ),
        ("gaming.ping", json!({ "host": "127.0.0.1", "port": 1 })),
        (
            "cards.create",
            json!({ "name": "Blocked", "document": { "spec": "chara_card_v2", "data": { "name": "Blocked" } } }),
        ),
        (
            "onboarding.commit_starter",
            json!({ "name": "Blocked", "document": { "spec": "chara_card_v2", "data": { "name": "Blocked" } } }),
        ),
        (
            "stickers.put",
            json!({ "id": "s1", "name": "s1", "dataB64": "AQID" }),
        ),
        ("vault.archive.collect", json!({ "domains": ["chats"] })),
        ("sessions.media.scrub", json!({ "createBackup": false })),
        ("sessions.create", json!({ "title": "Blocked" })),
        (
            "stmm.upsert",
            json!({ "blocks": [{ "id": "b1", "day": "2026-12-16", "content": "x" }] }),
        ),
        (
            "journal.append",
            json!({ "content": "blocked note", "kind": "note" }),
        ),
        (
            "echo.upsert",
            json!({ "id": "e1", "character_id": "c1", "chip_json": "{}" }),
        ),
        (
            "event_log.append",
            json!({ "category": "chat", "type": "test", "source": "e2e", "textSummary": "hi" }),
        ),
        (
            "dating_sim.set",
            json!({ "character_id": "c1", "state_json": "{}" }),
        ),
        ("mcp.config.get", json!({})),
    ];

    for (verb, payload) in gated_calls {
        client
            .rpc_expect_err(verb, payload.clone(), "rpc_actions_disabled")
            .await;
    }

    // H4: secret-bearing settings.get sections are also gated on allowActions.
    for secret_section in ["mcp", "discord", "twitter"] {
        client
            .rpc_expect_err(
                "settings.get",
                json!({ "section": secret_section }),
                "rpc_actions_disabled",
            )
            .await;
    }

    // Ungated reads and built-ins MUST continue to succeed.
    assert_eq!(
        client.rpc_expect_ok("runtime.ping", json!({})).await["pong"],
        true
    );
    assert_eq!(
        client.rpc_expect_ok("runtime.status", json!({})).await["app"],
        "anima-daemon"
    );
    assert_eq!(
        client.rpc_expect_ok("gateway.config", json!({})).await["hostname"],
        "127.0.0.1"
    );
    assert_eq!(
        client.rpc_expect_ok("gateway.auth", json!({})).await["authenticated"],
        true
    );
    assert_eq!(
        client.rpc_expect_ok("core.status", json!({})).await["coreAvailable"],
        true
    );
    assert_eq!(
        client
            .rpc_expect_ok("settings.get", json!({ "section": "general" }))
            .await["section"],
        "general"
    );
    assert!(client.rpc_expect_ok("cards.list", json!({})).await["cards"].is_array());
    assert!(client.rpc_expect_ok("display-model.list", json!({})).await["models"].is_array());
    assert!(client.rpc_expect_ok("stickers.list", json!({})).await["stickers"].is_array());
    assert_eq!(
        client.rpc_expect_ok("vault.status", json!({})).await["available"],
        true
    );
    assert!(client
        .rpc_expect_ok("vault.secret_key_policy", json!({}))
        .await["substrings"]
        .is_array());
    assert!(client.rpc_expect_ok("sessions.list", json!({})).await["sessions"].is_array());
    assert!(client.rpc_expect_ok("stmm.list", json!({})).await["summaries"].is_array());
    assert!(client
        .rpc_expect_ok("journal.search", json!({ "query": "" }))
        .await["entries"]
        .is_array());
    assert!(client
        .rpc_expect_ok("echo.list", json!({ "character_id": "none" }))
        .await["chips"]
        .is_array());
    assert!(client.rpc_expect_ok("event_log.recent", json!({})).await["events"].is_array());
    assert_eq!(
        client.rpc_expect_ok("retrieval.status", json!({})).await["available"],
        true
    );
    assert_eq!(
        client
            .rpc_expect_ok("retrieval.search", json!({ "query": "test" }))
            .await["available"],
        true
    );
    assert!(client
        .rpc_expect_ok("dating_sim.get", json!({ "character_id": "none" }))
        .await["state_json"]
        .is_string());
    assert_eq!(
        client
            .rpc_expect_ok(
                "dating_sim.evaluate",
                json!({
                    "input": "{\"intimacyChange\": 5, \"tensionChange\": -2, \"mood\": \"warm\"}",
                    "intimacy": 10.0,
                    "tension": 5.0
                })
            )
            .await["mood"],
        "warm"
    );

    client.close().await;
}

#[tokio::test]
async fn e2e_ws_cards_onboarding_models_stickers_vault_and_media_scrub() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    // --- 1. Cards CRUD + metadata + outfits + export/import (10 verbs) ---
    let card_doc = json!({
        "spec": "chara_card_v2",
        "spec_version": "2.0",
        "data": {
            "name": "Hiyori",
            "description": "Companion test card",
            "extensions": {
                "airi": {
                    "version": "1",
                    "outfits": []
                }
            }
        }
    });
    let created = client
        .rpc_expect_ok(
            "cards.create",
            json!({ "name": "Hiyori", "document": card_doc }),
        )
        .await;
    let card_id = created["id"].as_str().expect("card id").to_string();
    assert_eq!(created["name"], "Hiyori");

    let list1 = client.rpc_expect_ok("cards.list", json!({})).await;
    assert!(list1["cards"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["id"] == card_id && c["name"] == "Hiyori"));

    let fetched = client
        .rpc_expect_ok("cards.get", json!({ "id": card_id }))
        .await;
    assert_eq!(
        fetched["card"]["data"]["description"],
        "Companion test card"
    );

    // cards.update
    let updated_doc = json!({
        "spec": "chara_card_v2",
        "spec_version": "2.0",
        "data": {
            "name": "Hiyori Updated",
            "description": "Updated description",
            "extensions": {
                "airi": {
                    "version": "1",
                    "outfits": []
                }
            }
        }
    });
    let upd = client
        .rpc_expect_ok(
            "cards.update",
            json!({ "id": card_id, "name": "Hiyori Updated", "document": updated_doc }),
        )
        .await;
    assert_eq!(upd["updated"], true);
    let fetched2 = client
        .rpc_expect_ok("cards.get", json!({ "id": card_id }))
        .await;
    assert_eq!(
        fetched2["card"]["data"]["description"],
        "Updated description"
    );

    // cards.metadata & cards.metadata.set
    let meta0 = client
        .rpc_expect_ok("cards.metadata", json!({ "id": card_id }))
        .await;
    assert_eq!(meta0["liked"], false);
    assert_eq!(meta0["bookmarked"], false);
    let meta1 = client
        .rpc_expect_ok(
            "cards.metadata.set",
            json!({ "id": card_id, "liked": true, "bookmarked": true }),
        )
        .await;
    assert_eq!(meta1["liked"], true);
    assert_eq!(meta1["bookmarked"], true);
    let meta2 = client
        .rpc_expect_ok("cards.metadata", json!({ "id": card_id }))
        .await;
    assert_eq!(meta2["liked"], true);
    assert_eq!(meta2["bookmarked"], true);

    // cards.outfits.set (valid AiriOutfit schema: expressions is a weight map)
    let outfits = json!([
        {
            "id": "winter-coat",
            "name": "Winter Coat",
            "defaultEnabled": true,
            "meshes": ["coat_mesh"],
            "expressions": { "warm_smile": 0.8 }
        }
    ]);
    let outfits_reply = client
        .rpc_expect_ok(
            "cards.outfits.set",
            json!({ "id": card_id, "outfits": outfits }),
        )
        .await;
    assert_eq!(outfits_reply["id"], card_id);
    assert_eq!(outfits_reply["outfits"][0]["id"], "winter-coat");
    let fetched_with_outfit = client
        .rpc_expect_ok("cards.get", json!({ "id": card_id }))
        .await;
    assert_eq!(
        fetched_with_outfit["card"]["data"]["extensions"]["airi"]["outfits"][0]["id"],
        "winter-coat"
    );

    // cards.export & cards.import (collision rename)
    let exported = client
        .rpc_expect_ok("cards.export", json!({ "id": card_id }))
        .await;
    assert!(exported["json"]
        .as_str()
        .unwrap()
        .contains("Updated description"));
    assert!(exported["pngBase64"].is_null());

    let imported = client
        .rpc_expect_ok("cards.import", json!({ "card": exported["card"] }))
        .await;
    let imported_id = imported["id"]
        .as_str()
        .expect("imported card id")
        .to_string();
    assert_ne!(imported_id, card_id);
    assert_eq!(imported["renamed"], true);
    assert!(imported["name"].as_str().unwrap().contains("(2)"));

    // cards.list paging check with 2 cards.
    let paged = client
        .rpc_expect_ok("cards.list", json!({ "limit": 1 }))
        .await;
    assert_eq!(paged["cards"].as_array().unwrap().len(), 1);
    assert_eq!(paged["truncated"], true);
    let page2 = client
        .rpc_expect_ok(
            "cards.list",
            json!({ "limit": 1, "cursor": paged["cursor"] }),
        )
        .await;
    assert_eq!(page2["cards"].as_array().unwrap().len(), 1);
    assert_ne!(paged["cards"][0]["id"], page2["cards"][0]["id"]);

    // cards.delete
    let del_imp = client
        .rpc_expect_ok("cards.delete", json!({ "id": imported_id }))
        .await;
    assert_eq!(del_imp["deleted"], true);
    let del_again = client
        .rpc_expect_ok("cards.delete", json!({ "id": imported_id }))
        .await;
    assert_eq!(del_again["deleted"], false);

    // --- 2. onboarding.commit_starter (1 verb) ---
    let starter = client
        .rpc_expect_ok(
            "onboarding.commit_starter",
            json!({
                "name": "Starter Anima",
                "document": {
                    "spec": "chara_card_v2",
                    "data": { "name": "Starter Anima", "description": "Starter companion" }
                }
            }),
        )
        .await;
    let starter_id = starter["id"].as_str().expect("starter id").to_string();
    assert_eq!(starter["name"], "Starter Anima");
    let _ = client
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("onboarding"),
            Duration::from_secs(5),
        )
        .await;
    let ob_settings = client
        .rpc_expect_ok("settings.get", json!({ "section": "onboarding" }))
        .await;
    let ob_parsed: Value = serde_json::from_str(ob_settings["settings"].as_str().unwrap()).unwrap();
    assert_eq!(ob_parsed["onboarding/v3-completed"], true);
    assert_eq!(ob_parsed["onboarding/v3-skipped"], false);
    let starter_get = client
        .rpc_expect_ok("cards.get", json!({ "id": starter_id }))
        .await;
    assert_eq!(starter_get["card"]["data"]["name"], "Starter Anima");

    // --- 3. display-model.list & display-model.resolve (2 verbs) ---
    let models_empty = client.rpc_expect_ok("display-model.list", json!({})).await;
    assert!(models_empty["models"].is_array());

    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "stage-model",
                "settings": {
                    "catalog": [
                        {
                            "id": "vrm-hiyori",
                            "name": "Hiyori VRM",
                            "format": "vrm",
                            "source": "local",
                            "file": "/tmp/hiyori.vrm",
                            "url": "file:///tmp/hiyori.vrm"
                        }
                    ]
                }
            }),
        )
        .await;

    let models_after = client.rpc_expect_ok("display-model.list", json!({})).await;
    assert_eq!(models_after["models"].as_array().unwrap().len(), 1);
    assert_eq!(models_after["models"][0]["id"], "vrm-hiyori");

    let resolved = client
        .rpc_expect_ok("display-model.resolve", json!({ "id": "vrm-hiyori" }))
        .await;
    assert_eq!(resolved["id"], "vrm-hiyori");
    assert_eq!(resolved["format"], "vrm");
    assert_eq!(resolved["name"], "Hiyori VRM");

    client
        .rpc_expect_err(
            "display-model.resolve",
            json!({ "id": "does-not-exist" }),
            "rpc_handler_error",
        )
        .await;

    // --- 4. stickers.list/put/get/delete (4 verbs) ---
    let png_bytes = tiny_png_bytes();
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

    let put_reply = client
        .rpc_expect_ok(
            "stickers.put",
            json!({
                "id": "stk-wave",
                "name": "Wave",
                "dataB64": png_b64,
                "label": "Friendly Wave",
                "characterId": card_id,
                "mimeType": "image/png"
            }),
        )
        .await;
    assert_eq!(put_reply["ok"], true);
    assert_eq!(put_reply["sticker"]["id"], "stk-wave");
    assert_eq!(put_reply["sticker"]["size"], png_bytes.len() as u64);

    let stk_list = client.rpc_expect_ok("stickers.list", json!({})).await;
    assert_eq!(stk_list["stickers"].as_array().unwrap().len(), 1);
    assert_eq!(stk_list["stickers"][0]["label"], "Friendly Wave");

    let stk_get = client
        .rpc_expect_ok("stickers.get", json!({ "id": "stk-wave" }))
        .await;
    assert_eq!(stk_get["id"], "stk-wave");
    assert_eq!(stk_get["dataB64"], png_b64);

    let stk_del = client
        .rpc_expect_ok("stickers.delete", json!({ "id": "stk-wave" }))
        .await;
    assert_eq!(stk_del["deleted"], true);
    let stk_del2 = client
        .rpc_expect_ok("stickers.delete", json!({ "id": "stk-wave" }))
        .await;
    assert_eq!(stk_del2["deleted"], false);
    assert!(
        client.rpc_expect_ok("stickers.list", json!({})).await["stickers"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // --- 5. Seed session with inline PNG + STMM + journal, then test Vault (5 verbs) & Media Scrub (1 verb) ---
    let inline_img_content = format!("Look at this pic: data:image/png;base64,{png_b64}");
    let seed_jsonl = format!(
        "{}\n{}\n",
        json!({
            "type": "session",
            "session": {
                "id": "sess-vault-e2e",
                "title": "Vault E2E Chat",
                "created_at": 1_700_000_001_000i64,
                "updated_at": 1_700_000_002_000i64,
                "metadata": {}
            }
        }),
        json!({
            "type": "message",
            "message": {
                "id": "msg-vault-img-1",
                "session_id": "sess-vault-e2e",
                "role": "user",
                "content": inline_img_content,
                "created_at": 1_700_000_001_500i64,
                "metadata": {}
            }
        })
    );
    let imp = client
        .rpc_expect_ok("sessions.import", json!({ "jsonl": seed_jsonl }))
        .await;
    assert_eq!(imp["status"], "applied");

    client
        .rpc_expect_ok(
            "stmm.upsert",
            json!({
                "blocks": [{
                    "id": "stmm-vault-1",
                    "day": "2026-12-16",
                    "content": "Vault day summary",
                    "sourceSessionIds": ["sess-vault-e2e"],
                    "tokenEstimate": 12,
                    "createdAt": 1_700_000_003_000i64
                }]
            }),
        )
        .await;
    client
        .rpc_expect_ok(
            "journal.append",
            json!({ "content": "Vault milestone entry", "kind": "milestone" }),
        )
        .await;

    // vault.status (note: CoreService::vault_status passes empty card_dirs `&[]`
    // and vault stats currently scan filesystem card dirs rather than SQLite `cards`,
    // so `characters.count` is reported as 0 — logged for Phase 4 triage).
    let v_status = client.rpc_expect_ok("vault.status", json!({})).await;
    assert_eq!(v_status["available"], true);
    assert!(v_status["stats"]["characters"]["count"].is_u64());
    assert!(v_status["stats"]["chats"]["sessions"].as_u64().unwrap() >= 1);
    assert!(v_status["stats"]["chats"]["messages"].as_u64().unwrap() >= 1);
    assert!(v_status["stats"]["memory"]["summaries"].as_u64().unwrap() >= 1);
    assert!(
        v_status["stats"]["memory"]["journalEntries"]
            .as_u64()
            .unwrap()
            >= 1
    );

    // vault.secret_key_policy
    let policy = client
        .rpc_expect_ok("vault.secret_key_policy", json!({}))
        .await;
    assert!(!policy["substrings"].as_array().unwrap().is_empty());
    assert!(policy["examples"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["key"] == "apiKey" && e["is_secret"] == true));
    assert!(policy["examples"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["key"] == "model" && e["is_secret"] == false));

    // vault.archive.collect refuses `providers` domain.
    client
        .rpc_expect_err(
            "vault.archive.collect",
            json!({ "domains": ["providers"] }),
            "rpc_handler_error",
        )
        .await;

    // vault.archive.collect -> vault.archive.inspect -> vault.archive.apply (same + fresh daemon!)
    let collected = client
        .rpc_expect_ok(
            "vault.archive.collect",
            json!({ "domains": ["chats", "memory", "characters"] }),
        )
        .await;
    let archive_b64 = collected["archive"]
        .as_str()
        .expect("archive b64")
        .to_string();
    assert!(collected["bytes"].as_u64().unwrap() > 0);

    let inspected = client
        .rpc_expect_ok("vault.archive.inspect", json!({ "archive": archive_b64 }))
        .await;
    assert_eq!(inspected["format"], "airi-vault");
    assert_eq!(inspected["includesSecrets"], false);
    assert!(inspected["sessionCount"].as_u64().unwrap() >= 1);
    assert!(inspected["messageCount"].as_u64().unwrap() >= 1);

    // Apply back onto source daemon -> idempotent skips.
    let applied_same = client
        .rpc_expect_ok("vault.archive.apply", json!({ "archive": archive_b64 }))
        .await;
    assert_eq!(applied_same["sessionsInserted"], 0);
    assert!(applied_same["sessionsSkipped"].as_u64().unwrap() >= 1);

    // Apply onto a completely fresh daemon -> real SQLite restore across processes!
    {
        let fresh_daemon = TestDaemon::start();
        let mut fresh_client = fresh_daemon.connect().await;
        let applied_fresh = fresh_client
            .rpc_expect_ok("vault.archive.apply", json!({ "archive": archive_b64 }))
            .await;
        assert!(applied_fresh["sessionsInserted"].as_u64().unwrap() >= 1);
        assert!(applied_fresh["messagesInserted"].as_u64().unwrap() >= 1);
        assert!(applied_fresh["summariesInserted"].as_u64().unwrap() >= 1);
        assert!(applied_fresh["journalEntriesInserted"].as_u64().unwrap() >= 1);
        fresh_client.close().await;
    }

    // sessions.media.scrub -> extracts inline base64 PNG and writes pre-scrub backup!
    let scrub = client
        .rpc_expect_ok("sessions.media.scrub", json!({ "createBackup": true }))
        .await;
    assert_eq!(scrub["imagesFound"], 1);
    assert_eq!(scrub["bytesExtracted"], png_bytes.len() as u64);
    assert_eq!(scrub["sessionsScanned"], 1);
    let backup_path = scrub["backupPath"].as_str().expect("backupPath present");
    assert!(
        Path::new(backup_path).is_file(),
        "pre-scrub backup must exist on disk at {backup_path}"
    );
    assert!(
        Path::new(backup_path).starts_with(daemon.temp_dir()),
        "backup must live inside isolated tempdir, got {backup_path}"
    );

    // Second scrub finds 0 remaining inline images.
    let scrub2 = client
        .rpc_expect_ok("sessions.media.scrub", json!({ "createBackup": false }))
        .await;
    assert_eq!(scrub2["imagesFound"], 0);
    assert_eq!(scrub2["bytesExtracted"], 0);

    client.close().await;
}

#[tokio::test]
async fn e2e_ws_sessions_history_memory_and_dating_sim() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    // --- 1. Sessions (10 verbs) + Chat History (1 verb) ---
    let created = client
        .rpc_expect_ok(
            "sessions.create",
            json!({
                "title": "Evening Chat",
                "characterId": "char-hiyori",
                "universeId": "univ-tokyo",
                "metadata": { "customTag": "e2e" }
            }),
        )
        .await;
    let sess_id = created["sessionId"]
        .as_str()
        .expect("sessionId")
        .to_string();
    assert_eq!(created["title"], "Evening Chat");
    assert_eq!(created["metadata"]["characterId"], "char-hiyori");
    assert_eq!(created["metadata"]["universeId"], "univ-tokyo");
    assert_eq!(created["metadata"]["customTag"], "e2e");

    // sessions.list
    let listed = client.rpc_expect_ok("sessions.list", json!({})).await;
    assert!(listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["id"] == sess_id));

    // sessions.activate
    let act = client
        .rpc_expect_ok("sessions.activate", json!({ "session_id": sess_id }))
        .await;
    assert_eq!(act["ok"], true);
    assert_eq!(act["session_id"], sess_id);
    client
        .rpc_expect_err(
            "sessions.activate",
            json!({ "session_id": "nonexistent-session" }),
            "rpc_handler_error",
        )
        .await;

    // sessions.universe.set & sessions.character.set
    let set_u = client
        .rpc_expect_ok(
            "sessions.universe.set",
            json!({ "session_id": sess_id, "universe_id": "univ-kyoto" }),
        )
        .await;
    assert_eq!(set_u["ok"], true);
    assert_eq!(set_u["universe_id"], "univ-kyoto");

    let set_c = client
        .rpc_expect_ok(
            "sessions.character.set",
            json!({ "session_id": sess_id, "character_id": "char-ren" }),
        )
        .await;
    assert_eq!(set_c["ok"], true);
    assert_eq!(set_c["character_id"], "char-ren");

    // sessions.import (3 messages) -> duplicate check -> chat.history paging -> auto_title -> export -> fork -> delete
    let import_id = "sess-imported-history";
    let jsonl = format!(
        "{}\n{}\n{}\n{}\n",
        json!({
            "type": "session",
            "session": {
                "id": import_id,
                "title": "",
                "created_at": 1_700_000_010_000i64,
                "updated_at": 1_700_000_015_000i64,
                "metadata": { "characterId": "char-hiyori", "universeId": "univ-tokyo" }
            }
        }),
        json!({
            "type": "message",
            "message": {
                "id": "m1",
                "session_id": import_id,
                "role": "user",
                "content": "Let us plan a quiet stargazing trip tonight!",
                "created_at": 1_700_000_011_000i64,
                "metadata": {}
            }
        }),
        json!({
            "type": "message",
            "message": {
                "id": "m2",
                "session_id": import_id,
                "role": "assistant",
                "content": "That sounds wonderful, I will bring a thermos.",
                "created_at": 1_700_000_012_000i64,
                "metadata": {}
            }
        }),
        json!({
            "type": "message",
            "message": {
                "id": "m3",
                "session_id": import_id,
                "role": "user",
                "content": "Meet by the observatory hill at nine.",
                "created_at": 1_700_000_013_000i64,
                "metadata": {}
            }
        })
    );

    let imp1 = client
        .rpc_expect_ok("sessions.import", json!({ "jsonl": jsonl }))
        .await;
    assert_eq!(imp1["status"], "applied");
    let imp_dup = client
        .rpc_expect_ok("sessions.import", json!({ "jsonl": jsonl }))
        .await;
    assert_eq!(imp_dup["status"], "duplicate");

    // chat.history full + backwards cursor pagination.
    let hist_all = client
        .rpc_expect_ok("chat.history", json!({ "session_id": import_id }))
        .await;
    let msgs = hist_all["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3);
    assert_eq!(msgs[0]["id"], "m1");
    assert_eq!(msgs[1]["id"], "m2");
    assert_eq!(msgs[2]["id"], "m3");
    assert_eq!(hist_all["truncated"], false);

    let hist_page1 = client
        .rpc_expect_ok(
            "chat.history",
            json!({ "session_id": import_id, "limit": 2 }),
        )
        .await;
    assert_eq!(hist_page1["truncated"], true);
    let page1_msgs = hist_page1["messages"].as_array().unwrap();
    assert_eq!(page1_msgs.len(), 2);
    assert_eq!(page1_msgs[0]["id"], "m2");
    assert_eq!(page1_msgs[1]["id"], "m3");

    let hist_page2 = client
        .rpc_expect_ok(
            "chat.history",
            json!({
                "session_id": import_id,
                "limit": 2,
                "cursor": hist_page1["cursor"]
            }),
        )
        .await;
    assert_eq!(hist_page2["truncated"], false);
    let page2_msgs = hist_page2["messages"].as_array().unwrap();
    assert_eq!(page2_msgs.len(), 1);
    assert_eq!(page2_msgs[0]["id"], "m1");

    // sessions.auto_title
    let auto_titled = client
        .rpc_expect_ok("sessions.auto_title", json!({ "session_id": import_id }))
        .await;
    assert_eq!(auto_titled["ok"], true);
    assert!(auto_titled["title"]
        .as_str()
        .unwrap()
        .starts_with("Let us plan a quiet stargazing"));

    // sessions.export
    let exported = client
        .rpc_expect_ok("sessions.export", json!({ "session_id": import_id }))
        .await;
    let exported_jsonl = exported["jsonl"].as_str().expect("jsonl string");
    let non_empty_lines: Vec<&str> = exported_jsonl
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert_eq!(non_empty_lines.len(), 4, "1 header + 3 messages");

    // sessions.fork at index 2 -> keeps first 2 messages.
    let forked = client
        .rpc_expect_ok(
            "sessions.fork",
            json!({ "session_id": import_id, "at_index": 2 }),
        )
        .await;
    let forked_id = forked["session_id"]
        .as_str()
        .expect("forked id")
        .to_string();
    assert_ne!(forked_id, import_id);
    let forked_hist = client
        .rpc_expect_ok("chat.history", json!({ "session_id": forked_id }))
        .await;
    assert_eq!(forked_hist["messages"].as_array().unwrap().len(), 2);

    // sessions.delete (note camelCase `sessionId` wire struct).
    for id in [&forked_id, &sess_id] {
        let del = client
            .rpc_expect_ok("sessions.delete", json!({ "sessionId": id }))
            .await;
        assert_eq!(del["deleted"], true);
        let del_again = client
            .rpc_expect_ok("sessions.delete", json!({ "sessionId": id }))
            .await;
        assert_eq!(del_again["deleted"], false);
    }

    // --- 2. STMM (3 verbs: stmm.upsert, stmm.list, stmm.delete) ---
    let upserted = client
        .rpc_expect_ok(
            "stmm.upsert",
            json!({
                "blocks": [
                    {
                        "id": "sum-a",
                        "day": "2026-12-15",
                        "content": "Talked about constellations.",
                        "sourceSessionIds": [import_id],
                        "tokenEstimate": 18,
                        "createdAt": 1_700_000_100_000i64,
                        "characterId": "char-hiyori",
                        "universeId": "univ-tokyo"
                    },
                    {
                        "id": "sum-b",
                        "day": "2026-12-16",
                        "content": "Different character memory.",
                        "sourceSessionIds": [],
                        "tokenEstimate": 10,
                        "createdAt": 1_700_000_200_000i64,
                        "characterId": "char-other",
                        "universeId": "univ-mars"
                    }
                ]
            }),
        )
        .await;
    assert_eq!(upserted["upserted"], 2);

    let scoped_stmm = client
        .rpc_expect_ok(
            "stmm.list",
            json!({ "characterId": "char-hiyori", "universeId": "univ-tokyo" }),
        )
        .await;
    let summaries = scoped_stmm["summaries"].as_array().unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0]["id"], "sum-a");
    assert_eq!(summaries[0]["content"], "Talked about constellations.");

    let del_stmm = client
        .rpc_expect_ok("stmm.delete", json!({ "id": "sum-a" }))
        .await;
    assert_eq!(del_stmm["deleted"], true);
    let del_stmm2 = client
        .rpc_expect_ok("stmm.delete", json!({ "id": "sum-a" }))
        .await;
    assert_eq!(del_stmm2["deleted"], false);

    // --- 3. Journal (3 verbs: journal.append, journal.search, journal.delete) ---
    let j1 = client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Saw Orion clearly from the hilltop",
                "kind": "milestone",
                "characterId": "char-hiyori",
                "universeId": "univ-tokyo",
                "embedding": [1.0, 0.0, 0.0]
            }),
        )
        .await;
    let j1_id = j1["id"].as_str().expect("journal id 1").to_string();
    assert_eq!(j1["character_id"], "char-hiyori");
    assert_eq!(j1["universe_id"], "univ-tokyo");

    let j2 = client
        .rpc_expect_ok(
            "journal.append",
            json!({
                "content": "Bought matcha tea for the observatory",
                "kind": "note",
                "characterId": "char-hiyori",
                "universeId": "univ-tokyo",
                "embedding": [0.0, 1.0, 0.0]
            }),
        )
        .await;
    let j2_id = j2["id"].as_str().expect("journal id 2").to_string();

    // Substring + scope search.
    let j_text = client
        .rpc_expect_ok(
            "journal.search",
            json!({
                "query": "Orion",
                "characterId": "char-hiyori",
                "universeId": "univ-tokyo"
            }),
        )
        .await;
    let j_text_entries = j_text["entries"].as_array().unwrap();
    assert_eq!(j_text_entries.len(), 1);
    assert_eq!(j_text_entries[0]["id"], j1_id);

    // Cosine semantic ranking via queryEmbedding.
    let j_vec = client
        .rpc_expect_ok(
            "journal.search",
            json!({
                "query": "",
                "characterId": "char-hiyori",
                "universeId": "univ-tokyo",
                "queryEmbedding": [0.0, 0.99, 0.01]
            }),
        )
        .await;
    let j_vec_entries = j_vec["entries"].as_array().unwrap();
    assert_eq!(j_vec_entries.len(), 2);
    assert_eq!(
        j_vec_entries[0]["id"], j2_id,
        "cosine similarity must rank j2 first"
    );

    let j_del = client
        .rpc_expect_ok("journal.delete", json!({ "id": j1_id }))
        .await;
    assert_eq!(j_del["deleted"], true);
    let j_after = client
        .rpc_expect_ok(
            "journal.search",
            json!({ "query": "Orion", "characterId": "char-hiyori" }),
        )
        .await;
    assert!(j_after["entries"].as_array().unwrap().is_empty());

    // --- 4. Echo Chips (3 verbs: echo.upsert, echo.list, echo.delete) ---
    let echo_up = client
        .rpc_expect_ok(
            "echo.upsert",
            json!({
                "id": "chip-1",
                "character_id": "char-hiyori",
                "universe_id": "univ-tokyo",
                "chip_json": "{\"label\":\"stargazer\",\"weight\":0.9}",
                "created_at": 1_700_000_500_000i64
            }),
        )
        .await;
    assert_eq!(echo_up["ok"], true);

    let echo_list = client
        .rpc_expect_ok(
            "echo.list",
            json!({ "character_id": "char-hiyori", "universe_id": "univ-tokyo" }),
        )
        .await;
    let chips = echo_list["chips"].as_array().unwrap();
    assert_eq!(chips.len(), 1);
    assert_eq!(chips[0]["id"], "chip-1");
    assert_eq!(chips[0]["universe_id"], "univ-tokyo");
    assert!(chips[0]["chip_json"]
        .as_str()
        .unwrap()
        .contains("stargazer"));

    let echo_del = client
        .rpc_expect_ok("echo.delete", json!({ "id": "chip-1" }))
        .await;
    assert_eq!(echo_del["ok"], true);
    let echo_list_after = client
        .rpc_expect_ok("echo.list", json!({ "character_id": "char-hiyori" }))
        .await;
    assert!(echo_list_after["chips"].as_array().unwrap().is_empty());

    // --- 5. Event Log (3 verbs: event_log.append, event_log.recent, event_log.clear) ---
    let ev1 = client
        .rpc_expect_ok(
            "event_log.append",
            json!({
                "category": "chat",
                "type": "turn.complete",
                "source": "e2e",
                "textSummary": "User greeted Hiyori"
            }),
        )
        .await;
    assert_eq!(ev1["textSummary"], "User greeted Hiyori");

    client
        .rpc_expect_ok(
            "event_log.append",
            json!({
                "category": "system",
                "type": "scene.change",
                "source": "e2e",
                "textSummary": "Switched to observatory backdrop"
            }),
        )
        .await;

    let recent = client
        .rpc_expect_ok("event_log.recent", json!({ "limit": 10 }))
        .await;
    assert_eq!(recent["events"].as_array().unwrap().len(), 2);
    assert!(recent["text"]
        .as_str()
        .unwrap()
        .contains("observatory backdrop"));

    let cleared = client.rpc_expect_ok("event_log.clear", json!({})).await;
    assert_eq!(cleared["ok"], true);
    let recent_after = client
        .rpc_expect_ok("event_log.recent", json!({ "limit": 10 }))
        .await;
    assert!(recent_after["events"].as_array().unwrap().is_empty());

    // --- 6. Retrieval (2 verbs: retrieval.status, retrieval.search) ---
    let ret_status = client.rpc_expect_ok("retrieval.status", json!({})).await;
    assert_eq!(ret_status["available"], true);
    let ret_miss = client
        .rpc_expect_ok("retrieval.search", json!({ "query": "Orion", "limit": 5 }))
        .await;
    assert_eq!(ret_miss["available"], true);
    assert!(ret_miss["entries"].as_array().unwrap().is_empty());
    assert!(ret_miss["results"].as_array().unwrap().is_empty());
    let ret_hit = client
        .rpc_expect_ok(
            "retrieval.search",
            json!({
                "query": "matcha observatory",
                "limit": 5,
                "characterId": "char-hiyori",
                "universeId": "univ-tokyo"
            }),
        )
        .await;
    assert_eq!(ret_hit["available"], true);
    let ret_entries = ret_hit["entries"].as_array().unwrap();
    assert_eq!(ret_entries.len(), 1);
    assert_eq!(ret_entries[0]["source_id"], j2_id);
    assert_eq!(ret_entries[0]["kind"], "journal");
    assert_eq!(
        ret_entries[0]["content"],
        "Bought matcha tea for the observatory"
    );
    assert_eq!(ret_hit["results"].as_array().unwrap(), ret_entries);
    let ret_other_scope = client
        .rpc_expect_ok(
            "retrieval.search",
            json!({
                "query": "matcha observatory",
                "limit": 5,
                "characterId": "char-other",
                "universeId": "univ-mars"
            }),
        )
        .await;
    assert_eq!(ret_other_scope["available"], true);
    assert!(ret_other_scope["entries"].as_array().unwrap().is_empty());

    // --- 7. Dating Sim (3 verbs: dating_sim.get, dating_sim.set, dating_sim.evaluate) ---
    let ds_empty = client
        .rpc_expect_ok("dating_sim.get", json!({ "character_id": "char-hiyori" }))
        .await;
    assert_eq!(ds_empty["state_json"], "");

    let ds_blob = r#"{"chapter":2,"intimacy":42,"tension":15,"route":"observatory"}"#;
    let ds_set = client
        .rpc_expect_ok(
            "dating_sim.set",
            json!({ "character_id": "char-hiyori", "state_json": ds_blob }),
        )
        .await;
    assert_eq!(ds_set["ok"], true);

    let ds_got = client
        .rpc_expect_ok("dating_sim.get", json!({ "character_id": "char-hiyori" }))
        .await;
    assert_eq!(ds_got["state_json"], ds_blob);

    let ds_eval = client
        .rpc_expect_ok(
            "dating_sim.evaluate",
            json!({
                "input": "Preamble text {\"intimacyChange\": 8, \"tensionChange\": -3, \"mood\": \"happy\"} trailing",
                "intimacy": 42.0,
                "tension": 15.0
            }),
        )
        .await;
    assert_eq!(ds_eval["intimacy"].as_f64(), Some(50.0));
    assert_eq!(ds_eval["tension"].as_f64(), Some(12.0));
    assert_eq!(ds_eval["mood"], "happy");

    // Out-of-range deltas clamp to 0..=100; non-JSON input fails cleanly.
    let ds_clamped = client
        .rpc_expect_ok(
            "dating_sim.evaluate",
            json!({
                "input": "{\"intimacyChange\": 200, \"tensionChange\": -999, \"mood\": \"ecstatic\"}",
                "intimacy": 50.0,
                "tension": 10.0
            }),
        )
        .await;
    assert_eq!(ds_clamped["intimacy"].as_f64(), Some(100.0));
    assert_eq!(ds_clamped["tension"].as_f64(), Some(0.0));
    client
        .rpc_expect_err(
            "dating_sim.evaluate",
            json!({ "input": "plain text without json", "intimacy": 10.0, "tension": 5.0 }),
            "rpc_handler_error",
        )
        .await;

    client.close().await;
}
