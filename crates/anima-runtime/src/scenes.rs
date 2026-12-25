// SPDX-License-Identifier: MIT

//! Local stage scene library and per-card selection persistence.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const COZY_ID: &str = "builtin:cozy-tea-corner";
const STREAMING_ID: &str = "builtin:cute-streaming-room";

const BUILTINS: [BuiltinScene; 2] = [
    BuiltinScene {
        id: COZY_ID,
        label: "Cozy tea corner in pastel hues",
        file_name: "cozy-tea-corner-in-pastel-hues.jpg",
        bytes: include_bytes!(
            "../../../apps/flutter/assets/backgrounds/cozy-tea-corner-in-pastel-hues.jpg"
        ),
    },
    BuiltinScene {
        id: STREAMING_ID,
        label: "Cute streaming room with pastel decor",
        file_name: "cute-streaming-room-with-pastel-decor.jpg",
        bytes: include_bytes!(
            "../../../apps/flutter/assets/backgrounds/cute-streaming-room-with-pastel-decor.jpg"
        ),
    },
];

#[derive(Clone, Copy)]
struct BuiltinScene {
    id: &'static str,
    label: &'static str,
    file_name: &'static str,
    bytes: &'static [u8],
}

/// A scene descriptor persisted in the local support directory.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneEntry {
    /// Stable builtin or generated local scene identifier.
    pub id: String,
    /// Human-readable scene label.
    pub label: String,
    /// Absolute local image path for image scenes.
    pub image_path: Option<String>,
    /// ARGB tint for tint scenes.
    pub tint: Option<u32>,
    builtin: bool,
}

#[derive(Serialize, Deserialize)]
struct StoredSceneEntry {
    id: String,
    #[serde(default)]
    label: Option<String>,
    kind: String,
    #[serde(default)]
    tint: Option<u32>,
    #[serde(default, rename = "imagePath")]
    image_path: Option<String>,
    #[serde(default)]
    fingerprint: Option<String>,
    #[serde(default)]
    builtin: bool,
}

#[derive(Serialize, Deserialize)]
struct SceneFile {
    entries: Vec<StoredSceneEntry>,
    #[serde(default, rename = "activeId")]
    active_id: Option<String>,
    #[serde(default, rename = "activeByCard")]
    active_by_card: BTreeMap<String, String>,
}

/// The support-directory scene library. Mutations are persisted atomically
/// before replacing in-memory state, so a failed write cannot appear applied.
#[derive(Clone, Debug)]
pub struct SceneLibrary {
    file: PathBuf,
    entries: Vec<SceneEntry>,
    active_id: Option<String>,
    active_by_card: BTreeMap<String, String>,
}

impl SceneLibrary {
    /// Open the support-directory library, seeding approved bundled JPEGs.
    pub fn open(support: &Path) -> Result<Self, crate::RuntimeError> {
        fs::create_dir_all(support).map_err(|_| crate::RuntimeError::Store)?;
        let support = support
            .canonicalize()
            .map_err(|_| crate::RuntimeError::Store)?;
        let file = support.join("scenes.json");
        let existed = regular_file_exists(&file)?;
        let mut library = if existed {
            let bytes = fs::read(&file).map_err(|_| crate::RuntimeError::Store)?;
            let stored: SceneFile =
                serde_json::from_slice(&bytes).map_err(|_| crate::RuntimeError::Store)?;
            Self::from_stored(file.clone(), stored)?
        } else {
            Self {
                file: file.clone(),
                entries: Vec::new(),
                active_id: None,
                active_by_card: BTreeMap::new(),
            }
        };

        let mut seeded = false;
        let mut metadata_changed = false;
        for builtin in BUILTINS {
            let expected = support.join("builtins").join(builtin.file_name);
            if let Some(index) = library
                .entries
                .iter()
                .position(|entry| entry.id == builtin.id)
            {
                // A reused builtin id can hold a user scene. Repair only an
                // entry still pointing at that builtin's own support copy.
                let is_seeded_path = library.entries[index].builtin
                    && library.entries[index]
                        .image_path
                        .as_deref()
                        .is_some_and(|path| Path::new(path) == expected.as_path());
                if is_seeded_path && library.entries[index].tint.is_none() {
                    let (_, repaired) = ensure_builtin_file(&support, builtin)?;
                    if repaired {
                        metadata_changed = true;
                    }
                }
                continue;
            }
            let (path, _) = ensure_builtin_file(&support, builtin)?;
            library.entries.push(SceneEntry {
                id: builtin.id.to_owned(),
                label: builtin.label.to_owned(),
                image_path: Some(path.to_string_lossy().into_owned()),
                tint: None,
                builtin: true,
            });
            seeded = true;
        }

        if seeded || metadata_changed || !existed {
            library.persist(
                &library.entries,
                &library.active_id,
                &library.active_by_card,
            )?;
        }
        Ok(library)
    }

