// SPDX-License-Identifier: MIT
//! Narrow, optimistic edits to the active character's saved AIRI preferences.

use std::sync::Weak;

use anima_core::{cards::AiriJournalingThreshold, settings::CardsSettings};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use super::{
    commit_card, parse_document, visit_members, CardError, CardRepo, RuntimeError, RuntimeHandle,
    StoredCard, WrappedCard, CARD_IMPORT_MAX_BYTES,
};
use crate::{settings::saved_section, RuntimeOwner, Services};

/// The six semantic slots, in the order used by [`EmotionSettings::mappings`].
pub const EMOTION_SLOTS: [&str; 6] = ["smile", "blush", "pout", "surprise", "wink", "shy"];
/// Maximum UTF-8 bytes in a trimmed model ID or expression name.
pub const EMOTION_NAME_MAX_BYTES: usize = 512;
/// Maximum UTF-8 bytes in the untrimmed acting notes.
pub const EMOTION_PROMPT_MAX_BYTES: usize = 16 * 1024;

/// Editable calibration only. A preset is a view suggestion, not a stored mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmotionSettings {
    /// Model this calibration describes. Saving does not switch the stage model.
    pub model_id: String,
    /// Model expressions by [`EMOTION_SLOTS`]; a blank edit clears that slot.
    pub mappings: [String; 6],
    /// Acting notes, including intentional whitespace.
    pub model_expression_prompt: String,
}

impl EmotionSettings {
    /// Check the same size and single-line constraints enforced on save.
    pub fn is_valid(&self) -> bool {
        !self.model_id.trim().is_empty()
            && std::iter::once(&self.model_id)
                .chain(&self.mappings)
                .all(|name| {
                    name.trim().len() <= EMOTION_NAME_MAX_BYTES
                        && !name.chars().any(char::is_control)
                })
            && self.model_expression_prompt.len() <= EMOTION_PROMPT_MAX_BYTES
    }
}

/// Saved calibration and the identity and field revisions it was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmotionPreferences {
    target: Target,
    /// Current library listing name.
    pub name: String,
    /// Raw saved mappings (no implicit preset) and resolved model ID.
    pub settings: EmotionSettings,
    /// A calibration was explicitly saved, even if its mappings are empty.
    pub calibrated: bool,
    display_model: Option<String>,
    calibration_model: Option<String>,
    prompt: Option<String>,
    mappings: [Option<String>; 6],
    acting_mappings: [Option<String>; 6],
}

impl EmotionPreferences {
    /// Exact selected library row, never an ID supplied by the document.
    pub fn card_id(&self) -> &str {
        &self.target.id
    }
}

/// The six editable Dream State values, not pending chips or processing history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DreamSettings {
    /// Saved Dream State preference, not evidence of a running scheduler.
    pub enabled: bool,
    /// Require the character's user to be away.
    pub strict_afk_gating: bool,
    /// Density of recorded memories.
    pub journaling_threshold: AiriJournalingThreshold,
    /// Maximum daily sessions (1–24).
    pub max_sessions_per_day: u32,
    /// Timeout in minutes (1–1440).
    pub session_timeout_minutes: u32,
    /// Minimum turns before a session (1–100).
    pub min_conversation_turns: u32,
}

impl Default for DreamSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            strict_afk_gating: true,
            journaling_threshold: AiriJournalingThreshold::Balanced,
            max_sessions_per_day: 4,
            session_timeout_minutes: 60,
            min_conversation_turns: 4,
        }
    }
}

/// Saved dream preferences, retaining absence separately from displayed defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DreamPreferences {
    target: Target,
    /// Current library listing name.
    pub name: String,
    /// Values to show in the editor. Untouched defaults are not materialized.
    pub settings: DreamSettings,
    stored: [Option<Value>; 6],
}

impl DreamPreferences {
    /// Exact selected library row, never an ID supplied by the document.
    pub fn card_id(&self) -> &str {
        &self.target.id
    }

    /// Can edits made during a save be applied to its result? Only changed
    /// controls matter, and an absent option becoming an explicit default is
    /// still a concurrent edit when the first save left it alone.
    pub fn can_rebase(
        &self,
        submitted: DreamSettings,
        queued: DreamSettings,
        saved: &Self,
    ) -> bool {
        let before = self.settings.values();
        let submitted = submitted.values();
        let queued = queued.values();
        self.target == saved.target
            && (0..DREAM_FIELDS.len()).all(|i| {
                queued[i] == submitted[i]
                    || if submitted[i] == before[i] {
                        self.stored[i] == saved.stored[i]
                    } else {
                        saved.stored[i].as_ref() == Some(&submitted[i])
                    }
            })
    }
}

