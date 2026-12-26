// SPDX-License-Identifier: MIT
//! Browse mappings independently of the stage default. Neither action edits a card.

use anima_runtime::models::{
    Aura, CapabilityKind, ModelCatalog, ModelChange, ModelEditError, ModelEntry, ModelMappings,
    ModelTarget,
};
use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{Field, TextInput};

use crate::settings::discover;
use crate::theme::Selected;
use crate::{State, theme};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Emotions,
    Motions,
    Outfits,
    Effects,
}

#[derive(Default)]
pub(crate) struct ModelEditor {
    generation: u64,
    busy: bool,
    saving: bool,
    requested: Option<String>,
    // A Display Models visit may edit only the descriptor the user saw there.
    reviewed: Option<ModelTarget>,
    catalog: Option<ModelCatalog>,
    error: Option<ModelEditError>,
    saved: Option<String>,
    choosing: bool,
    tab: Tab,
    show_all: bool,
    renamed_only: bool,
    rename: Option<usize>,
    label: TextEdit,
    remove: Option<usize>,
    name: TextEdit,
    tag: TextEdit,
    meshes: TextEdit,
    words: [TextEdit; 4],
}

impl ModelEditor {
    fn model(&self) -> Option<&ModelMappings> {
        self.catalog.as_ref()?.selected.as_ref()
    }

    fn edited(&mut self) {
        self.error = None;
        self.saved = None;
    }

    fn close_edit(&mut self) {
        self.rename = None;
        self.label = TextEdit::default();
        self.remove = None;
        self.edited();
    }
}

pub(crate) fn committing(s: &State) -> bool {
    s.stage.model_editor.saving
}

pub(crate) fn leave(s: &mut State) {
    let editor = &mut s.stage.model_editor;
    // Reads and local drafts belong to the route. An admitted write belongs
    // to the profile and may outlive this visit, but never supplies its UI.
    *editor = ModelEditor {
        generation: editor.generation.wrapping_add(1),
        saving: editor.saving,
        ..Default::default()
    };
}

pub(crate) fn back(s: &mut State) -> bool {
    let editor = &mut s.stage.model_editor;
    if editor.busy {
        return false;
    }
    if editor.choosing {
        editor.choosing = false;
    } else if editor.rename.is_some() || editor.remove.is_some() {
        editor.close_edit();
    } else {
        return false;
    }
    true
}

pub(crate) fn open(s: &mut State) {
    load(s, None, None);
}

pub(crate) fn open_review(s: &mut State, entry: ModelEntry) {
    load(s, Some(entry.id), Some(entry.target));
}

pub(crate) fn reviewed(s: &State) -> Option<&ModelTarget> {
    s.stage.model_editor.reviewed.as_ref()
}

fn load(s: &mut State, requested: Option<String>, reviewed: Option<ModelTarget>) {
    leave(s);
    let editor = &mut s.stage.model_editor;
    let generation = editor.generation;
    editor.requested = requested.clone();
    editor.reviewed = reviewed;
    editor.busy = true;
    if editor.saving {
        // Do not race a reopened editor's read against the pending commit.
        return;
    }
    let card_id = s.card_id.clone();
    s.task(
        move |h| async move {
            let id = if requested.is_some() || card_id.is_empty() {
                requested
            } else {
                // A missing card reference must not silently edit the global model.
                // Inline assets take precedence over a stale catalog mirror on the card.
                let card = h
                    .card(&card_id)
                    .await
                    .map_err(|_| ModelEditError::Storage)?
                    .ok_or(ModelEditError::Conflict)?;
                let document =
                    serde_json::from_str(&card.document).map_err(|_| ModelEditError::Storage)?;
                match super::card_model(&document) {
                    super::CardModel::Inline(..) | super::CardModel::NoBody => Some(String::new()),
                    super::CardModel::Catalog(id) => Some(id.to_owned()),
                    super::CardModel::Invalid => return Err(ModelEditError::Conflict),
                    super::CardModel::Profile => None,
                }
            };
            h.model_catalog(id).await
        },
        move |s, result| {
            let editor = &mut s.stage.model_editor;
            if generation != editor.generation {
                return;
            }
            editor.busy = false;
            match result {
                Ok(catalog) => {
                    if let Some(target) = &editor.reviewed
                        && !catalog
                            .selected
                            .as_ref()
                            .is_some_and(|model| model.target.same_descriptor(target))
                    {
                        editor.error = Some(ModelEditError::Conflict);
                        return;
                    }
                    // Pin an actual requested ID, even if missing. An initial
                    // empty profile has no target to pin: Reload must discover
                    // its first selection. Explicit browsing stays unselected.
                    if !catalog.selected_id.is_empty() {
                        editor.requested = Some(catalog.selected_id.clone());
                    }
                    editor.catalog = Some(catalog);
                }
                Err(error) => editor.error = Some(error),
            }
        },
    );
}

