// SPDX-License-Identifier: MIT
//! Durable display assets and edits to the local stage-model catalog.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{SystemTime, UNIX_EPOCH};

use anima_core::cards::AiriOutfit;
use anima_core::settings::{SettingsSection, StageModelSettings};
use anima_types::{CatalogDescriptor, CatalogFormat};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use uuid::Uuid;

use crate::{profile, RuntimeError, RuntimeHandle};

/// Card file reference resolved against the current profile, never a provider URI.
pub const MODEL_ASSET_PREFIX: &str = "model-asset:";

/// One user choice. Leaving its stage cancels work that has not committed yet.
#[derive(Clone, Default)]
pub struct ModelImport(Arc<AtomicBool>);

impl ModelImport {
    /// Abandon an uncommitted document without changing the current selection.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    fn check(&self) -> Result<(), ModelImportError> {
        if self.0.load(Ordering::Acquire) {
            Err(ModelImportError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// User-safe failure while importing a model or portrait from a document provider.
#[derive(Debug, thiserror::Error)]
pub enum ModelImportError {
    /// The originating user action was dismissed before committing.
    #[error("The model selection was cancelled.")]
    Cancelled,
    /// A single provider grant cannot supply neighbouring model files.
    #[error("This file needs companion assets. Choose a self-contained model ZIP or a single portrait image instead.")]
    BundleRequired,
    /// The file extension does not match the requested display format.
    #[error("Choose a matching VRM, model ZIP or portrait image.")]
    Unsupported,
    /// The provider advertised or delivered too many bytes.
    #[error("This file is too large. Choose an image up to 64 MiB or a model up to 256 MiB.")]
    TooLarge,
    /// The document was empty, changed size, or could not be read in full.
    #[error("The selected file could not be read completely. Choose it again.")]
    Incomplete,
    /// The profile could not publish the file and its card reference.
    #[error("The model could not be saved to this profile. Please try again.")]
    Save,
}

impl From<RuntimeError> for ModelImportError {
    fn from(_: RuntimeError) -> Self {
        Self::Save
    }
}

fn limit(kind: &str, extension: &str) -> Result<u64, ModelImportError> {
    match (kind, extension) {
        ("vrm", "vrm") | ("live2d" | "spine" | "mmd", "zip") => Ok(256 * 1024 * 1024),
        ("tachie", "png" | "jpg" | "jpeg" | "webp") => Ok(64 * 1024 * 1024),
        (_, "json" | "pmx" | "pmd") => Err(ModelImportError::BundleRequired),
        _ => Err(ModelImportError::Unsupported),
    }
}

fn catalog_format(kind: &str) -> Result<CatalogFormat, ModelImportError> {
    match kind {
        "vrm" => Ok(CatalogFormat::Vrm),
        "live2d" => Ok(CatalogFormat::Live2dZip),
        "spine" => Ok(CatalogFormat::SpineZip),
        "mmd" => Ok(CatalogFormat::PmxZip),
        _ => Err(ModelImportError::Unsupported),
    }
}

fn directory(support: &Path) -> Result<PathBuf, RuntimeError> {
    let root = support.join("models");
    if profile::resolve_directory(&root).map_err(|_| RuntimeError::Store)? != root {
        return Err(RuntimeError::Store);
    }
    Ok(root)
}

fn stage_document(
    root: &Path,
    advertised: Option<u64>,
    mut reader: impl Read,
    limit: u64,
    operation: &ModelImport,
) -> Result<NamedTempFile, ModelImportError> {
    use std::io::Write;
    if advertised.is_some_and(|size| size > limit) {
        return Err(ModelImportError::TooLarge);
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .recursive(true)
        .create(root)
        .map_err(|_| ModelImportError::Save)?;
    let mut temp = NamedTempFile::new_in(root).map_err(|_| ModelImportError::Save)?;
    let mut count = 0u64;
    let mut chunk = [0u8; 64 * 1024];
    loop {
        operation.check()?;
        let remaining = (limit + 1 - count).min(chunk.len() as u64) as usize;
        let n = match reader.read(&mut chunk[..remaining]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ModelImportError::Incomplete),
        };
        count += n as u64;
        if count > limit {
            return Err(ModelImportError::TooLarge);
        }
        temp.write_all(&chunk[..n])
            .map_err(|_| ModelImportError::Save)?;
    }
    if count == 0 || advertised.is_some_and(|size| size != count) {
        return Err(ModelImportError::Incomplete);
    }
    temp.as_file()
        .sync_all()
        .map_err(|_| ModelImportError::Save)?;
    Ok(temp)
}

impl RuntimeHandle {
    /// Import one explicitly chosen, pathless document. The opener and its
    /// reader run on a blocking worker, without holding the profile write gate.
    pub async fn import_card_model<R: Read + Send + 'static>(
        &self,
        card: String,
        kind: &str,
        extension: &str,
        operation: ModelImport,
        open: impl FnOnce() -> io::Result<(Option<u64>, R)> + Send + 'static,
    ) -> Result<(), ModelImportError> {
        let card_kind = kind.to_owned();
        self.import_document(
            kind,
            extension,
            operation,
            open,
            move |services, file, _| {
                crate::cards::save_card_model(services, &card, &card_kind, file)
                    .map(|_| ())
                    .map_err(|_| ModelImportError::Save)
            },
        )
        .await
    }

    /// Copy a chosen, self-contained provider document into this profile and
    /// add it to the library. Selection is a separate, revision-bound action.
    pub async fn import_catalog_model<R: Read + Send + 'static>(
        &self,
        kind: &str,
        extension: &str,
        operation: ModelImport,
        open: impl FnOnce() -> io::Result<(Option<u64>, R)> + Send + 'static,
    ) -> Result<ModelEntry, ModelImportError> {
        let format = catalog_format(kind)?;
        self.import_document(
            kind,
            extension,
            operation,
            open,
            move |services, file, op| append_model(services, format, "Imported model", file, op),
        )
        .await
    }

    /// Keep an explicitly chosen desktop file in place. Neither its path nor
    /// its filename becomes a display label or a catalog identity.
    pub async fn add_catalog_model(
        &self,
        kind: &str,
        path: PathBuf,
        operation: ModelImport,
    ) -> Result<ModelEntry, ModelImportError> {
        let format = catalog_format(kind)?;
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .ok_or(ModelImportError::Unsupported)?;
        let max = limit(kind, &extension.to_ascii_lowercase())?;
        self.write(move |services| {
            operation.check()?;
            let file = path.to_str().ok_or(ModelImportError::Unsupported)?;
            if !path.is_absolute() || file.trim() != file || !local_reference(file) {
                return Err(ModelImportError::Unsupported);
            }
            let metadata = fs::symlink_metadata(&path).map_err(|_| ModelImportError::Incomplete)?;
            if !metadata.is_file() || metadata.len() == 0 {
                return Err(ModelImportError::Incomplete);
            }
            if metadata.len() > max {
                return Err(ModelImportError::TooLarge);
            }
            append_model(services, format, "Local model", file, &operation)
        })
        .await
    }

    async fn import_document<R: Read + Send + 'static, T: Send + 'static>(
        &self,
        kind: &str,
        extension: &str,
        operation: ModelImport,
        open: impl FnOnce() -> io::Result<(Option<u64>, R)> + Send + 'static,
        publish: impl FnOnce(&crate::Services, &str, &ModelImport) -> Result<T, ModelImportError>
            + Send
            + 'static,
    ) -> Result<T, ModelImportError> {
        let extension = extension.to_ascii_lowercase();
        let limit = limit(kind, &extension)?;
        let permit = self.acquire()?;
        tokio::task::spawn_blocking(move || {
            operation.check()?;
            let root = directory(&permit.paths.support)?;
            let (advertised, reader) = open().map_err(|_| ModelImportError::Incomplete)?;
            let temp = stage_document(&root, advertised, reader, limit, &operation)?;
            // One counted operation through shutdown, but provider I/O must not
            // block unrelated saves. Recheck cancellation *after* writer admission.
            let _gate = permit
                .write_gate
                .lock()
                .map_err(|_| ModelImportError::Save)?;
            operation.check()?;
            let root = directory(&permit.paths.support)?;
            let name = format!("{}.{extension}", Uuid::new_v4());
            let path = root.join(&name);
            drop(
                temp.persist_noclobber(&path)
                    .map_err(|_| ModelImportError::Save)?,
            );
            let reference = format!("{MODEL_ASSET_PREFIX}{name}");
            let result = (|| {
                #[cfg(unix)]
                fs::File::open(&root)
                    .and_then(|dir| dir.sync_all())
                    .map_err(|_| ModelImportError::Save)?;
                operation.check()?;
                publish(&permit, &reference, &operation)
            })();
            if result.is_err() {
                fs::remove_file(path).map_err(|_| ModelImportError::Save)?;
            }
            result
        })
        .await
        .map_err(|_| ModelImportError::Save)?
    }

    /// Resolve only an exact generated reference under this profile's models
    /// directory. Never interpret the card value as a path or search the cache.
    pub async fn model_asset_path(
        &self,
        kind: &str,
        reference: &str,
    ) -> Result<PathBuf, RuntimeError> {
        let (name, max) = imported_reference(kind, reference)?;
        let name = name.to_owned();
        self.read(move |services| imported_path(&services.paths.support, &name, max))
            .await
    }
}

fn imported_reference<'a>(kind: &str, reference: &'a str) -> Result<(&'a str, u64), RuntimeError> {
    let name = reference
        .strip_prefix(MODEL_ASSET_PREFIX)
        .ok_or(RuntimeError::Store)?;
    let (id, extension) = name.split_once('.').ok_or(RuntimeError::Store)?;
    let uuid = Uuid::parse_str(id).map_err(|_| RuntimeError::Store)?;
    if uuid.get_version_num() != 4
        || uuid.get_variant() != uuid::Variant::RFC4122
        || uuid.to_string() != id
    {
        return Err(RuntimeError::Store);
    }
    Ok((
        name,
        limit(kind, extension).map_err(|_| RuntimeError::Store)?,
    ))
}

