// SPDX-License-Identifier: MIT

//! Explicit provider discovery, validation and honest native-engine lifecycle.
//!
//! Catalogue reads never construct or contact a provider. Credentials remain in
//! the profile and provider adapters; public values and errors have no raw
//! configuration, endpoint errors or credential-bearing fields.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicI64;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anima_core::providers::{
    clean_instance_infix, is_retired_provider_id, is_secret_config_key, is_supported_provider,
    is_supported_provider_identity, MCP_SECRET_MASK,
};
use anima_llm::{ProviderConfig, ProviderDef, ProviderRegistry};
use anima_speech::{TtsProviderDef, TtsProviderKind};
use anima_store::{ProviderKind, SettingsRepo, StoredProvider};
use anima_types::{ProviderInfo, ProviderValidationHash, ProviderValidationState};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use zeroize::Zeroizing;

use crate::models::ambiguous_number;
use crate::providers::{config_hash, injected_client, selected_account, validation_identity};
use crate::{AppEvent, RuntimeError, RuntimeHandle, Services};

const VALIDATION_KEY: &str = "settings/provider-validation";
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(30);
const CATALOG: &str = include_str!("../../anima-core/assets/free-ai-catalog-baseline.json");

/// Profile-owned sequencing only; constructing it performs no I/O or probes.
#[derive(Default)]
pub(crate) struct ProviderTools {
    /// Floor for account revisions, including accounts deleted during this session.
    pub(crate) account_clock: AtomicI64,
    attempts: Mutex<BTreeMap<String, u64>>,
}

impl ProviderTools {
    fn advance(&self, key: &str) -> Result<u64, ProviderToolsError> {
        let mut attempts = self.attempts.lock().map_err(|_| RuntimeError::Worker)?;
        let generation = attempts.entry(key.to_owned()).or_default();
        *generation += 1;
        Ok(*generation)
    }

    fn current(&self, key: &str, generation: u64) -> Result<bool, ProviderToolsError> {
        Ok(self
            .attempts
            .lock()
            .map_err(|_| RuntimeError::Worker)?
            .get(key)
            == Some(&generation))
    }
}

/// Provider tools failure, deliberately without third-party error text.
#[derive(Debug, thiserror::Error)]
pub enum ProviderToolsError {
    /// Runtime admission or a worker failed.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    /// No registered definition or saved custom provider exists.
    #[error("This provider is not available")]
    UnknownProvider,
    /// The exact saved account does not exist.
    #[error("Save this provider account first")]
    MissingAccount,
    /// The selected account has been disabled.
    #[error("Enable this provider account before checking it, discovering models or preparing its engine")]
    Disabled,
    /// Identity or stored data is not a usable provider configuration.
    #[error("Provider configuration is unavailable")]
    InvalidConfiguration,
    /// Discovery failed or returned unsafe metadata.
    #[error("Model discovery failed; check the provider settings and try again")]
    DiscoveryFailed,
    /// This adapter does not expose the requested action.
    #[error("This action is unavailable for this provider")]
    Unavailable,
    /// Account changed while its provider request was in flight.
    #[error("The provider account changed; try again")]
    ConfigurationChanged,
    /// A newer explicit validation owns the result.
    #[error("A newer validation has replaced this request")]
    Superseded,
    /// Profile persistence failed.
    #[error("Provider storage is unavailable")]
    Storage,
    /// Approved local assets could not prepare an inference client.
    #[error("The local engine could not be prepared; check its model settings")]
    EngineFailed,
    /// The bundled curated catalogue could not be decoded.
    #[error("The provider catalogue is unavailable")]
    CatalogUnavailable,
}

impl From<anyhow::Error> for ProviderToolsError {
    fn from(_: anyhow::Error) -> Self {
        Self::Storage
    }
}

/// Which application capability owns a provider definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ProviderCategory {
    /// Text conversation.
    Chat,
    /// Speech synthesis.
    Speech,
    /// Speech recognition.
    Transcription,
}

/// Build-time adapter availability, not a network-health claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Availability {
    /// A real adapter is compiled in; credentials/assets may still be needed.
    Supported,
    /// This build omits the adapter's optional native feature.
    FeatureDisabled,
    /// No usable adapter exists on this host.
    Unavailable,
}

/// Actual operations offered by the compiled adapter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderCapabilities {
    /// Conversation inference is implemented.
    pub chat: bool,
    /// Streaming is implemented.
    pub streaming: bool,
    /// Conversation tool calls are supported.
    pub tools: bool,
    /// Explicit model discovery is implemented.
    pub models: bool,
    /// Audible speech synthesis is implemented.
    pub speech: bool,
    /// Speech recognition is implemented.
    pub transcription: bool,
    /// An actual retained native client can be prepared/released.
    pub lifecycle: bool,
    /// Whether this build can use the adapter at all.
    pub availability: Availability,
}

/// Field descriptions only, never field values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CredentialField {
    /// Configuration key understood by the adapter.
    pub key: String,
    /// Human-readable field label.
    pub label: String,
    /// Values are write-only credentials.
    pub secret: bool,
    /// The field is required by the adapter.
    pub required: bool,
}

/// One live registry definition, not a saved provider account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderDefinition {
    /// Canonical registry identifier.
    pub id: String,
    /// Human-readable provider name.
    pub label: String,
    /// Conversation, synthesis or recognition.
    pub category: ProviderCategory,
    /// Public static endpoint default, never a saved endpoint.
    pub base_url: Option<String>,
    /// Form metadata; no stored values are included.
    pub credentials: Vec<CredentialField>,
    /// Available operations in this build.
    pub capabilities: ProviderCapabilities,
}

/// Safe, typed metadata for one exact saved account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderAccount {
    /// Saved provider family identifier.
    pub id: String,
    /// Exact stored instance; an empty value is the default account.
    pub instance_id: String,
    /// User-visible account label.
    pub label: String,
    /// Whether the account is enabled for new requests.
    pub enabled: bool,
    /// Whether it is explicitly the family's primary account.
    pub primary: bool,
    /// Saved model, when configured.
    pub model: Option<String>,
}

/// Public discovery metadata; provider configuration never crosses this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderModel {
    /// Model identifier accepted by the provider.
    pub id: String,
    /// Public owner supplied by the provider.
    pub owned_by: Option<String>,
}

/// Controlled validation feedback, without external errors or submitted values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, thiserror::Error)]
pub enum ValidationFailure {
    /// Required credentials are not present.
    #[error("Missing required credentials")]
    MissingCredentials,
    /// The addressed account has not been saved.
    #[error("Save this provider account first")]
    MissingAccount,
    /// The adapter is not usable in this build.
    #[error("This provider is unavailable in this build")]
    Unavailable,
    /// The provider rejected discovery or could not be reached.
    #[error("Validation failed; check the provider settings and try again")]
    ProbeFailed,
    /// Explicit validation bypass was revoked.
    #[error("This provider has not been validated")]
    NotValidated,
    /// A required non-secret configuration field is missing or malformed.
    #[error("Check the provider configuration")]
    InvalidConfiguration,
}

/// The result of validating one exact configuration snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ValidationResult {
    /// Whether this snapshot is configured, including a permitted bypass.
    pub valid: bool,
    /// Whether a credential is present; a keyless adapter may not require one.
    pub has_credentials: bool,
    /// Whether unchanged stored validation was reused without a probe.
    pub cached: bool,
    /// Whether configuration validation actually succeeded without bypass.
    pub validated: bool,
    /// Whether validation was deliberately skipped, not proven successful.
    pub bypassed: bool,
    /// Safe, actionable failure category.
    pub reason: Option<ValidationFailure>,
}

/// Honest lifecycle state of a compiled provider adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum EngineState {
    /// An outbound provider has no in-process engine to load.
    Remote,
    /// A native inference client has not been retained.
    Unloaded,
    /// A real client is retained; model initialization remains lazy inference.
    Prepared,
    /// An optional native feature is absent from this build.
    FeatureDisabled,
    /// No usable native adapter or standalone loader exists.
    Unavailable,
}

/// Actual lifecycle observation or action outcome, never fabricated model load.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EngineStatus {
    /// Requested provider identifier, retaining an exact saved alias spelling.
    pub provider_id: String,
    /// Addressed saved instance.
    pub instance_id: String,
    /// Current actual client state.
    pub state: EngineState,
    /// This disposal call removed a retained inference client.
    pub disposed: bool,
}

