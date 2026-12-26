// SPDX-License-Identifier: MIT

use std::time::{SystemTime, UNIX_EPOCH};

use anima_core::settings::ThemeSettings;
use rune::{Anim, Color, Curve, Easing, El, Family, Spring, TextEdit, TextStyle, Tx, text};
use rune_kit::{
    Button, ButtonSkin, ControlSize, Field, FieldMetrics, FocusRingMetrics, Kit, PaletteSeed,
    TextArea, TextAreaMetrics, TextInput,
};

/// Shared opaque reading surfaces and semantic controls. Stage owners may layer these over
/// imagery, but reading and editing surfaces never depend on that imagery for contrast.
#[derive(Clone, Debug)]
pub struct Theme {
    pub bg: Color,
    pub surface: Color,
    pub subtle: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub danger: Color,
    pub dark: bool,
    pub reduced_motion: bool,
    pub kit: Kit,
}

impl Theme {
    pub fn new(settings: &ThemeSettings, reduced_motion: bool) -> Self {
        let millis = if settings.hue_dynamic && !reduced_motion {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64
        } else {
            0
        };
        Self::at_millis(settings, reduced_motion, millis)
    }

    /// The shell supplies time when dynamic hue is enabled; fixed/reduced palettes are stable
    /// and need neither a timer nor a clock read. The saved angle is never mutated.
    pub fn at_millis(settings: &ThemeSettings, reduced_motion: bool, millis: u64) -> Self {
        let defaults = ThemeSettings::default();
        let base_hue = if settings.hue.is_finite() {
            settings.hue
        } else {
            defaults.hue
        };
        let offset = if settings.hue_dynamic && !reduced_motion {
            (millis % 3_600_000) as f64 / 10_000.0
        } else {
            0.0
        };
        let hue = (base_hue.rem_euclid(360.0) + offset).rem_euclid(360.0) as f32;
        let multiplier = if settings.chroma_multiplier.is_finite() {
            settings.chroma_multiplier.clamp(0.0, 2.0)
        } else {
            defaults.chroma_multiplier
        } as f32;
        let dark = settings.dark;
        let hex = |s| rune::color::hex(s).expect("valid authored palette");
        let (bg, surface, subtle, text, muted) = if dark {
            (
                hex("#0e1117"),
                hex("#171b24"),
                hex("#202631"),
                hex("#edf1f7"),
                hex("#aeb7c5"),
            )
        } else {
            (
                hex("#fafbfe"),
                hex("#ffffff"),
                hex("#f0f3f9"),
                hex("#1b2330"),
                hex("#566171"),
            )
        };
        let surfaces = [bg, surface, subtle];
        // AIRI's hue-dependent chroma, mapped to sRGB before contrast correction. Zero
        // chroma deliberately remains neutral; gamut mapping preserves hue rather than clips.
        let chroma = (0.18 + hue.to_radians().cos() * 0.04) * multiplier;
        let seed = rune::color::oklch_mapped(if dark { 0.78 } else { 0.43 }, chroma, hue);
        let accent = rune_kit::legible_on_all(seed, &surfaces, 4.5);
        let on_accent = if contrast(Color::BLACK, accent) >= contrast(Color::WHITE, accent) {
            Color::BLACK
        } else {
            Color::WHITE
        };
        let mut kit = Kit::from_palette(PaletteSeed {
            bg,
            fg: text,
            accent,
        });
        let muted = rune_kit::legible_on_all(muted, &surfaces, 4.5);
        let danger = rune_kit::legible_on_all(kit.c.danger.fg, &surfaces, 4.5);
        let border = if dark { hex("#303846") } else { hex("#e5e9f0") };
        kit.c.layer_01 = surface;
        kit.c.layer_02 = subtle;
        kit.c.bg_button_neutral = subtle;
        kit.c.surface_base = surface;
        kit.c.surface_weak = subtle;
        kit.c.surface_raised = surface;
        kit.c.surface_raised_base = surface;
        kit.c.text_muted = muted;
        kit.c.text_weak = muted;
        kit.c.icon_muted = muted;
        kit.c.std_icon = muted;
        kit.c.text_accent = accent;
        kit.c.icon_accent = accent;
        kit.c.border_weak = border;
        kit.c.border_base = border;
        kit.c.border_focus = rune_kit::legible_on_all(accent, &surfaces, 3.0);
        kit.c.bg_contrast = accent;
        kit.c.text_contrast = on_accent;
        kit.c.icon_contrast = on_accent;
        kit.c.bg_icon_button_contrast = accent;
        kit.c.submit_fg = on_accent;
        kit.c.submit_icon = on_accent;
        kit.c.danger.fg = danger;
        kit.c.danger.icon = danger;
        kit.c.scrim = Color::BLACK.alpha(0.35);
        // No bundled/font-service dependency: missing named faces use Rune's system fallback.
        let ui = TextStyle::new(14.0, 400.0)
            .lh(20.0)
            .family(Family::Named("DM Sans"));
        let medium = TextStyle {
            weight: 500.0,
            ..ui
        };
        let small = TextStyle {
            size: 12.0,
            line_height: 18.0,
            ..ui
        };
        kit.ty.ui = ui;
        kit.ty.ui_medium = medium;
        kit.ty.ui_compact = ui;
        kit.ty.body = ui;
        kit.ty.body_medium = medium;
        kit.ty.small = small;
        kit.ty.small_medium = TextStyle {
            weight: 500.0,
            ..small
        };
        kit.ty.text_small = ui;
        kit.ty.text_small_medium = medium;
        kit.ty.text_xsmall = small;
        kit.ty.text_xsmall_medium = kit.ty.small_medium;
        kit.ty.mono = TextStyle::new(12.0, 400.0).lh(18.0).mono();
        kit.metrics.text_area = Some(TextAreaMetrics {
            style: ui,
            padding: 12.0,
        });
        kit.radius.sm = 8.0;
        kit.radius.md = 8.0;
        kit.radius.lg = 12.0;
        kit.radius.xl = 16.0;
        kit = kit.with_fill_fields(true);
        kit.metrics.focus_ring = Some(FocusRingMetrics {
            width: 2.0,
            offset: 2.0,
        });
        kit.metrics.field = Some(FieldMetrics {
            height: 48.0,
            large_height: 48.0,
            padding_x: 12.0,
            radius: 8.0,
            focus_width: 2.0,
            focus_offset: 2.0,
        });
        kit.elevation = kit.elevation.with_input(vec![
            rune::Shadow {
                spread: 2.0,
                color: border,
                inset: true,
                ..Default::default()
            },
            rune::Shadow {
                y: 1.0,
                blur: 2.0,
                color: Color::BLACK.alpha(if dark { 0.12 } else { 0.04 }),
                ..Default::default()
            },
        ]);
        // Token defaults (not explicit per-element curves) preserve enclosing motion scopes.
        let feedback = Curve::tween(0.2, Easing::EASE_IN_OUT);
        kit.motion.hover = Some(if reduced_motion {
            (Anim::INSTANT, Anim::INSTANT)
        } else {
            (feedback.into(), feedback.into())
        });
        kit.motion.press = kit.motion.hover;
        if reduced_motion {
            kit.motion.control = Spring::NONE;
            kit.motion.overlay = Spring::NONE;
            kit.motion.disclosure = Spring::NONE;
        }
        Self {
            bg,
            surface,
            subtle,
            border,
            text,
            muted,
            accent,
            on_accent,
            danger,
            dark,
            reduced_motion,
            kit,
        }
    }
}

fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (a.luminance(), b.luminance());
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn action<S: 'static>(
    t: &Theme,
    key: &str,
    label: &str,
    primary: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let ink = if primary { t.on_accent } else { t.text };
    let overlay = if primary { t.on_accent } else { t.text };
    Button::new(label)
        .skin(ButtonSkin {
            fill: if primary { t.accent } else { t.subtle },
            sheen: None,
            shadows: Vec::new(),
            ring: None,
            hover: overlay.alpha(0.05),
            pressed: overlay.alpha(0.08),
            ink,
            icon: ink,
            icon_hover: None,
            icon_pressed: None,
            disabled_opacity: 0.5,
        })
        .control_size(ControlSize::ExtraLarge)
        .press_on_return(true)
        .on_press(press)
        .build(&t.kit)
        .key(key)
        .min_w(48.0)
        .min_h(48.0)
        .px(16.0)
        .radius(8.0)
        .gap(8.0)
        .press_scale(if t.reduced_motion { 1.0 } else { 0.95 })
}

pub fn button(
    t: &Theme,
    key: &str,
    label: &str,
    press: impl Fn(&mut crate::State) + 'static,
) -> El {
    action(t, key, label, false, move |s, _| press(s))
}

pub fn primary(
    t: &Theme,
    key: &str,
    label: &str,
    press: impl Fn(&mut crate::State) + 'static,
) -> El {
    action(t, key, label, true, move |s, _| press(s))
}