fn imported_path(support: &Path, name: &str, max: u64) -> Result<PathBuf, RuntimeError> {
    let path = directory(support)?.join(name);
    let metadata = profile::checked_file(&path, false)
        .map_err(|_| RuntimeError::Store)?
        .ok_or(RuntimeError::Store)?;
    if metadata.len() == 0 || metadata.len() > max {
        return Err(RuntimeError::Store);
    }
    Ok(path)
}

const MISSING_FILE: &str = "The model file does not exist on this device.";
const OFFLINE_MODEL: &str = "This model is not available offline. Choose a local model file.";
const INVALID_MODEL: &str =
    "The selected model is not valid. Choose a VRM, Live2D, Spine, MMD or portrait file.";

/// A remote reference is only a cache identity. It never authorizes a download.
pub fn valid_remote(value: &str) -> bool {
    value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
        .is_some_and(|rest| {
            !rest.starts_with('/')
                && !rest.chars().any(char::is_whitespace)
                && reqwest::Url::parse(value).is_ok_and(|parsed| parsed.has_host())
        })
}

// Match the legacy URL-keyed model-cache mapping. This is a filename, not a security hash.
fn cache_key(value: &str) -> String {
    let mut a = 0xcbf29ce484222325_u64;
    let mut b = 0x9e3779b97f4a7c15_u64;
    for unit in value.encode_utf16() {
        a = (a ^ u64::from(unit)).wrapping_mul(0x100000001b3);
        b = b
            .wrapping_add(u64::from(unit))
            .wrapping_add(b << 6)
            .wrapping_add(b >> 2);
    }
    format!("{a:016x}{b:016x}")
}

fn local_reference(value: &str) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let path = Path::new(value);
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
                || !path.is_absolute()
            {
                return false;
            }
        } else if path.has_root() {
            return false;
        }
    }
    #[cfg(not(windows))]
    if value.starts_with("//") || value.starts_with(r"\\") {
        return false;
    }
    !value.contains('\0')
        && !value.contains("://")
        && !value.starts_with(MODEL_ASSET_PREFIX)
        && !value.trim().is_empty()
}

/// Decode a local file URI or plain path without dereferencing a provider,
/// network share or profile-owned model token.
pub fn local_path(value: &str) -> Result<PathBuf, &'static str> {
    if let Some(file) = value.strip_prefix("file://") {
        let file = file.strip_prefix("localhost").unwrap_or(file);
        if !file.starts_with('/') {
            return Err(INVALID_MODEL);
        }
        let bytes = file.as_bytes();
        let mut decoded = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let hex = bytes.get(i + 1..i + 3).ok_or(INVALID_MODEL)?;
                let hex = std::str::from_utf8(hex).map_err(|_| INVALID_MODEL)?;
                decoded.push(u8::from_str_radix(hex, 16).map_err(|_| INVALID_MODEL)?);
                i += 3;
            } else {
                decoded.push(bytes[i]);
                i += 1;
            }
        }
        let path = String::from_utf8(decoded).map_err(|_| INVALID_MODEL)?;
        #[cfg(windows)]
        let path = path.strip_prefix('/').ok_or(INVALID_MODEL)?;
        let path = PathBuf::from(path);
        if !path.is_absolute() || !local_reference(path.to_str().ok_or(INVALID_MODEL)?) {
            return Err(INVALID_MODEL);
        }
        return Ok(path);
    }
    if !local_reference(value) {
        return Err(INVALID_MODEL);
    }
    Ok(PathBuf::from(value))
}