impl RuntimeHandle {
    /// Read the active card's calibration or `None` when no card is selected.
    pub async fn emotion_preferences(&self) -> Result<Option<EmotionPreferences>, CardError> {
        self.load_preferences().await
    }

    /// Save an explicit calibration, guarding both mapping mirrors and model identity.
    pub async fn save_emotion_preferences(
        &self,
        original: EmotionPreferences,
        edited: EmotionSettings,
    ) -> Result<EmotionPreferences, CardError> {
        self.save_preferences(original, edited).await
    }

    /// Read the active card's dream settings or `None` when no card is selected.
    pub async fn dream_preferences(&self) -> Result<Option<DreamPreferences>, CardError> {
        self.load_preferences().await
    }

    /// Commit only edited dream fields. A concurrent change to any of them
    /// rejects the entire edit with [`CardError::Changed`].
    pub async fn save_dream_preferences(
        &self,
        original: DreamPreferences,
        edited: DreamSettings,
    ) -> Result<DreamPreferences, CardError> {
        self.save_preferences(original, edited).await
    }

    async fn load_preferences<P: Preferences>(&self) -> Result<Option<P>, CardError> {
        let owner = self.owner.clone();
        // The selected ID and document are two reads of one logical snapshot.
        self.write(move |services| {
            active(services, None)?
                .as_ref()
                .map(|card| project(owner, card, &card.document))
                .transpose()
        })
        .await
    }

    async fn save_preferences<P: Preferences>(
        &self,
        original: P,
        edited: P::Edit,
    ) -> Result<P, CardError> {
        let owner = self.owner.clone();
        self.write(move |services| {
            let target = original.target();
            let card = active(services, Some(&target.id))?.ok_or(CardError::Changed)?;
            let current: P = project(owner.clone(), &card, &card.document)?;
            if current.target() != target {
                return Err(CardError::Changed);
            }
            let patch = original.patch(&current, edited)?;
            if patch.is_null() {
                return Ok(current);
            }
            let mut changes = Value::Null;
            let data = if target.wrapped {
                &mut changes["data"]
            } else {
                &mut changes
            };
            data["extensions"]["airi"] = patch;
            let mut document = String::with_capacity(card.document.len());
            merge(&card.document, changes, &mut document)?;
            // Validate the final size and projection before committing. No
            // failed read-back can turn a committed write into a failed save.
            let saved: P = project(owner, &card, &document)?;
            if saved.target() != target {
                return Err(CardError::InvalidDocument);
            }
            commit_card(services, card, None, document)?;
            Ok(saved)
        })
        .await
    }
}

#[derive(Clone, Debug)]
struct Target {
    owner: Weak<RuntimeOwner>,
    id: String,
    created_at: i64,
    wrapped: bool,
}

impl PartialEq for Target {
    fn eq(&self, other: &Self) -> bool {
        self.owner.ptr_eq(&other.owner)
            && self.id == other.id
            && self.created_at == other.created_at
            && self.wrapped == other.wrapped
    }
}
impl Eq for Target {}

// Only these two projections can produce a patch. Neither the original document
// nor a JSON mutation API escapes the runtime.
trait Preferences: Sized + Send + 'static {
    type Edit: Send + 'static;
    fn target(&self) -> &Target;
    fn read(target: Target, name: String, airi: &str) -> Result<Self, CardError>;
    fn patch(&self, current: &Self, edited: Self::Edit) -> Result<Value, CardError>;
}

fn active(services: &Services, expected: Option<&str>) -> Result<Option<StoredCard>, CardError> {
    let id = saved_section::<CardsSettings>(&services.core.settings())
        .map_err(|_| RuntimeError::Store)?
        .unwrap_or_default()
        .active_card_id;
    if expected.is_some_and(|before| before != id) {
        return Err(CardError::Changed);
    }
    if id.trim().is_empty() {
        return Ok(None);
    }
    CardRepo::new(services.core.db.clone())
        .get(&id)?
        .map(Some)
        .ok_or(CardError::NotFound)
}

fn project<P: Preferences>(
    owner: Weak<RuntimeOwner>,
    card: &StoredCard,
    document: &str,
) -> Result<P, CardError> {
    if document.len() > CARD_IMPORT_MAX_BYTES {
        return Err(CardError::TooLarge);
    }
    // Follow the core parser's wrapped-before-flat choice. A vendor's `data`
    // member on an otherwise flat card must never become the edit target.
    let wrapped = if let Ok(envelope) = serde_json::from_str::<WrappedCard>(document) {
        if envelope.data.name.trim().is_empty() {
            return Err(CardError::MissingName);
        }
        true
    } else {
        parse_document(document)?;
        false
    };
    let data = if wrapped {
        child(document, "data")?
    } else {
        document
    };
    let airi = child(child(data, "extensions")?, "airi")?;
    let target = Target {
        owner,
        id: card.id.clone(),
        created_at: card.created_at,
        wrapped,
    };
    P::read(target, card.name.clone(), airi)
}