/// A voice's supported language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VoiceLanguage {
    /// Language code.
    pub code: String,
    /// Human-readable language name.
    pub title: String,
}

/// A known voice; availability is reported separately from metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderVoice {
    /// Voice identifier consumed by synthesis.
    pub id: String,
    /// Public voice label.
    pub name: String,
    /// Known languages, not invented defaults.
    pub languages: Vec<VoiceLanguage>,
    /// Model restrictions, when explicitly present in a saved voice design.
    pub compatible_models: Vec<String>,
}

/// Voice metadata with the actual adapter availability.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VoiceCatalog {
    /// Requested speech provider identifier.
    pub provider_id: String,
    /// Whether these voices can be synthesized in this build.
    pub availability: Availability,
    /// Known stock and saved-design voices; remote-only discovery may be empty.
    pub voices: Vec<ProviderVoice>,
}

/// One platform in the bundled curated catalogue.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CatalogPlatform {
    /// Public platform identifier.
    pub id: String,
    /// Human-readable platform name.
    pub name: String,
}

/// Documented free-tier request/token limits; absence means unknown.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CatalogLimits {
    /// Requests per minute.
    pub rpm: Option<u64>,
    /// Requests per day.
    pub rpd: Option<u64>,
    /// Tokens per minute.
    pub tpm: Option<u64>,
    /// Tokens per day.
    pub tpd: Option<u64>,
}

/// Catalogue request formats, interpreted only as display metadata here.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CatalogRequestStyle {
    /// Raw media body.
    Binary,
    /// JSON body.
    Json,
    /// Multipart media upload.
    Multipart,
    /// A text-only generation prompt.
    PromptOnly,
}

/// Non-text modality recorded by the curated catalogue.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CatalogModality {
    /// Audio generation.
    Audio,
    /// Image generation.
    Image,
}

/// Scope of one curated provider caveat.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogTarget {
    /// Target platform.
    pub platform: String,
    /// Optional model-name pattern; never executed as a command.
    pub model_glob: Option<String>,
}

/// Severity of a curated provider caveat.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CatalogSeverity {
    /// Informational advice.
    Info,
    /// A configuration or quota caveat.
    Warning,
}

/// Typed public caveat supplied by the bundled catalogue.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CatalogQuirk {
    /// Stable caveat identifier.
    pub slug: String,
    /// Short title.
    pub title: String,
    /// Public explanation.
    pub body: String,
    /// Severity for presentation.
    pub severity: CatalogSeverity,
    /// Platform/model scope, absent on an inline model caveat.
    #[serde(default)]
    pub targets: Vec<CatalogTarget>,
}

/// Public model metadata shared by the catalogue's model categories.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogModel {
    /// Public platform identifier.
    pub platform: String,
    /// Provider model identifier.
    pub model_id: String,
    /// Human-readable label.
    pub display_name: String,
    /// Whether the curator currently recommends this entry.
    pub enabled: bool,
    /// Optional intelligence ordering.
    pub intelligence_rank: Option<u32>,
    /// Optional speed ordering.
    pub speed_rank: Option<u32>,
    /// Descriptive model-size class.
    pub size_label: Option<String>,
    /// Known quotas for a conversation model.
    pub limits: Option<CatalogLimits>,
    /// Public monthly token-budget description.
    pub monthly_token_budget: Option<String>,
    /// Known context window.
    pub context_window: Option<u64>,
    /// Model-specific image-input support, not provider-level inference.
    pub supports_vision: Option<bool>,
    /// Model-specific tool support.
    pub supports_tools: Option<bool>,
    /// Inline model caveats.
    #[serde(default)]
    pub quirks: Vec<CatalogQuirk>,
    /// Non-text model modality.
    pub modality: Option<CatalogModality>,
    /// Provider request format.
    pub request_style: Option<CatalogRequestStyle>,
    /// Public media limitation.
    pub media_note: Option<String>,
    /// Date at which a premium tier was recorded.
    pub premium_since: Option<String>,
    /// Curated ordering for non-conversation categories.
    pub priority: Option<i32>,
    /// Human-readable quota explanation.
    pub quota_label: Option<String>,
    /// Embedding family, when relevant.
    pub family: Option<String>,
    /// Embedding output dimensions.
    pub dimensions: Option<u32>,
    /// Maximum embedding input length.
    pub max_input_tokens: Option<u64>,
    /// Maximum transcription upload size.
    pub max_bytes: Option<u64>,
    /// Supported subtitle formats.
    #[serde(default)]
    pub subtitle_formats: Vec<String>,
}

/// Public search features in the curated catalogue.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSearchFeatures {
    /// News search support.
    pub news: bool,
    /// Provider answer support.
    pub answer: bool,
    /// Full-content extraction support.
    pub full_content: bool,
}

/// One curated search engine; metadata alone grants no tool authority.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSearchEngine {
    /// Public platform identifier.
    pub platform: String,
    /// Search engine identifier.
    pub engine_id: String,
    /// Human-readable label.
    pub display_name: String,
    /// Curated ordering.
    pub priority: i32,
    /// Whether the curator recommends it.
    pub enabled: bool,
    /// Public quota explanation.
    pub quota_label: String,
    /// Credits required per query, absent when the curator does not specify it.
    pub credits_per_query: Option<u32>,
    /// Actual documented feature metadata.
    pub features: CatalogSearchFeatures,
    /// Recorded premium-tier date.
    pub premium_since: Option<String>,
}

/// The existing curated catalogue, decoded once on explicit request.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCatalog {
    /// Bundled catalogue revision, not a live network version.
    pub version: String,
    /// Catalogue generation timestamp.
    pub generated_at: Option<String>,
    /// Curated tier label.
    pub tier: Option<String>,
    /// Declared section counts.
    pub counts: BTreeMap<String, u64>,
    /// Public provider platforms.
    pub platforms: Vec<CatalogPlatform>,
    /// Conversation and multimodal model metadata.
    pub models: Vec<CatalogModel>,
    /// Public provider caveats.
    pub quirks: Vec<CatalogQuirk>,
    /// Embedding model metadata.
    pub embeddings: Vec<CatalogModel>,
    /// Transcription model metadata.
    pub transcription_models: Vec<CatalogModel>,
    /// Video generation model metadata.
    pub video_models: Vec<CatalogModel>,
    /// Search engine metadata.
    pub search_engines: Vec<CatalogSearchEngine>,
    /// Decision model metadata.
    pub decision_models: Vec<CatalogModel>,
}

impl RuntimeHandle {
    /// Read compiled provider definitions only; never probe saved accounts.
    pub async fn provider_definitions(
        &self,
    ) -> Result<Vec<ProviderDefinition>, ProviderToolsError> {
        self.read(|_| {
            let mut definitions: Vec<_> = ProviderRegistry::new()
                .all()
                .iter()
                .filter_map(|definition| definition_view(Definition::Chat(*definition)))
                .collect();
            definitions.extend(
                anima_speech::TTS_PROVIDER_DEFS
                    .iter()
                    .filter_map(|definition| definition_view(Definition::Speech(definition))),
            );
            definitions.extend(
                TRANSCRIPTION.iter().filter_map(|definition| {
                    definition_view(Definition::Transcription(definition))
                }),
            );
            definitions.extend(definition_view(Definition::Piper));
            Ok(definitions)
        })
        .await
    }

    /// Return the immutable curated bundle without network I/O or repeated copies.
    pub async fn provider_catalog(&self) -> Result<Arc<ProviderCatalog>, ProviderToolsError> {
        static CATALOGUE: LazyLock<Result<Arc<ProviderCatalog>, ()>> =
            LazyLock::new(|| serde_json::from_str(CATALOG).map(Arc::new).map_err(|_| ()));
        self.read(|_| {
            CATALOGUE
                .as_ref()
                .map(Arc::clone)
                .map_err(|_| ProviderToolsError::CatalogUnavailable)
        })
        .await
    }