    fn from_stored(file: PathBuf, stored: SceneFile) -> Result<Self, crate::RuntimeError> {
        let mut entries = Vec::with_capacity(stored.entries.len());
        let mut ids = std::collections::HashSet::with_capacity(stored.entries.len());
        for stored_entry in stored.entries {
            if stored_entry.id.is_empty() || !ids.insert(stored_entry.id.clone()) {
                return Err(crate::RuntimeError::Store);
            }
            let label = stored_entry
                .label
                .unwrap_or_else(|| stored_entry.id.clone());
            let seeded_builtin = stored_entry.builtin
                || (stored_entry.fingerprint.is_some() && stored_entry.id.starts_with("builtin:"));
            let entry = match stored_entry.kind.as_str() {
                "image" => {
                    let Some(image_path) = stored_entry.image_path else {
                        return Err(crate::RuntimeError::Store);
                    };
                    if stored_entry.tint.is_some()
                        || image_path.is_empty()
                        || image_path.starts_with("http://")
                        || image_path.starts_with("https://")
                        || !Path::new(&image_path).is_absolute()
                    {
                        return Err(crate::RuntimeError::Store);
                    }
                    SceneEntry {
                        id: stored_entry.id,
                        label,
                        image_path: Some(image_path),
                        tint: None,
                        builtin: seeded_builtin,
                    }
                }
                "tint" => {
                    if stored_entry.image_path.is_some() {
                        return Err(crate::RuntimeError::Store);
                    }
                    SceneEntry {
                        id: stored_entry.id,
                        label,
                        image_path: None,
                        tint: stored_entry.tint,
                        builtin: false,
                    }
                }
                "none" => {
                    if stored_entry.tint.is_some() || stored_entry.image_path.is_some() {
                        return Err(crate::RuntimeError::Store);
                    }
                    SceneEntry {
                        id: stored_entry.id,
                        label,
                        image_path: None,
                        tint: None,
                        builtin: false,
                    }
                }
                _ => return Err(crate::RuntimeError::Store),
            };
            entries.push(entry);
        }

        let valid_ids: std::collections::HashSet<&str> =
            entries.iter().map(|entry| entry.id.as_str()).collect();
        let active_id = stored
            .active_id
            .filter(|id| valid_ids.contains(id.as_str()));
        let active_by_card = stored
            .active_by_card
            .into_iter()
            .filter(|(_, id)| valid_ids.contains(id.as_str()))
            .collect();
        Ok(Self {
            file,
            entries,
            active_id,
            active_by_card,
        })
    }

    /// Return entries in persisted insertion order.
    pub fn entries(&self) -> &[SceneEntry] {
        &self.entries
    }

    /// Return the library-wide active scene identifier, if any.
    pub fn active_id(&self) -> Option<&str> {
        self.active_id.as_deref()
    }

    /// Resolve a card's override, falling back to the library-wide scene.
    pub fn active_for(&self, card: Option<&str>) -> Option<&SceneEntry> {
        let id = card
            .and_then(|card_id| self.active_by_card.get(card_id))
            .or(self.active_id.as_ref())?;
        self.entries
            .iter()
            .find(|entry| entry.id.as_str() == id.as_str())
    }

    /// Return only a card override, without applying the global fallback.
    pub fn active_for_card(&self, card: &str) -> Option<&SceneEntry> {
        let id = self.active_by_card.get(card)?;
        self.entries
            .iter()
            .find(|entry| entry.id.as_str() == id.as_str())
    }