fn reload(s: &mut State) {
    let editor = &mut s.stage.model_editor;
    if !editor.busy {
        let requested = editor.requested.take();
        let reviewed = editor.reviewed.take();
        load(s, requested, reviewed);
    }
}

fn save(s: &mut State, change: ModelChange) {
    let editor = &mut s.stage.model_editor;
    if editor.busy {
        return;
    }
    let Some(model) = editor.model() else { return };
    let target = model.target.clone();
    let generation = editor.generation;
    let set_default = matches!(change, ModelChange::SetStageDefault);
    let added = matches!(change, ModelChange::AddOutfit { .. });
    let bound = match &change {
        ModelChange::Bind(aura, _) => Some(*aura),
        _ => None,
    };
    editor.edited();
    editor.busy = true;
    editor.saving = true;
    // The visible counts and toggles always describe the last committed row.
    // Keep input drafts independent until this particular change is accepted.
    s.task(
        move |h| async move { h.edit_model(target, change).await },
        move |s, result| {
            let editor = &mut s.stage.model_editor;
            editor.saving = false;
            if editor.generation != generation {
                if editor.busy {
                    let requested = editor.requested.take();
                    let reviewed = editor.reviewed.take();
                    load(s, requested, reviewed);
                }
                return;
            }
            editor.busy = false;
            match result {
                Ok(catalog) => {
                    // Only a receipt for our own exact edit can advance a pinned revision.
                    if let (Some(reviewed), Some(model)) = (&mut editor.reviewed, &catalog.selected)
                    {
                        reviewed.clone_from(&model.target);
                    }
                    editor.generation = editor.generation.wrapping_add(1);
                    editor.catalog = Some(catalog);
                    editor.close_edit();
                    if added {
                        editor.name = TextEdit::default();
                        editor.tag = TextEdit::default();
                        editor.meshes = TextEdit::default();
                    }
                    if let Some(aura) = bound {
                        editor.words[aura as usize] = TextEdit::default();
                    }
                    editor.saved = if set_default {
                        editor
                            .model()
                            .map(|model| format!("Selected {} as the stage default.", model.name))
                    } else {
                        Some("Model mappings saved.".into())
                    };
                }
                Err(error) => editor.error = Some(error),
            }
        },
    );
}

fn rename(s: &mut State) {
    let editor = &s.stage.model_editor;
    let (Some(index), Some(model)) = (editor.rename, editor.model()) else {
        return;
    };
    let (kind, rows) = match editor.tab {
        Tab::Emotions => (CapabilityKind::Expression, &model.expressions),
        Tab::Motions => (CapabilityKind::Motion, &model.motions),
        _ => return,
    };
    if let Some(item) = rows.get(index) {
        let change = ModelChange::Rename(kind, item.raw_key.clone(), editor.label.text.clone());
        save(s, change);
    }
}

fn add_outfit(s: &mut State) {
    let editor = &s.stage.model_editor;
    let change = ModelChange::AddOutfit {
        name: editor.name.text.clone(),
        tag: editor.tag.text.clone(),
        meshes: editor
            .meshes
            .text
            .split(',')
            .map(str::trim)
            .filter(|mesh| !mesh.is_empty())
            .map(str::to_owned)
            .collect(),
    };
    save(s, change);
}

fn bind(s: &mut State, aura: Aura) {
    let word = s.stage.model_editor.words[aura as usize].text.clone();
    save(s, ModelChange::Bind(aura, word));
}

fn actions() -> El {
    row().w_full().min_w(0.).flex_wrap().gap(8.)
}

fn panel(t: &theme::Theme) -> El {
    col()
        .w_full()
        .min_w(0.)
        .gap(10.)
        .padding(14.)
        .radius(12.)
        .fill(t.surface)
}

fn changed(s: &mut State, _: &mut Tx) {
    s.stage.model_editor.edited();
}