/// Resolve exactly the reference chosen by Stage, without opening the model or
/// searching other locations. The cache argument is the profile's cache root.
pub fn resolve_asset(value: &str, source: &str, cache: &Path) -> Result<PathBuf, &'static str> {
    if source == "url" {
        if !valid_remote(value) {
            return Err(INVALID_MODEL);
        }
        let root = cache.join("model-cache");
        if profile::resolve_directory(&root).map_err(|_| OFFLINE_MODEL)? != root {
            return Err(OFFLINE_MODEL);
        }
        let path = root.join(format!("{}.bin", cache_key(value)));
        let metadata = profile::checked_file(&path, false)
            .map_err(|_| OFFLINE_MODEL)?
            .ok_or(OFFLINE_MODEL)?;
        if metadata.len() == 0 {
            return Err(OFFLINE_MODEL);
        }
        return Ok(path);
    }
    // Explicit local selections can be relative to a model bundle. Unlike
    // cache keys and profile tokens, they are not joined to a trusted root.
    let path = local_path(value)?
        .canonicalize()
        .map_err(|_| MISSING_FILE)?;
    let metadata = fs::metadata(&path).map_err(|_| MISSING_FILE)?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(MISSING_FILE);
    }
    Ok(path)
}

/// The saved stage default and editable metadata, without paths or opaque
/// descriptor extensions. Browsing a row does not change the default.
pub struct ModelCatalog {
    /// Unique (stable ID, display name, supported format) choices in catalog order.
    pub choices: Vec<(String, String, CatalogFormat)>,
    /// Empty when unset. An unreadable ID leaves only the read-only choices.
    pub default_id: Option<String>,
    /// Requested or saved ID, retained even when missing; empty means no selection.
    pub selected_id: String,
    /// Validated mappings for the exact ID, never a substitute row.
    pub selected: Option<ModelMappings>,
}

/// Asset presence, independent of decoding, licensing and renderer support.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelAvailability {
    /// A local file at the recorded location.
    Local,
    /// A validated private file in this profile's durable model store.
    Imported,
    /// A file for this exact URL in this profile's disposable cache.
    Cached,
    /// Absent, unreadable or unsafe to resolve on this device.
    Missing,
}

/// Selectable catalog references, not a playback report.
#[derive(Clone, PartialEq, Eq)]
pub struct ModelInventory {
    /// Unique, locally recorded choices in catalog order. No asset is opened.
    pub entries: Vec<ModelEntry>,
    /// The profile default, even if missing from the catalog. None means unset.
    pub default_id: Option<String>,
}

/// A display-safe choice. Neither the asset location nor private metadata is exposed.
#[derive(Clone, PartialEq, Eq)]
pub struct ModelEntry {
    /// Exact stable ID, also disambiguating entries with the same display name.
    pub id: String,
    /// Display name, or the safe ID if the name is blank or path-like.
    pub name: String,
    /// Stored asset format, independent of backend availability and licensing.
    pub format: CatalogFormat,
    /// Presence at the time this inventory was read, not part of the revision.
    pub availability: ModelAvailability,
    /// The reviewed descriptor and default required for an explicit selection.
    pub target: ModelTarget,
}

impl ModelEntry {
    /// Format families for browsing the local catalog.
    pub const FORMAT_LABELS: [&'static str; 4] = ["VRM", "Live2D", "Spine", "MMD"];

    /// Family shown in the catalog, including directory and archive variants.
    pub fn format_label(&self) -> &'static str {
        match self.format {
            CatalogFormat::Vrm => Self::FORMAT_LABELS[0],
            CatalogFormat::Live2dZip | CatalogFormat::Live2dDirectory => Self::FORMAT_LABELS[1],
            CatalogFormat::SpineZip => Self::FORMAT_LABELS[2],
            CatalogFormat::PmxZip | CatalogFormat::PmxDirectory | CatalogFormat::Pmd => {
                Self::FORMAT_LABELS[3]
            }
        }
    }
}

/// One exact descriptor, including its unknown fields. Only a stage-default
/// change also depends on the observed default; sibling edits never retarget it.
#[derive(Clone, PartialEq, Eq)]
pub struct ModelTarget {
    id: String,
    format: CatalogFormat,
    revision: sha2::digest::Output<Sha256>,
    observed_default: Arc<str>,
}

impl ModelTarget {
    /// Opaque descriptor fingerprint for a saved setup choice. A profile-default
    /// change alone does not affect a character's explicit model override.
    pub fn revision(&self) -> String {
        revision_hex(&self.revision)
    }

    /// Match the same reviewed asset when restoring browse focus after a save.
    /// A subsequent write still checks the observed profile default separately.
    pub fn same_descriptor(&self, other: &Self) -> bool {
        self.id == other.id && self.format == other.format && self.revision == other.revision
    }

    /// Whether this descriptor supports VRM mesh outfit slots.
    pub fn supports_outfits(&self) -> bool {
        self.format == CatalogFormat::Vrm
    }

    /// Whether this VRM or MMD descriptor can store editable aura bindings.
    pub fn supports_vfx(&self) -> bool {
        matches!(
            self.format,
            CatalogFormat::Vrm
                | CatalogFormat::PmxZip
                | CatalogFormat::PmxDirectory
                | CatalogFormat::Pmd
        )
    }
}

/// Committed catalog metadata for a single model, independent of live playback.
pub struct ModelMappings {
    /// Identity and revision required to apply the next edit.
    pub target: ModelTarget,
    /// Display name, not necessarily unique.
    pub name: String,
    /// Expression cues, including disabled rows, in stored order.
    pub expressions: Vec<ModelCapability>,
    /// Motion cues in their own alias namespace, including disabled rows.
    pub motions: Vec<ModelCapability>,
    /// Model mesh slots in stored order, not the character card's wardrobe.
    pub outfits: Vec<AiriOutfit>,
    keywords: [Vec<String>; 4],
}

impl ModelMappings {
    /// Ordered keywords. Defaults apply only when the whole mapping is absent.
    pub fn keywords(&self, aura: Aura) -> &[String] {
        &self.keywords[aura as usize]
    }
}

/// One cue mapping. Its key and label must not alias another row of the same kind.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCapability {
    /// Exact backend key used to identify the row during an edit.
    pub raw_key: String,
    /// Display and cue alias; a blank or missing label resolves to the raw key.
    #[serde(default)]
    pub label: String,
    /// Whether future cues may resolve this row; defaults to true when absent.
    #[serde(default = "usable_by_default")]
    pub usable: bool,
}

fn usable_by_default() -> bool {
    true
}

/// Separates independently named model capability lists.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CapabilityKind {
    /// Facial expression addressed by an emotion cue.
    Expression,
    /// Motion addressed by a motion cue, never a facial morph.
    Motion,
}

impl CapabilityKind {
    fn field(self) -> &'static str {
        match self {
            Self::Expression => "expressionCapabilities",
            Self::Motion => "motionCapabilities",
        }
    }
}

