// SPDX-License-Identifier: MIT

use anima_core::settings::ThemeSettings;
use anima_runtime::RuntimeHandle;
use rune::{El, LineCap, ScrollSpec, Shape, canvas, col, el, row};
use rune_kit::Slider;

use super::header;
use crate::theme::Selected;
use crate::{Screen, State, theme};

#[derive(Default)]
pub(super) struct ThemeEditor {
    baseline: Option<ThemeSettings>,
    draft: ThemeSettings,
    pub(super) saving: bool,
    saved: bool,
    error: Option<&'static str>,
    touched: u8,
}

const HUE: u8 = 1;
const DYNAMIC: u8 = 2;
const CHROMA: u8 = 4;
const DARK: u8 = 8;

impl ThemeEditor {
    pub(super) fn dirty(&self) -> bool {
        self.touched != 0
    }

    pub(super) fn save_failed(&self) -> bool {
        self.error.is_some()
    }

    pub(super) fn read_unavailable(&self) -> bool {
        self.baseline.is_none()
    }

    fn editable(&self) -> bool {
        !self.read_unavailable() && !self.saving
    }

    pub(super) fn unavailable(&mut self) {
        // A recovered display palette isn't a baseline for a write. Preserve
        // touched fields so Retry can rebase them on a valid snapshot.
        self.baseline = None;
        self.saved = false;
    }

    pub(super) fn loaded(&mut self, settings: ThemeSettings) {
        if self.saving || self.baseline.as_ref() == Some(&settings) {
            return;
        }
        let edits = self.patch();
        self.draft = settings.clone();
        self.baseline = Some(settings);
        self.saved = false;
        if let Some(edits) = edits {
            edits.apply(&mut self.draft);
        } else {
            self.error = None;
        }
    }

    fn change(&mut self, fields: u8, change: impl FnOnce(&mut ThemeSettings)) {
        if !self.editable() {
            return;
        }
        change(&mut self.draft);
        // Intent matters even if a selected swatch or a reset already matches
        // this preview: a different window could have changed the stored hue.
        self.touched |= fields;
        self.saved = false;
        self.error = None;
    }

    fn swatch(&mut self, hue: f64) {
        self.change(HUE | DYNAMIC, |theme| {
            theme.hue = hue;
            theme.hue_dynamic = false;
        });
    }

    fn reset_palette(&mut self) {
        self.change(HUE | DYNAMIC | CHROMA, |theme| {
            let defaults = ThemeSettings::default();
            theme.hue = defaults.hue;
            theme.hue_dynamic = defaults.hue_dynamic;
            theme.chroma_multiplier = defaults.chroma_multiplier;
        });
    }

    fn patch(&self) -> Option<ThemePatch> {
        self.dirty().then(|| ThemePatch {
            hue: (self.touched & HUE != 0).then_some(self.draft.hue),
            dynamic: (self.touched & DYNAMIC != 0).then_some(self.draft.hue_dynamic),
            chroma: (self.touched & CHROMA != 0).then_some(self.draft.chroma_multiplier),
            dark: (self.touched & DARK != 0).then_some(self.draft.dark),
        })
    }

    fn committed(&mut self, value: ThemeSettings) {
        self.draft = value.clone();
        self.baseline = Some(value);
        self.saving = false;
        self.saved = true;
        self.touched = 0;
        self.error = None;
    }
}

struct ThemePatch {
    hue: Option<f64>,
    dynamic: Option<bool>,
    chroma: Option<f64>,
    dark: Option<bool>,
}

impl ThemePatch {
    fn apply(self, theme: &mut ThemeSettings) {
        if let Some(value) = self.hue {
            theme.hue = value;
        }
        if let Some(value) = self.dynamic {
            theme.hue_dynamic = value;
        }
        if let Some(value) = self.chroma {
            theme.chroma_multiplier = value;
        }
        if let Some(value) = self.dark {
            theme.dark = value;
        }
    }
}

async fn persist_theme(
    handle: RuntimeHandle,
    patch: ThemePatch,
) -> Result<ThemeSettings, anima_runtime::settings::SettingsError> {
    handle
        .update::<ThemeSettings>(move |theme| patch.apply(theme))
        .await
}

