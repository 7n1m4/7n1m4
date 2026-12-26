// SPDX-License-Identifier: MIT
//! The profile owns the library. Only an uncommitted edit, visible thumbnails and
//! temporary stage placements live here.

mod overlay;

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use anima_runtime::stickers::{
    MAX_STICKER_BYTES, StickerError, StickerInfo, StickerPut, decode_sticker,
};
use rune::{
    Cx, El, FileDialogOptions, FileHandle, Pixels, SurfaceFit, TextEdit, Tx, col, el, row, text,
};

use crate::{
    Screen, State,
    theme::{self, Selected},
};

const PAGE: usize = 8;
const OFFLINE: &str = "The local profile is unavailable. Reopen it to manage stickers.";
const CHANGED: &str = "This sticker changed or was removed. Reopen it before making changes.";
const INVALID: &str = "Choose a valid PNG, JPEG, GIF or WebP image, up to 4096 × 4096 pixels.";
const TOO_LARGE: &str = "Choose an image up to 768 KiB and 4096 × 4096 pixels.";
const READ_FAILED: &str = "The image could not be read completely. Choose it again.";

fn message(error: StickerError) -> &'static str {
    match error {
        StickerError::InvalidMetadata => {
            "Check the ID (up to 256 bytes), name and label (up to 1024 bytes each). Remove control characters."
        }
        StickerError::InvalidImage => INVALID,
        StickerError::TooLarge => TOO_LARGE,
        StickerError::Changed => CHANGED,
        StickerError::NotFound => "This sticker is already gone. Refresh the library.",
        StickerError::Runtime(_) => "Check access to the local profile and try again.",
    }
}

struct Picked {
    name: String,
    mime: String,
    bytes: Arc<Vec<u8>>,
    pixels: Pixels,
}

#[derive(Default)]
struct Draft {
    original: Option<StickerInfo>,
    picked: Option<Picked>,
    id: TextEdit,
    name: TextEdit,
    label: TextEdit,
    character: Option<String>,
}

#[derive(Default)]
enum Panel {
    #[default]
    Library,
    Preview(StickerInfo),
    Edit,
    Replace(StickerInfo),
    Delete(StickerInfo),
}

enum Work {
    Pick,
    Read,
    Place(StickerInfo),
    Save,
    Delete,
}

struct Thumbnail {
    revision: i64,
    name: String,
    character: Option<String>,
    pixels: Option<Pixels>,
}

#[derive(Default)]
pub(crate) struct Stickers {
    layer: overlay::Layer,
    duration: Option<Duration>,
    rows: Vec<StickerInfo>,
    page: usize,
    images: HashMap<String, Thumbnail>,
    decoding: bool,
    reading: bool,
    active: bool,
    loading: bool,
    reload: bool,
    invalidated: bool,
    list_error: Option<&'static str>,
    generation: u64,
    panel: Panel,
    by_keys: bool,
    return_key: Option<String>,
    draft: Draft,
    work: Option<Work>,
    error: Option<&'static str>,
    status: Option<&'static str>,
    #[cfg(feature = "ui-test")]
    seed: bool,
}

impl Stickers {
    fn image(&self, id: &str) -> Option<&Pixels> {
        if self.invalidated || self.list_error.is_some() {
            return None;
        }
        self.images.get(id)?.pixels.as_ref()
    }

    fn name(&self, id: &str) -> Option<&str> {
        Some(&self.images.get(id)?.name)
    }

    fn displayed(&self) -> &[StickerInfo] {
        let start = self.page * PAGE;
        &self.rows[start..self.rows.len().min(start + PAGE)]
    }

    fn target<'a>(panel: &'a Panel, draft: &'a Draft) -> Option<&'a StickerInfo> {
        match panel {
            Panel::Preview(row) | Panel::Delete(row) | Panel::Replace(row) => Some(row),
            Panel::Edit => draft.original.as_ref(),
            Panel::Library => None,
        }
    }

    fn current(&self, row: &StickerInfo) -> bool {
        self.rows
            .iter()
            .any(|item| item.id == row.id && item.updated_at == row.updated_at)
    }

    fn remember(&mut self, row: &StickerInfo, pixels: Option<Pixels>) {
        self.images.insert(
            row.id.clone(),
            Thumbnail {
                revision: row.updated_at,
                name: row.name.clone(),
                character: row.character_id.clone(),
                pixels,
            },
        );
    }

    // At most one page, the inspected item and the live instances' assets. The
    // runtime returns at most 512 × 512 RGBA per asset, including picker previews.
    fn prune_images(&mut self) {
        let target = Self::target(&self.panel, &self.draft).map(|row| &row.id);
        let placing = match &self.work {
            Some(Work::Place(row)) => Some(&row.id),
            _ => None,
        };
        let start = self.page * PAGE;
        let visible = &self.rows[start..self.rows.len().min(start + PAGE)];
        let layer = &self.layer;
        let active = self.active;
        self.images.retain(|id, _| {
            layer.contains(id)
                || (active
                    && (target == Some(id)
                        || placing == Some(id)
                        || visible.iter().any(|r| r.id == *id)))
        });
    }

