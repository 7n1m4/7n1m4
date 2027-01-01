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
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use zeroize::Zeroizing;

mod caption_preferences;
use caption_preferences::caption_size;
pub use caption_preferences::valid_captions;

mod chat_preferences;
pub(crate) use chat_preferences::effective_chat;
pub mod local_inference;
pub mod render_options;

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
                let mut fields = serde_json::from_str(json).map_err(|_| SettingsError::Invalid)?;
                if S::KEY == ControlStripSettings::KEY {
                    ControlStripSettings::complete_button_metadata(&mut fields)
                        .map_err(|_| SettingsError::Invalid)?;
                }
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

const SPEECH_OPTIONS: &str = "speechProviderSettings";
const TRANSCRIPTION_OPTIONS: &str = "transcriptionProviderSettings";

/// The two editable device preferences for one exact provider ID. These are
/// stored options, not a request to enumerate, open or reroute audio devices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HearingDevicePreset {
    /// Case-sensitive ID, unique within its group.
    pub provider: String,
    /// Opaque device name, absent when only a sample rate was specified.
    pub device_id: Option<String>,
    /// Positive numeric sample rate, preserving the saved JSON number type.
    pub sample_rate: Option<Number>,
}

impl HearingDevicePreset {
    /// Only single-line IDs that remain visible after projection are editable.
    pub fn valid_provider(id: &str) -> bool {
        !id.is_empty()
            && id.trim() == id
            && !id.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
            && !anima_core::providers::is_secret_config_key(id)
    }

    /// Reject out-of-range integers that JSON decoded as rounded floats.
    pub fn valid_sample_rate(rate: &Number) -> bool {
        rate.as_f64().is_some_and(|n| n > 0.0)
            && !crate::models::ambiguous_number(&Value::Number(rate.clone()))
    }

    // A malformed value is not an absent option: never edit over it.
    fn fields(options: &Map<String, Value>) -> Option<(Option<&str>, Option<&Number>)> {
        let device = match options.get("deviceId") {
            None => None,
            Some(value) => Some(value.as_str()?),
        };
        let rate = match options.get("sampleRate") {
            None => None,
            Some(Value::Number(n)) if Self::valid_sample_rate(n) => Some(n),
            _ => return None,
        };
        Some((device, rate))
    }
}

/// Editable device rows only. Other provider options, including language,
/// stay attached to their original provider even when a preset is removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HearingDevicePresets {
    /// Speech provider device preferences.
    pub speech: Vec<HearingDevicePreset>,
    /// Transcription provider device preferences.
    pub transcription: Vec<HearingDevicePreset>,
}