// Select only requested members, distinguishing absent from duplicate, null,
// or a positional sequence accepted as a struct by some serde decoders.
fn fields<'a, const N: usize>(
    source: &'a str,
    names: [&str; N],
) -> Result<[Option<&'a str>; N], CardError> {
    let mut found = [None; N];
    visit_members(source, |key, _, value| {
        if let Some(index) = names.iter().position(|name| *name == key) {
            if found[index].replace(&source[value]).is_some() {
                return Err(CardError::InvalidDocument);
            }
        }
        Ok(())
    })?;
    Ok(found)
}

fn child<'a>(source: &'a str, key: &str) -> Result<&'a str, CardError> {
    Ok(fields(source, [key])?[0].unwrap_or("{}"))
}

fn decode<T: DeserializeOwned>(field: Option<&str>) -> Result<Option<T>, CardError> {
    field
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| CardError::InvalidDocument)
}

// A null in the private patch removes a slot. Copy unedited members directly
// from the source, including escaped strings and numbers larger than u64.
fn merge(source: &str, changes: Value, out: &mut String) -> Result<(), CardError> {
    let Value::Object(mut changes) = changes else {
        out.push_str(&changes.to_string());
        return Ok(());
    };
    out.push('{');
    let start = out.len();
    visit_members(source, |key, key_start, value| {
        let change = changes.remove(key);
        if change == Some(Value::Null) {
            return Ok(());
        }
        if out.len() != start {
            out.push(',');
        }
        if let Some(change) = change {
            out.push_str(&source[key_start..value.start]);
            merge(&source[value], change, out)?;
        } else {
            out.push_str(&source[key_start..value.end]);
        }
        Ok(())
    })?;
    for (key, change) in changes {
        if out.len() != start {
            out.push(',');
        }
        // All inserted names are fixed ASCII keys owned by these editors.
        out.push('"');
        out.push_str(&key);
        out.push_str("\":");
        out.push_str(&change.to_string());
    }
    out.push('}');
    Ok(())
}

const DREAM_FIELDS: [&str; 6] = [
    "enabled",
    "strictAfkGating",
    "journalingThreshold",
    "maxSessionsPerDay",
    "sessionTimeoutMinutes",
    "minConversationTurns",
];

impl DreamSettings {
    fn values(self) -> [Value; 6] {
        [
            self.enabled.into(),
            self.strict_afk_gating.into(),
            json!(self.journaling_threshold),
            self.max_sessions_per_day.into(),
            self.session_timeout_minutes.into(),
            self.min_conversation_turns.into(),
        ]
    }

    fn validate(self) -> Result<Self, CardError> {
        if !(1..=24).contains(&self.max_sessions_per_day)
            || !(1..=1440).contains(&self.session_timeout_minutes)
            || !(1..=100).contains(&self.min_conversation_turns)
        {
            return Err(CardError::InvalidDocument);
        }
        Ok(self)
    }
}

fn number(raw: Option<&str>, fallback: u32) -> Result<u32, CardError> {
    match decode::<f64>(raw)? {
        // Core emits integral floats; zero is the legacy unset sentinel.
        None | Some(0.0) => Ok(fallback),
        Some(value) if value.fract() == 0.0 => Ok(value as u32),
        Some(_) => Err(CardError::InvalidDocument),
    }
}

impl Preferences for DreamPreferences {
    type Edit = DreamSettings;

    fn target(&self) -> &Target {
        &self.target
    }

    fn read(target: Target, name: String, airi: &str) -> Result<Self, CardError> {
        let raw = fields(child(airi, "dreamState")?, DREAM_FIELDS)?;
        let [enabled, gating, threshold, sessions, timeout, turns] = raw;
        let defaults = DreamSettings::default();
        let settings = DreamSettings {
            enabled: decode(enabled)?.unwrap_or(defaults.enabled),
            strict_afk_gating: decode(gating)?.unwrap_or(defaults.strict_afk_gating),
            journaling_threshold: decode(threshold)?.unwrap_or(defaults.journaling_threshold),
            max_sessions_per_day: number(sessions, defaults.max_sessions_per_day)?,
            session_timeout_minutes: number(timeout, defaults.session_timeout_minutes)?,
            min_conversation_turns: number(turns, defaults.min_conversation_turns)?,
        }
        .validate()?;
        let mut stored: [Option<Value>; 6] = Default::default();
        for (slot, value) in stored.iter_mut().zip(raw) {
            *slot = decode(value)?;
        }
        Ok(Self {
            target,
            name,
            settings,
            stored,
        })
    }

