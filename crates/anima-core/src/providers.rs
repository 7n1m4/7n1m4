// SPDX-License-Identifier: MIT
//! Provider resolution from the environment and the providers table.
//!
//! Shared by the daemon chat pipeline so every surface picks the same
//! provider when it must answer "which provider would a send go through".
//! The `AIRI_SLINT_*` env names below are legacy names kept for
//! compatibility with existing deployments.

use anima_llm::ProviderConfig;
use anima_store::StoredProvider;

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
        let provider = rows.iter().find(|p| p.enabled && p.id == active_provider)?;
        return Some(resolve_stored(provider, active_model));
    }
    if let Some(id) = env(ENV_PROVIDER) {
        let id = id.trim().to_string();
        if !id.is_empty() {
            let config = ProviderConfig {
                api_key: env(ENV_API_KEY),
                base_url: env(ENV_BASE_URL),
                model: env(ENV_MODEL),
                extra_json: Default::default(),
            };
            let model = config.model.clone().unwrap_or_default();
            return Some(ProviderResolution { id, config, model });
        }
    }
    let provider = rows.iter().find(|p| p.enabled)?;
    Some(resolve_stored(provider, ""))
}

fn resolve_stored(provider: &StoredProvider, active_model: &str) -> ProviderResolution {
    let config: ProviderConfig = match serde::Deserialize::deserialize(&provider.config) {
        Ok(c) => c,
        Err(err) => {
            tracing::warn!(
                provider_id = %provider.id,
                error = %err,
                "stored provider config failed to deserialize; using empty config"
            );
            ProviderConfig::default()
        }
    };
    let model = if active_model.trim().is_empty() {
        config.model.clone().unwrap_or_default()
    } else {
        active_model.trim().to_owned()
    };
    ProviderResolution {
        id: provider.id.clone(),
        config,
        model,
    }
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
    fn env_override_wins_over_stored_rows() {
        let env = env_fn(&[
            (ENV_PROVIDER, "anthropic"),
            (ENV_API_KEY, "sk-test"),
            (ENV_MODEL, "claude-x"),
        ]);
        let rows = [row(
            "openai",
            true,
            serde_json::json!({ "model": "stored-model" }),
        )];
        let r = resolve_provider(env, &rows).unwrap();
        assert_eq!(r.id, "anthropic");
        assert_eq!(r.config.api_key.as_deref(), Some("sk-test"));
        assert_eq!(r.model, "claude-x");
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
    fn malformed_stored_config_defaults_to_empty_config() {
        let rows = [row("openai", true, serde_json::json!("not an object"))];
        let r = resolve_provider(empty_env, &rows).unwrap();
        assert_eq!(r.id, "openai");
        assert!(r.config.api_key.is_none());
        assert_eq!(r.model, "");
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
        let first = resolve_provider_selection(empty_env, &rows, "provider-a", "").unwrap();
        assert_eq!(first.id, "provider-a");
        assert_eq!(first.model, "model-a");
        let second = resolve_provider_selection(empty_env, &rows, "provider-b", "").unwrap();
        assert_eq!(second.id, "provider-b");
        assert_eq!(second.model, "model-b");
    }

    #[test]
    fn normalized_keys_merge_preserves_stored_secrets() {
        let stored = serde_json::json!({
            "api_key": "STORED-SECRET",
            "base_url": "https://old.test/v1",
        })
        .as_object()
        .unwrap()
        .clone();
        // An incoming patch cannot rotate a managed secret by echoing its
        // camelCase spelling; the shared merge helper keeps the stored value.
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