    fn prune_placements(&mut self, card: &str) {
        let images = &self.images;
        self.layer.retain(|id| {
            images.get(id).is_some_and(|entry| {
                entry.pixels.is_some()
                    && entry.character.as_deref().is_none_or(|owner| owner == card)
            })
        });
        self.prune_images();
    }

    fn idle(&self) -> bool {
        self.active && !self.loading && self.work.is_none()
    }

    fn writable(&self) -> bool {
        self.idle() && self.list_error.is_none()
    }

    pub(crate) fn committing(&self) -> bool {
        matches!(self.work, Some(Work::Save | Work::Delete))
    }

    fn reset(&mut self, panel: Panel) {
        self.generation = self.generation.wrapping_add(1);
        // Already-confirmed writes outlive the editor. Quit must wait for their
        // receipts, including the gap between image validation and SQL admission.
        if !self.committing() {
            self.work = None;
        }
        if !matches!(panel, Panel::Edit | Panel::Replace(_)) {
            self.draft = Draft::default();
        }
        self.panel = panel;
        self.return_key = None;
        self.error = None;
        self.status = None;
    }

    #[cfg(feature = "ui-test")]
    pub(crate) fn ready(&self, scene: &str) -> bool {
        !self.loading
            && self.list_error.is_none()
            && self.image("cat").is_some()
            && match scene {
                "stickers" => self.active,
                "sticker-stage" => self.layer.contains("cat"),
                _ => false,
            }
    }
}

pub(crate) fn overlay(s: &State, cx: &mut Cx<State>) -> Option<El> {
    if s.stage.stickers.invalidated || s.stage.stickers.list_error.is_some() {
        return None;
    }
    overlay::overlay(s, cx)
}

pub(crate) fn open(s: &mut State) {
    let shelf = &mut s.stage.stickers;
    shelf.reset(Panel::Library);
    shelf.active = true;
    shelf.by_keys = false;
    shelf.reload = shelf.loading;
    shelf.page = 0;
    shelf.images.retain(|_, entry| entry.pixels.is_some());
    refresh(s);
}

pub(crate) fn leave(s: &mut State) {
    let shelf = &mut s.stage.stickers;
    shelf.reset(Panel::Library);
    shelf.active = false;
    shelf.page = 0;
    shelf.prune_images();
    shelf.rows.clear();
}

// The shelf is profile-wide. Never redirect an outstanding picker or Place to a
// different actor; a confirmed write is already bound to its original revision.
pub(crate) fn scope_changed(s: &mut State) {
    let shelf = &mut s.stage.stickers;
    if matches!(shelf.work, Some(Work::Pick | Work::Read | Work::Place(_))) {
        shelf.generation = shelf.generation.wrapping_add(1);
        shelf.work = None;
        shelf.error = Some("The active conversation changed. Choose the sticker again.");
    }
    shelf.prune_placements(&s.card_id);
}

// Apply focus in the panel's mounting commit. A second app.update from a picker
// callback could otherwise steal the next keypress (Save would reopen the picker).
fn mount_panel(s: &mut State, tx: &mut Tx) {
    let shelf = &mut s.stage.stickers;
    if let Some(key) = shelf.return_key.take() {
        tx.scroll_into_view(key.clone());
        tx.return_focus(key, shelf.by_keys);
        return;
    }
    // Settings owns initial entry into the shelf, including the Back affordance.
    if matches!(shelf.panel, Panel::Library) && shelf.status.is_none() && shelf.error.is_none() {
        return;
    }
    tx.scroll_to_instant("settings-stage-scroll", 0., 0.);
    let key = match &shelf.panel {
        Panel::Preview(_) => "sticker-preview-close",
        Panel::Replace(_) | Panel::Delete(_) => "sticker-confirm-cancel",
        Panel::Edit if shelf.draft.original.is_some() && shelf.by_keys => "sticker-name",
        Panel::Edit => "sticker-choose-image",
        Panel::Library if shelf.writable() => "stickers-add",
        Panel::Library => "settings-back",
    };
    tx.focus(key, shelf.by_keys);
}

pub(crate) fn back(s: &mut State) -> bool {
    let shelf = &mut s.stage.stickers;
    if shelf.committing() {
        return false;
    }
    if shelf.work.take().is_some() {
        shelf.generation = shelf.generation.wrapping_add(1);
        shelf.status = Some("Cancelled. Nothing was changed.");
        return true;
    }
    let (panel, key) = match &shelf.panel {
        Panel::Library => return false,
        Panel::Preview(row) => (Panel::Library, format!("sticker-preview-{}", row.id)),
        Panel::Delete(row) => (Panel::Library, format!("sticker-delete-{}", row.id)),
        Panel::Edit => (
            Panel::Library,
            shelf.draft.original.as_ref().map_or_else(
                || "stickers-add".into(),
                |row| format!("sticker-edit-{}", row.id),
            ),
        ),
        Panel::Replace(_) => (Panel::Edit, "sticker-save".into()),
    };
    let on_page = Stickers::target(&shelf.panel, &shelf.draft)
        .is_none_or(|item| shelf.displayed().iter().any(|row| row.id == item.id));
    let key = if matches!(panel, Panel::Library) && !on_page {
        "stickers-add".into()
    } else {
        key
    };
    shelf.reset(panel);
    shelf.return_key = Some(key);
    shelf.prune_images();
    true
}