/// Supported effect keyword groups. Editing a group does not trigger an effect.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Aura {
    /// Fire Boost bindings.
    Fire,
    /// Electric Boost bindings.
    Electric,
    /// Magic Boost bindings.
    Magic,
    /// Verdant Boost bindings.
    Verdant,
}

impl Aura {
    /// Editable groups in display order, including groups with no keywords.
    pub const ALL: [Self; 4] = [Self::Fire, Self::Electric, Self::Magic, Self::Verdant];

    /// Stable key in the descriptor's VFX mapping.
    pub fn key(self) -> &'static str {
        match self {
            Self::Fire => "fire",
            Self::Electric => "electric",
            Self::Magic => "magic",
            Self::Verdant => "verdant",
        }
    }

    /// Canonical keywords used when no saved VFX mappings are present.
    pub fn defaults(self) -> &'static [&'static str] {
        match self {
            Self::Fire => &["angry", "anger", "rage", "furious", "fire", "burn"],
            Self::Electric => &[
                "excited",
                "focused",
                "spark",
                "electric",
                "shocked",
                "energetic",
            ],
            Self::Magic => &[
                "magic", "mystic", "arcane", "wonder", "spell", "curious", "think",
            ],
            Self::Verdant => &["peaceful", "calm", "verdant", "nature", "healed", "relax"],
        }
    }
}

/// No action can change a descriptor's identity, format, file, card, or source.
pub enum ModelChange {
    /// Use the exact reviewed descriptor for characters without a model override.
    SetStageDefault,
    /// Set the label for a kind and exact raw key; blank restores the key.
    Rename(CapabilityKind, String, String),
    /// Set whether a kind and exact raw key may resolve future cues.
    SetUsable(CapabilityKind, String, bool),
    /// Append a VRM slot enabled by default, up to eight slots per model.
    AddOutfit {
        /// Nonblank display name, trimmed on save.
        name: String,
        /// Optional grouping tag; an empty string means untagged.
        tag: String,
        /// Mesh names; at least one must remain after trimming and dropping blanks.
        meshes: Vec<String>,
    },
    /// Set the default flag at a zero-based slot index in the target revision.
    SetOutfitDefault(usize, bool),
    /// Remove the zero-based slot in the target revision, not a card outfit.
    RemoveOutfit(usize),
    /// Append a trimmed, lowercase keyword unique within this effect.
    Bind(Aura, String),
    /// Remove the exact stored keyword from one effect.
    Unbind(Aura, String),
    /// Restore the default keyword list for one effect only.
    Reset(Aura),
}

/// User-safe catalog failures that disclose neither stored values nor file paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ModelEditError {
    /// The section has an invalid shape or cannot identify rows uniquely.
    #[error("The model catalog is malformed or has duplicate IDs. Nothing was changed.")]
    Catalog,
    /// The selected descriptor contains invalid or ambiguous metadata.
    #[error("This model’s stored mappings are malformed or ambiguous. Nothing was changed.")]
    Mappings,
    /// The format is unknown or the requested control is unavailable for it.
    #[error("This model format does not support these controls.")]
    Unsupported,
    /// The target revision or a referenced row no longer matches storage.
    #[error("This model changed or was removed. Reload before editing it again.")]
    Conflict,
    /// A proposed label would shadow another cue under ASCII case folding.
    #[error("Use a distinct label that does not match another cue or raw key.")]
    Alias,
    /// A new slot lacks a name or any nonblank mesh.
    #[error("Enter an outfit name and at least one mesh.")]
    IncompleteOutfit,
    /// The model already has eight or more slots.
    #[error("Maximum 8 outfit slots reached.")]
    OutfitLimit,
    /// A keyword is blank or already bound to this effect.
    #[error("Enter a new keyword for this effect.")]
    Keyword,
    /// The local profile could not read or commit the section.
    #[error("The local model catalog could not be accessed. Please retry.")]
    Storage,
}

impl From<RuntimeError> for ModelEditError {
    fn from(_: RuntimeError) -> Self {
        Self::Storage
    }
}

// serde_json falls back to f64 outside its integer range. Two distinct
// oversized vendor IDs can then have the same serialized representation.
pub(crate) fn ambiguous_number(value: &Value) -> bool {
    match value {
        Value::Number(n) if n.is_f64() => n
            .as_f64()
            .is_some_and(|v| v <= i64::MIN as f64 || v >= u64::MAX as f64),
        Value::Object(map) => map.values().any(ambiguous_number),
        Value::Array(values) => values.iter().any(ambiguous_number),
        _ => false,
    }
}

fn revision(row: &Value) -> Result<sha2::digest::Output<Sha256>, ModelEditError> {
    if ambiguous_number(row) {
        return Err(ModelEditError::Catalog);
    }
    let data = serde_json::to_vec(row).map_err(|_| ModelEditError::Mappings)?;
    Ok(Sha256::digest(data))
}

fn revision_hex(digest: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut value = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut value, "{byte:02x}").expect("formatting a digest into a string");
    }
    value
}

fn capabilities(rows: Option<Vec<Value>>) -> Result<Vec<ModelCapability>, ModelEditError> {
    let mut aliases = HashSet::new();
    rows.unwrap_or_default()
        .into_iter()
        .map(|row| {
            if !row.is_object() {
                return Err(ModelEditError::Mappings);
            }
            let mut capability: ModelCapability =
                serde_json::from_value(row).map_err(|_| ModelEditError::Mappings)?;
            let key = &capability.raw_key;
            let label = capability.label.trim();
            // Stage::playable_tag matches either name case-insensitively. Reserve
            // disabled names too, so re-enabling a row cannot hijack another cue.
            if key.trim().is_empty()
                || key.trim() != key
                || !aliases.insert(key.to_ascii_lowercase())
                || (!label.is_empty()
                    && !key.eq_ignore_ascii_case(label)
                    && !aliases.insert(label.to_ascii_lowercase()))
            {
                return Err(ModelEditError::Mappings);
            }
            if label.is_empty() {
                capability.label.clone_from(key);
            } else if label != capability.label {
                capability.label = label.to_owned();
            }
            Ok(capability)
        })
        .collect()
}

fn outfits(rows: Option<Vec<Value>>) -> Result<Vec<AiriOutfit>, ModelEditError> {
    let mut ids = HashSet::new();
    rows.unwrap_or_default()
        .into_iter()
        .map(|row| {
            if !row.is_object()
                || ["tag", "icon", "defaultEnabled"]
                    .iter()
                    .any(|field| row.get(field).is_some_and(Value::is_null))
            {
                return Err(ModelEditError::Mappings);
            }
            // Legacy slots may have meshes without a name or ID. Index edits are
            // allowed only against the unchanged revision of the entire model.
            if let Some(id) = row.get("id") {
                let id = id
                    .as_str()
                    .filter(|id| !id.trim().is_empty())
                    .ok_or(ModelEditError::Mappings)?;
                if !ids.insert(id.to_owned()) {
                    return Err(ModelEditError::Mappings);
                }
            }
            let mut outfit: AiriOutfit =
                serde_json::from_value(row).map_err(|_| ModelEditError::Mappings)?;
            outfit.extra.clear();
            Ok(outfit)
        })
        .collect()
}

