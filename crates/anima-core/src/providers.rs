// SPDX-License-Identifier: MIT
//! Provider resolution from the environment and the providers table.
//!
//! Shared by the daemon chat pipeline so every surface picks the same
//! provider when it must answer "which provider would a send go through".
//! The `AIRI_SLINT_*` env names below are legacy names kept for
//! compatibility with existing deployments.

use crate::settings::{
    ChatProviderSettings, ConsciousnessSettings, HearingSettings, SettingsSection, SpeechSettings,
    VisionSettings,
};
use anima_llm::ProviderConfig;
use anima_store::{ProviderKind, ProviderRepo, StoredProvider};
use rusqlite::{params, OptionalExtension};
use std::ops::Range;

/// Former provider families and their saved aliases are reserved. Some were
/// stored as OpenAI-compatible, so checking the protocol tag alone would
/// silently turn an old account into a custom endpoint. Never match models,
/// instance names, URLs, or substrings of a custom provider's name here.
pub fn is_retired_provider_id(id: &str) -> bool {
    let family = id.split_once(':').map_or(id, |(family, _)| family).trim();
    [
        "amazon-bedrock",
        "aws-bedrock",
        "bedrock",
        "anthropic",
        "google",
        "google-gemini",
        "gemini",
        "google-generative-ai",
        "typesafe-ai",
        "elevenlabs",
        "elevenlabs-native",
        "minimax-speech",
        "mimo-audio-speech",
        "google-gemini-audio-speech",
        "aws-polly-tts",
        "microsoft-speech",
        "azure-speech",
        "deepgram-tts",
        "alibaba-cloud-model-studio",
        "volcengine",
        "deepgram",
        "deepgram-transcription",
        "aliyun",
        "aliyun-nls",
        "aliyun-nls-transcription",
        "browser",
        "browser-web-speech-api",
        "mimo-audio-transcription",
    ]
    .iter()
    .any(|retired| family.eq_ignore_ascii_case(retired))
}

/// Check family and stored protocol without loading account credentials.
/// Enablement and the requested modality's capabilities are separate gates.
pub fn is_supported_provider_identity(id: &str, kind: ProviderKind) -> bool {
    matches!(
        kind,
        ProviderKind::OpenAiCompatible | ProviderKind::LocalServer
    ) && !id.trim().is_empty()
        && !is_retired_provider_id(id)
}

/// Whether this saved account belongs to a supported provider and protocol.
pub fn is_supported_provider(row: &StoredProvider) -> bool {
    is_supported_provider_identity(&row.id, row.kind)
}

/// Validate a base URL before a provider-specific path is appended. A URL
/// carrying inline credentials, a query or a fragment is not such a base.
pub(crate) fn provider_endpoint(base: &str) -> Option<reqwest::Url> {
    let base = base.trim();
    let (_, rest) = base.split_once("://")?;
    if rest.starts_with('/') || base.contains('\\') || base.chars().any(char::is_control) {
        return None;
    }
    let url = reqwest::Url::parse(base).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

/// Canonical HTTP(S) origin for comparing two valid saved endpoints. Default
/// ports are implicit. Never treat two invalid URLs as a match or log origins.
pub fn provider_endpoint_origin(base: &str) -> Option<String> {
    Some(provider_endpoint(base)?.origin().ascii_serialization())
}

/// Local speech overrides may address only the supported loopback hosts.
pub fn provider_endpoint_is_loopback(base: &str) -> bool {
    provider_endpoint(base)
        .is_some_and(|url| matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
}

/// Environment variable naming the provider id to use.
pub const ENV_PROVIDER: &str = "AIRI_SLINT_PROVIDER";
/// Environment variable for the API key of the env-selected provider.
pub const ENV_API_KEY: &str = "AIRI_SLINT_API_KEY";
/// Environment variable for the base URL of the env-selected provider.
pub const ENV_BASE_URL: &str = "AIRI_SLINT_BASE_URL";
/// Environment variable for the model of the env-selected provider.
pub const ENV_MODEL: &str = "AIRI_SLINT_MODEL";

/// Substring matches in a normalized config key. Public so the read-only
/// `vault.secret_key_policy` RPC can report the exact policy without clients
/// hand-maintaining a copy. Patterns only — never stored key names or values.
pub const SECRET_CONFIG_KEY_SUBSTRINGS: &[&str] = &[
    "apikey",
    "awsaccesskeyid",
    "authheader",
    "authorization",
    "secret",
    "password",
    "credential",
    "bearer",
];

/// Suffix matches in a normalized config key. See
/// [`SECRET_CONFIG_KEY_SUBSTRINGS`] for the exposure contract.
pub const SECRET_CONFIG_KEY_SUFFIXES: &[&str] = &["token", "key"];

/// TS `isSecretConfigKey`: normalized names ending in `key`/`token` or
/// containing an auth word are secrets. Used to keep pooled/system-row
/// credentials out of thin-client replies (`toSafeSystemRow` in the TS
/// reference) and to stop a PATCH from rotating a managed secret.
pub fn is_secret_config_key(key: &str) -> bool {
    let normalized = normalize_config_key(key);
    SECRET_CONFIG_KEY_SUBSTRINGS
        .iter()
        .any(|s| normalized.contains(s))
        || SECRET_CONFIG_KEY_SUFFIXES
            .iter()
            .any(|s| normalized.ends_with(s))
}

/// Match wire (`apiKey`) and stored (`api_key`) spellings of the same key.
fn normalize_config_key(key: &str) -> String {
    key.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Normalized substrings for storage keys that carry credentials but do not
/// use the config-key spellings above (id-shaped keys, OAuth flows, TLS
/// material, ...). Shapes only — never a stored key name, value or config blob.
pub const SECRET_STORAGE_KEY_SUBSTRINGS: &[&str] = &[
    "accountid",
    "freehub",
    "keyid",
    "keypair",
    "mcpconfig",
    "oauth",
    "tlsconfig",
    "verifier",
];

/// Case-insensitive prefixes whose whole branch is credential-bearing.
/// Same exposure contract as [`SECRET_STORAGE_KEY_SUBSTRINGS`].
pub const SECRET_STORAGE_KEY_PREFIXES: &[&str] = &[
    // Only the credential-bearing leaves of these branches are secret: a
    // whole-branch rule would drop ordinary roster/server-args on backup.
    // `settings/mcp/server-args` therefore stays syncable as a key. Its
    // *values* are handled value-aware, not key-excluded: secret-flag argv
    // values are scrubbed at export via [`mask_argv`] (daemon read masking
    // uses the same masker), so only the credential half is redacted while
    // the flag, command, ports and paths survive.
    "local:peers/device-keypair",
    "local:providers",
    "settings/credentials/",
    "settings/free-hub/",
    "settings/mcp/config",
];

/// Match the storage-key half of the backup/sync exclusion policy. Normalizes
/// like config keys so `key-id` and `keyId` hit the same published pattern.
pub fn is_secret_storage_key(key: &str) -> bool {
    let normalized = normalize_config_key(key);
    let lowercase = key.to_ascii_lowercase();
    SECRET_STORAGE_KEY_SUBSTRINGS
        .iter()
        .any(|s| normalized.contains(s))
        || SECRET_STORAGE_KEY_PREFIXES
            .iter()
            .any(|p| lowercase.starts_with(p))
}

/// Full exclusion policy for unencrypted backup/sync: config-shaped secrets
/// plus storage-key shapes. Shared with the read-only policy verb so TS never
/// hand-maintains the tree again.
pub fn is_secret_key(key: &str) -> bool {
    is_secret_config_key(key) || is_secret_storage_key(key)
}

/// Recursively strip secret-shaped keys from a provider config value.
pub fn strip_secret_config_keys(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .filter(|(key, _)| !is_secret_config_key(key))
                .map(|(key, v)| (key.clone(), strip_secret_config_keys(v)))
                .collect(),
        ),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(strip_secret_config_keys).collect())
        }
        other => other.clone(),
    }
}

/// Merge an incoming config patch while preserving stored credential-shaped
/// keys. A client cannot overwrite a managed secret by echoing its key.
pub fn merge_config_preserving_secrets(
    existing: &serde_json::Map<String, serde_json::Value>,
    incoming: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    let mut merged = incoming.clone();
    for (key, value) in existing {
        if is_secret_config_key(key) {
            merged.insert(key.clone(), value.clone());
        }
    }
    serde_json::Value::Object(merged)
}