pub(crate) fn active_theme(s: &State) -> &ThemeSettings {
    let editor = &s.settings.theme;
    if s.screen == Screen::Appearance && editor.baseline.is_some() {
        &editor.draft
    } else {
        &s.theme_settings
    }
}

fn edit_theme(s: &mut State, fields: u8, change: impl FnOnce(&mut ThemeSettings)) {
    s.settings.theme.change(fields, change);
    s.repaint_theme();
}

fn save_theme(s: &mut State) {
    if !s.interactive() || !s.settings.theme.editable() {
        return;
    }
    let Some(patch) = s.settings.theme.patch() else {
        return;
    };
    s.settings.theme.saving = true;
    s.settings.theme.saved = false;
    s.settings.theme.error = None;
    s.begin_preference_save();
    s.task(
        move |handle| persist_theme(handle, patch),
        |s, result| match result {
            Ok(saved) => {
                s.theme_settings = saved.clone();
                s.settings.theme.committed(saved);
                s.repaint_theme();
            }
            Err(_) => {
                s.settings.theme.saving = false;
                s.settings.theme.error = Some(
                    "Appearance could not be saved. Your changes are still here; please retry.",
                );
                if s.interactive() && s.screen != Screen::Appearance {
                    s.notice = Some("Could not save your theme. Open Appearance to retry.".into());
                }
            }
        },
    );
}

fn discard(s: &mut State) {
    let editor = &mut s.settings.theme;
    if let Some(baseline) = &editor.baseline {
        editor.draft.clone_from(baseline);
    }
    editor.touched = 0;
    editor.error = None;
    s.repaint_theme();
}

pub(crate) struct Swatch {
    pub(crate) group: &'static str,
    pub(crate) key: &'static str,
    pub(crate) label: &'static str,
    pub(crate) hue: f64,
}

impl Swatch {
    pub(crate) fn button(
        &self,
        t: &theme::Theme,
        key: &str,
        label: &str,
        selected: bool,
        press: impl Fn(&mut State) + 'static,
    ) -> El {
        theme::button(t, key, label, press)
            .grow(1.0)
            .selected(selected)
            .border(
                if selected { 2.0 } else { 1.0 },
                if selected { t.accent } else { t.border },
            )
            .child(
                el().size(12.0, 12.0)
                    .radius(6.0)
                    .fill(rune::oklch(0.7, 0.14, self.hue as f32))
                    .a11y_hidden(),
            )
            .child(if selected {
                canvas(Shape::new().view_box(16.0, 16.0).stroke_svg(
                    "M3 8l3 3 7-7",
                    1.8,
                    LineCap::Round,
                    t.text,
                ))
                .size(16.0, 16.0)
                .a11y_hidden()
            } else {
                el().size(16.0, 16.0).a11y_hidden()
            })
    }
}

pub(crate) const GROUPS: &[(&str, &str)] = &[
    ("warm", "Warm & Fire"),
    ("flora", "Earth & Flora"),
    ("ocean", "Ocean & Sky"),
    ("bloom", "Royal & Bloom"),
];

