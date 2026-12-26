// SPDX-License-Identifier: MIT

//! Typed, profile-local settings access without raw credential-bearing sections.
//!
//! Defaults are read-only until an explicit update. Updates run on the runtime's
//! serialized write worker and use the existing core settings store, including
//! its transactional provider/consciousness pair writes.

use anima_core::settings::{
    AudioDeviceSettings, CaptionsSettings, CardsSettings, ChatProviderSettings, ChatSettings,
    ConsciousnessSettings, ControlStripSettings, DatingSimSettings, FactorioSettings,
    GeneralSettings, HearingSettings, Live2dSettings, MmdSettings, OnboardingSettings,
    PositioningSettings, SettingsSection, SpeechSettings, SpineSettings, StageModelSettings,
    StageWindowSettings, ThemeSettings, UserProfileSettings, VisionSettings,
};
use anima_core::SettingsStore;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;

mod voice_profiles;
pub(crate) use voice_profiles::valid_voice_profile_base;
pub use voice_profiles::{
    valid_voice_profile_id, VoiceProfile, VoiceProfileError, VoiceProfileRead,
    VoiceProfileRevision, VoiceProfiles,
};

mod sealed {
    pub trait Sealed {
        fn project(&mut self) {}
        fn project_authored(&mut self, _stored: &serde_json::Value) {}
        fn valid_for_update(&self) -> bool {
            true
        }
    }
}

/// A registered, non-credential-bearing settings section available to views.
///
/// This trait is sealed: an application caller cannot declare a new section
/// pointing at arbitrary private storage. MCP, Discord and Twitter settings
/// require their dedicated, redacted integration services instead.
///
/// ```compile_fail
/// async fn private_mcp(handle: &anima_runtime::RuntimeHandle) {
///     let _ = handle.settings::<anima_core::settings::McpSettings>().await;
/// }
/// ```
///
/// ```compile_fail
/// async fn private_discord(handle: &anima_runtime::RuntimeHandle) {
///     let _ = handle.saved_settings::<anima_core::settings::DiscordSettings>().await;
/// }
/// ```
///
/// ```compile_fail
/// async fn private_twitter(handle: &anima_runtime::RuntimeHandle) {
///     let _ = handle.update::<anima_core::settings::TwitterSettings>(|s| s.enabled = true).await;
/// }
/// ```
pub trait PublicSection: SettingsSection + sealed::Sealed + 'static {}

macro_rules! public_sections {
    ($($section:ident),+; projected: $($projected:ident),+ $(,)?) => {
        $(
            impl sealed::Sealed for $section {}
            impl PublicSection for $section {}
        )+
        $(impl PublicSection for $projected {})+

        /// Validate only sanitized, newly inserted vault rows, inside the restore transaction.
        /// Do not reserialize the typed value: unknown stored extensions must survive intact.
        pub(crate) fn validate_restored_section(key: &str, json: &str) -> anyhow::Result<()> {
            fn validate<S: SettingsSection>(json: &str) -> anyhow::Result<()> {
                let fields = serde_json::from_str(json).map_err(|_| SettingsError::Invalid)?;
                decode_section::<S>(fields).map_err(|_| SettingsError::Invalid)?;
                Ok(())
            }
            match key {
                $($section::KEY => validate::<$section>(json),)+
                $($projected::KEY => validate::<$projected>(json),)+
                // Sanitized integrations are not part of the public settings API.
                anima_core::settings::DiscordSettings::KEY => validate::<anima_core::settings::DiscordSettings>(json),
                anima_core::settings::TwitterSettings::KEY => validate::<anima_core::settings::TwitterSettings>(json),
                #[cfg(feature = "local-llm")]
                anima_core::settings::LocalLlmSettings::KEY => validate::<anima_core::settings::LocalLlmSettings>(json),
                // Other vault keys can hold arbitrary JSON, not just section objects.
                _ => Ok(()),
            }
        }
    };
}

