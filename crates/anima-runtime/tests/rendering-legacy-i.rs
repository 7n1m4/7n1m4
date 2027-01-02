// SPDX-License-Identifier: MIT

//! Runtime ownership of the stage/rendering settings sections: malformed stored
//! JSON fails closed without overwriting it, typed maps and catalogs round-trip
//! with unknown extensions preserved.

use anima_core::settings::{
    GeneralSettings, PositionScale, PositioningSettings, SettingsSection, StageModelSettings,
    StageWindowSettings,
};
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime};
use serde_json::{json, Value};
use tempfile::TempDir;

fn profile() -> (TempDir, ProfilePaths) {
    let directory = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(directory.path()).unwrap();
    (directory, paths)
}

async fn open(paths: &ProfilePaths) -> Runtime {
    let paths = paths.clone();
    tokio::task::spawn_blocking(move || Runtime::open(paths))
        .await
        .unwrap()
        .unwrap()
}

fn seed(paths: &ProfilePaths, key: &str, value: &str) {
    let connection = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
    connection
        .execute(
            "insert into settings (key, value, updated_at) values (?1, ?2, 0)
             on conflict(key) do update set value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![key, value],
        )
        .unwrap();
}

fn raw(paths: &ProfilePaths, key: &str) -> Option<String> {
    rusqlite::Connection::open(paths.data.join("airi.sqlite"))
        .unwrap()
        .query_row("select value from settings where key = ?1", [key], |row| {
            row.get(0)
        })
        .ok()
}

fn stored(paths: &ProfilePaths, key: &str) -> Value {
    serde_json::from_str(&raw(paths, key).expect("persisted section")).unwrap()
}

