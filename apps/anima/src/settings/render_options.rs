// SPDX-License-Identifier: MIT
//! One profile read, independent renderer drafts, and one admitted write at a time.

use anima_runtime::settings::{
    SettingsError,
    render_options::{RenderOptions, RenderSection},
};
use rune::{El, TextEdit, col, row, text};

use super::StagePage;
use crate::{State, theme};

const FAILED_AWAY: &str = "Some rendering options weren’t saved. Open Rendering options to retry.";
const RETRY_PENDING: &str = "A rendering change failed. Saving another section…";

struct Group {
    section: RenderSection,
    key: &'static str,
    title: &'static str,
    help: &'static str,
}

const GROUPS: [Group; 4] = [
    Group {
        section: RenderSection::Spine,
        key: "render-spine",
        title: "Spine",
        help: "Render scale controls detail, not the size of the character. The renderer uses up to 4×. A model’s own placement overrides these offsets and scale. Stage draws up to 5×.",
    },
    Group {
        section: RenderSection::Live2d,
        key: "render-live2d",
        title: "Live2D",
        help: "These preferences apply to Live2D models when Cubism is available.",
    },
    Group {
        section: RenderSection::Mmd,
        key: "render-mmd",
        title: "MMD",
        help: "Render scale changes detail the next time the model loads.",
    },
    Group {
        section: RenderSection::StageWindow,
        key: "render-window",
        title: "Stage visibility",
        help: "Hiding the character keeps your model selection and placement.",
    },
];

// The runtime owns normalization and the stored bounds. Keep incomplete input
// separate from the typed draft so an unfinished sign never becomes zero.
enum Number<'a> {
    Decimal(&'a mut f64),
    Fps(&'a mut u32),
}

impl Number<'_> {
    fn display(self) -> String {
        match self {
            Self::Decimal(n) => n.to_string(),
            Self::Fps(n) => n.to_string(),
        }
    }

    fn assign(self, input: &str) -> bool {
        if matches!(input, "" | "-" | "." | "-.") {
            return true;
        }
        if input.len() > 64 {
            return false;
        }
        match self {
            Self::Decimal(n) => match input.parse::<f64>() {
                Ok(value) if value.is_finite() => *n = value,
                _ => return false,
            },
            Self::Fps(n) => match input.parse::<i64>() {
                Ok(value) => *n = value.clamp(0, i64::from(u32::MAX)) as u32,
                Err(_) => return false,
            },
        }
        true
    }
}

struct Field {
    section: RenderSection,
    key: &'static str,
    label: &'static str,
    edit: fn(&mut State) -> &mut TextEdit,
    number: fn(&mut RenderOptions) -> Number<'_>,
}

const fn field<const I: usize>(
    section: RenderSection,
    key: &'static str,
    label: &'static str,
    number: fn(&mut RenderOptions) -> Number<'_>,
) -> Field {
    Field {
        section,
        key,
        label,
        edit: |s| &mut s.settings.render_options.inputs[I],
        number,
    }
}

const FIELD_COUNT: usize = 10;
const FIELDS: [Field; FIELD_COUNT] = [
    field::<0>(
        RenderSection::Spine,
        "render-spine-scale",
        "Render scale (0.1–8)",
        |v| Number::Decimal(&mut v.spine.render_scale),
    ),
    field::<1>(
        RenderSection::Spine,
        "render-spine-mix",
        "Mix duration in seconds (0–60)",
        |v| Number::Decimal(&mut v.spine.mix_duration),
    ),
    field::<2>(
        RenderSection::Spine,
        "render-spine-speed",
        "Animation speed (0–16)",
        |v| Number::Decimal(&mut v.spine.animation_speed),
    ),
    field::<3>(
        RenderSection::Spine,
        "render-spine-fps",
        "Target FPS (0 for automatic)",
        |v| Number::Fps(&mut v.spine.max_fps),
    ),
    field::<4>(
        RenderSection::Spine,
        "render-spine-x",
        "Offset X in pixels (−100000 to 100000)",
        |v| Number::Decimal(&mut v.spine.scale_pos.x),
    ),
    field::<5>(
        RenderSection::Spine,
        "render-spine-y",
        "Offset Y in pixels (−100000 to 100000)",
        |v| Number::Decimal(&mut v.spine.scale_pos.y),
    ),
    field::<6>(
        RenderSection::Spine,
        "render-spine-placement-scale",
        "Placement scale (0.1–8)",
        |v| Number::Decimal(&mut v.spine.scale_pos.scale),
    ),
    field::<7>(
        RenderSection::Live2d,
        "render-live2d-follow",
        "Follow speed (0–1)",
        |v| Number::Decimal(&mut v.live2d.live2d_follow_speed),
    ),
    field::<8>(
        RenderSection::Live2d,
        "render-live2d-fps",
        "Target FPS (0 for automatic)",
        |v| Number::Fps(&mut v.live2d.live2d_max_fps),
    ),
    field::<9>(
        RenderSection::Mmd,
        "render-mmd-scale",
        "MMD render scale (0.1–4)",
        |v| Number::Decimal(&mut v.mmd.mmd_render_scale),
    ),
];