public_sections!(
    GeneralSettings,
    ChatSettings,
    ThemeSettings,
    ControlStripSettings,
    CardsSettings,
    StageModelSettings,
    StageWindowSettings,
    PositioningSettings,
    SpineSettings,
    MmdSettings,
    Live2dSettings,
    AudioDeviceSettings,
    UserProfileSettings,
    ConsciousnessSettings,
    ChatProviderSettings,
    DatingSimSettings,
    FactorioSettings,
    ChatWindowSettings;
    projected: CaptionsSettings,
    SpeechSettings,
    HearingSettings,
    VisionSettings,
    OnboardingSettings,
    VoiceDesignsSettings,
    ModelFavoritesSettings,
);

/// The editor can display and correct out-of-range legacy values. Never clamp
/// them on read, or commit a partial edit over an invalid sibling field.
pub fn valid_captions(settings: &CaptionsSettings) -> bool {
    let offset = settings.head_tethered_caption_offset;
    matches!(
        settings.docking.as_str(),
        "top" | "bottom" | "head" | "none"
    ) && (50.0..=200.0).contains(&settings.font_size)
        && (0.0..=100.0).contains(&settings.opacity)
        && (0.0..=100.0).contains(&settings.head_tethered_caption_follow_strength)
        && offset.x.is_finite()
        && offset.y.is_finite()
}

impl sealed::Sealed for CaptionsSettings {
    fn valid_for_update(&self) -> bool {
        valid_captions(self)
    }
}

// Opaque provider options are not credentials. Nevertheless, legacy blobs can
// contain credential-shaped extras: remove them before handing an editor its
// value, not merely when serializing its output.
impl sealed::Sealed for SpeechSettings {
    fn project(&mut self) {
        for profile in &mut self.voice_profiles {
            scrub_options(profile);
        }
    }
}

impl sealed::Sealed for HearingSettings {
    fn project(&mut self) {
        scrub_options(&mut self.speech_provider_settings);
        scrub_options(&mut self.transcription_provider_settings);
    }
}

impl sealed::Sealed for VisionSettings {
    fn project(&mut self) {
        scrub_options(&mut self.active_advanced);
    }
}

const DRAFT: &str = "onboarding/v3-draft";

impl sealed::Sealed for OnboardingSettings {
    fn project(&mut self) {
        scrub_onboarding(&mut self.draft);
    }

    fn project_authored(&mut self, stored: &Value) {
        // Browser factory labels aren't native file paths or an authored voice.
        // An explicitly chosen af_bella, even on another starter, must survive.
        let fields = self.draft.as_object_mut().expect("normalized setup draft");
        for key in ["ttsVoiceId", "ttsModel", "sttModel"] {
            if !stored[DRAFT][key].is_string() {
                fields.remove(key);
            }
        }
    }

    fn valid_for_update(&self) -> bool {
        self.draft.is_object()
    }
}

impl sealed::Sealed for VoiceDesignsSettings {
    fn project(&mut self) {
        for designs in self.designs.values_mut() {
            for design in designs {
                scrub_options(design);
            }
        }
    }
}

impl sealed::Sealed for ModelFavoritesSettings {
    fn project(&mut self) {
        for favorite in &mut self.favorites {
            scrub_options(favorite);
        }
    }
}

fn scrub_options(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.retain(|key, _| !anima_core::providers::is_secret_config_key(key));
            for value in fields.values_mut() {
                scrub_options(value);
            }
        }
        Value::Array(items) => {
            for item in items {
                scrub_options(item);
            }
        }
        _ => {}
    }
}

fn scrub_onboarding(draft: &mut Value) {
    if let Value::Object(fields) = draft {
        // The established wizard field is a keyboard shortcut, not an API key.
        fields.retain(|key, _| {
            key == "sttTriggerKey" || !anima_core::providers::is_secret_config_key(key)
        });
        for (key, value) in fields {
            if let ("modules", Value::Object(modules)) = (key.as_str(), &mut *value) {
                // A custom module ID may end in "key". Only a literal switch
                // can use that spelling; its options still follow secret policy.
                modules.retain(|name, option| {
                    option.is_boolean() || !anima_core::providers::is_secret_config_key(name)
                });
                for option in modules.values_mut() {
                    scrub_options(option);
                }
            } else {
                scrub_options(value);
            }
        }
    }
}