    /// Read one exact saved account; an empty selector never selects a named primary.
    pub async fn provider_account(
        &self,
        id: &str,
        instance: &str,
    ) -> Result<Option<ProviderAccount>, ProviderToolsError> {
        let target = Target::new(id, instance)?;
        self.read(move |services| {
            let Some(row) = target.raw_row(services)?.filter(is_supported_provider) else {
                return Ok(None);
            };
            let secrets = Secrets::from_config(&row.config);
            let model = row
                .config
                .get("model")
                .and_then(Value::as_str)
                .filter(|model| !model.is_empty());
            if [&row.id, &row.instance_id, &row.label]
                .into_iter()
                .any(|value| secrets.contains_in_metadata(value))
                || model.is_some_and(|model| secrets.contains_in_metadata(model))
            {
                return Err(ProviderToolsError::InvalidConfiguration);
            }
            let model = model.map(str::to_owned);
            Ok(Some(ProviderAccount {
                id: row.id,
                instance_id: row.instance_id,
                label: row.label,
                enabled: row.enabled,
                primary: row.is_primary,
                model,
            }))
        })
        .await
    }

    /// Discover models on explicit request for an enabled, exact saved account.
    pub async fn provider_models(
        &self,
        id: &str,
        instance: &str,
    ) -> Result<Vec<ProviderModel>, ProviderToolsError> {
        self.discover_models(Target::new(id, instance)?).await
    }

    /// Discover only on the saved revision shown to the user.
    pub async fn provider_models_if_current(
        &self,
        id: &str,
        instance: &str,
        expected: i64,
    ) -> Result<Vec<ProviderModel>, ProviderToolsError> {
        self.discover_models(Target::reviewed(id, instance, expected)?)
            .await
    }

    async fn discover_models(
        &self,
        target: Target,
    ) -> Result<Vec<ProviderModel>, ProviderToolsError> {
        let permit = self.acquire()?;
        let query = target.clone();
        let row = self
            .read(move |services| {
                let row = query
                    .row(services)?
                    .ok_or(ProviderToolsError::MissingAccount)?;
                if !row.enabled {
                    return Err(ProviderToolsError::Disabled);
                }
                if !row.config.is_object() || ambiguous_number(&row.config) {
                    return Err(ProviderToolsError::InvalidConfiguration);
                }
                Ok(row)
            })
            .await?;
        let models = discover(&permit, &row).await?;
        self.read(move |services| {
            ensure_unchanged(services, &target, &row)?;
            Ok(models)
        })
        .await
    }

    /// Read actual compiled capabilities, including custom saved HTTP providers.
    pub async fn provider_capabilities(
        &self,
        id: &str,
    ) -> Result<ProviderCapabilities, ProviderToolsError> {
        let target = Target::new(id, "")?;
        let family = !id.contains(':');
        self.read(move |services| {
            target
                .definition(services, family)
                .map(|(def, _)| capabilities(def))
        })
        .await
    }

    /// Read stock/saved voice metadata, not a fabricated remote voice list.
    pub async fn provider_voices(&self, id: &str) -> Result<VoiceCatalog, ProviderToolsError> {
        let target = Target::new(id, "")?;
        let family = !id.contains(':');
        self.read(move |services| {
            let (definition, _) = target.definition(services, family)?;
            if !matches!(definition, Definition::Speech(_) | Definition::Piper) {
                return Err(ProviderToolsError::Unavailable);
            }
            let availability = capabilities(definition).availability;
            let mut voices = stock_voices(&target.id);
            let store = services.core.settings();
            let designs = store.load_section::<crate::settings::VoiceDesignsSettings>()?;
            if let Some(records) = designs.designs.get(&target.id) {
                for record in records {
                    let Some(id) = record
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|id| !id.trim().is_empty())
                    else {
                        continue;
                    };
                    let name = record.get("name").and_then(Value::as_str).unwrap_or(id);
                    let secrets = Secrets::from_config(record);
                    if secrets.contains(id) || secrets.contains(name) {
                        return Err(ProviderToolsError::InvalidConfiguration);
                    }
                    let compatible_models = match record.get("compatibleModels") {
                        Some(Value::Array(models)) => models
                            .iter()
                            .map(|model| {
                                model
                                    .as_str()
                                    .filter(|value| !secrets.contains(value))
                                    .map(str::to_owned)
                                    .ok_or(ProviderToolsError::InvalidConfiguration)
                            })
                            .collect::<Result<Vec<_>, _>>()?,
                        None => Vec::new(),
                        Some(_) => return Err(ProviderToolsError::InvalidConfiguration),
                    };
                    voices.push(ProviderVoice {
                        id: id.to_owned(),
                        name: name.to_owned(),
                        languages: Vec::new(),
                        compatible_models,
                    });
                }
            }
            Ok(VoiceCatalog {
                provider_id: target.id,
                availability,
                voices,
            })
        })
        .await
    }

    /// Resolve the saved account for a chat selector without contacting a provider.
    /// A family selects its primary or default; `family:*` selects only the default.
    pub async fn prepare_chat_connection(
        &self,
        selected: &str,
    ) -> Result<ChatConnection, ProviderToolsError> {
        let selected = selected.trim();
        let family = !selected.contains(':');
        let target = Target::new(selected, "")?;
        if !family && target.key() != selected {
            return Err(ProviderToolsError::InvalidConfiguration);
        }
        self.read(move |services| {
            let row = target
                .selected_row(services, family)?
                .ok_or(ProviderToolsError::MissingAccount)?;
            if !row.enabled {
                return Err(ProviderToolsError::Disabled);
            }
            let definition = definition_for_row(&row)?;
            if !can_probe_chat(definition) || !capabilities(definition).chat {
                return Err(ProviderToolsError::Unavailable);
            }
            if !row.config.is_object()
                || ambiguous_number(&row.config)
                || !credentials(definition, &row.config).complete
            {
                return Err(ProviderToolsError::InvalidConfiguration);
            }
            Ok(ChatConnection {
                target: Target {
                    id: row.id,
                    instance: row.instance_id,
                    expected: None,
                },
                family,
                primary: row.is_primary,
                kind: row.kind,
                updated_at: row.updated_at,
                hash: config_hash(&row.config),
            })
        })
        .await
    }

    /// Explicitly probe only the chat account and configuration previously shown.
    /// Never substitute a cached result or write a bypass for an untested account.
    pub async fn validate_chat_connection(
        &self,
        connection: ChatConnection,
    ) -> Result<ValidationResult, ProviderToolsError> {
        // A queued blocking writer outlives a dropped future. Keep its admission
        // and persistence conditional on this caller still awaiting the check.
        let (live, _receiver) = tokio::sync::oneshot::channel();
        self.run_validation(Validation::Chat { connection, live })
            .await
    }

    /// Validate explicitly, reusing a verdict only for the whole unchanged config.
    ///
    /// Loopback definitions and adapters with no health endpoint are deliberately
    /// marked bypassed, not network-proven. An unavailable adapter cannot validate.
    pub async fn validate_provider(
        &self,
        id: &str,
        instance: &str,
        force: bool,
    ) -> Result<ValidationResult, ProviderToolsError> {
        self.run_validation(Validation::Account {
            target: Target::new(id, instance)?,
            force,
        })
        .await
    }

    /// Validate only the saved revision shown when the check was requested.
    pub async fn validate_provider_if_current(
        &self,
        id: &str,
        instance: &str,
        force: bool,
        expected: i64,
    ) -> Result<ValidationResult, ProviderToolsError> {
        self.run_validation(Validation::Account {
            target: Target::reviewed(id, instance, expected)?,
            force,
        })
        .await
    }

    async fn run_validation(
        &self,
        request: Validation,
    ) -> Result<ValidationResult, ProviderToolsError> {
        let permit = self.acquire()?;
        let (request, plan) = self
            .write(move |services| {
                let plan = validation_plan(services, &request)?;
                Ok::<_, ProviderToolsError>((request, plan))
            })
            .await?;
        match plan {
            ValidationPlan::Done(result) => Ok(result),
            ValidationPlan::Probe {
                row,
                generation,
                has_credentials,
                previous,
            } => {
                let success = match discover(&permit, &row).await {
                    Ok(_) => true,
                    Err(ProviderToolsError::DiscoveryFailed) => false,
                    Err(error) => return Err(error),
                };
                self.write(move |services| {
                    let target = request.target();
                    match &request {
                        Validation::Account { .. } => ensure_unchanged(services, target, &row)?,
                        Validation::Chat { .. } => {
                            let _current = request.row(services)?;
                        }
                    }
                    let key = target.key();
                    if !services.provider_tools.current(&key, generation)? {
                        return Err(ProviderToolsError::Superseded);
                    }
                    let snapshot =
                        ValidationSnapshot::load(&SettingsRepo::new(services.core.db.clone()))?;
                    if snapshot.states.get(&key) != previous.as_ref() {
                        return Err(ProviderToolsError::Superseded);
                    }
                    let result = verdict(
                        success,
                        has_credentials,
                        false,
                        false,
                        (!success).then_some(ValidationFailure::ProbeFailed),
                    );
                    snapshot.persist(services, target, &row.config, Some(&result))?;
                    Ok(result)
                })
                .await
            }
        }
    }

    /// Explicitly bypass or revoke validation without bypassing required credentials.
    pub async fn set_provider_validation_bypass(
        &self,
        id: &str,
        instance: &str,
        bypass: bool,
    ) -> Result<ValidationResult, ProviderToolsError> {
        self.set_bypass(Target::new(id, instance)?, bypass).await
    }

    /// Change the bypass only for the reviewed account, never a replacement.
    pub async fn set_provider_validation_bypass_if_current(
        &self,
        id: &str,
        instance: &str,
        bypass: bool,
        expected: i64,
    ) -> Result<ValidationResult, ProviderToolsError> {
        self.set_bypass(Target::reviewed(id, instance, expected)?, bypass)
            .await
    }

    async fn set_bypass(
        &self,
        target: Target,
        bypass: bool,
    ) -> Result<ValidationResult, ProviderToolsError> {
        self.write(move |services| {
            let row = target
                .row(services)?
                .ok_or(ProviderToolsError::MissingAccount)?;
            if bypass && !row.enabled {
                return Err(ProviderToolsError::Disabled);
            }
            if !row.config.is_object() || ambiguous_number(&row.config) {
                return Err(ProviderToolsError::InvalidConfiguration);
            }
            let definition = definition_for_row(&row)?;
            let credentials = credentials(definition, &row.config);
            let has_credentials = credentials.present;
            let result = if !bypass {
                verdict(
                    false,
                    has_credentials,
                    false,
                    false,
                    Some(ValidationFailure::NotValidated),
                )
            } else if !credentials.complete {
                verdict(
                    false,
                    has_credentials,
                    false,
                    false,
                    Some(ValidationFailure::MissingCredentials),
                )
            } else if capabilities(definition).availability != Availability::Supported {
                verdict(
                    false,
                    has_credentials,
                    false,
                    false,
                    Some(ValidationFailure::Unavailable),
                )
            } else {
                verdict(true, has_credentials, false, true, None)
            };
            let snapshot = ValidationSnapshot::load(&SettingsRepo::new(services.core.db.clone()))?;
            snapshot.persist(services, &target, &row.config, bypass.then_some(&result))?;
            services.provider_tools.advance(&target.key())?;
            Ok(result)
        })
        .await
    }

    /// Observe a retained local client without loading assets or probing a provider.
    pub async fn provider_engine_status(
        &self,
        id: &str,
        instance: &str,
    ) -> Result<EngineStatus, ProviderToolsError> {
        self.engine_action(Target::new(id, instance)?, EngineAction::Status)
            .await
    }

    /// Observe cache ownership only for the saved account revision shown to the user.
    pub async fn provider_engine_status_if_current(
        &self,
        id: &str,
        instance: &str,
        expected: i64,
    ) -> Result<EngineStatus, ProviderToolsError> {
        self.engine_action(
            Target::reviewed(id, instance, expected)?,
            EngineAction::Status,
        )
        .await
    }

    /// Explicitly prepare an actual reusable local client; never download a model.
    pub async fn load_provider_engine(
        &self,
        id: &str,
        instance: &str,
    ) -> Result<EngineStatus, ProviderToolsError> {
        self.engine_action(Target::new(id, instance)?, EngineAction::Prepare)
            .await
    }

    /// Prepare the enabled account the user reviewed, never an unseen replacement.
    pub async fn load_provider_engine_if_current(
        &self,
        id: &str,
        instance: &str,
        expected: i64,
    ) -> Result<EngineStatus, ProviderToolsError> {
        self.engine_action(
            Target::reviewed(id, instance, expected)?,
            EngineAction::Prepare,
        )
        .await
    }

    /// Remove an actual retained local client; repeat disposal reports false.
    pub async fn dispose_provider_engine(
        &self,
        id: &str,
        instance: &str,
    ) -> Result<EngineStatus, ProviderToolsError> {
        self.engine_action(Target::new(id, instance)?, EngineAction::Dispose)
            .await
    }

    /// Release only the reviewed account's client, including after disabling that account.
    pub async fn dispose_provider_engine_if_current(
        &self,
        id: &str,
        instance: &str,
        expected: i64,
    ) -> Result<EngineStatus, ProviderToolsError> {
        self.engine_action(
            Target::reviewed(id, instance, expected)?,
            EngineAction::Dispose,
        )
        .await
    }

    async fn engine_action(
        &self,
        target: Target,
        action: EngineAction,
    ) -> Result<EngineStatus, ProviderToolsError> {
        let serialize = target.expected.is_some() || !matches!(action, EngineAction::Status);
        let apply = move |services: &Services| target.engine_action(services, action);
        if serialize {
            // Even an unreviewed preparation or disposal must use the same
            // account it admitted before touching the native cache.
            self.write(apply).await
        } else {
            self.read(apply).await
        }
    }
}

