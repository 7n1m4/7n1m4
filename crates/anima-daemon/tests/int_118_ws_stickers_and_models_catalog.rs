// SPDX-License-Identifier: MIT
//! Deterministic live-daemon WebSocket integration tests for the sticker
//! base64 binary roundtrip (`stickers.put`/`list`/`get`/`delete`) and the
//! display-model catalog RPCs (`display-model.list`/`resolve` seeded via
//! `settings.set`) against the real compiled `anima-daemon` binary through
//! the shared [`TestDaemon`] harness.

mod common;

use std::time::Duration;

use base64::Engine as _;
use common::TestDaemon;
use serde_json::{json, Value};

/// Tiny valid 1x1 PNG (Rgba, 8-bit) used for the sticker byte roundtrip.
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

/// Encode bytes as standard base64 (the wire shape `stickers.put` accepts).
fn encode_b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Parse the `settings` JSON string carried by a `settings.get` reply.
fn parsed_section(reply: &Value) -> Value {
    let raw = reply["settings"]
        .as_str()
        .unwrap_or_else(|| panic!("settings.get must carry a string payload: {reply}"));
    serde_json::from_str(raw).unwrap_or_else(|e| panic!("settings payload is not JSON: {e}"))
}

/// One catalog descriptor written through `settings.set` and read back by
/// `display-model.list` / `display-model.resolve`.
fn catalog_descriptor(id: &str, name: &str, format: &str, file: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "format": format,
        "source": "local",
        "file": file,
        "url": format!("file://{file}")
    })
}

#[tokio::test]
async fn int_ws_stickers_put_list_get_delete_base64_roundtrip() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let png_bytes = tiny_png_bytes();
    let png_b64 = encode_b64(&png_bytes);

    // put: daemon decodes the base64 payload and owns the bytes.
    let put = client
        .rpc_expect_ok(
            "stickers.put",
            json!({
                "id": "stk-roundtrip",
                "name": "Roundtrip Sticker",
                "dataB64": png_b64,
                "label": "Roundtrip Label",
                "characterId": "char-int118",
                "mimeType": "image/png"
            }),
        )
        .await;
    assert_eq!(put["ok"], true);
    assert_eq!(put["sticker"]["id"], "stk-roundtrip");
    assert_eq!(put["sticker"]["name"], "Roundtrip Sticker");
    assert_eq!(put["sticker"]["size"], png_bytes.len() as u64);
    assert_eq!(put["sticker"]["label"], "Roundtrip Label");
    assert_eq!(put["sticker"]["characterId"], "char-int118");
    assert_eq!(put["sticker"]["mimeType"], "image/png");

    // list: metadata only (no bytes), newest first.
    let list = client.rpc_expect_ok("stickers.list", json!({})).await;
    let stickers = list["stickers"].as_array().expect("stickers array");
    assert_eq!(stickers.len(), 1);
    assert_eq!(stickers[0]["id"], "stk-roundtrip");
    assert_eq!(stickers[0]["label"], "Roundtrip Label");
    assert!(
        stickers[0].get("dataB64").is_none(),
        "stickers.list must never carry bytes: {stickers:?}"
    );

    // get: the exact base64 payload that was put, byte-for-byte.
    let get = client
        .rpc_expect_ok("stickers.get", json!({ "id": "stk-roundtrip" }))
        .await;
    assert_eq!(get["id"], "stk-roundtrip");
    assert_eq!(get["name"], "Roundtrip Sticker");
    assert_eq!(get["dataB64"], png_b64);
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(get["dataB64"].as_str().unwrap())
            .expect("decoded payload"),
        png_bytes
    );

    // delete: first delete removes the row, second reports nothing to remove.
    let del = client
        .rpc_expect_ok("stickers.delete", json!({ "id": "stk-roundtrip" }))
        .await;
    assert_eq!(del["deleted"], true);
    let del_again = client
        .rpc_expect_ok("stickers.delete", json!({ "id": "stk-roundtrip" }))
        .await;
    assert_eq!(del_again["deleted"], false);

    // The catalog is empty again and the row is unreachable.
    let empty = client.rpc_expect_ok("stickers.list", json!({})).await;
    assert!(empty["stickers"].as_array().unwrap().is_empty());
    client
        .rpc_expect_err(
            "stickers.get",
            json!({ "id": "stk-roundtrip" }),
            "rpc_handler_error",
        )
        .await;

    client.close().await;
}