/// Merge an explicit rotation patch: an incoming secret-shaped key replaces
/// the stored key with the same normalized name (wire camelCase and stored
/// snake_case are the same key). Unmentioned credentials stay protected.
pub fn merge_config_rotating_secrets(
    existing: &serde_json::Map<String, serde_json::Value>,
    incoming: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    // A rotation changes a known credential; it does not introduce a new one.
    let mut merged: serde_json::Map<String, serde_json::Value> = incoming
        .iter()
        .filter(|(k, _)| {
            !is_secret_config_key(k)
                || existing
                    .keys()
                    .any(|stored| normalize_config_key(stored) == normalize_config_key(k))
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (key, value) in existing {
        if !is_secret_config_key(key) {
            continue;
        }
        let normalized = normalize_config_key(key);
        if let Some((incoming_key, _)) = incoming.iter().find(|(k, v)| {
            is_secret_config_key(k) && normalize_config_key(k) == normalized && !v.is_null()
        }) {
            // Keep the existing spelling so a rotation never creates a second
            // secret field with a different name.
            merged.remove(incoming_key);
            merged.insert(key.clone(), incoming[incoming_key].clone());
        } else {
            merged.insert(key.clone(), value.clone());
        }
    }
    serde_json::Value::Object(merged)
}

/// Placeholder returned instead of secret argv values. Sending it back in a
/// `settings.set` PATCH keeps the stored credential instead of rotating it.
pub const MCP_SECRET_MASK: &str = "********";

/// Normalized substrings that mark a CLI flag name as credential-bearing
/// beyond the config-key policy (e.g. `--auth`, `--bearer`). Patterns only —
/// never stored values. Public so `vault.secret_key_policy` can publish the
/// exact rule the masker uses.
pub const SECRET_ARGV_FLAG_SUBSTRINGS: &[&str] = &[
    "auth",
    "authorization",
    "bearer",
    "token",
    "secret",
    "password",
    "credential",
    "apikey",
];

/// Whether a CLI flag name is credential-bearing. Broader than
/// [`is_secret_config_key`] because MCP/ACP args may use `--auth` /
/// `--bearer` spellings that are not config keys, but inline credentials
/// still leak. The single implementation shared by daemon read masking and
/// the published policy reply.
pub fn secret_arg_flag(flag: &str) -> bool {
    if is_secret_config_key(flag) {
        return true;
    }
    let normalized = normalize_config_key(flag);
    SECRET_ARGV_FLAG_SUBSTRINGS
        .iter()
        .any(|needle| normalized.contains(needle))
}

/// Alias under the policy verb's vocabulary: same predicate as
/// [`secret_arg_flag`], named for `argv_secret_flags` readers.
pub fn is_secret_argv_flag(flag: &str) -> bool {
    secret_arg_flag(flag)
}

/// Whether a whole argv element is a credential-bearing flag waiting for
/// its value (`--token`, `--api-key`, ...). The flag itself is kept so the
/// config stays recognizable; the following element carries the secret.
pub fn is_bare_secret_flag(arg: &str) -> bool {
    arg.starts_with('-')
        && arg.len() > 1
        && !arg.contains('=')
        && !arg.chars().any(char::is_whitespace)
        && secret_arg_flag(arg)
}

/// Split a leading flag token from the rest of a single-string argument
/// (`--auth secret` -> (`--auth`, `secret`)). Only a leading dash flag is
/// considered, so paths and subcommands are never mistaken for flags.
pub fn leading_flag_arg(arg: &str) -> Option<(&str, &str)> {
    if !arg.starts_with('-') {
        return None;
    }
    let idx = arg.find(char::is_whitespace)?;
    let (flag, rest) = arg.split_at(idx);
    if flag.len() < 2 {
        return None;
    }
    Some((flag, rest.trim_start()))
}

/// Whether `value` is exactly an env-var reference (`${NAME}`: starts `${`,
/// ends `}`, non-empty inner, no nested `}`). No in-tree expansion exists,
/// so the literal reference is non-secret and passes through the masker.
fn is_env_var_ref(value: &str) -> bool {
    value.len() > 3
        && value.starts_with("${")
        && value.ends_with('}')
        && !value[2..value.len() - 1].contains('}')
}

/// Mask the credential half of a secret-shaped CLI argument (`--token=…`,
/// `--api-key=…`). The flag name is kept so the argument stays recognizable
/// for editing; only the value is replaced.
///
/// A bare positional value has no flag to key on and is left alone: masking
/// every string would also wipe paths, subcommands and tool names. A value
/// that is exactly `${VAR}` is never masked, in any form.
pub fn mask_secret_arg(arg: &str) -> String {
    // `key=value` (or `--flag=value`) form: keep the flag, mask the value.
    if let Some((flag, value)) = arg.split_once('=') {
        if !value.is_empty() && !is_env_var_ref(value) && secret_arg_flag(flag) {
            return format!("{flag}={MCP_SECRET_MASK}");
        }
        // Even when the flag is not itself secret-shaped, a `bearer …` value
        // is credential material.
        let lower_value = value.to_ascii_lowercase();
        if lower_value.starts_with("bearer ") || lower_value == "bearer" {
            return format!("{}={}", flag, MCP_SECRET_MASK);
        }
        return arg.to_string();
    }
    // Space-separated bearer token, e.g. `Authorization: Bearer abc`.
    let lower = arg.to_ascii_lowercase();
    if let Some(idx) = lower.find("bearer ") {
        let end = idx + "bearer ".len();
        if end < arg.len() {
            return format!("{}{}", &arg[..end], MCP_SECRET_MASK);
        }
    }
    // Space-separated secret flag in one string, e.g. `--api-key secret`.
    if let Some((flag, value)) = leading_flag_arg(arg) {
        if !value.is_empty() && !is_env_var_ref(value) && secret_arg_flag(flag) {
            return format!("{flag} {MCP_SECRET_MASK}");
        }
    }
    arg.to_string()
}

/// Stateful argv masking shared by MCP `args` and ACP agent args: a bare
/// credential flag (`--token`) masks the following element, secret-shaped
/// single elements mask via [`mask_secret_arg`], everything else (including
/// non-strings, delegated to `non_string`) passes through untouched. A
/// following element that is exactly `${VAR}` stays verbatim.
pub fn mask_argv<F>(items: &[serde_json::Value], non_string: F) -> Vec<serde_json::Value>
where
    F: Fn(&serde_json::Value) -> serde_json::Value,
{
    let mut masked = Vec::with_capacity(items.len());
    let mut mask_next = false;
    for item in items {
        if mask_next {
            if let Some(arg) = item.as_str() {
                mask_next = false;
                masked.push(serde_json::Value::String(if is_env_var_ref(arg) {
                    arg.to_string()
                } else {
                    MCP_SECRET_MASK.to_string()
                }));
                continue;
            }
        }
        mask_next = false;
        match item.as_str() {
            Some(arg) if is_bare_secret_flag(arg) => {
                mask_next = true;
                masked.push(item.clone());
            }
            Some(arg) => masked.push(serde_json::Value::String(mask_secret_arg(arg))),
            None => masked.push(non_string(item)),
        }
    }
    masked
}

/// Infix of the single primary instance every provider has (`providerId:*`).
/// Legacy single-slot callers keep addressing state through this row.
pub const PRIMARY_INSTANCE_INFIX: &str = "*";

/// TS `cleanInfix`: normalize an instance id that may already be a full
/// `<providerId>:<instanceId>` key. Missing, empty or primary infixes resolve
/// to [`PRIMARY_INSTANCE_INFIX`]; repeated provider prefixes are peeled once
/// each so a dirty key cannot nest the provider id. The result addresses a
/// secret-bearing row — never log provider credentials alongside it.
pub fn clean_instance_infix(provider_id: &str, instance_id: Option<&str>) -> String {
    let Some(mut clean) = instance_id.filter(|id| !id.is_empty()) else {
        return PRIMARY_INSTANCE_INFIX.to_string();
    };
    if clean == PRIMARY_INSTANCE_INFIX {
        return PRIMARY_INSTANCE_INFIX.to_string();
    }
    let prefix = format!("{provider_id}:");
    while let Some(rest) = clean.strip_prefix(&prefix) {
        clean = rest;
    }
    if clean.is_empty() {
        PRIMARY_INSTANCE_INFIX.to_string()
    } else {
        clean.to_string()
    }
}

/// The provider a send would go through.
#[derive(Debug, Clone)]
pub struct ProviderResolution {
    /// Provider id (e.g. `openai`).
    pub id: String,
    /// Provider config (api key, base URL, model, extra options).
    pub config: ProviderConfig,
    /// Model, mirroring `config.model` for label display.
    pub model: String,
}

impl ProviderResolution {
    /// `id` when no model is configured, else `id · model`.
    pub fn label(&self) -> String {
        if self.model.trim().is_empty() {
            self.id.clone()
        } else {
            format!("{} · {}", self.id, self.model.trim())
        }
    }
}

/// Resolve the provider: env override first, then the first enabled row in
/// the providers table. `rows` are the caller's own listing (fetched from
/// `ProviderRepo` or injected in tests); the env is passed as an
/// `std::env::var`-shaped function so tests never touch the process env.
///
/// Returns `None` when nothing is configured — callers decide what "nothing
/// configured" means for them (e.g. surface a not-configured error).
pub fn resolve_provider(
    env: impl Fn(&str) -> Option<String>,
    rows: &[StoredProvider],
) -> Option<ProviderResolution> {
    resolve_provider_selection(env, rows, "", "")
}

/// Parse a canonical execution selector after trimming the whole input.
/// A bare family follows its primary/default (`None`); `family:*` explicitly
/// addresses the default (`Some("")`); any other suffix names an exact row.
/// Reject padding, empty components and repeated family prefixes rather than
/// repairing them into another account. This does not confer eligibility.
pub fn selection_parts(selector: &str) -> Option<(&str, Option<&str>)> {
    if selector.is_empty() || selector.trim() != selector {
        return None;
    }
    let Some((family, instance)) = selector.split_once(':') else {
        return Some((selector, None));
    };
    if family.is_empty() || family.trim_end() != family || instance.is_empty() {
        return None;
    }
    let instance = if instance == PRIMARY_INSTANCE_INFIX {
        ""
    } else {
        instance
    };
    canonical_instance(family, instance).then_some((family, Some(instance)))
}

// The storage spelling of the default is empty. A physical `*` cannot be
// addressed separately from that default by the execution selector grammar.
fn canonical_instance(family: &str, instance: &str) -> bool {
    instance != PRIMARY_INSTANCE_INFIX
        && instance.trim() == instance
        && !instance
            .strip_prefix(family)
            .is_some_and(|s| s.starts_with(':'))
}

// Choose the account before checking eligibility: a disabled or retired
// primary must never promote a sibling.
fn selected_row<'a>(rows: &'a [StoredProvider], selector: &str) -> Option<&'a StoredProvider> {
    let (family, instance) = selection_parts(selector)?;
    let row = if let Some(instance) = instance {
        rows.iter()
            .find(|p| p.id == family && p.instance_id == instance)?
    } else {
        rows.iter()
            .find(|p| p.id == family && p.is_primary)
            .or_else(|| {
                rows.iter()
                    .find(|p| p.id == family && p.instance_id.is_empty())
            })?
    };
    (row.enabled && is_supported_provider(row)).then_some(row)
}