impl HearingDevicePresets {
    /// Derive the draft and its comparison base from the same Listening read.
    /// Opaque, non-device and malformed entries are not editable presets.
    pub fn read(hearing: &HearingSettings) -> Self {
        fn group(value: &Value) -> Vec<HearingDevicePreset> {
            value
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(provider, options)| {
                    let (device, rate) = HearingDevicePreset::fields(options.as_object()?)?;
                    if (device.is_none() && rate.is_none())
                        || !HearingDevicePreset::valid_provider(provider)
                    {
                        return None;
                    }
                    Some(HearingDevicePreset {
                        provider: provider.clone(),
                        device_id: device.map(str::to_owned),
                        sample_rate: rate.cloned(),
                    })
                })
                .collect()
        }
        Self {
            speech: group(&hearing.speech_provider_settings),
            transcription: group(&hearing.transcription_provider_settings),
        }
    }

    // Diff by provider, not position. A rename is removal plus insertion;
    // neither operation owns any other field of the source or destination.
    fn apply(&self, edited: &Self, saved: &mut Value) -> Result<bool, SettingsError> {
        let mut changed = false;
        for (key, original, desired) in [
            (SPEECH_OPTIONS, &self.speech, &edited.speech),
            (
                TRANSCRIPTION_OPTIONS,
                &self.transcription,
                &edited.transcription,
            ),
        ] {
            let mut rows = HashMap::<&str, [Option<&HearingDevicePreset>; 2]>::new();
            for (side, group) in [original, desired].into_iter().enumerate() {
                for row in group {
                    if !HearingDevicePreset::valid_provider(&row.provider)
                        || (row.device_id.is_none() && row.sample_rate.is_none())
                        || row
                            .sample_rate
                            .as_ref()
                            .is_some_and(|rate| !HearingDevicePreset::valid_sample_rate(rate))
                        || rows.entry(&row.provider).or_default()[side]
                            .replace(row)
                            .is_some()
                    {
                        return Err(SettingsError::Invalid);
                    }
                }
            }
            for (id, [before, after]) in rows {
                if before == after {
                    continue;
                }
                let providers = saved[key].as_object_mut().ok_or(SettingsError::Invalid)?;
                let options = providers
                    .entry(id)
                    .or_insert_with(|| Value::Object(Map::new()))
                    .as_object_mut()
                    .ok_or(SettingsError::Invalid)?;
                let (device, rate) =
                    HearingDevicePreset::fields(options).ok_or(SettingsError::Invalid)?;
                let old_device = before.and_then(|row| row.device_id.as_deref());
                let old_rate = before.and_then(|row| row.sample_rate.as_ref());
                let new_device = after.and_then(|row| row.device_id.as_deref());
                let new_rate = after.and_then(|row| row.sample_rate.as_ref());
                // Adding or removing owns both leaves. Same-ID edits compare
                // only touched leaves, but cannot resurrect a vanished preset.
                let whole = before.is_none() || after.is_none();
                if (before.is_some() && device.is_none() && rate.is_none())
                    || ((whole || old_device != new_device) && old_device != device)
                    || ((whole || old_rate != new_rate) && old_rate != rate)
                {
                    return Err(SettingsError::Invalid);
                }
                if old_device != new_device {
                    if let Some(device) = new_device {
                        options.insert("deviceId".into(), Value::String(device.to_owned()));
                    } else {
                        options.remove("deviceId");
                    }
                }
                if old_rate != new_rate {
                    if let Some(rate) = new_rate {
                        options.insert("sampleRate".into(), Value::Number(rate.clone()));
                    } else {
                        options.remove("sampleRate");
                    }
                }
                if options.is_empty() {
                    providers.remove(id);
                }
                changed = true;
            }
        }
        Ok(changed)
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

// The setup read has already loaded the original row to distinguish inherited
// profile fields from authored choices. Apply the same projection as settings().
pub(crate) fn project_onboarding(settings: &mut OnboardingSettings, stored: &Value) {
    sealed::Sealed::project_authored(settings, stored);
    sealed::Sealed::project(settings);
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
    /// An edit or a stored preference has an unsupported shape or value.
    #[error("The settings change contains an invalid value.")]
    Invalid,
    /// The profile runtime is closed or its worker is unavailable.
    #[error(transparent)]
    Runtime(#[from] crate::RuntimeError),
}

/// Theme used for display, distinguishing an editable row from a read-only recovery.
#[derive(Debug)]
pub enum ThemeRead {
    /// A valid saved theme, or the default when no row exists.
    Valid(ThemeSettings),
    /// Valid fields of a malformed row. Never use this as a replacement draft.
    Recovered(ThemeSettings),
}

/// Only a number is safe to display. An invalid stored string is not a blank override.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VisionTemperature {
    /// No override.
    Unset,
    /// A finite, explicitly saved value.
    Number(f64),
    /// A malformed scalar that must be corrected before saving.
    Invalid,
}

/// An editable Vision preference bound to its original account, model and value.
/// Neither provider configuration nor the other advanced options leave the worker.
#[derive(Clone, Copy, PartialEq)]
pub struct VisionPreference {
    /// The only advanced option exposed to this editor.
    pub temperature: VisionTemperature,
    revision: [u8; 32],
}

fn vision_row(core: &anima_core::AppCore) -> Result<(Value, VisionPreference), SettingsError> {
    let fields = display_fields::<VisionSettings>(&core.settings())?.unwrap_or_default();
    let row = Value::Object(fields);
    let vision = VisionSettings::deserialize(&row).map_err(|_| SettingsError::Invalid)?;
    if row.get("activeAdvanced").is_some_and(|v| !v.is_object()) {
        return Err(SettingsError::Invalid);
    }
    let raw = row["activeAdvanced"].get("temperature");
    let temperature = match raw {
        None | Some(Value::Null) => VisionTemperature::Unset,
        Some(Value::Number(n)) => {
            VisionTemperature::Number(n.as_f64().ok_or(SettingsError::Invalid)?)
        }
        Some(Value::String(_) | Value::Bool(_)) => VisionTemperature::Invalid,
        // Never replace a container that could itself carry private options.
        Some(Value::Array(_) | Value::Object(_)) => return Err(SettingsError::Invalid),
    };

    // Follow the selected instance, not the newest sibling or a chat adapter.
    // A bare family can change owners without changing the Vision row at all.
    let provider = vision.active_provider.trim();
    let repo = core.provider_repo();
    let account = if provider.is_empty() {
        None
    } else if let Some((family, instance)) = provider.split_once(':') {
        let instance = anima_core::providers::clean_instance_infix(family, Some(instance));
        let instance = if instance == "*" { "" } else { &instance };
        repo.get_instance(family, instance)
            .map_err(|_| SettingsError::Storage)?
    } else {
        repo.get(provider)
            .map_err(|_| SettingsError::Storage)?
            .filter(|account| account.is_primary || account.instance_id.is_empty())
    };
    let identity = account.map(|account| {
        (
            account.instance_id,
            account.kind,
            account.enabled,
            account.updated_at,
            crate::providers::config_hash(&account.config).value,
        )
    });
    let bytes = Zeroizing::new(
        serde_json::to_vec(&(vision.active_provider, vision.active_model, identity, raw))
            .map_err(|_| SettingsError::Invalid)?,
    );
    let revision = Sha256::digest(bytes.as_slice()).into();
    Ok((
        row,
        VisionPreference {
            temperature,
            revision,
        },
    ))
}

/// Preferences may name an unconfigured account, including a local engine.
/// A retired family or a saved account using a retired protocol is different:
/// neither may become a new route, even through a generic settings edit.
pub(crate) fn validate_provider_selection(
    core: &anima_core::AppCore,
    provider: &str,
) -> Result<(), SettingsError> {
    let provider = provider.trim();
    if provider.is_empty() {
        return Ok(());
    }
    if anima_core::providers::is_retired_provider_id(provider)
        || crate::providers::selected_account(&core.provider_repo(), provider)
            .map_err(|_| SettingsError::Storage)?
            .is_some_and(|row| !anima_core::providers::is_supported_provider(&row))
    {
        return Err(SettingsError::Invalid);
    }
    Ok(())
}

fn validate_edited_section<S: PublicSection>(
    core: &anima_core::AppCore,
    before: &Value,
    after: &Value,
) -> Result<(), SettingsError> {
    if S::KEY == SpeechSettings::KEY && before["voiceProfiles"] != after["voiceProfiles"] {
        voice_profiles::guard_base_changes(core, before, after)?;
    }
    // An imported selection remains readable. Volume, VAD and other unrelated
    // edits must neither reselect the account nor require replacing it.
    let edited = after
        .get("activeProvider")
        .and_then(Value::as_str)
        .filter(|_| {
            [
                "activeProvider",
                "activeModel",
                "activeCustomModel",
                "voice",
            ]
            .into_iter()
            .any(|key| before[key] != after[key])
                || (after["enabled"] == true && before["enabled"] != true)
        });
    if let Some(provider) = edited {
        if S::KEY == SpeechSettings::KEY && crate::voice::is_virtual_provider(provider) {
            let speech = SpeechSettings::deserialize(after).map_err(|_| SettingsError::Invalid)?;
            if let Some(base) = crate::voice::selected_profile(&speech)
                .and_then(|profile| profile.get("baseProvider")?.as_str())
            {
                validate_provider_selection(core, base)?;
            }
            return Ok(());
        }
        validate_provider_selection(core, provider)?;
    }
    // JSON cannot represent non-finite floats. Decode the edited shape before
    // null can be mistaken for a reset patch.
    S::deserialize(after).map_err(|_| SettingsError::Invalid)?;
    Ok(())
}

/// Number of most recently favorited characters kept on the stage.
pub const CHARACTER_FAVORITES_LIMIT: usize = 3;

// Only direct strip actions may complete sparse button metadata. A caption
// visibility action also mirrors its outcome, never an unrelated caption edit.
enum UpdatePolicy {
    Unchanged,
    EditStrip,
    CaptionOpen(bool),
    HearingPresets(HearingDevicePresets, HearingDevicePresets),
}

impl crate::RuntimeHandle {
    /// Read one safe section, using its defaults only when no row is saved.
    pub async fn settings<S: PublicSection>(&self) -> Result<S, SettingsError> {
        self.read(|services| public_or_default::<S>(&services.core.settings()))
            .await
    }

    /// Read the advanced temperature and its account together under the write gate.
    /// These are saved preferences, not the route used for attached chat images.
    pub async fn vision_preference(&self) -> Result<VisionPreference, SettingsError> {
        self.write(|services| vision_row(&services.core).map(|(_, preference)| preference))
            .await
    }

    /// Set or clear just the Vision temperature, rejecting stale drafts. Never
    /// resave the projected options map: it omits private fields at any depth.
    pub async fn update_vision_temperature(
        &self,
        expected: VisionPreference,
        temperature: Option<f64>,
    ) -> Result<(), SettingsError> {
        let number = temperature
            .map(|n| serde_json::Number::from_f64(n).ok_or(SettingsError::Invalid))
            .transpose()?;
        self.write(move |services| {
            let (mut row, current) = vision_row(&services.core)?;
            if expected != current {
                return Err(SettingsError::Invalid);
            }
            if let Some(number) = number {
                row["activeAdvanced"]["temperature"] = Value::Number(number);
            } else if let Some(options) = row["activeAdvanced"].as_object_mut() {
                options.remove("temperature");
            }
            services
                .core
                .settings()
                .save(VisionSettings::KEY, &row)
                .map_err(|_| SettingsError::Storage)
        })
        .await
    }

    /// Read a saved section without mistaking unsaved defaults for user data.
    pub async fn saved_settings<S: PublicSection>(&self) -> Result<Option<S>, SettingsError> {
        self.read(|services| saved_section::<S>(&services.core.settings()))
            .await
    }

    /// Load general preferences for the shell, separating a malformed optional
    /// section from an unavailable profile. Neither failure writes defaults.
    /// The legacy autostart flag is not desktop state; use [`Self::login_state`].
    pub async fn general_for_display(&self) -> Result<GeneralSettings, SettingsError> {
        self.read(|services| {
            let fields = display_fields::<GeneralSettings>(&services.core.settings())?;
            fields
                .map(decode_section)
                .transpose()
                .map(Option::unwrap_or_default)
                .map_err(|_| SettingsError::Invalid)
        })
        .await
    }

    /// Read the shell palette without making partially recovered values editable.
    pub async fn theme_for_display(&self) -> Result<ThemeRead, SettingsError> {
        self.read(|services| {
            let Some(fields) = display_fields::<ThemeSettings>(&services.core.settings())? else {
                return Ok(ThemeRead::Valid(ThemeSettings::default()));
            };
            let row = Value::Object(fields);
            Ok(match ThemeSettings::deserialize(&row) {
                Ok(theme) => ThemeRead::Valid(theme),
                Err(_) => ThemeRead::Recovered(ThemeSettings::for_display(
                    row.as_object().expect("theme fields are an object"),
                )),
            })
        })
        .await
    }

    /// Recover usable stage controls without granting a save over a malformed row.
    pub async fn strip_for_display(&self) -> Result<ControlStripSettings, SettingsError> {
        self.read(|services| {
            let fields = display_fields::<ControlStripSettings>(&services.core.settings())?;
            fields
                .map(ControlStripSettings::for_display)
                .transpose()
                .map(Option::unwrap_or_default)
                .map_err(|_| SettingsError::Invalid)
        })
        .await
    }

    /// Read the editable strip, admitting only omitted legacy button metadata.
    /// Malformed rows are errors, not the stage's display-only fallback.
    pub async fn control_strip_for_edit(&self) -> Result<ControlStripSettings, SettingsError> {
        self.read(|services| editable_strip(&services.core.settings()))
            .await
    }

    /// Save touched stage controls and, optionally, the desired favorite state
    /// of the active character `(id, included)`. Reject a changed selection or
    /// removed card before committing any part of the draft.
    pub async fn update_control_strip(
        &self,
        favorite: Option<(String, bool)>,
        change: impl FnOnce(&mut ControlStripSettings) + Send + 'static,
    ) -> Result<ControlStripSettings, SettingsError> {
        self.update_checked::<ControlStripSettings>(
            UpdatePolicy::EditStrip,
            move |strip, before, services| {
                if let Some((id, _)) = &favorite {
                    let active = public_or_default::<CardsSettings>(&services.core.settings())?;
                    if id.trim().is_empty() || active.active_card_id != *id {
                        return Err(SettingsError::Invalid);
                    }
                    let exists = services
                        .core
                        .db
                        .with_connection(|db| {
                            Ok(db.query_row(
                                "SELECT EXISTS(SELECT 1 FROM cards WHERE id = ?1)",
                                [id],
                                |row| row.get::<_, bool>(0),
                            )?)
                        })
                        .map_err(|_| SettingsError::Storage)?;
                    if !exists {
                        return Err(SettingsError::Invalid);
                    }
                }
                change(strip);
                let favorites = &mut strip.character_favorites_global;
                if !before["characterFavoritesGlobal"]
                    .as_array()
                    .is_some_and(|old| {
                        old.iter()
                            .map(Value::as_str)
                            .eq(favorites.iter().map(|id| Some(id.as_str())))
                    })
                {
                    return Err(SettingsError::Invalid);
                }
                if let Some((id, included)) = favorite {
                    if !included {
                        favorites.retain(|item| item != &id);
                    } else if !favorites.contains(&id) {
                        let evict = favorites
                            .len()
                            .saturating_sub(CHARACTER_FAVORITES_LIMIT - 1);
                        favorites.drain(..evict);
                        favorites.push(id);
                    }
                }
                Ok(())
            },
        )
        .await
    }

    /// Toggle captions from the stage and atomically update the strip indicator.
    /// Showing a previously undocked caption restores bottom docking; other
    /// placements and independent layout preferences are retained.
    pub async fn set_caption_visibility(
        &self,
        visible: bool,
    ) -> Result<CaptionsSettings, SettingsError> {
        self.update_checked::<CaptionsSettings>(
            UpdatePolicy::CaptionOpen(visible),
            move |captions, _, _| {
                captions.enabled = visible;
                if visible && captions.docking == "none" {
                    captions.docking = "bottom".into();
                }
                Ok(())
            },
        )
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
        self.update_checked(UpdatePolicy::Unchanged, move |section, _, _| {
            change(section);
            Ok(())
        })
        .await
    }

    /// Check the latest projected favorites under the write gate before editing.
    /// Rejecting a stale removal leaves the row, timestamp and subscribers untouched.
    pub async fn update_favorites_checked(
        &self,
        change: impl FnOnce(&mut ModelFavoritesSettings) -> Result<(), SettingsError> + Send + 'static,
    ) -> Result<ModelFavoritesSettings, SettingsError> {
        self.update_checked(UpdatePolicy::Unchanged, move |section, _, _| {
            change(section)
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
        self.update_checked::<SpeechSettings>(UpdatePolicy::Unchanged, move |speech, before, _| {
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
        self.update_hearing_with_presets(
            expected_route,
            Default::default(),
            Default::default(),
            change,
        )
        .await
    }

    /// Save the Listening form atomically. Pass the original device projection
    /// and its edited draft; `change` can edit only non-map fields, using the
    /// same selector guard as [`Self::update_hearing`]. A stale preset, invalid
    /// provider ID or duplicate rejects the whole save before invalidation.
    pub async fn update_hearing_with_presets(
        &self,
        expected_route: Option<(String, String, String)>,
        original: HearingDevicePresets,
        edited: HearingDevicePresets,
        change: impl FnOnce(&mut HearingSettings) + Send + 'static,
    ) -> Result<HearingSettings, SettingsError> {
        self.update_checked::<HearingSettings>(
            UpdatePolicy::HearingPresets(original, edited),
            move |hearing, before, _| {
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
                if before[SPEECH_OPTIONS] != hearing.speech_provider_settings
                    || before[TRANSCRIPTION_OPTIONS] != hearing.transcription_provider_settings
                    || (expected_route.is_none()
                        && (before["activeProvider"] != hearing.active_provider
                            || before["activeModel"] != hearing.active_model
                            || before["activeCustomModel"] != hearing.active_custom_model))
                {
                    return Err(SettingsError::Invalid);
                }
                Ok(())
            },
        )
        .await
    }

    /// Saved voice designs for one provider, with credential-shaped fields removed.
    pub async fn voice_designs(&self, provider: &str) -> Result<Vec<Value>, SettingsError> {
        let provider = voice_design_provider(provider)?.to_owned();
        self.read(move |services| {
            let section = saved_section::<VoiceDesignsSettings>(&services.core.settings())?
                .unwrap_or_default();
            Ok(section.designs.get(&provider).cloned().unwrap_or_default())
        })
        .await
    }

    /// Create or replace one saved voice design under its provider. A record
    /// with the same id keeps its untouched fields, including ones this form
    /// never edits. Returns the saved record without any private fields.
    pub async fn save_voice_design(
        &self,
        provider: &str,
        record: Value,
    ) -> Result<Value, SettingsError> {
        let provider = voice_design_provider(provider)?.to_owned();
        let incoming = record.as_object().ok_or(SettingsError::Invalid)?.clone();
        let id = incoming
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .ok_or(SettingsError::Invalid)?
            .to_owned();
        if incoming
            .get("designPrompt")
            .and_then(Value::as_str)
            .is_none()
        {
            return Err(SettingsError::Invalid);
        }
        self.write(move |services| {
            let store = services.core.settings();
            let mut fields = voice_design_fields(&store)?;
            let designs = voice_design_map(&mut fields)?;
            let list = match designs.get_mut(&provider) {
                Some(Value::Array(list)) => list,
                _ => designs
                    .entry(provider.clone())
                    .or_insert_with(|| Value::Array(Vec::new()))
                    .as_array_mut()
                    .ok_or(SettingsError::Invalid)?,
            };
            let mut saved = incoming.clone();
            if let Some(existing) = list
                .iter_mut()
                .find(|row| row.get("id").and_then(Value::as_str) == Some(id.as_str()))
            {
                let mut merged = existing
                    .as_object()
                    .cloned()
                    .ok_or(SettingsError::Invalid)?;
                merged.extend(incoming);
                saved = merged;
                *existing = Value::Object(saved.clone());
            } else {
                list.push(Value::Object(saved.clone()));
            }
            store
                .save(VoiceDesignsSettings::KEY, &Value::Object(fields))
                .map_err(|_| SettingsError::Storage)?;
            let mut visible = Value::Object(saved);
            scrub_options(&mut visible);
            Ok(visible)
        })
        .await
    }

    /// Delete one saved voice design by exact provider and design id. A row
    /// the provider does not own is not touched, and reports `false`.
    pub async fn delete_voice_design(
        &self,
        provider: &str,
        id: &str,
    ) -> Result<bool, SettingsError> {
        let provider = voice_design_provider(provider)?.to_owned();
        let id = id.trim().to_owned();
        if id.is_empty() {
            return Err(SettingsError::Invalid);
        }
        self.write(move |services| {
            let store = services.core.settings();
            let mut fields = voice_design_fields(&store)?;
            let removed = match voice_design_map(&mut fields)?.get_mut(&provider) {
                Some(Value::Array(list)) => {
                    let before = list.len();
                    list.retain(|row| row.get("id").and_then(Value::as_str) != Some(id.as_str()));
                    list.len() != before
                }
                _ => false,
            };
            if !removed {
                return Ok(false);
            }
            store
                .save(VoiceDesignsSettings::KEY, &Value::Object(fields))
                .map_err(|_| SettingsError::Storage)?;
            Ok(true)
        })
        .await
    }

    async fn update_checked<S: PublicSection>(
        &self,
        policy: UpdatePolicy,
        change: impl FnOnce(&mut S, &Value, &crate::Services) -> Result<(), SettingsError>
            + Send
            + 'static,
    ) -> Result<S, SettingsError> {
        self.write(move |services| {
            let store = services.core.settings();
            let mut section = match policy {
                UpdatePolicy::EditStrip => editable_strip::<S>(&store)?,
                _ => public_or_default::<S>(&store)?,
            };
            let before = serde_json::to_value(&section).map_err(|_| SettingsError::Invalid)?;
            change(&mut section, &before, services)?;
            section.project();
            if !section.valid_for_update() {
                return Err(SettingsError::Invalid);
            }
            let after = serde_json::to_value(&section).map_err(|_| SettingsError::Invalid)?;
            validate_edited_section::<S>(&services.core, &before, &after)?;
            if matches!(policy, UpdatePolicy::EditStrip) {
                if before != after {
                    let saved = strip_edit(&store, &before, after)?;
                    store
                        .save(S::KEY, &saved)
                        .map_err(|_| SettingsError::Storage)?;
                }
                return Ok(section);
            }
            let patch = changed_fields(&before, after, S::KEY == OnboardingSettings::KEY)?;
            let mut changed = !patch.is_empty();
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
            let mut saved =
                merged_section::<S>(&store, Value::Object(patch)).map_err(settings_error)?;
            if let UpdatePolicy::HearingPresets(original, edited) = &policy {
                changed |= original.apply(edited, &mut saved)?;
            }
            let mut result = S::deserialize(&saved).map_err(|_| SettingsError::Invalid)?;
            result.project_authored(&saved);
            result.project();
            match (S::KEY, mirrored, policy) {
                (ChatProviderSettings::KEY, Some(selection), _) => {
                    let mirror =
                        merged_section::<ConsciousnessSettings>(&store, Value::Object(selection))
                            .map_err(settings_error)?;
                    store.save_pair((S::KEY, &saved), (ConsciousnessSettings::KEY, &mirror))
                }
                (ConsciousnessSettings::KEY, Some(selection), _) => {
                    let mirror =
                        merged_section::<ChatProviderSettings>(&store, Value::Object(selection))
                            .map_err(settings_error)?;
                    store.save_pair((S::KEY, &saved), (ChatProviderSettings::KEY, &mirror))
                }
                (CaptionsSettings::KEY, _, UpdatePolicy::CaptionOpen(visible)) => {
                    let current = editable_strip::<ControlStripSettings>(&store)?;
                    if current.caption_open == visible {
                        store.save(S::KEY, &saved)
                    } else {
                        let mut fields =
                            display_fields::<ControlStripSettings>(&store)?.unwrap_or_default();
                        fields.insert("captionOpen".into(), Value::Bool(visible));
                        store.save_pair((S::KEY, &saved), (ControlStripSettings::KEY, &fields))
                    }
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

// SettingsRepo propagates serde failures separately from database failures.
// The shell can isolate malformed optional data, never a failed storage read.
fn display_fields<S: PublicSection>(
    store: &SettingsStore,
) -> Result<Option<Map<String, Value>>, SettingsError> {
    store.load_opt(S::KEY).map_err(|error| {
        if error.is::<serde_json::Error>() {
            SettingsError::Invalid
        } else {
            SettingsError::Storage
        }
    })
}

// Setup may ignore malformed optional display data, never storage failures.
// Keep the normal save path strict and scrub options before handing them out.
pub(crate) fn section_for_setup<S: PublicSection>(
    store: &SettingsStore,
) -> Result<Option<S>, SettingsError> {
    let Some(fields) = display_fields::<S>(store)? else {
        return Ok(None);
    };
    let mut section = decode_section::<S>(fields).map_err(|_| SettingsError::Invalid)?;
    section.project();
    Ok(Some(section))
}

fn editable_strip<S: PublicSection>(store: &SettingsStore) -> Result<S, SettingsError> {
    let mut fields = display_fields::<ControlStripSettings>(store)?.unwrap_or_default();
    ControlStripSettings::complete_button_metadata(&mut fields)
        .map_err(|_| SettingsError::Invalid)?;
    decode_section(fields).map_err(|_| SettingsError::Invalid)
}

fn strip_edit(store: &SettingsStore, before: &Value, after: Value) -> Result<Value, SettingsError> {
    let stored = display_fields::<ControlStripSettings>(store)?.unwrap_or_default();
    let schema = before.as_object().ok_or(SettingsError::Invalid)?;
    let Value::Object(mut saved) = after else {
        return Err(SettingsError::Invalid);
    };
    let buttons_edited = schema.get("buttons") != saved.get("buttons");
    preserve_extensions(&stored, schema, &mut saved, None);
    preserve_button_extensions(&stored, schema, &mut saved, buttons_edited)?;
    Ok(Value::Object(saved))
}

// Serde can accept sequences for structs. Both storage reads and vault restores
// must decode an object before applying the same section-specific field rules.
fn decode_section<S: SettingsSection>(mut fields: Map<String, Value>) -> serde_json::Result<S> {
    if S::KEY == CaptionsSettings::KEY {
        caption_size(&mut fields);
    } else if S::KEY == ChatSettings::KEY {
        chat_preferences::validate_modes(&fields)?;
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

fn voice_design_provider(provider: &str) -> Result<&str, SettingsError> {
    let provider = provider.trim();
    if provider.is_empty()
        || provider.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        || anima_core::providers::is_retired_provider_id(provider)
    {
        return Err(SettingsError::Invalid);
    }
    Ok(provider)
}

// Voice designs are stored opaque. Their row keeps every extension the views
// do not own, so it is edited as raw JSON rather than through a typed section.
fn voice_design_fields(store: &SettingsStore) -> Result<Map<String, Value>, SettingsError> {
    let stored = store
        .load_opt::<Value>(VoiceDesignsSettings::KEY)
        .map_err(|_| SettingsError::Storage)?;
    match stored {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(fields)) => Ok(fields),
        Some(_) => Err(SettingsError::Invalid),
    }
}

fn voice_design_map(
    fields: &mut Map<String, Value>,
) -> Result<&mut Map<String, Value>, SettingsError> {
    if !fields.contains_key("designs") {
        fields.insert("designs".into(), Value::Object(Map::new()));
    }
    fields
        .get_mut("designs")
        .and_then(Value::as_object_mut)
        .ok_or(SettingsError::Invalid)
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
    let fields = if S::KEY == CaptionsSettings::KEY {
        display_fields::<S>(store)?
    } else {
        store
            .load_opt::<Map<String, Value>>(S::KEY)
            .map_err(|_| SettingsError::Storage)?
    };
    fields
        .map(|stored| {
            if S::KEY == OnboardingSettings::KEY {
                let stored = Value::Object(stored);
                let mut section = S::deserialize(&stored).map_err(|_| SettingsError::Storage)?;
                section.project_authored(&stored);
                return Ok(section);
            }
            decode_section::<S>(stored).map_err(|_| {
                if matches!(S::KEY, UserProfileSettings::KEY | CaptionsSettings::KEY) {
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
    if crate::models::ambiguous_number(&stored) {
        return Err(SettingsError::Invalid);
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
            "ttsRate" => value
                .as_f64()
                .is_some_and(crate::onboarding::valid_tts_rate),
            "ttsPitch" => value
                .as_f64()
                .is_some_and(crate::onboarding::valid_tts_pitch),
            "themeHue" => value
                .as_f64()
                .is_some_and(|hue| (0.0..360.0).contains(&hue)),
            "currentStep"
            | "userPrompt"
            | "companionName"
            | "vesselDisplayModelId"
            | "vesselDisplayModelRevision"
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
    let hearing_maps = [SPEECH_OPTIONS, TRANSCRIPTION_OPTIONS];
    let replacing_options =
        S::KEY == HearingSettings::KEY && hearing_maps.iter().any(|key| patch.contains_key(*key));
    if replacing_options && crate::models::ambiguous_number(&stored) {
        return Err(SettingsError::Invalid.into());
    }
    if editing_favorites || replacing_options {
        current.project();
    }
    let stored = stored.as_object().ok_or(SettingsError::Storage)?;
    let schema = serde_json::to_value(current).map_err(|_| SettingsError::Storage)?;
    // Generic callers may initialize public options, but replacing a scrubbed
    // map would silently discard private data. Only the typed preset operation
    // can change device fields inside such a map.
    if replacing_options
        && hearing_maps.into_iter().any(|key| {
            patch.contains_key(key)
                && stored
                    .get(key)
                    .is_some_and(|raw| !raw.is_null() && raw != &schema[key])
        })
    {
        return Err(SettingsError::Invalid.into());
    }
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
        preserve_button_extensions(stored, shape, &mut saved, patch.contains_key("buttons"))?;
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
    // Check the preserved extensions on every row being committed, including
    // either side of a mirrored selection, without blocking read-only consumers.
    if matches!(
        S::KEY,
        GeneralSettings::KEY
            | ThemeSettings::KEY
            | ChatSettings::KEY
            | AudioDeviceSettings::KEY
            | HearingSettings::KEY
            | ChatProviderSettings::KEY
            | ConsciousnessSettings::KEY
            | ModelFavoritesSettings::KEY
    ) && crate::models::ambiguous_number(&saved)
    {
        return Err(SettingsError::Invalid.into());
    }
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

/// Follow the ID when a button moves. Repeated IDs need their label and icon
/// too; if those collide, only an unchanged ordered subgroup has safe owners.
fn preserve_button_extensions(
    stored: &Map<String, Value>,
    schema: &Map<String, Value>,
    saved: &mut Map<String, Value>,
    edited: bool,
) -> Result<(), SettingsError> {
    let (Some(Value::Array(original)), Some(Value::Array(known)), Some(Value::Array(buttons))) = (
        stored.get("buttons"),
        schema.get("buttons"),
        saved.get_mut("buttons"),
    ) else {
        return Ok(());
    };
    if original == known {
        return Ok(());
    }
    if !edited {
        buttons.clone_from(original);
        return Ok(());
    }

    // Count only IDs owning opaque data. Missing optional metadata in a legacy
    // row isn't an extension, and must not prevent ordinary catalog cleanup.
    let mut protected = HashMap::new();
    for (row, shape) in original.iter().zip(known) {
        let fields = row.as_object().ok_or(SettingsError::Invalid)?;
        if fields.keys().any(|key| shape.get(key).is_none()) {
            protected.insert(
                shape["id"].as_str().ok_or(SettingsError::Invalid)?,
                [0usize; 2],
            );
        }
    }
    if protected.is_empty() {
        return Ok(());
    }
    for (side, rows) in [known.as_slice(), buttons.as_slice()]
        .into_iter()
        .enumerate()
    {
        for row in rows {
            if let Some(count) = row["id"].as_str().and_then(|id| protected.get_mut(id)) {
                count[side] += 1;
            }
        }
    }
    type ButtonIdentity<'a> = (&'a str, Option<(&'a str, &'a str)>);
    fn identity<'a>(
        row: &'a Value,
        counts: &HashMap<&str, [usize; 2]>,
    ) -> Option<ButtonIdentity<'a>> {
        let id = row["id"].as_str()?;
        let [old, new] = *counts.get(id)?;
        let detail = if old > 1 || new > 1 {
            Some((row["label"].as_str()?, row["icon"].as_str()?))
        } else {
            None
        };
        Some((id, detail))
    }
    let mut owners = HashMap::<_, (Vec<usize>, usize)>::new();
    for (index, row) in known.iter().enumerate() {
        if let Some(key) = identity(row, &protected) {
            owners.entry(key).or_default().0.push(index);
        }
    }
    let mut matches = Vec::with_capacity(owners.len());
    for (target, button) in buttons.iter().enumerate() {
        let Some(key) = identity(button, &protected) else {
            continue;
        };
        let (sources, used) = owners.get_mut(&key).ok_or(SettingsError::Invalid)?;
        let index = *sources.get(*used).ok_or(SettingsError::Invalid)?;
        if sources.len() > 1 && *button != known[index] {
            return Err(SettingsError::Invalid);
        }
        *used += 1;
        matches.push((index, target));
    }
    if owners
        .values()
        .any(|(sources, used)| *used != 0 && *used != sources.len())
    {
        return Err(SettingsError::Invalid);
    }
    for (source, target) in matches {
        preserve_extensions(
            original[source].as_object().ok_or(SettingsError::Invalid)?,
            known[source].as_object().ok_or(SettingsError::Invalid)?,
            buttons[target]
                .as_object_mut()
                .ok_or(SettingsError::Invalid)?,
            None,
        );
    }
    Ok(())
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
