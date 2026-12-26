// SPDX-License-Identifier: MIT

use anima_core::settings::{CaptionLayoutMode, CaptionsSettings};
use anima_runtime::settings::{SettingsError, valid_captions};
use rune::{Cx, El, ScrollSpec, TextEdit, col, row, text};

use crate::theme::{self, Selected, Theme};
use crate::{State, settings};

const INVALID: &str = "Captions settings contain invalid values. Check each field and try again.";
const READ_FAILED: &str = "Could not read captions. Retry before saving any changes.";
const SAVE_FAILED: &str = "Could not save captions. Your edits are still here. Try again.";
const DOCKS: [(&str, &str); 4] = [
    ("top", "Top"),
    ("bottom", "Bottom"),
    ("head", "Head"),
    ("none", "None"),
];

const ENABLED: u16 = 1;
const DOCK: u16 = 1 << 1;
const LAYOUT: u16 = 1 << 2;
const VISIBILITY: u16 = 1 << 3;
const POSITION: u16 = 1 << 4;
const TETHER: u16 = 1 << 5;
const FONT: u16 = 1 << 6;
const OPACITY: u16 = 1 << 7;
const STRENGTH: u16 = 1 << 8;
const X: u16 = 1 << 9;
const Y: u16 = 1 << 10;

// The same delta rebases the preview on invalidation and edits the latest
// section under the runtime write gate. In particular X never replaces Y.
#[derive(Default, Clone)]
struct Patch {
    values: CaptionsSettings,
    touched: u16,
    resets: u64,
}

impl Patch {
    fn apply(&self, to: &mut CaptionsSettings) {
        let from = &self.values;
        if self.touched & ENABLED != 0 {
            to.enabled = from.enabled;
        }
        if self.touched & DOCK != 0 {
            to.docking.clone_from(&from.docking);
        }
        if self.touched & LAYOUT != 0 {
            to.layout_mode = from.layout_mode;
        }
        if self.touched & VISIBILITY != 0 {
            to.follow_stage_visibility = from.follow_stage_visibility;
        }
        if self.touched & POSITION != 0 {
            to.follow_stage_position = from.follow_stage_position;
        }
        if self.touched & TETHER != 0 {
            to.head_tethered_caption_enabled = from.head_tethered_caption_enabled;
        }
        if self.touched & FONT != 0 {
            to.font_size = from.font_size;
        }
        if self.touched & OPACITY != 0 {
            to.opacity = from.opacity;
        }
        if self.touched & STRENGTH != 0 {
            to.head_tethered_caption_follow_strength = from.head_tethered_caption_follow_strength;
        }
        if self.touched & X != 0 {
            to.head_tethered_caption_offset.x = from.head_tethered_caption_offset.x;
        }
        if self.touched & Y != 0 {
            to.head_tethered_caption_offset.y = from.head_tethered_caption_offset.y;
        }
        to.reset_trigger = to.reset_trigger.saturating_add(self.resets);
    }
}

#[derive(Default)]
struct Draft {
    patch: Patch,
    font: TextEdit,
    opacity: TextEdit,
    strength: TextEdit,
    x: TextEdit,
    y: TextEdit,
    incomplete: u16,
    saved: bool,
    error: Option<&'static str>,
}

impl Draft {
    fn valid(&self) -> bool {
        self.incomplete == 0 && valid_captions(&self.patch.values)
    }

    fn rebase(&mut self, mut fresh: CaptionsSettings) {
        self.patch.apply(&mut fresh);
        let old = &self.patch.values;
        for (bit, input, before, after) in [
            (FONT, &mut self.font, old.font_size, fresh.font_size),
            (OPACITY, &mut self.opacity, old.opacity, fresh.opacity),
            (
                STRENGTH,
                &mut self.strength,
                old.head_tethered_caption_follow_strength,
                fresh.head_tethered_caption_follow_strength,
            ),
            (
                X,
                &mut self.x,
                old.head_tethered_caption_offset.x,
                fresh.head_tethered_caption_offset.x,
            ),
            (
                Y,
                &mut self.y,
                old.head_tethered_caption_offset.y,
                fresh.head_tethered_caption_offset.y,
            ),
        ] {
            if self.patch.touched & bit == 0 && (input.text.is_empty() || before != after) {
                input.replace_text(after.to_string());
            }
        }
        if *old != fresh {
            self.saved = false;
        }
        self.patch.values = fresh;
    }

