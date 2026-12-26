// SPDX-License-Identifier: MIT
//! A vessel choice is a draft, not proof that an asset is installed or playable.

use super::*;
use crate::settings::discover::{self, Filter, availability_label};
use anima_runtime::models::{ModelAvailability, ModelEditError, ModelEntry, ModelImport};
use rune::{FileDialogOptions, FileHandle, Tx};

const REVISION: &str = "vesselDisplayModelRevision";
const STALE_CHOICE: &str = "The selected model changed or was removed. Choose again.";
const PAGE_SIZE: usize = 6;

#[derive(Default)]
enum Catalog {
    #[default]
    Idle,
    Loading,
    Ready(Vec<ModelEntry>),
    Reviewed,
    Failed(ModelEditError),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Availability {
    #[default]
    Any,
    Available,
    Missing,
}

struct PendingImport {
    format: &'static str,
    operation: ModelImport,
}

impl Drop for PendingImport {
    fn drop(&mut self) {
        self.operation.cancel();
    }
}

#[derive(Default)]
enum Import {
    #[default]
    Idle,
    Picking,
    Archive(FileHandle),
    Saving(PendingImport),
    Added(String),
    Failed(String),
}

struct Selection {
    label: String,
    missing: bool,
}

impl Selection {
    fn new(entry: &ModelEntry) -> Self {
        Self {
            label: label(entry),
            missing: entry.availability == ModelAvailability::Missing,
        }
    }

    fn choose(self, setup: &mut Setup, id: &str, revision: String) {
        setup.set_text(4, id);
        setup.set(REVISION, Value::String(revision));
        setup.vessel.selected = Some(self);
    }
}

#[derive(Default)]
pub(in crate::onboarding) struct Preview {
    catalog: Catalog,
    snapshot: u64,
    filter: Filter,
    availability: Availability,
    page: usize,
    import: Import,
    // Only display-safe facts survive leaving this page. Launch validates the
    // saved ID and revision, never the label or a result's list position.
    selected: Option<Selection>,
}

impl Preview {
    #[cfg(feature = "ui-test")]
    pub(in crate::onboarding) fn capture_ready(&self) -> bool {
        matches!(self.catalog, Catalog::Ready(_))
    }

    pub(in crate::onboarding) fn choosing(&self) -> bool {
        matches!(
            self.import,
            Import::Picking | Import::Archive(_) | Import::Saving(_)
        )
    }

    fn clear_filters(&mut self) {
        self.filter.clear();
        self.availability = Availability::Any;
        self.page = 0;
    }

    pub(in crate::onboarding) fn invalidate(&mut self, leaving: bool) {
        self.import = Import::Idle;
        if leaving || matches!(self.catalog, Catalog::Loading) {
            self.catalog = Catalog::Idle;
        }
        if leaving {
            self.clear_filters();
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
            setup.vessel.selected.as_ref()?.label
        ));
    }
    let id = setup.fields[4].text.trim();
    STARTERS.into_iter().find_map(|(starter, format, _)| {
        (id == anima_runtime::onboarding::starter_vessel(starter))
            .then(|| format!("Selected model: {} · {format}", companion_name(starter)))
    })
}

pub(super) fn unavailable(s: &State) -> Option<String> {
    if !s.setup.draft[REVISION].is_string() {
        return None;
    }
    let Some(selection) = &s.setup.vessel.selected else {
        return match s.setup.vessel.catalog {
            Catalog::Reviewed => Some(STALE_CHOICE.into()),
            Catalog::Failed(_) if current_step(s, Step::Finale) => {
                Some("Could not check the selected model. Review the catalog before launch.".into())
            }
            _ => None,
        };
    };
    selection.missing.then(|| {
        format!(
            "{} is not available on this device. Choose a local model or continue without a body.",
            selection.label
        )
    })
}

pub(in crate::onboarding) fn browse(s: &mut State) {
    if active(s, Step::Vessel) {
        read_inventory(s, Step::Vessel);
    }
}

pub(super) fn review(s: &mut State) {
    if active(s, Step::Finale) && s.setup.draft[REVISION].is_string() {
        read_inventory(s, Step::Finale);
    }
}

