// SPDX-License-Identifier: MIT

use anima_core::settings::{
    CONTROL_STRIP_BUTTON_CATALOG, ControlStripButton, ControlStripDockedEdge as Edge,
    ControlStripSettings,
};
use rune::{El, col, row};

use crate::{
    State,
    theme::{self, Selected},
};

// Only actions mounted by the stage belong here. A partial saved catalog keeps its
// own order; missing actions are offered, switched off, in this order.
const ACTIONS: [(&str, &str); 9] = [
    ("stage", "Show or hide character"),
    ("caption", "Captions"),
    ("chat", "Chat"),
    ("actor", "Characters"),
    ("mic", "Microphone"),
    ("stage-atmosphere", "Background"),
    ("settings", "Settings"),
    ("edit", "Edit controls"),
    ("collapse", "Collapse"),
];

pub(super) const DEFAULT: [&str; 2] = ["mic", "chat"];

pub(super) fn compact(settings: &ControlStripSettings) -> bool {
    settings.buttons.len() == CONTROL_STRIP_BUTTON_CATALOG.len()
        && settings
            .buttons
            .iter()
            .zip(CONTROL_STRIP_BUTTON_CATALOG)
            .all(|(row, default)| {
                row.id == default.id
                    && row.enabled == default.enabled
                    && row.label == default.label
                    && row.icon == default.icon
            })
}

fn index(id: &str) -> Option<usize> {
    let canonical = match id {
        "actor-characters" => "actor",
        "atmosphere" => "stage-atmosphere",
        "layout" => "edit",
        other => other,
    };
    ACTIONS.iter().position(|(id, _)| *id == canonical)
}

pub(super) fn action(id: &str) -> Option<&'static str> {
    index(id).map(|i| ACTIONS[i].0)
}

fn new_button(i: usize) -> ControlStripButton {
    let (id, label) = ACTIONS[i];
    let default = CONTROL_STRIP_BUTTON_CATALOG
        .iter()
        .find(|entry| action(entry.id) == Some(id));
    ControlStripButton {
        id: id.into(),
        enabled: false,
        label: default.map_or(label, |entry| entry.label).into(),
        icon: default.map_or("", |entry| entry.icon).into(),
    }
}

// Order contains stable ACTIONS indices, never indices into a persisted list.
// Inclusion stays attached to the action even while its row is moving.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Layout {
    edge: Edge,
    collapsed: bool,
    order: [usize; ACTIONS.len()],
    included: [bool; ACTIONS.len()],
}

fn order<'a>(ids: impl IntoIterator<Item = &'a str>) -> [usize; ACTIONS.len()] {
    let mut rank = [usize::MAX; ACTIONS.len()];
    for (pos, id) in ids.into_iter().enumerate() {
        if let Some(i) = index(id) {
            rank[i] = rank[i].min(pos);
        }
    }
    let mut order = std::array::from_fn(|i| i);
    order.sort_by_key(|&i| rank[i]);
    order
}

impl Layout {
    fn defaults() -> Self {
        Self {
            edge: Edge::Right,
            collapsed: false,
            order: order(DEFAULT),
            included: ACTIONS.map(|(id, _)| DEFAULT.contains(&id)),
        }
    }

    fn read(settings: &ControlStripSettings) -> Self {
        let visible = super::control_ids(settings);
        Self {
            edge: settings.docked_edge,
            collapsed: settings.collapsed,
            order: if compact(settings) {
                order(DEFAULT)
            } else {
                order(settings.buttons.iter().map(|button| button.id.as_str()))
            },
            included: ACTIONS.map(|(id, _)| visible.contains(&id)),
        }
    }
}

#[derive(Clone, Copy)]
struct Draft {
    original: Layout,
    current: Layout,
}

impl Draft {
    fn read(settings: &ControlStripSettings) -> Self {
        let original = Layout::read(settings);
        Self {
            original,
            current: original,
        }
    }

