// SPDX-License-Identifier: MIT

//! Typed edits to the existing opaque `settings/speech.voiceProfiles` array.

use super::{
    changed_fields, deep_merge, saved_section, sealed::Sealed, stored_section, SettingsError,
};
use crate::voice::{
    selected_profile, BracketAction, CodeBlockAction, LegacyMode, LinkMode, UstOptions,
};
use crate::{RuntimeError, RuntimeHandle};
use anima_core::settings::{SettingsSection, SpeechSettings, UserProfileSettings};
use anima_core::{AppCore, CoreEvent, SettingsStore};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt;
use tokio::sync::broadcast::{error::TryRecvError, Receiver};
use zeroize::Zeroizing;

const VIRTUAL: &str = "virtual-audio-studio";

/// An opaque ID in the same grammar as a nonempty `UserProfileSettings` voice reference.
pub fn valid_voice_profile_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
}

/// A base provider is a family, optionally pinned to an exact account or `:*`.
/// It cannot resolve recursively through the virtual provider.
pub(crate) fn valid_voice_profile_base(provider: &str, model: &str, voice: &str) -> bool {
    let part = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    let mut parts = provider.split(':');
    let family = parts.next().unwrap_or_default();
    part(family)
        && !matches!(family, VIRTUAL | "speech-noop")
        && crate::engines::speech_family(family)
        && parts
            .next()
            .is_none_or(|instance| instance == "*" || part(instance))
        && parts.next().is_none()
        && !voice.is_empty()
        && voice.trim() == voice
        && !voice.contains(char::is_control)
        && model.trim() == model
        && !model.contains(char::is_control)
}

/// Opaque comparison token for a stored row and its playback selector. This
/// includes hidden options, but never their contents or a printable digest.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct VoiceProfileRevision([u8; 32]);

impl fmt::Debug for VoiceProfileRevision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VoiceProfileRevision")
    }
}

/// An editable projection. Unknown effects and private provider options stay
/// on the storage worker. The ordered replacement rules in `ust` are read-only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoiceProfile {
    /// Stable, case-sensitive ID. Set once when creating the profile.
    pub id: String,
    /// Display label, not the identity of a new selection.
    pub name: String,
    /// Exact provider family and optional account suffix.
    pub base_provider: String,
    /// Model for this profile, or empty for the provider default.
    pub base_model: String,
    /// Voice sent to the base provider, never the virtual ID.
    pub base_voice: String,
    /// Spoken-copy transformation used by both playback and preview.
    pub ust: UstOptions,
    /// Retain the original snapshot when submitting an edit, selection or deletion.
    pub revision: VoiceProfileRevision,
}

/// Profiles and playback identity from a single saved speech section.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoiceProfiles {
    /// Stored order, without provider configuration or opaque effects.
    pub profiles: Vec<VoiceProfile>,
    /// Resolved stable ID, absent for an unmatched or ambiguous selector.
    pub selected_id: Option<String>,
    /// Saved provider, including an account suffix if explicitly set.
    pub active_provider: String,
    /// Saved model selection.
    pub active_model: String,
    /// Original voice selector, retained even when no profile matches.
    pub voice: String,
}

type ProfileSettings = (SpeechSettings, Result<VoiceProfiles, VoiceProfileError>);

/// A single Voice page read awaiting delivery to the editor. Neither the
/// settings worker nor the profile lock is retained while the view is busy.
#[must_use]
pub struct VoiceProfileRead {
    changes: Receiver<CoreEvent>,
    result: Result<ProfileSettings, SettingsError>,
}

impl VoiceProfileRead {
    /// Consume immediately before rendering. `None` means speech changed or
    /// the event cursor lagged; discard even a stale error and read again.
    pub fn into_current(mut self) -> Result<Option<ProfileSettings>, SettingsError> {
        // Bound work on the view thread to the notifications already pending.
        for _ in 0..self.changes.len() {
            match self.changes.try_recv() {
                Ok(CoreEvent::SettingsChanged { key }) if key == SpeechSettings::KEY => {
                    return Ok(None);
                }
                Err(TryRecvError::Lagged(_)) => return Ok(None),
                Err(TryRecvError::Closed) => return Err(RuntimeError::Closed.into()),
                Err(TryRecvError::Empty) => break,
                Ok(_) => {}
            }
        }
        if self.changes.is_closed() {
            return Err(RuntimeError::Closed.into());
        }
        self.result.map(Some)
    }
}