impl Target {
    fn definition(
        &self,
        services: &Services,
        family: bool,
    ) -> Result<(Definition, Option<StoredProvider>), ProviderToolsError> {
        // Known registry ids do not override a retired kind on a saved row.
        let row = self.selected_row(services, family)?;
        let adapter = match &row {
            Some(row) => definition_for_row(row)?,
            None => definition(&self.id).ok_or(ProviderToolsError::UnknownProvider)?,
        };
        Ok((adapter, row))
    }

    fn engine_action(
        self,
        services: &Services,
        action: EngineAction,
    ) -> Result<EngineStatus, ProviderToolsError> {
        let (definition, row) = self.definition(services, false)?;
        let capabilities = capabilities(definition);
        if matches!(action, EngineAction::Prepare) && row.as_ref().is_some_and(|row| !row.enabled) {
            return Err(ProviderToolsError::Disabled);
        }
        let mut status = EngineStatus {
            provider_id: self.id,
            instance_id: self.instance,
            state: EngineState::Unavailable,
            disposed: false,
        };
        status.state = match capabilities.availability {
            Availability::FeatureDisabled => EngineState::FeatureDisabled,
            Availability::Unavailable => EngineState::Unavailable,
            Availability::Supported if capabilities.lifecycle => {
                let identity =
                    crate::engines::native_identity(&status.provider_id, &status.instance_id)
                        .map_err(engine_error)?;
                let prepared = match action {
                    EngineAction::Status => identity.prepared(&services.engines),
                    EngineAction::Prepare => identity.prepare(services, row.map(|row| row.config)),
                    EngineAction::Dispose => {
                        status.disposed =
                            identity.release(&services.engines).map_err(engine_error)?;
                        Ok(false)
                    }
                }
                .map_err(engine_error)?;
                if prepared {
                    EngineState::Prepared
                } else {
                    EngineState::Unloaded
                }
            }
            Availability::Supported if is_local(&status.provider_id) => EngineState::Unavailable,
            Availability::Supported => EngineState::Remote,
        };
        Ok(status)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Target {
    id: String,
    instance: String,
    expected: Option<i64>,
}

impl Target {
    fn new(id: &str, instance: &str) -> Result<Self, ProviderToolsError> {
        let (id, inline) = id
            .trim()
            .split_once(':')
            .map_or((id.trim(), ""), |(id, inline)| (id, inline));
        if id.is_empty() || (!inline.is_empty() && !instance.trim().is_empty()) {
            return Err(ProviderToolsError::InvalidConfiguration);
        }
        let instance =
            clean_instance_infix(id, Some(if inline.is_empty() { instance } else { inline }));
        Ok(Self {
            id: id.to_owned(),
            instance: if instance == "*" {
                String::new()
            } else {
                instance
            },
            expected: None,
        })
    }

    fn reviewed(id: &str, instance: &str, expected: i64) -> Result<Self, ProviderToolsError> {
        let mut target = Self::new(id, instance)?;
        if target.id != id || target.instance != instance || instance.trim() != instance {
            return Err(ProviderToolsError::ConfigurationChanged);
        }
        target.expected = Some(expected);
        Ok(target)
    }

    fn key(&self) -> String {
        validation_identity(&self.id, &self.instance)
    }

    fn selected_row(
        &self,
        services: &Services,
        family: bool,
    ) -> Result<Option<StoredProvider>, ProviderToolsError> {
        if is_retired_provider_id(&self.id) {
            return Err(ProviderToolsError::UnknownProvider);
        }
        let row = if family {
            selected_account(&services.core.provider_repo(), &self.id)
                .map_err(|_| ProviderToolsError::Storage)?
        } else {
            self.raw_row(services)?
        };
        if self
            .expected
            .is_some_and(|stamp| row.as_ref().is_none_or(|row| row.updated_at != stamp))
        {
            return Err(ProviderToolsError::ConfigurationChanged);
        }
        if row.as_ref().is_some_and(|row| !is_supported_provider(row)) {
            return Err(ProviderToolsError::UnknownProvider);
        }
        Ok(row)
    }

    fn row(&self, services: &Services) -> Result<Option<StoredProvider>, ProviderToolsError> {
        self.selected_row(services, false)
    }

    fn raw_row(&self, services: &Services) -> Result<Option<StoredProvider>, ProviderToolsError> {
        Ok(services
            .core
            .provider_repo()
            .get_instance(&self.id, &self.instance)?)
    }
}

#[derive(Clone, Copy)]
enum Definition {
    Chat(ProviderDef),
    Speech(&'static TtsProviderDef),
    Transcription(&'static Transcription),
    Piper,
    // A saved local preference, not an adapter offered for new accounts.
    ReservedOnDevice,
}

pub(crate) struct Transcription {
    id: &'static str,
    label: &'static str,
    pub(crate) url: Option<&'static str>,
}

const TRANSCRIPTION: &[Transcription] = &[
    Transcription {
        id: "whisper-local",
        label: "Whisper (Local)",
        url: None,
    },
    Transcription {
        id: "openai-audio-transcription",
        label: "OpenAI",
        url: Some("https://api.openai.com/v1"),
    },
    Transcription {
        id: "openai-compatible-audio-transcription",
        label: "OpenAI Compatible",
        url: None,
    },
    Transcription {
        id: "openrouter-audio-transcription",
        label: "OpenRouter",
        url: Some("https://openrouter.ai/api/v1"),
    },
    Transcription {
        id: "xai-audio-transcription",
        label: "xAI",
        url: Some("https://api.x.ai/v1"),
    },
    Transcription {
        id: "comet-api-transcription",
        label: "CometAPI",
        url: Some("https://api.cometapi.com/v1"),
    },
];

/// Only the remote multipart adapters may receive a recorded utterance.
pub(crate) fn cloud_transcription(id: &str) -> Option<&'static Transcription> {
    TRANSCRIPTION
        .iter()
        .find(|def| def.id == id && def.id != "whisper-local")
}

fn speech_id(id: &str) -> &str {
    match id {
        "kokoro" => "kokoro-local",
        "moss" => "moss-nano-local",
        "pocket" => "pocket-tts-local",
        "ming3" => "ming3-local",
        "piper" => "piper-local",
        id => id,
    }
}

/// These families identify on-device engines without a native adapter. Neither
/// a legacy protocol tag nor a saved URL authorizes sending their data over HTTP.
pub fn is_reserved_on_device(id: &str) -> bool {
    let family = id.split_once(':').map_or(id, |(family, _)| family).trim();
    [
        "web-llm",
        "webllm",
        "apple-core-ai",
        "web-rwkv",
        "moondream-local",
        "blip-local",
    ]
    .iter()
    .any(|reserved| family.eq_ignore_ascii_case(reserved))
}

fn definition(id: &str) -> Option<Definition> {
    if is_reserved_on_device(id) {
        return Some(Definition::ReservedOnDevice);
    }
    let id = speech_id(id);
    if let Some(definition) = ProviderRegistry::new().get(id) {
        return Some(Definition::Chat(*definition));
    }
    if let Some(definition) = anima_speech::find_tts_provider(id) {
        return Some(Definition::Speech(definition));
    }
    if let Some(definition) = TRANSCRIPTION.iter().find(|definition| definition.id == id) {
        return Some(Definition::Transcription(definition));
    }
    (id == "piper-local").then_some(Definition::Piper)
}

/// Whether this public account has a usable chat adapter, independently of
/// whether it is enabled. No endpoint, credential or model is inspected.
pub fn chat_eligible(row: &ProviderInfo) -> bool {
    let kind = match row.kind.as_str() {
        "open-ai-compatible" => ProviderKind::OpenAiCompatible,
        "local-server" => ProviderKind::LocalServer,
        _ => return false,
    };
    chat_eligible_identity(&row.id, kind)
}

pub(crate) fn chat_eligible_identity(id: &str, kind: ProviderKind) -> bool {
    chat_adapter_for(id, kind).is_some()
}

pub(crate) fn chat_adapter(row: &StoredProvider) -> Option<&'static str> {
    chat_adapter_for(&row.id, row.kind)
}

fn chat_adapter_for(id: &str, kind: ProviderKind) -> Option<&'static str> {
    let definition = definition_for_identity(id, kind)?;
    match definition {
        Definition::Chat(adapter) if capabilities(definition).chat => Some(adapter.id),
        _ => None,
    }
}

fn definition_for_row(row: &StoredProvider) -> Result<Definition, ProviderToolsError> {
    definition_for_identity(&row.id, row.kind).ok_or(ProviderToolsError::UnknownProvider)
}

fn definition_for_identity(id: &str, kind: ProviderKind) -> Option<Definition> {
    // Old speech and recognition rows were also stored as OpenAI-compatible.
    // A retired id is never a custom endpoint, even with an otherwise valid kind.
    if !is_supported_provider_identity(id, kind) {
        return None;
    }
    definition(id).or_else(|| match kind {
        ProviderKind::OpenAiCompatible => definition("openai-compatible"),
        ProviderKind::LocalServer => definition("ollama"),
        _ => None,
    })
}

fn capabilities(definition: Definition) -> ProviderCapabilities {
    let mut result = ProviderCapabilities {
        chat: false,
        streaming: false,
        tools: false,
        models: false,
        speech: false,
        transcription: false,
        lifecycle: false,
        availability: Availability::Unavailable,
    };
    match definition {
        Definition::ReservedOnDevice => return result,
        Definition::Chat(definition) => {
            result.availability = if definition.id == "llama-cpp-local" {
                if cfg!(feature = "local-llm") {
                    Availability::Supported
                } else {
                    Availability::FeatureDisabled
                }
            } else if definition.compat.chat {
                Availability::Supported
            } else {
                Availability::Unavailable
            };
            if result.availability == Availability::Supported {
                result.chat = true;
                result.streaming = definition.compat.streaming;
                result.tools = definition.compat.tools;
                result.models = definition.compat.models_endpoint;
            }
        }
        Definition::Speech(definition) => {
            result.availability = match definition.kind {
                TtsProviderKind::Noop | TtsProviderKind::Unsupported => Availability::Unavailable,
                TtsProviderKind::KokoroLocal if !cfg!(feature = "kokoro") => {
                    Availability::FeatureDisabled
                }
                _ => Availability::Supported,
            };
            result.speech = result.availability == Availability::Supported;
            result.lifecycle = result.speech && definition.kind == TtsProviderKind::KokoroLocal;
        }
        Definition::Transcription(definition) => {
            result.availability =
                if definition.id == "whisper-local" && !cfg!(feature = "whisper-local") {
                    Availability::FeatureDisabled
                } else {
                    Availability::Supported
                };
            result.transcription = result.availability == Availability::Supported;
            result.lifecycle = result.transcription && definition.id == "whisper-local";
        }
        Definition::Piper => {
            result.availability = if cfg!(any(
                target_os = "linux",
                target_os = "macos",
                target_os = "windows"
            )) {
                Availability::Supported
            } else {
                Availability::Unavailable
            };
            result.speech = result.availability == Availability::Supported;
        }
    }
    result
}

fn credential(key: &str, label: &str, secret: bool, required: bool) -> CredentialField {
    CredentialField {
        key: key.to_owned(),
        label: label.to_owned(),
        secret,
        required,
    }
}

fn definition_view(definition: Definition) -> Option<ProviderDefinition> {
    let (id, label, category, url, credentials) = match definition {
        Definition::ReservedOnDevice => return None,
        Definition::Chat(definition) => (
            definition.id,
            definition.label,
            ProviderCategory::Chat,
            definition.base_url,
            definition
                .credential
                .fields
                .iter()
                .map(|field| credential(field.key, field.label, field.secret, field.required))
                .collect(),
        ),
        Definition::Speech(definition) => (
            definition.id,
            definition.name,
            ProviderCategory::Speech,
            (!definition.default_base_url.is_empty()).then_some(definition.default_base_url),
            vec![credential(
                "api_key",
                "API key",
                true,
                definition.requires_api_key,
            )],
        ),
        Definition::Transcription(definition) => (
            definition.id,
            definition.label,
            ProviderCategory::Transcription,
            definition.url,
            if definition.id == "whisper-local" {
                Vec::new()
            } else {
                vec![credential(
                    "api_key",
                    "API key",
                    true,
                    definition.url.is_some(),
                )]
            },
        ),
        Definition::Piper => (
            "piper-local",
            "Piper",
            ProviderCategory::Speech,
            None,
            Vec::new(),
        ),
    };
    Some(ProviderDefinition {
        id: id.to_owned(),
        label: label.to_owned(),
        category,
        base_url: url.map(str::to_owned),
        credentials,
        capabilities: capabilities(definition),
    })
}

struct Credentials {
    present: bool,
    complete: bool,
}

/// Match the saved-status projection to the check's actual credential rules.
/// Presence is independent of eligibility: one supplied key may not suffice.
pub(crate) fn credential_status(row: &StoredProvider) -> (bool, bool) {
    let Ok(definition) = definition_for_row(row) else {
        return (false, false);
    };
    let fields = credentials(definition, &row.config);
    (
        fields.present,
        fields.complete && capabilities(definition).availability == Availability::Supported,
    )
}

fn credentials(definition: Definition, config: &Value) -> Credentials {
    let supplied = |field: Option<&Value>| {
        field
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty() && value.trim() != MCP_SECRET_MASK)
    };
    let api_key = supplied(config.get("api_key").or_else(|| config.get("apiKey")));
    let endpoint = || supplied(config.get("base_url").or_else(|| config.get("baseUrl")));
    let complete = match definition {
        Definition::Chat(definition) => {
            // An account-scoped endpoint needs its account identifier unless
            // the saved URL already supplies the entire endpoint.
            (!definition.credential.requires_api_key() || api_key)
                && (definition
                    .credential
                    .field("account_id")
                    .is_none_or(|field| !field.required)
                    || endpoint()
                    || supplied(
                        config
                            .get("account_id")
                            .or_else(|| config.get("accountId"))
                            .or_else(|| config.get("extra_json")?.get("account_id")),
                    ))
        }
        Definition::Speech(definition) => !definition.requires_api_key || api_key,
        Definition::Transcription(definition) if definition.url.is_some() => api_key,
        Definition::Transcription(definition) => definition.id == "whisper-local" || endpoint(),
        Definition::Piper | Definition::ReservedOnDevice => true,
    };
    Credentials {
        present: api_key,
        complete,
    }
}

