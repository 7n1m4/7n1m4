// SPDX-License-Identifier: MIT
//! Deterministic live-daemon WebSocket integration coverage for the
//! `captions`, `theme`, `control-strip` and `stage-model` settings sections:
//! typed PATCH merge, `settings.changed` event delivery, validation and
//! fail-closed behaviour, plus the `control_strip.dispatch` caption shortcut.
//!
//! Every test spawns an isolated `anima-daemon` binary in its own tempdir
//! (see `common::TestDaemon`), so assertions never depend on host state.

mod common;

use std::time::Duration;

use common::{TestDaemon, WsFrame};
use serde_json::{json, Value};

const EVENT_TIMEOUT: Duration = Duration::from_secs(5);

fn parsed_section(reply: &Value) -> Value {
    let raw = reply["settings"]
        .as_str()
        .unwrap_or_else(|| panic!("settings.get must carry a string payload: {reply}"));
    serde_json::from_str(raw).unwrap_or_else(|e| panic!("settings payload is not JSON: {e}"))
}

async fn get_section(client: &mut common::WsClient, section: &str) -> Value {
    let reply = client
        .rpc_expect_ok("settings.get", json!({ "section": section }))
        .await;
    assert_eq!(reply["section"], section);
    parsed_section(&reply)
}

async fn wait_changed(client: &mut common::WsClient, section: &str) -> Value {
    client
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some(section),
            EVENT_TIMEOUT,
        )
        .await
}

async fn set_section(client: &mut common::WsClient, section: &str, patch: Value) {
    let reply = client
        .rpc_expect_ok(
            "settings.set",
            json!({ "section": section, "settings": patch }),
        )
        .await;
    assert_eq!(
        reply["ok"], true,
        "settings.set({section}) must succeed: {reply}"
    );
}