#[derive(Default, PartialEq)]
enum Status {
    #[default]
    Clean,
    Editing,
    Saved,
    Rejected,
}

#[derive(Default)]
struct Form {
    status: Status,
    invalid: Option<&'static str>,
    stale: bool,
}

impl Form {
    fn edited(&mut self) {
        self.invalid = None;
        if self.status != Status::Rejected {
            self.status = Status::Editing;
        }
    }

    fn dirty(&self) -> bool {
        matches!(self.status, Status::Editing | Status::Rejected) || self.invalid.is_some()
    }
}

#[derive(Default)]
pub(super) struct Editor {
    request: u64,
    loaded: Option<RenderOptions>,
    load_failed: bool,
    reading: bool,
    draft: RenderOptions,
    inputs: [TextEdit; FIELD_COUNT],
    forms: [Form; GROUPS.len()],
    saving: Option<usize>,
    away: bool,
}

impl Editor {
    fn clear(&mut self) {
        *self = Self {
            request: self.request.wrapping_add(1),
            ..Default::default()
        };
    }

    fn editable(&self, index: usize) -> bool {
        self.saving.is_none()
            && !self.load_failed
            && !self.forms[index].stale
            && self
                .loaded
                .as_ref()
                .is_some_and(|v| v.valid(GROUPS[index].section))
    }

    fn install(&mut self, index: usize, next: &RenderOptions, status: Status) {
        let section = GROUPS[index].section;
        match section {
            RenderSection::Spine => self.draft.spine = next.spine.clone(),
            RenderSection::Live2d => self.draft.live2d = next.live2d.clone(),
            RenderSection::Mmd => self.draft.mmd = next.mmd.clone(),
            RenderSection::StageWindow => self.draft.visible = next.visible,
            RenderSection::StageModel | RenderSection::Positioning => unreachable!(),
        }
        for (field, input) in FIELDS.iter().zip(&mut self.inputs) {
            if field.section == section {
                input.replace_text((field.number)(&mut self.draft).display());
            }
        }
        self.forms[index] = Form {
            status,
            ..Default::default()
        };
    }

    fn apply(&mut self, next: RenderOptions) {
        self.load_failed = false;
        for (index, group) in GROUPS.iter().enumerate() {
            let section = group.section;
            if self.loaded.as_ref().is_some_and(|old| {
                old.valid(section) == next.valid(section)
                    && match section {
                        RenderSection::Spine => old.spine == next.spine,
                        RenderSection::Live2d => old.live2d == next.live2d,
                        RenderSection::Mmd => old.mmd == next.mmd,
                        RenderSection::StageWindow => old.visible == next.visible,
                        RenderSection::StageModel | RenderSection::Positioning => unreachable!(),
                    }
            }) {
                continue;
            }
            if self.forms[index].dirty() {
                // A new read cannot lend its revision to an existing draft.
                self.forms[index].stale = true;
            } else {
                self.install(index, &next, Status::Clean);
            }
        }
        self.loaded = Some(next);
    }
}

pub(super) fn saving(s: &State) -> bool {
    s.settings.render_options.saving.is_some()
}