    /// Apply a card-document selection in memory, returning whether the
    /// resolved backdrop changed. Never persist a seed to scenes.json.
    pub fn seed_active_for_card(&mut self, card: &str, scene: Option<&str>) -> bool {
        let Some(scene) = scene else {
            return false;
        };
        if scene == "none" {
            return self
                .active_by_card
                .remove(card)
                .is_some_and(|previous| self.active_id.as_deref() != Some(previous.as_str()));
        }
        let previous = self.active_by_card.get(card);
        if previous.is_some_and(|id| id == scene)
            || !self.entries.iter().any(|entry| entry.id == scene)
        {
            return false;
        }
        let changed = previous
            .or(self.active_id.as_ref())
            .is_none_or(|id| id != scene);
        self.active_by_card
            .insert(card.to_owned(), scene.to_owned());
        changed
    }

    /// Select or clear a global or per-card scene and persist the change.
    pub fn select(
        &mut self,
        card: Option<&str>,
        scene: Option<&str>,
    ) -> Result<bool, crate::RuntimeError> {
        let scene = scene.filter(|scene| *scene != "none");
        if let Some(scene) = scene {
            if !self.entries.iter().any(|entry| entry.id == scene) {
                return Err(crate::RuntimeError::Store);
            }
        }

        let mut active_id = self.active_id.clone();
        let mut active_by_card = self.active_by_card.clone();
        match card {
            Some(card_id) => match scene {
                Some(scene_id) => {
                    active_by_card.insert(card_id.to_owned(), scene_id.to_owned());
                }
                None => {
                    active_by_card.remove(card_id);
                }
            },
            None => active_id = scene.map(str::to_owned),
        }
        if active_id == self.active_id && active_by_card == self.active_by_card {
            return Ok(false);
        }
        self.persist(&self.entries, &active_id, &active_by_card)?;
        self.active_id = active_id;
        self.active_by_card = active_by_card;
        Ok(true)
    }

    /// Add and persist a validated hexadecimal tint scene.
    pub fn add_tint(&mut self, value: &str) -> Result<SceneEntry, crate::RuntimeError> {
        let value = value.trim().strip_prefix('#').unwrap_or(value.trim());
        if value.len() != 6 && value.len() != 8 {
            return Err(crate::RuntimeError::Store);
        }
        let parsed = u32::from_str_radix(value, 16).map_err(|_| crate::RuntimeError::Store)?;
        let tint = if value.len() == 6 {
            0xff00_0000 | parsed
        } else {
            parsed
        };
        let label = format!("Tint #{:06x}", tint & 0x00ff_ffff);
        self.add_entry(SceneEntry {
            id: new_id(),
            label,
            image_path: None,
            tint: Some(tint),
            builtin: false,
        })
    }

    /// Add and persist a reference to an existing local image file.
    pub fn add_image(&mut self, image: &Path) -> Result<SceneEntry, crate::RuntimeError> {
        let path = image
            .canonicalize()
            .map_err(|_| crate::RuntimeError::Store)?;
        let metadata = fs::metadata(&path).map_err(|_| crate::RuntimeError::Store)?;
        if !metadata.is_file() {
            return Err(crate::RuntimeError::Store);
        }
        let image_path = path.to_string_lossy().into_owned();
        let label = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Image")
            .to_owned();
        self.add_entry(SceneEntry {
            id: new_id(),
            label,
            image_path: Some(image_path),
            tint: None,
            builtin: false,
        })
    }

    fn add_entry(&mut self, entry: SceneEntry) -> Result<SceneEntry, crate::RuntimeError> {
        let mut entries = self.entries.clone();
        entries.push(entry.clone());
        self.persist(&entries, &self.active_id, &self.active_by_card)?;
        self.entries = entries;
        Ok(entry)
    }

    /// Remove a scene and clear every global/card selection that used it.
    pub fn remove(&mut self, id: &str) -> Result<bool, crate::RuntimeError> {
        let Some(next) = self.without(id) else {
            return Ok(false);
        };
        next.save()?;
        *self = next;
        Ok(true)
    }