/// Actionable profile failures without stored values, SQL or provider details.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VoiceProfileError {
    /// A required ID was not supplied.
    #[error("Voice profile ID cannot be empty.")]
    EmptyId,
    /// The ID cannot be used as a user-profile reference.
    #[error(
        "Use up to 64 letters A–Z, digits, dots, hyphens or underscores for the voice profile ID."
    )]
    InvalidId,
    /// IDs must resolve uniquely, including in previously saved rows.
    #[error("That voice profile ID is already in use.")]
    DuplicateId,
    /// A rename would break saved references.
    #[error("An existing voice profile ID cannot be changed.")]
    FixedId,
    /// A selection would not identify a concrete synthesis route.
    #[error("Enter a base provider and voice. Use provider:account for a specific account.")]
    InvalidBase,
    /// An editor cannot replace the opaque ordered rule list.
    #[error("Keep the saved replacement rules unchanged when editing this profile.")]
    Rules,
    /// A stored object or one of its supported options has the wrong shape.
    #[error("The saved voice profiles are malformed. Nothing was changed.")]
    Malformed,
    /// A stale snapshot must never address a replacement row or overwrite a newer route.
    #[error("This voice profile changed or was removed. Reload before trying again.")]
    Conflict,
    /// A non-selection action would implicitly change the selected profile.
    #[error("This change would alter the active voice. Choose another voice first.")]
    Selector,
    /// The selected playback target must not be silently redirected or cleared.
    #[error("Choose another voice before removing this profile.")]
    Selected,
    /// Deletion would leave a dangling reference in Your profile.
    #[error("Remove this voice from Your profile before deleting it.")]
    Linked,
    /// An unavailable store or writer did not complete the operation.
    #[error("Voice profiles could not be read or saved. Retry without discarding your edits.")]
    Storage,
}

impl From<RuntimeError> for VoiceProfileError {
    fn from(_: RuntimeError) -> Self {
        Self::Storage
    }
}

fn check_id(id: &str) -> Result<(), VoiceProfileError> {
    if id.trim().is_empty() {
        Err(VoiceProfileError::EmptyId)
    } else if !valid_voice_profile_id(id) {
        Err(VoiceProfileError::InvalidId)
    } else {
        Ok(())
    }
}

// A generic edit may carry old profiles through unchanged. Only a new route
// grants authority to a provider, including when a profile is not selected yet.
pub(super) fn guard_base_changes(
    core: &AppCore,
    before: &Value,
    after: &Value,
) -> Result<(), SettingsError> {
    fn base(row: &Value) -> Option<(Option<&str>, &str)> {
        Some((
            row.get("id").and_then(Value::as_str),
            row.get("baseProvider")?.as_str()?,
        ))
    }
    let previous: HashSet<_> = before["voiceProfiles"]
        .as_array()
        .ok_or(SettingsError::Invalid)?
        .iter()
        .filter_map(base)
        .collect();
    for (id, provider) in after["voiceProfiles"]
        .as_array()
        .ok_or(SettingsError::Invalid)?
        .iter()
        .filter_map(base)
    {
        if !previous.contains(&(id, provider)) {
            super::validate_provider_selection(core, provider)?;
        }
    }
    Ok(())
}

// A generic settings edit can still write legacy direct-provider options,
// including rows that predate stable IDs. It must not discard hidden options
// or turn a profile removal into an implicit selection of a different row.
pub(super) fn guard_replacement(
    store: &SettingsStore,
    original: &Value,
    saved: &Value,
) -> Result<(), SettingsError> {
    let mut before = SpeechSettings::deserialize(original).map_err(|_| SettingsError::Storage)?;
    before.project();
    if original["voiceProfiles"].as_array() != Some(&before.voice_profiles) {
        return Err(SettingsError::Invalid);
    }
    let after = SpeechSettings::deserialize(saved).map_err(|_| SettingsError::Invalid)?;
    let mut ids = HashSet::with_capacity(after.voice_profiles.len());
    for row in &after.voice_profiles {
        match row.get("id") {
            Some(Value::String(id)) if valid_voice_profile_id(id) && ids.insert(id.as_str()) => {}
            None if row.get("baseProvider").is_some_and(Value::is_string)
                && row.get("baseVoice").is_some_and(Value::is_string) => {}
            _ => return Err(SettingsError::Invalid),
        }
    }
    if before.active_provider == after.active_provider
        && before.voice == after.voice
        && selected_profile(&before).and_then(|row| row.get("id"))
            != selected_profile(&after).and_then(|row| row.get("id"))
    {
        return Err(SettingsError::Invalid);
    }
    let mut removed = before
        .voice_profiles
        .iter()
        .filter_map(|row| row.get("id")?.as_str())
        .filter(|id| !ids.contains(id))
        .peekable();
    if removed.peek().is_some()
        && saved_section::<UserProfileSettings>(store)?
            .is_some_and(|user| removed.any(|id| id == user.voice_profile_id))
    {
        return Err(SettingsError::Invalid);
    }
    Ok(())
}