#[derive(Debug, thiserror::Error)]
#[error("provider unavailable")]
pub(crate) struct ProviderUnavailable;

/// Read only the selected account, never the other providers' credentials.
/// `None` means no account for a bare id, where a registered client or local
/// engine can stand alone. A rejected or missing exact selection is an error.
pub(crate) fn selected_account(
    repo: &ProviderRepo,
    selector: &str,
) -> Result<Option<StoredProvider>, ProviderUnavailable> {
    if is_retired_provider_id(selector) {
        return Err(ProviderUnavailable);
    }
    let (family, instance) = selection_parts(selector).ok_or(ProviderUnavailable)?;
    let row = match instance {
        Some(instance) => repo
            .get_instance(family, instance)
            .map_err(|_| ProviderUnavailable)?
            .ok_or(ProviderUnavailable)?,
        None => {
            let Some(row) = repo.get(family).map_err(|_| ProviderUnavailable)? else {
                return Ok(None);
            };
            if !row.is_primary && !row.instance_id.is_empty() {
                return Err(ProviderUnavailable);
            }
            row
        }
    };
    if !row.enabled || !is_supported_provider(&row) {
        return Err(ProviderUnavailable);
    }
    Ok(Some(row))
}

/// Value-free failure of an account deletion and its dependent selector pins.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DeleteError {
    /// The requested identity, reviewed revision or a dependent selector is unsafe.
    #[error("provider configuration is unavailable")]
    InvalidConfiguration,
    /// The store could not commit all changes.
    #[error("provider storage is unavailable")]
    Storage,
}

/// Post-commit information for the owning host's clock, caches and notifications.
#[derive(Debug)]
pub struct DeleteReceipt {
    /// Greatest revision removed, including all instances in a family delete.
    pub max_deleted_at: i64,
    /// Settings sections whose stored selectors actually changed.
    pub changed_keys: Vec<&'static str>,
    /// Exact stored instance suffixes; the default is the empty string.
    pub deleted_instances: Vec<String>,
}

/// Delete one exact account (`Some("")` for the default), or a whole family
/// (`None`). A reviewed operation requires an exact account and a matching
/// positive revision. Only an unguarded missing target returns `Ok(None)`.
///
/// Determine the original bare owner before removing anything. A deleted
/// owner's bare selectors become explicit references to the missing row;
/// they must never authorize a sibling or an implicit local engine instead.
pub fn delete_provider(
    core: &crate::AppCore,
    id: &str,
    instance: Option<&str>,
    expected: Option<i64>,
) -> Result<Option<DeleteReceipt>, DeleteError> {
    if !matches!(selection_parts(id), Some((_, None)))
        || is_retired_provider_id(id)
        || instance.is_some_and(|suffix| !canonical_instance(id, suffix))
        || expected.is_some_and(|stamp| stamp <= 0 || instance.is_none())
    {
        return Err(DeleteError::InvalidConfiguration);
    }
    core.db.with_connection(|conn| {
        let tx = conn.unchecked_transaction()?;
        let mut receipt = DeleteReceipt {
            max_deleted_at: i64::MIN,
            changed_keys: Vec::new(),
            deleted_instances: Vec::new(),
        };
        let mut primary = None;
        let mut has_default = false;
        {
            // No provider configuration, label or credentials are needed here.
            let mut statement = tx.prepare(
                "SELECT instance_id, kind, updated_at, is_primary FROM providers WHERE id = ?1",
            )?;
            let mut rows = statement.query([id])?;
            while let Some(row) = rows.next()? {
                let suffix = row.get_ref(0)?.as_str()?;
                let is_primary: bool = row.get(3)?;
                if is_primary {
                    if primary.is_some() || !canonical_instance(id, suffix) {
                        return Err(DeleteError::InvalidConfiguration.into());
                    }
                    primary = Some(suffix.to_owned());
                }
                has_default |= suffix.is_empty();
                if suffix == PRIMARY_INSTANCE_INFIX && instance == Some("") {
                    return Err(DeleteError::InvalidConfiguration.into());
                }
                if instance.is_some_and(|selected| selected != suffix) {
                    continue;
                }
                let raw_kind = row.get_ref(1)?.as_str()?.trim_matches('"');
                let kind = serde::Deserialize::deserialize(
                    serde::de::value::StrDeserializer::<serde::de::value::Error>::new(raw_kind),
                ).map_err(|_| DeleteError::InvalidConfiguration)?;
                let stamp = row.get(2)?;
                if !canonical_instance(id, suffix) || !is_supported_provider_identity(id, kind)
                    || expected.is_some_and(|reviewed| reviewed != stamp)
                {
                    return Err(DeleteError::InvalidConfiguration.into());
                }
                receipt.max_deleted_at = receipt.max_deleted_at.max(stamp);
                receipt.deleted_instances.push(suffix.to_owned());
            }
        }
        if receipt.deleted_instances.is_empty() {
            return if expected.is_some() {
                Err(DeleteError::InvalidConfiguration.into())
            } else {
                Ok(None)
            };
        }
        let deleted = tx.execute(
            "DELETE FROM providers WHERE id = ?1 AND (?2 IS NULL OR instance_id = ?2)
             AND (?3 IS NULL OR updated_at = ?3)",
            params![id, instance, expected],
        )?;
        if deleted != receipt.deleted_instances.len() {
            return Err(DeleteError::Storage.into());
        }
        let owner = primary.as_deref().or(has_default.then_some(""));
        if let Some(owner) = owner.filter(|owner| instance.is_none_or(|suffix| suffix == *owner)) {
            let suffix = if owner.is_empty() { PRIMARY_INSTANCE_INFIX } else { owner };
            let pinned = serde_json::to_string(&format!("{id}:{suffix}"))?;
            let now = crate::now_ms();
            for key in [ChatProviderSettings::KEY, ConsciousnessSettings::KEY, SpeechSettings::KEY,
                HearingSettings::KEY, VisionSettings::KEY] {
                let raw: Option<String> = tx.query_row(
                    "SELECT value FROM settings WHERE key = ?1", [key], |row| row.get(0),
                ).optional()?;
                let implicit = key == HearingSettings::KEY && id == "whisper-local";
                if raw.is_none() && !implicit {
                    continue;
                }
                let Some(value) = pin_selectors(raw.as_deref().unwrap_or("{}"), id, &pinned,
                    key == SpeechSettings::KEY, implicit)? else { continue; };
                let changed = tx.execute(
                    "INSERT INTO settings(key, value, updated_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at
                     WHERE settings.updated_at <= excluded.updated_at",
                    params![key, value, now],
                )?;
                if changed != 1 {
                    return Err(DeleteError::Storage.into());
                }
                receipt.changed_keys.push(key);
            }
        }
        tx.commit()?;
        Ok(Some(receipt))
    }).map_err(|error| error.downcast().unwrap_or(DeleteError::Storage))
}