fn submit_field(
    s: &State,
    key: &str,
    label: &str,
    value: &TextEdit,
    edit: impl Fn(&mut State) -> &mut TextEdit + 'static,
    submit: impl Fn(&mut State) + 'static,
) -> El {
    let kit = &s.theme.kit;
    let input = TextInput::new(value)
        .label(label)
        .width(None)
        .on_edit(edit)
        .on_change(changed)
        .on_submit(move |s: &mut State, _| submit(s))
        .disabled(s.stage.model_editor.busy)
        .build(kit)
        .key(key);
    Field::new()
        .label(label)
        .control(input)
        .build(kit)
        .key(format!("{key}-field"))
}

fn tabs(s: &State, model: &ModelMappings) -> El {
    let editor = &s.stage.model_editor;
    let mut tabs = actions();
    for (tab, key, label) in [
        (
            Tab::Emotions,
            "model-emotions",
            format!(
                "Emotions ({}/{})",
                model.expressions.iter().filter(|c| c.usable).count(),
                model.expressions.len()
            ),
        ),
        (
            Tab::Motions,
            "model-motions",
            format!(
                "Motions ({}/{})",
                model.motions.iter().filter(|c| c.usable).count(),
                model.motions.len()
            ),
        ),
        (
            Tab::Outfits,
            "model-outfits",
            format!("Outfits ({})", model.outfits.len()),
        ),
        (
            Tab::Effects,
            "model-vfx",
            format!("VFX & Auras ({})", Aura::ALL.len()),
        ),
    ] {
        if (tab == Tab::Motions && model.motions.is_empty())
            || (tab == Tab::Outfits && !model.target.supports_outfits())
            || (tab == Tab::Effects && !model.target.supports_vfx())
        {
            continue;
        }
        let press = move |s: &mut State| {
            let editor = &mut s.stage.model_editor;
            editor.close_edit();
            editor.tab = tab;
        };
        let selected = editor.tab == tab;
        let button = if selected {
            theme::primary(&s.theme, key, &label, press)
        } else {
            theme::button(&s.theme, key, &label, press)
        };
        tabs = tabs.child(button.selected(selected).disabled(editor.busy));
    }
    tabs
}

fn capabilities(s: &State, model: &ModelMappings) -> El {
    let t = &s.theme;
    let editor = &s.stage.model_editor;
    let (kind, rows, empty) = if editor.tab == Tab::Emotions {
        (
            CapabilityKind::Expression,
            &model.expressions,
            "No expressions match filters.",
        )
    } else {
        (
            CapabilityKind::Motion,
            &model.motions,
            "No motions match filters.",
        )
    };
    let mut filters = actions();
    for (key, label, all) in [
        ("model-usable", "Usable", false),
        ("model-all", "All", true),
    ] {
        let press = move |s: &mut State| {
            let editor = &mut s.stage.model_editor;
            editor.close_edit();
            editor.show_all = all;
        };
        let selected = editor.show_all == all;
        let button = if selected {
            theme::primary(t, key, label, press)
        } else {
            theme::button(t, key, label, press)
        };
        filters = filters.child(button.role("radio").checked(selected).disabled(editor.busy));
    }
    filters = filters.child(
        theme::button(
            t,
            "model-renamed",
            if editor.renamed_only {
                "Renamed only · On"
            } else {
                "Renamed only · Off"
            },
            |s| {
                let editor = &mut s.stage.model_editor;
                editor.close_edit();
                editor.renamed_only = !editor.renamed_only;
            },
        )
        .role("switch")
        .checked(editor.renamed_only)
        .disabled(editor.busy),
    );
    let mut body = col().w_full().gap(12.).child(filters);
    let mut found = false;
    for (index, item) in rows.iter().enumerate() {
        if (!editor.show_all && !item.usable) || (editor.renamed_only && item.label == item.raw_key)
        {
            continue;
        }
        found = true;
        let mut card = panel(t)
            .child(
                text(&item.label)
                    .key(format!("model-capability-{index}"))
                    .font(t.kit.ty.ui_medium)
                    .color(t.text)
                    .wrap(),
            )
            .child(theme::hint(t, &format!("Raw key: {}", item.raw_key)));
        if editor.rename == Some(index) {
            card = card
                .child(submit_field(
                    s,
                    "model-label",
                    "Display label",
                    &editor.label,
                    |s| &mut s.stage.model_editor.label,
                    rename,
                ))
                .child(theme::hint(t, "Leave blank to use the raw key."))
                .child(
                    actions()
                        .child(
                            theme::primary(t, "model-save-label", "Save label", rename)
                                .disabled(editor.busy),
                        )
                        .child(
                            theme::tx_button(t, "model-cancel-label", "Cancel", move |s, tx| {
                                s.stage.model_editor.close_edit();
                                tx.focus_when_shown(format!("model-rename-{index}"), true);
                            })
                            .disabled(editor.busy),
                        ),
                );
        } else {
            let key = item.raw_key.clone();
            let usable = item.usable;
            let unavailable = editor.busy || editor.rename.is_some();
            card = card.child(
                actions()
                    .child(
                        theme::button(
                            t,
                            &format!("model-use-{index}"),
                            if usable { "Enabled" } else { "Disabled" },
                            move |s| {
                                save(s, ModelChange::SetUsable(kind, key.clone(), !usable));
                            },
                        )
                        .role("switch")
                        .label(format!("Use {}", item.label))
                        .checked(usable)
                        .disabled(unavailable),
                    )
                    .child(
                        theme::tx_button(
                            t,
                            &format!("model-rename-{index}"),
                            "Rename",
                            move |s, tx| {
                                let editor = &mut s.stage.model_editor;
                                let Some(model) = editor.model() else { return };
                                let rows = if kind == CapabilityKind::Expression {
                                    &model.expressions
                                } else {
                                    &model.motions
                                };
                                let Some(item) = rows.get(index) else { return };
                                let label = item.label.clone();
                                editor.edited();
                                editor.rename = Some(index);
                                editor.label.replace_text(label);
                                tx.scroll_into_view("model-label");
                                tx.focus_when_shown_in("model-label", "input", true);
                            },
                        )
                        .label(format!("Rename {}", item.label))
                        .disabled(unavailable),
                    ),
            );
        }
        body = body.child(card);
    }
    if !found {
        body = body.child(
            theme::hint(
                t,
                if rows.is_empty() {
                    "This model has no saved expressions."
                } else {
                    empty
                },
            )
            .key("model-no-matches"),
        );
        if !rows.is_empty() {
            body = body.child(
                theme::button(t, "model-show-all", "Show all", |s| {
                    let editor = &mut s.stage.model_editor;
                    editor.show_all = true;
                    editor.renamed_only = false;
                })
                .disabled(editor.busy),
            );
        }
    }
    body
}