fn bracket(action: BracketAction) -> &'static str {
    match action {
        BracketAction::Mute => "mute",
        BracketAction::Flatten => "flatten",
        BracketAction::PassThrough => "passThrough",
        BracketAction::Ignore => "ignore",
        BracketAction::Token => "token",
    }
}

// Only scalar options belong to the editor. In particular, never rebuild
// customReplacements from the bounded subset understood by the speech engine.
fn ust_fields(ust: &UstOptions) -> Value {
    let code = match ust.code_blocks {
        CodeBlockAction::Mute => "mute",
        CodeBlockAction::PassThrough => "passThrough",
        CodeBlockAction::Ignore => "ignore",
    };
    let links = match ust.links {
        LinkMode::ExtractText => "extract_text",
        LinkMode::Mute => "mute",
        LinkMode::Raw => "raw",
    };
    let mode = ust.legacy_mode.map(|mode| match mode {
        LegacyMode::Mute => "mute",
        LegacyMode::Flatten => "flatten",
        LegacyMode::Custom => "custom",
    });
    json!({
        "enabled": ust.enabled,
        "asterisks": ust.asterisks.map(bracket),
        "squareBrackets": ust.square_brackets.map(bracket),
        "parentheses": ust.parentheses.map(bracket),
        "angleBrackets": ust.angle_brackets.map(bracket),
        "customBracketEnabled": ust.custom_bracket_enabled,
        "customBracketStart": ust.custom_bracket_start,
        "customBracketEnd": ust.custom_bracket_end,
        "customBracketAction": bracket(ust.custom_bracket_action),
        "codeBlocks": code,
        "stripHtml": ust.strip_html,
        "preserveMarkdownLinks": links,
        "normalizeBlockPauses": ust.normalize_block_pauses,
        "preserveMathOperators": ust.preserve_math_operators,
        "stripEmojis": ust.strip_emojis,
        "stripSymbols": ust.strip_symbols,
        "tildeReplacement": ust.tilde_replacement,
        "mode": mode,
        "customStripChars": ust.legacy_custom_strip_chars,
    })
}

impl VoiceProfile {
    fn read(row: &Value, speech: &SpeechSettings) -> Result<Self, VoiceProfileError> {
        let fields = row.as_object().ok_or(VoiceProfileError::Malformed)?;
        let text = |key: &str| match fields.get(key) {
            None => Ok(String::new()),
            Some(Value::String(value)) => Ok(value.clone()),
            _ => Err(VoiceProfileError::Malformed),
        };
        let id = text("id")?;
        check_id(&id)?;
        let ust = UstOptions::from_profile(row);
        if let Some(raw) = fields.get("ust") {
            let options = raw.as_object().ok_or(VoiceProfileError::Malformed)?;
            // Playback accepts legacy omissions and ignores malformed options.
            // Editing must not silently turn a bad value into a saved default.
            let known = ust_fields(&ust);
            if options
                .iter()
                .any(|(key, value)| known.get(key).is_some_and(|decoded| decoded != value))
                || options
                    .get("customReplacements")
                    .is_some_and(|v| !v.is_array())
                || options
                    .get("stripCodeBlocks")
                    .is_some_and(|v| !v.is_boolean())
            {
                return Err(VoiceProfileError::Malformed);
            }
        }
        let bytes = Zeroizing::new(
            serde_json::to_vec(&(
                row,
                &speech.active_provider,
                &speech.active_model,
                &speech.voice,
            ))
            .map_err(|_| VoiceProfileError::Malformed)?,
        );
        Ok(Self {
            id,
            name: text("name")?,
            base_provider: text("baseProvider")?,
            base_model: text("baseModel")?,
            base_voice: text("baseVoice")?,
            ust,
            revision: VoiceProfileRevision(Sha256::digest(bytes.as_slice()).into()),
        })
    }

