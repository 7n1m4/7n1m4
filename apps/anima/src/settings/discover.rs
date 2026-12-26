// SPDX-License-Identifier: MIT

use anima_runtime::models::{
    ModelAvailability, ModelEditError, ModelEntry, ModelInventory, ModelTarget,
};
use anima_types::CatalogFormat;
use rune::{El, TextEdit, col, row};

use crate::{
    State,
    theme::{self, Selected},
};

pub(crate) fn format_label(format: &CatalogFormat) -> &'static str {
    match format {
        CatalogFormat::Vrm => "VRM",
        CatalogFormat::Live2dZip => "Live2D ZIP",
        CatalogFormat::Live2dDirectory => "Live2D folder",
        CatalogFormat::SpineZip => "Spine ZIP",
        CatalogFormat::PmxZip => "MMD · PMX ZIP",
        CatalogFormat::PmxDirectory => "MMD · PMX folder",
        CatalogFormat::Pmd => "MMD · PMD",
    }
}

// The adjacent caption names the format even when the decorative cue is hidden.
pub(crate) fn format_icon(t: &theme::Theme, format: &CatalogFormat) -> El {
    let path = match format {
        CatalogFormat::Vrm => "M12 2L21 7V17L12 22L3 17V7ZM3 7L12 12L21 7M12 12V22",
        CatalogFormat::Live2dZip | CatalogFormat::Live2dDirectory => {
            "M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0M8 10v1M16 10v1M8 15q4 4 8 0"
        }
        CatalogFormat::SpineZip => "M3 3h13v13H3zM8 16v5h13V8h-5M8 8h4v4H8z",
        CatalogFormat::PmxZip | CatalogFormat::PmxDirectory | CatalogFormat::Pmd => {
            "M9 18V6l11-3v12M9 18a3 3 0 1 1-6 0a3 3 0 1 1 6 0M20 15a3 3 0 1 1-6 0a3 3 0 1 1 6 0"
        }
    };
    super::route_icon(t, path)
}

pub(crate) fn format_caption(icon: El, caption: El) -> El {
    row()
        .w_full()
        .min_w(0.)
        .center_y()
        .gap(8.)
        .child(icon)
        .child(caption.grow(1.).min_w(0.).wrap_anywhere())
}

pub(crate) fn catalog_error(error: ModelEditError) -> String {
    match error {
        ModelEditError::Unsupported => "This catalog includes a format Anima does not support. Use VRM, Live2D, Spine or MMD. FBX is not supported.".to_owned(),
        _ => error.to_string(),
    }
}

pub(crate) fn unsupported_file_reason(extension: &str) -> &'static str {
    if extension.eq_ignore_ascii_case("fbx") {
        "FBX is not supported."
    } else {
        "This file format is not supported."
    }
}

pub(crate) fn availability_label(entry: &ModelEntry) -> &'static str {
    match entry.availability {
        ModelAvailability::Local => "Local file",
        ModelAvailability::Imported => "Imported file",
        ModelAvailability::Cached => "Cached file",
        ModelAvailability::Missing => "Not available locally",
    }
}

#[derive(Default)]
pub(crate) struct Filter {
    pub(crate) query: TextEdit,
    pub(crate) kind: Option<&'static str>,
}

impl Filter {
    pub(crate) fn clear(&mut self) {
        self.query.replace_text("");
        self.kind = None;
    }

    pub(super) fn predicate(&self) -> impl Fn(&ModelEntry) -> bool {
        let query = self.query.text.trim().to_lowercase();
        let kind = self.kind;
        move |entry| {
            kind.is_none_or(|label| label == entry.format_label())
                && (query.is_empty()
                    || entry.name.to_lowercase().contains(&query)
                    || entry.id.to_lowercase().contains(&query))
        }
    }

    // Keep the original snapshot index, even when names collide or rows are filtered out.
    pub(crate) fn matching<'a>(
        &self,
        entries: &'a [ModelEntry],
    ) -> impl Iterator<Item = (usize, &'a ModelEntry)> {
        let matches = self.predicate();
        entries
            .iter()
            .enumerate()
            .filter(move |(_, entry)| matches(entry))
    }
}

#[derive(Default)]
enum Library {
    #[default]
    Loading,
    Unavailable(ModelEditError),
    Loaded(ModelInventory),
}

#[derive(Default)]
pub(super) struct Editor {
    request: u64,
    library: Library,
    filter: Filter,
    restore: Option<ModelTarget>,
}

pub(super) fn leave(s: &mut State) {
    s.settings.discover = Editor {
        request: s.settings.discover.request.wrapping_add(1),
        ..Default::default()
    };
}

pub(super) fn open(s: &mut State) {
    refresh(s);
}

pub(super) fn refresh(s: &mut State) {
    let editor = &mut s.settings.discover;
    editor.request = editor.request.wrapping_add(1);
    editor.library = Library::Loading;
    let request = editor.request;
    s.task(
        |handle| async move { handle.model_inventory().await },
        move |s, result| {
            let editor = &mut s.settings.discover;
            if editor.request != request {
                return;
            }
            editor.library = match result {
                Ok(library) => {
                    if editor.restore.as_ref().is_some_and(|target| {
                        !library
                            .entries
                            .iter()
                            .any(|entry| entry.target.same_descriptor(target))
                    }) {
                        editor.restore = None;
                    }
                    Library::Loaded(library)
                }
                // Retry can restore the same descriptor after a transient read failure.
                Err(error) => Library::Unavailable(error),
            };
        },
    );
}

