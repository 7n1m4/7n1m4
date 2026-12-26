// SPDX-License-Identifier: MIT

//! Profile-local provider instances, write-only credentials and explicit routing.

use std::fmt::Write as _;

use anima_core::providers::{
    clean_instance_infix, merge_config_preserving_secrets, merge_config_rotating_secrets,
    strip_secret_config_keys, MCP_SECRET_MASK,
};
use anima_core::settings::{
    ChatProviderSettings, ConsciousnessSettings, HearingSettings, SettingsSection, SpeechSettings,
};
use anima_core::AppCore;
use anima_llm::{LlmProviderKind, ProviderConfig, ProviderRegistry};
use anima_store::{ProviderKind, StoredProvider};
use anima_types::{ProviderInfo, ProviderValidationHash, ProviderValidationState};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{AppEvent, RuntimeError, RuntimeHandle};

const VALIDATION_KEY: &str = "settings/provider-validation";

/// A local provider edit. Credentials are accepted only as write-only input.
///
/// `None`, blank input and `********` keep the stored key. A nonblank, unmasked
/// `api_key` explicitly creates or rotates that instance's key. This type is
/// deliberately neither printable nor cloneable.
#[derive(Default)]
pub struct ProviderEdit {
    /// Provider family identifier.
    pub id: String,
    /// Exact instance within the family; empty or `*` addresses the default.
    pub instance_id: String,
    /// Human-readable instance label.
    pub label: String,
    /// Default model for this instance.
    pub model: String,
    /// Optional endpoint edit; `None` keeps it and an empty string clears it.
    pub base_url: Option<String>,
    /// Explicit write-only key creation or rotation; masks never rotate a key.
    pub api_key: Option<String>,
    /// Whether this instance may receive new turns.
    pub enabled: bool,
    /// Whether to make this the family's only primary instance.
    pub primary: bool,
}

/// Credential presence and a still-applicable, secret-free validation result.
///
/// Absence of `validation` means this configuration has no reusable validation;
/// saving a key does not fabricate a successful provider probe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderValidation {
    /// Whether this exact stored instance contains a nonblank API key.
    pub has_credentials: bool,
    /// Recorded metadata only when its fingerprint matches the whole config.
    pub validation: Option<ProviderValidationState>,
}

/// Provider operation failure, with no request values or credentials attached.
#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    /// The owning runtime is closed or its worker failed.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    /// The provider or instance identity is invalid.
    #[error("Invalid provider identity")]
    InvalidIdentity,
    /// Stored configuration or validation metadata cannot be used safely.
    #[error("Provider configuration is unavailable")]
    InvalidConfiguration,
    /// The profile database could not complete the operation.
    #[error("Provider storage is unavailable")]
    Storage,
}

impl From<anyhow::Error> for ProviderError {
    fn from(_: anyhow::Error) -> Self {
        Self::Storage
    }
}

impl RuntimeHandle {
    /// List public instance metadata, recursively excluding credential fields.
    pub async fn providers(&self) -> Result<Vec<ProviderInfo>, ProviderError> {
        self.read(|services| {
            Ok(services
                .core
                .provider_repo()
                .list()?
                .into_iter()
                .map(provider_info)
                .collect())
        })
        .await
    }