    fn without(&self, id: &str) -> Option<Self> {
        if !self.entries.iter().any(|entry| entry.id == id) {
            return None;
        }
        let entries: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| entry.id != id)
            .cloned()
            .collect();
        let active_id = self
            .active_id
            .as_ref()
            .filter(|active| active.as_str() != id)
            .cloned();
        let active_by_card: BTreeMap<_, _> = self
            .active_by_card
            .iter()
            .filter(|(_, active)| active.as_str() != id)
            .map(|(card, active)| (card.clone(), active.clone()))
            .collect();
        Some(Self {
            file: self.file.clone(),
            entries,
            active_id,
            active_by_card,
        })
    }

    fn save(&self) -> Result<(), crate::RuntimeError> {
        self.persist(&self.entries, &self.active_id, &self.active_by_card)
    }

    fn persist(
        &self,
        entries: &[SceneEntry],
        active_id: &Option<String>,
        active_by_card: &BTreeMap<String, String>,
    ) -> Result<(), crate::RuntimeError> {
        let stored = SceneFile {
            entries: entries.iter().map(StoredSceneEntry::from).collect(),
            active_id: active_id.clone(),
            active_by_card: active_by_card.clone(),
        };
        let bytes = serde_json::to_vec(&stored).map_err(|_| crate::RuntimeError::Store)?;
        regular_file_exists(&self.file)?;
        let parent = self.file.parent().ok_or(crate::RuntimeError::Store)?;
        if parent
            .canonicalize()
            .map_err(|_| crate::RuntimeError::Store)?
            != parent
        {
            return Err(crate::RuntimeError::Store);
        }
        crate::atomic_write(&self.file, &bytes).map_err(|_| crate::RuntimeError::Store)
    }
}

impl From<&SceneEntry> for StoredSceneEntry {
    fn from(entry: &SceneEntry) -> Self {
        Self {
            id: entry.id.clone(),
            label: Some(entry.label.clone()),
            kind: match (entry.image_path.is_some(), entry.tint.is_some()) {
                (true, false) => "image",
                (false, true) => "tint",
                (false, false) => "none",
                (true, true) => unreachable!("scene entry cannot be both image and tint"),
            }
            .to_owned(),
            tint: entry.tint,
            image_path: entry.image_path.clone(),
            fingerprint: entry.image_path.as_deref().and_then(|path| {
                fs::metadata(path)
                    .ok()
                    .map(|metadata| format!("{path}:{}", metadata.len()))
            }),
            builtin: entry.builtin,
        }
    }
}

fn ensure_builtin_file(
    support: &Path,
    builtin: BuiltinScene,
) -> Result<(PathBuf, bool), crate::RuntimeError> {
    let directory = support.join("builtins");
    match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => return Err(crate::RuntimeError::Store),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&directory).map_err(|_| crate::RuntimeError::Store)?;
        }
        Err(_) => return Err(crate::RuntimeError::Store),
    }
    if directory
        .canonicalize()
        .map_err(|_| crate::RuntimeError::Store)?
        != directory
    {
        return Err(crate::RuntimeError::Store);
    }
    let path = directory.join(builtin.file_name);
    let exists = regular_file_exists(&path)?;
    let matches = exists
        && fs::metadata(&path)
            .map_err(|_| crate::RuntimeError::Store)?
            .len()
            == builtin.bytes.len() as u64
        && fs::read(&path)
            .map_err(|_| crate::RuntimeError::Store)?
            .as_slice()
            == builtin.bytes;
    if !matches {
        crate::atomic_write(&path, builtin.bytes).map_err(|_| crate::RuntimeError::Store)?;
    }
    Ok((path, !matches))
}

fn regular_file_exists(path: &Path) -> Result<bool, crate::RuntimeError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(true),
        Ok(_) => Err(crate::RuntimeError::Store),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(crate::RuntimeError::Store),
    }
}

fn new_id() -> String {
    format!("bg-{}", uuid::Uuid::new_v4())
}

