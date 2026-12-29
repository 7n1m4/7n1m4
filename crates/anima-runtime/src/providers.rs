// SPDX-License-Identifier: MIT

//! Profile-local provider instances, write-only credentials and explicit routing.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use anima_core::providers::{
    clean_instance_infix, is_retired_provider_id, is_supported_provider,
    merge_config_preserving_secrets, merge_config_rotating_secrets, strip_secret_config_keys,
    DeleteError, MCP_SECRET_MASK,
};
use anima_core::settings::{ChatProviderSettings, ConsciousnessSettings, SettingsSection};
use anima_core::AppCore;
use anima_llm::{ChatProvider, LlmProviderKind, ProviderConfig, ProviderRegistry};
use anima_store::{ProviderKind, ProviderRepo, StoredProvider};
use anima_types::{ProviderInfo, ProviderValidationHash, ProviderValidationState};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::provider_tools::Secrets;
use crate::{AppEvent, RuntimeError, RuntimeHandle, Services};

const VALIDATION_KEY: &str = "settings/provider-validation";

/// Public accounts and family lookup constraints from the same profile snapshot.
#[derive(Default)]
pub struct ProviderListing {
    /// Supported saved accounts, including those the user has disabled.
    pub accounts: Vec<ProviderInfo>,
    /// A hidden primary prevents a bare family from selecting its visible default.
    /// The explicit `family:*` selector still addresses that default.
    pub blocked_families: HashSet<String>,
}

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

// A new draft must still be absent; an existing draft must still name the
// revision that populated it. Check inside the same writer as the mutation.
enum AccountGuard {
    Any,
    Current(Option<i64>),
}

impl AccountGuard {
    fn check(self, current: Option<&StoredProvider>) -> Result<(), ProviderError> {
        if let Self::Current(expected) = self {
            if current.map(|row| row.updated_at) != expected {
                return Err(ProviderError::InvalidConfiguration);
            }
        }
        Ok(())
    }
}

fn require_lossless(object: &Map<String, Value>) -> Result<(), ProviderError> {
    if object.values().any(crate::models::ambiguous_number) {
        return Err(ProviderError::InvalidConfiguration);
    }
    Ok(())
}

impl RuntimeHandle {
    /// List public instance metadata, recursively excluding credential fields.
    pub async fn providers(&self) -> Result<Vec<ProviderInfo>, ProviderError> {
        Ok(self.provider_listing().await?.accounts)
    }

    /// Read accounts for a picker that also resolves saved family selections.
    pub async fn provider_listing(&self) -> Result<ProviderListing, ProviderError> {
        self.read(|services| {
            let mut listing = ProviderListing::default();
            for row in services.core.provider_repo().list()? {
                if is_supported_provider(&row) {
                    listing.accounts.push(provider_info(row)?);
                } else if row.is_primary && !is_retired_provider_id(&row.id) {
                    listing.blocked_families.insert(row.id);
                }
            }
            // Never expose an identity known only through an excluded account.
            listing.blocked_families.retain(|id| {
                listing
                    .accounts
                    .iter()
                    .any(|row| row.id == *id && row.instance_id.is_none())
            });
            Ok(listing)
        })
        .await
    }

    /// Save one instance; an unmasked key is an explicit write-only rotation.
    pub async fn save_provider(&self, edit: ProviderEdit) -> Result<(), ProviderError> {
        self.save_account(edit, AccountGuard::Any).await
    }

    /// Save a draft only if its account revision still matches. `None` creates
    /// a new account and cannot overwrite a concurrently created one.
    pub async fn save_provider_if_current(
        &self,
        edit: ProviderEdit,
        expected: Option<i64>,
    ) -> Result<(), ProviderError> {
        self.save_account(edit, AccountGuard::Current(expected))
            .await
    }