/// A normal shared button with access to native picker/focus effects.
pub fn tx_button(
    t: &Theme,
    key: &str,
    label: &str,
    press: impl Fn(&mut crate::State, &mut Tx) + 'static,
) -> El {
    action(t, key, label, false, press)
}

fn input<S: 'static>(
    label: &str,
    value: &TextEdit,
    edit: fn(&mut S) -> &mut TextEdit,
) -> TextInput {
    TextInput::new(value).label(label).width(None).on_edit(edit)
}

fn document<S: 'static>(
    label: &str,
    value: &TextEdit,
    edit: fn(&mut S) -> &mut TextEdit,
) -> TextArea {
    TextArea::new(value)
        .label(label)
        .width(None)
        .auto_grow(4, 6)
        .return_inserts_newline(true)
        .on_edit(edit)
}

/// A bounded multiline document editor, not a submit-on-Return chat composer.
pub fn area(
    t: &Theme,
    key: &str,
    label: &str,
    value: &TextEdit,
    edit: fn(&mut crate::State) -> &mut TextEdit,
) -> El {
    labelled(t, key, label, document(label, value, edit).build(&t.kit))
}

fn labelled(t: &Theme, key: &str, label: &str, control: El) -> El {
    Field::new()
        .label(label)
        .control(control.key(key))
        .build(&t.kit)
        .key(format!("{key}-field"))
        .gap(16.0)
}

pub fn field(
    t: &Theme,
    key: &str,
    label: &str,
    value: &TextEdit,
    edit: fn(&mut crate::State) -> &mut TextEdit,
) -> El {
    labelled(t, key, label, input(label, value, edit).build(&t.kit))
}

/// A compact ID editor. Single-line inputs silently join pasted or composed
/// lines, which could turn an invalid ID into a different, valid selection.
pub(crate) fn id_field(
    t: &Theme,
    key: &str,
    label: &str,
    value: &TextEdit,
    edit: fn(&mut crate::State) -> &mut TextEdit,
) -> El {
    let control = TextArea::new(value)
        .label(label)
        .width(None)
        .auto_grow(1, 2)
        .return_inserts_newline(false)
        .indent_with_tab(false)
        .on_edit(edit)
        .build(&t.kit)
        .min_h(48.0);
    labelled(t, key, label, control)
}

/// Change is delivered with the edited value already applied, so a pending search can be
/// invalidated immediately rather than when an asynchronous search happens to finish.
pub fn field_changed(
    t: &Theme,
    key: &str,
    label: &str,
    value: &TextEdit,
    edit: fn(&mut crate::State) -> &mut TextEdit,
    changed: impl Fn(&mut crate::State, &mut Tx) + 'static,
) -> El {
    labelled(
        t,
        key,
        label,
        input(label, value, edit).on_change(changed).build(&t.kit),
    )
}

pub fn title(t: &Theme, value: &str) -> El {
    text(value)
        .font(
            TextStyle::new(20.0, 600.0)
                .lh(28.0)
                .family(Family::Named("Nunito")),
        )
        .color(t.text)
        .wrap()
        .role("heading")
        .level(1)
}

pub fn hint(t: &Theme, value: &str) -> El {
    text(value).font(t.kit.ty.small).color(t.muted).wrap()
}

