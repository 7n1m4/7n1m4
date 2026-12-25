// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::theme::Theme;
use anima_core::settings::ThemeSettings;
use rune::Color;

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

/// `legible_on_all` moves a seed toward black or white to reach contrast on every
/// surface, which shifts the rendered hue a few degrees in OKLab. The palette
/// still tracks the requested hue; it is not an exact round-trip.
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
        for (a, b) in [(-10.0, 350.0), (370.0, 10.0), (720.0, 0.0)] {
            let make = |hue| {
                Theme::at_millis(
                    &ThemeSettings {
                        hue,
                        dark,
                        ..Default::default()
                    },
                    false,
                    0,
                )
            };
            assert_eq!(make(a).accent, make(b).accent);
            assert!(hue_distance(hue(make(a).accent), b as f32) < HUE_TOLERANCE);
        }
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
        let gray = make(220.44, 0.0).accent;
        assert!((gray.r - gray.g).abs() < 0.00001 && (gray.g - gray.b).abs() < 0.00001);
        assert_eq!(gray, make(10.0, 0.0).accent);
        assert!(chroma(make(220.44, 0.5).accent) < chroma(make(220.44, 1.0).accent));
        assert!(hue_distance(hue(make(10.0, 1.0).accent), 10.0) < HUE_TOLERANCE);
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
    eprintln!(
        "PROBE first={} later={} chroma_first={} chroma_later={}",
        hue(first.accent),
        hue(later.accent),
        chroma(first.accent),
        chroma(later.accent)
    );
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