    fn changed(&mut self, field: u16) {
        self.saved = false;
        self.error = None;
        self.patch.touched |= field;
        let values = &mut self.patch.values;
        let (input, value) = match field {
            FONT => (&self.font, &mut values.font_size),
            OPACITY => (&self.opacity, &mut values.opacity),
            STRENGTH => (
                &self.strength,
                &mut values.head_tethered_caption_follow_strength,
            ),
            X => (&self.x, &mut values.head_tethered_caption_offset.x),
            Y => (&self.y, &mut values.head_tethered_caption_offset.y),
            _ => return,
        };
        // Preserve intermediate input such as "-" and "." across refreshes;
        // never save the previous parsed number in its place.
        if let Ok(number) = input.text.trim().parse::<f64>() {
            *value = number;
            self.incomplete &= !field;
        } else {
            self.incomplete |= field;
        }
    }
}

#[derive(Default, PartialEq, Eq)]
enum Load {
    #[default]
    Pending,
    Loaded,
    Invalid,
    Failed,
}

#[derive(Default)]
pub(crate) struct CaptionEditor {
    load: Load,
    generation: u64,
    reading: bool,
    saving: bool,
    refresh_after_write: bool,
    open: bool,
    draft: Option<Draft>,
    stage_error: Option<&'static str>,
}

impl CaptionEditor {
    pub(crate) fn ready(&self) -> bool {
        self.load == Load::Loaded
            && !self.reading
            && !self.saving
            && (!self.open || self.draft.is_some())
    }

    fn begin_read(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.reading = true;
        self.generation
    }
}

pub(crate) fn open(s: &mut State) {
    let editor = &mut s.stage.caption_editor;
    editor.open = true;
    editor.draft = None;
    editor.stage_error = None;
    refresh(s);
}

pub(crate) fn leave(s: &mut State) {
    let editor = &mut s.stage.caption_editor;
    editor.open = false;
    editor.draft = None;
}

pub(crate) fn committing(s: &State) -> bool {
    s.stage.caption_editor.saving
}

pub(crate) fn refresh(s: &mut State) {
    if !s.interactive() {
        return;
    }
    let editor = &mut s.stage.caption_editor;
    // A write invalidation can reach the app before its own receipt. Do not
    // paint an older read over a pending optimistic toggle or drop a peer edit.
    if editor.saving {
        editor.refresh_after_write = true;
        return;
    }
    let generation = editor.begin_read();
    s.task(
        |h| async move { h.settings::<CaptionsSettings>().await },
        move |s, result| apply_read(s, generation, result),
    );
}

fn apply_read(s: &mut State, generation: u64, result: Result<CaptionsSettings, SettingsError>) {
    let editor = &mut s.stage.caption_editor;
    if generation != editor.generation {
        return;
    }
    editor.reading = false;
    match result {
        Ok(fresh) => install(s, fresh),
        Err(_) => {
            editor.load = Load::Failed;
            if let Some(draft) = &mut editor.draft {
                draft.saved = false;
            }
            s.stage.caption_settings.enabled = false;
            "none".clone_into(&mut s.stage.caption_settings.docking);
        }
    }
}

fn install(s: &mut State, mut fresh: CaptionsSettings) {
    let editor = &mut s.stage.caption_editor;
    let valid = valid_captions(&fresh);
    if !valid && !DOCKS.iter().any(|(dock, _)| *dock == fresh.docking) {
        fresh.docking = String::new();
    }
    if editor.open
        && (editor.draft.is_none()
            || fresh != s.stage.caption_settings
            || editor.load != Load::Loaded)
    {
        let draft = editor.draft.get_or_insert_with(Draft::default);
        draft.rebase(fresh.clone());
    }
    editor.load = if valid { Load::Loaded } else { Load::Invalid };
    // Only the presentation copy is bounded. The draft must still require
    // explicit correction, and raw, unknown docking text is never a label.
    if !valid {
        if fresh.docking.is_empty() {
            "bottom".clone_into(&mut fresh.docking);
        }
        fresh.font_size = fresh.font_size.clamp(50., 200.);
        fresh.opacity = fresh.opacity.clamp(0., 100.);
        fresh.head_tethered_caption_follow_strength =
            fresh.head_tethered_caption_follow_strength.clamp(0., 100.);
    }
    s.stage.caption_settings = fresh;
}

pub(crate) fn visible(s: &State) -> bool {
    let stage = &s.stage;
    matches!(stage.caption_editor.load, Load::Loaded | Load::Invalid)
        && stage.caption_settings.enabled
        && stage.caption_settings.docking != "none"
}