    async fn save_account(
        &self,
        mut edit: ProviderEdit,
        guard: AccountGuard,
    ) -> Result<(), ProviderError> {
        self.write(move |services| {
            let id = family_id(&edit.id)?;
            if is_retired_provider_id(id) {
                return Err(ProviderError::InvalidConfiguration);
            }
            let instance_id = stored_instance(id, &edit.instance_id);
            let repo = services.core.provider_repo();
            let existing = repo.get_instance(id, &instance_id)?;
            guard.check(existing.as_ref())?;
            // A primary save also demotes another row. Never edit a retired row
            // indirectly or silently redirect a saved bare family to its sibling.
            if existing
                .as_ref()
                .is_some_and(|row| !is_supported_provider(row))
                || (edit.primary
                    && selected_account(&repo, id)?.is_some_and(|row| !is_supported_provider(&row)))
            {
                return Err(ProviderError::InvalidConfiguration);
            }
            let observed = existing.as_ref().map(|row| row.updated_at);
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
            require_lossless(stored)?;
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
            let row = StoredProvider {
                id: id.to_owned(),
                kind,
                config,
                enabled: edit.enabled,
                updated_at: 0,
                instance_id,
                label: edit.label,
                is_primary: edit.primary,
            };
            check_public_fields(&row, &Secrets::from_config(&row.config))?;
            let clock = &services.provider_tools.account_clock;
            let stamp =
                repo.save_instance_if_unchanged(&row, observed, clock.load(Ordering::Relaxed))?;
            clock.store(stamp, Ordering::Relaxed);
            services.voice.invalidate_provider(id);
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
        let id = family_id(id)?;
        self.delete_account(id.to_owned(), stored_instance(id, instance_id), None)
            .await
    }

    /// Delete only the account revision for which removal was confirmed.
    /// Pass the exact stored suffix (empty for the default), never a selector.
    pub async fn delete_provider_if_current(
        &self,
        id: &str,
        instance_id: &str,
        expected: i64,
    ) -> Result<bool, ProviderError> {
        self.delete_account(id.to_owned(), instance_id.to_owned(), Some(expected))
            .await
    }

    async fn delete_account(
        &self,
        id: String,
        instance_id: String,
        expected: Option<i64>,
    ) -> Result<bool, ProviderError> {
        self.write(move |services| {
            let Some(receipt) = anima_core::providers::delete_provider(
                &services.core,
                &id,
                Some(&instance_id),
                expected,
            )
            .map_err(|error| match error {
                DeleteError::InvalidConfiguration => ProviderError::InvalidConfiguration,
                DeleteError::Storage => ProviderError::Storage,
            })?
            else {
                return Ok(false);
            };

            // A same-millisecond recreation cannot inherit the review of a
            // deleted account. All invalidations follow the committed pins.
            services
                .provider_tools
                .account_clock
                .fetch_max(receipt.max_deleted_at, Ordering::Relaxed);
            services.voice.invalidate_provider(&id);
            let store = services.core.settings();
            for key in receipt.changed_keys {
                store.notify_changed(key);
            }
            let mut providers = services
                .core
                .providers
                .lock()
                .map_err(|_| RuntimeError::Worker)?;
            for suffix in receipt.deleted_instances {
                if suffix.is_empty() {
                    providers.remove(&id);
                }
                providers.remove(&validation_identity(&id, &suffix));
            }
            drop(providers);
            services.publish(AppEvent::Core(anima_core::CoreEvent::ProvidersChanged));
            Ok(true)
        })
        .await
    }

    /// Persist an explicit provider/model selection and its consciousness twin.
    ///
    /// Only enabled chat accounts or explicit injected clients can be chosen.
    /// A named primary is pinned to its exact identity, and this selection
    /// supersedes any older custom consciousness model.
    pub async fn select_provider(&self, id: &str, model: &str) -> Result<(), ProviderError> {
        self.select_account(id, model, AccountGuard::Any).await
    }

    /// Select the saved account only while it still matches the reviewed revision.
    /// This operation always addresses one account: a bare id denotes the default.
    pub async fn select_provider_if_current(
        &self,
        id: &str,
        model: &str,
        expected: i64,
    ) -> Result<(), ProviderError> {
        self.select_account(id, model, AccountGuard::Current(Some(expected)))
            .await
    }

    async fn select_account(
        &self,
        id: &str,
        model: &str,
        guard: AccountGuard,
    ) -> Result<(), ProviderError> {
        let id = id.trim();
        let id = if matches!(guard, AccountGuard::Current(_)) && !id.is_empty() && !id.contains(':')
        {
            validation_identity(id, "")
        } else {
            id.to_owned()
        };
        let model = model.trim().to_owned();
        self.write(move |services| {
            let selected = if id.is_empty() {
                guard.check(None)?;
                String::new()
            } else {
                let (_, row) =
                    chat_target(&services.core, &id)?.ok_or(ProviderError::InvalidConfiguration)?;
                guard.check(row.as_ref())?;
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
            require_lossless(&chat)?;
            require_lossless(&consciousness)?;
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
        self.inspect_account(id, instance_id, AccountGuard::Any)
            .await
    }

    /// Read credential presence and validation for the reviewed revision only.
    pub async fn provider_validation_if_current(
        &self,
        id: &str,
        instance_id: &str,
        expected: i64,
    ) -> Result<ProviderValidation, ProviderError> {
        self.inspect_account(id, instance_id, AccountGuard::Current(Some(expected)))
            .await
    }

    async fn inspect_account(
        &self,
        id: &str,
        instance_id: &str,
        guard: AccountGuard,
    ) -> Result<ProviderValidation, ProviderError> {
        let id = family_id(id)?.to_owned();
        let instance_id = stored_instance(&id, instance_id);
        self.read(move |services| {
            let row = services
                .core
                .provider_repo()
                .get_instance(&id, &instance_id)?;
            guard.check(row.as_ref())?;
            let Some(row) = row else {
                return Ok(ProviderValidation {
                    has_credentials: false,
                    validation: None,
                });
            };
            if !is_supported_provider(&row) || !row.config.is_object() {
                return Err(ProviderError::InvalidConfiguration);
            }
            let (has_credentials, eligible) = crate::provider_tools::credential_status(&row);
            let states = settings_object(&services.core.settings(), VALIDATION_KEY)?;
            let key = validation_identity(&id, &instance_id);
            let validation = states
                .get(&key)
                .and_then(|value| ProviderValidationState::deserialize(value).ok())
                .filter(|state| !(state.validated && state.validation_bypassed))
                .filter(|state| eligible || !(state.validated || state.validation_bypassed))
                .filter(|_| !crate::models::ambiguous_number(&row.config))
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

// A bare client may serve as a family adapter on a named-only profile, but
// never lends a stored default account's authority to one of its siblings.
fn resolve_client<T>(
    core: &AppCore,
    row: &StoredProvider,
    adapter: Option<&str>,
    project: impl FnOnce(&str, &Arc<dyn ChatProvider>) -> T,
) -> Result<Option<T>, ProviderError> {
    let clients = core.providers.lock().map_err(|_| RuntimeError::Worker)?;
    if clients.is_empty() {
        return Ok(None);
    }
    let exact = validation_identity(&row.id, &row.instance_id);
    if let Some(client) = clients.get(&exact) {
        return Ok(Some(project(&exact, client)));
    }
    let collision = adapter.is_some_and(|id| clients.contains_key(id));
    if let Some(client) = clients.get(&row.id) {
        if row.instance_id.is_empty() {
            return Ok(Some(project(&row.id, client)));
        }
        if !clients.contains_key(&validation_identity(&row.id, "")) {
            let candidate = project(&row.id, client);
            drop(clients);
            if core.provider_repo().get_instance(&row.id, "")?.is_none() {
                return Ok(Some(candidate));
            }
        }
    }
    if collision {
        // Dispatch by adapter id would reuse another account's injected client.
        return Err(ProviderError::InvalidConfiguration);
    }
    Ok(None)
}

pub(crate) fn injected_client(
    services: &Services,
    row: &StoredProvider,
) -> Result<Option<Arc<dyn ChatProvider>>, ProviderError> {
    resolve_client(&services.core, row, None, |_, client| Arc::clone(client))
}

/// Resolve the raw account first, before filtering by kind, modality or enabled
/// state. Callers must not replace an ineligible primary with a surviving sibling.
pub(crate) fn selected_account(
    repo: &ProviderRepo,
    selected: &str,
) -> Result<Option<StoredProvider>, ProviderError> {
    if let Some((family, instance)) = selected.split_once(':') {
        // An explicitly stored selection must already be canonical. Normalizing a
        // malformed alias here would silently choose an account the UI rejects.
        let normalized = stored_instance(family, instance);
        let suffix = if normalized.is_empty() {
            "*"
        } else {
            &normalized
        };
        if family_id(family)? != family || instance != suffix {
            return Ok(None);
        }
        return Ok(repo.get_instance(family, &normalized)?);
    }
    Ok(repo
        .get(family_id(selected)?)?
        .filter(|row| row.is_primary || row.instance_id.is_empty()))
}

/// Resolve the selected account before selecting an adapter. A bare family only
/// addresses its primary/default, not the repository's newest named fallback.
pub(crate) fn chat_target(
    core: &AppCore,
    selected: &str,
) -> Result<Option<(String, Option<StoredProvider>)>, ProviderError> {
    if is_retired_provider_id(selected) {
        return Ok(None);
    }
    let repo = core.provider_repo();
    let Some(row) = selected_account(&repo, selected)? else {
        // Only an explicitly registered family with no stored accounts at all
        // can be used without a saved row. A named-only family is not absent.
        if selected.contains(':')
            || !core
                .providers
                .lock()
                .map_err(|_| RuntimeError::Worker)?
                .contains_key(selected)
            || repo.get(selected)?.is_some()
            || !crate::provider_tools::chat_eligible_identity(selected, provider_kind(selected))
        {
            return Ok(None);
        }
        return Ok(Some((selected.to_owned(), None)));
    };
    if !row.enabled {
        return Ok(None);
    }
    let Some(adapter) = crate::provider_tools::chat_adapter(&row) else {
        return Ok(None);
    };
    let dispatch = match resolve_client(core, &row, Some(adapter), |key, _| key.to_owned()) {
        Ok(Some(key)) => key,
        Ok(None) => adapter.to_owned(),
        Err(ProviderError::InvalidConfiguration) => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(Some((dispatch, Some(row))))
}

fn provider_kind(id: &str) -> ProviderKind {
    match ProviderRegistry::new()
        .get(id)
        .map(|definition| definition.kind)
    {
        Some(LlmProviderKind::LocalServer) => ProviderKind::LocalServer,
        Some(LlmProviderKind::OpenAiCompatible) | None => ProviderKind::OpenAiCompatible,
    }
}

fn sanitize_endpoint(raw: &str) -> String {
    let trimmed = raw.trim();
    let endpoint = trimmed
        .split_once(['?', '#'])
        .map_or(trimmed, |(url, _)| url);
    let prefix = endpoint.find("://").map_or_else(
        || if endpoint.starts_with("//") { 2 } else { 0 },
        |index| index + 3,
    );
    let (scheme, rest) = endpoint.split_at(prefix);
    let authority = rest.split('/').next().unwrap_or_default();
    if let Some(at) = authority.rfind('@') {
        format!("{scheme}{}", &rest[at + 1..])
    } else {
        endpoint.to_owned()
    }
}

fn sanitize_config(value: &mut Value, secrets: &Secrets<'_>) {
    match value {
        Value::Object(map) => map.retain(|key, entry| {
            if secrets.contains_in_metadata(key) {
                return false;
            }
            if matches!(key.as_str(), "base_url" | "baseUrl" | "url" | "endpoint") {
                if let Value::String(text) = entry {
                    *text = sanitize_endpoint(text);
                }
            }
            sanitize_config(entry, secrets);
            true
        }),
        Value::Array(items) => {
            for item in items {
                sanitize_config(item, secrets);
            }
        }
        Value::String(text) if secrets.contains_in_metadata(text) => *value = Value::Null,
        _ => {}
    }
}

// Identity, label and model are editable. Never send a secret or a scrubbed
// substitute to the editor where it could later overwrite the original.
fn check_public_fields(row: &StoredProvider, secrets: &Secrets<'_>) -> Result<(), ProviderError> {
    if [&row.id, &row.instance_id, &row.label]
        .into_iter()
        .any(|field| secrets.contains_in_metadata(field))
        || row
            .config
            .get("model")
            .and_then(Value::as_str)
            .is_some_and(|model| secrets.contains_in_metadata(model))
    {
        return Err(ProviderError::InvalidConfiguration);
    }
    Ok(())
}

fn provider_info(row: StoredProvider) -> Result<ProviderInfo, ProviderError> {
    let secrets = Secrets::from_config(&row.config);
    check_public_fields(&row, &secrets)?;
    let mut config = if row.config.is_object() {
        strip_secret_config_keys(&row.config)
    } else {
        Value::Object(Map::new())
    };
    sanitize_config(&mut config, &secrets);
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
        ProviderKind::LocalServer => "local-server",
        _ => return Err(ProviderError::InvalidConfiguration),
    }
    .to_owned();
    Ok(ProviderInfo {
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
    })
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