#[tokio::test]
async fn stage_sections_fail_closed_on_wrong_types_and_leave_storage_unchanged() {
    for (key, broken) in [
        (
            StageWindowSettings::KEY,
            r#"{"visible":"true","extra":"keep-window"}"#,
        ),
        (
            PositioningSettings::KEY,
            r#"{"models":"not-a-map","extra":"keep-positioning"}"#,
        ),
        (
            StageModelSettings::KEY,
            r#"{"modelId":"vrm-1","catalog":"nope"}"#,
        ),
    ] {
        let (_directory, paths) = profile();
        let runtime = open(&paths).await;
        let handle = runtime.handle();
        seed(&paths, key, broken);
        let read = match key {
            StageWindowSettings::KEY => handle.settings::<StageWindowSettings>().await.err(),
            PositioningSettings::KEY => handle.settings::<PositioningSettings>().await.err(),
            _ => handle.settings::<StageModelSettings>().await.err(),
        };
        assert!(
            matches!(read, Some(SettingsError::Storage)),
            "{key}: {read:?}"
        );
        assert_eq!(raw(&paths, key).as_deref(), Some(broken), "{key}");

        // A typed update also fails closed: the malformed section is never
        // overwritten and a valid sibling section survives on the typed surface.
        let sibling = if key == StageWindowSettings::KEY {
            (
                PositioningSettings::KEY,
                r#"{"models":{"a":{"x":1.0,"y":2.0,"scale":3.0}},"extra":"keep-positioning"}"#,
            )
        } else {
            (
                StageWindowSettings::KEY,
                r#"{"visible":false,"extra":"keep-window"}"#,
            )
        };
        seed(&paths, sibling.0, sibling.1);
        let update = match key {
            StageWindowSettings::KEY => handle
                .update::<StageWindowSettings>(|s| s.visible = true)
                .await
                .map(|_| ()),
            PositioningSettings::KEY => handle
                .update::<PositioningSettings>(|s| {
                    s.models.insert("z".into(), PositionScale::default());
                })
                .await
                .map(|_| ()),
            _ => handle
                .update::<StageModelSettings>(|s| s.model_id = "vrm-2".into())
                .await
                .map(|_| ()),
        };
        assert!(matches!(update, Err(SettingsError::Storage)), "{key}");
        assert_eq!(raw(&paths, key).as_deref(), Some(broken), "{key}");
        assert_eq!(raw(&paths, sibling.0).as_deref(), Some(sibling.1), "{key}");
        if key == StageWindowSettings::KEY {
            let positioning = handle.settings::<PositioningSettings>().await.unwrap();
            assert_eq!(
                positioning.models.get("a"),
                Some(&PositionScale {
                    x: 1.0,
                    y: 2.0,
                    scale: 3.0
                }),
                "{key}"
            );
        } else {
            let window = handle.settings::<StageWindowSettings>().await.unwrap();
            assert!(!window.visible, "{key}");
        }
        runtime.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn stage_typed_sections_preserve_maps_catalogs_defaults_and_unknown_extensions() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    // A valid two-entry positioning map loads with both placements and keeps
    // an unknown sibling field across the typed write.
    seed(
        &paths,
        PositioningSettings::KEY,
        r#"{"models":{},"extra":"keep-positioning"}"#,
    );
    handle
        .update::<PositioningSettings>(|positioning| {
            positioning
                .models
                .insert("a".into(), PositionScale::default());
            positioning
                .models
                .insert("b".into(), PositionScale::default());
        })
        .await
        .unwrap();
    let positioning = handle.settings::<PositioningSettings>().await.unwrap();
    assert_eq!(positioning.models.len(), 2);
    assert_eq!(
        stored(&paths, PositioningSettings::KEY)["extra"],
        "keep-positioning"
    );

    // A valid catalog list of two descriptors is preserved with its length.
    handle
        .update::<StageModelSettings>(|models| {
            models.model_id = "vrm-1".into();
            models.catalog = vec![
                serde_json::from_value(json!({
                    "id": "a", "name": "A", "format": "vrm", "source": "file",
                    "file": "/models/a.vrm", "url": ""
                }))
                .unwrap(),
                serde_json::from_value(json!({
                    "id": "b", "name": "B", "format": "vrm", "source": "file",
                    "file": "/models/b.vrm", "url": ""
                }))
                .unwrap(),
            ];
        })
        .await
        .unwrap();
    let models = handle.settings::<StageModelSettings>().await.unwrap();
    assert_eq!(models.model_id, "vrm-1");
    assert_eq!(models.catalog.len(), 2);

    // A seeded placement keeps unknown nested keys across a typed edit.
    seed(
        &paths,
        PositioningSettings::KEY,
        r#"{"models":{"a":{"x":1.0,"y":2.0,"scale":3.0,"note":"keep"}}}"#,
    );
    handle
        .update::<PositioningSettings>(|positioning| {
            positioning.models.insert(
                "a".into(),
                PositionScale {
                    x: 5.0,
                    y: -3.0,
                    scale: 2.0,
                },
            );
        })
        .await
        .unwrap();
    let saved = stored(&paths, PositioningSettings::KEY);
    assert_eq!(saved["models"]["a"]["x"], 5.0);
    assert_eq!(saved["models"]["a"]["y"], -3.0);
    assert_eq!(saved["models"]["a"]["scale"], 2.0);
    assert_eq!(saved["models"]["a"]["note"], "keep");

    // An explicit null is not a placement and fails closed.
    seed(&paths, PositioningSettings::KEY, r#"{"models":null}"#);
    assert!(matches!(
        handle.settings::<PositioningSettings>().await,
        Err(SettingsError::Storage)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn stage_numeric_settings_retain_finite_values_and_reject_invalid_types() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    let handle = runtime.handle();

    // The runtime stores finite out-of-range numbers verbatim; range clamping
    // is the native renderer's responsibility, not an editor rewrite.
    handle
        .update::<PositioningSettings>(|positioning| {
            positioning.models.insert(
                "hero".into(),
                PositionScale {
                    x: 200_000.0,
                    y: -200_000.0,
                    scale: 99.0,
                },
            );
        })
        .await
        .unwrap();
    let saved = stored(&paths, PositioningSettings::KEY);
    assert_eq!(saved["models"]["hero"]["x"], 200_000.0);
    assert_eq!(saved["models"]["hero"]["y"], -200_000.0);
    assert_eq!(saved["models"]["hero"]["scale"], 99.0);

    // Zero values stay numeric, not strings.
    handle
        .update::<PositioningSettings>(|positioning| {
            positioning.models.get_mut("hero").unwrap().scale = 0.0;
        })
        .await
        .unwrap();
    let saved = stored(&paths, PositioningSettings::KEY);
    assert_eq!(saved["models"]["hero"]["scale"], 0.0);
    assert!(saved["models"]["hero"]["scale"].is_number());

    // Wrong typed shapes fail closed and leave the persisted value untouched.
    assert!(serde_json::from_value::<PositionScale>(json!({"scale": "big"})).is_err());
    let original = raw(&paths, PositioningSettings::KEY).unwrap();
    let error = handle
        .update::<PositioningSettings>(|positioning| {
            positioning.models.get_mut("hero").unwrap().scale = f64::INFINITY;
        })
        .await
        .unwrap_err();
    assert!(matches!(error, SettingsError::Invalid));
    assert_eq!(
        raw(&paths, PositioningSettings::KEY).as_deref(),
        Some(original.as_str())
    );

    // An unparseable numeric text is not mistaken for a saved value.
    seed(&paths, PositioningSettings::KEY, r#"{"models":{"a":{"x":"-"}}}"#);
    assert!(matches!(
        handle.settings::<PositioningSettings>().await,
        Err(SettingsError::Storage)
    ));
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn general_preferences_edit_persists_and_reloads_across_restart() {
    let (_directory, paths) = profile();
    let runtime = open(&paths).await;
    runtime
        .handle()
        .update::<GeneralSettings>(|general| general.language = "ja".into())
        .await
        .unwrap();
    runtime.shutdown().await.unwrap();
    drop(runtime);
    let reopened = open(&paths).await;
    let general = reopened
        .handle()
        .settings::<GeneralSettings>()
        .await
        .unwrap();
    assert_eq!(general.language, "ja");
    reopened.shutdown().await.unwrap();
}
