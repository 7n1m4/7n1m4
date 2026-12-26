// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{State, test_app, test_app_with_runtime, theme::Theme};
use anima_core::settings::{SettingsSection, ThemeSettings};
use anima_runtime::{
    ProfilePaths, Runtime as Profile,
    integrations::{McpEdit, SecretUpdate},
};
use rune::{Color, ElementInfo, Env, Runtime};

fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (a.luminance(), b.luminance());
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn chroma(c: Color) -> f32 {
    let c = c.to_oklab();
    c[1].hypot(c[2])
}

fn hue(c: Color) -> f32 {
    let c = c.to_oklab();
    c[2].atan2(c[1]).to_degrees().rem_euclid(360.0)
}

fn hue_distance(a: f32, b: f32) -> f32 {
    let d = (a - b).abs().rem_euclid(360.0);
    d.min(360.0 - d)
}

/// Gamut mapping and contrast correction can shift a saturated accent a few
/// degrees in OKLab. Less saturated, in-gamut accents should be precise.
const HUE_TOLERANCE: f32 = 10.0;

#[test]
fn text_actions_and_focus_remain_legible_across_the_custom_palette() {
    for dark in [false, true] {
        for hue in [0.0, 10.0, 60.0, 120.0, 180.0, 220.44, 300.0] {
            for chroma_multiplier in [0.0, 0.5, 1.0, 2.0] {
                let t = Theme::at_millis(
                    &ThemeSettings {
                        hue,
                        chroma_multiplier,
                        dark,
                        ..Default::default()
                    },
                    false,
                    0,
                );
                assert_eq!(t.dark, dark);
                assert_eq!(t.kit.dark, dark);
                assert_eq!(t.kit.c.bg_base, t.bg);
                for surface in [t.bg, t.surface, t.subtle] {
                    assert!(contrast(t.text, surface) >= 7.0, "body copy: {dark}/{hue}");
                    assert!(
                        contrast(t.muted, surface) >= 4.49,
                        "help copy: {dark}/{hue}"
                    );
                    assert!(contrast(t.accent, surface) >= 4.49, "links: {dark}/{hue}");
                    assert!(contrast(t.danger, surface) >= 4.49, "error: {dark}/{hue}");
                    assert!(contrast(t.kit.c.border_focus, surface) >= 3.0);
                    assert_eq!(
                        surface.a, 1.0,
                        "reading surfaces must not leak stage imagery"
                    );
                }
                assert!(
                    contrast(t.on_accent, t.accent) >= 4.5,
                    "primary action label"
                );
                for c in [t.accent, t.text, t.muted, t.danger] {
                    assert_eq!(c.a, 1.0);
                    assert!(
                        [c.r, c.g, c.b]
                            .into_iter()
                            .all(|v| v.is_finite() && (0.0..=1.0).contains(&v))
                    );
                }
            }
        }
    }
}