/// A settings failure with no stored values, paths, SQL, or credential text.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    /// A stored section could not be read or a write did not commit.
    #[error("Settings could not be read or saved. Retry without discarding your changes.")]
    Storage,
    /// An edit or a stored user-profile field has an unsupported typed shape.
    #[error("The settings change contains an invalid value.")]
    Invalid,
    /// The profile runtime is closed or its worker is unavailable.
    #[error(transparent)]
    Runtime(#[from] crate::RuntimeError),
}

impl crate::RuntimeHandle {
    /// Read one safe section, using its defaults only when no row is saved.
    pub async fn settings<S: PublicSection>(&self) -> Result<S, SettingsError> {
        self.read(|services| public_or_default::<S>(&services.core.settings()))
            .await
    }

    /// Read a saved section without mistaking unsaved defaults for user data.
    pub async fn saved_settings<S: PublicSection>(&self) -> Result<Option<S>, SettingsError> {
        self.read(|services| saved_section::<S>(&services.core.settings()))
            .await
    }

    /// Change the latest saved value, preserving untouched fields and extras.
    ///
    /// The closure never receives raw secret fields. It runs on a blocking
    /// worker under the shared write gate, so two editors cannot overwrite
    /// each other's changes from stale snapshots. No success event is emitted
    /// until the underlying settings write (or paired write) commits.
    pub async fn update<S: PublicSection>(
        &self,
        change: impl FnOnce(&mut S) + Send + 'static,
    ) -> Result<S, SettingsError> {
        self.update_checked(move |section, _| {
            change(section);
            Ok(())
        })
        .await
    }

    /// Merge only the setup fields the user touched into the latest V3 draft.
    /// A null removes an override. Explicit defaults (including a cleared
    /// prompt) are edits even when they match the normalized form exactly.
    pub async fn save_onboarding_draft(
        &self,
        changes: Map<String, Value>,
    ) -> Result<(), SettingsError> {
        self.write(move |services| {
            let store = services.core.settings();
            let patch = Map::from_iter([(DRAFT.to_owned(), Value::Object(changes))]);
            let saved = merged_onboarding(&store, patch, true)?;
            store
                .save(OnboardingSettings::KEY, &saved)
                .map_err(|_| SettingsError::Storage)
        })
        .await
    }

    /// Save the Voice editor’s touched fields. A route edit must supply the
    /// original (provider, model, voice) from before the first edit. Recheck it
    /// under the same writer as provider deletion: an old unqualified provider
    /// must not undo the pin to its deleted account. `None` permits only scalar
    /// edits outside the selector. A conflict returns [`SettingsError::Invalid`]
    /// without committing any part of the draft or revoking playback.
    pub async fn update_speech(
        &self,
        expected_route: Option<(String, String, String)>,
        change: impl FnOnce(&mut SpeechSettings) + Send + 'static,
    ) -> Result<SpeechSettings, SettingsError> {
        self.update_checked::<SpeechSettings>(move |speech, before| {
            if let Some((provider, model, voice)) = &expected_route {
                if provider != &speech.active_provider
                    || model != &speech.active_model
                    || voice != &speech.voice
                {
                    return Err(SettingsError::Invalid);
                }
            }
            change(speech);
            if before["voiceProfiles"].as_array() != Some(&speech.voice_profiles)
                || (expected_route.is_none()
                    && (before["activeProvider"] != speech.active_provider
                        || before["activeModel"] != speech.active_model
                        || before["voice"] != speech.voice))
            {
                return Err(SettingsError::Invalid);
            }
            Ok(())
        })
        .await
    }

    /// Save touched Listening fields. Supply the original (provider, model,
    /// custom model) for a route edit. A VAD-only edit uses `None` and must
    /// leave the latest selector, including any deletion pin, unchanged.
    /// A stale selector returns [`SettingsError::Invalid`] before committing.
    pub async fn update_hearing(
        &self,
        expected_route: Option<(String, String, String)>,
        change: impl FnOnce(&mut HearingSettings) + Send + 'static,
    ) -> Result<HearingSettings, SettingsError> {
        self.update_checked::<HearingSettings>(move |hearing, before| {
            if expected_route
                .as_ref()
                .is_some_and(|(provider, model, custom)| {
                    provider != &hearing.active_provider
                        || model != &hearing.active_model
                        || custom != &hearing.active_custom_model
                })
            {
                return Err(SettingsError::Invalid);
            }
            change(hearing);
            if expected_route.is_none()
                && (before["activeProvider"] != hearing.active_provider
                    || before["activeModel"] != hearing.active_model
                    || before["activeCustomModel"] != hearing.active_custom_model)
            {
                return Err(SettingsError::Invalid);
            }
            Ok(())
        })
        .await
    }