/// Sticker changes and missed events revoke old pixels and input immediately.
/// Ordinary stage refreshes (for example, theme edits) need not blink the layer.
pub(crate) fn invalidate(s: &mut State) {
    let shelf = &mut s.stage.stickers;
    if !shelf.active && shelf.layer.is_empty() {
        return;
    }
    shelf.cancel_gesture();
    shelf.invalidated = true;
    shelf.reload = shelf.loading;
    refresh(s);
}

pub(crate) fn recover_after_close(s: &mut State) {
    // The host retired the old task epoch; those read callbacks cannot return.
    let shelf = &mut s.stage.stickers;
    shelf.loading = false;
    shelf.reload = false;
    shelf.decoding = false;
    shelf.reading = false;
    invalidate(s);
}

// Invalidations carry no image data. Coalesce rereads, and do not touch a blob
// for a stage refresh unless a visible shelf entry has a new revision.
pub(crate) fn refresh(s: &mut State) {
    let shelf = &mut s.stage.stickers;
    if (!shelf.active && shelf.layer.is_empty()) || shelf.committing() || shelf.loading {
        return;
    }
    if !s.interactive() || s.runtime_handle().is_none() {
        s.stage.stickers.list_error = Some(OFFLINE);
        return;
    }
    s.stage.stickers.loading = true;
    s.task(
        |h| async move { h.list_stickers().await },
        |s, result| {
            let shelf = &mut s.stage.stickers;
            shelf.loading = false;
            if std::mem::take(&mut shelf.reload) {
                refresh(s);
                return;
            }
            if !shelf.active && shelf.layer.is_empty() {
                return;
            }
            let Ok(rows) = result else {
                let error =
                    "Could not load stickers. Check access to the local profile and refresh.";
                if !shelf.active && shelf.list_error.is_none() {
                    s.notice = Some(error.into());
                }
                shelf.list_error = Some(error);
                if matches!(shelf.work, Some(Work::Place(_))) {
                    shelf.work = None;
                }
                return;
            };
            shelf.list_error = None;
            shelf.invalidated = false;
            shelf.images.retain(|id, entry| {
                rows.iter()
                    .any(|row| row.id == *id && row.updated_at == entry.revision)
            });
            if !shelf.active {
                shelf.prune_placements(&s.card_id);
                return;
            }
            shelf.rows = rows;
            shelf.page = shelf.page.min(shelf.rows.len().saturating_sub(1) / PAGE);
            shelf.prune_placements(&s.card_id);
            if Stickers::target(&shelf.panel, &shelf.draft).is_some_and(|row| !shelf.current(row)) {
                match shelf.panel {
                    Panel::Replace(_) => shelf.reset(Panel::Edit),
                    Panel::Delete(_) | Panel::Preview(_) => shelf.reset(Panel::Library),
                    // Keep typed metadata, but retire a pending replacement picker.
                    Panel::Edit if shelf.work.is_some() => shelf.reset(Panel::Edit),
                    Panel::Edit | Panel::Library => {}
                }
                shelf.error = Some(CHANGED);
            }
            if matches!(s.stage.stickers.work, Some(Work::Place(_))) {
                finish_place(s);
            }
            next_thumbnail(s);
        },
    );
}

fn next_thumbnail(s: &mut State) {
    let shelf = &mut s.stage.stickers;
    if !shelf.active || shelf.decoding || shelf.loading || shelf.list_error.is_some() {
        return;
    }
    let Some(row) = shelf
        .displayed()
        .iter()
        .find(|row| !shelf.images.contains_key(&row.id))
        .cloned()
    else {
        return;
    };
    shelf.decoding = true;
    let generation = shelf.generation;
    let id = row.id.clone();
    s.task(
        move |h| async move {
            h.preview_sticker(&id)
                .await
                .map(|preview| preview.map(|(row, image)| (row, pixels(image))))
        },
        move |s, result| {
            let shelf = &mut s.stage.stickers;
            shelf.decoding = false;
            if shelf.active && shelf.generation == generation && shelf.displayed().contains(&row) {
                match result {
                    Ok(Some((actual, image))) if actual == row => shelf.remember(&row, Some(image)),
                    Ok(_) => {
                        invalidate(s);
                        return;
                    }
                    Err(_) => shelf.remember(&row, None),
                }
                #[cfg(feature = "ui-test")]
                if shelf.seed
                    && row.id == "cat"
                    && shelf.image("cat").is_some()
                    && s.screen == Screen::Stage
                {
                    shelf.seed = false;
                    shelf.layer.place_at("cat", None, [120., 60.], 5., 1.);
                    leave(s);
                    return;
                }
            }
            next_thumbnail(s);
        },
    );
}

