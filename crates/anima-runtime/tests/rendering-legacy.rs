// SPDX-License-Identifier: MIT

//! Rendering-adjacent runtime behavior: typed stage settings, catalog
//! descriptors, control-strip/caption configuration and acting cues.

use anima_core::acting::CueParser;
use anima_core::settings::{
    CaptionsSettings, ControlStripSettings, PositioningSettings, SettingsSection,
    StageModelSettings, StageWindowSettings,
};
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_types::{CatalogDescriptor, CatalogFormat, CueKind};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use tempfile::TempDir;

fn profile() -> (TempDir, ProfilePaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    (dir, paths)
}

fn open(paths: &ProfilePaths) -> Runtime {
    Runtime::open(paths.clone()).unwrap()
}

fn seed(paths: &ProfilePaths, key: &str, value: Value) {
    // Opening the store runs its migrations, so seeding works both before and
    // after the first `Runtime::open`.
    let database = anima_store::Database::open(&paths.data.join("airi.sqlite")).unwrap();
    anima_store::SettingsRepo::new(database)
        .set(key, &value)
        .unwrap();
}

fn raw(paths: &ProfilePaths, key: &str) -> Option<String> {
    rusqlite::Connection::open(paths.data.join("airi.sqlite"))
        .unwrap()
        .query_row("select value from settings where key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()
        .unwrap()
}

fn stored(paths: &ProfilePaths, key: &str) -> Value {
    serde_json::from_str(&raw(paths, key).expect("persisted section")).unwrap()
}

#[tokio::test]
async fn stage_sections_round_trip_and_preserve_unknown_keys() {
    let (_dir, paths) = profile();
    let runtime = open(&paths);
    let handle = runtime.handle();
    for (key, value) in [
        (
            StageModelSettings::KEY,
            json!({"modelId": "vrm-1", "extra": "keep-stage"}),
        ),
        (
            PositioningSettings::KEY,
            json!({"extra": "keep-positioning"}),
        ),
        (
            StageWindowSettings::KEY,
            json!({"visible": true, "extra": "keep-window"}),
        ),
    ] {
        seed(&paths, key, value);
    }
    handle
        .update::<StageModelSettings>(|s| s.model_id = "vrm-2".into())
        .await
        .unwrap();
    handle.update::<PositioningSettings>(|_| {}).await.unwrap();
    handle
        .update::<StageWindowSettings>(|s| s.visible = true)
        .await
        .unwrap();

    assert_eq!(stored(&paths, StageModelSettings::KEY)["modelId"], "vrm-2");
    assert_eq!(
        stored(&paths, StageModelSettings::KEY)["extra"],
        "keep-stage"
    );
    assert_eq!(
        stored(&paths, PositioningSettings::KEY)["extra"],
        "keep-positioning"
    );
    assert_eq!(stored(&paths, StageWindowSettings::KEY)["visible"], true);
    assert_eq!(
        stored(&paths, StageWindowSettings::KEY)["extra"],
        "keep-window"
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn wrong_type_present_value_fails_closed_without_writing() {
    let (_dir, paths) = profile();
    let runtime = open(&paths);
    let handle = runtime.handle();
    seed(&paths, StageWindowSettings::KEY, json!({"visible": "oops"}));
    let window = raw(&paths, StageWindowSettings::KEY).unwrap();
    assert!(matches!(
        handle.settings::<StageWindowSettings>().await,
        Err(SettingsError::Storage)
    ));
    assert!(matches!(
        handle.update::<StageWindowSettings>(|_| {}).await,
        Err(SettingsError::Storage)
    ));
    assert_eq!(raw(&paths, StageWindowSettings::KEY), Some(window));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_second_save_keeps_the_first_write_and_blocks_the_second() {
    let (_dir, paths) = profile();
    let runtime = open(&paths);
    let handle = runtime.handle();
    seed(&paths, StageWindowSettings::KEY, json!({"visible": "oops"}));
    handle
        .update::<StageModelSettings>(|s| s.model_id = "vrm-1".into())
        .await
        .unwrap();
    assert!(matches!(
        handle
            .update::<StageWindowSettings>(|s| s.visible = false)
            .await,
        Err(SettingsError::Storage)
    ));
    assert_eq!(stored(&paths, StageModelSettings::KEY)["modelId"], "vrm-1");
    assert_eq!(stored(&paths, StageWindowSettings::KEY)["visible"], "oops");
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn editing_two_sections_preserves_unknown_nested_siblings() {
    let (_dir, paths) = profile();
    let runtime = open(&paths);
    let handle = runtime.handle();
    seed(
        &paths,
        PositioningSettings::KEY,
        json!({
            "models": {"hero": {"x": 1.0}},
            "customPositioning": {"nested": {"deep": "keep-deep-positioning"}}
        }),
    );
    seed(
        &paths,
        StageWindowSettings::KEY,
        json!({
            "visible": true,
            "customWindow": {"nested": {"deep": "keep-deep-window"}}
        }),
    );
    handle
        .update::<StageWindowSettings>(|s| s.visible = false)
        .await
        .unwrap();
    handle
        .update::<PositioningSettings>(|s| s.models.clear())
        .await
        .unwrap();
    let positioning = stored(&paths, PositioningSettings::KEY);
    let window = stored(&paths, StageWindowSettings::KEY);
    assert_eq!(window["visible"], false);
    assert_eq!(window["customWindow"]["nested"]["deep"], "keep-deep-window");
    assert!(positioning["models"]
        .as_object()
        .unwrap()
        .is_empty());
    assert_eq!(
        positioning["customPositioning"]["nested"]["deep"],
        "keep-deep-positioning"
    );
    runtime.shutdown().await.unwrap();
}

#[test]
fn display_model_catalog_descriptors_preserve_vrm_and_inochi2d_entries() {
    let entries: Vec<CatalogDescriptor> = serde_json::from_value(json!([
        {"id": "model-1", "name": "Alpha", "format": "vrm", "source": "preset", "file": "alpha.vrm", "url": "https://example.invalid/alpha.vrm"},
        {"id": "model-2", "name": "Beta", "format": "inochi2d", "source": "daemon", "file": "beta.inp", "url": "https://example.invalid/beta"}
    ])).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].format, CatalogFormat::Vrm);
    assert_eq!(entries[1].format, CatalogFormat::Inochi2d);
    assert_eq!(entries[0].file, "alpha.vrm");
    assert_eq!(entries[1].url, "https://example.invalid/beta");
    assert!(serde_json::from_value::<CatalogDescriptor>(json!({
        "id": "bad", "name": "MissingUrl", "format": "vrm", "source": "preset", "file": "bad.vrm"
    }))
    .is_err());
}

#[test]
fn emotion_and_motion_cues_parse_without_inventing_duration() {
    let mut parser = CueParser::default();
    let cues = parser.feed(
        "<|ACT:emotion=\"happy\",intensity=\"0.800000011920929\",duration_ms=\"3000\"|>\
         <|ACT:motion=\"wave\",intensity=\"0.6\"|>",
        false,
    );
    assert_eq!(cues.len(), 2);
    assert_eq!(cues[0].kind, CueKind::Emotion);
    assert_eq!(cues[0].tag, "happy");
    assert_eq!(cues[0].duration_ms, Some(3000));
    assert!((cues[0].intensity - 0.800000011920929_f32).abs() < 1e-6);
    assert_eq!(cues[1].kind, CueKind::Motion);
    assert_eq!(cues[1].tag, "wave");
    assert_eq!(cues[1].duration_ms, None);
}

#[test]
fn malformed_or_unrelated_cues_do_not_block_the_next_valid_cue() {
    let mut parser = CueParser::default();
    let first = parser.feed("<|ACT:emotion=\"happy\",intensity=\"1\"|>", false);
    assert_eq!(first.single_tag(), "happy");
    assert!(parser
        .feed("<|MOOD:sad|><|ACT:emotion=7|>", false)
        .is_empty());
    let second = parser.feed(
        "<|ACT:emotion=\"sad\",intensity=\"0.5\",duration_ms=\"1000\"|>",
        false,
    );
    assert_eq!(second.single_tag(), "sad");
    assert_eq!(second[0].duration_ms, Some(1000));
}

trait SingleTag {
    fn single_tag(&self) -> &str;
}
impl SingleTag for Vec<anima_core::acting::ActCue> {
    fn single_tag(&self) -> &str {
        assert_eq!(self.len(), 1);
        &self[0].tag
    }
}

#[tokio::test]
async fn caption_and_control_strip_settings_round_trip_and_reject_malformed_shapes() {
    let (_dir, paths) = profile();
    let runtime = open(&paths);
    let handle = runtime.handle();
    let captions = handle
        .update::<CaptionsSettings>(|s| {
            s.enabled = true;
            s.docking = "bottom".into();
            s.font_size = 120.0;
        })
        .await
        .unwrap();
    assert!(captions.enabled);
    assert_eq!(captions.docking, "bottom");
    let strip = handle
        .update::<ControlStripSettings>(|s| {
            s.collapsed = false;
            s.docked_edge = anima_core::settings::ControlStripDockedEdge::Right;
            s.enabled_buttons.insert("caption".into(), true);
            s.enabled_buttons.insert("stage".into(), true);
            s.enabled_buttons.insert("chat".into(), true);
        })
        .await
        .unwrap();
    assert!(!strip.collapsed);
    let buttons = anima_core::settings::default_control_strip_buttons();
    let ids: Vec<&str> = buttons.iter().map(|button| button.id.as_str()).collect();
    assert_eq!(
        &ids[..6],
        [
            "chat",
            "actor-characters",
            "mic",
            "stage",
            "stage-atmosphere",
            "caption"
        ]
    );
    runtime.shutdown().await.unwrap();

    let (_dir2, paths2) = profile();
    seed(
        &paths2,
        CaptionsSettings::KEY,
        json!({"docking": "sideways", "fontSize": "big"}),
    );
    seed(
        &paths2,
        ControlStripSettings::KEY,
        json!({"buttons": "garbage"}),
    );
    let reopened = open(&paths2);
    assert!(matches!(
        reopened.handle().settings::<CaptionsSettings>().await,
        Err(SettingsError::Invalid)
    ));
    assert!(matches!(
        reopened.handle().settings::<ControlStripSettings>().await,
        Err(SettingsError::Storage)
    ));
    reopened.shutdown().await.unwrap();
}

#[tokio::test]
async fn stage_model_capabilities_and_vfx_mappings_survive_settings_update() {
    let (_dir, paths) = profile();
    let runtime = open(&paths);
    let handle = runtime.handle();
    seed(
        &paths,
        StageModelSettings::KEY,
        json!({
            "modelId": "test-model",
            "catalog": [{
                "id": "test-model", "name": "Test", "format": "vrm", "source": "file", "file": "/model.vrm", "url": "",
                "expressionCapabilities": [
                    {"rawKey": "happy", "label": "Happy", "usable": true},
                    {"rawKey": "angry", "label": "Angry", "usable": false}
                ],
                "motionCapabilities": [{"rawKey": "wave", "label": "Wave", "usable": true}],
                "vfxMappings": {"fire": ["angry"], "electric": ["spark"]}
            }]
        }),
    );
    handle
        .update::<StageModelSettings>(|s| s.model_id = "test-model".into())
        .await
        .unwrap();
    let stored = stored(&paths, StageModelSettings::KEY);
    let catalog = stored["catalog"].as_array().unwrap();
    assert_eq!(catalog[0]["expressionCapabilities"][0]["usable"], true);
    assert_eq!(catalog[0]["motionCapabilities"][0]["label"], "Wave");
    assert_eq!(catalog[0]["vfxMappings"]["fire"], json!(["angry"]));
    runtime.shutdown().await.unwrap();
}