pub(crate) const SWATCHES: &[Swatch] = &[
    Swatch {
        group: "warm",
        key: "crimson",
        label: "Warm",
        hue: 17.58,
    },
    Swatch {
        group: "warm",
        key: "coral",
        label: "Coral",
        hue: 16.44,
    },
    Swatch {
        group: "warm",
        key: "tangerine",
        label: "Tangerine",
        hue: 41.12,
    },
    Swatch {
        group: "warm",
        key: "marigold",
        label: "Marigold",
        hue: 70.08,
    },
    Swatch {
        group: "warm",
        key: "amber",
        label: "Amber",
        hue: 86.05,
    },
    Swatch {
        group: "warm",
        key: "lemon",
        label: "Lemon",
        hue: 130.85,
    },
    Swatch {
        group: "flora",
        key: "lime",
        label: "Lime",
        hue: 131.68,
    },
    Swatch {
        group: "flora",
        key: "emerald",
        label: "Flora",
        hue: 149.21,
    },
    Swatch {
        group: "flora",
        key: "mint",
        label: "Mint",
        hue: 162.48,
    },
    Swatch {
        group: "flora",
        key: "jade",
        label: "Jade",
        hue: 163.23,
    },
    Swatch {
        group: "flora",
        key: "viridian",
        label: "Viridian",
        hue: 184.70,
    },
    Swatch {
        group: "flora",
        key: "teal",
        label: "Teal",
        hue: 221.72,
    },
    Swatch {
        group: "ocean",
        key: "turquoise",
        label: "Turquoise",
        hue: 215.22,
    },
    Swatch {
        group: "ocean",
        key: "cyan",
        label: "Signature Cyan",
        hue: 220.44,
    },
    Swatch {
        group: "ocean",
        key: "cerulean",
        label: "Ocean",
        hue: 262.88,
    },
    Swatch {
        group: "ocean",
        key: "cobalt",
        label: "Cobalt",
        hue: 259.81,
    },
    Swatch {
        group: "ocean",
        key: "sapphire",
        label: "Sapphire",
        hue: 276.97,
    },
    Swatch {
        group: "ocean",
        key: "denim",
        label: "Denim",
        hue: 277.12,
    },
    Swatch {
        group: "bloom",
        key: "indigo",
        label: "Bloom",
        hue: 293.01,
    },
    Swatch {
        group: "bloom",
        key: "amethyst",
        label: "Amethyst",
        hue: 302.32,
    },
    Swatch {
        group: "bloom",
        key: "violet",
        label: "Violet",
        hue: 303.90,
    },
    Swatch {
        group: "bloom",
        key: "fuchsia",
        label: "Fuchsia",
        hue: 322.90,
    },
    Swatch {
        group: "bloom",
        key: "magenta",
        label: "Magenta",
        hue: 0.58,
    },
    Swatch {
        group: "bloom",
        key: "rose",
        label: "Rose",
        hue: 2.17,
    },
];

fn controls(s: &State, t: &theme::Theme, width: f32, enabled: bool) -> El {
    let value = &s.settings.theme.draft;
    let mut body = col().w_full().gap(16.0)
        .child(theme::hint(t, "Make this space feel like yours. Changes are previewed here and saved only when you choose Save theme."))
        .child(theme::button(t, "appearance-dark", if value.dark { "Dark mode · On" } else { "Dark mode · Off" }, |s| edit_theme(s, DARK, |theme| theme.dark = !theme.dark)).role("switch").checked(value.dark).disabled(!enabled))
        .child(theme::button(t, "appearance-dynamic", if value.hue_dynamic { "Dynamic hue · On" } else { "Dynamic hue · Off" }, |s| edit_theme(s, DYNAMIC, |theme| theme.hue_dynamic = !theme.hue_dynamic)).role("switch").checked(value.hue_dynamic).disabled(!enabled))
        .child(Slider::new("appearance-hue", value.hue as f32).label(format!("Hue: {:.2}°", value.hue)).range(0.0..=360.0).step(0.1).fill().disabled(!enabled || value.hue_dynamic)
            .on_change(|s: &mut State, value, _| edit_theme(s, HUE, |theme| theme.hue = f64::from(value))).build(&t.kit))
        .child(Slider::new("appearance-chroma", value.chroma_multiplier as f32).label(format!("Vibrancy: {:.2}", value.chroma_multiplier)).range(0.0..=2.0).step(0.05).fill().disabled(!enabled)
            .on_change(|s: &mut State, value, _| edit_theme(s, CHROMA, |theme| theme.chroma_multiplier = f64::from(value))).build(&t.kit));
    // Leave room for both icons and the longest label, including when selected.
    let columns = if width >= 3. * 192. + 16. {
        3
    } else if width >= 2. * 192. + 8. {
        2
    } else {
        1
    };
    for (&(group, title), choices) in GROUPS.iter().zip(SWATCHES.chunks(6)) {
        let mut section = col()
            .key(format!("theme-group-{group}"))
            .label(title)
            .w_full()
            .gap(8.0)
            .child(theme::title(t, title));
        for chunk in choices.chunks(columns) {
            let mut line = row().w_full().gap(8.0);
            for swatch in chunk {
                let hue = swatch.hue;
                let selected = !value.hue_dynamic && (value.hue - hue).abs() < 0.001;
                line = line.child(
                    swatch
                        .button(
                            t,
                            &format!("theme-swatch-{}-{}", swatch.group, swatch.key),
                            swatch.label,
                            selected,
                            move |s| {
                                s.settings.theme.swatch(hue);
                                s.repaint_theme();
                            },
                        )
                        .disabled(!enabled),
                );
            }
            section = section.child(line);
        }
        body = body.child(section);
    }
    body.child(
        theme::button(t, "appearance-reset", "Reset to defaults", |s| {
            s.settings.theme.reset_palette();
            s.repaint_theme();
        })
        .disabled(!enabled),
    )
}