    async fn update_checked<S: PublicSection>(
        &self,
        change: impl FnOnce(&mut S, &Value) -> Result<(), SettingsError> + Send + 'static,
    ) -> Result<S, SettingsError> {
        self.write(move |services| {
            let store = services.core.settings();
            let mut section = public_or_default::<S>(&store)?;
            let before = serde_json::to_value(&section).map_err(|_| SettingsError::Invalid)?;
            change(&mut section, &before)?;
            section.project();
            if !section.valid_for_update() {
                return Err(SettingsError::Invalid);
            }
            let after = serde_json::to_value(&section).map_err(|_| SettingsError::Invalid)?;
            // JSON cannot represent non-finite floats; rejecting the edited
            // shape here prevents null from being mistaken for a reset patch.
            S::deserialize(&after).map_err(|_| SettingsError::Invalid)?;
            let patch = changed_fields(&before, after, S::KEY == OnboardingSettings::KEY)?;
            let changed = !patch.is_empty();
            let mirrored = matches!(
                S::KEY,
                ChatProviderSettings::KEY | ConsciousnessSettings::KEY
            )
            .then(|| {
                patch
                    .iter()
                    .filter(|(key, _)| *key == "activeProvider" || *key == "activeModel")
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect::<Map<String, Value>>()
            })
            .filter(|selection| !selection.is_empty());
            let saved =
                merged_section::<S>(&store, Value::Object(patch)).map_err(settings_error)?;
            let mut result = S::deserialize(&saved).map_err(|_| SettingsError::Invalid)?;
            result.project_authored(&saved);
            result.project();
            match (S::KEY, mirrored) {
                (ChatProviderSettings::KEY, Some(selection)) => {
                    let mirror =
                        merged_section::<ConsciousnessSettings>(&store, Value::Object(selection))
                            .map_err(settings_error)?;
                    store.save_pair((S::KEY, &saved), (ConsciousnessSettings::KEY, &mirror))
                }
                (ConsciousnessSettings::KEY, Some(selection)) => {
                    let mirror =
                        merged_section::<ChatProviderSettings>(&store, Value::Object(selection))
                            .map_err(settings_error)?;
                    store.save_pair((S::KEY, &saved), (ChatProviderSettings::KEY, &mirror))
                }
                _ => store.save(S::KEY, &saved),
            }
            .map_err(|_| SettingsError::Storage)?;
            if changed {
                services.voice.invalidate_settings(S::KEY);
            }
            Ok(result)
        })
        .await
    }
}

// Older caption profiles used `font_size`. Resolve it before serde supplies
// defaults, and before extension preservation can resurrect the legacy key.
fn caption_size(fields: &mut Map<String, Value>) {
    if let Some(size) = fields.remove("font_size") {
        fields.entry("fontSize").or_insert(size);
    }
}

// Serde can accept sequences for structs. Both storage reads and vault restores
// must decode an object before applying the same section-specific field rules.
fn decode_section<S: SettingsSection>(mut fields: Map<String, Value>) -> serde_json::Result<S> {
    if S::KEY == CaptionsSettings::KEY {
        caption_size(&mut fields);
    }
    serde_json::from_value(Value::Object(fields))
}

fn public_or_default<S: PublicSection>(store: &SettingsStore) -> Result<S, SettingsError> {
    Ok(saved_section::<S>(store)?.unwrap_or_else(|| {
        let mut section = S::default();
        section.project_authored(&Value::Null);
        section
    }))
}

pub(crate) fn saved_section<S: PublicSection>(
    store: &SettingsStore,
) -> Result<Option<S>, SettingsError> {
    let mut section = stored_section::<S>(store)?;
    if let Some(section) = &mut section {
        section.project();
    }
    Ok(section)
}