/// The four sections this lane owns must fail closed as unknown when absent
/// from the section table, and the caption shortcut of `control_strip.dispatch`
/// must keep `control-strip.captionOpen` in sync.
#[tokio::test]
async fn int_119_captions_theme_control_strip_and_stage_model_sections_roundtrip() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    // --- captions: typed defaults + PATCH merge + nested object merge ---
    let captions_default = get_section(&mut client, "captions").await;
    assert_eq!(captions_default["enabled"], true);
    assert_eq!(captions_default["layoutMode"], "single");
    assert_eq!(captions_default["resetTrigger"], 0);

    set_section(
        &mut client,
        "captions",
        json!({ "enabled": false, "layoutMode": "multi", "resetTrigger": 7 }),
    )
    .await;
    let ev = wait_changed(&mut client, "captions").await;
    assert_eq!(ev["topic"], "settings.changed");
    assert_eq!(ev["data"]["section"], "captions");
    assert!(
        ev["data"].get("settings").is_none(),
        "settings.changed carries only the section, never values: {ev}"
    );

    let captions_patched = get_section(&mut client, "captions").await;
    assert_eq!(captions_patched["enabled"], false);
    assert_eq!(captions_patched["layoutMode"], "multi");
    assert_eq!(captions_patched["resetTrigger"], 7);

    // Nested object merge: the head-tethered offset object merges key-by-key,
    // so patching only `x` must not wipe the sibling `y` field.
    set_section(
        &mut client,
        "captions",
        json!({ "headTetheredCaptionEnabled": true, "headTetheredCaptionOffset": { "x": 12.5 } }),
    )
    .await;
    let _ = wait_changed(&mut client, "captions").await;
    let captions_offset = get_section(&mut client, "captions").await;
    assert_eq!(captions_offset["headTetheredCaptionEnabled"], true);
    assert_eq!(
        captions_offset["headTetheredCaptionOffset"]["x"],
        json!(12.5)
    );
    assert!(
        captions_offset["headTetheredCaptionOffset"]["y"].is_number(),
        "sibling `y` field must survive a partial nested PATCH: {captions_offset}"
    );

    // --- theme: PATCH merge preserves siblings; enum validation rejects ---
    let theme_default = get_section(&mut client, "theme").await;
    assert_eq!(theme_default["hueDynamic"], false);
    assert_eq!(theme_default["dark"], true);
    let default_hue = theme_default["hue"]
        .as_f64()
        .expect("theme.hue is a number");
    let default_chroma = theme_default["chromaMultiplier"]
        .as_f64()
        .expect("theme.chromaMultiplier is a number");

    set_section(&mut client, "theme", json!({ "hue": 190.0, "dark": false })).await;
    let ev = wait_changed(&mut client, "theme").await;
    assert_eq!(ev["data"]["section"], "theme");

    let theme_patched = get_section(&mut client, "theme").await;
    assert_eq!(theme_patched["hue"], json!(190.0));
    assert_eq!(theme_patched["dark"], false);
    assert_eq!(
        theme_patched["hueDynamic"], false,
        "sibling `hueDynamic` must survive the PATCH"
    );
    assert_eq!(
        theme_patched["chromaMultiplier"],
        json!(default_chroma),
        "sibling `chromaMultiplier` must survive the PATCH"
    );
    let _ = default_hue;

    // A wire value outside the enum is rejected before anything is persisted.
    client
        .rpc_expect_err(
            "settings.set",
            json!({ "section": "theme", "settings": { "hueDynamic": "not-a-bool" } }),
            "rpc_handler_error",
        )
        .await;
    let theme_unchanged = get_section(&mut client, "theme").await;
    assert_eq!(theme_unchanged["hueDynamic"], false);
    assert_eq!(theme_unchanged["hue"], json!(190.0));

    // --- control-strip: PATCH + dispatch caption shortcut keep the flag in sync ---
    let strip_default = get_section(&mut client, "control-strip").await;
    assert_eq!(strip_default["orientation"], "vertical");
    assert_eq!(strip_default["captionOpen"], false);

    set_section(
        &mut client,
        "control-strip",
        json!({ "orientation": "horizontal", "collapsed": true }),
    )
    .await;
    let ev = wait_changed(&mut client, "control-strip").await;
    assert_eq!(ev["data"]["section"], "control-strip");

    let strip_patched = get_section(&mut client, "control-strip").await;
    assert_eq!(strip_patched["orientation"], "horizontal");
    assert_eq!(strip_patched["collapsed"], true);

    // The `caption` dispatch shortcut writes control-strip.captionOpen.
    let dispatch_on = client
        .rpc_expect_ok(
            "control_strip.dispatch",
            json!({ "action": "caption", "visible": true }),
        )
        .await;
    assert_eq!(dispatch_on["visible"], true);
    let ev = wait_changed(&mut client, "control-strip").await;
    assert_eq!(ev["data"]["section"], "control-strip");

    let strip_after_dispatch = get_section(&mut client, "control-strip").await;
    assert_eq!(strip_after_dispatch["captionOpen"], true);
    assert_eq!(
        strip_after_dispatch["orientation"], "horizontal",
        "the dispatch shortcut must not wipe the earlier PATCH"
    );

    // A wire value outside the enum is rejected before anything is persisted.
    client
        .rpc_expect_err(
            "settings.set",
            json!({ "section": "control-strip", "settings": { "orientation": "diagonal" } }),
            "rpc_handler_error",
        )
        .await;
    let strip_unchanged = get_section(&mut client, "control-strip").await;
    assert_eq!(strip_unchanged["orientation"], "horizontal");
    assert_eq!(strip_unchanged["captionOpen"], true);

    // --- stage-model: catalog roundtrip + validation ---
    let stage_default = get_section(&mut client, "stage-model").await;
    assert_eq!(stage_default["modelId"], "");
    assert_eq!(stage_default["catalog"], json!([]));

    let descriptor = json!({
        "id": "int119-vrm",
        "name": "Int 119 VRM Model",
        "format": "vrm",
        "source": "builtin",
        "file": "int119.vrm",
        "url": "",
    });
    set_section(
        &mut client,
        "stage-model",
        json!({ "modelId": "int119-vrm", "catalog": [descriptor] }),
    )
    .await;
    let ev = wait_changed(&mut client, "stage-model").await;
    assert_eq!(ev["data"]["section"], "stage-model");

    let stage_patched = get_section(&mut client, "stage-model").await;
    assert_eq!(stage_patched["modelId"], "int119-vrm");
    assert_eq!(stage_patched["catalog"], json!([descriptor]));

    // A wire value outside the enum is rejected before anything is persisted.
    client
        .rpc_expect_err(
            "settings.set",
            json!({
                "section": "stage-model",
                "settings": { "catalog": [{ "id": "bad", "name": "bad", "format": "bogus-format", "source": "s", "file": "f", "url": "u" }] }
            }),
            "rpc_handler_error",
        )
        .await;
    let stage_unchanged = get_section(&mut client, "stage-model").await;
    assert_eq!(stage_unchanged["modelId"], "int119-vrm");
    assert_eq!(stage_unchanged["catalog"], json!([descriptor]));

    client.close().await;
}

