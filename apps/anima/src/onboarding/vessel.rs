// SPDX-License-Identifier: MIT
//! A vessel choice is a draft, not proof that an asset is installed or playable.

use super::*;
use crate::settings::discover::Filter;
use anima_runtime::models::{ModelEditError, ModelEntry};

const REVISION: &str = "vesselDisplayModelRevision";
const PAGE_SIZE: usize = 6;

#[derive(Default)]
enum Catalog {
    #[default]
    Idle,
    Loading,
    Ready(Vec<ModelEntry>),
    Failed(ModelEditError),
}

#[derive(Default)]
pub(in crate::onboarding) struct Preview {
    catalog: Catalog,
    snapshot: u64,
    filter: Filter,
    page: usize,
    // Only a safe display label survives leaving this page. Launch validates
    // the saved ID and revision, never the label or a result's list position.
    selected: Option<String>,
}

impl Preview {
    pub(in crate::onboarding) fn invalidate(&mut self, leaving: bool) {
        if leaving || matches!(self.catalog, Catalog::Loading) {
            self.catalog = Catalog::Idle;
        }
        if leaving {
            self.filter.clear();
            self.page = 0;
        }
    }
}

fn label(entry: &ModelEntry) -> String {
    format!("{} · {} ({})", entry.name, entry.format_label(), entry.id)
}

pub(super) fn summary(s: &State) -> Option<String> {
    let setup = &s.setup;
    if setup.draft[REVISION].is_string() {
        return Some(format!(
            "Selected model: {}",
            setup.vessel.selected.as_deref()?
        ));
    }
    let id = setup.fields[4].text.trim();
    STARTERS.into_iter().find_map(|(starter, format, _)| {
        (id == anima_runtime::onboarding::starter_vessel(starter))
            .then(|| format!("Selected model: {} · {format}", companion_name(starter)))
    })
}

fn browse(s: &mut State) {
    if !active(s, Step::Vessel) || matches!(s.setup.vessel.catalog, Catalog::Loading) {
        return;
    }
    let generation = s.setup.preview_generation;
    let preview = &mut s.setup.vessel;
    preview.snapshot = preview.snapshot.wrapping_add(1);
    let snapshot = preview.snapshot;
    preview.catalog = Catalog::Loading;
    preview.page = 0;
    s.task(
        |runtime| async move { runtime.model_inventory().await },
        move |s, result| {
            if !active(s, Step::Vessel)
                || generation != s.setup.preview_generation
                || snapshot != s.setup.vessel.snapshot
                || !matches!(s.setup.vessel.catalog, Catalog::Loading)
            {
                return;
            }
            let setup = &mut s.setup;
            setup.vessel.catalog = match result {
                Ok(inventory) => {
                    let id = setup.fields[4].text.trim();
                    setup.vessel.selected = setup.draft[REVISION].as_str().and_then(|revision| {
                        inventory
                            .entries
                            .iter()
                            .find(|entry| entry.id == id && entry.target.revision() == revision)
                            .map(label)
                    });
                    Catalog::Ready(inventory.entries)
                }
                Err(error) => Catalog::Failed(error),
            };
        },
    );
}

fn option(
    s: &State,
    key: &str,
    label: &str,
    selected: bool,
    choose: impl Fn(&mut Setup) + 'static,
) -> El {
    let generation = s.setup.preview_generation;
    radio(s, key, label, selected, move |setup| {
        if setup.preview_generation == generation {
            choose(setup);
        }
    })
}

fn pick(setup: &mut Setup, snapshot: u64, index: usize) {
    if setup.vessel.snapshot != snapshot {
        return;
    }
    let Catalog::Ready(entries) = &setup.vessel.catalog else {
        return;
    };
    let entry = &entries[index];
    let revision = entry.target.revision();
    let selected = label(entry);
    let id = entry.id.clone();
    setup.set_text(4, &id);
    setup.set(REVISION, Value::String(revision));
    setup.vessel.selected = Some(selected);
}