    fn patch(&self, current: &Self, edited: DreamSettings) -> Result<Value, CardError> {
        let mut patch = Value::Null;
        let before = self.settings.values();
        for (i, value) in edited.validate()?.values().into_iter().enumerate() {
            if value != before[i] {
                if self.stored[i] != current.stored[i] {
                    return Err(CardError::Changed);
                }
                patch["dreamState"][DREAM_FIELDS[i]] = value;
            }
        }
        Ok(patch)
    }
}

fn mappings(source: Option<&str>) -> Result<[Option<String>; 6], CardError> {
    let mut result: [Option<String>; 6] = Default::default();
    for (slot, raw) in result
        .iter_mut()
        .zip(fields(source.unwrap_or("{}"), EMOTION_SLOTS)?)
    {
        *slot = decode(raw)?;
        if slot.as_ref().is_some_and(|name| {
            name.trim().len() > EMOTION_NAME_MAX_BYTES || name.chars().any(char::is_control)
        }) {
            return Err(CardError::InvalidDocument);
        }
    }
    Ok(result)
}

impl Preferences for EmotionPreferences {
    type Edit = EmotionSettings;

    fn target(&self) -> &Target {
        &self.target
    }

    fn read(target: Target, name: String, airi: &str) -> Result<Self, CardError> {
        let [acting, primary, state, modules, legacy] = fields(
            airi,
            [
                "acting",
                "emotionMappings",
                "active_state",
                "modules",
                "displayModelId",
            ],
        )?;
        let [id, notes, mirror] = fields(
            acting.unwrap_or("{}"),
            [
                "emotionCalibrationModelId",
                "modelExpressionPrompt",
                "emotionMappings",
            ],
        )?;
        let mut display_model = None;
        for raw in [
            fields(state.unwrap_or("{}"), ["displayModelId"])?[0],
            fields(modules.unwrap_or("{}"), ["displayModelId"])?[0],
            legacy,
        ] {
            if let Some(id) = decode::<String>(raw.filter(|value| *value != "null"))? {
                if !id.trim().is_empty() {
                    display_model = Some(id);
                    break;
                }
            }
        }
        let calibration_model = decode::<String>(id)?;
        let prompt = decode::<String>(notes)?;
        let acting_mappings = mappings(mirror)?;
        let mappings = mappings(primary)?;
        let settings = EmotionSettings {
            model_id: calibration_model
                .as_ref()
                .or(display_model.as_ref())
                .cloned()
                .unwrap_or_else(|| "preset-live2d-2".to_owned()),
            mappings: std::array::from_fn(|i| {
                mappings[i]
                    .as_ref()
                    .filter(|v| !v.trim().is_empty())
                    .or_else(|| acting_mappings[i].as_ref().filter(|v| !v.trim().is_empty()))
                    .cloned()
                    .unwrap_or_default()
            }),
            model_expression_prompt: prompt.clone().unwrap_or_default(),
        };
        if !settings.is_valid() {
            return Err(CardError::InvalidDocument);
        }
        Ok(Self {
            target,
            name,
            settings,
            calibrated: calibration_model.is_some(),
            display_model,
            calibration_model,
            prompt,
            mappings,
            acting_mappings,
        })
    }

    fn patch(&self, current: &Self, edited: EmotionSettings) -> Result<Value, CardError> {
        if !edited.is_valid() {
            return Err(CardError::InvalidDocument);
        }
        if self.display_model != current.display_model
            || self.calibration_model != current.calibration_model
        {
            return Err(CardError::Changed);
        }
        let mut patch = Value::Null;
        if self.calibration_model.as_deref() != Some(edited.model_id.trim()) {
            patch["acting"]["emotionCalibrationModelId"] = edited.model_id.trim().into();
        }
        if edited.model_expression_prompt != self.settings.model_expression_prompt {
            if self.prompt != current.prompt {
                return Err(CardError::Changed);
            }
            patch["acting"]["modelExpressionPrompt"] = edited.model_expression_prompt.into();
        }
        for (i, key) in EMOTION_SLOTS.into_iter().enumerate() {
            if edited.mappings[i] == self.settings.mappings[i] {
                continue;
            }
            if self.mappings[i] != current.mappings[i]
                || self.acting_mappings[i] != current.acting_mappings[i]
            {
                return Err(CardError::Changed);
            }
            let value = edited.mappings[i].trim();
            if !value.is_empty() {
                patch["emotionMappings"][key] = value.into();
                patch["acting"]["emotionMappings"][key] = value.into();
            } else {
                if self.mappings[i].is_some() {
                    patch["emotionMappings"][key] = Value::Null;
                }
                if self.acting_mappings[i].is_some() {
                    patch["acting"]["emotionMappings"][key] = Value::Null;
                }
            }
        }
        Ok(patch)
    }
}