fn outfits(s: &State, model: &ModelMappings) -> El {
    let t = &s.theme;
    let editor = &s.stage.model_editor;
    let mut body = col().w_full().gap(12.).child(theme::hint(
        t,
        "Model slots only. This does not change the character’s wardrobe or switch live meshes.",
    ));
    if model.outfits.is_empty() {
        body = body.child(theme::hint(t, "No outfit slots yet.").key("model-no-outfits"));
    }
    for (index, slot) in model.outfits.iter().enumerate() {
        let name = if slot.name.trim().is_empty() {
            "Untitled outfit"
        } else {
            &slot.name
        };
        let meshes = slot.meshes.as_deref().unwrap_or_default();
        let mut card = panel(t)
            .child(text(name).font(t.kit.ty.ui_medium).color(t.text).wrap())
            .child(theme::hint(
                t,
                &format!("{} meshes · {}", meshes.len(), meshes.join(", ")),
            ));
        if let Some(tag) = slot.tag.as_deref().filter(|tag| !tag.is_empty()) {
            card = card.child(theme::hint(t, tag));
        }
        let enabled = slot.default_enabled.unwrap_or(false);
        let locked = editor.busy || editor.remove.is_some();
        if editor.remove == Some(index) {
            card = card
                .child(theme::hint(t, "Delete this outfit slot from the model?"))
                .child(
                    actions()
                        .child(
                            theme::button(t, "model-confirm-outfit", "Delete slot", move |s| {
                                save(s, ModelChange::RemoveOutfit(index))
                            })
                            .disabled(editor.busy),
                        )
                        .child(
                            theme::button(t, "model-cancel-outfit", "Cancel", |s| {
                                s.stage.model_editor.close_edit()
                            })
                            .disabled(editor.busy),
                        ),
                );
        } else {
            card = card.child(
                actions()
                    .child(
                        theme::button(
                            t,
                            &format!("model-outfit-default-{index}"),
                            if enabled {
                                "Default · On"
                            } else {
                                "Default · Off"
                            },
                            move |s| save(s, ModelChange::SetOutfitDefault(index, !enabled)),
                        )
                        .role("switch")
                        .checked(enabled)
                        .label(format!("Enable {name} by default"))
                        .disabled(locked),
                    )
                    .child(
                        theme::button(
                            t,
                            &format!("model-outfit-delete-{index}"),
                            "Delete",
                            move |s| {
                                s.stage.model_editor.edited();
                                s.stage.model_editor.remove = Some(index);
                            },
                        )
                        .label(format!("Delete {name}"))
                        .disabled(locked),
                    ),
            );
        }
        body = body.child(card);
    }
    let locked = editor.busy || editor.remove.is_some();
    body.child(
        panel(t)
            .child(
                theme::field_changed(
                    t,
                    "model-outfit-name",
                    "Outfit name",
                    &editor.name,
                    |s| &mut s.stage.model_editor.name,
                    changed,
                )
                .disabled(locked),
            )
            .child(
                theme::field_changed(
                    t,
                    "model-outfit-tag",
                    "Tag (optional)",
                    &editor.tag,
                    |s| &mut s.stage.model_editor.tag,
                    changed,
                )
                .disabled(locked),
            )
            .child(
                theme::field_changed(
                    t,
                    "model-outfit-meshes",
                    "Meshes, separated by commas",
                    &editor.meshes,
                    |s| &mut s.stage.model_editor.meshes,
                    changed,
                )
                .disabled(locked),
            )
            .child(
                theme::primary(t, "model-outfit-add", "Add outfit", add_outfit).disabled(locked),
            ),
    )
}