    fn check_route(&self, core: &AppCore) -> Result<(), VoiceProfileError> {
        check_id(&self.id)?;
        if !valid_voice_profile_base(&self.base_provider, &self.base_model, &self.base_voice) {
            return Err(VoiceProfileError::InvalidBase);
        }
        super::validate_provider_selection(core, &self.base_provider).map_err(|error| match error {
            SettingsError::Invalid => VoiceProfileError::InvalidBase,
            SettingsError::Storage | SettingsError::Runtime(_) => VoiceProfileError::Storage,
        })
    }

    fn fields(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "baseProvider": self.base_provider,
            "baseModel": self.base_model,
            "baseVoice": self.base_voice,
            "ust": ust_fields(&self.ust),
        })
    }
}

impl VoiceProfiles {
    fn read(speech: &SpeechSettings) -> Result<Self, VoiceProfileError> {
        let mut ids = HashSet::with_capacity(speech.voice_profiles.len());
        let mut profiles = Vec::with_capacity(speech.voice_profiles.len());
        for row in &speech.voice_profiles {
            let profile = VoiceProfile::read(row, speech)?;
            if !ids.insert(row["id"].as_str().ok_or(VoiceProfileError::Malformed)?) {
                return Err(VoiceProfileError::DuplicateId);
            }
            profiles.push(profile);
        }
        Ok(Self {
            profiles,
            selected_id: selected_profile(speech)
                .and_then(|row| row.get("id")?.as_str())
                .map(str::to_owned),
            active_provider: speech.active_provider.clone(),
            active_model: speech.active_model.clone(),
            voice: speech.voice.clone(),
        })
    }

    fn target(&self, expected: &VoiceProfile) -> Result<usize, VoiceProfileError> {
        self.profiles
            .iter()
            .position(|row| row == expected)
            .ok_or(VoiceProfileError::Conflict)
    }
}

impl RuntimeHandle {
    /// Read the saved voice profiles without probing accounts or choosing a fallback.
    pub async fn voice_profiles(&self) -> Result<VoiceProfiles, VoiceProfileError> {
        self.read(|services| {
            let speech = stored_section::<SpeechSettings>(&services.core.settings())
                .map_err(|_| VoiceProfileError::Storage)?
                .unwrap_or_default();
            VoiceProfiles::read(&speech)
        })
        .await
    }

    /// Read the Voice page from one section. A malformed profile does not
    /// disguise an otherwise readable speech setting as unset or uneditable.
    pub async fn voice_profile_settings(&self) -> Result<VoiceProfileRead, SettingsError> {
        self.read(|services| {
            // Subscribe on the worker, not when the first invalidation queues
            // the task. Earlier commits are included in this read. The core
            // publishes synchronously; playback revocation can happen later.
            let changes = services.core.subscribe();
            let result = stored_section::<SpeechSettings>(&services.core.settings()).map(|saved| {
                let mut speech = saved.unwrap_or_default();
                let profiles = VoiceProfiles::read(&speech);
                if profiles.is_ok() {
                    speech.project();
                } else {
                    // A malformed row can itself be arbitrary text. Return the
                    // explicit profile error, not that payload, to the editor.
                    speech.voice_profiles.clear();
                }
                (speech, profiles)
            });
            Ok(VoiceProfileRead { changes, result })
        })
        .await
    }

    /// Append a new profile. Never overwrite an existing ID or select a
    /// matching but previously unresolved virtual voice as a side effect.
    pub async fn create_voice_profile(
        &self,
        profile: VoiceProfile,
    ) -> Result<VoiceProfiles, VoiceProfileError> {
        if !profile.ust.custom_replacements.is_empty() {
            return Err(VoiceProfileError::Rules);
        }
        self.change_voice_profiles(move |core, current, speech| {
            profile.check_route(core)?;
            if current.profiles.iter().any(|row| row.id == profile.id) {
                return Err(VoiceProfileError::DuplicateId);
            }
            speech.voice_profiles.push(profile.fields());
            Ok(())
        })
        .await
    }