#[cfg(feature = "ui-test")]
pub(crate) fn seed_stage(s: &mut State) {
    s.stage.stickers.seed = true;
    open(s);
}

fn pixels(image: image::RgbaImage) -> Pixels {
    Pixels::from_rgba(image.width(), image.height(), image.into_raw())
}

fn slug(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(base, _)| base);
    let mut id = String::new();
    for part in stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|v| !v.is_empty())
    {
        if !id.is_empty() {
            id.push('-');
        }
        id.push_str(part);
    }
    if id.is_empty() {
        return "sticker".into();
    }
    id.make_ascii_lowercase();
    id.truncate(256);
    id
}

fn read_image(file: FileHandle) -> Result<Picked, &'static str> {
    if file.path().is_some_and(|path| !path.is_file()) {
        return Err(READ_FAILED);
    }
    let advertised = file.size();
    if advertised.is_some_and(|len| len > MAX_STICKER_BYTES as u64) {
        return Err(TOO_LARGE);
    }
    let mut data = Vec::new();
    file.reader()
        .map_err(|_| READ_FAILED)?
        .take(MAX_STICKER_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| READ_FAILED)?;
    if data.len() > MAX_STICKER_BYTES {
        return Err(TOO_LARGE);
    }
    if advertised.is_some_and(|len| len != data.len() as u64) {
        return Err(READ_FAILED);
    }
    if data.is_empty() {
        return Err("The selected image is empty. Nothing was saved.");
    }
    let name = file
        .name()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim();
    if name.is_empty() || name.len() > 1024 || name.chars().any(char::is_control) {
        return Err("Choose an image with a shorter, valid file name.");
    }
    let format = image::guess_format(&data).map_err(|_| INVALID)?;
    let mime = format.to_mime_type();
    if file
        .mime()
        .is_some_and(|value| !value.eq_ignore_ascii_case(mime))
        || name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| image::ImageFormat::from_extension(ext) != Some(format))
    {
        return Err("The file type does not match the image. Choose another file.");
    }
    let image = decode_sticker(&data, Some(mime)).map_err(message)?;
    Ok(Picked {
        name: name.into(),
        mime: mime.into(),
        bytes: Arc::new(data),
        pixels: pixels(image),
    })
}

fn choose(s: &mut State, tx: &mut Tx) {
    if !s.interactive() || !s.stage.stickers.writable() || s.stage.stickers.reading {
        return;
    }
    let shelf = &mut s.stage.stickers;
    let generation = shelf.generation;
    shelf.by_keys = tx.by_keys();
    shelf.work = Some(Work::Pick);
    shelf.status = None;
    shelf.error = None;
    let options = FileDialogOptions {
        title: "Choose a sticker image".into(),
        ..Default::default()
    }
    .add_to_recent(false)
    .filter("Images", &["png", "jpg", "jpeg", "gif", "webp"]);
    tx.pick_file(options, move |s: &mut State, answer, _| {
        if !s.interactive() || s.stage.stickers.generation != generation {
            return;
        }
        let shelf = &mut s.stage.stickers;
        shelf.work = None;
        let file = match answer {
            Ok(Some(file)) => file,
            Ok(None) => {
                shelf.status = Some("Selection cancelled. Nothing was changed.");
                return;
            }
            Err(_) => {
                shelf.error = Some("Could not open the file picker. Try again.");
                return;
            }
        };
        shelf.work = Some(Work::Read);
        // A provider can still be inside read() after Back. Do not admit another
        // decode until that reader returns, even across a close and reopen.
        shelf.reading = true;
        s.task(
            move |_| async move {
                tokio::task::spawn_blocking(move || read_image(file))
                    .await
                    .unwrap_or(Err(READ_FAILED))
            },
            move |s, answer| {
                s.stage.stickers.reading = false;
                if !s.interactive() || s.stage.stickers.generation != generation {
                    return;
                }
                let shelf = &mut s.stage.stickers;
                shelf.work = None;
                match answer {
                    Err(error) => shelf.error = Some(error),
                    Ok(picked) => {
                        if matches!(shelf.panel, Panel::Library) {
                            shelf.draft.id = TextEdit::new(slug(&picked.name));
                            shelf.draft.name = TextEdit::new(&picked.name);
                        }
                        shelf.draft.picked = Some(picked);
                        shelf.reset(Panel::Edit);
                    }
                }
            },
        );
    });
}