#[tokio::test]
async fn int_ws_stickers_put_rejects_invalid_base64_and_empty_id() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    // Invalid base64 payload is rejected by the daemon decoder.
    client
        .rpc_expect_err(
            "stickers.put",
            json!({ "id": "stk-bad-b64", "name": "Bad", "dataB64": "not-base64!!" }),
            "rpc_handler_error",
        )
        .await;

    // An empty/whitespace id is rejected before any storage write.
    client
        .rpc_expect_err(
            "stickers.put",
            json!({ "id": "   ", "name": "NoId", "dataB64": encode_b64(&tiny_png_bytes()) }),
            "rpc_handler_error",
        )
        .await;

    // A malformed request (missing required fields) fails at the wire DTO.
    client
        .rpc_expect_err("stickers.put", json!({ "id": "x" }), "rpc_handler_error")
        .await;

    // Nothing was stored by any of the rejected writes.
    let list = client.rpc_expect_ok("stickers.list", json!({})).await;
    assert!(list["stickers"].as_array().unwrap().is_empty());

    client.close().await;
}

#[tokio::test]
async fn int_ws_stickers_get_unknown_id_is_typed_error() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let (_code, message) = client
        .rpc_expect_err(
            "stickers.get",
            json!({ "id": "stk-does-not-exist" }),
            "rpc_handler_error",
        )
        .await;
    assert!(
        message.contains("unknown sticker id"),
        "expected unknown-id message, got: {message}"
    );

    client.close().await;
}

#[tokio::test]
async fn int_ws_stickers_upsert_replaces_bytes_and_metadata() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let first = tiny_png_bytes();
    let put1 = client
        .rpc_expect_ok(
            "stickers.put",
            json!({
                "id": "stk-upsert",
                "name": "First",
                "dataB64": encode_b64(&first),
                "label": "First Label",
                "mimeType": "image/png"
            }),
        )
        .await;
    assert_eq!(put1["sticker"]["size"], first.len() as u64);

    // A second put on the same id replaces the row (upsert on id).
    let second = vec![1u8, 2, 3, 4, 5];
    let put2 = client
        .rpc_expect_ok(
            "stickers.put",
            json!({
                "id": "stk-upsert",
                "name": "Second",
                "dataB64": encode_b64(&second),
                "label": "Second Label",
                "mimeType": "application/octet-stream"
            }),
        )
        .await;
    assert_eq!(put2["sticker"]["name"], "Second");
    assert_eq!(put2["sticker"]["size"], second.len() as u64);
    assert_eq!(put2["sticker"]["label"], "Second Label");
    assert_eq!(put2["sticker"]["mimeType"], "application/octet-stream");

    // Only one row exists and it carries the replaced payload.
    let list = client.rpc_expect_ok("stickers.list", json!({})).await;
    let stickers = list["stickers"].as_array().unwrap();
    assert_eq!(stickers.len(), 1);
    assert_eq!(stickers[0]["id"], "stk-upsert");
    assert_eq!(stickers[0]["name"], "Second");

    let get = client
        .rpc_expect_ok("stickers.get", json!({ "id": "stk-upsert" }))
        .await;
    assert_eq!(get["dataB64"], encode_b64(&second));

    client.close().await;
}

#[tokio::test]
async fn int_ws_display_model_list_empty_then_seeded_via_settings() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    // A fresh daemon has an empty display-model catalog.
    let empty = client.rpc_expect_ok("display-model.list", json!({})).await;
    assert!(empty["models"].is_array());
    assert!(empty["models"].as_array().unwrap().is_empty());

    // Seed the catalog through the canonical settings path.
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "stage-model",
                "settings": {
                    "catalog": [
                        catalog_descriptor("vrm-int118", "Int118 VRM", "vrm", "/tmp/int118.vrm"),
                        catalog_descriptor("l2d-int118", "Int118 Live2D", "live2d-zip", "/tmp/int118.zip")
                    ]
                }
            }),
        )
        .await;

    let list = client.rpc_expect_ok("display-model.list", json!({})).await;
    let models = list["models"].as_array().expect("models array");
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["id"], "vrm-int118");
    assert_eq!(models[0]["format"], "vrm");
    assert_eq!(models[1]["id"], "l2d-int118");
    assert_eq!(models[1]["format"], "live2d-zip");

    // The persisted section round-trips the same catalog.
    let section = parsed_section(
        &client
            .rpc_expect_ok("settings.get", json!({ "section": "stage-model" }))
            .await,
    );
    assert_eq!(section["catalog"].as_array().unwrap().len(), 2);

    client.close().await;
}