// A card may never have been mounted, so active_by_card is not an index of
// these references. Only clear matching leaves; do not create missing mirrors
// or replace a card's independent choice with a stale mirror's value.
fn clear_card_backgrounds(tx: &rusqlite::Transaction<'_>, id: &str) -> anyhow::Result<bool> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as i64;
    let mut cards = tx.prepare("select rowid, document from cards")?;
    let mut rows = cards.query([])?;
    let mut save =
        tx.prepare("update cards set document = ?1, updated_at = ?2 where rowid = ?3")?;
    let mut changed = false;
    while let Some(row) = rows.next()? {
        let mut document: serde_json::Value = serde_json::from_slice(row.get_ref(1)?.as_bytes()?)?;
        let mut cleared = false;
        for pointer in [
            "/extensions/airi/active_state/activeBackgroundId",
            "/extensions/airi/modules/activeBackgroundId",
            "/data/extensions/airi/active_state/activeBackgroundId",
            "/data/extensions/airi/modules/activeBackgroundId",
        ] {
            if let Some(value) = document.pointer_mut(pointer) {
                if value.as_str().is_some_and(|selected| selected.trim() == id) {
                    *value = serde_json::Value::String("none".into());
                    cleared = true;
                }
            }
        }
        if cleared {
            let rowid: i64 = row.get(0)?;
            anyhow::ensure!(
                save.execute(rusqlite::params![
                    serde_json::to_string(&document)?,
                    now,
                    rowid
                ])? == 1
            );
            changed = true;
        }
    }
    Ok(changed)
}

impl crate::RuntimeHandle {
    /// Read a cloned scene library snapshot from the runtime.
    pub async fn scenes(&self) -> Result<SceneLibrary, crate::RuntimeError> {
        self.read(|services| {
            services
                .scenes
                .lock()
                .map(|scenes| scenes.clone())
                .map_err(|_| crate::RuntimeError::Store)
        })
        .await
    }

    /// Select or clear a global or per-card scene through the runtime.
    pub async fn select_scene(
        &self,
        card: Option<String>,
        scene: Option<String>,
    ) -> Result<(), crate::RuntimeError> {
        self.write(move |services| {
            let changed = services
                .scenes
                .lock()
                .map_err(|_| crate::RuntimeError::Store)?
                .select(card.as_deref(), scene.as_deref())?;
            if changed {
                services.publish(crate::AppEvent::ScenesChanged);
            }
            Ok(())
        })
        .await
    }

    /// Add a tint or local image scene through the runtime.
    pub async fn add_scene(
        &self,
        tint: Option<String>,
        image_path: Option<PathBuf>,
    ) -> Result<SceneEntry, crate::RuntimeError> {
        self.write(move |services| {
            let mut scenes = services
                .scenes
                .lock()
                .map_err(|_| crate::RuntimeError::Store)?;
            let entry = match (tint, image_path) {
                (Some(tint), None) => scenes.add_tint(&tint)?,
                (None, Some(path)) => scenes.add_image(&path)?,
                _ => return Err(crate::RuntimeError::Store),
            };
            drop(scenes);
            services.publish(crate::AppEvent::ScenesChanged);
            Ok(entry)
        })
        .await
    }

    /// Remove a scene and clear its dependent selections through the runtime.
    pub async fn remove_scene(&self, id: String) -> Result<bool, crate::RuntimeError> {
        self.write(move |services| {
            let mut scenes = services
                .scenes
                .lock()
                .map_err(|_| crate::RuntimeError::Store)?;
            let Some(next) = scenes.without(&id) else {
                return Ok(false);
            };
            let cards_changed = services.core.db.with_connection(|conn| {
                let tx = conn.unchecked_transaction()?;
                let cleared = clear_card_backgrounds(&tx, &id)?;
                // Keep both snapshots private until persistence succeeds. A file
                // failure rolls back SQLite; a failed commit restores the file.
                next.save()?;
                if let Err(error) = tx.commit() {
                    scenes.save()?;
                    return Err(error.into());
                }
                Ok(cleared)
            })?;
            *scenes = next;
            drop(scenes);
            if cards_changed {
                services.publish(crate::AppEvent::CardsChanged);
            }
            services.publish(crate::AppEvent::ScenesChanged);
            Ok(true)
        })
        .await
    }

    /// Seed a card-document selection without persisting scenes.json.
    pub async fn seed_scene_for_card(
        &self,
        card: String,
        scene: Option<String>,
    ) -> Result<(), crate::RuntimeError> {
        self.write(move |services| {
            let changed = services
                .scenes
                .lock()
                .map_err(|_| crate::RuntimeError::Store)?
                .seed_active_for_card(&card, scene.as_deref());
            if changed {
                services.publish(crate::AppEvent::ScenesChanged);
            }
            Ok(())
        })
        .await
    }
}