fn choice_format(row: &Value) -> Result<CatalogFormat, ModelEditError> {
    let format = &row["format"];
    if !format.is_string() {
        return Err(ModelEditError::Catalog);
    }
    CatalogFormat::deserialize(format).map_err(|_| ModelEditError::Unsupported)
}

fn mappings(row: &Value, observed_default: &str) -> Result<ModelMappings, ModelEditError> {
    let model = CatalogDescriptor::deserialize(row).map_err(|_| ModelEditError::Mappings)?;
    let target = ModelTarget {
        id: model.id,
        format: model.format,
        revision: revision(row)?,
        observed_default: Arc::from(observed_default),
    };
    let keywords = if let Some(value) = model.vfx_mappings {
        let mut bindings: BTreeMap<String, Vec<String>> =
            serde_json::from_value(value).map_err(|_| ModelEditError::Mappings)?;
        for words in bindings.values() {
            let mut seen = HashSet::new();
            if words
                .iter()
                .any(|word| word.trim().is_empty() || !seen.insert(word.trim().to_lowercase()))
            {
                return Err(ModelEditError::Mappings);
            }
        }
        Aura::ALL.map(|aura| bindings.remove(aura.key()).unwrap_or_default())
    } else {
        Aura::ALL.map(|aura| {
            aura.defaults()
                .iter()
                .map(|word| (*word).to_owned())
                .collect()
        })
    };
    Ok(ModelMappings {
        name: display_name(row, &target.id).to_owned(),
        target,
        expressions: capabilities(model.expression_capabilities)?,
        motions: capabilities(model.motion_capabilities)?,
        outfits: outfits(model.outfits)?,
        keywords,
    })
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && id.trim() == id
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | ' '))
}

pub(crate) fn saved_id(section: &Value) -> Option<&str> {
    section
        .get("modelId")
        .map_or(Some(""), Value::as_str)
        .filter(|id| id.is_empty() || safe_id(id))
}

fn display_name<'a>(row: &'a Value, id: &'a str) -> &'a str {
    let name = row["name"].as_str().unwrap_or_default().trim();
    if name.is_empty()
        || name.contains(['/', '\\', ':', '?', '@', '='])
        || name.chars().any(char::is_control)
        || row["file"].as_str().map(str::trim) == Some(name)
        || row["url"].as_str().map(str::trim) == Some(name)
    {
        id
    } else {
        name
    }
}

// Check identities before filtering. Even an unavailable or malformed second
// copy of an ID would make a later stage lookup ambiguous.
fn catalog_rows(section: &Value) -> Result<&[Value], ModelEditError> {
    let section = section.as_object().ok_or(ModelEditError::Catalog)?;
    let rows = match section.get("catalog") {
        None | Some(Value::Null) => &[][..],
        Some(value) => value.as_array().ok_or(ModelEditError::Catalog)?.as_slice(),
    };
    let mut ids = HashSet::with_capacity(rows.len());
    for row in rows {
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .ok_or(ModelEditError::Catalog)?;
        if !safe_id(id)
            || !ids.insert(id)
            || !row["name"].is_string()
            || row["file"].as_str().map(str::trim) == Some(id)
            || row["url"].as_str().map(str::trim) == Some(id)
        {
            return Err(ModelEditError::Catalog);
        }
    }
    Ok(rows)
}

// An offline reference stays selectable. A reviewed choice pins its descriptor,
// not the transient availability of a removable file or cache entry.
fn has_reference(row: &Value) -> bool {
    let file = row["file"].as_str().unwrap_or_default().trim();
    if !file.is_empty() {
        return !file.contains('\0')
            && (!file.contains("://")
                || file.starts_with("file:///")
                || file.starts_with("file://localhost/"));
    }
    valid_remote(row["url"].as_str().unwrap_or_default().trim())
}

fn availability(paths: &crate::ProfilePaths, model: &CatalogDescriptor) -> ModelAvailability {
    let file = model.file.trim();
    if file.is_empty() {
        if resolve_asset(model.url.trim(), "url", &paths.cache).is_ok() {
            return ModelAvailability::Cached;
        }
    } else if file.starts_with(MODEL_ASSET_PREFIX) {
        let kind = match model.format {
            CatalogFormat::Vrm => "vrm",
            CatalogFormat::Live2dZip | CatalogFormat::Live2dDirectory => "live2d",
            CatalogFormat::SpineZip => "spine",
            CatalogFormat::PmxZip | CatalogFormat::PmxDirectory | CatalogFormat::Pmd => "mmd",
        };
        if imported_reference(kind, file)
            .and_then(|(name, max)| imported_path(&paths.support, name, max))
            .is_ok()
        {
            return ModelAvailability::Imported;
        }
    } else if resolve_asset(file, "file", &paths.cache).is_ok() {
        return ModelAvailability::Local;
    }
    ModelAvailability::Missing
}