fn results(s: &State, entries: &[ModelEntry]) -> El {
    let t = &s.theme;
    let preview = &s.setup.vessel;
    let snapshot = preview.snapshot;
    let mut formats = row()
        .w_full()
        .flex_wrap()
        .gap(8.0)
        .role("radiogroup")
        .label("Model format");
    for kind in std::iter::once(None).chain(ModelEntry::FORMAT_LABELS.map(Some)) {
        let key = kind.unwrap_or("all").to_ascii_lowercase();
        formats = formats.child(option(
            s,
            &format!("setup-vessel-filter-{key}"),
            kind.unwrap_or("All formats"),
            preview.filter.kind == kind,
            move |setup| {
                setup.vessel.filter.kind = kind;
                setup.vessel.page = 0;
            },
        ));
    }
    let mut body = col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(theme::field_changed(
            t,
            "setup-vessel-search",
            "Search models by name or ID",
            &preview.filter.query,
            |s| &mut s.setup.vessel.filter.query,
            |s, _| s.setup.vessel.page = 0,
        ))
        .child(formats);
    if preview.filter.kind.is_some() || !preview.filter.query.text.is_empty() {
        body = body.child(theme::button(
            t,
            "setup-vessel-clear",
            "Clear filters",
            |s| {
                if active(s, Step::Vessel) {
                    s.setup.vessel.filter.clear();
                    s.setup.vessel.page = 0;
                }
            },
        ));
    }
    let start = preview.page * PAGE_SIZE;
    let mut count = 0;
    let mut rows = col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .role("radiogroup")
        .label("Catalog models");
    for (index, entry) in preview.filter.matching(entries) {
        count += 1;
        if count <= start || count > start + PAGE_SIZE {
            continue;
        }
        let selected = s.setup.draft[REVISION].is_string()
            && preview.selected.is_some()
            && entry.id == s.setup.fields[4].text.trim();
        let key = format!("setup-vessel-pick-{snapshot}-{index}");
        let name = label(entry);
        let action = if selected { "Selected" } else { "Select" };
        let choose = option(s, &key, action, selected, move |setup| {
            pick(setup, snapshot, index);
        })
        .label(format!("{action} {name}"));
        rows = rows.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(4.0)
                .child(theme::hint(t, &name).wrap_anywhere())
                .child(choose),
        );
    }
    if count == 0 {
        return body.child(
            theme::hint(t, "No models match these filters.")
                .key("setup-vessel-no-matches")
                .role("status"),
        );
    }
    let range = match count {
        1 => "1 matching model".to_owned(),
        2..=PAGE_SIZE => format!("{count} matching models"),
        _ => format!(
            "Models {}–{} of {count}",
            start + 1,
            count.min(start + PAGE_SIZE)
        ),
    };
    body = body
        .child(
            theme::hint(t, &range)
                .key("setup-vessel-count")
                .role("status")
                .label(range),
        )
        .child(rows);
    if start > 0 {
        body = body.child(theme::button(
            t,
            "setup-vessel-previous",
            "Previous models",
            |s| {
                if active(s, Step::Vessel) {
                    s.setup.vessel.page -= 1;
                }
            },
        ));
    }
    if count > start + PAGE_SIZE {
        body = body.child(theme::button(t, "setup-vessel-more", "Next models", |s| {
            if active(s, Step::Vessel) {
                s.setup.vessel.page += 1;
            }
        }));
    }
    body
}

fn catalog(s: &State) -> El {
    let t = &s.theme;
    let action = |name| theme::button(t, "setup-vessel-browse", name, browse);
    match &s.setup.vessel.catalog {
        Catalog::Idle => action("Browse catalog"),
        Catalog::Loading => theme::hint(t, "Reading the model catalog…").role("status"),
        Catalog::Failed(error) => col()
            .w_full()
            .gap(8.0)
            .child(
                theme::hint(t, &error.to_string())
                    .key("setup-vessel-error")
                    .role("alert"),
            )
            .child(action("Retry catalog")),
        Catalog::Ready(entries) => {
            let mut body = col()
                .w_full()
                .min_w(0.0)
                .gap(8.0)
                .child(action("Refresh catalog"));
            if s.setup.draft[REVISION].is_string() && s.setup.vessel.selected.is_none() {
                body = body.child(
                    theme::hint(
                        t,
                        "The selected model changed or was removed. Choose again.",
                    )
                    .key("setup-vessel-stale")
                    .role("alert"),
                );
            }
            if entries.is_empty() {
                body.child(
                    theme::hint(t, "No selectable models in this catalog.")
                        .key("setup-vessel-empty")
                        .role("status"),
                )
            } else {
                body.child(results(s, entries))
            }
        }
    }
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let pinned = s.setup.draft[REVISION].is_string();
    let selection = if s.setup.uses_starter_vessel() {
        "Using the starter model. It follows your choice of companion."
    } else if s.setup.fields[4].text.trim().is_empty() {
        "No body selected. You can still chat."
    } else if pinned {
        "Launch checks the exact catalog entry. Editing the ID replaces this choice."
    } else {
        "Launch checks this ID against the model catalog. Do not enter a file path."
    };
    let mut body = page(s, "A physical vessel")
        .child(theme::hint(t, "A body and a personality are separate choices. Models are not downloaded during setup. Live2D needs your own Cubism Core."))
        .child(theme::hint(t, "Pick a fixed model below, browse the catalog or enter a catalog ID. These choices stay fixed when you change personality. A catalog entry does not mean the model is installed."));
    if let Some(selected) = summary(s) {
        body = body.child(
            theme::hint(t, &selected)
                .key("setup-selected-model")
                .role("status")
                .label(selected)
                .wrap_anywhere(),
        );
    }
    let mut models = row().w_full().flex_wrap().gap(8.0);
    for (id, format, _) in STARTERS {
        let model = anima_runtime::onboarding::starter_vessel(id);
        let selected = !pinned && s.setup.fields[4].text.trim() == model;
        let label = format!("{} · {format}", companion_name(id));
        models = models.child(option(
            s,
            &format!("setup-model-{id}"),
            &label,
            selected,
            move |setup| setup.set_text(4, model),
        ));
    }
    body.child(models)
        .child(catalog(s))
        .child(field(s, 4, "setup-vessel", "Display model catalog ID"))
        .child(theme::hint(t, selection))
        .child(theme::button(
            t,
            "setup-starter-vessel",
            "Use starter model",
            |s| {
                if active(s, Step::Vessel) {
                    s.setup.starter_vessel();
                }
            },
        ))
        .child(theme::button(
            t,
            "setup-no-vessel",
            "Continue without a body",
            |s| {
                if active(s, Step::Vessel) {
                    s.setup.no_vessel();
                    next(s);
                }
            },
        ))
        .child(theme::hint(
            t,
            "To use a local file, open More → Choose a model file on the stage after setup.",
        ))
}
