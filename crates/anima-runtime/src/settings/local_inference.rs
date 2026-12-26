// SPDX-License-Identifier: MIT

//! Local model defaults and the distinct, explicit choice of a saved chat account.

use std::path::Path;

use anima_core::settings::{
    ChatProviderSettings, ConsciousnessSettings, LocalLlmSettings, SettingsSection,
};
use anima_core::{AppCore, SettingsStore};
use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{display_fields, SettingsError};
use crate::{models::ambiguous_number, providers, RuntimeHandle};

/// Build support, not a claim that a model is installed or ready to run.
pub const LOCAL_LLM_AVAILABLE: bool = cfg!(feature = "local-llm");

/// Check syntax only. Saving a path never probes a file or loads a model.
pub fn valid_model_path(text: &str) -> bool {
    if !single_line(text) {
        return false;
    }
    let text = text.trim();
    let path = Path::new(text);
    text.is_empty()
        || (path.is_absolute()
            && !text.starts_with("//")
            && !text.starts_with(r"\\")
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf")))
}

fn single_line(text: &str) -> bool {
    !text
        .chars()
        .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
}

fn local_row(store: &SettingsStore) -> Result<(Value, LocalLlmSettings), SettingsError> {
    let fields = store
        .load_opt::<Map<String, Value>>(LocalLlmSettings::KEY)
        .map_err(|_| SettingsError::Storage)?
        .unwrap_or_default();
    let row = Value::Object(fields);
    let options = LocalLlmSettings::deserialize(&row).map_err(|_| SettingsError::Invalid)?;
    if !valid_model_path(&options.model_path) {
        return Err(SettingsError::Invalid);
    }
    Ok((row, options))
}

/// The displayed selection, bound to both saved rows and eligible accounts.
/// No provider credentials or unknown settings options leave the worker.
#[derive(Clone, PartialEq)]
pub struct ChatChoice {
    /// The chat route and optional custom model used in preference to the model ID.
    pub selection: ConsciousnessSettings,
    revision: [u8; 32],
}

fn choice(
    core: &AppCore,
    chat: &Value,
    consciousness: &Value,
) -> Result<ChatChoice, SettingsError> {
    let route = ChatProviderSettings::deserialize(chat).map_err(|_| SettingsError::Invalid)?;
    let mut selection =
        ConsciousnessSettings::deserialize(consciousness).map_err(|_| SettingsError::Invalid)?;
    // A user may type a *different* account. Bind the eligible set too: an
    // old draft must not silently follow a replaced account or primary.
    let mut accounts = core
        .provider_repo()
        .list()
        .map_err(|_| SettingsError::Storage)?
        .into_iter()
        .filter(|row| row.enabled && crate::provider_tools::chat_adapter(row).is_some())
        .map(|row| {
            (
                row.id,
                row.instance_id,
                row.kind,
                row.is_primary,
                row.updated_at,
                providers::config_hash(&row.config).value,
            )
        })
        .collect::<Vec<_>>();
    accounts.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let bytes = Zeroizing::new(
        serde_json::to_vec(&(&route, &selection, accounts)).map_err(|_| SettingsError::Invalid)?,
    );
    // Match dispatch even when an imported consciousness row has no chat twin.
    selection.active_provider = route.active_provider;
    selection.active_model = route.active_model;
    Ok(ChatChoice {
        selection,
        revision: Sha256::digest(bytes.as_slice()).into(),
    })
}

fn choice_rows(core: &AppCore) -> Result<(Value, Value, ChatChoice), SettingsError> {
    let store = core.settings();
    let chat = Value::Object(display_fields::<ChatProviderSettings>(&store)?.unwrap_or_default());
    let consciousness =
        Value::Object(display_fields::<ConsciousnessSettings>(&store)?.unwrap_or_default());
    let current = choice(core, &chat, &consciousness)?;
    Ok((chat, consciousness, current))
}

impl RuntimeHandle {
    /// Load the saved GGUF preferences without requiring a compiled inference engine.
    pub async fn local_inference(&self) -> Result<LocalLlmSettings, SettingsError> {
        self.read(|services| local_row(&services.core.settings()).map(|(_, options)| options))
            .await
    }

    /// Save only the model defaults. This never enables or selects a provider.
    pub async fn update_local_inference(
        &self,
        expected: LocalLlmSettings,
        mut next: LocalLlmSettings,
    ) -> Result<(), SettingsError> {
        if !valid_model_path(&next.model_path) || !next.temperature.is_finite() {
            return Err(SettingsError::Invalid);
        }
        self.write(move |services| {
            let store = services.core.settings();
            let (mut row, current) = local_row(&store)?;
            // An opaque integer can round during re-encoding, even on a different edit.
            if current != expected || ambiguous_number(&row) {
                return Err(SettingsError::Invalid);
            }
            if next.model_path != next.model_path.trim() {
                next.model_path = next.model_path.trim().to_owned();
            }
            let Value::Object(fields) =
                serde_json::to_value(next).map_err(|_| SettingsError::Invalid)?
            else {
                return Err(SettingsError::Invalid);
            };
            row.as_object_mut()
                .expect("local settings object")
                .extend(fields);
            store
                .save(LocalLlmSettings::KEY, &row)
                .map_err(|_| SettingsError::Storage)
        })
        .await
    }

    /// Load chat selection separately, even when the GGUF row is unreadable.
    pub async fn chat_choice(&self) -> Result<ChatChoice, SettingsError> {
        self.read(|services| choice_rows(&services.core).map(|(_, _, current)| current))
            .await
    }

    /// Choose an enabled, saved chat account. Recheck under the provider writer,
    /// pin a named primary, and atomically mirror both selectors with the override.
    pub async fn update_chat_choice(
        &self,
        expected: ChatChoice,
        next: ConsciousnessSettings,
    ) -> Result<(), SettingsError> {
        self.write(move |services| {
            let core = &services.core;
            let (mut chat, mut consciousness, current) = choice_rows(core)?;
            if current != expected
                || ambiguous_number(&chat)
                || ambiguous_number(&consciousness)
                || !single_line(&next.active_provider)
                || !single_line(&next.active_model)
                || !single_line(&next.active_custom_model)
            {
                return Err(SettingsError::Invalid);
            }
            let id = next.active_provider.trim();
            let model = next.active_model.trim();
            let custom = next.active_custom_model.trim();
            let Some((_, Some(account))) =
                providers::chat_target(core, id).map_err(|_| SettingsError::Invalid)?
            else {
                return Err(SettingsError::Invalid);
            };
            let exact = providers::validation_identity(&account.id, &account.instance_id);
            if (id != account.id && id != exact)
                || (model.is_empty()
                    && custom.is_empty()
                    && account.config["model"]
                        .as_str()
                        .is_none_or(|s| s.trim().is_empty()))
            {
                return Err(SettingsError::Invalid);
            }
            let selected = if account.instance_id.is_empty() {
                id
            } else {
                &exact
            };
            for row in [&mut chat, &mut consciousness] {
                row["activeProvider"] = Value::String(selected.to_owned());
                row["activeModel"] = Value::String(model.to_owned());
            }
            consciousness["activeCustomModel"] = Value::String(custom.to_owned());
            core.settings()
                .save_pair(
                    (ChatProviderSettings::KEY, &chat),
                    (ConsciousnessSettings::KEY, &consciousness),
                )
                .map_err(|_| SettingsError::Storage)
        })
        .await
    }
}