    fn apply(self, settings: &mut ControlStripSettings) {
        let Self { original, current } = self;
        if original.edge != current.edge {
            settings.docked_edge = current.edge;
        }
        if original.collapsed != current.collapsed {
            settings.collapsed = current.collapsed;
        }
        if original.order == current.order && original.included == current.included {
            return;
        }

        // Only a catalog edit should materialize the compact desktop defaults.
        // Read untouched visibility and order from the write worker's latest copy.
        let latest = Layout::read(settings);
        let was_compact = compact(settings);
        let order = if original.order == current.order {
            latest.order
        } else {
            current.order
        };
        let mut present = [false; ACTIONS.len()];
        settings.buttons.retain(|button| {
            index(&button.id).is_none_or(|i| !std::mem::replace(&mut present[i], true))
        });
        for i in order {
            if !present[i] {
                settings.buttons.push(new_button(i));
            }
        }

        // Swap complete rows, leaving unsupported rows in their own slots. The
        // first saved spelling of an alias owns its metadata and extensions.
        let mut slot = 0;
        for i in order {
            while index(&settings.buttons[slot].id).is_none() {
                slot += 1;
            }
            let offset = settings.buttons[slot..]
                .iter()
                .position(|row| index(&row.id) == Some(i))
                .expect("each supported action has one catalog row");
            settings.buttons.swap(slot, slot + offset);
            let button = &mut settings.buttons[slot];
            if original.included[i] != current.included[i] {
                let included = current.included[i];
                button.enabled = included;
                settings.enabled_buttons.insert(button.id.clone(), included);
                if let Some(value) = settings.enabled_buttons.get_mut(ACTIONS[i].0) {
                    *value = included;
                }
            } else if was_compact {
                button.enabled = latest.included[i];
            }
            slot += 1;
        }
    }
}

#[derive(Default)]
pub(crate) struct StripEditor {
    generation: u64,
    draft: Option<Draft>,
    saving: bool,
    saved: bool,
    error: Option<&'static str>,
}

impl StripEditor {
    fn edit(&mut self, change: impl FnOnce(&mut Layout)) {
        if !self.saving
            && let Some(draft) = &mut self.draft
        {
            let previous = draft.current;
            change(&mut draft.current);
            if draft.current != previous {
                self.error = None;
                self.saved = false;
            }
        }
    }
}

pub(crate) fn leave(s: &mut State) {
    let editor = &mut s.stage.strip_editor;
    // A submitted write belongs to the profile. Reopening before it settles
    // must not start a competing read of its pre-commit value.
    if !editor.saving {
        *editor = StripEditor {
            generation: editor.generation.wrapping_add(1),
            ..Default::default()
        };
    }
}

pub(crate) fn open(s: &mut State) {
    if s.stage.strip_editor.saving {
        return;
    }
    leave(s);
    let generation = s.stage.strip_editor.generation;
    s.task(
        |handle| async move { handle.settings::<ControlStripSettings>().await },
        move |s, result| {
            let editor = &mut s.stage.strip_editor;
            if editor.generation != generation {
                return;
            }
            match result {
                Ok(settings) => editor.draft = Some(Draft::read(&settings)),
                Err(_) => editor.error = Some("Stage controls could not be loaded. Try again."),
            }
        },
    );
}

pub(crate) fn committing(s: &State) -> bool {
    s.stage.strip_editor.saving
}

#[cfg(feature = "ui-test")]
pub(crate) fn ready(s: &State) -> bool {
    s.stage.strip_editor.draft.is_some()
}

fn save(s: &mut State) {
    let editor = &mut s.stage.strip_editor;
    let Some(draft) = editor.draft else {
        return;
    };
    if editor.saving || draft.original == draft.current {
        return;
    }
    editor.saving = true;
    editor.error = None;
    editor.saved = false;
    s.task(
        move |handle| async move {
            handle.update::<ControlStripSettings>(move |strip| draft.apply(strip)).await
        },
        |s, result| {
            let editor = &mut s.stage.strip_editor;
            editor.saving = false;
            match result {
                Ok(settings) => {
                    editor.draft = Some(Draft::read(&settings));
                    editor.saved = true;
                    s.stage.strip = settings;
                    super::refresh_strip(s);
                }
                Err(_) => editor.error = Some("Stage controls could not be saved. Your edits are still here. Try saving again."),
            }
        },
    );
}