#[test]
fn settings_select_real_light_and_dark_reading_surfaces() {
    let settings: ThemeSettings = serde_json::from_str("{}").unwrap();
    let dark = Theme::at_millis(&settings, false, 0);
    let light_settings: ThemeSettings =
        serde_json::from_str(r#"{"dark":false,"chromaMultiplier":0.5}"#).unwrap();
    let light = Theme::at_millis(&light_settings, false, 0);
    for (raw, expected) in [(r#"{"dark":true}"#, &dark), (r#"{"dark":false}"#, &light)] {
        let supplied = serde_json::from_str(raw).unwrap();
        let palette = Theme::at_millis(&supplied, false, 0);
        assert_eq!(palette.bg, expected.bg);
        assert_eq!(palette.text, expected.text);
        assert_eq!(
            palette.dark,
            palette.bg.luminance() < palette.text.luminance()
        );
    }
    assert_ne!(light.bg, dark.bg);
    assert!(dark.bg.luminance() < dark.surface.luminance());
    assert!(dark.surface.luminance() < dark.muted.luminance());
    assert!(dark.bg.luminance() < 0.02);
    assert!(light.bg.luminance() > 0.85);
    assert!(light.text.luminance() < 0.05);
    assert!(hue_distance(hue(dark.accent), 220.44) < HUE_TOLERANCE);
    assert!(hue_distance(hue(light.accent), 220.44) < HUE_TOLERANCE);
    assert!(!settings.hue_dynamic);
    assert!(chroma(light.accent) < chroma(dark.accent));
}

#[test]
fn hue_wraps_and_zero_chroma_removes_color_without_losing_contrast() {
    for dark in [false, true] {
        let make = |hue, chroma_multiplier| {
            Theme::at_millis(
                &ThemeSettings {
                    hue,
                    chroma_multiplier,
                    dark,
                    ..Default::default()
                },
                false,
                0,
            )
        };
        for (a, b) in [
            (-10.0, 350.0),
            (370.0, 10.0),
            (720.0, 0.0),
            (400.0, 40.0),
            (-40.0, 320.0),
        ] {
            let accent = make(a, 1.0).accent;
            assert_eq!(accent, make(b, 1.0).accent);
            assert!(hue_distance(hue(accent), b as f32) < HUE_TOLERANCE);
        }
        let gray = make(220.44, 0.0).accent;
        assert!((gray.r - gray.g).abs() < 0.00001 && (gray.g - gray.b).abs() < 0.00001);
        assert_eq!(gray, make(10.0, 0.0).accent);
        assert_eq!(gray, make(0.0, 0.0).accent);
        assert_eq!(gray, make(0.0, -5.0).accent);
        let saturated = make(0.0, 1000.0);
        assert_eq!(saturated.accent, make(0.0, 2.0).accent);
        assert!(chroma(saturated.accent) > chroma(make(0.0, 0.25).accent));
        assert!(contrast(saturated.on_accent, saturated.accent) >= 4.5);
        assert!(chroma(make(220.44, 0.5).accent) < chroma(make(220.44, 1.0).accent));
        assert!(hue_distance(hue(make(10.0, 1.0).accent), 10.0) < HUE_TOLERANCE);
    }
}

#[test]
fn parsed_hues_drive_opaque_distinct_accents_until_vibrancy_reaches_zero() {
    let parsed = |raw| {
        let settings = serde_json::from_str(raw).unwrap();
        Theme::at_millis(&settings, false, 0).accent
    };
    for (raw, requested) in [(r#"{"hue":220.44}"#, 220.44), (r#"{"hue":10.0}"#, 10.0)] {
        let accent = parsed(raw);
        assert!(hue_distance(hue(accent), requested) < HUE_TOLERANCE);
        let softer = Theme::at_millis(
            &ThemeSettings {
                hue: f64::from(requested),
                chroma_multiplier: 0.2,
                ..Default::default()
            },
            false,
            0,
        )
        .accent;
        assert!(hue_distance(hue(softer), requested) < 1.0);
        assert!(chroma(softer) < chroma(accent));
    }
    let gray = parsed(r#"{"hue":220.44,"chromaMultiplier":0.0}"#);
    assert!(chroma(gray) < 0.00001);
    let [red, green, blue] = [r#"{"hue":0}"#, r#"{"hue":120}"#, r#"{"hue":240}"#].map(parsed);
    for (a, b) in [(red, green), (green, blue), (blue, red)] {
        assert_eq!(a.a, 1.0);
        assert_ne!(a, b);
        assert!(hue_distance(hue(a), hue(b)) > 90.0);
    }
}

#[test]
fn dynamic_hue_uses_supplied_time_and_reduced_motion_freezes_it() {
    let settings = ThemeSettings {
        hue: 220.44,
        hue_dynamic: true,
        ..Default::default()
    };
    let first = Theme::at_millis(&settings, false, 0);
    let later = Theme::at_millis(&settings, false, 450_000);
    assert_eq!(
        later.accent,
        Theme::at_millis(&settings, false, 450_000).accent
    );
    let shifted = ThemeSettings {
        hue: 265.44,
        ..Default::default()
    };
    assert_eq!(later.accent, Theme::at_millis(&shifted, false, 0).accent);
    assert!(hue_distance(hue(later.accent), 265.44) < HUE_TOLERANCE);
    assert!(hue_distance(hue(first.accent), hue(later.accent)) > 40.0);
    assert_eq!(
        later.accent,
        Theme::at_millis(&settings, false, 4_050_000).accent
    );
    assert_eq!(
        first.accent,
        Theme::at_millis(&settings, true, 450_000).accent
    );
    let fixed = ThemeSettings {
        hue_dynamic: false,
        ..settings
    };
    assert_eq!(
        first.accent,
        Theme::at_millis(&fixed, false, u64::MAX).accent
    );
}

#[test]
fn invalid_numeric_settings_repair_only_the_invalid_color_component() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let supplied = ThemeSettings {
            hue: bad,
            dark: false,
            ..Default::default()
        };
        let t = Theme::at_millis(&supplied, false, 0);
        assert!(!t.dark);
        assert!(
            hue_distance(hue(t.accent), 220.44) < HUE_TOLERANCE,
            "non-finite hue must use the established fresh hue"
        );
        let repaired = Theme::at_millis(
            &ThemeSettings {
                hue: ThemeSettings::default().hue,
                ..supplied.clone()
            },
            false,
            0,
        );
        assert_eq!(t.accent, repaired.accent);
        let gray = Theme::at_millis(
            &ThemeSettings {
                chroma_multiplier: 0.0,
                ..supplied
            },
            false,
            0,
        );
        assert!(!gray.dark);
        assert!((gray.accent.r - gray.accent.g).abs() < 0.00001);
        assert!((gray.accent.g - gray.accent.b).abs() < 0.00001);
        let invalid_chroma = ThemeSettings {
            hue: 10.0,
            chroma_multiplier: bad,
            dark: false,
            ..Default::default()
        };
        let repaired_chroma = Theme::at_millis(
            &ThemeSettings {
                chroma_multiplier: 1.0,
                ..invalid_chroma.clone()
            },
            false,
            0,
        );
        assert_eq!(
            Theme::at_millis(&invalid_chroma, false, 0).accent,
            repaired_chroma.accent
        );
    }
    let at = |chroma_multiplier| {
        Theme::at_millis(
            &ThemeSettings {
                chroma_multiplier,
                ..Default::default()
            },
            false,
            0,
        )
        .accent
    };
    assert_eq!(at(-1.0), at(0.0));
    assert_eq!(at(50.0), at(2.0));
}

const SIZE: (f32, f32) = (1040.0, 1800.0);

fn visible<'a>(nodes: &'a [ElementInfo], key: &str) -> &'a ElementInfo {
    let node = nodes
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}"));
    assert!(
        node.visible[2] > 0.0 && node.visible[3] > 0.0 && node.opacity * node.layer_opacity > 0.0,
        "hidden {key}"
    );
    node
}