pub fn back(t: &Theme) -> El {
    button(t, "back", "Back", |s| s.back())
}

/// Selection state for the active item of a tab, swatch or step group: assistive technology
/// reads the element as selected, so the choice is not conveyed by colour alone.
pub trait Selected {
    fn selected(self, on: bool) -> Self;
}

impl Selected for El {
    fn selected(self, on: bool) -> Self {
        self.a11y_selected(on)
    }
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use rune::{Cx, Env, Key, KeyEvent, Runtime, col};

    #[derive(Default)]
    struct Controls {
        edit: TextEdit,
        presses: usize,
        changes: Vec<String>,
        disabled: bool,
        reduced: bool,
        instant_hover: bool,
        dark: bool,
    }

    fn controls(s: &Controls, cx: &mut Cx<Controls>) -> El {
        cx.reduced_motion(s.reduced);
        let t = Theme::new(
            &ThemeSettings {
                dark: s.dark,
                ..Default::default()
            },
            s.reduced,
        );
        let root = col().padding(8.0).gap(16.0).w_full();
        let root = if s.instant_hover {
            root.hover_motion_within(Anim::INSTANT, Anim::INSTANT)
        } else {
            root
        };
        root.child(
            action(&t, "save", "Save changes", true, |s: &mut Controls, _| {
                s.presses += 1
            })
            .disabled(s.disabled),
        )
        .child(labelled(
            &t,
            "name",
            "Display name",
            input("Display name", &s.edit, |s: &mut Controls| &mut s.edit)
                .on_change(|s: &mut Controls, _| s.changes.push(s.edit.text.to_string()))
                .build(&t.kit),
        ))
        .child(hint(&t, "Your companion uses this name."))
    }