    /// Save one instance; an unmasked key is an explicit write-only rotation.
    pub async fn save_provider(&self, mut edit: ProviderEdit) -> Result<(), ProviderError> {
        self.write(move |services| {
            let id = family_id(&edit.id)?;
            let instance_id = stored_instance(id, &edit.instance_id);
            let repo = services.core.provider_repo();
            let existing = repo.get_instance(id, &instance_id)?;
            let kind = existing
                .as_ref()
                .map(|row| row.kind)
                .unwrap_or_else(|| provider_kind(id));
            let stored = existing
                .map(|row| row.config)
                .unwrap_or_else(|| Value::Object(Map::new()));
            let stored = stored
                .as_object()
                .ok_or(ProviderError::InvalidConfiguration)?;
            let mut incoming = stored.clone();
            incoming.insert("model".into(), Value::String(edit.model));
            if let Some(base_url) = edit.base_url {
                incoming.remove("base_url");
                incoming.remove("baseUrl");
                if !base_url.trim().is_empty() {
                    incoming.insert("base_url".into(), Value::String(base_url));
                }
            }
            let rotation = edit.api_key.take().filter(|key| {
                let key = key.trim();
                !key.is_empty() && key != MCP_SECRET_MASK
            });
            let has_stored_key = stored.contains_key("api_key") || stored.contains_key("apiKey");
            let rotate_existing = rotation.is_some() && has_stored_key;
            if let Some(key) = rotation {
                incoming.remove("api_key");
                incoming.remove("apiKey");
                incoming.insert("api_key".into(), Value::String(key));
            }
            let config = if rotate_existing {
                merge_config_rotating_secrets(stored, &incoming)
            } else {
                merge_config_preserving_secrets(stored, &incoming)
            };
            repo.upsert_instance(&StoredProvider {
                id: id.to_owned(),
                kind,
                config,
                enabled: edit.enabled,
                updated_at: 0,
                instance_id: instance_id.clone(),
                label: edit.label,
                is_primary: edit.primary,
            })?;
            let primary = if edit.primary {
                repo.set_primary(id, &instance_id)
            } else {
                Ok(())
            };
            // The row changed even if promoting it failed. Revoke prior media before returning.
            services.voice.invalidate_provider(id);
            primary?;
            services.publish(AppEvent::Core(anima_core::CoreEvent::ProvidersChanged));
            Ok(())
        })
        .await
    }