fn until(rt: &mut Runtime<State>, ready: impl Fn(&[ElementInfo]) -> bool) -> Vec<ElementInfo> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        rt.frame(1.0 / 60.0);
        let nodes = rt.elements();
        if ready(&nodes) {
            return nodes;
        }
        assert!(
            Instant::now() < deadline,
            "the updated palette or service state did not appear"
        );
        std::thread::yield_now();
    }
}

#[test]
fn appearance_renders_stored_polarity_and_neutral_repaired_seed() {
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut default_paint = None;
    for (raw, dark, neutral) in [
        ("{}", true, false),
        (
            r#"{"hue":220.44,"hueDynamic":false,"chromaMultiplier":1.0,"dark":true}"#,
            true,
            false,
        ),
        (
            r#"{"hue":"blue","hueDynamic":"yes","chromaMultiplier":null,"dark":42}"#,
            true,
            false,
        ),
        (r#"{"dark":false}"#, false, false),
        (
            r#"{"hue":220.44,"chromaMultiplier":1.0,"dark":false}"#,
            false,
            false,
        ),
        (
            r#"{"hue":"not-a-number","chromaMultiplier":0.0,"dark":false}"#,
            false,
            true,
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(directory.path()).unwrap();
        let profile = Profile::open(paths.clone()).unwrap();
        executor
            .block_on(profile.handle().skip_onboarding())
            .unwrap();
        executor.block_on(profile.shutdown()).unwrap();
        drop(profile);
        rusqlite::Connection::open(paths.data.join("airi.sqlite"))
            .unwrap()
            .execute(
                "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, 0)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                rusqlite::params![ThemeSettings::KEY, raw],
            )
            .unwrap();
        let mut rt = test_app_with_runtime("settings", SIZE, Profile::open(paths).unwrap())
            .headless_runtime_with_on_ready(SIZE, Env::new(!dark, 1.0));
        rt.frame(0.0);
        // Make a primary action available even if an invalid theme row blocks the palette editor.
        rt.click("general-reduce-motion");
        let nodes = rt.elements();
        let canvas = visible(&nodes, "settings-page").effective_fill.unwrap();
        let foreground = visible(&nodes, "settings-title").text_color.unwrap();
        let surface = visible(&nodes, "general-preferences")
            .effective_fill
            .unwrap();
        let muted = visible(&nodes, "general-locale").text_color.unwrap();
        let save = visible(&nodes, "general-save");
        assert!(!save.disabled);
        let accent = save.effective_fill.unwrap();
        let label_path = format!("{}/label", save.path);
        let label = nodes
            .iter()
            .find(|e| !e.exiting && e.path == label_path)
            .unwrap();
        let expected = Theme::at_millis(
            &ThemeSettings {
                dark,
                chroma_multiplier: if neutral { 0.0 } else { 1.0 },
                ..Default::default()
            },
            true,
            0,
        );
        for (paint, token) in [
            (canvas, expected.bg),
            (foreground, expected.text),
            (surface, expected.surface),
            (muted, expected.muted),
            (accent, expected.accent),
        ] {
            assert_eq!(paint, token);
            assert_eq!(paint.a, 1.0);
        }
        assert!(surface.luminance() > canvas.luminance());
        assert_eq!(canvas.luminance() < 0.02, dark);
        assert_eq!(canvas.luminance() > 0.85, !dark);
        assert!(contrast(foreground, canvas) >= 7.0);
        assert!(contrast(muted, surface) >= 4.5);
        assert!(contrast(muted, surface) < contrast(foreground, surface));
        assert_eq!(label.text_color, Some(expected.on_accent));
        assert!(contrast(label.text_color.unwrap(), accent) >= 4.5);
        if neutral {
            assert!(chroma(accent) < 0.00001);
        } else {
            assert!(hue_distance(hue(accent), 220.44) < HUE_TOLERANCE);
        }
        let paint = (canvas, surface, foreground, muted, accent);
        let baseline = default_paint.get_or_insert(paint);
        if dark {
            assert_eq!(
                paint, *baseline,
                "omitting a palette must render the explicit defaults"
            );
        } else {
            assert_ne!(canvas, baseline.0);
            assert_ne!(foreground, baseline.2);
        }
    }
}

#[test]
fn live_appearance_reacts_to_each_independent_preference() {
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut rt =
        test_app("appearance", SIZE).headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    rt.frame(0.0);
    let handle = rt.state.runtime_handle().unwrap();
    let mut show = |hue, hue_dynamic, chroma_multiplier, dark| {
        let settings = ThemeSettings {
            hue,
            hue_dynamic,
            chroma_multiplier,
            dark,
        };
        let expected = Theme::at_millis(&settings, false, 0);
        let angle = format!("Hue: {hue:.2}°");
        let vibrancy = format!("Vibrancy: {chroma_multiplier:.2}");
        executor
            .block_on(handle.update::<ThemeSettings>(move |s| *s = settings))
            .unwrap();
        let nodes = until(&mut rt, |nodes| {
            let manual = visible(nodes, "appearance-hue");
            manual.label.as_deref() == Some(angle.as_str())
                && manual.disabled == hue_dynamic
                && visible(nodes, "appearance-chroma").label.as_deref() == Some(vibrancy.as_str())
                && visible(nodes, "appearance-page").effective_fill == Some(expected.bg)
        });
        assert!(!visible(&nodes, "appearance-chroma").disabled);
        assert_eq!(
            visible(&nodes, "appearance-dark").label.as_deref(),
            Some(if dark {
                "Dark mode · On"
            } else {
                "Dark mode · Off"
            })
        );
        assert_eq!(
            visible(&nodes, "appearance-dynamic").label.as_deref(),
            Some(if hue_dynamic {
                "Dynamic hue · On"
            } else {
                "Dynamic hue · Off"
            })
        );
        assert_eq!(
            visible(&nodes, "settings-title").text_color,
            Some(expected.text)
        );
        let save = visible(&nodes, "appearance-save");
        assert!(save.disabled, "an incoming palette is not a local edit");
        if !hue_dynamic {
            assert_eq!(save.fill, expected.accent);
        }
        (visible(&nodes, "appearance-page").fill, save.fill)
    };
    for (hue, other, stronger) in [(10.0, 20.0, 2.0), (220.44, 221.44, 1.25)] {
        let original = show(hue, false, 1.0, true);
        assert_ne!(show(other, false, 1.0, true).1, original.1);
        assert_eq!(show(hue, false, 1.0, true), original);
        show(hue, true, 1.0, true);
        assert_eq!(show(hue, false, 1.0, true), original);
        // Gamut mapping can cap the accent first; the slider must still reflect the saved multiplier.
        show(hue, false, stronger, true);
        assert_eq!(show(hue, false, 1.0, true), original);
        assert_ne!(show(hue, false, 1.0, false).0, original.0);
        assert_eq!(show(hue, false, 1.0, true), original);
    }
}

#[test]
fn service_status_uses_the_active_secondary_ink_on_raised_and_canvas_surfaces() {
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for dark in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
        let handle = profile.handle();
        let settings = executor.block_on(async {
            handle.skip_onboarding().await.unwrap();
            handle
                .save_mcp(McpEdit {
                    name: "example".into(),
                    enabled: true,
                    command: SecretUpdate::Set("not-started".into()),
                    ..McpEdit::default()
                })
                .await
                .unwrap();
            handle
                .update::<ThemeSettings>(move |settings| settings.dark = dark)
                .await
                .unwrap()
        });
        let expected = Theme::at_millis(&settings, true, 0);
        let mut rt = test_app_with_runtime("integrations", SIZE, profile)
            .headless_runtime_with_on_ready(SIZE, Env::new(!dark, 1.0));
        let nodes = until(&mut rt, |nodes| {
            nodes
                .iter()
                .any(|e| e.key.as_deref() == Some("mcp-peer-example"))
        });
        let card = visible(&nodes, "mcp-peer-example");
        let stopped = nodes
            .iter()
            .find(|e| {
                e.path.starts_with(&card.path)
                    && e.text.as_deref() == Some("Stopped · Available to start")
            })
            .unwrap();
        assert!(stopped.visible[2] > 0.0 && stopped.visible[3] > 0.0);
        assert_eq!(card.effective_fill, Some(expected.surface));
        assert_eq!(stopped.text_color, Some(expected.muted));
        assert!(contrast(stopped.text_color.unwrap(), card.effective_fill.unwrap()) >= 4.5);
        rt.click("integrations-discord");
        let nodes = until(&mut rt, |nodes| {
            nodes
                .iter()
                .any(|e| e.key.as_deref() == Some("discord-unavailable"))
        });
        let unavailable = visible(&nodes, "discord-unavailable");
        let canvas = visible(&nodes, "integrations-page").effective_fill.unwrap();
        assert!(
            unavailable
                .text
                .as_deref()
                .unwrap()
                .contains("not available")
        );
        assert_eq!(canvas, expected.bg);
        assert_eq!(unavailable.text_color, Some(expected.muted));
        assert!(contrast(unavailable.text_color.unwrap(), canvas) >= 4.5);
    }
}