fn effects(s: &State, model: &ModelMappings) -> El {
    let t = &s.theme;
    let editor = &s.stage.model_editor;
    let mut body = col().w_full().gap(12.).child(theme::hint(
        t,
        "Edit saved keywords. This does not preview or run an effect.",
    ));
    for aura in Aura::ALL {
        let key = aura.key();
        let label = match aura {
            Aura::Fire => "Fire Boost",
            Aura::Electric => "Electric Boost",
            Aura::Magic => "Magic Boost",
            Aura::Verdant => "Verdant Boost",
        };
        let mut card = panel(t).child(text(label).font(t.kit.ty.ui_medium).color(t.text));
        let mut chips = actions();
        for (index, word) in model.keywords(aura).iter().enumerate() {
            let keyword = word.clone();
            chips = chips.child(
                theme::button(
                    t,
                    &format!("model-keyword-{key}-{index}"),
                    &format!("{word} ×"),
                    move |s| {
                        save(s, ModelChange::Unbind(aura, keyword.clone()));
                    },
                )
                .label(format!("Remove {word} from {label}"))
                .disabled(editor.busy),
            );
        }
        card = card
            .child(chips)
            .child(submit_field(
                s,
                &format!("model-input-{key}"),
                &format!("New keyword for {label}"),
                &editor.words[aura as usize],
                move |s| &mut s.stage.model_editor.words[aura as usize],
                move |s| bind(s, aura),
            ))
            .child(
                actions()
                    .child(
                        theme::primary(t, &format!("model-bind-{key}"), "Bind", move |s| {
                            bind(s, aura)
                        })
                        .label(format!("Bind keyword to {label}"))
                        .disabled(editor.busy),
                    )
                    .child(
                        theme::button(t, &format!("model-reset-{key}"), "Reset", move |s| {
                            save(s, ModelChange::Reset(aura))
                        })
                        .label(format!("Reset {label} keywords"))
                        .disabled(editor.busy),
                    ),
            );
        body = body.child(card);
    }
    body
}

pub(crate) fn view(s: &State) -> El {
    col()
        .key(format!("model-visit-{}", s.stage.model_editor.generation))
        .w_full()
        .min_w(0.)
        .child(editor_body(s))
}