pub(crate) fn can_toggle(s: &State) -> bool {
    s.interactive() && s.stage.caption_editor.ready()
}

fn set_visible(style: &mut CaptionsSettings, visible: bool) {
    style.enabled = visible;
    if visible && style.docking == "none" {
        "bottom".clone_into(&mut style.docking);
    }
}

pub(crate) fn toggle(s: &mut State) {
    if !can_toggle(s) {
        return;
    }
    let previous = s.stage.caption_settings.clone();
    let show = !visible(s);
    set_visible(&mut s.stage.caption_settings, show);
    persist(s, Some(previous), move |latest| set_visible(latest, show));
}

fn save(s: &mut State) {
    let editor = &s.stage.caption_editor;
    let Some(draft) = editor.draft.as_ref() else {
        return;
    };
    if !s.interactive()
        || editor.saving
        || editor.load == Load::Failed
        || !draft.valid()
        || (draft.patch.touched == 0 && draft.patch.resets == 0)
    {
        return;
    }
    let patch = draft.patch.clone();
    persist(s, None, move |latest| patch.apply(latest));
}

fn persist(
    s: &mut State,
    rollback: Option<CaptionsSettings>,
    change: impl FnOnce(&mut CaptionsSettings) + Send + 'static,
) {
    let editor = &mut s.stage.caption_editor;
    editor.saving = true;
    editor.stage_error = None;
    editor.refresh_after_write = std::mem::take(&mut editor.reading);
    editor.generation = editor.generation.wrapping_add(1);
    if let Some(draft) = &mut editor.draft {
        draft.error = None;
        draft.saved = false;
    }
    s.task(
        move |h| async move { h.update::<CaptionsSettings>(change).await },
        move |s, result| {
            let editor = &mut s.stage.caption_editor;
            editor.saving = false;
            let mut reread = std::mem::take(&mut editor.refresh_after_write);
            match result {
                Ok(saved) => {
                    // Leaving drops the old draft. Opening again during this
                    // write waits for its receipt but must not inherit success.
                    let submitted_here = rollback.is_none() && editor.draft.take().is_some();
                    install(s, saved);
                    if submitted_here && let Some(draft) = &mut s.stage.caption_editor.draft {
                        draft.saved = true;
                    }
                }
                Err(error) => {
                    let invalid = matches!(error, SettingsError::Invalid);
                    reread |= invalid;
                    if let Some(previous) = rollback {
                        s.stage.caption_settings = previous;
                        editor.stage_error = Some(
                            "Could not change captions. Your previous settings are still in use.",
                        );
                    } else if let Some(draft) = &mut editor.draft {
                        draft.error = Some(if invalid { INVALID } else { SAVE_FAILED });
                    } else {
                        editor.stage_error =
                            Some("Could not save captions. Open Captions to try again.");
                    }
                }
            }
            if reread {
                refresh(s);
            }
        },
    );
}

pub(crate) fn notice(s: &State, cx: &Cx<State>) -> Option<El> {
    let editor = &s.stage.caption_editor;
    let message = match editor.load {
        Load::Failed => READ_FAILED,
        Load::Invalid => "Some caption preferences need correction. Open Captions to review them.",
        _ => editor.stage_error?,
    };
    let t = &s.theme;
    let recovery = if editor.load == Load::Failed {
        theme::button(t, "stage-caption-retry", "Retry captions", refresh).disabled(editor.reading)
    } else {
        theme::button(t, "stage-caption-review", "Open Captions", |s| {
            settings::open_stage(s, settings::StagePage::Captions)
        })
    };
    let [left, top, right, _] = super::overlay_insets(s, cx);
    Some(
        col()
            .key("stage-caption-error")
            .role("alert")
            .pin(Some(left + 12.), Some(top + 12.), Some(right + 12.), None)
            .max_h((super::overlay_height(s, cx) - 24.).max(0.))
            .scroll(ScrollSpec::default())
            .gap(8.)
            .padding(12.)
            .radius(12.)
            .fill(t.surface)
            .child(theme::hint(t, message).color(t.danger))
            .child(recovery),
    )
}

fn draft(s: &mut State) -> &mut Draft {
    s.stage
        .caption_editor
        .draft
        .as_mut()
        .expect("caption inputs are mounted only for a loaded draft")
}