/// A truly unregistered section fails closed on both verbs, while the four
/// sections this lane owns reject malformed PATCHes without persisting
/// anything and never emit `settings.changed`.
#[tokio::test]
async fn int_119_settings_unknown_section_fails_closed_and_invalid_patches_rejected() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    // A section absent from the section table fails closed instead of
    // echoing a raw blob, on both the read and the write verb.
    client
        .rpc_expect_err(
            "settings.get",
            json!({ "section": "int119-not-a-section" }),
            "rpc_handler_error",
        )
        .await;
    client
        .rpc_expect_err(
            "settings.set",
            json!({ "section": "int119-not-a-section", "settings": {} }),
            "rpc_handler_error",
        )
        .await;

    // A malformed PATCH (non-object settings) is rejected before anything is
    // persisted, and no `settings.changed` event is emitted for it.
    for section in ["captions", "theme", "control-strip", "stage-model"] {
        client
            .rpc_expect_err(
                "settings.set",
                json!({ "section": section, "settings": [1, 2, 3] }),
                "rpc_handler_error",
            )
            .await;
    }
    let leaked = client
        .recv_frame(Duration::from_millis(300))
        .await
        .ok()
        .filter(|frame| {
            matches!(frame, WsFrame::Json(v) if v.get("type").and_then(Value::as_str) == Some("event"))
        });
    assert!(
        leaked.is_none(),
        "a rejected PATCH must not emit settings.changed: {leaked:?}"
    );

    // The rejected PATCHes changed nothing: every section still reads its
    // typed defaults.
    let captions = get_section(&mut client, "captions").await;
    assert_eq!(captions["enabled"], true);
    let theme = get_section(&mut client, "theme").await;
    assert_eq!(theme["hueDynamic"], false);
    let strip = get_section(&mut client, "control-strip").await;
    assert_eq!(strip["orientation"], "vertical");
    let stage = get_section(&mut client, "stage-model").await;
    assert_eq!(stage["modelId"], "");

    client.close().await;
}

/// `settings.set` is a PATCH: a field-level PATCH must preserve every
/// sibling field of the `captions` section and emit one section-only event.
#[tokio::test]
async fn int_119_captions_partial_patch_preserves_siblings_and_emits_changed() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    // Seed a fully-populated section through one write.
    set_section(
        &mut client,
        "captions",
        json!({
            "enabled": false,
            "fontSize": 150.0,
            "opacity": 60.0,
            "docking": "top",
            "layoutMode": "multi",
            "resetTrigger": 3
        }),
    )
    .await;
    let ev = wait_changed(&mut client, "captions").await;
    assert_eq!(ev["topic"], "settings.changed");
    assert_eq!(ev["data"]["section"], "captions");
    assert!(
        ev["data"].get("settings").is_none(),
        "settings.changed carries only the section, never values: {ev}"
    );

    // PATCH only `opacity`: every sibling must survive untouched.
    set_section(&mut client, "captions", json!({ "opacity": 80.0 })).await;
    let ev = wait_changed(&mut client, "captions").await;
    assert_eq!(ev["data"]["section"], "captions");

    let after = get_section(&mut client, "captions").await;
    assert_eq!(after["enabled"], false);
    assert_eq!(after["fontSize"], json!(150.0));
    assert_eq!(after["opacity"], json!(80.0));
    assert_eq!(after["docking"], "top");
    assert_eq!(after["layoutMode"], "multi");
    assert_eq!(after["resetTrigger"], 3);

    // An undeclared key that exists only in the PATCH never reaches storage.
    set_section(
        &mut client,
        "captions",
        json!({ "int119FutureField": "leak" }),
    )
    .await;
    let _ = wait_changed(&mut client, "captions").await;
    let after_unknown = get_section(&mut client, "captions").await;
    assert!(
        after_unknown.get("int119FutureField").is_none(),
        "unknown PATCH key must not persist: {after_unknown}"
    );

    client.close().await;
}

/// The `theme` section validates typed values: a PATCH carrying a wrong type
/// is rejected before anything is persisted and no `settings.changed` event is
/// emitted for it.
#[tokio::test]
async fn int_119_theme_invalid_patch_rejected_and_event_free() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    // Seed valid values first so the rejection must leave them intact.
    set_section(
        &mut client,
        "theme",
        json!({ "hue": 190.0, "hueDynamic": true, "dark": false }),
    )
    .await;
    let ev = wait_changed(&mut client, "theme").await;
    assert_eq!(ev["data"]["section"], "theme");

    client
        .rpc_expect_err(
            "settings.set",
            json!({ "section": "theme", "settings": { "hue": "not-a-number" } }),
            "rpc_handler_error",
        )
        .await;
    client
        .rpc_expect_err(
            "settings.set",
            json!({ "section": "theme", "settings": { "dark": 1 } }),
            "rpc_handler_error",
        )
        .await;

    let leaked = client
        .recv_frame(Duration::from_millis(300))
        .await
        .ok()
        .filter(|frame| {
            matches!(frame, WsFrame::Json(v) if v.get("type").and_then(Value::as_str) == Some("event"))
        });
    assert!(
        leaked.is_none(),
        "rejected PATCHes must not emit settings.changed: {leaked:?}"
    );

    let after = get_section(&mut client, "theme").await;
    assert_eq!(after["hue"], json!(190.0));
    assert_eq!(after["hueDynamic"], true);
    assert_eq!(after["dark"], false);

    client.close().await;
}