fn editor_body(s: &State) -> El {
    let t = &s.theme;
    let editor = &s.stage.model_editor;
    let mut body = col().key("model-customizer").w_full().min_w(0.).gap(12.);
    let mut tools = actions().key("model-customizer-tools");
    if let (Some(catalog), Some(model)) = (&editor.catalog, editor.model()) {
        body = body.child(
            text(format!("{} · {}", model.name, catalog.selected_id))
                .key("model-customizer-selected")
                .font(t.kit.ty.ui_medium)
                .color(t.text)
                .wrap(),
        );
        if editor.reviewed.is_some() {
            body = body.child(theme::hint(
                t,
                "Editing this model’s mappings won’t select it. Go back to review the stage default.",
            ));
        } else if !editor.choosing {
            let is_default = catalog.default_id.as_ref() == Some(&catalog.selected_id);
            let generation = editor.generation;
            body = body.child(theme::hint(
                t,
                "The stage default applies only to characters without their own model.",
            ));
            tools = tools.child(
                theme::button(
                    t,
                    "model-stage-default",
                    if is_default {
                        "Stage default"
                    } else {
                        "Use as stage default"
                    },
                    move |s| {
                        if s.stage.model_editor.generation == generation {
                            save(s, ModelChange::SetStageDefault);
                        }
                    },
                )
                .selected(is_default)
                .disabled(
                    is_default || editor.busy || editor.rename.is_some() || editor.remove.is_some(),
                ),
            );
        }
        if editor.reviewed.is_none() && catalog.choices.len() > 1 {
            tools = tools.child(
                theme::button(
                    t,
                    "model-choose",
                    if editor.choosing {
                        "Cancel"
                    } else {
                        "Browse models"
                    },
                    |s| {
                        let editor = &mut s.stage.model_editor;
                        editor.edited();
                        editor.choosing = !editor.choosing;
                    },
                )
                .disabled(editor.busy),
            );
        }
    }
    body = body.child(tools.child(
        theme::button(t, "model-customizer-reload", "Reload", reload).disabled(editor.busy),
    ));
    if editor.busy {
        body = body.child(
            theme::hint(
                t,
                if editor.saving {
                    "Saving model settings…"
                } else {
                    "Loading model catalog…"
                },
            )
            .key("model-customizer-busy")
            .role("status"),
        );
    } else if let Some(error) = editor.error {
        let message = match (error, editor.catalog.is_some()) {
            (ModelEditError::Storage, true) => {
                "Model settings were not saved. Please retry.".to_owned()
            }
            (_, false) => discover::catalog_error(error),
            _ => error.to_string(),
        };
        body = body.child(if error == ModelEditError::Unsupported {
            theme::hint(t, &message)
                .key("model-customizer-empty")
                .role("status")
        } else {
            theme::hint(t, &message)
                .key("model-customizer-error")
                .color(t.danger)
                .role("alert")
        });
        if editor.reviewed.is_none()
            && editor.catalog.is_none()
            && matches!(error, ModelEditError::Mappings | ModelEditError::Conflict)
        {
            body = body.child(theme::button(t, "model-browse", "Browse catalog", |s| {
                load(s, Some(String::new()), None)
            }));
        }
    } else if let Some(message) = &editor.saved {
        body = body.child(
            theme::hint(t, message)
                .key("model-customizer-saved")
                .role("status"),
        );
    }
    let Some(catalog) = &editor.catalog else {
        return body;
    };
    if let Some(model) = &catalog.selected {
        if !editor.choosing {
            let content = match editor.tab {
                Tab::Emotions | Tab::Motions => capabilities(s, model),
                Tab::Outfits => outfits(s, model),
                Tab::Effects => effects(s, model),
            };
            return body
                .child(tabs(s, model).key("model-customizer-tabs"))
                .child(content.key("model-customizer-content"));
        }
    } else if catalog.default_id.is_none() {
        body = body.child(
            theme::hint(
                t,
                "The stage default could not be read. Check your model settings and reload.",
            )
            .key("model-customizer-error")
            .color(t.danger)
            .role("alert"),
        );
    } else {
        let message = if !catalog.selected_id.is_empty() {
            "The selected model is no longer in the catalog. No controls are available for it."
        } else if catalog.choices.is_empty() {
            "No models in this catalog. A model file alone does not supply editable mappings."
        } else {
            "Choose a model to edit its mappings or set the stage default."
        };
        body = body.child(
            theme::hint(t, message)
                .key("model-customizer-empty")
                .role("status"),
        );
    }
    if !catalog.choices.is_empty() && catalog.default_id.is_some() {
        body = body.child(
            theme::hint(
                t,
                "Opening a model does not switch the character or change the stage default.",
            )
            .key("model-customizer-choice-hint"),
        );
    }
    for (index, (id, name, format)) in catalog.choices.iter().enumerate() {
        let selected = id == &catalog.selected_id;
        let target = id.clone();
        let label = discover::format_label(format);
        let mut choice =
            panel(t)
                .key(format!("model-choice-{id}"))
                .child(discover::format_caption(
                    discover::format_icon(t, format),
                    text(format!("{name} · {label} · {id}"))
                        .color(t.text)
                        .font(t.kit.ty.ui_medium),
                ));
        if catalog.default_id.as_ref() == Some(id) {
            choice = choice.child(
                theme::hint(t, "Stage default").key(format!("model-default-indicator-{index}")),
            );
        }
        body = body.child(
            choice.child(
                theme::button(
                    t,
                    &format!("model-select-{index}"),
                    "Model settings",
                    move |s| load(s, Some(target.clone()), None),
                )
                .label(format!("Open {name}, {label}, model ID {id}"))
                .selected(selected)
                .disabled(editor.busy || catalog.default_id.is_none()),
            ),
        );
    }
    body
}