pub(super) fn appearance(s: &State, width: f32) -> El {
    let t = s.page_theme();
    let editor = &s.settings.theme;
    let enabled = s.interactive() && editor.editable();
    let body = if editor.baseline.is_some() {
        controls(s, t, width - 32., enabled)
    } else {
        let message = if editor.dirty() {
            "Could not read your theme. Your changes are still here. Retry before saving."
        } else {
            "Could not read your theme. Check your saved settings and try again."
        };
        col()
            .w_full()
            .gap(12.)
            .child(
                theme::hint(t, message)
                    .key("appearance-load-error")
                    .role("alert")
                    .color(t.danger),
            )
            .child(
                theme::button(t, "appearance-retry", "Retry", State::refresh)
                    .disabled(!s.interactive()),
            )
    };
    let mut page = col()
        .key("appearance-page")
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(16.0)
        .gap(16.0)
        .fill(t.bg)
        .child(header(s, "Appearance"))
        .child(
            col()
                .key("appearance-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        );
    // Keep the outcome next to the pinned Save action, not below the last
    // swatch where it may be outside the scroll viewport.
    if let Some(error) = editor.error {
        if editor.baseline.is_some() {
            page = page.child(
                theme::hint(t, error)
                    .key("appearance-error")
                    .role("alert")
                    .color(t.danger),
            );
        }
        page = page.child(
            theme::button(t, "appearance-discard", "Discard theme changes", discard)
                .disabled(!s.interactive()),
        );
    } else if editor.saved {
        page = page.child(
            theme::hint(t, "Theme saved.")
                .key("appearance-saved")
                .role("status"),
        );
    }
    page.child(
        theme::primary(
            t,
            "appearance-save",
            if editor.saving {
                "Saving…"
            } else {
                "Save theme"
            },
            save_theme,
        )
        .disabled(!enabled || !editor.dirty()),
    )
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;

    #[test]
    fn theme_draft_survives_refresh_and_only_new_edits_clear_saved_feedback() {
        let mut editor = ThemeEditor::default();
        assert!(!editor.editable());
        let original = ThemeSettings {
            hue: 12.5,
            hue_dynamic: true,
            chroma_multiplier: 1.5,
            dark: false,
        };
        editor.loaded(original.clone());
        assert!(editor.editable());
        editor.swatch(17.58);
        assert_eq!(editor.draft.hue, 17.58);
        assert!(!editor.draft.hue_dynamic);
        assert!(!editor.draft.dark);
        let external = ThemeSettings {
            hue: 302.32,
            ..original.clone()
        };
        editor.loaded(external);
        assert_eq!(
            editor.draft.hue, 17.58,
            "refresh cannot discard an unsaved choice"
        );
        editor.reset_palette();
        assert_eq!(editor.draft.hue, 220.44);
        assert_eq!(editor.draft.chroma_multiplier, 1.0);
        assert!(!editor.draft.hue_dynamic);
        assert!(!editor.draft.dark, "reset must retain brightness");
        let saved = editor.draft.clone();
        editor.committed(saved.clone());
        assert!(editor.saved);
        editor.loaded(saved);
        assert!(editor.saved, "an invalidation is not an edit");
        editor.change(DARK, |theme| theme.dark = true);
        assert!(!editor.saved);
        assert!(editor.draft.dark);
    }

    #[tokio::test]
    async fn equal_theme_rereads_keep_success_only_for_the_editor_that_saved_that_palette() {
        let directory = tempfile::tempdir().unwrap();
        let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
        let runtime = anima_runtime::Runtime::open(paths).unwrap();
        let handle = runtime.handle();
        let mut first = ThemeEditor::default();
        first.loaded(handle.settings().await.unwrap());
        first.reset_palette();
        let defaults = persist_theme(handle.clone(), first.patch().unwrap())
            .await
            .unwrap();
        first.committed(defaults);
        first.loaded(handle.settings().await.unwrap());
        assert!(
            first.saved,
            "a reread of the default palette is not an edit"
        );

        let mut second = ThemeEditor::default();
        second.loaded(handle.settings().await.unwrap());
        let custom = ThemeSettings {
            hue: 120.0,
            hue_dynamic: true,
            chroma_multiplier: 0.5,
            dark: false,
        };
        second.change(HUE | DYNAMIC | CHROMA | DARK, |value| {
            *value = custom.clone()
        });
        let saved = persist_theme(handle.clone(), second.patch().unwrap())
            .await
            .unwrap();
        second.committed(saved);
        first.loaded(handle.settings().await.unwrap());
        second.loaded(handle.settings().await.unwrap());
        assert!(
            !first.saved,
            "the old palette is no longer the saved choice"
        );
        assert_eq!(first.draft, custom);
        assert!(!first.dirty());
        assert!(
            second.saved,
            "the writer's own invalidation kept its success"
        );
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn theme_edits_persist_exact_swatches_without_overwriting_concurrent_siblings() {
        let directory = tempfile::tempdir().unwrap();
        let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
        let runtime = anima_runtime::Runtime::open(paths.clone()).unwrap();
        let handle = runtime.handle();
        handle
            .update::<ThemeSettings>(|theme| {
                theme.hue = 12.5;
                theme.hue_dynamic = true;
                theme.chroma_multiplier = 1.5;
                theme.dark = false;
            })
            .await
            .unwrap();
        let expected = [
            17.58, 16.44, 41.12, 70.08, 86.05, 130.85, 131.68, 149.21, 162.48, 163.23, 184.70,
            221.72, 215.22, 220.44, 262.88, 259.81, 276.97, 277.12, 293.01, 302.32, 303.90, 322.90,
            0.58, 2.17,
        ];
        for (index, hue) in expected.into_iter().enumerate() {
            let swatch = &SWATCHES[index];
            let mut editor = ThemeEditor::default();
            editor.loaded(handle.settings::<ThemeSettings>().await.unwrap());
            editor.swatch(swatch.hue);
            let patch = editor.patch().unwrap();
            let saved = persist_theme(handle.clone(), patch).await.unwrap();
            assert_eq!(saved.hue, hue);
            assert!(!saved.hue_dynamic);
            assert!(!saved.dark);
            assert_eq!(saved.chroma_multiplier, 1.5);
        }
        let mut editor = ThemeEditor::default();
        editor.loaded(handle.settings::<ThemeSettings>().await.unwrap());
        editor.swatch(293.01);
        handle
            .update::<ThemeSettings>(|theme| {
                theme.chroma_multiplier = 0.75;
                theme.hue_dynamic = true;
            })
            .await
            .unwrap();
        let saved = persist_theme(handle.clone(), editor.patch().unwrap())
            .await
            .unwrap();
        assert_eq!(saved.hue, 293.01);
        assert!(
            !saved.hue_dynamic,
            "an explicit swatch must stay manual even if dynamic mode changed after loading"
        );
        assert_eq!(
            saved.chroma_multiplier, 0.75,
            "save patches touched fields against the latest stored section"
        );
        editor.committed(saved);
        editor.reset_palette();
        let saved = persist_theme(handle.clone(), editor.patch().unwrap())
            .await
            .unwrap();
        assert_eq!(saved.hue, 220.44);
        assert_eq!(saved.chroma_multiplier, 1.0);
        assert!(!saved.dark);
        runtime.shutdown().await.unwrap();
        let reopened = anima_runtime::Runtime::open(paths).unwrap();
        assert_eq!(
            reopened.handle().settings::<ThemeSettings>().await.unwrap(),
            saved
        );
        reopened.shutdown().await.unwrap();
    }
}
