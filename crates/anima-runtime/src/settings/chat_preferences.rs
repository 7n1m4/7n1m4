// SPDX-License-Identifier: MIT

//! Effective Chat preferences shared by the editor, composer and turn admission.

use super::{display_fields, SettingsError};
use anima_core::settings::{ChatSettings, SettingsSection};
use anima_core::SettingsStore;
use serde::Deserialize;
use serde_json::{Map, Value};

// Serde also accepts externally tagged objects for unit variants. A shortcut
// in this section is a name, never an object that an edit could overwrite.
pub(super) fn validate_modes(fields: &Map<String, Value>) -> serde_json::Result<()> {
    if ["sendMode", "suggestMode"]
        .iter()
        .any(|key| fields.get(*key).is_some_and(|mode| !mode.is_string()))
    {
        return Err(serde::de::Error::custom("expected chat shortcut name"));
    }
    Ok(())
}

fn canonical(mut chat: ChatSettings) -> ChatSettings {
    // The original 30-second default is a migration marker. Only an integer
    // is eligible: validate the entire row before applying this policy.
    if chat.stream_idle_timeout_ms == 30_000 {
        chat.stream_idle_timeout_ms = ChatSettings::default().stream_idle_timeout_ms;
    }
    chat
}

fn chat_row(store: &SettingsStore) -> Result<(ChatSettings, Value), SettingsError> {
    let fields = display_fields::<ChatSettings>(store)?.unwrap_or_default();
    validate_modes(&fields).map_err(|_| SettingsError::Invalid)?;
    let row = Value::Object(fields);
    let chat = ChatSettings::deserialize(&row).map_err(|_| SettingsError::Invalid)?;
    Ok((canonical(chat), row))
}

pub(crate) fn effective_chat(store: &SettingsStore) -> Result<ChatSettings, SettingsError> {
    chat_row(store).map(|(chat, _)| chat)
}

fn apply<T: Eq>(current: &mut T, base: T, draft: T) -> Result<(), SettingsError> {
    if draft != base {
        if *current != base {
            return Err(SettingsError::Invalid);
        }
        *current = draft;
    }
    Ok(())
}

impl crate::RuntimeHandle {
    /// Read effective shortcuts and idle timeout without migrating storage.
    /// Malformed rows are invalid, not a request to replace them with defaults.
    pub async fn chat_preferences(&self) -> Result<ChatSettings, SettingsError> {
        self.read(|services| effective_chat(&services.core.settings()))
            .await
    }

    /// Commit only edits relative to `base`, rejecting competing edits to the
    /// same fields. Explicit Save also commits defaults and the timeout migration.
    pub async fn save_chat_preferences(
        &self,
        base: ChatSettings,
        draft: ChatSettings,
    ) -> Result<ChatSettings, SettingsError> {
        self.write(move |services| {
            let store = services.core.settings();
            let (mut current, mut row) = chat_row(&store)?;
            // Passive reads can use the known fields, but saving this row could
            // round an oversized ID in an opaque extension.
            if crate::models::ambiguous_number(&row) {
                return Err(SettingsError::Invalid);
            }
            apply(&mut current.send_mode, base.send_mode, draft.send_mode)?;
            apply(
                &mut current.suggest_mode,
                base.suggest_mode,
                draft.suggest_mode,
            )?;
            apply(
                &mut current.stream_idle_timeout_ms,
                base.stream_idle_timeout_ms,
                draft.stream_idle_timeout_ms,
            )?;
            let saved = canonical(current);
            let Value::Object(fields) =
                serde_json::to_value(&saved).map_err(|_| SettingsError::Invalid)?
            else {
                return Err(SettingsError::Invalid);
            };
            row.as_object_mut()
                .expect("chat row is an object")
                .extend(fields);
            store
                .save(ChatSettings::KEY, &row)
                .map_err(|_| SettingsError::Storage)?;
            Ok(saved)
        })
        .await
    }
}