// Walk the original tokens of an already validated JSON object or array. Serde
// handles quoted/escaped keys and nested values; only selected strings change,
// leaving vendor fields, whitespace and numeric spellings byte-for-byte intact.
fn visit_members(
    source: &str,
    mut visit: impl FnMut(&str, Range<usize>) -> Result<(), DeleteError>,
) -> Result<(), DeleteError> {
    let trimmed = source.trim_start();
    let object = trimmed.starts_with('{');
    if !object && !trimmed.starts_with('[') {
        return Err(DeleteError::InvalidConfiguration);
    }
    let mut rest = trimmed[1..].trim_start();
    while !rest.starts_with(['}', ']']) {
        let field = if object {
            let mut keys = serde_json::Deserializer::from_str(rest).into_iter::<String>();
            let field = keys
                .next()
                .and_then(Result::ok)
                .ok_or(DeleteError::InvalidConfiguration)?;
            rest = rest[keys.byte_offset()..]
                .trim_start()
                .strip_prefix(':')
                .ok_or(DeleteError::InvalidConfiguration)?
                .trim_start();
            field
        } else {
            String::new()
        };
        let mut values =
            serde_json::Deserializer::from_str(rest).into_iter::<serde::de::IgnoredAny>();
        values
            .next()
            .and_then(Result::ok)
            .ok_or(DeleteError::InvalidConfiguration)?;
        let start = source.len() - rest.len();
        let end = start + values.byte_offset();
        visit(&field, start..end)?;
        let tail = source[end..].trim_start();
        let Some(next) = tail.strip_prefix(',') else {
            break;
        };
        rest = next.trim_start();
    }
    Ok(())
}

// Follow the editor's existing lossless-write policy on every affected row.
fn ambiguous_number(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Number(n) if n.is_f64() => n
            .as_f64()
            .is_some_and(|v| v <= i64::MIN as f64 || v >= u64::MAX as f64),
        serde_json::Value::Object(map) => map.values().any(ambiguous_number),
        serde_json::Value::Array(values) => values.iter().any(ambiguous_number),
        _ => false,
    }
}

fn pin_selectors(
    source: &str,
    family: &str,
    pinned: &str,
    speech: bool,
    implicit_hearing: bool,
) -> Result<Option<String>, DeleteError> {
    let raw: serde_json::Value =
        serde_json::from_str(source).map_err(|_| DeleteError::InvalidConfiguration)?;
    let object = raw.as_object().ok_or(DeleteError::InvalidConfiguration)?;
    let active = match object.get("activeProvider") {
        None => "",
        Some(serde_json::Value::String(value)) => value.trim(),
        Some(_) => return Err(DeleteError::InvalidConfiguration),
    };
    let pin_active = active == family || (active.is_empty() && implicit_hearing);
    let profiles = speech
        .then(|| object.get("voiceProfiles"))
        .flatten()
        .and_then(serde_json::Value::as_array);
    let bare_base = |profile: &serde_json::Value| {
        profile
            .get("baseProvider")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| value.trim() == family)
    };
    if !pin_active && !profiles.is_some_and(|profiles| profiles.iter().any(bare_base)) {
        return Ok(None);
    }
    if ambiguous_number(&raw) {
        return Err(DeleteError::InvalidConfiguration);
    }
    let mut spans = Vec::new();
    let mut seen_active = false;
    let mut seen_profiles = false;
    visit_members(source, |field, range| {
        if field == "activeProvider" {
            if seen_active {
                return Err(DeleteError::InvalidConfiguration);
            }
            seen_active = true;
            if pin_active {
                spans.push(range);
            }
        } else if field == "voiceProfiles" && profiles.is_some() {
            if seen_profiles {
                return Err(DeleteError::InvalidConfiguration);
            }
            seen_profiles = true;
            let mut items = profiles.into_iter().flatten();
            visit_members(&source[range.clone()], |_, item| {
                let profile = items.next().ok_or(DeleteError::InvalidConfiguration)?;
                if !bare_base(profile) {
                    return Ok(());
                }
                let offset = range.start + item.start;
                let mut seen = false;
                visit_members(&source[offset..range.start + item.end], |name, value| {
                    if name == "baseProvider" {
                        if seen {
                            return Err(DeleteError::InvalidConfiguration);
                        }
                        seen = true;
                        spans.push(offset + value.start..offset + value.end);
                    }
                    Ok(())
                })
            })?;
        }
        Ok(())
    })?;
    if pin_active && !seen_active {
        let end = source.trim_end().len() - 1;
        let comma = if object.is_empty() { "" } else { "," };
        return Ok(Some(format!(
            "{}{comma}\"activeProvider\":{pinned}{}",
            &source[..end],
            &source[end..]
        )));
    }
    let mut result = String::with_capacity(source.len());
    let mut copied = 0;
    for span in spans {
        result.push_str(&source[copied..span.start]);
        result.push_str(pinned);
        copied = span.end;
    }
    result.push_str(&source[copied..]);
    Ok(Some(result))
}

/// Resolve a provider from the daemon-owned active selection.
///
/// An active id (when non-empty) must name an enabled stored row; it takes
/// precedence over the env override and over row order. An active model
/// overrides the model stored in that row (credentials and base URL stay
/// with the row). Empty id/model defer to [`resolve_provider`] semantics.
/// A stale selection resolves to `None` — never silently to another provider.
pub fn resolve_provider_selection(
    env: impl Fn(&str) -> Option<String>,
    rows: &[StoredProvider],
    active_provider: &str,
    active_model: &str,
) -> Option<ProviderResolution> {
    let active_provider = active_provider.trim();
    if !active_provider.is_empty() {
        return resolve_stored(selected_row(rows, active_provider)?, active_model);
    }
    if let Some(id) = env(ENV_PROVIDER) {
        let id = id.trim();
        if !id.is_empty() {
            // An explicit environment override is family-scoped. Never fetch
            // its key for a retired family or an unavailable stored account.
            if is_retired_provider_id(id) || id.contains(':') {
                return None;
            }
            if rows.iter().any(|p| p.id == id) {
                selected_row(rows, id)?;
            }
            let config = ProviderConfig {
                api_key: env(ENV_API_KEY),
                base_url: env(ENV_BASE_URL),
                model: env(ENV_MODEL),
                extra_json: Default::default(),
            };
            let model = config.model.clone().unwrap_or_default();
            return Some(ProviderResolution {
                id: id.to_owned(),
                config,
                model,
            });
        }
    }
    let provider = rows.iter().find(|p| p.enabled)?;
    if !is_supported_provider(provider) {
        return None;
    }
    resolve_stored(selected_row(rows, &provider.id)?, "")
}