fn save(s: &mut State) {
    if !s.interactive() || !s.stage.stickers.writable() {
        return;
    }
    let shelf = &mut s.stage.stickers;
    let draft = &shelf.draft;
    let mut id = draft.id.text.trim().to_owned();
    let mut name = draft.name.text.trim().to_owned();
    let mut label = Some(draft.label.text.trim())
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    if let Some(picked) = &draft.picked {
        if id.is_empty() {
            id = slug(&picked.name);
        }
        if name.is_empty() {
            name.clone_from(&picked.name);
        }
    }
    let target = match &shelf.panel {
        Panel::Replace(row) => Some(row),
        Panel::Edit => draft.original.as_ref(),
        _ => return,
    };
    if target.is_some_and(|row| !shelf.current(row) || row.id != id) {
        shelf.error = Some(CHANGED);
        return;
    }
    let generation = shelf.generation;
    shelf.error = None;
    shelf.status = None;
    if let Some(picked) = &draft.picked {
        if matches!(shelf.panel, Panel::Edit)
            && let Some(row) = shelf.rows.iter().find(|row| row.id == id)
        {
            shelf.reset(Panel::Replace(row.clone()));
            return;
        }
        if draft.original.is_none() && label.is_none() {
            label = target.and_then(|row| row.label.clone());
        }
        let character_id =
            target.map_or_else(|| draft.character.clone(), |row| row.character_id.clone());
        let expected_updated_at = target.map(|row| row.updated_at);
        let bytes = picked.bytes.clone();
        let mime_type = Some(picked.mime.clone());
        shelf.work = Some(Work::Save);
        s.task(
            move |h| async move {
                // Keep the reviewed bytes for a retry if the profile refuses the write.
                h.put_sticker(StickerPut {
                    id,
                    name,
                    label,
                    character_id,
                    mime_type,
                    expected_updated_at,
                    data: Arc::unwrap_or_clone(bytes),
                })
                .await
            },
            move |s, result| saved(s, generation, result),
        );
    } else if let Some(row) = target {
        let revision = row.updated_at;
        shelf.work = Some(Work::Save);
        s.task(
            move |h| async move { h.rename_sticker(&id, revision, name, label).await },
            move |s, result| {
                // Only this successful, revision-checked metadata edit proves that
                // the cached artwork is unchanged. Placements outlive the editor,
                // so advance their cache even if Back retired the draft meanwhile.
                if let Ok(row) = &result
                    && let Some(image) = s.stage.stickers.images.get_mut(&row.id)
                    && image.revision == revision
                {
                    image.revision = row.updated_at;
                    image.name.clone_from(&row.name);
                }
                saved(s, generation, result);
            },
        );
    }
}

fn saved(s: &mut State, generation: u64, result: Result<StickerInfo, StickerError>) {
    let shelf = &mut s.stage.stickers;
    shelf.work = None;
    if shelf.generation == generation {
        match result {
            Ok(row) => {
                if let Some(picked) = shelf.draft.picked.take() {
                    shelf.layer.retain(|id| id != row.id);
                    shelf.remember(&row, Some(picked.pixels));
                }
                shelf.reset(Panel::Library);
                shelf.page = 0;
                shelf.status = Some("Sticker saved.");
            }
            Err(error) => {
                shelf.reset(Panel::Edit);
                shelf.error = Some(message(error));
            }
        }
    }
    refresh(s);
}

fn delete(s: &mut State) {
    if !s.interactive() || !s.stage.stickers.writable() {
        return;
    }
    let shelf = &mut s.stage.stickers;
    let Panel::Delete(row) = &shelf.panel else {
        return;
    };
    if !shelf.current(row) {
        shelf.error = Some(CHANGED);
        return;
    }
    let generation = shelf.generation;
    let id = row.id.clone();
    let revision = row.updated_at;
    shelf.work = Some(Work::Delete);
    s.task(
        move |h| async move { h.delete_sticker(&id, revision).await },
        move |s, result| {
            let shelf = &mut s.stage.stickers;
            shelf.work = None;
            if shelf.generation == generation {
                if let Panel::Delete(row) = &shelf.panel
                    && result.is_ok()
                {
                    shelf.layer.retain(|id| id != row.id);
                    shelf.images.remove(&row.id);
                }
                shelf.reset(Panel::Library);
                match result {
                    Ok(true) => shelf.status = Some("Sticker deleted."),
                    Ok(false) => {
                        shelf.error = Some("This sticker was already gone. No sticker was deleted.")
                    }
                    Err(error) => shelf.error = Some(message(error)),
                }
            }
            refresh(s);
        },
    );
}

fn finish_place(s: &mut State) {
    let hidden = s.stage.hidden;
    let shelf = &mut s.stage.stickers;
    let Some(Work::Place(row)) = shelf.work.take() else {
        return;
    };
    if !shelf.active {
        return;
    }
    if !shelf.current(&row) || shelf.image(&row.id).is_none() {
        shelf.error = Some(CHANGED);
    } else if row
        .character_id
        .as_ref()
        .is_some_and(|owner| *owner != s.card_id)
    {
        shelf.error = Some("Switch to the linked character before placing this sticker.");
    } else if hidden {
        shelf.error = Some("Show the character on stage before placing a sticker.");
    } else if !shelf.layer.place(&row.id, shelf.duration) {
        shelf.error = Some("The stage is full. Remove a sticker and try again.");
    } else {
        s.navigate(Screen::Stage);
    }
}