pub(super) fn save_failed(s: &State) -> bool {
    s.settings
        .render_options
        .forms
        .iter()
        .any(|form| form.status == Status::Rejected)
}

#[cfg(feature = "ui-test")]
pub(super) fn ready(s: &State) -> bool {
    let editor = &s.settings.render_options;
    !editor.load_failed
        && !editor.reading
        && !saving(s)
        && !editor.away
        && editor
            .forms
            .iter()
            .all(|form| form.status == Status::Clean && !form.stale && form.invalid.is_none())
        && editor.loaded.as_ref().is_some_and(|v| {
            v.valid(RenderSection::StageModel)
                && v.valid(RenderSection::Positioning)
                && GROUPS.iter().all(|group| v.valid(group.section))
        })
}

pub(super) fn open(s: &mut State) {
    if matches!(s.notice.as_deref(), Some(FAILED_AWAY | RETRY_PENDING)) {
        s.notice = None;
    }
    s.settings.render_options.away = false;
    refresh(s);
}

pub(super) fn leave(s: &mut State) {
    let rejected = save_failed(s);
    let editor = &mut s.settings.render_options;
    if editor.saving.is_none() && !rejected {
        editor.clear();
        return;
    }
    editor.away = true;
    editor.request = editor.request.wrapping_add(1);
    editor.reading = false;
    for input in &mut editor.inputs {
        input.focused = false;
    }
    // Back cancels unsent drafts, never an admitted or rejected submission.
    let loaded = editor.loaded.take().expect("submitted render settings");
    for index in 0..GROUPS.len() {
        if editor.saving != Some(index) && editor.forms[index].status != Status::Rejected {
            editor.install(index, &loaded, Status::Clean);
        }
    }
    editor.loaded = Some(loaded);
    let pending = editor.saving.is_some();
    if rejected && s.interactive() {
        let message = if pending { RETRY_PENDING } else { FAILED_AWAY };
        s.notice.get_or_insert_with(|| message.into());
    }
}

pub(super) fn refresh(s: &mut State) {
    if saving(s) || !s.settings.editing(StagePage::RenderOptions) {
        // An admitted write always ends with a fresh read if still visible.
        return;
    }
    let editor = &mut s.settings.render_options;
    editor.request = editor.request.wrapping_add(1);
    let request = editor.request;
    editor.reading = true;
    s.task(
        |handle| async move { handle.render_options().await },
        move |s, result| {
            let editor = &mut s.settings.render_options;
            if editor.request != request {
                return;
            }
            editor.reading = false;
            match result {
                Ok(next) => editor.apply(next),
                Err(_) => editor.load_failed = true,
            }
        },
    );
}

fn discard(s: &mut State, index: usize) {
    let editor = &mut s.settings.render_options;
    if editor.saving.is_some() {
        return;
    }
    if let Some(latest) = editor.loaded.take() {
        editor.install(index, &latest, Status::Clean);
        editor.loaded = Some(latest);
    }
    refresh(s);
}

fn save(s: &mut State, index: usize) {
    let editor = &mut s.settings.render_options;
    if !editor.editable(index) {
        return;
    }
    let section = GROUPS[index].section;
    let mut edited = editor.draft.clone();
    for (field, input) in FIELDS.iter().zip(&editor.inputs) {
        if field.section == section && !(field.number)(&mut edited).assign(&input.text) {
            editor.forms[index].invalid = Some(field.label);
            return;
        }
    }
    let before = editor.loaded.clone().expect("editable render section");
    editor.request = editor.request.wrapping_add(1);
    let visit = editor.request;
    editor.reading = false;
    editor.saving = Some(index);
    editor.forms[index].status = Status::Editing;
    s.task(
        move |handle| async move { handle.save_render_options(section, before, edited).await },
        move |s, result| {
            let editor = &mut s.settings.render_options;
            editor.saving = None;
            let away = editor.away;
            match result {
                Ok(_)
                    if away
                        && !editor
                            .forms
                            .iter()
                            .any(|form| form.status == Status::Rejected) =>
                {
                    editor.clear()
                }
                Ok(saved) => {
                    // The receipt acknowledges only this section. Neither a
                    // sibling draft nor its baseline belongs to this write.
                    let status = if editor.request == visit {
                        Status::Saved
                    } else {
                        Status::Clean
                    };
                    editor.install(index, &saved, status);
                    let loaded = editor.loaded.as_mut().expect("admitted render save");
                    match section {
                        RenderSection::Spine => loaded.spine = saved.spine,
                        RenderSection::Live2d => loaded.live2d = saved.live2d,
                        RenderSection::Mmd => loaded.mmd = saved.mmd,
                        RenderSection::StageWindow => loaded.visible = saved.visible,
                        RenderSection::StageModel | RenderSection::Positioning => unreachable!(),
                    }
                }
                Err(error) => {
                    let form = &mut editor.forms[index];
                    form.status = Status::Rejected;
                    form.stale = matches!(error, SettingsError::Invalid);
                }
            }
            if !away {
                refresh(s);
            } else if save_failed(s)
                && s.interactive()
                && matches!(s.notice.as_deref(), None | Some(RETRY_PENDING))
            {
                s.notice = Some(FAILED_AWAY.into());
            }
        },
    );
}