#[tokio::test]
async fn int_ws_display_model_resolve_returns_descriptor_or_typed_error() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "stage-model",
                "settings": {
                    "catalog": [catalog_descriptor(
                        "vrm-resolve",
                        "Resolve VRM",
                        "vrm",
                        "/tmp/resolve.vrm"
                    )]
                }
            }),
        )
        .await;

    let resolved = client
        .rpc_expect_ok("display-model.resolve", json!({ "id": "vrm-resolve" }))
        .await;
    assert_eq!(resolved["id"], "vrm-resolve");
    assert_eq!(resolved["name"], "Resolve VRM");
    assert_eq!(resolved["format"], "vrm");
    assert_eq!(resolved["file"], "/tmp/resolve.vrm");

    // Unknown id is a typed handler error, never a silent empty descriptor.
    let (_code, message) = client
        .rpc_expect_err(
            "display-model.resolve",
            json!({ "id": "no-such-model" }),
            "rpc_handler_error",
        )
        .await;
    assert!(
        message.contains("unknown display model id"),
        "expected unknown-id message, got: {message}"
    );

    // A missing id fails closed too.
    client
        .rpc_expect_err("display-model.resolve", json!({}), "rpc_handler_error")
        .await;

    client.close().await;
}

#[tokio::test]
async fn int_ws_display_model_catalog_patch_replaces_and_clears() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    // Seed two entries.
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "stage-model",
                "settings": {
                    "catalog": [
                        catalog_descriptor("m-one", "One", "vrm", "/tmp/one.vrm"),
                        catalog_descriptor("m-two", "Two", "pmx-zip", "/tmp/two.zip")
                    ]
                }
            }),
        )
        .await;
    let seeded = client
        .rpc_expect_ok("display-model.list", json!({}))
        .await;
    assert_eq!(seeded["models"].as_array().unwrap().len(), 2);

    // A PATCH with a single-entry catalog replaces the whole list (the
    // `catalog` field is an array, not a merge map).
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "stage-model",
                "settings": { "catalog": [catalog_descriptor("m-only", "Only", "spine-zip", "/tmp/only.zip")] }
            }),
        )
        .await;
    let after = client.rpc_expect_ok("display-model.list", json!({})).await;
    let models = after["models"].as_array().unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["id"], "m-only");
    assert_eq!(models[0]["format"], "spine-zip");

    // Clearing the catalog empties the list.
    client
        .rpc_expect_ok(
            "settings.set",
            json!({ "section": "stage-model", "settings": { "catalog": [] } }),
        )
        .await;
    let cleared = client.rpc_expect_ok("display-model.list", json!({})).await;
    assert!(cleared["models"].as_array().unwrap().is_empty());

    client.close().await;
}

#[tokio::test]
async fn int_ws_sticker_and_catalog_writes_honour_actions_gate() {
    // A daemon started with allowActions=false must refuse the gated sticker
    // writes while still serving the ungated reads.
    let daemon = TestDaemon::start_with_actions(false);
    let mut client = daemon.connect().await;

    client
        .rpc_expect_err(
            "stickers.put",
            json!({ "id": "s1", "name": "s1", "dataB64": "AQID" }),
            "rpc_actions_disabled",
        )
        .await;
    client
        .rpc_expect_err(
            "stickers.delete",
            json!({ "id": "s1" }),
            "rpc_actions_disabled",
        )
        .await;
    client
        .rpc_expect_err(
            "settings.set",
            json!({ "section": "stage-model", "settings": { "catalog": [] } }),
            "rpc_actions_disabled",
        )
        .await;

    // Ungated reads keep working with actions off.
    assert!(client
        .rpc_expect_ok("stickers.list", json!({}))
        .await["stickers"]
        .is_array());
    assert!(client
        .rpc_expect_ok("display-model.list", json!({}))
        .await["models"]
        .is_array());

    client.close().await;
}

#[tokio::test]
async fn int_ws_sticker_settings_changed_event_follows_catalog_write() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "stage-model",
                "settings": { "catalog": [catalog_descriptor("evt-model", "Evt", "vrm", "/tmp/evt.vrm")] }
            }),
        )
        .await;

    let event = client
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("stage-model"),
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(event["topic"], "settings.changed");
    assert_eq!(event["data"]["section"], "stage-model");
    assert!(
        event["data"].get("settings").is_none(),
        "settings.changed carries only the section, never values: {event}"
    );

    client.close().await;
}