    /// Delete only the addressed instance, without promoting a sibling.
    /// Pin bare selections, including virtual profiles' base providers, in the
    /// deletion transaction so reopening cannot silently switch accounts.
    pub async fn delete_provider(
        &self,
        id: &str,
        instance_id: &str,
    ) -> Result<bool, ProviderError> {
        let id = family_id(id)?.to_owned();
        let instance_id = stored_instance(&id, instance_id);
        self.write(move |services| {
            let repo = services.core.provider_repo();
            let Some(row) = repo.get_instance(&id, &instance_id)? else {
                return Ok(false);
            };
            let store = services.core.settings();
            let mut pins = Vec::new();
            if row.is_primary || (instance_id.is_empty() && repo.get(&id)?.is_some_and(|r| r.instance_id.is_empty())) {
                // A bare family must not authorize its surviving sibling after deletion.
                let pinned = validation_identity(&id, &instance_id);
                let mut pin = |key: &'static str, mut section: Map<String, Value>, active: bool| -> Result<(), ProviderError> {
                    if active {
                        section.insert("activeProvider".into(), Value::String(pinned.clone()));
                    }
                    let json = serde_json::to_string(&section).map_err(|_| ProviderError::InvalidConfiguration)?;
                    pins.push((key, json));
                    Ok(())
                };
                let chat = settings_object(&store, ChatProviderSettings::KEY)?;
                if chat.get("activeProvider").and_then(Value::as_str).is_some_and(|active| active.trim() == id) {
                    pin(ChatProviderSettings::KEY, chat, true)?;
                    pin(ConsciousnessSettings::KEY, settings_object(&store, ConsciousnessSettings::KEY)?, true)?;
                }
                for key in [SpeechSettings::KEY, HearingSettings::KEY] {
                    let mut section = settings_object(&store, key)?;
                    let active = section.get("activeProvider").and_then(Value::as_str).unwrap_or("").trim();
                    // An empty hearing selection resolves to the local Whisper family.
                    let selected = active == id || (key == HearingSettings::KEY && active.is_empty() && id == "whisper-local");
                    let mut pinned_base = false;
                    if key == SpeechSettings::KEY {
                        if let Some(profiles) = section.get_mut("voiceProfiles").and_then(Value::as_array_mut) {
                            for profile in profiles {
                                if let Some(Value::String(base)) = profile.get_mut("baseProvider") {
                                    if base.trim() == id {
                                        base.clone_from(&pinned);
                                        pinned_base = true;
                                    }
                                }
                            }
                        }
                    }
                    if selected || pinned_base {
                        pin(key, section, selected)?;
                    }
                }
            }
            let deleted = if pins.is_empty() {
                repo.delete_instance(&id, &instance_id)?
            } else {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_| ProviderError::Storage)?.as_millis() as i64;
                services.core.db.with_connection(|connection| {
                    let tx = connection.unchecked_transaction()?;
                    let count = tx.execute(
                        "DELETE FROM providers WHERE id = ?1 AND instance_id = ?2",
                        rusqlite::params![id, instance_id],
                    )?;
                    if count == 0 { return Ok(false); }
                    for (key, json) in &pins {
                        let affected = tx.execute(
                            "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
                             WHERE excluded.updated_at >= settings.updated_at",
                            rusqlite::params![key, json, now],
                        )?;
                        anyhow::ensure!(affected == 1, "provider selection could not be pinned");
                    }
                    tx.commit()?;
                    Ok(true)
                })?
            };
            if deleted {
                services.voice.invalidate_provider(&id);
                for (key, _) in pins { store.notify_changed(key); }
                // An explicitly injected client must not resurrect a deleted
                // stored default when its old selection becomes stale.
                let mut providers = services
                    .core
                    .providers
                    .lock()
                    .map_err(|_| RuntimeError::Worker)?;
                if instance_id.is_empty() {
                    providers.remove(&id);
                }
                providers.remove(&validation_identity(&id, &instance_id));
                drop(providers);
                services.publish(AppEvent::Core(anima_core::CoreEvent::ProvidersChanged));
            }
            Ok(deleted)
        })
        .await
    }

    /// Persist an explicit provider/model selection and its consciousness twin.
    ///
    /// Only enabled chat accounts or explicit injected clients can be chosen.
    /// A named primary is pinned to its exact identity, and this selection
    /// supersedes any older custom consciousness model.
    pub async fn select_provider(&self, id: &str, model: &str) -> Result<(), ProviderError> {
        let id = id.trim().to_owned();
        let model = model.trim().to_owned();
        self.write(move |services| {
            let selected = if id.is_empty() {
                String::new()
            } else {
                let (_, row) =
                    chat_target(&services.core, &id)?.ok_or(ProviderError::InvalidConfiguration)?;
                match row {
                    Some(row) if id.contains(':') || !row.instance_id.is_empty() => {
                        validation_identity(&row.id, &row.instance_id)
                    }
                    _ => id,
                }
            };
            let store = services.core.settings();
            let mut chat = settings_object(&store, ChatProviderSettings::KEY)?;
            let mut consciousness = settings_object(&store, ConsciousnessSettings::KEY)?;
            // Explicit Use for chat supersedes a previous consciousness override.
            consciousness.insert("activeCustomModel".into(), Value::String(String::new()));
            for section in [&mut chat, &mut consciousness] {
                section.insert("activeProvider".into(), Value::String(selected.clone()));
                section.insert("activeModel".into(), Value::String(model.clone()));
            }
            store.save_pair(
                (ChatProviderSettings::KEY, &chat),
                (ConsciousnessSettings::KEY, &consciousness),
            )?;
            Ok(())
        })
        .await
    }

    /// Read key presence and applicable validation, never stored key values.
    ///
    /// This does not contact a provider, infer a successful validation from a
    /// stored key, or reuse validation from another instance/configuration.
    pub async fn provider_validation(
        &self,
        id: &str,
        instance_id: &str,
    ) -> Result<ProviderValidation, ProviderError> {
        let id = family_id(id)?.to_owned();
        let instance_id = stored_instance(&id, instance_id);
        self.read(move |services| {
            let Some(row) = services
                .core
                .provider_repo()
                .get_instance(&id, &instance_id)?
            else {
                return Ok(ProviderValidation {
                    has_credentials: false,
                    validation: None,
                });
            };
            let config = row
                .config
                .as_object()
                .ok_or(ProviderError::InvalidConfiguration)?;
            let has_credentials = config
                .get("api_key")
                .or_else(|| config.get("apiKey"))
                .and_then(Value::as_str)
                .is_some_and(|key| !key.trim().is_empty() && key.trim() != MCP_SECRET_MASK);
            let states = settings_object(&services.core.settings(), VALIDATION_KEY)?;
            let key = validation_identity(&id, &instance_id);
            let validation = states
                .get(&key)
                .and_then(|value| ProviderValidationState::deserialize(value).ok())
                .filter(|state| state.hash == config_hash(&row.config))
                .map(|mut state| {
                    // The map key, not an untrusted inner instanceId, owns this slot.
                    state.instance_id = key;
                    state
                });
            Ok(ProviderValidation {
                has_credentials,
                validation,
            })
        })
        .await
    }
}