fn switch(
    s: &State,
    index: usize,
    key: &str,
    label: &str,
    checked: bool,
    field: fn(&mut RenderOptions) -> &mut bool,
) -> El {
    let t = &s.theme;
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
                let editor = &mut s.settings.render_options;
                if editor.editable(index) {
                    let value = field(&mut editor.draft);
                    *value = !*value;
                    editor.forms[index].edited();
                }
            })
            .disabled(!s.settings.render_options.editable(index))
            .label(format!("{}: {label}", GROUPS[index].title))
            .role("switch")
            .checked(checked),
        )
}

fn alert(s: &State, key: &str, message: &str) -> El {
    theme::hint(&s.theme, message)
        .key(key)
        .role("alert")
        .color(s.theme.danger)
}

fn section(s: &State, index: usize, loaded: &RenderOptions) -> El {
    let t = &s.theme;
    let editor = &s.settings.render_options;
    let group = &GROUPS[index];
    let key = group.key;
    let form = &editor.forms[index];
    let disabled = !editor.editable(index);
    let mut body = col()
        .key(key)
        .w_full()
        .gap(12.)
        .child(theme::title(t, group.title).level(2))
        .child(theme::hint(t, group.help));
    if !loaded.valid(group.section) {
        body = body.child(alert(s, &format!("{key}-invalid"), "These saved settings are invalid. This section can’t be saved. The values below are not active settings."));
    }
    for (field, input) in FIELDS.iter().zip(&editor.inputs) {
        if field.section == group.section {
            body = body.child(
                theme::id_field_changed(
                    t,
                    field.key,
                    field.label,
                    input,
                    field.edit,
                    move |s, _| {
                        s.settings.render_options.forms[index].edited();
                    },
                )
                .disabled(disabled),
            );
        }
    }
    let draft = &editor.draft;
    let toggle = |key, label, checked, field| switch(s, index, key, label, checked, field);
    body = match group.section {
        RenderSection::Spine => body.child(toggle(
            "render-spine-idle",
            "Idle animation",
            draft.spine.idle_animation_enabled,
            |v| &mut v.spine.idle_animation_enabled,
        )),
        RenderSection::Live2d => {
            let live = &draft.live2d;
            body.child(toggle(
                "render-live2d-idle",
                "Idle animation",
                live.live2d_idle_animation_enabled,
                |v| &mut v.live2d.live2d_idle_animation_enabled,
            ))
            .child(toggle(
                "render-live2d-focus",
                "Disable ambient gaze",
                live.live2d_disable_focus,
                |v| &mut v.live2d.live2d_disable_focus,
            ))
            .child(toggle(
                "render-live2d-blink",
                "Automatic blinking",
                live.live2d_auto_blink_enabled,
                |v| &mut v.live2d.live2d_auto_blink_enabled,
            ))
            .child(toggle(
                "render-live2d-force-blink",
                "Override animated blinks",
                live.live2d_force_auto_blink_enabled,
                |v| &mut v.live2d.live2d_force_auto_blink_enabled,
            ))
            .child(toggle(
                "render-live2d-shadow",
                "Drop shadow",
                live.live2d_shadow_enabled,
                |v| &mut v.live2d.live2d_shadow_enabled,
            ))
        }
        RenderSection::Mmd => body.child(toggle(
            "render-mmd-idle",
            "Idle animation",
            draft.mmd.mmd_idle_animation_enabled,
            |v| &mut v.mmd.mmd_idle_animation_enabled,
        )),
        RenderSection::StageWindow => body.child(toggle(
            "render-window-visible",
            "Show character on stage",
            draft.visible,
            |v| &mut v.visible,
        )),
        RenderSection::StageModel | RenderSection::Positioning => unreachable!(),
    };
    if form.stale {
        body = body.child(alert(
            s,
            &format!("{key}-save-error"),
            "Saved values changed. Discard this draft and reload before editing again.",
        ));
    } else if let Some(label) = form.invalid {
        body = body.child(alert(
            s,
            &format!("{key}-number-error"),
            &format!("Enter a valid number for {label}. FPS must be a whole number."),
        ));
    } else if form.status == Status::Rejected {
        body = body.child(alert(
            s,
            &format!("{key}-save-error"),
            "Could not save these settings. Your changes are still here. Try again.",
        ));
    } else if form.status == Status::Saved {
        body = body.child(
            theme::hint(t, &format!("{} saved.", group.title))
                .key(format!("{key}-saved"))
                .role("status"),
        );
    }
    if form.dirty() {
        body = body.child(
            theme::button(
                t,
                &format!("{key}-discard"),
                "Discard this draft and reload",
                move |s| discard(s, index),
            )
            .disabled(saving(s)),
        );
    }
    let label = if editor.saving == Some(index) {
        "Saving…".to_owned()
    } else {
        format!("Save {}", group.title)
    };
    body.child(
        theme::primary(t, &format!("{key}-save"), &label, move |s| save(s, index))
            .disabled(disabled),
    )
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.settings.render_options;
    let mut body = col().key("rendering-options").w_full().gap(20.);
    if editor.load_failed {
        body = body
            .child(alert(
                s,
                "render-load-error",
                "Could not load rendering options.",
            ))
            .child(theme::button(t, "render-retry", "Retry", refresh));
    }
    let Some(loaded) = editor.loaded.as_ref() else {
        return if editor.load_failed {
            body
        } else {
            body.child(theme::hint(t, "Loading rendering options…").role("status"))
        };
    };
    let model = if loaded.model_id.is_empty() {
        "No stage default"
    } else {
        &loaded.model_id
    };
    body = body.child(
        col()
            .w_full()
            .gap(8.)
            .child(theme::title(t, "Stage model").level(2))
            .child(theme::hint(t, model).key("render-stage-model"))
            .child(
                theme::hint(t, &format!("Known models: {}", loaded.known_models))
                    .key("render-model-count"),
            )
            .child(
                theme::hint(t, &format!("Per-model placements: {}", loaded.placements))
                    .key("render-placement-count"),
            )
            .child(theme::hint(
                t,
                "Change the default in Display Models. A character’s own model takes priority.",
            )),
    );
    if !loaded.valid(RenderSection::StageModel) {
        body = body.child(alert(
            s,
            "render-model-invalid",
            "The saved stage model is invalid. No default can be selected here.",
        ));
    }
    if !loaded.valid(RenderSection::Positioning) {
        body = body.child(alert(
            s,
            "render-positioning-invalid",
            "Saved model placements are invalid. They won’t be changed here.",
        ));
    }
    if GROUPS.iter().any(|group| !loaded.valid(group.section))
        || !loaded.valid(RenderSection::StageModel)
        || !loaded.valid(RenderSection::Positioning)
    {
        body = body.child(
            theme::button(t, "render-reload", "Reload saved settings", refresh).disabled(saving(s)),
        );
    }
    body = body.child(theme::hint(t, "Save each section separately. Values outside the ranges are adjusted on save. Automatic frame rate targets 30 FPS; the highest target is 120 FPS."));
    for index in 0..GROUPS.len() {
        body = body.child(section(s, index, loaded));
    }
    body
}
