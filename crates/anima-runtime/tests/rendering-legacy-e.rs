// SPDX-License-Identifier: MIT

//! Package runtime-stage behavior: cue channel separation and actor routing,
//! caption/display settings, active-card fail-closed selection and tachie
//! portrait descriptor storage without reading the manifest.

use anima_core::acting::CueParser;
use anima_core::settings::{CaptionsSettings, CardsSettings};
use anima_runtime::display::strip_markers;
use anima_runtime::{ProfilePaths, Runtime};
use anima_types::CueKind;
use serde_json::json;

fn runtime() -> (tempfile::TempDir, Runtime) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    (dir, Runtime::open(paths).unwrap())
}

fn cues(marker: &str) -> Vec<anima_core::acting::ActCue> {
    CueParser::default().feed(&format!("<|ACT:{marker}|>"), false)
}

#[test]
fn emotion_motion_and_vfx_markers_parse_to_distinct_channels() {
    let emotion = cues(r#"{"emotion":"happy","intensity":0.5}"#);
    let motion = cues(r#"{"motion":"wave","intensity":0.5}"#);
    let vfx = cues(r#"{"vfx":"sparkle","intensity":0.5}"#);
    assert_eq!(emotion[0].kind, CueKind::Emotion);
    assert_eq!(emotion[0].tag, "happy");
    assert_eq!(motion[0].kind, CueKind::Motion);
    assert_eq!(motion[0].tag, "wave");
    assert_eq!(vfx[0].kind, CueKind::Vfx);
    assert_eq!(vfx[0].tag, "sparkle");
    assert_ne!(vfx[0].kind, CueKind::Emotion);
    assert_ne!(vfx[0].kind, CueKind::Motion);
    assert_eq!(vfx[0].intensity, 0.5);
}

#[test]
fn malformed_payload_does_not_block_the_next_valid_vfx_cue() {
    let all = cues(r#"{"motion":42,"emotion":true}"#);
    assert!(all.is_empty());
    let valid = cues(r#"{"vfx":"sparkle","intensity":0.8}"#);
    assert_eq!(valid.len(), 1);
    assert_eq!(valid[0].kind, CueKind::Vfx);
    assert_eq!(valid[0].tag, "sparkle");
    assert_eq!(valid[0].intensity, 0.8);
    let broken = CueParser::default().feed("<|ACT:vfx=|><|ACT:vfx=glow|>", false);
    assert_eq!(broken.len(), 1);
    assert_eq!(broken[0].tag, "glow");
}

#[test]
fn unknown_cue_kind_has_no_render_channel_and_aura_routes_to_vfx() {
    let unknown = cues(r#"{"pose":"lean"}"#);
    assert!(unknown.is_empty());
    let aura = cues(r#"{"aura":"halo"}"#);
    assert_eq!(aura.len(), 1);
    assert_eq!(aura[0].kind, CueKind::Vfx);
    assert_eq!(aura[0].tag, "halo");
}

#[test]
fn actor_scoped_cues_carry_the_acting_actor_and_explicit_actor_wins() {
    let mut parser = CueParser::default();
    assert!(parser.feed("<|ACTOR:pet-1|>", false).is_empty());
    let scoped = parser.feed(r#"<|ACT:{"motion":"wave"}|>"#, false);
    assert_eq!(scoped.len(), 1);
    assert_eq!(scoped[0].actor_id, "pet-1");
    assert_eq!(scoped[0].kind, CueKind::Motion);
    let other = cues(r#"{"emotion":"happy","actor":"other"}"#);
    assert_eq!(other[0].actor_id, "other");
    assert_eq!(other[0].kind, CueKind::Emotion);
}

#[tokio::test]
async fn caption_docking_none_round_trips_and_markers_never_reach_display_text() {
    let (_dir, runtime) = runtime();
    let handle = runtime.handle();
    let captions = handle
        .update::<CaptionsSettings>(|captions| {
            captions.docking = "none".into();
            captions.font_size = 125.0;
        })
        .await
        .unwrap();
    assert_eq!(captions.docking, "none");
    assert_eq!(captions.font_size, 125.0);
    assert_eq!(
        strip_markers("Hello <|ACT:emotion=happy|>world <|ACTOR:pet-1|>"),
        "Hello world "
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn empty_or_unknown_active_card_fails_closed_without_model_selection() {
    let (_dir, runtime) = runtime();
    let handle = runtime.handle();
    let card = handle
        .create_card(
            "Kira",
            json!({"spec": "chara_card_v2", "data": {"name": "Kira"}}).to_string(),
        )
        .await
        .unwrap();
    assert_eq!(
        handle
            .settings::<CardsSettings>()
            .await
            .unwrap()
            .active_card_id,
        ""
    );
    handle
        .update::<CardsSettings>(|cards| cards.active_card_id = "missing-card".into())
        .await
        .unwrap();
    let active = handle
        .settings::<CardsSettings>()
        .await
        .unwrap()
        .active_card_id;
    assert_eq!(active, "missing-card");
    assert!(handle.card(&active).await.unwrap().is_none());
    let card_id = card.id.clone();
    handle
        .update::<CardsSettings>(move |cards| cards.active_card_id = card_id.clone())
        .await
        .unwrap();
    assert!(handle
        .card(
            &handle
                .settings::<CardsSettings>()
                .await
                .unwrap()
                .active_card_id
        )
        .await
        .unwrap()
        .is_some());
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn tachie_portrait_descriptor_stores_the_manifest_path_without_reading_it() {
    let (_dir, runtime) = runtime();
    let handle = runtime.handle();
    let card = handle
        .create_card(
            "Portrait",
            json!({"spec": "chara_card_v2", "data": {"name": "Portrait"}}).to_string(),
        )
        .await
        .unwrap();
    let missing = "/private fixture/never-opened-portrait.json";
    let saved = handle
        .set_card_model(&card.id, "tachie", missing)
        .await
        .unwrap();
    let document: serde_json::Value = serde_json::from_str(&saved.document).unwrap();
    let mut mirrors = 0;
    for pointer in ["/extensions/airi", "/data/extensions/airi"] {
        let Some(airi) = document.pointer(pointer) else {
            continue;
        };
        mirrors += 1;
        assert_eq!(airi["tachie"], json!({"source": "file", "file": missing}));
    }
    assert!(mirrors >= 1);
    runtime.shutdown().await.unwrap();
}