fn control(s: &State, pos: usize, i: usize, included: bool) -> El {
    let (id, label) = ACTIONS[i];
    let t = &s.theme;
    let saving = s.stage.strip_editor.saving;
    let toggle = theme::button(
        t,
        &format!("strip-toggle-{id}"),
        &format!(
            "{}. {label} · {}",
            pos + 1,
            if included { "On" } else { "Off" }
        ),
        move |s| {
            s.stage
                .strip_editor
                .edit(|draft| draft.included[i] = !draft.included[i])
        },
    )
    .role("switch")
    .checked(included)
    .disabled(saving)
    .grow(1.0);
    let movement = |direction: &'static str, title: &'static str, delta: isize| {
        let key = format!("strip-{direction}-{id}");
        let blocked = pos
            .checked_add_signed(delta)
            .is_none_or(|to| to >= ACTIONS.len());
        theme::tx_button(t, &key, title, move |s, tx| {
            s.stage.strip_editor.edit(|draft| {
                let Some(from) = draft.order.iter().position(|&action| action == i) else {
                    return;
                };
                let Some(to) = from
                    .checked_add_signed(delta)
                    .filter(|&to| to < ACTIONS.len())
                else {
                    return;
                };
                draft.order.swap(from, to);
                let focus = if to == 0 || to == ACTIONS.len() - 1 {
                    format!("strip-toggle-{id}")
                } else {
                    format!("strip-{direction}-{id}")
                };
                tx.scroll_into_view(focus.clone());
                tx.focus(focus, true);
            });
        })
        .label(format!("Move {label} {direction}"))
        .disabled(saving || blocked)
    };
    row()
        .key(format!("strip-row-{id}"))
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .gap(8.0)
        .center_y()
        .child(toggle)
        .child(
            row()
                .gap(8.0)
                .child(movement("up", "Up", -1))
                .child(movement("down", "Down", 1)),
        )
}

pub(crate) fn view(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.stage.strip_editor;
    let mut body = col().w_full().min_w(0.0).gap(12.0);
    let Some(draft) = &editor.draft else {
        return if let Some(error) = editor.error {
            body.child(
                theme::hint(t, error)
                    .key("strip-error")
                    .role("alert")
                    .color(t.danger),
            )
            .child(theme::button(t, "strip-retry", "Retry", open))
        } else {
            body.child(theme::hint(t, "Loading stage controls…").role("status"))
        };
    };
    let value = &draft.current;
    let mut edges = row().w_full().min_w(0.0).flex_wrap().gap(8.0);
    for (edge, id, name) in [
        (Edge::Left, "left", "Left"),
        (Edge::Right, "right", "Right"),
        (Edge::Top, "top", "Top"),
        (Edge::Bottom, "bottom", "Bottom"),
    ] {
        let selected = value.edge == edge;
        edges = edges.child(
            theme::button(t, &format!("strip-edge-{id}"), name, move |s| {
                s.stage.strip_editor.edit(|draft| draft.edge = edge);
            })
            .selected(selected)
            .disabled(editor.saving)
            .grow(1.0)
            .border(
                if selected { 2.0 } else { 1.0 },
                if selected { t.accent } else { t.border },
            ),
        );
    }
    body = body
        .child(theme::hint(t, "Docked edge"))
        .child(edges)
        .child(theme::button(t, "strip-collapsed", if value.collapsed { "Collapsed · On" } else { "Collapsed · Off" }, |s| {
            s.stage.strip_editor.edit(|draft| draft.collapsed = !draft.collapsed);
        }).role("switch").checked(value.collapsed).disabled(editor.saving))
        .child(theme::hint(t, "Choose which controls appear on the stage. Hidden controls keep their place. Expand a collapsed strip on the stage."));
    for (pos, &i) in value.order.iter().enumerate() {
        body = body.child(control(s, pos, i, value.included[i]));
    }
    body = body.child(
        theme::button(t, "strip-reset", "Reset to defaults", |s| {
            s.stage
                .strip_editor
                .edit(|draft| *draft = Layout::defaults());
        })
        .disabled(editor.saving),
    );
    if let Some(error) = editor.error {
        body = body.child(
            theme::hint(t, error)
                .key("strip-error")
                .role("alert")
                .color(t.danger),
        );
    } else if editor.saved {
        body = body.child(
            theme::hint(t, "Stage controls saved.")
                .key("strip-saved")
                .role("status"),
        );
    }
    body.child(
        row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(8.0)
            .child(theme::button(t, "strip-cancel", "Cancel", State::back).disabled(editor.saving))
            .child(
                theme::primary(
                    t,
                    "strip-save",
                    if editor.saving {
                        "Saving…"
                    } else {
                        "Save controls"
                    },
                    save,
                )
                .disabled(editor.saving || draft.original == draft.current)
                .grow(1.0),
            ),
    )
}