fn family_id(id: &str) -> Result<&str, ProviderError> {
    let id = id.trim();
    if id.is_empty() || id.contains(':') {
        Err(ProviderError::InvalidIdentity)
    } else {
        Ok(id)
    }
}

fn stored_instance(id: &str, instance: &str) -> String {
    let instance = clean_instance_infix(id, Some(instance));
    if instance == "*" {
        String::new()
    } else {
        instance
    }
}

pub(crate) fn validation_identity(id: &str, instance: &str) -> String {
    format!("{id}:{}", if instance.is_empty() { "*" } else { instance })
}

fn settings_object(
    store: &anima_core::SettingsStore,
    key: &str,
) -> Result<Map<String, Value>, ProviderError> {
    match store.load_opt::<Value>(key)? {
        None => Ok(Map::new()),
        Some(Value::Object(object)) => Ok(object),
        Some(_) => Err(ProviderError::InvalidConfiguration),
    }
}

/// Resolve the selected account before selecting an adapter. A bare family only
/// addresses its primary/default, not the repository's newest named fallback.
pub(crate) fn chat_target(
    core: &AppCore,
    selected: &str,
) -> Result<Option<(String, Option<StoredProvider>)>, ProviderError> {
    let repo = core.provider_repo();
    let row = if let Some((family, instance)) = selected.split_once(':') {
        let family = family_id(family)?;
        let Some(row) = repo.get_instance(family, &stored_instance(family, instance))? else {
            return Ok(None);
        };
        row
    } else {
        let family = family_id(selected)?;
        match repo.get(family)? {
            Some(row) if row.is_primary || row.instance_id.is_empty() => row,
            Some(_) => return Ok(None),
            None => {
                let clients = core.providers.lock().map_err(|_| RuntimeError::Worker)?;
                return Ok(clients
                    .contains_key(family)
                    .then(|| (family.to_owned(), None)));
            }
        }
    };
    if !row.enabled {
        return Ok(None);
    }
    let Some(adapter) = crate::provider_tools::chat_adapter(&row) else {
        return Ok(None);
    };
    let clients = core.providers.lock().map_err(|_| RuntimeError::Worker)?;
    let dispatch = if clients.is_empty() {
        adapter.to_owned()
    } else {
        let exact = validation_identity(&row.id, &row.instance_id);
        if clients.contains_key(&exact) {
            exact
        } else if clients.contains_key(&row.id) {
            row.id.clone()
        } else if clients.contains_key(adapter) {
            // A custom account must never inherit another account's injected client.
            return Ok(None);
        } else {
            adapter.to_owned()
        }
    };
    Ok(Some((dispatch, Some(row))))
}

fn provider_kind(id: &str) -> ProviderKind {
    match ProviderRegistry::new()
        .get(id)
        .map(|definition| definition.kind)
    {
        Some(LlmProviderKind::Anthropic) => ProviderKind::Anthropic,
        Some(LlmProviderKind::GoogleGemini) => ProviderKind::GoogleGemini,
        Some(LlmProviderKind::AwsBedrock) => ProviderKind::AwsBedrock,
        Some(LlmProviderKind::LocalServer) => ProviderKind::LocalServer,
        _ => ProviderKind::OpenAiCompatible,
    }
}