pub(super) fn edited(s: &mut State, before: &ModelTarget, after: &ModelTarget) {
    if let Some(anchor) = &mut s.settings.discover.restore
        && anchor.same_descriptor(before)
    {
        anchor.clone_from(after);
    }
}

#[cfg(feature = "ui-test")]
pub(super) fn ready(s: &State) -> bool {
    !matches!(s.settings.discover.library, Library::Loading)
}

fn review(s: &mut State, request: u64, index: usize) {
    if !s.interactive() {
        return;
    }
    let editor = &mut s.settings.discover;
    let Library::Loaded(library) = &mut editor.library else {
        return;
    };
    if request != editor.request || !editor.filter.predicate()(&library.entries[index]) {
        return;
    }
    // Display revalidates the exact descriptor. Back loads a fresh inventory;
    // retain the filters but never restore focus to a replacement with the same ID.
    let entry = library.entries.swap_remove(index);
    editor.library = Library::Loading;
    editor.filter.query.focused = false;
    editor.restore = Some(entry.target.clone());
    super::review_display(s, entry);
}

pub(super) fn format_filters(
    s: &State,
    filter: &Filter,
    prefix: &'static str,
    edit: fn(&mut State) -> &mut Filter,
) -> El {
    let t = &s.theme;
    let mut choices = row()
        .w_full()
        .flex_wrap()
        .gap(8.0)
        .role("radiogroup")
        .label("Model format");
    for kind in std::iter::once(None).chain(ModelEntry::FORMAT_LABELS.map(Some)) {
        let label = kind.unwrap_or("All");
        let key = format!("{prefix}-filter-{}", label.to_ascii_lowercase());
        let select = move |s: &mut State| edit(s).kind = kind;
        let active = filter.kind == kind;
        let button = if active {
            theme::primary(t, &key, label, select)
        } else {
            theme::button(t, &key, label, select)
        };
        choices = choices.child(button.role("radio").checked(active).selected(active));
    }
    col().w_full().gap(8.0).child(choices).child(
        theme::tx_button(
            t,
            &format!("{prefix}-reset"),
            "Reset filters",
            move |s, tx| {
                edit(s).clear();
                tx.focus(format!("{prefix}-filter-all"), true);
            },
        )
        .disabled(filter.kind.is_none() && filter.query.text.is_empty()),
    )
}

pub(super) fn view(s: &State) -> El {
    let editor = &s.settings.discover;
    let t = &s.theme;
    let mut body = col()
        .key("discover-avatars")
        .w_full()
        .gap(16.0)
        .child(theme::hint(
            t,
            "Browse this profile’s library. Review an avatar in Display Models before saving it as your stage default.",
        ))
        .child(theme::field_changed(
            t,
            "discover-query",
            "Find an avatar by name or ID",
            &editor.filter.query,
            |s| &mut s.settings.discover.filter.query,
            |s, _| s.settings.discover.restore = None,
        ))
        .child(format_filters(s, &editor.filter, "discover", |s| {
            s.settings.discover.restore = None;
            &mut s.settings.discover.filter
        }));
    let library = match &editor.library {
        Library::Loading => {
            return body.child(
                theme::hint(t, "Reading your avatar library…")
                    .key("discover-loading")
                    .role("status"),
            );
        }
        Library::Unavailable(error) => {
            return body
                .child(
                    theme::hint(t, &catalog_error(*error))
                        .key("discover-error")
                        .role("alert")
                        .color(t.danger),
                )
                .child(theme::button(t, "discover-reload", "Try again", refresh));
        }
        Library::Loaded(library) => library,
    };
    let request = editor.request;
    let mut found = false;
    for (index, entry) in editor.filter.matching(&library.entries) {
        found = true;
        let key = format!("discover-result-{request}-{index}");
        let current = library.default_id.as_deref() == Some(entry.id.as_str());
        let format = format_label(&entry.format);
        let mut result = super::route_row(
            t,
            &key,
            &format!("Review {} ({})", entry.name, entry.id),
            &format!(
                "{format} · {}{}",
                availability_label(entry),
                if current { " · Stage default" } else { "" },
            ),
            format_icon(t, &entry.format),
            current,
            move |s, _| review(s, request, index),
        );
        if editor
            .restore
            .as_ref()
            .is_some_and(|target| entry.target.same_descriptor(target))
        {
            result = result.on_mount(move |s: &mut State, tx| {
                let editor = &mut s.settings.discover;
                if editor.request == request && editor.restore.take().is_some() {
                    tx.scroll_into_view(key.as_str());
                    tx.focus(key.as_str(), true);
                }
            });
        }
        body = body.child(result);
    }
    if !found {
        let (key, message) = if library.entries.is_empty() {
            (
                "discover-empty",
                "This profile’s avatar catalog is empty. A character’s own model file is separate.",
            )
        } else {
            (
                "discover-no-match",
                "No avatars match. Try another name or reset the filters.",
            )
        };
        body = body.child(theme::hint(t, message).key(key).role("status"));
    }
    body.child(theme::hint(
        t,
        "Use only avatars you have permission to display. Browsing checks local files without downloading or testing playback. Live2D needs Cubism Core.",
    ))
    .child(theme::button(t, "discover-reload", "Refresh library", refresh))
}