fn switch(
    t: &Theme,
    key: &str,
    label: &str,
    checked: bool,
    bit: u16,
    field: fn(&mut CaptionsSettings) -> &mut bool,
) -> El {
    row()
        .w_full()
        .gap(8.)
        .center_y()
        .child(
            text(label)
                .font(t.kit.ty.ui_medium)
                .color(t.text)
                .wrap()
                .grow(1.)
                .min_w(0.),
        )
        .child(
            theme::button(t, key, if checked { "On" } else { "Off" }, move |s| {
                let d = draft(s);
                let value = field(&mut d.patch.values);
                *value = !*value;
                d.changed(bit);
            })
            .label(label)
            .role("switch")
            .checked(checked),
        )
}

fn choice(
    t: &Theme,
    key: &str,
    label: &str,
    selected: bool,
    press: impl Fn(&mut State) + 'static,
) -> El {
    if selected {
        theme::primary(t, key, label, press)
    } else {
        theme::button(t, key, label, press)
    }
    .selected(selected)
}

fn preview(t: &Theme, d: &Draft) -> El {
    let style = &d.patch.values;
    let mut sample = col()
        .key("caption-preview")
        .w_full()
        .padding(12.)
        .radius(12.)
        .gap(8.)
        .fill(t.subtle)
        .child(text("Sample").font(t.kit.ty.ui_medium).color(t.text));
    if !d.valid() {
        return sample.child(theme::hint(t, "Check your entries to preview captions."));
    }
    if let Some(bar) = super::captions::preview(t, style) {
        sample = sample.child(bar);
    } else {
        sample = sample.child(theme::hint(
            t,
            if !style.enabled {
                "Captions are off."
            } else {
                "Docking is set to None. Choose an edge to show captions."
            },
        ));
    }
    sample
}

