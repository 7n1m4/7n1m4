// SPDX-License-Identifier: MIT

use anima_core::settings::{
    Live2dSettings, MmdSettings, PositionScale, PositioningSettings, SettingsSection,
    SpineSettings, StageModelSettings, StageWindowSettings,
};
use anima_runtime::settings::render_options::RenderSection;
use anima_runtime::settings::SettingsError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_store::{Database, SettingsRepo};
use serde_json::{json, Value};

fn profile() -> (tempfile::TempDir, Runtime, SettingsRepo) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    let runtime = Runtime::open(paths.clone()).unwrap();
    let repo = SettingsRepo::new(Database::open(&paths.data.join("airi.sqlite")).unwrap());
    (dir, runtime, repo)
}

fn raw(repo: &SettingsRepo, key: &str) -> (Value, i64) {
    repo.get_with_updated_at(key).unwrap().unwrap()
}

#[tokio::test]
async fn invalid_flags_and_summaries_reject_even_a_previously_valid_draft() {
    let (_dir, runtime, repo) = profile();
    let handle = runtime.handle();
    let before = handle.render_options().await.unwrap();
    let rows = [
        (
            RenderSection::Spine,
            SpineSettings::KEY,
            json!({"idleAnimationEnabled":"yes"}),
        ),
        (
            RenderSection::Mmd,
            MmdSettings::KEY,
            json!({"mmdIdleAnimationEnabled":1}),
        ),
        (
            RenderSection::Live2d,
            Live2dSettings::KEY,
            json!({"live2dShadowEnabled":"yes"}),
        ),
        (
            RenderSection::StageWindow,
            StageWindowSettings::KEY,
            json!({"visible":"true"}),
        ),
        (
            RenderSection::Positioning,
            PositioningSettings::KEY,
            json!({"models":"not-a-map"}),
        ),
        (
            RenderSection::StageModel,
            StageModelSettings::KEY,
            json!({"modelId":"vrm-1", "catalog":"nope"}),
        ),
    ];
    for (_, key, row) in &rows {
        repo.set(key, row).unwrap();
    }
    let stored = rows.each_ref().map(|(_, key, _)| raw(&repo, key));
    let invalid = handle.render_options().await.unwrap();
    assert_eq!(invalid.placements, 0);
    assert_eq!(invalid.known_models, 0);
    assert!(invalid.model_id.is_empty());
    let mut edit = before.clone();
    edit.spine.render_scale = 2.0;
    edit.mmd.mmd_render_scale = 2.0;
    edit.live2d.live2d_follow_speed = 0.25;
    edit.visible = false;
    for (section, _, _) in &rows {
        assert!(!invalid.valid(*section));
        for base in [&before, &invalid] {
            assert!(matches!(
                handle
                    .save_render_options(*section, base.clone(), edit.clone())
                    .await,
                Err(SettingsError::Invalid)
            ));
        }
    }
    assert_eq!(rows.each_ref().map(|(_, key, _)| raw(&repo, key)), stored);
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn damaged_placement_never_becomes_a_replacement_default_or_blocks_another_renderer() {
    let (_dir, runtime, repo) = profile();
    let handle = runtime.handle();
    repo.set(Live2dSettings::KEY, &json!({})).unwrap();
    let before = handle.render_options().await.unwrap();
    for row in [
        json!({"scalePos":42}),
        json!({"scalePos":{"x":{"private":"private-value"}}}),
        json!({"renderScale":[1,2]}),
        json!([]),
    ] {
        repo.set(SpineSettings::KEY, &row).unwrap();
        let stored = raw(&repo, SpineSettings::KEY);
        let mut edit = handle.render_options().await.unwrap();
        assert!(!edit.valid(RenderSection::Spine));
        assert_eq!(edit.spine.scale_pos, PositionScale::default());
        assert!(!format!("{edit:?}").contains("private-value"));
        assert!(matches!(
            handle.renderer_for_stage::<SpineSettings>().await,
            Err(SettingsError::Invalid)
        ));
        assert!(matches!(
            handle
                .save_render_options(RenderSection::Spine, before.clone(), before.clone())
                .await,
            Err(SettingsError::Invalid)
        ));
        let current = edit.clone();
        edit.live2d.live2d_shadow_enabled = !current.live2d.live2d_shadow_enabled;
        let saved = handle
            .save_render_options(RenderSection::Live2d, current, edit)
            .await
            .unwrap();
        assert_eq!(
            raw(&repo, Live2dSettings::KEY).0,
            json!({
                "live2dShadowEnabled":saved.live2d.live2d_shadow_enabled
            })
        );
        assert_eq!(raw(&repo, SpineSettings::KEY), stored);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_future_placement_identifier_cannot_be_rounded_by_a_renderer_edit() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ProfilePaths::preview(dir.path()).unwrap();
    let path = paths.data.join("airi.sqlite");
    let runtime = Runtime::open(paths).unwrap();
    let handle = runtime.handle();
    let before = handle.render_options().await.unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    let row = r#"{"renderScale":2,"scalePos":{"plugin":[{"uid":18446744073709551617}]}}"#;
    db.execute(
        "INSERT OR REPLACE INTO settings (key, value, updated_at) VALUES (?1, ?2, 1)",
        (SpineSettings::KEY, row),
    )
    .unwrap();
    assert!(!handle
        .render_options()
        .await
        .unwrap()
        .valid(RenderSection::Spine));
    let mut edited = before.clone();
    edited.spine.scale_pos.x = 5.0;
    assert!(matches!(
        handle
            .save_render_options(RenderSection::Spine, before, edited)
            .await,
        Err(SettingsError::Invalid)
    ));
    let stored: String = db
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [SpineSettings::KEY],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, row);
    assert_eq!(
        handle
            .renderer_for_stage::<SpineSettings>()
            .await
            .unwrap()
            .render_scale,
        2.0
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn spine_save_completes_missing_or_null_placement_but_never_invents_an_idle_flag() {
    let (_dir, runtime, repo) = profile();
    let handle = runtime.handle();
    for mut row in [
        json!({"renderScale":1.0, "scalePos":{"x":0.0,"y":0.0,"scale":1.0}}),
        json!({"idleAnimationEnabled":true,"extra":"keep"}),
        json!({"idleAnimationEnabled":false,"scalePos":null,"extra":"keep"}),
    ] {
        repo.set(SpineSettings::KEY, &row).unwrap();
        let loaded = handle.render_options().await.unwrap();
        assert!(loaded.valid(RenderSection::Spine));
        assert_eq!(raw(&repo, SpineSettings::KEY).0, row);
        handle
            .save_render_options(RenderSection::Spine, loaded.clone(), loaded)
            .await
            .unwrap();
        row["scalePos"] = json!({"x":0.0, "y":0.0, "scale":1.0});
        assert_eq!(raw(&repo, SpineSettings::KEY).0, row);
    }
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn numeric_recovery_reaches_playback_but_repairs_only_the_saved_section() {
    let (_dir, runtime, repo) = profile();
    let handle = runtime.handle();
    // JSON storage encodes a non-finite floating-point setting as null.
    let spine = json!({
        "renderScale":f64::INFINITY, "mixDuration":"abc", "maxFps":999999,
        "scalePos":{"x":200000,"y":-200000,"scale":99,"note":"keep"},
        "nested":{"renderScale":100,"private":"profile-only"}
    });
    repo.set(SpineSettings::KEY, &spine).unwrap();
    repo.set(
        Live2dSettings::KEY,
        &json!({"live2dMaxFps":-5, "extra":"keep"}),
    )
    .unwrap();
    repo.set(MmdSettings::KEY, &json!({"mmdRenderScale":9.0, "extra":42}))
        .unwrap();
    let before = handle.render_options().await.unwrap();
    let playback = handle.renderer_for_stage::<SpineSettings>().await.unwrap();
    assert_eq!(playback.render_scale, 1.0);
    assert_eq!(playback.mix_duration, 0.2);
    assert_eq!(playback.max_fps, 100_000);
    assert_eq!(
        playback.scale_pos,
        PositionScale {
            x: 100_000.0,
            y: -100_000.0,
            scale: 8.0
        }
    );
    assert_eq!(before.spine, playback);
    assert!(!format!("{before:?}").contains("profile-only"));
    assert_eq!(raw(&repo, SpineSettings::KEY).0, spine);
    assert_eq!(
        handle
            .renderer_for_stage::<Live2dSettings>()
            .await
            .unwrap()
            .live2d_max_fps,
        0
    );
    assert_eq!(
        handle
            .renderer_for_stage::<MmdSettings>()
            .await
            .unwrap()
            .mmd_render_scale,
        4.0
    );
    let mut edit = before.clone();
    edit.spine.render_scale = f64::INFINITY;
    handle
        .save_render_options(RenderSection::Spine, before.clone(), edit)
        .await
        .unwrap();
    assert_eq!(
        raw(&repo, SpineSettings::KEY).0,
        json!({
            "renderScale":1.0, "mixDuration":0.2, "maxFps":100000,
            "scalePos":{"x":100000.0,"y":-100000.0,"scale":8.0,"note":"keep"},
            "nested":{"renderScale":100,"private":"profile-only"}
        })
    );
    assert_eq!(raw(&repo, Live2dSettings::KEY).0["live2dMaxFps"], -5);
    handle
        .save_render_options(RenderSection::Live2d, before.clone(), before.clone())
        .await
        .unwrap();
    assert_eq!(
        raw(&repo, Live2dSettings::KEY).0,
        json!({"live2dMaxFps":0, "extra":"keep"})
    );
    assert_eq!(raw(&repo, MmdSettings::KEY).0["mmdRenderScale"], 9.0);
    handle
        .save_render_options(RenderSection::Mmd, before.clone(), before)
        .await
        .unwrap();
    assert_eq!(
        raw(&repo, MmdSettings::KEY).0,
        json!({"mmdRenderScale":4.0, "extra":42})
    );
    runtime.shutdown().await.unwrap();
}

#[tokio::test]
async fn overlapping_axes_and_visibility_conflict_while_distinct_edits_and_extensions_survive() {
    let (_dir, runtime, repo) = profile();
    let handle = runtime.handle();
    repo.set(
        SpineSettings::KEY,
        &json!({"scalePos":{"x":1.0,"note":{"future":2}}}),
    )
    .unwrap();
    repo.set(StageWindowSettings::KEY, &json!({"visible":true,"extra":1}))
        .unwrap();
    let before = handle.render_options().await.unwrap();
    let mut first = before.clone();
    first.spine.scale_pos.x = 2.0;
    first.visible = false;
    let saved = handle
        .save_render_options(RenderSection::Spine, before.clone(), first)
        .await
        .unwrap();
    assert!(!saved.visible);
    assert_eq!(
        raw(&repo, StageWindowSettings::KEY).0,
        json!({"visible":true,"extra":1})
    );
    let mut second = before.clone();
    second.spine.scale_pos.y = -4.0;
    let merged = handle
        .save_render_options(RenderSection::Spine, before.clone(), second)
        .await
        .unwrap();
    assert_eq!(
        merged.spine.scale_pos,
        PositionScale {
            x: 2.0,
            y: -4.0,
            scale: 1.0
        }
    );
    let mut stale = before.clone();
    stale.spine.scale_pos.x = 3.0;
    assert!(matches!(
        handle
            .save_render_options(RenderSection::Spine, before.clone(), stale)
            .await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(
        raw(&repo, SpineSettings::KEY).0,
        json!({
            "scalePos":{"x":2.0,"y":-4.0,"note":{"future":2}}
        })
    );
    handle
        .update::<StageWindowSettings>(|row| row.visible = false)
        .await
        .unwrap();
    assert!(matches!(
        handle
            .save_render_options(RenderSection::StageWindow, before, saved)
            .await,
        Err(SettingsError::Invalid)
    ));
    assert_eq!(
        raw(&repo, StageWindowSettings::KEY).0,
        json!({"visible":false,"extra":1})
    );
    runtime.shutdown().await.unwrap();
}