fn is_local(id: &str) -> bool {
    id.ends_with("-local") || id == "piper"
}

async fn discover(
    services: &Services,
    row: &StoredProvider,
) -> Result<Vec<ProviderModel>, ProviderToolsError> {
    let Definition::Chat(definition) = definition_for_row(row)? else {
        return Err(ProviderToolsError::Unavailable);
    };
    if !capabilities(Definition::Chat(definition)).models {
        return Err(ProviderToolsError::Unavailable);
    }
    let injected = injected_client(services, row).map_err(|_| ProviderToolsError::Storage)?;
    let discovered = if let Some(provider) = injected {
        tokio::time::timeout(DISCOVERY_TIMEOUT, provider.models())
            .await
            .map_err(|_| ProviderToolsError::DiscoveryFailed)?
            .map_err(|_| ProviderToolsError::DiscoveryFailed)?
    } else {
        let config: ProviderConfig = serde::Deserialize::deserialize(&row.config)
            .map_err(|_| ProviderToolsError::InvalidConfiguration)?;
        let client = anima_llm::build_client(&definition, config)
            .map_err(|_| ProviderToolsError::DiscoveryFailed)?;
        tokio::time::timeout(DISCOVERY_TIMEOUT, client.models())
            .await
            .map_err(|_| ProviderToolsError::DiscoveryFailed)?
            .map_err(|_| ProviderToolsError::DiscoveryFailed)?
    };
    let secrets = Secrets::from_config(&row.config);
    discovered
        .into_iter()
        .map(|model| {
            if model.id.trim().is_empty()
                || secrets.contains(&model.id)
                || model
                    .owned_by
                    .as_deref()
                    .is_some_and(|owner| secrets.contains(owner))
            {
                return Err(ProviderToolsError::DiscoveryFailed);
            }
            Ok(ProviderModel {
                id: model.id,
                owned_by: model.owned_by,
            })
        })
        .collect()
}