// Only the settings worker may access unprojected fields, e.g. to bind a
// profile revision to the original row before stripping provider options.
fn stored_section<S: PublicSection>(store: &SettingsStore) -> Result<Option<S>, SettingsError> {
    store
        .load_opt::<Map<String, Value>>(S::KEY)
        .map_err(|_| SettingsError::Storage)?
        .map(|stored| {
            if S::KEY == OnboardingSettings::KEY {
                let stored = Value::Object(stored);
                let mut section = S::deserialize(&stored).map_err(|_| SettingsError::Storage)?;
                section.project_authored(&stored);
                return Ok(section);
            }
            decode_section::<S>(stored).map_err(|_| {
                if S::KEY == UserProfileSettings::KEY {
                    SettingsError::Invalid
                } else {
                    SettingsError::Storage
                }
            })
        })
        .transpose()
}

fn settings_error(error: anyhow::Error) -> SettingsError {
    error
        .downcast::<SettingsError>()
        .unwrap_or(SettingsError::Storage)
}

fn changed_fields(
    before: &Value,
    after: Value,
    recursive: bool,
) -> Result<Map<String, Value>, SettingsError> {
    let before = before.as_object().ok_or(SettingsError::Invalid)?;
    let Value::Object(after) = after else {
        return Err(SettingsError::Invalid);
    };
    let mut patch = Map::new();
    for key in before.keys() {
        if !after.contains_key(key) {
            patch.insert(key.clone(), Value::Null);
        }
    }
    for (key, value) in after {
        if before.get(&key) == Some(&value) {
            continue;
        }
        let value = if recursive && value.is_object() {
            match before.get(&key).filter(|before| before.is_object()) {
                Some(before) => Value::Object(changed_fields(before, value, true)?),
                None => value,
            }
        } else {
            value
        };
        patch.insert(key, value);
    }
    Ok(patch)
}

// The section's serde defaults are for display. Materializing them in SQLite
// would turn Next, Setup Later or a flag-only commit into edits to the user's
// profile, voice, vision prompts and every inherited module.
fn merged_onboarding(
    store: &SettingsStore,
    mut patch: Map<String, Value>,
    wizard: bool,
) -> Result<Value, SettingsError> {
    let mut stored = store
        .load_opt::<Value>(OnboardingSettings::KEY)
        .map_err(|_| SettingsError::Storage)?
        .unwrap_or_else(|| Value::Object(Map::new()));
    OnboardingSettings::deserialize(&stored).map_err(|_| SettingsError::Storage)?;
    let fields = stored.as_object_mut().ok_or(SettingsError::Storage)?;
    if let Some(draft) = patch.get_mut(DRAFT) {
        let changes = draft.as_object_mut().ok_or(SettingsError::Invalid)?;
        validate_draft_changes(changes)?;
        // The generic editor's explicit name reset writes the factory name.
        // Other resets must inherit from the current preset and starter, not
        // from a factory casual draft (notably modules and voice/model IDs).
        if !wizard
            && changes.get("userName").is_some_and(Value::is_null)
            && fields
                .get(DRAFT)
                .is_some_and(|draft| draft.get("userName").is_some())
        {
            changes.insert("userName".into(), DRAFT_DEFAULTS["userName"].clone());
        }
    }
    deep_merge(fields, &patch);
    if let Some(draft) = fields.get_mut(DRAFT) {
        if let Some(fields) = draft.as_object_mut() {
            anima_core::settings::scrub_onboarding_draft(fields);
            if wizard {
                for key in ["llmProvider", "llmModel"] {
                    if fields.get(key).and_then(Value::as_str) == Some("") {
                        fields.remove(key);
                    }
                }
            }
        }
        scrub_onboarding(draft);
    }
    Ok(stored)
}

static DRAFT_DEFAULTS: std::sync::LazyLock<Value> =
    std::sync::LazyLock::new(|| OnboardingSettings::default().draft);