fn resolve_stored(provider: &StoredProvider, active_model: &str) -> Option<ProviderResolution> {
    let config: ProviderConfig = serde::Deserialize::deserialize(&provider.config).ok()?;
    let model = if active_model.trim().is_empty() {
        config.model.clone().unwrap_or_default()
    } else {
        active_model.trim().to_owned()
    };
    Some(ProviderResolution {
        id: provider.id.clone(),
        config,
        model,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_store::StoredProvider;

    fn row(id: &str, enabled: bool, config: serde_json::Value) -> StoredProvider {
        StoredProvider {
            id: id.to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config,
            enabled,
            updated_at: 0,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        }
    }

    fn deletion_profile() -> (tempfile::TempDir, crate::AppCore) {
        let dir = tempfile::tempdir().unwrap();
        let db = anima_store::Database::open(&dir.path().join("accounts.sqlite")).unwrap();
        (dir, crate::AppCore::new(db))
    }

    fn saved_account(core: &crate::AppCore, family: &str, suffix: &str, primary: bool, stamp: i64) {
        let mut account = row(family, true, serde_json::json!({"model":"saved"}));
        account.is_primary = primary;
        account.instance_id = suffix.into();
        account.updated_at = stamp;
        core.provider_repo().upsert_instance(&account).unwrap();
    }

    fn seed_section(core: &crate::AppCore, key: &str, raw: &str, stamp: i64) {
        core.db
            .with_connection(|conn| {
                conn.execute(
                    "INSERT OR REPLACE INTO settings(key, value, updated_at) VALUES (?1, ?2, ?3)",
                    params![key, raw, stamp],
                )?;
                Ok(())
            })
            .unwrap();
    }

    fn section(core: &crate::AppCore, key: &str) -> (String, i64) {
        core.db
            .with_connection(|conn| {
                Ok(conn.query_row(
                    "SELECT value, updated_at FROM settings WHERE key = ?1",
                    [key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .unwrap()
    }

    #[test]
    fn reviewed_delete_rejects_stale_or_ambiguous_targets() {
        let (_dir, core) = deletion_profile();
        saved_account(&core, "openai", "", false, 8);
        saved_account(&core, "openai", "work", true, 9);
        let repo = core.provider_repo();
        let original = repo.list().unwrap();
        for (instance, stamp) in [
            (None, 9),
            (Some("work"), 8),
            (Some("work"), 0),
            (Some("missing"), 9),
            (Some("*"), 8),
            (Some(" work"), 9),
            (Some("openai:work"), 9),
        ] {
            assert_eq!(
                delete_provider(&core, "openai", instance, Some(stamp)).unwrap_err(),
                DeleteError::InvalidConfiguration
            );
        }
        assert_eq!(repo.list().unwrap(), original);
        let mut hidden = row("openai", true, serde_json::json!({}));
        hidden.instance_id = "archived".into();
        hidden.kind = ProviderKind::GoogleGemini;
        hidden.updated_at = 10;
        repo.upsert_instance(&hidden).unwrap();
        assert!(delete_provider(&core, "openai", None, None).is_err());
        assert!(delete_provider(&core, "openai", Some("archived"), Some(10)).is_err());
        let receipt = delete_provider(&core, "openai", Some("work"), Some(9))
            .unwrap()
            .unwrap();
        assert_eq!(receipt.deleted_instances, ["work"]);
        assert_eq!(receipt.max_deleted_at, 9);
        assert!(delete_provider(&core, "openai", Some("work"), Some(9)).is_err());
        assert!(delete_provider(&core, "openai", Some("work"), None)
            .unwrap()
            .is_none());
        assert_eq!(
            repo.get_instance("openai", "archived").unwrap(),
            Some(hidden)
        );
        saved_account(&core, "openai", "*", false, 11);
        assert!(delete_provider(&core, "openai", Some(""), Some(8)).is_err());
        assert!(repo.get_instance("openai", "").unwrap().is_some());
        assert!(repo.get_instance("openai", "*").unwrap().is_some());
    }

    #[test]
    fn family_delete_pins_only_original_owner_and_preserves_unrelated_json() {
        let (_dir, core) = deletion_profile();
        saved_account(&core, "demo", "", false, 99);
        saved_account(&core, "demo", "work", true, 15);
        saved_account(&core, "other", "", false, 100);
        let chat =
            r#"{ "active\u0050rovider" : " demo ", "opaque": [18446744073709551615, 0.1000] }"#;
        let mirror = r#"{"activeProvider":"other","id":18446744073709551617}"#;
        let speech = r#"{ "activeProvider":"virtual-audio-studio", "voiceProfiles":[{"baseProvider":"demo", "vendor":"demo"},{"baseProvider":"demo:*"}, {"baseProvider":"demo:archive"},{"baseProvider":" demo "},{}] }"#;
        let vision = r#"{"activeProvider":"demo:*"}"#;
        for (key, raw) in [
            (ChatProviderSettings::KEY, chat),
            (ConsciousnessSettings::KEY, mirror),
            (SpeechSettings::KEY, speech),
            (VisionSettings::KEY, vision),
        ] {
            seed_section(&core, key, raw, 7);
        }
        let mut receipt = delete_provider(&core, "demo", None, None).unwrap().unwrap();
        receipt.deleted_instances.sort();
        assert_eq!(receipt.deleted_instances, ["", "work"]);
        assert_eq!(receipt.max_deleted_at, 99);
        assert_eq!(
            receipt.changed_keys,
            [ChatProviderSettings::KEY, SpeechSettings::KEY]
        );
        assert_eq!(
            section(&core, ChatProviderSettings::KEY).0,
            chat.replace(" demo ", "demo:work")
        );
        assert_eq!(
            section(&core, ConsciousnessSettings::KEY),
            (mirror.to_owned(), 7)
        );
        assert_eq!(
            section(&core, SpeechSettings::KEY).0,
            speech
                .replacen("\"demo\"", "\"demo:work\"", 1)
                .replace(" demo ", "demo:work")
        );
        assert_eq!(section(&core, VisionSettings::KEY), (vision.to_owned(), 7));
        assert!(core.provider_repo().get("demo").unwrap().is_none());
        assert!(core.provider_repo().get("other").unwrap().is_some());
        let store = anima_store::SettingsRepo::new(core.db.clone());
        assert!(store
            .get::<HearingSettings>(HearingSettings::KEY)
            .unwrap()
            .is_none());
        saved_account(&core, "whisper-local", "", false, 101);
        delete_provider(&core, "whisper-local", Some(""), Some(101))
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .get::<HearingSettings>(HearingSettings::KEY)
                .unwrap()
                .unwrap()
                .active_provider,
            "whisper-local:*"
        );
    }

    #[test]
    fn failed_pin_rolls_back_the_family_and_all_settings() {
        let (_dir, core) = deletion_profile();
        saved_account(&core, "whisper-local", "", false, 11);
        saved_account(&core, "whisper-local", "work", true, 12);
        let original = core.provider_repo().list().unwrap();
        let chat = r#"{"activeProvider":"whisper-local", "model":"retain"}"#;
        seed_section(&core, ChatProviderSettings::KEY, chat, 7);
        for (hearing, stamp, error) in [
            (r#"{"activeProvider":""}"#, i64::MAX, DeleteError::Storage),
            (
                r#"{"vendor":18446744073709551617}"#,
                9,
                DeleteError::InvalidConfiguration,
            ),
            (
                r#"{"activeProvider":false}"#,
                9,
                DeleteError::InvalidConfiguration,
            ),
        ] {
            seed_section(&core, HearingSettings::KEY, hearing, stamp);
            assert_eq!(
                delete_provider(&core, "whisper-local", None, None).unwrap_err(),
                error
            );
            assert_eq!(core.provider_repo().list().unwrap(), original);
            assert_eq!(section(&core, ChatProviderSettings::KEY), (chat.into(), 7));
            assert_eq!(
                section(&core, HearingSettings::KEY),
                (hearing.into(), stamp)
            );
        }
    }

    fn empty_env(_: &str) -> Option<String> {
        None
    }

    fn env_fn(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn provider_origins_preserve_scheme_host_and_effective_port_without_credentials() {
        let origin = provider_endpoint_origin("https://Example.org:443/private/path").unwrap();
        assert_eq!(origin, "https://example.org");
        for other in [
            "http://example.org",
            "https://example.org:8443",
            "https://other.example.org",
        ] {
            assert_ne!(origin, provider_endpoint_origin(other).unwrap());
        }
        for invalid in [
            "https:///missing-host",
            "file://localhost/tmp",
            "http://secret@localhost/v1",
            "https://user:password@127.0.0.1/",
            "http://localhost/?token=x",
            "http://localhost/#fragment",
        ] {
            assert!(provider_endpoint_origin(invalid).is_none());
            assert!(!provider_endpoint_is_loopback(invalid));
        }
        for local in [
            "http://127.0.0.1:8000/v1",
            "https://LOCALHOST",
            "http://[::1]",
        ] {
            assert!(provider_endpoint_is_loopback(local));
        }
        assert!(!provider_endpoint_is_loopback(
            "https://localhost.example.org"
        ));
        assert!(!provider_endpoint_is_loopback(
            "https://example.org/127.0.0.1"
        ));
    }

    #[test]
    fn env_override_wins_over_stored_rows() {
        let env = env_fn(&[
            (ENV_PROVIDER, "openrouter-ai"),
            (ENV_API_KEY, "sk-test"),
            (ENV_MODEL, "anthropic/claude-x"),
        ]);
        let rows = [row(
            "openai",
            true,
            serde_json::json!({ "model": "stored-model" }),
        )];
        let r = resolve_provider(env, &rows).unwrap();
        assert_eq!(r.id, "openrouter-ai");
        assert_eq!(r.config.api_key.as_deref(), Some("sk-test"));
        assert_eq!(r.model, "anthropic/claude-x");
    }

    #[test]
    fn blank_env_id_falls_through_to_stored() {
        let env = env_fn(&[(ENV_PROVIDER, "   ")]);
        let rows = [row(
            "openai",
            true,
            serde_json::json!({ "model": "stored-model" }),
        )];
        let r = resolve_provider(env, &rows).unwrap();
        assert_eq!(r.id, "openai");
        assert_eq!(r.model, "stored-model");
    }

    #[test]
    fn first_enabled_row_wins_and_disabled_rows_are_skipped() {
        let rows = [
            row("disabled-one", false, serde_json::json!({ "model": "x" })),
            row("enabled-one", true, serde_json::json!({ "model": "y" })),
            row("enabled-two", true, serde_json::json!({ "model": "z" })),
        ];
        let r = resolve_provider(empty_env, &rows).unwrap();
        assert_eq!(r.id, "enabled-one");
        assert_eq!(r.model, "y");
    }

    #[test]
    fn malformed_stored_config_does_not_supply_fallback_credentials() {
        let rows = [
            row("openai", true, serde_json::json!("not an object")),
            row("other", true, serde_json::json!({"api_key":"other-key"})),
        ];
        assert!(resolve_provider(empty_env, &rows).is_none());
    }

    #[test]
    fn retired_provider_selection_never_consults_fallback_credentials() {
        for id in [
            "anthropic",
            "aws-bedrock",
            "google-generative-ai",
            "typesafe-ai",
            "elevenlabs-native",
            "minimax-speech",
            "deepgram-transcription",
            "browser-web-speech-api",
            "mimo-audio-speech",
            "mimo-audio-transcription",
        ] {
            let rows = [
                row(
                    id,
                    true,
                    serde_json::json!({"apiKey":"old", "baseUrl":"https://old.invalid"}),
                ),
                row("openai", true, serde_json::json!({"apiKey":"other"})),
            ];
            assert!(resolve_provider_selection(
                |_| panic!("active selection read env"),
                &rows,
                id,
                ""
            )
            .is_none());
            assert!(resolve_provider(empty_env, &rows).is_none());
            let env = |key: &str| {
                assert_eq!(key, ENV_PROVIDER, "rejected family fetched credentials");
                Some(format!(" {} ", id.to_ascii_uppercase()))
            };
            assert!(resolve_provider(env, &rows[1..]).is_none());
        }
    }

    #[test]
    fn legacy_primary_does_not_promote_a_compatible_sibling() {
        let default = row(
            "custom-gemini",
            true,
            serde_json::json!({
                "apiKey":"explicit-key", "baseUrl":"https://compatible.invalid/v1", "model":"google/gemini"
            }),
        );
        let mut primary = row(
            "custom-gemini",
            true,
            serde_json::json!({"apiKey":"legacy-key"}),
        );
        primary.instance_id = "work".into();
        primary.is_primary = true;
        let mut rows = [default, primary];
        for kind in [
            ProviderKind::Anthropic,
            ProviderKind::GoogleGemini,
            ProviderKind::AwsBedrock,
        ] {
            rows[1].kind = kind;
            for selector in [
                "custom-gemini",
                "custom-gemini:work",
                "custom-gemini:",
                "custom-gemini: *",
                "custom-gemini:custom-gemini:*",
            ] {
                assert!(resolve_provider_selection(
                    |_| panic!("borrowed env"),
                    &rows,
                    selector,
                    ""
                )
                .is_none());
            }
            assert!(resolve_provider(empty_env, &rows).is_none());
            assert!(resolve_provider(env_fn(&[(ENV_PROVIDER, "custom-gemini")]), &rows).is_none());
            let selected =
                resolve_provider_selection(empty_env, &rows, "custom-gemini:*", "").unwrap();
            assert_eq!(selected.config.api_key.as_deref(), Some("explicit-key"));
            assert_eq!(selected.model, "google/gemini");
        }
        rows[1].kind = ProviderKind::LocalServer;
        let selected =
            resolve_provider_selection(empty_env, &rows, "custom-gemini", "local").unwrap();
        assert_eq!(selected.config.api_key.as_deref(), Some("legacy-key"));
    }

    #[test]
    fn camelcase_stored_config_is_accepted() {
        let rows = [row(
            "openai",
            true,
            serde_json::json!({ "apiKey": "sk-legacy", "baseUrl": "https://legacy.test/v1", "model": "m" }),
        )];
        let r = resolve_provider(empty_env, &rows).unwrap();
        assert_eq!(r.config.api_key.as_deref(), Some("sk-legacy"));
        assert_eq!(r.config.base_url.as_deref(), Some("https://legacy.test/v1"));
        assert_eq!(r.model, "m");
    }

    #[test]
    fn nothing_configured_resolves_to_none() {
        assert!(resolve_provider(empty_env, &[]).is_none());
    }

    #[test]
    fn active_selection_overrides_env_and_row_order() {
        let env = env_fn(&[
            (ENV_PROVIDER, "anthropic"),
            (ENV_API_KEY, "sk-env"),
            (ENV_MODEL, "env-model"),
        ]);
        let rows = [
            row("first", true, serde_json::json!({ "model": "first-model" })),
            row(
                "chosen",
                true,
                serde_json::json!({ "model": "stored-model", "api_key": "sk-stored" }),
            ),
        ];
        let r = resolve_provider_selection(env, &rows, "chosen", "picked-model").unwrap();
        assert_eq!(r.id, "chosen");
        assert_eq!(r.model, "picked-model");
        assert_eq!(r.config.api_key.as_deref(), Some("sk-stored"));
    }

    #[test]
    fn active_selection_without_model_uses_stored_model() {
        let rows = [
            row("first", true, serde_json::json!({ "model": "first-model" })),
            row(
                "chosen",
                true,
                serde_json::json!({ "model": "stored-model" }),
            ),
        ];
        let r = resolve_provider_selection(empty_env, &rows, " chosen ", "  ").unwrap();
        assert_eq!(r.id, "chosen");
        assert_eq!(r.model, "stored-model");
    }

    #[test]
    fn stale_or_disabled_active_selection_fails_closed() {
        let rows = [
            row("chosen", false, serde_json::json!({ "model": "m" })),
            row("fallback", true, serde_json::json!({ "model": "m" })),
        ];
        assert!(resolve_provider_selection(empty_env, &rows, "chosen", "m").is_none());
        assert!(resolve_provider_selection(empty_env, &rows, "gone", "m").is_none());
    }

    #[test]
    fn label_shows_model_when_present_else_id() {
        let rows = [row(
            "openai",
            true,
            serde_json::json!({ "model": "gpt-4o" }),
        )];
        assert_eq!(
            resolve_provider(empty_env, &rows).unwrap().label(),
            "openai · gpt-4o"
        );
        let rows = [row("openai", true, serde_json::json!({}))];
        assert_eq!(
            resolve_provider(empty_env, &rows).unwrap().label(),
            "openai"
        );
    }

    #[test]
    fn secret_keys_are_stripped_recursively_without_echoing_values() {
        let raw = serde_json::json!({
            "apiKey": "TOP-SECRET",
            "base_url": "https://example.test/v1",
            // `credentials` is a secret-shaped container: TS toSafeSystemRow
            // strips the whole subtree, including non-secret-looking fields.
            "credentials": { "accessToken": "ANOTHER-SECRET", "region": "us-east" },
            "extra": [{ "auth_header": "BEARER-SECRET", "maxTokens": 100 }],
            "maxTokens": 500,
            "tokenizer": "cl100k",
        });
        let safe = strip_secret_config_keys(&raw);
        let text = safe.to_string();
        assert!(!text.contains("TOP-SECRET"));
        assert!(!text.contains("ANOTHER-SECRET"));
        assert!(!text.contains("BEARER-SECRET"));
        assert_eq!(safe["base_url"], "https://example.test/v1");
        assert!(
            safe["credentials"].is_null(),
            "secret container must be stripped wholesale"
        );
        assert_eq!(safe["extra"][0]["maxTokens"], 100);
        assert_eq!(safe["maxTokens"], 500);
        assert_eq!(safe["tokenizer"], "cl100k");
        assert!(is_secret_config_key("apiKey"));
        assert!(is_secret_config_key("auth-header"));
        assert!(is_secret_config_key("secretAccessKey"));
        assert!(!is_secret_config_key("maxTokens"));
    }

    #[test]
    fn patch_preserves_stored_secrets_but_updates_other_settings() {
        let existing = serde_json::json!({
            "api_key": "STORED-SECRET",
            "base_url": "https://old.test/v1",
            "maxTokens": 100,
        })
        .as_object()
        .unwrap()
        .clone();
        let incoming = serde_json::json!({
            "apiKey": "CLIENT-SECRET",
            "baseUrl": "https://new.test/v1",
            "maxTokens": 200,
        })
        .as_object()
        .unwrap()
        .clone();
        let merged = merge_config_preserving_secrets(&existing, &incoming);
        assert_eq!(merged["api_key"], "STORED-SECRET");
        assert_eq!(merged["baseUrl"], "https://new.test/v1");
        assert_eq!(merged["maxTokens"], 200);
    }
    #[test]
    fn redacted_partial_update_without_secret_keys_preserves_stored_secret() {
        // A redacted client patch carries no credential keys at all: the
        // stored secret must survive untouched, the mentioned non-secret
        // fields update, and no differently-spelled twin key appears.
        let existing = serde_json::json!({
            "api_key": "STORED-SECRET",
            "base_url": "https://old.test/v1",
            "maxTokens": 100,
        })
        .as_object()
        .unwrap()
        .clone();
        let incoming = serde_json::json!({
            "maxTokens": 200,
            "tokenizer": "cl100k",
        })
        .as_object()
        .unwrap()
        .clone();
        let merged = merge_config_preserving_secrets(&existing, &incoming);
        assert_eq!(merged["api_key"], "STORED-SECRET");
        assert!(merged.get("apiKey").is_none());
        assert_eq!(merged["maxTokens"], 200);
        assert_eq!(merged["tokenizer"], "cl100k");
    }

    #[test]
    fn client_cannot_inject_secret_via_camelcase_key() {
        let existing = serde_json::json!({ "api_key": "STORED-SECRET" })
            .as_object()
            .unwrap()
            .clone();
        let incoming = serde_json::json!({ "apiKey": "CLIENT-SECRET", "maxTokens": 200 })
            .as_object()
            .unwrap()
            .clone();
        let merged = merge_config_preserving_secrets(&existing, &incoming);
        let safe = strip_secret_config_keys(&merged);
        assert_eq!(merged["api_key"], "STORED-SECRET");
        assert!(!safe.to_string().contains("CLIENT-SECRET"));
        assert!(!safe.to_string().contains("STORED-SECRET"));
        assert_eq!(safe["maxTokens"], 200);

        // The same merge keeps stored secrets while a camelCase baseUrl still
        // updates the endpoint the client will use.
        let stored = serde_json::json!({
            "api_key": "STORED-SECRET",
            "base_url": "https://old.test/v1",
        })
        .as_object()
        .unwrap()
        .clone();
        let incoming = serde_json::json!({
            "apiKey": "CLIENT-SECRET",
            "baseUrl": "https://new.test/v1",
        })
        .as_object()
        .unwrap()
        .clone();
        let merged = merge_config_preserving_secrets(&stored, &incoming);
        let safe = strip_secret_config_keys(&merged);
        assert!(merged["api_key"].as_str() == Some("STORED-SECRET"));
        assert_eq!(merged["baseUrl"], "https://new.test/v1");
        assert!(!safe.to_string().contains("CLIENT-SECRET"));
        assert!(!safe.to_string().contains("STORED-SECRET"));
    }

    #[test]
    fn rotation_replaces_matching_secret_by_normalized_name_only() {
        let existing = serde_json::json!({
            "api_key": "OLD-KEY",
            "access_token": "OLD-TOKEN",
            "base_url": "https://old.test/v1",
            "maxTokens": 100,
        })
        .as_object()
        .unwrap()
        .clone();
        let incoming = serde_json::json!({
            "apiKey": "NEW-KEY",
            "baseUrl": "https://new.test/v1",
            "maxTokens": 200,
        })
        .as_object()
        .unwrap()
        .clone();

        let merged = merge_config_rotating_secrets(&existing, &incoming);
        assert_eq!(merged["api_key"], "NEW-KEY");
        assert!(
            merged.get("apiKey").is_none(),
            "no duplicate camelCase key survives"
        );
        assert_eq!(merged["access_token"], "OLD-TOKEN");
        assert_eq!(merged["baseUrl"], "https://new.test/v1");
        assert_eq!(merged["maxTokens"], 200);
    }

    #[test]
    fn rotation_does_not_introduce_unknown_secret_keys() {
        let existing = serde_json::json!({ "api_key": "OLD-KEY" })
            .as_object()
            .unwrap()
            .clone();
        let incoming = serde_json::json!({
            "apiKey": "NEW-KEY",
            "authHeader": "EXTRA-SECRET",
            "baseUrl": "https://new.test/v1",
        })
        .as_object()
        .unwrap()
        .clone();

        let merged = merge_config_rotating_secrets(&existing, &incoming);
        assert_eq!(merged["api_key"], "NEW-KEY");
        assert!(merged.get("authHeader").is_none());
        assert_eq!(merged["baseUrl"], "https://new.test/v1");
    }

    #[test]
    fn argv_masker_scrubs_secrets_and_passes_env_refs() {
        let masked = |args: &[&str]| -> Vec<String> {
            mask_argv(
                &args
                    .iter()
                    .map(|a| serde_json::json!(a))
                    .collect::<Vec<_>>(),
                |v| v.clone(),
            )
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect()
        };
        // Equals, two-token, and one-string secret forms are masked; the
        // flag is kept so the argument stays recognizable for editing.
        assert_eq!(
            masked(&["--token=SECRET"]),
            [format!("--token={MCP_SECRET_MASK}")]
        );
        assert_eq!(masked(&["--token", "SECRET"]), ["--token", MCP_SECRET_MASK]);
        assert_eq!(
            masked(&["--auth SECRET"]),
            [format!("--auth {MCP_SECRET_MASK}")]
        );
        // A value that is exactly `${VAR}` is a non-secret literal reference
        // in every form and stays verbatim.
        assert_eq!(masked(&["--token=${MY_TOKEN}"]), ["--token=${MY_TOKEN}"]);
        assert_eq!(
            masked(&["--token", "${MY_TOKEN}"]),
            ["--token", "${MY_TOKEN}"]
        );
        assert_eq!(masked(&["--auth ${MY_TOKEN}"]), ["--auth ${MY_TOKEN}"]);
        // Non-secret flags and positionals are never masked.
        assert_eq!(
            masked(&["--port=8080", "--port", "8080", "--verbose", "server.js"]),
            ["--port=8080", "--port", "8080", "--verbose", "server.js"]
        );
        // A nested or empty reference is not the passthrough shape.
        assert_eq!(
            masked(&["--token=${}"]),
            [format!("--token={MCP_SECRET_MASK}")]
        );
        assert_eq!(
            masked(&["--token=${A}B}"]),
            [format!("--token={MCP_SECRET_MASK}")]
        );
    }

    #[test]
    fn storage_key_policy_covers_renamed_secret_shapes() {
        // Each row is a synthetic shape, not a stored key: renaming a credential
        // inside any family must still be excluded from backup/sync.
        for (key, expected) in [
            ("settings/credentials/new-provider", true),
            ("settings/free-hub/renamed/key", true),
            ("settings/mcp/config", true),
            ("local:peers/device-keypair", true),
            ("local:providers", true),
            ("cf_newflow_verifier", true),
            ("settings/sync/s3-new-key-id", true),
            ("settings/cloudflare/cfNewAccountId", true),
            ("settings/cloudflare/cfOAuthTokensRenamed", true),
            ("settings/server-channel/websocket-tls-config", true),
            // Ordinary neighbours must stay syncable.
            ("settings/sync/s3-endpoint", false),
            ("settings/cloudflare/cfSubdomain", false),
            ("settings/discord/enabled", false),
            ("settings/region", false),
            // A whole-branch rule would silently drop these from backup.
            ("local:provider-catalog", false),
            ("settings/providers/added", false),
            ("settings/consciousness/active-provider", false),
            ("local:peers/roster", false),
            ("settings/mcp/server-args", false),
        ] {
            assert_eq!(is_secret_key(key), expected, "classification of {key}");
        }
    }

    #[test]
    fn storage_policy_patterns_are_shapes_not_stored_keys() {
        for pattern in SECRET_STORAGE_KEY_SUBSTRINGS
            .iter()
            .chain(SECRET_STORAGE_KEY_PREFIXES.iter())
        {
            // Patterns are shapes: no values, no uppercase, no wildcards.
            assert!(
                !pattern.contains('=') && !pattern.contains('*'),
                "pattern must be a shape: {pattern}"
            );
            assert!(
                pattern.chars().all(|c| !c.is_ascii_uppercase()),
                "pattern must be lowercase: {pattern}"
            );
        }
        assert!(is_secret_storage_key("local:peers/device-keypair"));
        assert!(is_secret_storage_key("settings/mcp/config"));
        assert!(!is_secret_storage_key("local:peers/roster"));
        assert!(!is_secret_storage_key("settings/mcp/server-args"));

        // Pattern syntax is not secrecy: a renamed credential key still hits
        // the published shapes while a neighbouring ordinary setting stays
        // exportable.
        assert!(is_secret_storage_key("settings/credentials/openrouter"));
        assert!(is_secret_storage_key("local:providers/openai"));
        assert!(is_secret_storage_key("settings/free-hub/token"));
        assert!(is_secret_storage_key("Local:Peers/Device-Keypair"));
        assert!(!is_secret_storage_key("settings/general/theme"));
        assert!(!is_secret_storage_key("settings/mcp/tool-args"));
    }

    #[test]
    fn primary_infix_normalizes_instance_keys() {
        assert_eq!(clean_instance_infix("openai", None), "*");
        assert_eq!(clean_instance_infix("openai", Some("")), "*");
        assert_eq!(clean_instance_infix("openai", Some("*")), "*");
        assert_eq!(clean_instance_infix("openai", Some("openai:work")), "work");
        assert_eq!(
            clean_instance_infix("openai", Some("openai:openai:deep")),
            "deep"
        );
    }

    #[test]
    fn switching_instances_resolves_selected_model() {
        let mut a = row(
            "provider-a",
            true,
            serde_json::json!({ "model": "model-a" }),
        );
        a.instance_id = "a".to_string();
        let mut b = row(
            "provider-b",
            true,
            serde_json::json!({ "model": "model-b" }),
        );
        b.instance_id = "b".to_string();
        let rows = [a, b];
        let first = resolve_provider_selection(empty_env, &rows, "provider-a:a", "").unwrap();
        assert_eq!(first.id, "provider-a");
        assert_eq!(first.model, "model-a");
        let second = resolve_provider_selection(empty_env, &rows, "provider-b:b", "").unwrap();
        assert_eq!(second.id, "provider-b");
        assert_eq!(second.model, "model-b");
    }
}
#[cfg(test)]
mod tdd_w070_tests {
    use super::*;

    fn map(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        v.as_object().unwrap().clone()
    }
    fn row(id: &str, enabled: bool, model: &str) -> StoredProvider {
        StoredProvider {
            id: id.to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config: serde_json::json!({"api_key": "k", "model": model}),
            enabled,
            updated_at: 0,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        }
    }

    #[test]
    fn config_key_normalization_matches_spellings() {
        assert!(is_secret_config_key("apiKey"));
        assert!(is_secret_config_key("api-key"));
        assert!(is_secret_config_key("API_KEY"));
        assert!(is_secret_config_key("auth_token"));
        assert!(is_secret_config_key("myPassword"));
        assert!(!is_secret_config_key("baseUrl"));
        assert!(!is_secret_config_key("model"));
        assert!(!is_secret_config_key("timeout"));
        assert!(!is_secret_config_key(""));
    }

    #[test]
    fn storage_and_combined_key_policy() {
        assert!(is_secret_storage_key("keyId"));
        assert!(is_secret_storage_key("key-id"));
        assert!(is_secret_storage_key("oauthToken2"));
        assert!(is_secret_storage_key("settings/credentials/x"));
        assert!(is_secret_storage_key("local:providers/openai"));
        assert!(!is_secret_storage_key("settings/mcp/server-args"));
        assert!(is_secret_key("api_key"));
        assert!(is_secret_key("tlsConfig"));
        assert!(!is_secret_key("displayName"));
    }

    #[test]
    fn strip_recurses_and_drops_secrets() {
        let v = serde_json::json!({"keep": 1, "apiKey": "s", "nested": {"token": "t", "ok": true}, "arr": [{"password": "p"}, 3]});
        let out = strip_secret_config_keys(&v);
        assert_eq!(
            out,
            serde_json::json!({"keep": 1, "nested": {"ok": true}, "arr": [{}, 3]})
        );
        assert_eq!(
            strip_secret_config_keys(&serde_json::json!("x")),
            serde_json::json!("x")
        );
    }

    #[test]
    fn preserving_merge_keeps_stored_secret() {
        let ex = map(serde_json::json!({"api_key": "old", "model": "m1"}));
        let inc = map(serde_json::json!({"api_key": "new", "model": "m2", "extra": 1}));
        let out = merge_config_preserving_secrets(&ex, &inc);
        assert_eq!(out["api_key"], "old");
        assert_eq!(out["model"], "m2");
        assert_eq!(out["extra"], 1);
    }

    #[test]
    fn rotating_merge_replaces_known_and_blocks_new_secret() {
        let ex = map(serde_json::json!({"api_key": "old", "client_secret": "keep"}));
        let inc = map(serde_json::json!({"apiKey": "rotated", "new_token": "nope", "model": "m"}));
        let out = merge_config_rotating_secrets(&ex, &inc);
        assert_eq!(out["api_key"], "rotated");
        assert!(!out.as_object().unwrap().contains_key("apiKey"));
        assert_eq!(out["client_secret"], "keep");
        assert!(!out.as_object().unwrap().contains_key("new_token"));
        assert_eq!(out["model"], "m");
        // null rotation does not replace
        let inc2 = map(serde_json::json!({"apiKey": serde_json::Value::Null}));
        let out2 = merge_config_rotating_secrets(&ex, &inc2);
        assert_eq!(out2["api_key"], "old");
    }

    #[test]
    fn argv_flag_predicates() {
        assert!(secret_arg_flag("--auth"));
        assert!(is_secret_argv_flag("--bearer"));
        assert!(secret_arg_flag("--api-key"));
        assert_eq!(secret_arg_flag("--auth"), is_secret_argv_flag("--auth"));
        assert!(!secret_arg_flag("--port"));
        assert!(is_bare_secret_flag("--token"));
        assert!(!is_bare_secret_flag("--token=x"));
        assert!(!is_bare_secret_flag("--port"));
        assert!(!is_bare_secret_flag("-"));
        assert!(!is_bare_secret_flag("token"));
        assert!(!is_bare_secret_flag("--token x"));
    }

    #[test]
    fn leading_flag_arg_splits_only_dash() {
        assert_eq!(
            leading_flag_arg("--auth secret"),
            Some(("--auth", "secret"))
        );
        assert_eq!(
            leading_flag_arg("--auth  spaced"),
            Some(("--auth", "spaced"))
        );
        assert_eq!(leading_flag_arg("path --x"), None);
        assert_eq!(leading_flag_arg("- x"), None);
        assert_eq!(leading_flag_arg("--flag"), None);
    }

    #[test]
    fn mask_secret_arg_masks_values_not_env_refs() {
        assert_eq!(
            mask_secret_arg("--token=abc"),
            format!("--token={MCP_SECRET_MASK}")
        );
        assert_eq!(
            mask_secret_arg("--token=${MY_TOKEN}"),
            "--token=${MY_TOKEN}"
        );
        assert_eq!(
            mask_secret_arg("--api-key secretval"),
            format!("--api-key {MCP_SECRET_MASK}")
        );
        assert_eq!(mask_secret_arg("--port=8080"), "--port=8080");
        assert_eq!(mask_secret_arg("plain"), "plain");
        assert_eq!(
            mask_secret_arg("Authorization: Bearer abc"),
            format!("Authorization: Bearer {MCP_SECRET_MASK}")
        );
        assert_eq!(mask_secret_arg("x=bearer"), format!("x={MCP_SECRET_MASK}"));
    }

    #[test]
    fn mask_argv_stateful_and_non_string() {
        let items = vec![
            serde_json::json!("--token"),
            serde_json::json!("s3cr3t"),
            serde_json::json!("--auth=${VAR}"),
            serde_json::json!("--password"),
            serde_json::json!("${P}"),
            serde_json::json!(42),
            serde_json::json!("serve"),
        ];
        let out = mask_argv(&items, |v| v.clone());
        assert_eq!(out[0], "--token");
        assert_eq!(out[1], MCP_SECRET_MASK);
        assert_eq!(out[2], "--auth=${VAR}");
        assert_eq!(out[4], "${P}");
        assert_eq!(out[5], 42);
        assert_eq!(out[6], "serve");
    }

    #[test]
    fn clean_instance_infix_peels_prefix() {
        assert_eq!(clean_instance_infix("openai", None), "*");
        assert_eq!(clean_instance_infix("openai", Some("")), "*");
        assert_eq!(clean_instance_infix("openai", Some("*")), "*");
        assert_eq!(clean_instance_infix("openai", Some("openai:work")), "work");
        assert_eq!(
            clean_instance_infix("openai", Some("openai:openai:work")),
            "work"
        );
        assert_eq!(clean_instance_infix("openai", Some("openai:")), "*");
        assert_eq!(clean_instance_infix("openai", Some("other")), "other");
    }

    #[test]
    fn resolve_selection_active_wins_and_stale_none() {
        let rows = vec![row("a", true, "ma"), row("b", true, "mb")];
        let env = |_: &str| Some("a".to_string());
        let r = resolve_provider_selection(env, &rows, "b", "override").unwrap();
        assert_eq!(r.id, "b");
        assert_eq!(r.model, "override");
        assert!(resolve_provider_selection(env, &rows, "missing", "").is_none());
        let r2 = resolve_provider_selection(env, &rows, " b ", "").unwrap();
        assert_eq!(r2.model, "mb");
        // disabled active -> None
        let rows2 = vec![row("a", false, "ma")];
        assert!(resolve_provider_selection(|_| None::<String>, &rows2, "a", "").is_none());
    }

    #[test]
    fn resolve_selection_env_and_first_enabled_fallback() {
        let rows = vec![row("x", false, "mx"), row("y", true, "my")];
        let r = resolve_provider_selection(|_| None::<String>, &rows, "", "").unwrap();
        assert_eq!(r.id, "y");
        let env = |k: &str| match k {
            ENV_PROVIDER => Some("envp".into()),
            ENV_MODEL => Some("em".into()),
            _ => None,
        };
        let r2 = resolve_provider_selection(env, &rows, "", "").unwrap();
        assert_eq!((r2.id.as_str(), r2.model.as_str()), ("envp", "em"));
        assert!(resolve_provider_selection(|_| None::<String>, &[], "", "").is_none());
        assert_eq!(r2.label(), "envp · em");
    }
}