fn action(
    s: &State,
    item: &StickerInfo,
    key: &str,
    title: &str,
    perform: fn(&mut State, StickerInfo),
) -> El {
    let id = item.id.clone();
    let revision = item.updated_at;
    let generation = s.stage.stickers.generation;
    theme::tx_button(
        &s.theme,
        &format!("sticker-{key}-{id}"),
        title,
        move |s, tx| {
            let shelf = &s.stage.stickers;
            if !s.interactive() || !shelf.writable() || shelf.generation != generation {
                return;
            }
            if let Some(row) = shelf
                .rows
                .iter()
                .find(|row| row.id == id && row.updated_at == revision)
            {
                let item = row.clone();
                s.stage.stickers.by_keys = tx.by_keys();
                perform(s, item);
            }
        },
    )
    .label(format!("{title} {}", item.name))
    .disabled(!s.stage.stickers.writable())
}

fn place(s: &mut State, row: StickerInfo) {
    let shelf = &mut s.stage.stickers;
    shelf.work = Some(Work::Place(row));
    shelf.error = None;
    shelf.status = None;
    // Even a warm thumbnail is not authority to place a deleted/replaced image.
    refresh(s);
}

fn edit(s: &mut State, item: StickerInfo) {
    let shelf = &mut s.stage.stickers;
    shelf.reset(Panel::Edit);
    shelf.draft = Draft {
        id: TextEdit::new(&item.id),
        name: TextEdit::new(&item.name),
        label: TextEdit::new(item.label.as_deref().unwrap_or_default()),
        character: item.character_id.clone(),
        original: Some(item),
        picked: None,
    };
}

fn buttons() -> El {
    row().w_full().gap(8.).flex_wrap()
}

fn picture(key: &str, label: &str, pixels: &Pixels, side: f32) -> El {
    el().key(key)
        .role("img")
        .label(label)
        .size(side, side)
        .max_w_full()
        .pixels_fit(pixels, SurfaceFit::Fit)
}

fn details(s: &State, item: &StickerInfo) -> El {
    let t = &s.theme;
    let mut body = col()
        .min_w(0.)
        .gap(4.)
        .child(
            text(&item.name)
                .color(t.text)
                .font(t.kit.ty.ui_medium)
                .wrap(),
        )
        .child(theme::hint(
            t,
            &format!("{} · {} bytes", item.id, item.size),
        ));
    if let Some(label) = &item.label {
        body = body.child(theme::hint(t, label));
    }
    if let Some(id) = &item.character_id {
        let name = s
            .cards
            .iter()
            .find(|card| card.id == *id)
            .map_or(id, |card| &card.name);
        let link = if *id == s.card_id {
            format!("Character: {name}")
        } else {
            format!("Switch to {name} to place this sticker.")
        };
        body = body.child(theme::hint(t, &link));
    }
    body
}

fn tile(s: &State, item: &StickerInfo) -> El {
    let t = &s.theme;
    let shelf = &s.stage.stickers;
    let id = &item.id;
    let mut info = row().w_full().gap(12.).center_y();
    let mut actions = buttons();
    if let Some(pixels) = shelf.image(id) {
        info = info.child(picture(
            &format!("sticker-thumbnail-{id}"),
            &item.name,
            pixels,
            84.,
        ));
        if item
            .character_id
            .as_ref()
            .is_none_or(|owner| *owner == s.card_id)
        {
            actions = actions.child(action(s, item, "place", "Place", place));
        }
    } else if !shelf.invalidated && shelf.images.contains_key(id) {
        info = info.child(
            theme::hint(t, "Preview unavailable")
                .max_w(94.)
                .key(format!("sticker-unavailable-{id}")),
        );
    } else {
        info = info.child(theme::hint(t, "Loading…").role("status"));
    }
    if shelf.images.contains_key(id) {
        actions = actions.child(action(s, item, "preview", "Preview", |s, row| {
            s.stage.stickers.reset(Panel::Preview(row));
        }));
    }
    col()
        .key(format!("sticker-row-{id}"))
        .role("group")
        .label(&item.name)
        .w_full()
        .padding(12.)
        .gap(12.)
        .radius(16.)
        .fill(t.surface)
        .child(info.child(details(s, item).grow(1.)))
        .child(
            actions
                .child(action(s, item, "edit", "Edit", edit))
                .child(action(s, item, "delete", "Delete", |s, row| {
                    s.stage.stickers.reset(Panel::Delete(row));
                })),
        )
}

fn refresh_button(s: &State) -> El {
    theme::button(&s.theme, "stickers-refresh", "Refresh", |s| {
        let shelf = &mut s.stage.stickers;
        if !shelf.idle() {
            return;
        }
        shelf.images.retain(|_, image| image.pixels.is_some());
        shelf.error = None;
        shelf.status = None;
        refresh(s);
    })
    .disabled(!s.stage.stickers.idle())
}