#[cfg(feature = "ui-test")]
pub(crate) fn ready(s: &State) -> bool {
    let editor = &s.stage.model_editor;
    !editor.busy
        && editor.error.is_none()
        && editor
            .model()
            .is_some_and(|model| !model.expressions.is_empty() && !model.motions.is_empty())
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use anima_core::settings::StageModelSettings;
    use anima_runtime::events::ActCue;
    use anima_types::CueKind;
    use serde_json::json;
    use std::time::{Duration, Instant};

    use crate::{Screen, settings, stage};

    fn until(ui: &mut rune::Runtime<State>, done: impl Fn(&State) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(1. / 60.);
            if done(&ui.state) {
                return;
            }
            assert!(Instant::now() < deadline, "catalog or stage did not settle");
            std::thread::yield_now();
        }
    }

    fn motion(ui: &mut rune::Runtime<State>, tag: &'static str) {
        ui.update(move |s, _| {
            stage::cue(
                s,
                ActCue {
                    actor_id: "default".into(),
                    kind: CueKind::Motion,
                    tag: tag.into(),
                    intensity: 1.,
                    duration_ms: Some(60_000),
                },
            )
        });
        ui.frame(0.);
    }

    #[test]
    fn editing_card_model_mappings_filters_future_stage_cues_without_editing_the_wardrobe() {
        let size = (880., 1400.);
        let mut ui = crate::test_app("stage", size)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.));
        until(&mut ui, |s| stage::capture_ready(s, "stage"));
        let h = ui.state.runtime_handle().unwrap();
        let id = ui.state.card_id.clone();
        let before = ui.state.executor.block_on(async {
            let card = h.update_card(&id, None, json!({"name":"Aria", "extensions":{"airi":{
                "active_state":{"displayModelId":"card-model"},"modules":{"displayModelId":"other"},
                "outfits":[{"id":"coat","name":"Coat","defaultEnabled":true,"vendor":42}]
            }}}).to_string()).await.unwrap();
            let file = h.cache_directory().unwrap().join("not-imported.vrm");
            h.update::<StageModelSettings>(move |settings| {
                settings.model_id = "other".into();
                settings.catalog = serde_json::from_value(json!([
                    {"id":"other","name":"Other","format":"vrm","source":"file","file":file,"url":""},
                    {"id":"card-model","name":"Selected","format":"vrm","source":"file","file":file,"url":"",
                     "motionCapabilities":[{"rawKey":"wave","label":"Hello"},{"rawKey":"clap","label":"Applause","usable":false}]}
                ])).unwrap();
            }).await.unwrap();
            card.document
        });
        until(&mut ui, |s| {
            !s.stage.resolving
                && s.stage
                    .descriptor
                    .as_ref()
                    .is_some_and(|d| d.id == "card-model")
        });
        motion(&mut ui, "hello");
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Motion · wave")
        );
        ui.update(|s, _| settings::open_stage(s, settings::StagePage::Models));
        until(&mut ui, |s| s.stage.model_editor.model().is_some());
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Selected · card-model")
        );
        ui.click("model-motions");
        ui.frame(0.);
        ui.click("model-all");
        ui.frame(0.);
        ui.click("model-use-0");
        until(&mut ui, |s| s.stage.model_editor.saved.is_some());
        ui.click("model-use-1");
        until(&mut ui, |s| {
            s.stage.model_editor.saved.is_some()
                && !s.stage.resolving
                && s.stage
                    .catalogue
                    .iter()
                    .find(|model| model.id == "card-model")
                    .is_some_and(|model| {
                        stage::playable_tag(Some(model), CueKind::Motion, "hello").is_none()
                            && stage::playable_tag(Some(model), CueKind::Motion, "applause")
                                == Some("clap")
                    })
        });
        ui.click("settings-back");
        until(&mut ui, |s| s.screen == Screen::Stage && !s.stage.paused);
        motion(&mut ui, "Hello");
        assert!(!ui.accessibility_json().to_string().contains("stage-cue"));
        motion(&mut ui, "APPLAUSE");
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Motion · clap")
        );
        assert_eq!(
            ui.state
                .executor
                .block_on(h.card(&id))
                .unwrap()
                .unwrap()
                .document,
            before
        );
    }

    #[test]
    fn a_saved_default_renders_only_after_the_characters_own_model_is_unbound() {
        let size = (880., 1400.);
        let mut ui = crate::test_app("stage", size)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.));
        until(&mut ui, |s| stage::capture_ready(s, "stage"));
        let h = ui.state.runtime_handle().unwrap();
        let id = ui.state.card_id.clone();
        let (original, bound) = ui.state.executor.block_on(async {
            let original = h.card(&id).await.unwrap().unwrap();
            let missing = h.cache_directory().unwrap().join("unavailable.vrm");
            h.update::<StageModelSettings>(move |settings| {
                settings.catalog = serde_json::from_value(json!([
                    {"id":"custom","name":"Custom","format":"vrm","source":"file","file":missing,"url":""},
                    {"id":"fallback","name":"Fallback","format":"vrm","source":"file","file":crate::stage_fixtures::SAMPLE_VRM,"url":""}
                ])).unwrap();
            }).await.unwrap();
            let bound = h.update_card(&id, None, json!({"name":"Aria","extensions":{"airi":{
                "active_state":{"displayModelId":"custom"}
            }}}).to_string()).await.unwrap();
            (original.document, bound.document)
        });
        until(&mut ui, |s| stage::capture_ready(s, "model-error"));
        ui.click("stage-more");
        ui.frame(0.);
        ui.click("stage-model-customizer");
        until(&mut ui, |s| s.stage.model_editor.model().is_some());
        ui.click("model-choose");
        ui.frame(0.);
        ui.click("model-select-1");
        until(&mut ui, |s| {
            s.stage
                .model_editor
                .catalog
                .as_ref()
                .is_some_and(|catalog| catalog.selected_id == "fallback")
        });
        ui.click("model-stage-default");
        until(&mut ui, |s| s.stage.model_editor.saved.is_some());
        ui.click("settings-back");
        until(&mut ui, |s| {
            s.screen == Screen::Stage && stage::capture_ready(s, "model-error")
        });
        assert!(ui.find("stage-model-error").is_some() && !stage::character_visible(&ui.state));
        assert_eq!(
            ui.state
                .executor
                .block_on(h.card(&id))
                .unwrap()
                .unwrap()
                .document,
            bound
        );
        ui.state
            .executor
            .block_on(h.update_card(&id, None, original))
            .unwrap();
        until(&mut ui, |s| stage::capture_ready(s, "model-ready"));
        assert_eq!(ui.state.stage.descriptor.as_ref().unwrap().id, "fallback");
        assert!(ui.find("stage-model-frame").is_some() && ui.find("stage-model-error").is_none());
    }

    #[test]
    fn closing_a_loading_editor_ignores_its_error_when_another_model_is_opened() {
        let size = (820., 1000.);
        let mut ui = crate::test_app("settings", size)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.));
        until(&mut ui, |s| s.interactive());
        let h = ui.state.runtime_handle().unwrap();
        ui.state.executor.block_on(h.update::<StageModelSettings>(|settings| {
            settings.model_id = "broken".into();
            settings.catalog = serde_json::from_value(json!([
                {"id":"broken","name":"Broken","format":"vrm","source":"file","file":"","url":"","expressionCapabilities":[{"rawKey":42}]},
                {"id":"valid","name":"Valid","format":"vrm","source":"file","file":"","url":"","expressionCapabilities":[{"rawKey":"Joy"}]}
            ])).unwrap();
        })).unwrap();
        ui.update(|s, _| {
            settings::open_stage(s, settings::StagePage::Models);
            assert!(s.stage.model_editor.busy);
            assert!(settings::back(s));
            settings::open_stage(s, settings::StagePage::Models);
            load(s, Some("valid".into()), None);
        });
        until(&mut ui, |s| !s.stage.model_editor.busy);
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains("Joy") && !tree.contains("model-customizer-error"));
        assert!(ui.state.notice.is_none());
    }
}