fn ensure_unchanged(
    services: &Services,
    target: &Target,
    previous: &StoredProvider,
) -> Result<(), ProviderToolsError> {
    let current = target
        .row(services)?
        .ok_or(ProviderToolsError::ConfigurationChanged)?;
    if current.updated_at != previous.updated_at
        || current.enabled != previous.enabled
        || current.kind != previous.kind
        || current.config != previous.config
    {
        return Err(ProviderToolsError::ConfigurationChanged);
    }
    Ok(())
}

/// Opaque, transient binding to a saved chat account. Not a validation result.
#[derive(Clone, PartialEq, Eq)]
pub struct ChatConnection {
    target: Target,
    family: bool,
    primary: bool,
    kind: ProviderKind,
    updated_at: i64,
    hash: ProviderValidationHash,
}

enum Validation {
    Account {
        target: Target,
        force: bool,
    },
    Chat {
        connection: ChatConnection,
        live: tokio::sync::oneshot::Sender<()>,
    },
}

impl Validation {
    fn target(&self) -> &Target {
        match self {
            Self::Account { target, .. } => target,
            Self::Chat { connection, .. } => &connection.target,
        }
    }

    fn row(&self, services: &Services) -> Result<Option<StoredProvider>, ProviderToolsError> {
        let Self::Chat { connection, live } = self else {
            return self.target().row(services);
        };
        let row = connection
            .target
            .selected_row(services, connection.family)?
            .filter(|row| {
                row.enabled
                    && row.instance_id == connection.target.instance
                    && row.is_primary == connection.primary
                    && row.kind == connection.kind
                    && row.updated_at == connection.updated_at
                    && config_hash(&row.config) == connection.hash
            })
            .ok_or(ProviderToolsError::ConfigurationChanged)?;
        if live.is_closed() {
            return Err(ProviderToolsError::Superseded);
        }
        Ok(Some(row))
    }
}

enum ValidationPlan {
    Done(ValidationResult),
    Probe {
        row: StoredProvider,
        generation: u64,
        has_credentials: bool,
        previous: Option<Value>,
    },
}

fn verdict(
    valid: bool,
    has_credentials: bool,
    cached: bool,
    bypassed: bool,
    reason: Option<ValidationFailure>,
) -> ValidationResult {
    ValidationResult {
        valid,
        has_credentials,
        cached,
        validated: valid && !bypassed,
        bypassed,
        reason,
    }
}