fn model_snapshot(services: &crate::Services) -> Result<Option<(String, i64)>, ModelEditError> {
    services
        .core
        .db
        .with_connection(|conn| {
            Ok(conn
                .query_row(
                    "SELECT value, updated_at FROM settings WHERE key = ?1",
                    [StageModelSettings::KEY],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?)
        })
        .map_err(|_| ModelEditError::Storage)
}

// Decode the original text, not a Value projection. Duplicate descriptor
// fields must be rejected before serde_json and SQLite can disagree on which
// copy owns the ID, file or selection. Value separately retains extensions.
fn stage_settings(raw: &str) -> Result<StageModelSettings, ModelEditError> {
    serde_json::from_str(raw).map_err(|_| ModelEditError::Catalog)
}

fn inventory_snapshot(
    services: &crate::Services,
) -> Result<(Value, StageModelSettings), ModelEditError> {
    let Some((raw, _)) = model_snapshot(services)? else {
        return Ok((json!({}), StageModelSettings::default()));
    };
    let section = serde_json::from_str(&raw).map_err(|_| ModelEditError::Storage)?;
    match stage_settings(&raw) {
        Ok(settings) => Ok((section, settings)),
        Err(error) => {
            // Report an unsupported format without exposing the row or relaxing typed parsing.
            for row in catalog_rows(&section)? {
                choice_format(row)?;
            }
            Err(error)
        }
    }
}

fn visit_inventory(
    section: &Value,
    settings: &StageModelSettings,
    mut visit: impl FnMut(&Value, &CatalogDescriptor) -> Result<(), ModelEditError>,
) -> Result<(), ModelEditError> {
    for (row, model) in catalog_rows(section)?.iter().zip(&settings.catalog) {
        if !row["format"].is_string() {
            return Err(ModelEditError::Catalog);
        }
        if has_reference(row) {
            visit(row, model)?;
        }
    }
    Ok(())
}

fn model_entry(
    paths: &crate::ProfilePaths,
    row: &Value,
    model: &CatalogDescriptor,
    observed_default: Arc<str>,
) -> Result<ModelEntry, ModelEditError> {
    Ok(ModelEntry {
        name: display_name(row, &model.id).to_owned(),
        id: model.id.clone(),
        format: model.format.clone(),
        availability: availability(paths, model),
        target: ModelTarget {
            id: model.id.clone(),
            format: model.format.clone(),
            revision: revision(row)?,
            observed_default,
        },
    })
}

fn inventory(
    paths: &crate::ProfilePaths,
    section: &Value,
    settings: &StageModelSettings,
) -> Result<ModelInventory, ModelEditError> {
    let saved = saved_id(section).ok_or(ModelEditError::Catalog)?;
    let observed_default: Arc<str> = Arc::from(saved);
    let mut entries = Vec::with_capacity(settings.catalog.len());
    visit_inventory(section, settings, |row, model| {
        entries.push(model_entry(
            paths,
            row,
            model,
            Arc::clone(&observed_default),
        )?);
        Ok(())
    })?;
    Ok(ModelInventory {
        entries,
        default_id: (!saved.is_empty()).then(|| saved.to_owned()),
    })
}

/// Match a saved setup choice against the same selectable rows as the picker.
/// A manual ID has no reviewed revision; a catalog pick must match it exactly.
pub(crate) fn validate_model_selection(
    services: &crate::Services,
    id: &str,
    expected: Option<&str>,
) -> Result<bool, ModelEditError> {
    let (section, settings) = inventory_snapshot(services)?;
    saved_id(&section).ok_or(ModelEditError::Catalog)?;
    let mut found = false;
    visit_inventory(&section, &settings, |row, model| {
        if model.id == id {
            found = match expected {
                Some(hash) => revision_hex(&revision(row)?) == hash,
                None => !ambiguous_number(row),
            };
        }
        Ok(())
    })?;
    Ok(found)
}

fn catalog(section: &Value, requested: Option<String>) -> Result<ModelCatalog, ModelEditError> {
    let rows = catalog_rows(section)?;
    // A malformed default permits read-only browsing, never an edit target.
    let saved = saved_id(section);
    let selected_id = match saved {
        Some(id) => requested.unwrap_or_else(|| id.to_owned()),
        None => String::new(),
    };
    if !selected_id.is_empty() && !safe_id(&selected_id) {
        return Err(ModelEditError::Catalog);
    }
    let mut choices = Vec::with_capacity(rows.len());
    let mut selected = None;
    for row in rows {
        let id = row["id"].as_str().ok_or(ModelEditError::Catalog)?;
        let format = choice_format(row)?;
        choices.push((id.to_owned(), display_name(row, id).to_owned(), format));
        if id == selected_id {
            selected = Some(mappings(row, saved.ok_or(ModelEditError::Catalog)?)?);
        }
    }
    Ok(ModelCatalog {
        choices,
        default_id: saved.map(str::to_owned),
        selected_id,
        selected,
    })
}

fn capability<'a>(
    row: &'a mut Value,
    kind: CapabilityKind,
    key: &str,
) -> Result<&'a mut Value, ModelEditError> {
    row.get_mut(kind.field())
        .and_then(Value::as_array_mut)
        .and_then(|items| {
            items
                .iter_mut()
                .find(|item| item["rawKey"].as_str() == Some(key))
        })
        .ok_or(ModelEditError::Conflict)
}

fn apply_change(
    row: &mut Value,
    target: &ModelTarget,
    change: ModelChange,
) -> Result<(), ModelEditError> {
    use ModelChange::*;
    if matches!(change, Bind(..) | Unbind(..) | Reset(_))
        && target.supports_vfx()
        && row["vfxMappings"].is_null()
    {
        // Keep defaults implicit until an effect is edited. A sparse map
        // replaces all defaults, so preserve the other effective groups here.
        row["vfxMappings"] = Value::Object(
            Aura::ALL
                .into_iter()
                .map(|aura| (aura.key().to_owned(), json!(aura.defaults())))
                .collect(),
        );
    }
    match change {
        Rename(kind, key, label) => {
            let label = label.trim();
            capability(row, kind, &key)?["label"] = json!(if label.is_empty() {
                key.as_str()
            } else {
                label
            });
        }
        SetUsable(kind, key, usable) => capability(row, kind, &key)?["usable"] = json!(usable),
        AddOutfit { name, tag, meshes } if target.supports_outfits() => {
            let name = name.trim();
            let meshes: Vec<_> = meshes
                .iter()
                .map(|mesh| mesh.trim())
                .filter(|mesh| !mesh.is_empty())
                .collect();
            if name.is_empty() || meshes.is_empty() {
                return Err(ModelEditError::IncompleteOutfit);
            }
            if row["outfits"].is_null() {
                row["outfits"] = json!([]);
            }
            let slots = row["outfits"]
                .as_array_mut()
                .ok_or(ModelEditError::Mappings)?;
            if slots.len() >= 8 {
                return Err(ModelEditError::OutfitLimit);
            }
            slots.push(json!({"id":format!("outfit-{}",Uuid::new_v4()), "name":name, "tag":tag.trim(), "meshes":meshes, "icon":"i-solar:t-shirt-bold-duotone", "defaultEnabled":true}));
        }
        SetOutfitDefault(index, enabled) if target.supports_outfits() => {
            let slot = row["outfits"]
                .get_mut(index)
                .ok_or(ModelEditError::Conflict)?;
            slot["defaultEnabled"] = json!(enabled);
        }
        RemoveOutfit(index) if target.supports_outfits() => {
            let slots = row["outfits"]
                .as_array_mut()
                .filter(|slots| index < slots.len())
                .ok_or(ModelEditError::Conflict)?;
            slots.remove(index);
        }
        Bind(aura, word) if target.supports_vfx() => {
            let word = word.trim().to_lowercase();
            let words = row["vfxMappings"]
                .as_object_mut()
                .ok_or(ModelEditError::Mappings)?
                .entry(aura.key())
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .ok_or(ModelEditError::Mappings)?;
            if word.is_empty()
                || words
                    .iter()
                    .any(|w| w.as_str().is_some_and(|s| s.trim().to_lowercase() == word))
            {
                return Err(ModelEditError::Keyword);
            }
            words.push(Value::String(word));
        }
        Unbind(aura, word) if target.supports_vfx() => {
            let words = row["vfxMappings"][aura.key()]
                .as_array_mut()
                .ok_or(ModelEditError::Conflict)?;
            let index = words
                .iter()
                .position(|w| w.as_str() == Some(word.as_str()))
                .ok_or(ModelEditError::Conflict)?;
            words.remove(index);
        }
        Reset(aura) if target.supports_vfx() => {
            row["vfxMappings"][aura.key()] = json!(aura.defaults())
        }
        _ => return Err(ModelEditError::Unsupported),
    }
    Ok(())
}

