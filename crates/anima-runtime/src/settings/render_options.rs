// SPDX-License-Identifier: MIT

//! Safe renderer preferences shared by the stage and the settings editor.

use super::{changed_fields, deep_merge, display_fields, PublicSection, SettingsError};
use anima_core::settings::{
    Live2dSettings, MmdSettings, PositionScale, PositioningSettings, SettingsSection,
    SpineSettings, StageModelSettings, StageWindowSettings,
};
use anima_core::SettingsStore;
use serde_json::{Map, Value};

/// Independently validated rows of the renderer editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderSection {
    /// Read-only profile selection and catalog count.
    StageModel,
    /// Live2D tracking, motion, shadow and cadence.
    Live2d,
    /// Spine playback, raster scale, placement and cadence.
    Spine,
    /// MMD idle playback and raster scale.
    Mmd,
    /// Read-only per-model placement count.
    Positioning,
    /// Character visibility.
    StageWindow,
}

/// Only the stage's native renderer sections support a normalized playback read.
pub trait RendererSettings: PublicSection {}
impl RendererSettings for Live2dSettings {}
impl RendererSettings for SpineSettings {}
impl RendererSettings for MmdSettings {}

/// Editor snapshot without file paths, catalog rows, placement keys or extension blobs.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderOptions {
    /// Safe profile default ID, empty for no selection or an invalid row.
    pub model_id: String,
    /// Number of saved catalog entries, not necessarily available on this device.
    pub known_models: usize,
    /// Live2D preferences.
    pub live2d: Live2dSettings,
    /// Spine preferences.
    pub spine: SpineSettings,
    /// MMD preferences.
    pub mmd: MmdSettings,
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
            live2d: Live2dSettings::default(),
            spine: SpineSettings::default(),
            mmd: MmdSettings::default(),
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

// Invalid scalar numbers have a defined recovery. Never flatten a container
// into a number: it may be carrying settings this version cannot interpret.
fn number(
    row: &mut Value,
    key: &str,
    default: f64,
    min: f64,
    max: f64,
) -> Result<(), SettingsError> {
    if let Some(value) = row.get_mut(key) {
        if value.is_object() || value.is_array() {
            return Err(SettingsError::Invalid);
        }
        let n = value.as_f64().filter(|n| n.is_finite()).unwrap_or(default);
        *value = n.clamp(min, max).into();
    }
    Ok(())
}

fn fps(row: &mut Value, key: &str) -> Result<(), SettingsError> {
    number(row, key, 0.0, 0.0, 100_000.0)?;
    if let Some(value) = row.get_mut(key) {
        *value = (value.as_f64().ok_or(SettingsError::Invalid)? as u32).into();
    }
    Ok(())
}

// Keep the raw object for a possible explicit save. Serde validates all
// present booleans, but absent fields inherit defaults without being inserted.
fn normalize<S: PublicSection>(row: &mut Value) -> Result<S, SettingsError> {
    match S::KEY {
        Live2dSettings::KEY => {
            number(row, "live2dFollowSpeed", 0.5, 0.0, 1.0)?;
            fps(row, "live2dMaxFps")?;
        }
        SpineSettings::KEY => {
            fps(row, "maxFps")?;
            number(row, "renderScale", 1.0, 0.1, 8.0)?;
            number(row, "mixDuration", 0.2, 0.0, 60.0)?;
            number(row, "animationSpeed", 1.0, 0.0, 16.0)?;
            let placement = &mut row["scalePos"];
            if placement.is_null() {
                *placement = serde_json::to_value(PositionScale::default())
                    .map_err(|_| SettingsError::Invalid)?;
            } else if !placement.is_object() {
                return Err(SettingsError::Invalid);
            } else {
                number(placement, "x", 0.0, -100_000.0, 100_000.0)?;
                number(placement, "y", 0.0, -100_000.0, 100_000.0)?;
                number(placement, "scale", 1.0, 0.1, 8.0)?;
            }
        }
        MmdSettings::KEY => number(row, "mmdRenderScale", 1.0, 0.1, 4.0)?,
        _ => {}
    }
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
    /// Load only the active renderer, with the same numeric recovery as the editor.
    pub async fn renderer_for_stage<S: RendererSettings>(&self) -> Result<S, SettingsError> {
        self.read(|services| load::<S>(&services.core.settings()))
            .await
    }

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
                live2d: isolate(
                    &mut invalid,
                    RenderSection::Live2d,
                    editable(&store).map(|(_, s)| s),
                )?,
                spine: isolate(
                    &mut invalid,
                    RenderSection::Spine,
                    editable(&store).map(|(_, s)| s),
                )?,
                mmd: isolate(
                    &mut invalid,
                    RenderSection::Mmd,
                    editable(&store).map(|(_, s)| s),
                )?,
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
                RenderSection::Live2d => {
                    edited.live2d = save(&store, &before.live2d, &edited.live2d)?
                }
                RenderSection::Spine => edited.spine = save(&store, &before.spine, &edited.spine)?,
                RenderSection::Mmd => edited.mmd = save(&store, &before.mmd, &edited.mmd)?,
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