fn validation_plan(
    services: &Services,
    request: &Validation,
) -> Result<ValidationPlan, ProviderToolsError> {
    let target = request.target();
    let Some(row) = request.row(services)? else {
        if definition(&target.id).is_none() {
            return Err(ProviderToolsError::UnknownProvider);
        }
        return Ok(ValidationPlan::Done(verdict(
            false,
            false,
            false,
            false,
            Some(ValidationFailure::MissingAccount),
        )));
    };
    if !row.enabled {
        return Err(ProviderToolsError::Disabled);
    }
    if !row.config.is_object() || ambiguous_number(&row.config) {
        return Err(ProviderToolsError::InvalidConfiguration);
    }
    let definition = definition_for_row(&row)?;
    let credentials = credentials(definition, &row.config);
    let mut snapshot = ValidationSnapshot::load(&SettingsRepo::new(services.core.db.clone()))?;
    let key = target.key();
    let failure = if !credentials.complete {
        Some(ValidationFailure::MissingCredentials)
    } else if capabilities(definition).availability != Availability::Supported {
        Some(ValidationFailure::Unavailable)
    } else {
        None
    };
    if matches!(request, Validation::Account { force: false, .. }) {
        let cached = snapshot
            .states
            .get(&key)
            .and_then(|state| ProviderValidationState::deserialize(state).ok())
            .filter(|state| !(state.validated && state.validation_bypassed))
            .filter(|state| state.hash == config_hash(&row.config));
        if let Some(cached) = cached {
            let valid = cached.validated || cached.validation_bypassed;
            // A stale positive must never override a missing requirement.
            if !valid || failure.is_none() {
                let reason = (!valid).then(|| {
                    failure.unwrap_or(if matches!(definition, Definition::Speech(_)) {
                        ValidationFailure::InvalidConfiguration
                    } else {
                        ValidationFailure::ProbeFailed
                    })
                });
                return Ok(ValidationPlan::Done(verdict(
                    valid,
                    credentials.present,
                    true,
                    cached.validation_bypassed,
                    reason,
                )));
            }
        }
    }
    let generation = services.provider_tools.advance(&key)?;
    if let Some(reason) = failure {
        let result = verdict(false, credentials.present, false, false, Some(reason));
        snapshot.persist(services, target, &row.config, Some(&result))?;
        return Ok(ValidationPlan::Done(result));
    }
    match definition {
        _ if can_probe_chat(definition) => Ok(ValidationPlan::Probe {
            row,
            generation,
            has_credentials: credentials.present,
            previous: snapshot.states.remove(&key),
        }),
        Definition::Speech(definition) if definition.kind != TtsProviderKind::KokoroLocal => {
            let cfg: ProviderConfig = serde::Deserialize::deserialize(&row.config)
                .map_err(|_| ProviderToolsError::InvalidConfiguration)?;
            let config = anima_speech::TtsProviderConfig {
                id: definition.id.to_owned(),
                api_key: cfg.api_key,
                base_url: cfg.base_url,
                model: cfg.model,
                extra: cfg.extra_json,
                ..Default::default()
            };
            let success = anima_speech::build_tts_client(config).is_ok();
            let result = verdict(
                success,
                credentials.present,
                false,
                false,
                (!success).then_some(ValidationFailure::InvalidConfiguration),
            );
            snapshot.persist(services, target, &row.config, Some(&result))?;
            Ok(ValidationPlan::Done(result))
        }
        _ => {
            let result = verdict(true, credentials.present, false, true, None);
            snapshot.persist(services, target, &row.config, Some(&result))?;
            Ok(ValidationPlan::Done(result))
        }
    }
}

fn can_probe_chat(definition: Definition) -> bool {
    matches!(definition, Definition::Chat(chat) if chat.compat.models_endpoint && !without_probe(chat))
}

fn without_probe(definition: ProviderDef) -> bool {
    definition.id == "llama-cpp-local"
        || definition
            .base_url
            .and_then(|url| reqwest::Url::parse(url).ok())
            .is_some_and(|url| {
                matches!(
                    url.host_str(),
                    Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
                )
            })
}

struct ValidationSnapshot {
    states: Map<String, Value>,
    stamp: i64,
}

impl ValidationSnapshot {
    fn load(settings: &SettingsRepo) -> Result<Self, ProviderToolsError> {
        match settings.get_with_updated_at::<Value>(VALIDATION_KEY)? {
            None => Ok(Self {
                states: Map::new(),
                stamp: 0,
            }),
            Some((Value::Object(states), stamp)) if !states.values().any(ambiguous_number) => {
                Ok(Self { states, stamp })
            }
            Some(_) => Err(ProviderToolsError::InvalidConfiguration),
        }
    }

    fn persist(
        self,
        services: &Services,
        target: &Target,
        config: &Value,
        result: Option<&ValidationResult>,
    ) -> Result<(), ProviderToolsError> {
        let key = target.key();
        let entry = if let Some(result) = result {
            let mut entry = serde_json::to_value(ProviderValidationState {
                instance_id: key.clone(),
                validated: result.validated,
                validation_bypassed: result.bypassed,
                hash: config_hash(config),
            })
            .map_err(|_| ProviderToolsError::Storage)?;
            // The row's monotone CAS revision keeps a clock rollback from
            // stranding a decision previously written by this runtime.
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;
            entry["lastValidated"] = Value::from(now.max(self.stamp));
            Some(entry)
        } else {
            None
        };
        self.record(&SettingsRepo::new(services.core.db.clone()), &key, entry)?;
        services.publish(AppEvent::Core(anima_core::CoreEvent::ProvidersChanged));
        Ok(())
    }

    fn record(
        mut self,
        settings: &SettingsRepo,
        key: &str,
        mut entry: Option<Value>,
    ) -> Result<(), ProviderToolsError> {
        let timestamp = |state: &Value| state.get("lastValidated").and_then(Value::as_i64);
        for attempt in 0..3 {
            let previous = if let Some(next) = entry {
                // Legacy slots may carry an independent decision time. Only
                // comparable times can order them; revocation always removes.
                if let (Some(before), Some(after)) =
                    (self.states.get(key).and_then(timestamp), timestamp(&next))
                {
                    if before > after {
                        return Err(ProviderToolsError::Superseded);
                    }
                }
                self.states.insert(key.to_owned(), next)
            } else {
                self.states.remove(key)
            };
            match settings.set_if_unchanged(VALIDATION_KEY, &self.states, self.stamp) {
                Ok(()) => return Ok(()),
                Err(error)
                    if attempt < 2
                        && error.to_string().starts_with(
                            "setting `settings/provider-validation` was not written: stale snapshot (",
                        ) =>
                {
                    entry = self.states.remove(key);
                    self = Self::load(settings)?;
                    // Retry a sibling edit, not a competing decision in this slot.
                    if entry.is_some() && self.states.get(key) != previous.as_ref() {
                        return Err(ProviderToolsError::Superseded);
                    }
                }
                Err(_) => return Err(ProviderToolsError::Storage),
            }
        }
        Err(ProviderToolsError::Storage)
    }
}

enum EngineAction {
    Status,
    Prepare,
    Dispose,
}

fn engine_error(error: crate::voice::VoiceError) -> ProviderToolsError {
    match error {
        crate::voice::VoiceError::Runtime(error) => ProviderToolsError::Runtime(error),
        _ => ProviderToolsError::EngineFailed,
    }
}

pub(crate) struct Secrets<'a> {
    borrowed: Vec<&'a str>,
    url_values: Vec<Zeroizing<String>>,
}

impl<'a> Secrets<'a> {
    pub(crate) fn from_config(config: &'a Value) -> Self {
        let mut result = Self {
            borrowed: Vec::new(),
            url_values: Vec::new(),
        };
        result.collect(config, false);
        result
    }

