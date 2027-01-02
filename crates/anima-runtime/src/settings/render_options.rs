// SPDX-License-Identifier: MIT

//! Safe renderer preferences shared by the stage and the settings editor.

use super::{changed_fields, deep_merge, display_fields, PublicSection, SettingsError};
use anima_core::settings::{PositioningSettings, StageModelSettings, StageWindowSettings};
use anima_core::SettingsStore;
use serde_json::{Map, Value};

/// Independently validated rows of the renderer editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderSection {
    /// Read-only profile selection and catalog count.
    StageModel,
    /// Read-only per-model placement count.
    Positioning,
    /// Character visibility.
    StageWindow,
}

/// Editor snapshot without file paths, catalog rows, placement keys or extension blobs.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderOptions {
    /// Safe profile default ID, empty for no selection or an invalid row.
    pub model_id: String,
    /// Number of saved catalog entries, not necessarily available on this device.
    pub known_models: usize,
    /// Number of saved per-model placements.
    pub placements: usize,
    /// Whether the character is shown on stage.
    pub visible: bool,
    invalid: Vec<RenderSection>,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            model_id: String::new(),
            known_models: 0,
            placements: 0,
            visible: StageWindowSettings::default().visible,
            invalid: Vec::new(),
        }
    }
}

impl RenderOptions {
    /// A malformed section shows inert defaults and cannot be saved.
    pub fn valid(&self, section: RenderSection) -> bool {
        !self.invalid.contains(&section)
    }
}

fn fields<S: PublicSection>(store: &SettingsStore) -> Result<Value, SettingsError> {
    Ok(Value::Object(
        display_fields::<S>(store)?.unwrap_or_default(),
    ))
}

fn model_summary(store: &SettingsStore) -> Result<(String, usize), SettingsError> {
    let row = fields::<StageModelSettings>(store)?;
    let id = crate::models::saved_id(&row).ok_or(SettingsError::Invalid)?;
    let count = match row.get("catalog") {
        None => 0,
        Some(Value::Array(entries)) => entries.len(),
        _ => return Err(SettingsError::Invalid),
    };
    Ok((id.to_owned(), count))
}

// Keep the raw object for a possible explicit save. Serde validates all
// present fields, but absent fields inherit defaults without being inserted.
fn normalize<S: PublicSection>(row: &mut Value) -> Result<S, SettingsError> {
    S::deserialize(&*row).map_err(|_| SettingsError::Invalid)
}

fn load<S: PublicSection>(store: &SettingsStore) -> Result<S, SettingsError> {
    normalize::<S>(&mut fields::<S>(store)?)
}

fn editable<S: PublicSection>(store: &SettingsStore) -> Result<(Value, S), SettingsError> {
    let mut row = fields::<S>(store)?;
    let current = normalize::<S>(&mut row)?;
    // An oversized opaque ID can round to a different integer on re-encode.
    // Playback may still use the known fields; do not let the editor rewrite it.
    if crate::models::ambiguous_number(&row) {
        return Err(SettingsError::Invalid);
    }
    Ok((row, current))
}

fn isolate<T: Default>(
    invalid: &mut Vec<RenderSection>,
    section: RenderSection,
    value: Result<T, SettingsError>,
) -> Result<T, SettingsError> {
    match value {
        Err(SettingsError::Invalid) => {
            invalid.push(section);
            Ok(T::default())
        }
        other => other,
    }
}

fn conflicts(before: &Value, current: &Value, changes: &Map<String, Value>) -> bool {
    changes.iter().any(|(key, edit)| match edit {
        Value::Object(children) => conflicts(&before[key], &current[key], children),
        _ => before[key] != current[key],
    })
}

fn save<S: PublicSection>(
    store: &SettingsStore,
    before: &S,
    edited: &S,
) -> Result<S, SettingsError> {
    // Revalidate the latest row under the writer gate. Diff only typed fields;
    // raw siblings (including those inside scalePos) never enter the draft.
    let (mut row, current) = editable::<S>(store)?;
    let encode = |value: &S| serde_json::to_value(value).map_err(|_| SettingsError::Invalid);
    let before = encode(before)?;
    let mut edited = encode(edited)?;
    normalize::<S>(&mut edited)?;
    let changes = changed_fields(&before, edited, true)?;
    if !changes.is_empty() && conflicts(&before, &encode(&current)?, &changes) {
        return Err(SettingsError::Invalid);
    }
    deep_merge(row.as_object_mut().ok_or(SettingsError::Invalid)?, &changes);
    let saved = S::deserialize(&row).map_err(|_| SettingsError::Invalid)?;
    store
        .save(S::KEY, &row)
        .map_err(|_| SettingsError::Storage)?;
    Ok(saved)
}

impl crate::RuntimeHandle {
    /// Read editor values without repairing storage or exposing private extensions.
    pub async fn render_options(&self) -> Result<RenderOptions, SettingsError> {
        self.read(|services| {
            let store = services.core.settings();
            let mut invalid = Vec::new();
            let (model_id, known_models) = isolate(
                &mut invalid,
                RenderSection::StageModel,
                model_summary(&store),
            )?;
            let placements = isolate(
                &mut invalid,
                RenderSection::Positioning,
                load::<PositioningSettings>(&store).map(|value| value.models.len()),
            )?;
            let window = isolate(
                &mut invalid,
                RenderSection::StageWindow,
                editable::<StageWindowSettings>(&store).map(|(_, settings)| settings),
            )?;
            Ok(RenderOptions {
                model_id,
                known_models,
                placements,
                visible: window.visible,
                invalid,
            })
        })
        .await
    }

    /// Commit only the requested section and return the draft with its committed
    /// values refreshed. Catalog selection and per-model placement are not edits here.
    pub async fn save_render_options(
        &self,
        section: RenderSection,
        before: RenderOptions,
        mut edited: RenderOptions,
    ) -> Result<RenderOptions, SettingsError> {
        if !before.valid(section) || !edited.valid(section) {
            return Err(SettingsError::Invalid);
        }
        self.write(move |services| {
            let store = services.core.settings();
            match section {
                RenderSection::StageModel | RenderSection::Positioning => {
                    return Err(SettingsError::Invalid);
                }
                RenderSection::StageWindow => {
                    edited.visible = save(
                        &store,
                        &StageWindowSettings {
                            visible: before.visible,
                        },
                        &StageWindowSettings {
                            visible: edited.visible,
                        },
                    )?
                    .visible;
                }
            }
            Ok(edited)
        })
        .await
    }
}