fn sanitize_endpoint(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(scheme_end) = trimmed.find("://") else {
        return trimmed.to_owned();
    };
    let rest = &trimmed[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let tail = &rest[authority_end..];
    let clean_authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let clean_tail = tail.split_once(['?', '#']).map_or(tail, |(path, _)| path);
    format!("{}://{clean_authority}{clean_tail}", &trimmed[..scheme_end])
}

fn sanitize_config_urls(value: &mut Value) {
    if let Value::Object(map) = value {
        for (key, entry) in map.iter_mut() {
            if matches!(key.as_str(), "base_url" | "baseUrl" | "url" | "endpoint") {
                if let Value::String(text) = entry {
                    *text = sanitize_endpoint(text);
                }
            } else {
                sanitize_config_urls(entry);
            }
        }
    } else if let Value::Array(items) = value {
        for item in items {
            sanitize_config_urls(item);
        }
    }
}

fn provider_info(row: StoredProvider) -> ProviderInfo {
    let mut config = if row.config.is_object() {
        strip_secret_config_keys(&row.config)
    } else {
        Value::Object(Map::new())
    };
    sanitize_config_urls(&mut config);
    let model = config
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let base_url = config
        .get("base_url")
        .or_else(|| config.get("baseUrl"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let kind = match row.kind {
        ProviderKind::OpenAiCompatible => "open-ai-compatible",
        ProviderKind::Anthropic => "anthropic",
        ProviderKind::GoogleGemini => "google-gemini",
        ProviderKind::AwsBedrock => "aws-bedrock",
        ProviderKind::LocalServer => "local-server",
    }
    .to_owned();
    ProviderInfo {
        id: row.id,
        kind,
        model,
        base_url,
        enabled: row.enabled,
        updated_at: row.updated_at,
        instance_id: (!row.instance_id.is_empty()).then_some(row.instance_id),
        label: (!row.label.is_empty()).then_some(row.label),
        is_primary: row.is_primary,
        config,
    }
}

/// Resolve a deliberately selected stored instance or explicitly injected client.
///
/// This internal service boundary requires an `AppCore`, which views do not own.
/// The configuration stays within runtime/inference code. Ambient credentials,
/// first-enabled rows, unrelated clients and default models are never consulted.
/// Invalid stored configuration returns a value-free error rather than entering
/// the legacy resolver's logged empty-config fallback.
pub fn selection(core: &AppCore) -> anyhow::Result<Option<(String, ProviderConfig, String)>> {
    let selected = crate::settings::selection(&core.settings())?;
    let id = selected.active_provider.trim();
    if id.is_empty() {
        return Ok(None);
    }
    let Some((dispatch, row)) = chat_target(core, id)? else {
        return Ok(None);
    };
    let config: ProviderConfig = match row {
        Some(row) => serde::Deserialize::deserialize(row.config)
            .map_err(|_| anyhow::anyhow!("Provider configuration is unavailable"))?,
        None => ProviderConfig::default(),
    };
    let model = if selected.active_model.trim().is_empty() {
        config.model.as_deref().unwrap_or("").trim()
    } else {
        selected.active_model.trim()
    };
    if model.is_empty() {
        return Ok(None);
    }
    let model = model.to_owned();
    Ok(Some((dispatch, config, model)))
}

/// Fingerprint a whole provider configuration without serializing credentials.
///
/// This retains the persisted validation cache's canonical `sha256-v1` encoding;
/// object key order is irrelevant, while types, boundaries and every field count.
pub fn config_hash(config: &Value) -> ProviderValidationHash {
    fn hash_value(value: &Value, hasher: &mut Sha256) {
        match value {
            Value::Null => hasher.update([0]),
            Value::Bool(value) => {
                hasher.update([1]);
                hasher.update([u8::from(*value)]);
            }
            Value::Number(value) => {
                hasher.update([2]);
                let text = Zeroizing::new(value.to_string());
                hasher.update((text.len() as u64).to_le_bytes());
                hasher.update(text.as_bytes());
            }
            Value::String(value) => {
                hasher.update([3]);
                hasher.update((value.len() as u64).to_le_bytes());
                hasher.update(value.as_bytes());
            }
            Value::Array(values) => {
                hasher.update([4]);
                hasher.update((values.len() as u64).to_le_bytes());
                for value in values {
                    hash_value(value, hasher);
                }
            }
            Value::Object(values) => {
                hasher.update([5]);
                let mut keys: Vec<_> = values.keys().collect();
                keys.sort_unstable();
                hasher.update((keys.len() as u64).to_le_bytes());
                for key in keys {
                    hasher.update((key.len() as u64).to_le_bytes());
                    hasher.update(key.as_bytes());
                    hash_value(&values[key], hasher);
                }
            }
        }
    }
    let mut hasher = Sha256::new();
    hash_value(config, &mut hasher);
    let digest = hasher.finalize();
    let mut value = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut value, "{byte:02x}").expect("formatting a digest into a string");
    }
    ProviderValidationHash {
        algorithm: "sha256-v1".into(),
        value,
    }
}