    /// Edit only the exact row originally loaded. Its ID, private fields,
    /// unknown options and untouched legacy spellings survive the write.
    pub async fn edit_voice_profile(
        &self,
        expected: VoiceProfile,
        profile: VoiceProfile,
    ) -> Result<VoiceProfiles, VoiceProfileError> {
        if profile.id != expected.id {
            return Err(VoiceProfileError::FixedId);
        }
        if profile.ust.custom_replacements != expected.ust.custom_replacements {
            return Err(VoiceProfileError::Rules);
        }
        self.change_voice_profiles(move |core, current, speech| {
            let index = current.target(&expected)?;
            profile.check_route(core)?;
            let row = speech.voice_profiles[index]
                .as_object_mut()
                .ok_or(VoiceProfileError::Malformed)?;
            let mut before = expected.fields();
            if !row.contains_key("ust") && expected.ust != profile.ust {
                // The playback defaults for an absent UST block differ from a
                // present block with no tilde policy. Seed all options on first edit.
                before
                    .as_object_mut()
                    .ok_or(VoiceProfileError::Malformed)?
                    .remove("ust");
            }
            let patch = changed_fields(&before, profile.fields(), true)
                .map_err(|_| VoiceProfileError::Malformed)?;
            deep_merge(row, &patch);
            if current.active_provider.trim() == VIRTUAL
                && current.selected_id.as_ref() == Some(&expected.id)
            {
                // A legacy name may be changed or later collide with an ID.
                speech.voice = expected.id;
                if expected.base_model != profile.base_model {
                    speech.active_model = profile.base_model;
                }
            }
            Ok(())
        })
        .await
    }

    /// Select one exact saved profile for playback, not a profile with a
    /// matching label. This neither unmutes speech nor starts synthesis.
    pub async fn select_voice_profile(
        &self,
        expected: VoiceProfile,
    ) -> Result<VoiceProfiles, VoiceProfileError> {
        self.change_voice_profiles(move |core, current, speech| {
            current.target(&expected)?;
            expected.check_route(core)?;
            speech.active_provider = VIRTUAL.into();
            speech.active_model = expected.base_model;
            speech.voice = expected.id;
            Ok(())
        })
        .await
    }

    /// Remove a confirmed, unchanged profile only while neither playback nor
    /// the saved user profile refers to it. Never rewrite either reference.
    pub async fn delete_voice_profile(
        &self,
        expected: VoiceProfile,
    ) -> Result<VoiceProfiles, VoiceProfileError> {
        self.change_voice_profiles(move |core, current, speech| {
            let index = current.target(&expected)?;
            if current.selected_id.as_ref() == Some(&expected.id) {
                return Err(VoiceProfileError::Selected);
            }
            if saved_section::<UserProfileSettings>(&core.settings())
                .map_err(|_| VoiceProfileError::Storage)?
                .is_some_and(|user| user.voice_profile_id == expected.id)
            {
                return Err(VoiceProfileError::Linked);
            }
            speech.voice_profiles.remove(index);
            Ok(())
        })
        .await
    }

    // As with ordinary settings writes, compare and commit on the shared
    // writer. Only this closure sees the unprojected array; replacing it from
    // the public SpeechSettings projection would discard private options.
    async fn change_voice_profiles(
        &self,
        change: impl FnOnce(&AppCore, &VoiceProfiles, &mut SpeechSettings) -> Result<(), VoiceProfileError>
            + Send
            + 'static,
    ) -> Result<VoiceProfiles, VoiceProfileError> {
        self.write(move |services| {
            let store = services.core.settings();
            let mut stored = Value::Object(
                store
                    .load_opt::<Map<String, Value>>(SpeechSettings::KEY)
                    .map_err(|_| VoiceProfileError::Storage)?
                    .unwrap_or_default(),
            );
            let mut speech =
                SpeechSettings::deserialize(&stored).map_err(|_| VoiceProfileError::Malformed)?;
            let current = VoiceProfiles::read(&speech)?;
            change(&services.core, &current, &mut speech)?;
            let updated = VoiceProfiles::read(&speech)?;
            if updated == current {
                return Ok(current);
            }
            // Unchanged selectors may not drift to a different ID, including
            // when a new ID shadows a legacy name or resolves an ambiguity.
            if current.active_provider == updated.active_provider
                && current.voice == updated.voice
                && current.selected_id != updated.selected_id
                && (current.active_provider.trim() == VIRTUAL
                    || current.profiles.iter().any(|row| {
                        row.base_provider == current.active_provider
                            && row.base_voice == current.voice
                    }))
            {
                return Err(VoiceProfileError::Selector);
            }
            if current.active_provider != updated.active_provider {
                stored["activeProvider"] = Value::String(speech.active_provider);
            }
            if current.active_model != updated.active_model {
                stored["activeModel"] = Value::String(speech.active_model);
            }
            if current.voice != updated.voice {
                stored["voice"] = Value::String(speech.voice);
            }
            stored["voiceProfiles"] = Value::Array(speech.voice_profiles);
            store
                .save(SpeechSettings::KEY, &stored)
                .map_err(|_| VoiceProfileError::Storage)?;
            services.voice.invalidate_settings(SpeechSettings::KEY);
            Ok(updated)
        })
        .await
    }
}