fn library(s: &State) -> El {
    let t = &s.theme;
    let shelf = &s.stage.stickers;
    let mut actions = buttons()
        .child(
            theme::tx_button(t, "stickers-add", "Add image", choose)
                .disabled(!shelf.writable() || shelf.reading),
        )
        .child(refresh_button(s));
    if !shelf.layer.is_empty() {
        actions = actions.child(
            theme::button(t, "stickers-clear", "Clear stage stickers", |s| {
                let shelf = &mut s.stage.stickers;
                shelf.layer.clear();
                shelf.prune_images();
                shelf.status = Some("Stage stickers cleared. Your library is unchanged.");
            })
            .disabled(!shelf.idle()),
        );
    }
    let mut body = col()
        .w_full()
        .gap(12.)
        .child(actions.key("sticker-library-actions"));
    if shelf.rows.is_empty() {
        if !shelf.loading && shelf.list_error.is_none() {
            body = body.child(theme::title(t, "No stickers yet.").key("stickers-empty"));
        }
        return body.child(theme::hint(t, "Choose a PNG, JPEG, GIF or WebP image up to 768 KiB. Review it before saving to this device.").key("sticker-import-help"));
    }
    let mut choices = buttons();
    for (key, title, duration) in [
        ("60", "60 seconds", Some(Duration::from_secs(60))),
        ("300", "5 minutes", Some(Duration::from_secs(300))),
        ("stay", "Until removed", None),
    ] {
        let selected = duration == shelf.duration;
        let key = format!("sticker-duration-{key}");
        let choose = move |s: &mut State| s.stage.stickers.duration = duration;
        let control = if selected {
            theme::primary(t, &key, title, choose)
        } else {
            theme::button(t, &key, title, choose)
        };
        choices = choices.child(control.selected(selected).disabled(!shelf.idle()));
    }
    body = body
        .child(
            theme::hint(t, "How long should the next sticker stay on stage?")
                .key("sticker-duration-prompt"),
        )
        .child(choices.key("sticker-duration-options"));
    for item in shelf.displayed() {
        body = body.child(tile(s, item));
    }
    if shelf.rows.len() > PAGE {
        let mut pages = buttons();
        for (key, label, next) in [
            ("prev", "Previous", shelf.page.checked_sub(1)),
            ("next", "Next", Some(shelf.page + 1)),
        ] {
            if let Some(page) = next.filter(|page| page * PAGE < shelf.rows.len()) {
                pages = pages.child(
                    theme::tx_button(t, &format!("stickers-{key}"), label, move |s, tx| {
                        let shelf = &mut s.stage.stickers;
                        if shelf.idle() && page * PAGE < shelf.rows.len() {
                            shelf.page = page;
                            shelf.prune_images();
                            next_thumbnail(s);
                            tx.scroll_to_instant("settings-stage-scroll", 0., 0.);
                            tx.focus("stickers-add", tx.by_keys());
                        }
                    })
                    .disabled(!shelf.idle()),
                );
            }
        }
        body = body
            .child(theme::hint(
                t,
                &format!(
                    "Page {} of {}",
                    shelf.page + 1,
                    shelf.rows.len().div_ceil(PAGE)
                ),
            ))
            .child(pages.key("sticker-page-actions"));
    }
    body
}

fn cancel(s: &mut State) {
    back(s);
}

fn preview(s: &State, item: &StickerInfo) -> El {
    let t = &s.theme;
    let mut body = col().w_full().gap(16.).child(details(s, item));
    let mut actions = buttons().child(theme::button(t, "sticker-preview-close", "Close", cancel));
    if let Some(image) = s.stage.stickers.image(&item.id) {
        body = body.child(picture("sticker-preview-image", &item.name, image, 300.));
        if item
            .character_id
            .as_ref()
            .is_none_or(|owner| *owner == s.card_id)
        {
            actions = actions.child(action(s, item, "place", "Place", place));
        }
    } else {
        body = body.child(theme::hint(t, "Preview unavailable for this sticker. Close and refresh, or edit it to choose another image.").role("alert"));
    }
    body.child(actions)
}