    fn collect(&mut self, value: &'a Value, secret: bool) {
        match value {
            Value::Object(object) => {
                for (key, value) in object {
                    self.collect(value, secret || is_secret_config_key(key));
                }
            }
            Value::Array(values) => {
                for value in values {
                    self.collect(value, secret);
                }
            }
            Value::String(value) if secret => {
                let value = value.trim();
                if !value.is_empty() && value != MCP_SECRET_MASK {
                    self.borrowed.push(value);
                }
            }
            Value::String(value) if value.contains('@') || value.contains('?') => {
                let url = if value.trim_start().starts_with("//") {
                    reqwest::Url::parse("https://localhost").and_then(|base| base.join(value))
                } else {
                    reqwest::Url::parse(value)
                };
                if let Ok(url) = url {
                    if !url.username().is_empty() {
                        self.url_values
                            .push(Zeroizing::new(url.username().to_owned()));
                    }
                    if let Some(password) = url.password() {
                        self.url_values.push(Zeroizing::new(password.to_owned()));
                    }
                    for (key, value) in url.query_pairs() {
                        if is_secret_config_key(&key) && !value.is_empty() {
                            self.url_values.push(Zeroizing::new(value.into_owned()));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn matches(&self, predicate: impl Fn(&str) -> bool) -> bool {
        self.borrowed.iter().any(|secret| predicate(secret))
            || self
                .url_values
                .iter()
                .any(|secret| predicate(secret.as_str()))
    }

    fn contains(&self, public: &str) -> bool {
        self.matches(|secret| public.contains(secret))
    }

    // Short local usernames and keys often occur inside unrelated account
    // labels. Never apply this relaxation to untrusted discovery responses.
    pub(crate) fn contains_in_metadata(&self, public: &str) -> bool {
        self.matches(|secret| {
            if secret.len() < 4 {
                public.trim() == secret
            } else {
                public.contains(secret)
            }
        })
    }
}

fn stock_voices(id: &str) -> Vec<ProviderVoice> {
    let stock: &[(&str, &str, &str, &str)] = match speech_id(id) {
        "kokoro-local" => &[
            ("af_heart", "Heart", "en-US", "English (US)"),
            ("af_alloy", "Alloy", "en-US", "English (US)"),
            ("af_aoede", "Aoede", "en-US", "English (US)"),
            ("af_bella", "Bella", "en-US", "English (US)"),
            ("af_jessica", "Jessica", "en-US", "English (US)"),
            ("af_kore", "Kore", "en-US", "English (US)"),
            ("af_nicole", "Nicole", "en-US", "English (US)"),
            ("af_nova", "Nova", "en-US", "English (US)"),
            ("af_river", "River", "en-US", "English (US)"),
            ("af_sarah", "Sarah", "en-US", "English (US)"),
            ("af_sky", "Sky", "en-US", "English (US)"),
            ("am_adam", "Adam", "en-US", "English (US)"),
            ("am_echo", "Echo", "en-US", "English (US)"),
            ("am_eric", "Eric", "en-US", "English (US)"),
            ("am_fenrir", "Fenrir", "en-US", "English (US)"),
            ("am_liam", "Liam", "en-US", "English (US)"),
            ("am_michael", "Michael", "en-US", "English (US)"),
            ("am_onyx", "Onyx", "en-US", "English (US)"),
            ("am_puck", "Puck", "en-US", "English (US)"),
            ("am_santa", "Santa", "en-US", "English (US)"),
            ("bf_emma", "Emma", "en-GB", "English (UK)"),
            ("bf_isabella", "Isabella", "en-GB", "English (UK)"),
            ("bm_george", "George", "en-GB", "English (UK)"),
            ("bm_lewis", "Lewis", "en-GB", "English (UK)"),
            ("bf_alice", "Alice", "en-GB", "English (UK)"),
            ("bf_lily", "Lily", "en-GB", "English (UK)"),
            ("bm_daniel", "Daniel", "en-GB", "English (UK)"),
            ("bm_fable", "Fable", "en-GB", "English (UK)"),
        ],
        "ming3-local" => &[
            ("US_Emma", "US Emma", "en-US", "English (US)"),
            ("US_James", "US James", "en-US", "English (US)"),
            ("US_Stella", "US Stella", "en-US", "English (US)"),
            ("UK_George", "UK George", "en-GB", "English (UK)"),
            ("UK_Charlotte", "UK Charlotte", "en-GB", "English (UK)"),
        ],
        _ => &[],
    };
    stock
        .iter()
        .map(|(id, name, code, title)| ProviderVoice {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            languages: vec![VoiceLanguage {
                code: (*code).to_owned(),
                title: (*title).to_owned(),
            }],
            compatible_models: Vec::new(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_store::Database;
    use serde_json::json;

    fn decision(key: &str, validated: bool, stamp: Option<i64>) -> Value {
        let mut entry = json!({
            "instanceId": key,
            "validated": validated,
            "validationBypassed": false,
            "hash": config_hash(&json!({"model":"m"})),
        });
        if let Some(stamp) = stamp {
            entry["lastValidated"] = json!(stamp);
        }
        entry
    }

    #[test]
    fn independent_database_handles_preserve_both_the_first_success_and_the_second_bypass() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("airi.sqlite");
        let first = SettingsRepo::new(Database::open(&path).unwrap());
        let second = SettingsRepo::new(Database::open(&path).unwrap());
        let success = decision("openai:one", true, Some(1000));
        let mut bypass = decision("ollama:two", false, Some(2000));
        bypass["validationBypassed"] = json!(true);
        ValidationSnapshot::load(&first)
            .unwrap()
            .record(&first, "openai:one", Some(success))
            .unwrap();
        ValidationSnapshot::load(&second)
            .unwrap()
            .record(&second, "ollama:two", Some(bypass))
            .unwrap();

        let stored = ValidationSnapshot::load(&first).unwrap();
        assert_eq!(stored.states.len(), 2);
        assert_eq!(stored.states["openai:one"]["validated"], true);
        assert_eq!(stored.states["openai:one"]["validationBypassed"], false);
        assert_eq!(stored.states["ollama:two"]["validated"], false);
        assert_eq!(stored.states["ollama:two"]["validationBypassed"], true);
    }

    #[test]
    fn validation_merge_orders_decisions_and_preserves_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let settings = SettingsRepo::new(Database::open(&dir.path().join("airi.sqlite")).unwrap());
        let key = "openai:*";
        settings
            .set(
                VALIDATION_KEY,
                &json!({
                    "openai:*": {"marker":1}, "ollama:local": {"marker":2}
                }),
            )
            .unwrap();
        let load = || ValidationSnapshot::load(&settings).unwrap();
        let record = |key: &str, valid, stamp| {
            load().record(&settings, key, Some(decision(key, valid, stamp)))
        };
        record(key, true, Some(1000)).unwrap();
        let stored = load();
        assert_eq!(stored.states.len(), 2);
        assert_eq!(stored.states[key]["instanceId"], key);
        assert_eq!(stored.states[key]["lastValidated"], 1000);
        assert_eq!(stored.states["ollama:local"]["marker"], 2);

        record(key, false, Some(2000)).unwrap();
        let before = load();
        assert!(matches!(
            record(key, true, Some(1000)),
            Err(ProviderToolsError::Superseded)
        ));
        let after = load();
        assert_eq!(after.stamp, before.stamp);
        assert_eq!(after.states, before.states);
        record(key, true, Some(2000)).unwrap();
        assert_eq!(load().states[key]["validated"], true);
        assert!(matches!(
            record(key, false, Some(1000)),
            Err(ProviderToolsError::Superseded)
        ));
        record(key, false, Some(3000)).unwrap();
        assert_eq!(load().states[key]["validated"], false);
        record("never-seen:*", true, Some(1)).unwrap();
        assert_eq!(load().states["never-seen:*"]["lastValidated"], 1);
        record(key, true, None).unwrap();
        assert!(load().states[key].get("lastValidated").is_none());
        record(key, false, Some(1000)).unwrap();
        assert_eq!(load().states[key]["lastValidated"], 1000);
        assert_eq!(load().states["ollama:local"]["marker"], 2);
    }

    #[test]
    fn validation_cas_retries_siblings_but_not_competing_decisions_or_storage_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("airi.sqlite");
        let db = Database::open(&path).unwrap();
        db.with_connection(|connection| {
            connection.busy_timeout(Duration::ZERO)?;
            Ok(())
        })
        .unwrap();
        let settings = SettingsRepo::new(db);
        let writer = rusqlite::Connection::open(path).unwrap();
        let key = "openai:*";
        let load = || ValidationSnapshot::load(&settings).unwrap();
        let stale = load();
        settings
            .set(
                VALIDATION_KEY,
                &json!({"ollama:local":{"validationBypassed":true}}),
            )
            .unwrap();
        stale
            .record(&settings, key, Some(decision(key, true, None)))
            .unwrap();
        let stored = load();
        assert_eq!(stored.states[key]["validated"], true);
        assert_eq!(stored.states["ollama:local"]["validationBypassed"], true);
        load()
            .record(&settings, key, Some(decision(key, false, None)))
            .unwrap();
        assert!(matches!(
            stored.record(&settings, key, Some(decision(key, true, Some(3000)))),
            Err(ProviderToolsError::Superseded)
        ));
        assert_eq!(load().states[key]["validated"], false);

        // A stale snapshot would reload the changed slot and return Superseded.
        // A real lock must instead propagate immediately as a storage failure.
        let stale = load();
        load()
            .record(&settings, key, Some(decision(key, true, None)))
            .unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(matches!(
            stale.record(&settings, key, Some(decision(key, false, None))),
            Err(ProviderToolsError::Storage)
        ));
        writer.execute_batch("ROLLBACK").unwrap();
        let stale = load();
        assert_eq!(stale.states[key]["validated"], true);
        let pending = load();
        writer
            .execute(
                "UPDATE settings SET value = '{', updated_at = updated_at + 1 WHERE key = ?1",
                [VALIDATION_KEY],
            )
            .unwrap();
        assert!(matches!(
            stale.record(&settings, key, Some(decision(key, false, None))),
            Err(ProviderToolsError::Storage)
        ));
        let raw: String = writer
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [VALIDATION_KEY],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raw, "{");
        writer.execute_batch("DROP TABLE settings").unwrap();
        assert!(matches!(
            pending.record(&settings, key, Some(decision(key, false, None))),
            Err(ProviderToolsError::Storage)
        ));
    }
}