// The caller holds the profile writer. Never promote an import to the default,
// even on a brand-new profile or when the saved ID currently has no descriptor.
fn append_model(
    services: &crate::Services,
    format: CatalogFormat,
    name: &str,
    file: &str,
    operation: &ModelImport,
) -> Result<ModelEntry, ModelImportError> {
    let before = model_snapshot(services).map_err(|_| ModelImportError::Save)?;
    let raw = before.as_ref().map_or("{}", |(text, _)| text.as_str());
    let section: Value = serde_json::from_str(raw).map_err(|_| ModelImportError::Save)?;
    let mut expected = stage_settings(raw).map_err(|_| ModelImportError::Save)?;
    let saved = saved_id(&section).ok_or(ModelImportError::Save)?;
    visit_inventory(&section, &expected, |row, _| {
        if ambiguous_number(row) {
            return Err(ModelEditError::Catalog);
        }
        Ok(())
    })
    .map_err(|_| ModelImportError::Save)?;
    let id = format!("model-{}", Uuid::new_v4());
    if saved == id || expected.catalog.iter().any(|model| model.id == id) {
        return Err(ModelImportError::Save);
    }
    let row =
        json!({"id":id, "name":name, "format":format, "source":"file", "file":file, "url":""});
    let model = CatalogDescriptor::deserialize(&row).map_err(|_| ModelImportError::Save)?;
    let entry = model_entry(&services.paths, &row, &model, Arc::from(saved))
        .map_err(|_| ModelImportError::Save)?;
    if entry.availability == ModelAvailability::Missing {
        return Err(ModelImportError::Incomplete);
    }
    expected.catalog.push(model);
    let (path, patch) = if section.get("catalog").is_some() {
        ("$.catalog[#]", row)
    } else {
        ("$.catalog", Value::Array(vec![row]))
    };
    operation.check()?;
    if save_model_patch(services, before, path, &patch, &expected, Some(operation)).is_err() {
        operation.check()?;
        return Err(ModelImportError::Save);
    }
    Ok(entry)
}

fn save_model_patch(
    services: &crate::Services,
    before: Option<(String, i64)>,
    path: &str,
    patch: &Value,
    expected: &StageModelSettings,
    operation: Option<&ModelImport>,
) -> Result<(), ModelEditError> {
    let encoded = serde_json::to_string(patch).map_err(|_| ModelEditError::Storage)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let committed = services
        .core
        .db
        .with_connection(|conn| {
            let tx = conn.unchecked_transaction()?;
            let written = if let Some((original, stamp)) = before {
                tx.execute(
                    "UPDATE settings SET value = json_set(value, ?1, json(?2)), updated_at = ?3
                     WHERE key = ?4 AND value = ?5 AND updated_at = ?6 AND updated_at <= ?3",
                    params![path, encoded, now, StageModelSettings::KEY, original, stamp],
                )?
            } else {
                tx.execute(
                    "INSERT INTO settings(key, value, updated_at)
                     VALUES (?1, json_set('{}', ?2, json(?3)), ?4) ON CONFLICT(key) DO NOTHING",
                    params![StageModelSettings::KEY, path, encoded, now],
                )?
            };
            if written != 1 {
                return Ok(false);
            }
            // SQLite path lookup may not match an escaped JSON member name.
            // Require the stage's actual typed read before publishing success.
            let stored: String = tx.query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [StageModelSettings::KEY],
                |row| row.get(0),
            )?;
            let Ok(saved) = stage_settings(&stored) else {
                return Ok(false);
            };
            if &saved != expected || operation.is_some_and(|op| op.check().is_err()) {
                return Ok(false);
            }
            tx.commit()?;
            Ok(true)
        })
        .map_err(|_| ModelEditError::Storage)?;
    if !committed {
        return Err(ModelEditError::Conflict);
    }
    services
        .core
        .settings()
        .notify_changed(StageModelSettings::KEY);
    Ok(())
}

impl RuntimeHandle {
    /// Browse the saved catalog without opening, downloading or selecting an asset.
    pub async fn model_inventory(&self) -> Result<ModelInventory, ModelEditError> {
        self.read(|services| {
            let (section, settings) = inventory_snapshot(services)?;
            inventory(&services.paths, &section, &settings)
        })
        .await
    }

    /// Set the reviewed profile default without modifying any character override.
    /// The returned inventory reflects the committed selection, not playback.
    pub async fn select_stage_model(
        &self,
        target: ModelTarget,
    ) -> Result<ModelInventory, ModelEditError> {
        self.change_model(
            target,
            ModelChange::SetStageDefault,
            |paths, section, settings, _| inventory(paths, section, settings),
        )
        .await
    }

    /// None opens the saved model ID. An explicit ID never falls back to a sibling.
    pub async fn model_catalog(
        &self,
        requested: Option<String>,
    ) -> Result<ModelCatalog, ModelEditError> {
        self.read(move |services| {
            let Some((raw, _)) = model_snapshot(services)? else {
                return catalog(&json!({}), requested);
            };
            let section = serde_json::from_str(&raw).map_err(|_| ModelEditError::Storage)?;
            let catalog = catalog(&section, requested)?;
            // Preserve read-only browsing when the default is unreadable, but
            // never issue an edit target from ambiguous raw fields.
            if catalog.selected.is_some() {
                stage_settings(&raw)?;
            }
            Ok(catalog)
        })
        .await
    }

    /// Check the reviewed row under the profile write gate. Patch only that row
    /// or the stage default, preserving the latest sibling and extension values.
    pub async fn edit_model(
        &self,
        target: ModelTarget,
        change: ModelChange,
    ) -> Result<ModelCatalog, ModelEditError> {
        self.change_model(target, change, |_, section, _, id| {
            catalog(section, Some(id))
        })
        .await
    }