fn editor(s: &State) -> El {
    let t = &s.theme;
    let shelf = &s.stage.stickers;
    let draft = &shelf.draft;
    let stale = draft
        .original
        .as_ref()
        .is_some_and(|row| !shelf.current(row));
    let locked = !shelf.writable() || stale;
    let mut body = col().w_full().gap(12.);
    if let Some(image) = draft.picked.as_ref().map(|p| &p.pixels).or_else(|| {
        draft
            .original
            .as_ref()
            .and_then(|item| shelf.image(&item.id))
    }) {
        body = body.child(picture(
            "sticker-draft-preview",
            "Sticker preview",
            image,
            156.,
        ));
    }
    body = body.child(
        theme::tx_button(t, "sticker-choose-image", "Choose another image", choose)
            .disabled(locked || shelf.reading),
    );
    if let Some(row) = &draft.original {
        body = body.child(theme::hint(t, &format!("Sticker ID: {}", row.id)));
    } else {
        body = body.child(
            theme::field(t, "sticker-id", "Sticker ID", &draft.id, |s| {
                &mut s.stage.stickers.draft.id
            })
            .disabled(locked),
        );
    }
    body = body
        .child(
            theme::field(t, "sticker-name", "Display name", &draft.name, |s| {
                &mut s.stage.stickers.draft.name
            })
            .disabled(locked),
        )
        .child(
            theme::field(t, "sticker-label", "Label (optional)", &draft.label, |s| {
                &mut s.stage.stickers.draft.label
            })
            .disabled(locked),
        );
    if draft.original.is_none() && (!s.card_id.is_empty() || draft.character.is_some()) {
        let linked = draft.character.is_some();
        let target = s.card_id.clone();
        body = body.child(
            theme::button(
                t,
                "sticker-link",
                if linked {
                    "Use with all characters"
                } else {
                    "Link to current character"
                },
                move |s| {
                    s.stage.stickers.draft.character = (!linked).then(|| target.clone());
                },
            )
            .disabled(locked),
        );
    }
    if let Some(id) = &draft.character {
        let name = s.cards.iter().find(|c| c.id == *id).map_or(id, |c| &c.name);
        body = body
            .child(theme::hint(t, &format!("Linked to {name}")).key("sticker-linked-character"));
    }
    body.child(
        buttons()
            .child(
                theme::button(t, "sticker-edit-cancel", "Cancel", cancel)
                    .disabled(shelf.committing()),
            )
            .child(theme::primary(t, "sticker-save", "Save sticker", save).disabled(locked)),
    )
}

fn confirmation(s: &State, item: &StickerInfo, replacing: bool) -> El {
    let t = &s.theme;
    let shelf = &s.stage.stickers;
    let generation = shelf.generation;
    let confirm = move |s: &mut State| {
        if s.stage.stickers.generation != generation {
            return;
        }
        if replacing {
            save(s);
        } else {
            delete(s);
        }
    };
    let (title, warning, confirm) = if replacing {
        (
            "Replace sticker?",
            "This replaces the saved image and removes its copies from the stage. The character link stays the same. This cannot be undone.",
            theme::primary(t, "sticker-replace-confirm", "Replace", confirm),
        )
    } else {
        (
            "Delete sticker?",
            "This permanently deletes the sticker from your library and removes every copy from the stage. This cannot be undone.",
            theme::primary(t, "sticker-delete-confirm", "Delete", confirm),
        )
    };
    let body = col()
        .w_full()
        .gap(12.)
        .padding(16.)
        .radius(12.)
        .fill(t.surface)
        .child(theme::title(t, title))
        .child(details(s, item))
        .child(theme::hint(t, warning).color(t.danger));
    body.child(
        buttons()
            .child(
                theme::button(t, "sticker-confirm-cancel", "Cancel", cancel)
                    .disabled(shelf.committing()),
            )
            .child(confirm.disabled(!shelf.writable())),
    )
}

pub(crate) fn view(s: &State) -> El {
    let shelf = &s.stage.stickers;
    let t = &s.theme;
    let mut body = col().key("stickers").w_full().gap(12.);
    if shelf.loading {
        body = body.child(
            theme::hint(t, "Loading stickers…")
                .key("stickers-loading")
                .role("status"),
        );
    }
    if shelf.reading && !matches!(shelf.work, Some(Work::Read)) {
        body = body.child(
            theme::hint(t, "Finishing the cancelled image read…")
                .key("stickers-cancelling")
                .role("status"),
        );
    }
    if let Some(work) = &shelf.work {
        let text = match work {
            Work::Pick => "Choosing an image…",
            Work::Read => "Reading the image…",
            Work::Place(_) => "Checking the sticker…",
            Work::Save => "Saving sticker…",
            Work::Delete => "Deleting sticker…",
        };
        body = body.child(theme::hint(t, text).key("stickers-working").role("status"));
    }
    if let Some(error) = shelf.list_error.or(shelf.error) {
        body = body.child(
            theme::hint(t, error)
                .key("stickers-error")
                .color(t.danger)
                .role("alert"),
        );
    } else if let Some(status) = shelf.status {
        body = body.child(theme::hint(t, status).key("stickers-status").role("status"));
    }
    if !matches!(shelf.panel, Panel::Library) && shelf.list_error.is_some() {
        body = body.child(refresh_button(s));
    }
    let panel = match &shelf.panel {
        Panel::Library => library(s).key("sticker-library"),
        Panel::Preview(row) => preview(s, row).key("sticker-preview"),
        Panel::Delete(row) => confirmation(s, row, false).key("sticker-delete-review"),
        Panel::Edit => editor(s).key("sticker-editor"),
        Panel::Replace(row) => confirmation(s, row, true).key("sticker-replace-review"),
    };
    body.child(panel.on_mount(mount_panel))
}