fn validate_draft_changes(changes: &Map<String, Value>) -> Result<(), SettingsError> {
    for (key, value) in changes {
        if value.is_null() {
            continue;
        }
        let valid = match key.as_str() {
            "modules" => value.as_object().is_some_and(|modules| {
                modules.iter().all(|(module, flag)| {
                    flag.is_null()
                        || flag.is_boolean()
                        || (module != "sensory" && DRAFT_DEFAULTS["modules"].get(module).is_none())
                })
            }),
            "quickStart" => value.is_boolean(),
            "currentStep"
            | "userPrompt"
            | "companionName"
            | "vesselDisplayModelId"
            | "llmProvider"
            | "llmModel"
            | "llmBaseUrl"
            | "artistryComfyServerUrl"
            | "speechProvider"
            | "hearingProvider"
            | "themeMode"
            | "language" => value.is_string(),
            _ => DRAFT_DEFAULTS.get(key).is_none_or(|default| {
                std::mem::discriminant(default) == std::mem::discriminant(value)
            }),
        };
        if !valid {
            return Err(SettingsError::Invalid);
        }
    }
    Ok(())
}

/// Merge a public typed patch into the stored shape without performing a write.
///
/// Incoming undeclared fields do not enter storage. Already stored extensions
/// survive a typed edit, including extensions nested inside a known struct.
/// Onboarding keeps its existing recursive merge/null-reset semantics. A
/// malformed existing row is an error, never a missing/default replacement.
pub(crate) fn merged_section<S: PublicSection>(
    store: &SettingsStore,
    patch: Value,
) -> anyhow::Result<Value> {
    let Value::Object(patch) = patch else {
        return Err(SettingsError::Invalid.into());
    };
    if S::KEY == OnboardingSettings::KEY {
        return Ok(merged_onboarding(store, patch, false)?);
    }
    let patch = &patch;
    let mut stored = store
        .load_opt::<Value>(S::KEY)
        .map_err(|_| SettingsError::Storage)?
        .unwrap_or_else(|| Value::Object(Map::new()));
    if S::KEY == CaptionsSettings::KEY {
        caption_size(stored.as_object_mut().ok_or(SettingsError::Storage)?);
    }
    let mut current = S::deserialize(&stored).map_err(|_| SettingsError::Storage)?;
    let editing_favorites =
        S::KEY == ModelFavoritesSettings::KEY && patch.contains_key("favorites");
    if editing_favorites {
        current.project();
    }
    let stored = stored.as_object().ok_or(SettingsError::Storage)?;
    let schema = serde_json::to_value(current).map_err(|_| SettingsError::Storage)?;
    let shape = schema.as_object().ok_or(SettingsError::Storage)?;
    let mut merged = stored.clone();
    for (key, value) in patch {
        if value.is_null() {
            merged.remove(key);
        } else {
            merged.insert(key.clone(), value.clone());
        }
    }
    let parsed: S =
        serde_json::from_value(Value::Object(merged)).map_err(|_| SettingsError::Invalid)?;
    let Value::Object(mut saved) =
        serde_json::to_value(parsed).map_err(|_| SettingsError::Invalid)?
    else {
        return Err(SettingsError::Invalid.into());
    };
    preserve_extensions(stored, shape, &mut saved, Some(patch));
    if S::KEY == ControlStripSettings::KEY {
        preserve_button_extensions(stored, shape, &mut saved, patch.contains_key("buttons"));
    }
    if editing_favorites {
        if let (
            Some(Value::Array(original)),
            Some(Value::Array(public)),
            Some(Value::Array(next)),
        ) = (
            stored.get("favorites"),
            schema.get("favorites"),
            saved.get_mut("favorites"),
        ) {
            preserve_favorite_options(original, public, next)?;
        }
    }
    let saved = Value::Object(saved);
    if S::KEY == SpeechSettings::KEY && patch.contains_key("voiceProfiles") {
        voice_profiles::guard_replacement(store, &schema, &saved)?;
    }
    Ok(saved)
}

fn deep_merge(base: &mut Map<String, Value>, patch: &Map<String, Value>) {
    for (key, value) in patch {
        if value.is_null() {
            base.remove(key);
        } else if let Value::Object(patch) = value {
            if let Some(Value::Object(nested)) = base.get_mut(key) {
                deep_merge(nested, patch);
            } else {
                let mut nested = Map::new();
                deep_merge(&mut nested, patch);
                base.insert(key.clone(), Value::Object(nested));
            }
        } else {
            base.insert(key.clone(), value.clone());
        }
    }
}