fn read_inventory(s: &mut State, step: Step) {
    if matches!(s.setup.vessel.catalog, Catalog::Loading) {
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
            if !current_step(s, step)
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
                            .map(Selection::new)
                    });
                    if step == Step::Vessel {
                        Catalog::Ready(inventory.entries)
                    } else {
                        Catalog::Reviewed
                    }
                }
                Err(error) => {
                    setup.vessel.selected = None;
                    Catalog::Failed(error)
                }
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
    let selected = Selection::new(entry);
    let id = entry.id.clone();
    selected.choose(setup, &id, revision);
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
    let mut availability = row()
        .w_full()
        .flex_wrap()
        .gap(8.0)
        .role("radiogroup")
        .label("Model availability");
    for (key, name, filter) in [
        ("any", "Any availability", Availability::Any),
        ("available", "Available locally", Availability::Available),
        ("missing", "Missing locally", Availability::Missing),
    ] {
        availability = availability.child(option(
            s,
            &format!("setup-vessel-{key}"),
            name,
            preview.availability == filter,
            move |setup| {
                setup.vessel.availability = filter;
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
        .child(formats)
        .child(availability);
    if preview.filter.kind.is_some()
        || !preview.filter.query.text.is_empty()
        || preview.availability != Availability::Any
    {
        body = body.child(theme::button(
            t,
            "setup-vessel-clear",
            "Clear filters",
            |s| {
                if active(s, Step::Vessel) {
                    s.setup.vessel.clear_filters();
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
        let missing = entry.availability == ModelAvailability::Missing;
        if (preview.availability == Availability::Available && missing)
            || (preview.availability == Availability::Missing && !missing)
        {
            continue;
        }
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
        .label(format!("{action} {name}"))
        .description(availability_label(entry));
        rows = rows.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(4.0)
                .child(discover::format_caption(
                    discover::format_icon(t, &entry.format),
                    theme::hint(t, &name),
                ))
                .child(theme::hint(t, availability_label(entry)))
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
        Catalog::Idle | Catalog::Reviewed => action("Browse catalog"),
        Catalog::Loading => theme::hint(t, "Reading the model catalog…").role("status"),
        Catalog::Failed(error) => col()
            .w_full()
            .gap(8.0)
            .child(
                theme::hint(t, &discover::catalog_error(*error))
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
                    theme::hint(t, STALE_CHOICE)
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

fn current_import(s: &State, generation: u64) -> bool {
    // The system document chooser can temporarily hide the window. Back,
    // leaving setup, a new request and editing the draft all retire this ticket.
    current_step(s, Step::Vessel) && generation == s.setup.preview_generation
}

fn request_file(s: &mut State, tx: &mut Tx) {
    if !active(s, Step::Vessel) || s.setup.vessel.choosing() {
        return;
    }
    s.setup.invalidate_preview(false);
    let generation = s.setup.preview_generation;
    s.setup.vessel.import = Import::Picking;
    let options = FileDialogOptions {
        title: "Import a local model".to_owned(),
        ..Default::default()
    }
    .add_to_recent(false)
    .filter("VRM or self-contained model ZIP", &["vrm", "zip"]);
    tx.pick_file(options, move |s: &mut State, result, _| {
        if !current_import(s, generation) || !matches!(s.setup.vessel.import, Import::Picking) {
            return;
        }
        let file = match result {
            Ok(Some(file)) => file,
            Ok(None) => {
                s.setup.vessel.import = Import::Idle;
                return;
            }
            Err(_) => {
                s.setup.vessel.import =
                    Import::Failed("The file picker could not be opened. Please try again.".into());
                return;
            }
        };
        let extension = file.extension().unwrap_or_default();
        if extension.eq_ignore_ascii_case("vrm") {
            add_file(s, file, "vrm", "VRM");
        } else if extension.eq_ignore_ascii_case("zip") {
            s.setup.vessel.import = Import::Archive(file);
        } else {
            let reason = discover::unsupported_file_reason(extension);
            s.setup.vessel.import = Import::Failed(format!(
                "{reason} Choose a VRM file or a self-contained Live2D, Spine or MMD ZIP."
            ));
        }
    });
}

fn add_file(s: &mut State, file: FileHandle, kind: &'static str, format: &'static str) {
    let generation = s.setup.preview_generation;
    let operation = ModelImport::default();
    s.setup.vessel.import = Import::Saving(PendingImport {
        format,
        operation: operation.clone(),
    });
    s.task(
        move |runtime| async move {
            if let Some(path) = file.path() {
                runtime
                    .add_catalog_model(kind, path.to_owned(), operation)
                    .await
            } else {
                let extension = file.extension().unwrap_or_default().to_ascii_lowercase();
                runtime
                    .import_catalog_model(kind, &extension, operation, move || {
                        Ok((file.size(), file.reader()?))
                    })
                    .await
            }
        },
        move |s, result| {
            if !current_import(s, generation) || !matches!(s.setup.vessel.import, Import::Saving(_))
            {
                return;
            }
            match result {
                Ok(entry) => {
                    let selected = Selection::new(&entry);
                    let message = format!(
                        "Added {} to the catalog. Selected for setup, not loaded on stage.",
                        selected.label
                    );
                    let browsing = !matches!(s.setup.vessel.catalog, Catalog::Idle);
                    selected.choose(&mut s.setup, &entry.id, entry.target.revision());
                    s.setup.vessel.import = Import::Added(message);
                    if browsing {
                        s.setup.vessel.clear_filters();
                        read_inventory(s, Step::Vessel);
                    }
                }
                Err(error) => {
                    s.setup.vessel.import =
                        Import::Failed(format!("Could not add the {format} model. {error}"));
                }
            }
        },
    );
}

fn import_controls(s: &State) -> El {
    let t = &s.theme;
    let generation = s.setup.preview_generation;
    let mut body = col().w_full().min_w(0.0).gap(8.0);
    let import = &s.setup.vessel.import;
    if !s.setup.vessel.choosing() {
        body = body
            .child(theme::tx_button(t, "setup-vessel-import", "Import local model", request_file))
            .child(theme::hint(t, "Choose a VRM file or a self-contained model ZIP. Local files stay in place. Documents without a local path are copied into this profile. Adding a model keeps it in the catalog even if you change your choice."));
    }
    match import {
        Import::Idle => return body,
        Import::Picking => {
            body = body.child(theme::hint(t, "Choose a model file…").role("status"));
        }
        Import::Archive(_) => {
            let mut choices = row().w_full().flex_wrap().gap(8.0);
            for (kind, format) in [("live2d", "Live2D"), ("spine", "Spine"), ("mmd", "MMD")] {
                choices = choices.child(theme::button(
                    t,
                    &format!("setup-vessel-zip-{generation}-{kind}"),
                    &format!("Import {format}"),
                    move |s| {
                        if active(s, Step::Vessel)
                            && generation == s.setup.preview_generation
                            && matches!(s.setup.vessel.import, Import::Archive(_))
                            && let Import::Archive(file) =
                                std::mem::take(&mut s.setup.vessel.import)
                        {
                            add_file(s, file, kind, format);
                        }
                    },
                ));
            }
            body = body
                .child(theme::hint(t, "Which model format is in the ZIP?"))
                .child(choices);
        }
        Import::Saving(pending) => {
            let status = format!("Importing {} model…", pending.format);
            body = body.child(
                theme::hint(t, &status)
                    .key("setup-vessel-importing")
                    .role("status")
                    .label(status),
            );
        }
        Import::Added(message) => {
            return body.child(
                theme::hint(t, message)
                    .key("setup-vessel-added")
                    .role("status")
                    .label(message.as_str())
                    .wrap_anywhere(),
            );
        }
        Import::Failed(message) => {
            return body.child(
                theme::hint(t, message)
                    .key("setup-vessel-import-error")
                    .role("alert")
                    .label(message.as_str())
                    .wrap_anywhere(),
            );
        }
    }
    body.child(theme::button(
        t,
        &format!("setup-vessel-cancel-import-{generation}"),
        "Cancel import",
        move |s| {
            if active(s, Step::Vessel) && generation == s.setup.preview_generation {
                s.setup.invalidate_preview(false);
            }
        },
    ))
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
        .child(theme::hint(t, "Pick a preset, browse the catalog, import a file or enter a catalog ID. Your choice stays fixed when you change personality. Choosing a preset does not mean the model is installed. Even a local file may not play."));
    if let Some(selected) = summary(s) {
        body = body.child(
            theme::hint(t, &selected)
                .key("setup-selected-model")
                .role("status")
                .label(selected)
                .wrap_anywhere(),
        );
    }
    if let Some(note) = unavailable(s) {
        body = body.child(
            theme::hint(t, &note)
                .key("setup-vessel-unavailable")
                .role("alert")
                .label(note)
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
    body = body.child(models);
    if !s.setup_completed {
        body = body.child(import_controls(s));
    }
    body.child(catalog(s))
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
}