    #[test]
    fn keyboard_activation_edits_and_disabled_controls_obey_native_semantics() {
        let mut rt = Runtime::new(
            Controls::default(),
            controls,
            (360.0, 320.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        rt.key(KeyEvent::from(Key::Tab));
        rt.frame(0.016);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("save") && e.focused)
        );
        rt.key(KeyEvent::from(Key::Enter));
        rt.frame(0.016);
        assert_eq!(
            rt.state.presses, 1,
            "focused Enter must activate exactly once"
        );
        rt.key(KeyEvent::from(Key::Text(" ".into())));
        rt.frame(0.016);
        assert_eq!(
            rt.state.presses, 2,
            "Space must activate the focused button, not enter text"
        );
        rt.click("name");
        rt.key(KeyEvent::from(Key::Text("Airi".into())));
        rt.frame(0.016);
        assert_eq!(rt.state.edit.text.as_str(), "Airi");
        assert_eq!(rt.state.changes.last().map(String::as_str), Some("Airi"));
        rt.update(|s, _| s.disabled = true);
        rt.frame(0.016);
        rt.click("save");
        rt.key(KeyEvent::from(Key::Enter));
        rt.frame(0.016);
        assert_eq!(rt.state.presses, 2, "disabled controls must never dispatch");
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("save") && !e.focusable)
        );
    }

    #[test]
    fn document_area_inserts_newlines_without_submitting_or_losing_text() {
        fn documents(s: &Controls, _: &mut Cx<Controls>) -> El {
            let t = Theme::new(&ThemeSettings::default(), true);
            col().padding(8.0).w_full().child(labelled(
                &t,
                "body",
                "Journal entry",
                document("Journal entry", &s.edit, |s: &mut Controls| &mut s.edit).build(&t.kit),
            ))
        }
        let mut rt = Runtime::new(
            Controls::default(),
            documents,
            (360.0, 320.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.click("body");
        for key in [
            Key::Text("First paragraph".into()),
            Key::Enter,
            Key::Text("Second paragraph".into()),
        ] {
            rt.key(KeyEvent::from(key));
            rt.frame(0.016);
        }
        assert_eq!(
            rt.state.edit.text.as_str(),
            "First paragraph\nSecond paragraph"
        );
        let elements = rt.elements();
        let body = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("body"))
            .unwrap();
        assert!(
            body.rect[3] >= 4.0 * 18.0,
            "document editors must expose several readable lines"
        );
    }

    #[test]
    fn enclosing_motion_scope_overrides_default_button_feedback() {
        let t = Theme::new(
            &ThemeSettings {
                dark: false,
                ..Default::default()
            },
            false,
        );
        let expected = rune_kit::over(t.on_accent.alpha(0.05), t.accent);
        let fill_of = |rt: &rune::Runtime<Controls>| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("save"))
                .unwrap()
                .effective_fill
                .unwrap()
        };
        for instant_hover in [false, true] {
            let mut rt = Runtime::new(
                Controls {
                    instant_hover,
                    ..Default::default()
                },
                controls,
                (360.0, 320.0),
                Env::new(false, 1.0),
            );
            rt.frame(0.0);
            rt.settle_all();
            rt.frame(0.0);
            let (x, y) = rt.find("save").unwrap();
            rt.pointer_move(x, y);
            rt.frame(0.016);
            let first = fill_of(&rt);
            let error = |c: Color| {
                (c.r - expected.r).abs() + (c.g - expected.g).abs() + (c.b - expected.b).abs()
            };
            if instant_hover {
                assert!(
                    error(first) < 0.0001,
                    "enclosing instant feedback must land on the hovered surface at once"
                );
            } else {
                assert!(
                    error(first) > 0.0001,
                    "ordinary feedback should animate rather than snap"
                );
                for _ in 0..20 {
                    rt.frame(0.016);
                }
                assert!(
                    error(fill_of(&rt)) < 0.0001,
                    "the animated hover settles on the hovered surface"
                );
            }
        }
    }

    #[test]
    fn reduced_and_disabled_buttons_never_scale_but_normal_buttons_give_feedback() {
        for (reduced, disabled) in [(false, false), (true, false), (false, true)] {
            let mut rt = Runtime::new(
                Controls {
                    reduced,
                    disabled,
                    ..Default::default()
                },
                controls,
                (360.0, 320.0),
                Env::new(false, 1.0),
            );
            rt.frame(0.0);
            rt.settle_all();
            rt.frame(0.0);
            let (x, y) = rt.find("save").unwrap();
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            rt.frame(0.016);
            if reduced || disabled {
                rt.settle_all();
                rt.frame(0.0);
                let scale = rt.presented_pose("save").unwrap().scale();
                assert!(
                    (scale - 1.0).abs() < 0.001,
                    "unavailable/reduced buttons must stay still"
                );
            } else {
                // The press spring takes a few frames: it must move visibly at
                // once and land exactly on the authored factor once settled.
                let first = rt.presented_pose("save").unwrap().scale();
                assert!(
                    first < 1.0 && first > 0.95,
                    "a press must start shrinking at once, got {first}"
                );
                for _ in 0..20 {
                    rt.frame(0.016);
                }
                let scale = rt.presented_pose("save").unwrap().scale();
                assert!(
                    (scale - 0.95).abs() < 0.001,
                    "normal buttons must give visible press feedback, got {scale}"
                );
            }
            assert_eq!(rt.state.presses, 0, "press-down alone must not activate");
        }
    }

    #[test]
    fn real_control_surfaces_follow_theme_and_touch_targets() {
        for dark in [false, true] {
            let t = Theme::new(
                &ThemeSettings {
                    dark,
                    ..Default::default()
                },
                false,
            );
            let mut rt = Runtime::new(
                Controls {
                    dark,
                    ..Default::default()
                },
                controls,
                (360.0, 320.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            rt.settle_all();
            rt.frame(0.0);
            let elements = rt.elements();
            let save = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("save"))
                .unwrap();
            assert!(save.rect[2] >= 48.0 && save.rect[3] >= 48.0);
            assert_eq!(save.fill, t.accent);
            let label = elements
                .iter()
                .find(|e| e.path == format!("{}/label", save.path))
                .unwrap();
            assert!(contrast(label.text_color.unwrap(), save.fill) >= 4.5);
            let name = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("name"))
                .unwrap();
            assert!(name.rect[3] >= 48.0);
            assert_eq!(name.fill, t.bg);
        }
    }
}