fn preserve_extensions(
    stored: &Map<String, Value>,
    schema: &Map<String, Value>,
    saved: &mut Map<String, Value>,
    patch: Option<&Map<String, Value>>,
) {
    for (key, value) in stored {
        let incoming = patch.and_then(|patch| patch.get(key));
        if incoming.is_some_and(Value::is_null) {
            continue;
        }
        match (schema.get(key), saved.get_mut(key), value) {
            (None, None, _) => {
                saved.insert(key.clone(), value.clone());
            }
            (Some(Value::Object(schema)), Some(Value::Object(saved)), Value::Object(stored)) => {
                preserve_extensions(stored, schema, saved, incoming.and_then(Value::as_object));
            }
            _ => {}
        }
    }
}

/// Button order is editable. Match the first stored row for an ID, never its old position,
/// and copy extensions only onto surviving rows. Other arrays have no such identity contract.
fn preserve_button_extensions(
    stored: &Map<String, Value>,
    schema: &Map<String, Value>,
    saved: &mut Map<String, Value>,
    edited: bool,
) {
    let (Some(Value::Array(original)), Some(Value::Array(known)), Some(Value::Array(buttons))) = (
        stored.get("buttons"),
        schema.get("buttons"),
        saved.get_mut("buttons"),
    ) else {
        return;
    };
    if original == known {
        return;
    }
    if !edited {
        buttons.clone_from(original);
        return;
    }
    let mut by_id = HashMap::with_capacity(original.len());
    for (row, shape) in original.iter().zip(known) {
        if let (Some(id), Some(row), Some(shape)) = (
            row.get("id").and_then(Value::as_str),
            row.as_object(),
            shape.as_object(),
        ) {
            by_id.entry(id).or_insert((row, shape));
        }
    }
    for button in buttons.iter_mut().filter_map(Value::as_object_mut) {
        if let Some((row, shape)) = button
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| by_id.remove(id))
        {
            preserve_extensions(row, shape, button, None);
        }
    }
}

fn favorite_identity(row: &Value) -> Option<(&str, &str, Option<&str>)> {
    let provider = row.get("provider")?.as_str()?;
    let model = row.get("model")?.as_str()?;
    let id = match row.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) if !id.trim().is_empty() => Some(id.as_str()),
        _ => return None,
    };
    (!provider.trim().is_empty() && !matches!(model.trim(), "" | "*"))
        .then_some((provider, model, id))
}

/// Only the storage worker sees the original. A deleted entry has no target, and neither a
/// new account nor a new favorite of the same model may inherit its private options.
fn preserve_favorite_options(
    original: &[Value],
    public: &[Value],
    next: &mut [Value],
) -> Result<(), SettingsError> {
    let mut protected = HashMap::new();
    for (raw, projected) in original.iter().zip(public) {
        if raw != projected {
            let identity = favorite_identity(raw).ok_or(SettingsError::Invalid)?;
            protected.insert(identity, [None; 2]);
        }
    }
    if protected.is_empty() {
        return Ok(());
    }
    // Check both lists before restoring anything. Legacy rows without IDs need a unique
    // provider/model pair, not a guessed position among multiple account records.
    for (side, rows) in [original, &*next].into_iter().enumerate() {
        for (index, row) in rows.iter().enumerate() {
            let Some(identity @ (provider, model, id)) = favorite_identity(row) else {
                continue;
            };
            let legacy = (provider, model, None);
            if id.is_some() && protected.contains_key(&legacy) {
                return Err(SettingsError::Invalid);
            }
            if let Some(matches) = protected.get_mut(&identity) {
                if matches[side].replace(index).is_some() {
                    return Err(SettingsError::Invalid);
                }
            }
        }
    }
    let matches: Vec<_> = protected
        .into_values()
        .filter_map(|[source, target]| source.zip(target))
        .collect();
    for (source, target) in matches {
        restore_private_fields(&original[source], &public[source], &mut next[target])?;
    }
    Ok(())
}