/// The `stage-model` catalog is typed: a descriptor with a wrong `format`
/// enum value is rejected, and a malformed (non-array) catalog likewise.
#[tokio::test]
async fn int_119_stage_model_catalog_validation_rejects_invalid_descriptors() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    let descriptor = json!({
        "id": "int119-vrm",
        "name": "Int 119 VRM Model",
        "format": "vrm",
        "source": "builtin",
        "file": "int119.vrm",
        "url": "",
    });
    set_section(
        &mut client,
        "stage-model",
        json!({ "modelId": "int119-vrm", "catalog": [descriptor.clone()] }),
    )
    .await;
    let ev = wait_changed(&mut client, "stage-model").await;
    assert_eq!(ev["data"]["section"], "stage-model");

    // Wrong enum value inside the descriptor.
    client
        .rpc_expect_err(
            "settings.set",
            json!({
                "section": "stage-model",
                "settings": { "catalog": [{ "id": "bad", "name": "bad", "format": "bogus-format", "source": "s", "file": "f", "url": "u" }] }
            }),
            "rpc_handler_error",
        )
        .await;
    // Wrong top-level shape for the catalog array.
    client
        .rpc_expect_err(
            "settings.set",
            json!({ "section": "stage-model", "settings": { "catalog": "not-an-array" } }),
            "rpc_handler_error",
        )
        .await;

    let leaked = client
        .recv_frame(Duration::from_millis(300))
        .await
        .ok()
        .filter(|frame| {
            matches!(frame, WsFrame::Json(v) if v.get("type").and_then(Value::as_str) == Some("event"))
        });
    assert!(
        leaked.is_none(),
        "rejected stage-model PATCHes must not emit settings.changed: {leaked:?}"
    );

    let after = get_section(&mut client, "stage-model").await;
    assert_eq!(after["modelId"], "int119-vrm");
    assert_eq!(after["catalog"], json!([descriptor]));

    client.close().await;
}

/// `control_strip.dispatch` keeps the `control-strip` section in sync for the
/// `stage` and `caption` actions and rejects unknown actions, while
/// `settings.changed` events arrive with the section name only.
#[tokio::test]
async fn int_119_control_strip_dispatch_syncs_sections_and_rejects_unknown_actions() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    // stage action flips stage-window.visible.
    let stage_on = client
        .rpc_expect_ok(
            "control_strip.dispatch",
            json!({ "action": "stage", "visible": true }),
        )
        .await;
    assert_eq!(stage_on["action"], "stage");
    assert_eq!(stage_on["visible"], true);
    let ev = wait_changed(&mut client, "stage-window").await;
    assert_eq!(ev["data"]["section"], "stage-window");

    let stage_window = get_section(&mut client, "stage-window").await;
    assert_eq!(stage_window["visible"], true);

    // Toggling (no explicit visible) flips the persisted value.
    let stage_toggled = client
        .rpc_expect_ok("control_strip.dispatch", json!({ "action": "stage" }))
        .await;
    assert_eq!(stage_toggled["visible"], false);
    let ev = wait_changed(&mut client, "stage-window").await;
    assert_eq!(ev["data"]["section"], "stage-window");
    let stage_window_after = get_section(&mut client, "stage-window").await;
    assert_eq!(stage_window_after["visible"], false);

    // caption action flips control-strip.captionOpen.
    let caption_on = client
        .rpc_expect_ok(
            "control_strip.dispatch",
            json!({ "action": "caption", "visible": true }),
        )
        .await;
    assert_eq!(caption_on["action"], "caption");
    assert_eq!(caption_on["visible"], true);
    let ev = wait_changed(&mut client, "control-strip").await;
    assert_eq!(ev["data"]["section"], "control-strip");
    let strip = get_section(&mut client, "control-strip").await;
    assert_eq!(strip["captionOpen"], true);

    // An unknown action is a typed error, never a silent ok.
    client
        .rpc_expect_err(
            "control_strip.dispatch",
            json!({ "action": "bogus_button" }),
            "rpc_handler_error",
        )
        .await;

    client.close().await;
}