pub(crate) fn view(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.stage.caption_editor;
    let failed = editor.load == Load::Failed && !editor.reading;
    let mut body = col().key("caption-settings").w_full().gap(16.);
    if failed {
        body = body
            .child(
                theme::hint(t, READ_FAILED)
                    .key("caption-load-error")
                    .role("alert")
                    .color(t.danger),
            )
            .child(theme::button(t, "caption-retry", "Retry captions", refresh));
    } else if editor.draft.is_none() {
        body = body.child(
            theme::hint(t, "Loading captions…")
                .key("caption-loading")
                .role("status"),
        );
    }
    let Some(d) = &editor.draft else {
        return body.child(theme::primary(t, "caption-save", "Save captions", save).disabled(true));
    };
    let style = &d.patch.values;
    let mut docking = row().w_full().gap(8.).flex_wrap();
    for (dock, label) in DOCKS {
        docking = docking.child(choice(
            t,
            &format!("caption-dock-{dock}"),
            label,
            style.docking == dock,
            move |s| {
                let d = draft(s);
                dock.clone_into(&mut d.patch.values.docking);
                d.changed(DOCK);
            },
        ));
    }
    let mut layout = row().w_full().flex_wrap().gap(8.);
    for (mode, key, label) in [
        (
            CaptionLayoutMode::Single,
            "caption-layout-single",
            "Active sentence",
        ),
        (
            CaptionLayoutMode::Multi,
            "caption-layout-multi",
            "Full reply",
        ),
    ] {
        layout = layout.child(choice(t, key, label, style.layout_mode == mode, move |s| {
            let d = draft(s);
            d.patch.values.layout_mode = mode;
            d.changed(LAYOUT);
        }));
    }
    let locked = editor.saving || editor.load == Load::Failed || !s.interactive();
    let display = col()
        .w_full()
        .gap(12.)
        .padding(16.)
        .radius(12.)
        .fill(t.surface)
        .child(switch(
            t,
            "caption-enabled",
            "Show captions",
            style.enabled,
            ENABLED,
            |c| &mut c.enabled,
        ))
        .child(theme::hint(t, "Docking"))
        .child(docking)
        .child(theme::hint(t, "Layout"))
        .child(layout)
        .child(preview(t, d))
        .child(theme::field_changed(
            t,
            "caption-font",
            "Font size (50–200%)",
            &d.font,
            |s| &mut draft(s).font,
            |s, _| draft(s).changed(FONT),
        ))
        .child(theme::field_changed(
            t,
            "caption-opacity",
            "Background opacity (0–100%)",
            &d.opacity,
            |s| &mut draft(s).opacity,
            |s, _| draft(s).changed(OPACITY),
        ));
    let panel = col().w_full().gap(12.).padding(16.).radius(12.).fill(t.surface)
        .child(theme::title(t, "Stage"))
        .child(switch(t, "caption-follow-visibility", "Hide with character", style.follow_stage_visibility, VISIBILITY, |c| &mut c.follow_stage_visibility))
        .child(switch(t, "caption-follow-position", "Follow stage position", style.follow_stage_position, POSITION, |c| &mut c.follow_stage_position))
        .child(theme::hint(t, "Captions here move with the stage. Position and reset preferences are saved for a separate panel."))
        .child(theme::button(t, "caption-reset", "Reset caption panel", |s| {
            let d = draft(s);
            if d.patch.values.reset_trigger < u64::MAX {
                d.patch.values.reset_trigger += 1;
                d.patch.resets += 1;
                d.changed(0);
            }
        }).disabled(style.reset_trigger == u64::MAX));
    let head = col().w_full().gap(12.).padding(16.).radius(12.).fill(t.surface)
        .child(theme::title(t, "Head captions"))
        .child(theme::hint(t, "Head docking uses the top of the stage plus your offsets. No head tracking or tilt is available. Strength is saved only."))
        .child(switch(t, "caption-tether", "Head tether", style.head_tethered_caption_enabled, TETHER, |c| &mut c.head_tethered_caption_enabled))
        .child(theme::hint(t, "Add a second caption to top or bottom docking."))
        .child(theme::field_changed(t, "caption-strength", "Follow strength (0–100%)", &d.strength,
            |s| &mut draft(s).strength, |s, _| draft(s).changed(STRENGTH)))
        .child(theme::field_changed(t, "caption-x", "Horizontal offset (px)", &d.x,
            |s| &mut draft(s).x, |s, _| draft(s).changed(X)))
        .child(theme::field_changed(t, "caption-y", "Vertical offset (px)", &d.y,
            |s| &mut draft(s).y, |s, _| draft(s).changed(Y)));
    let group = |el: El| {
        if locked {
            el.disabled(true).inert()
        } else {
            el
        }
    };
    body = body
        .child(group(display))
        .child(group(panel))
        .child(group(head));
    if d.patch.resets > 0 {
        body = body.child(theme::hint(t, "Panel reset requested. Save to keep it.").role("status"));
    }
    if let Some(error) = d.error.or_else(|| (!d.valid()).then_some(INVALID)) {
        body = body.child(
            theme::hint(t, error)
                .key("caption-error")
                .role("alert")
                .color(t.danger),
        );
    } else if d.saved {
        body = body.child(
            theme::hint(t, "Captions settings saved.")
                .key("caption-saved")
                .role("status"),
        );
    }
    body.child(
        row()
            .w_full()
            .flex_wrap()
            .gap(8.)
            .child(
                theme::primary(
                    t,
                    "caption-save",
                    if editor.saving {
                        "Saving…"
                    } else {
                        "Save captions"
                    },
                    save,
                )
                .disabled(locked || !d.valid() || (d.patch.touched == 0 && d.patch.resets == 0)),
            )
            .child(
                theme::button(t, "caption-cancel", "Cancel", State::back).disabled(editor.saving),
            ),
    )
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use anima_runtime::{ProfilePaths, Runtime};

    #[test]
    fn pending_and_late_caption_reads_cannot_publish_defaults_or_replace_newer_docking() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Runtime::open(ProfilePaths::preview(dir.path()).unwrap()).unwrap();
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let handle = profile.handle();
        let older = executor
            .block_on(handle.update::<CaptionsSettings>(|c| {
                c.docking = "bottom".into();
                c.opacity = 30.;
            }))
            .unwrap();
        let newer = executor
            .block_on(handle.update::<CaptionsSettings>(|c| {
                c.docking = "top".into();
                c.opacity = 70.;
            }))
            .unwrap();
        let size = (420., 700.);
        let mut ui = crate::test_app_with_runtime("settings", size, profile)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.));
        ui.frame(0.);
        ui.update(|s, _| {
            settings::open_stage(s, settings::StagePage::Captions);
            s.stage.caption_editor.begin_read();
        });
        let first = ui.state.stage.caption_editor.generation;
        ui.frame(0.);
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("caption-loading")
        );
        assert!(!can_toggle(&ui.state));
        ui.update(move |s, _| {
            let last = s.stage.caption_editor.begin_read();
            apply_read(s, last, Ok(newer));
        });
        ui.frame(0.);
        ui.update(move |s, _| apply_read(s, first, Ok(older)));
        ui.frame(0.);
        assert_eq!(ui.state.stage.caption_settings.docking, "top");
        let editor = ui.state.stage.caption_editor.draft.as_ref().unwrap();
        assert_eq!(editor.opacity.text, "70");
        assert_eq!(editor.patch.values.docking, "top");
        assert!(ui.find("caption-preview-bar").is_some());
    }
}