fn restore_private_fields(
    raw: &Value,
    projected: &Value,
    next: &mut Value,
) -> Result<(), SettingsError> {
    if projected == &*next {
        next.clone_from(raw);
        return Ok(());
    }
    // Changed arrays have no verified element identity; do not guess which entry owns a secret.
    let (Some(raw), Some(projected), Some(next)) =
        (raw.as_object(), projected.as_object(), next.as_object_mut())
    else {
        return Err(SettingsError::Invalid);
    };
    for (key, original) in raw {
        match projected.get(key) {
            None => {
                next.insert(key.clone(), original.clone());
            }
            Some(visible) if visible != original => {
                let edited = next.get_mut(key).ok_or(SettingsError::Invalid)?;
                restore_private_fields(original, visible, edited)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Resolve chat selection, honoring the saved custom consciousness model.
pub(crate) fn selection(store: &SettingsStore) -> anyhow::Result<ChatProviderSettings> {
    let mut selection = store.load_section::<ChatProviderSettings>()?;
    let consciousness = store.load_section::<ConsciousnessSettings>()?;
    let custom = consciousness.active_custom_model.trim();
    if !custom.is_empty() {
        selection.active_model = custom.to_owned();
    }
    Ok(selection)
}

/// Saved voice-design records, grouped by provider.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDesignsSettings {
    /// Provider ids mapped to their existing opaque design records.
    #[serde(default)]
    pub designs: HashMap<String, Vec<Value>>,
}

impl SettingsSection for VoiceDesignsSettings {
    const KEY: &'static str = "settings/voices";
}

/// Saved model favorites and deleted-key tombstones that prevent reseeding.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFavoritesSettings {
    /// Existing favorite records, including their provider-specific options.
    #[serde(default)]
    pub favorites: Vec<Value>,
    /// Deleted provider/model keys in their established serialized form.
    #[serde(default)]
    pub deleted_keys: Vec<String>,
}

impl SettingsSection for ModelFavoritesSettings {
    const KEY: &'static str = "settings/model-favorites";
}

/// The local chat presentation saved in the existing profile settings table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatWindowMode {
    /// Compact companion chat.
    #[default]
    Floating,
    /// Chat with character and session columns.
    Legacy,
    /// Chat within the stage; its separate experimental gate still applies.
    Fullscreen,
}

/// How a floating chat is placed relative to the stage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatWindowPlacement {
    /// In-process panel attached to the stage window.
    #[default]
    Attached,
    /// Independent compositor-managed window.
    Free,
}

/// Optional stage-relative floating-chat position, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChatWindowOffset {
    /// Horizontal stage-relative offset.
    pub x: f64,
    /// Vertical stage-relative offset.
    pub y: f64,
}

/// Floating-chat bounds. Missing compositor coordinates stay absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChatWindowBounds {
    /// Preferred logical width; layout clamps it to the available work area.
    pub width: f64,
    /// Preferred logical height; layout clamps it to the available work area.
    pub height: f64,
    /// Optional free-window horizontal position.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    /// Optional free-window vertical position.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    /// Optional attached position; absent when geometry is unavailable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attached_offset: Option<ChatWindowOffset>,
}

impl Default for ChatWindowBounds {
    fn default() -> Self {
        Self {
            width: 520.0,
            height: 640.0,
            x: None,
            y: None,
            attached_offset: None,
        }
    }
}

/// Approved device-local chat-window preferences (`settings/chat-window`).
///
/// Visibility remains `ControlStripSettings::chat_open`. This section stores
/// neither conversation content nor a second draft, and is not a legacy RPC
/// section or a manual-transfer domain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChatWindowSettings {
    /// Preferred chat presentation.
    pub mode: ChatWindowMode,
    /// Attached panel or independent floating window.
    pub placement: ChatWindowPlacement,
    /// Free-window pin preference, applied only where the OS supports it.
    pub pinned: bool,
    /// Whether the optional message-feed presentation is enabled.
    pub danmaku: bool,
    /// Floating-chat size and optional coordinates.
    pub floating: ChatWindowBounds,
    /// Whether the legacy session column is collapsed.
    pub legacy_sessions_collapsed: bool,
    /// Explicit gate for the experimental fullscreen presentation.
    pub fullscreen_enabled: bool,
}

impl Default for ChatWindowSettings {
    fn default() -> Self {
        Self {
            mode: ChatWindowMode::Floating,
            placement: ChatWindowPlacement::Attached,
            pinned: true,
            danmaku: false,
            floating: ChatWindowBounds::default(),
            legacy_sessions_collapsed: false,
            fullscreen_enabled: false,
        }
    }
}

impl SettingsSection for ChatWindowSettings {
    const KEY: &'static str = "settings/chat-window";
}