    async fn change_model<T: Send + 'static>(
        &self,
        target: ModelTarget,
        change: ModelChange,
        project: fn(
            &crate::ProfilePaths,
            &Value,
            &StageModelSettings,
            String,
        ) -> Result<T, ModelEditError>,
    ) -> Result<T, ModelEditError> {
        self.write(move |services| {
            // Retain the original bytes as well as the stamp. The profile gate
            // serializes runtime writes, but a separate SQLite writer can still
            // delete the row or replace it within the same millisecond.
            let (original, stamp) = model_snapshot(services)?.ok_or(ModelEditError::Conflict)?;
            let mut section: Value =
                serde_json::from_str(&original).map_err(|_| ModelEditError::Storage)?;
            let set_default = matches!(change, ModelChange::SetStageDefault);
            if set_default
                && saved_id(&section).ok_or(ModelEditError::Catalog)? != &*target.observed_default
            {
                return Err(ModelEditError::Conflict);
            }
            let mut matches = section
                .get_mut("catalog")
                .and_then(Value::as_array_mut)
                .ok_or(ModelEditError::Conflict)?
                .iter_mut()
                .enumerate()
                .filter(|(_, row)| row["id"].as_str() == Some(target.id.as_str()));
            let (index, row) = matches.next().ok_or(ModelEditError::Conflict)?;
            if matches.next().is_some() || revision(row)? != target.revision {
                return Err(ModelEditError::Conflict);
            }
            let mut expected = stage_settings(&original)?;
            let rename = matches!(change, ModelChange::Rename(..));
            if set_default {
                if !has_reference(row) || !row["format"].is_string() {
                    return Err(ModelEditError::Conflict);
                }
                expected.model_id.clone_from(&target.id);
                section["modelId"] = Value::String(target.id.clone());
            } else {
                apply_change(row, &target, change)?;
                expected.catalog[index] =
                    CatalogDescriptor::deserialize(&*row).map_err(|_| ModelEditError::Catalog)?;
            }
            let updated =
                project(&services.paths, &section, &expected, target.id).map_err(|error| {
                    if rename && error == ModelEditError::Mappings {
                        ModelEditError::Alias
                    } else {
                        error
                    }
                })?;
            // Patch only the intended JSON location. In particular a selection
            // must never rewrite unrelated vendor numbers through f64.
            let row_path;
            let (path, patch) = if set_default {
                ("$.modelId", &section["modelId"])
            } else {
                row_path = format!("$.catalog[{index}]");
                (row_path.as_str(), &section["catalog"][index])
            };
            save_model_patch(
                services,
                Some((original, stamp)),
                path,
                patch,
                &expected,
                None,
            )?;
            Ok(updated)
        })
        .await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ProfilePaths, Runtime};

    #[test]
    fn size_mismatch_or_unadvertised_overflow_leaves_no_partial_asset() {
        let root = tempfile::tempdir().unwrap();
        let op = ModelImport::default();
        assert!(matches!(
            stage_document(root.path(), Some(4), &b"abc"[..], 4, &op),
            Err(ModelImportError::Incomplete)
        ));
        assert!(matches!(
            stage_document(root.path(), None, &b"abcde"[..], 4, &op),
            Err(ModelImportError::TooLarge)
        ));
        assert!(root.path().read_dir().unwrap().next().is_none());
    }

    #[tokio::test]
    async fn cancelled_import_waiting_for_the_writer_keeps_the_previous_card_and_no_asset() {
        let temp = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(temp.path()).unwrap();
        let root = paths.support.join("models");
        let runtime = Runtime::open(paths).unwrap();
        let h = runtime.handle();
        let card = h
            .create_card("One", r#"{"name":"One"}"#.into())
            .await
            .unwrap();
        let permit = h.acquire().unwrap();
        let (locked, waiting) = tokio::sync::oneshot::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let writer = tokio::task::spawn_blocking(move || {
            let _gate = permit.write_gate.lock().unwrap();
            locked.send(()).unwrap();
            resume
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
        });
        waiting.await.unwrap();
        let op = ModelImport::default();
        let cancel = op.clone();
        let (staged, ready) = tokio::sync::oneshot::channel();
        // EOF becomes observable only once the real stream has been consumed.
        struct Document(
            std::io::Cursor<&'static [u8]>,
            Option<tokio::sync::oneshot::Sender<()>>,
        );
        impl Read for Document {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let count = self.0.read(buffer)?;
                if count == 0 {
                    self.1.take().unwrap().send(()).unwrap();
                }
                Ok(count)
            }
        }
        let target = card.id.clone();
        let handle = h.clone();
        let import = tokio::spawn(async move {
            handle
                .import_card_model(target, "spine", "zip", op, move || {
                    let zip = include_bytes!("../../../assets/test-models/synthetic/synthetic.zip");
                    Ok((None, Document(std::io::Cursor::new(&zip[..]), Some(staged))))
                })
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(3), ready)
            .await
            .unwrap()
            .unwrap();
        cancel.cancel();
        release.send(()).unwrap();
        writer.await.unwrap();
        assert!(matches!(
            import.await.unwrap(),
            Err(ModelImportError::Cancelled)
        ));
        assert_eq!(h.export_card(&card.id).await.unwrap(), card.document);
        assert!(root.read_dir().unwrap().next().is_none());
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn imported_bundle_resolves_only_its_generated_profile_file_after_reopen() {
        let temp = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(temp.path()).unwrap();
        let root = paths.support.join("models");
        let runtime = Runtime::open(paths.clone()).unwrap();
        let h = runtime.handle();
        let card = h
            .create_card("One", r#"{"name":"One"}"#.into())
            .await
            .unwrap();
        let zip = include_bytes!("../../../assets/test-models/synthetic/synthetic.zip");
        h.import_card_model(
            card.id.clone(),
            "spine",
            "ZIP",
            ModelImport::default(),
            move || Ok((None, &zip[..])),
        )
        .await
        .unwrap();
        runtime.shutdown().await.unwrap();
        let reopened = Runtime::open(paths).unwrap();
        let h = reopened.handle();
        let saved: serde_json::Value =
            serde_json::from_str(&h.export_card(&card.id).await.unwrap()).unwrap();
        let reference = saved["extensions"]["airi"]["spine"]["file"]
            .as_str()
            .unwrap();
        let path = h.model_asset_path("spine", reference).await.unwrap();
        assert_eq!(path.parent(), Some(root.as_path()));
        assert_eq!(fs::read(&path).unwrap(), zip.as_slice());
        assert!(h.model_asset_path("tachie", reference).await.is_err());
        let redirected = reference.replace(MODEL_ASSET_PREFIX, "model-asset:../models/");
        assert!(h.model_asset_path("spine", &redirected).await.is_err());
        #[cfg(unix)]
        {
            let outside = temp.path().join("redirect.zip");
            fs::rename(&path, &outside).unwrap();
            std::os::unix::fs::symlink(&outside, &path).unwrap();
            assert!(h.model_asset_path("spine", reference).await.is_err());
        }
        reopened.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn rejected_card_write_removes_the_published_model_file() {
        let temp = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(temp.path()).unwrap();
        let root = paths.support.join("models");
        let runtime = Runtime::open(paths).unwrap();
        let h = runtime.handle();
        let result = h
            .import_card_model(
                "deleted".into(),
                "tachie",
                "jpg",
                ModelImport::default(),
                || {
                    let image = include_bytes!(
                        "../assets/backgrounds/cute-streaming-room-with-pastel-decor.jpg"
                    );
                    Ok((Some(image.len() as u64), &image[..]))
                },
            )
            .await;
        assert!(matches!(result, Err(ModelImportError::Save)));
        assert!(root.read_dir().unwrap().next().is_none());
        runtime.shutdown().await.unwrap();
    }
}
