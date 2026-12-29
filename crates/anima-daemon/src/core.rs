// SPDX-License-Identifier: MIT

//! Daemon-owned `airi-core` service.
//!
//! This is the ONLY place the daemon touches core state. It opens the
//! application store using the same profile/identity rules Slint uses today
//! and fails closed on open error: no empty/temp/fallback database.
//!
//! ## Single-writer invariant
//! `CoreService::open` opens the profile's `airi.sqlite` once for the daemon;
//! client profiles stay separate and never open the daemon store. A failed
//! open yields unavailable with no empty/temp/fallback database; `status_reply`
//! exposes only secret-free coarse health, and
//! `crates/anima-daemon/tests/ownership.rs` covers the matrix.
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use anima_core::providers::{
    is_retired_provider_id, is_supported_provider, is_supported_provider_identity,
    provider_endpoint_is_loopback, provider_endpoint_origin, selection_parts,
};
use anima_core::settings::SettingsSection;
use anima_core::AppCore;
use anima_store::{Database, StoredProvider};

/// Section projection policy for `settings_get` (H4): every registered
/// section names how its wire read is produced, so a new credential-bearing
/// section cannot silently fall through to the raw typed loader. Fail closed:
/// an unregistered section is an error, never the raw blob.
#[derive(Debug, Clone, Copy)]
enum SettingsProjection {
    /// Public section: the generic typed load is safe to echo.
    Public,
    /// Secret-bearing section: route through the named token-free view.
    Masked(SettingsLoadFn),
}

type SettingsLoadFn = fn(&anima_core::settings::SettingsStore) -> Result<serde_json::Value, String>;
type SettingsSaveFn =
    fn(&anima_core::settings::SettingsStore, serde_json::Value) -> Result<(), String>;

/// The masker lives in `anima-core::providers` (shared with the vault
/// secret-key policy); this module only re-exports the names its call
/// sites and tests already use.
pub use anima_core::providers::{
    is_bare_secret_flag, leading_flag_arg, mask_argv, mask_secret_arg, secret_arg_flag,
    MCP_SECRET_MASK,
};

/// File name of the daemon-owned ACP agent registry, kept beside the
/// store (`airi.sqlite`). Mirrors the Electrobun `<appData>/airi/acp.json`
/// shape; the daemon never writes this file implicitly.
const ACP_REGISTRY_FILE: &str = "acp.json";

/// Mask every leaf value in an MCP secret container (`env`/`headers`).
fn mask_secret_map(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), mask_secret_map(value)))
                .collect(),
        ),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(mask_secret_map).collect())
        }
        serde_json::Value::String(_) => serde_json::Value::String(MCP_SECRET_MASK.to_string()),
        other => other.clone(),
    }
}

/// Restore masked secrets in incoming MCP `args` from the stored args,
/// mirroring the env/headers mask preservation in `merged_section`: a
/// `MCP_SECRET_MASK` echoed back by a client (equals form, two-token form,
/// or one-string `--flag MASK`) keeps the stored secret at the same shape.
/// Explicit non-mask values rotate; non-secret edits persist. Restoration is
/// index-based within each secret run, matching `mask_argv` statefully.
/// Stored occurrences are consumed sequentially without reuse, so duplicate
/// same-flag secrets each restore their own distinct stored value in order;
/// unmatched masked elements keep the mask.
fn restore_masked_args(
    incoming: &[serde_json::Value],
    stored: &[serde_json::Value],
) -> Vec<serde_json::Value> {
    let same_flag = |a: &serde_json::Value, b: &serde_json::Value| {
        a.as_str()
            .zip(b.as_str())
            .is_some_and(|(x, y)| x.eq_ignore_ascii_case(y))
    };
    // Indices into `stored` already consumed by a restore; sequential
    // per-occurrence matching walks past these instead of reusing them.
    let mut used: Vec<usize> = Vec::new();
    let mut restored = Vec::with_capacity(incoming.len());
    let mut i = 0;
    while i < incoming.len() {
        let item = &incoming[i];
        let Some(arg) = item.as_str() else {
            restored.push(item.clone());
            i += 1;
            continue;
        };
        // Equals form: `--token=********` keeps the stored `--token=…`.
        if let Some((flag, value)) = arg.split_once('=') {
            if value == MCP_SECRET_MASK && secret_arg_flag(flag) {
                let hit = stored.iter().enumerate().find_map(|(idx, v)| {
                    if used.contains(&idx) {
                        return None;
                    }
                    let s = v.as_str()?;
                    let (sflag, svalue) = s.split_once('=')?;
                    (!svalue.is_empty()
                        && sflag.eq_ignore_ascii_case(flag)
                        && secret_arg_flag(sflag))
                    .then_some((idx, s))
                });
                restored.push(match hit {
                    Some((idx, s)) => {
                        used.push(idx);
                        serde_json::Value::String(s.to_string())
                    }
                    None => item.clone(),
                });
                i += 1;
                continue;
            }
        }
        // Two-token form: `--token` + `********` keeps the stored pair.
        if is_bare_secret_flag(arg) {
            if let Some(next) = incoming.get(i + 1) {
                if next.as_str() == Some(MCP_SECRET_MASK) {
                    let hit = stored
                        .windows(2)
                        .enumerate()
                        .find(|(idx, w)| {
                            !used.contains(idx)
                                && w[0].as_str().is_some_and(is_bare_secret_flag)
                                && same_flag(&w[0], item)
                        })
                        .map(|(idx, _)| idx);
                    restored.push(item.clone());
                    match hit {
                        Some(idx) => {
                            used.push(idx);
                            used.push(idx + 1);
                            restored.push(stored[idx + 1].clone());
                        }
                        None => restored.push(next.clone()),
                    }
                    i += 2;
                    continue;
                }
            }
            restored.push(item.clone());
            i += 1;
            continue;
        }
        // One-string form: `--token ********` keeps the stored secret.
        if let Some((flag, value)) = leading_flag_arg(arg) {
            if value == MCP_SECRET_MASK && secret_arg_flag(flag) {
                // Restore from the next unused stored one-string element.
                let hit = stored.iter().enumerate().find_map(|(idx, v)| {
                    if used.contains(&idx) {
                        return None;
                    }
                    v.as_str().and_then(|s| {
                        leading_flag_arg(s)
                            .filter(|(f, val)| f.eq_ignore_ascii_case(flag) && !val.is_empty())
                            .map(|_| idx)
                    })
                });
                restored.push(match hit {
                    Some(idx) => {
                        used.push(idx);
                        stored[idx].clone()
                    }
                    None => item.clone(),
                });
                i += 1;
                continue;
            }
        }
        restored.push(item.clone());
        i += 1;
    }
    restored
}

/// Recursively project a value into its secret-free shape: `env`/`headers`
/// maps and any key matching the shared secret-config-key predicate (e.g.
/// `token`, `apiKey`, `clientSecret`) are replaced wholesale with
/// [`MCP_SECRET_MASK`]; other objects recurse, arrays map elementwise.
fn mask_mcp_value(key: Option<&str>, value: &serde_json::Value) -> serde_json::Value {
    if let Some(key) = key {
        if key == "env" || key == "headers" || anima_core::providers::is_secret_config_key(key) {
            return match value {
                serde_json::Value::Object(_) | serde_json::Value::Array(_) => {
                    mask_secret_map(value)
                }
                serde_json::Value::String(_) => {
                    serde_json::Value::String(MCP_SECRET_MASK.to_string())
                }
                other => other.clone(),
            };
        }
    }
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), mask_mcp_value(Some(k), v)))
                .collect(),
        ),
        // A stdio server can carry a credential in a CLI flag; mask it
        // statefully so the two-token form (`--token SECRET`) is covered too.
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(mask_argv(items, |v| mask_mcp_value(None, v)))
        }
        other => other.clone(),
    }
}

/// Project a stored MCP config into a secret-free reply.
///
/// `env`/`headers` values and any credential-shaped field (including `token`)
/// are replaced with [`MCP_SECRET_MASK`]; server names, transports, commands
/// and URLs stay visible so a client can render and edit its config. The top
/// level is the server map, so names are never mistaken for secret fields.
/// Secret-shaped `args` entries (`--token=…`) are masked in place; other
/// arguments stay visible so the command can still be rendered and edited.
fn mask_mcp_config(value: &serde_json::Value) -> serde_json::Value {
    let Some(servers) = value.as_object() else {
        return serde_json::Value::Object(serde_json::Map::new());
    };
    serde_json::Value::Object(
        servers
            .iter()
            .map(|(name, server)| (name.clone(), mask_mcp_value(None, server)))
            .collect(),
    )
}

/// Build the settings registry from `(wire key, section type)` pairs.
///
/// Every type is constrained by `SettingsSection` at compile time, so adding a
/// stale section (e.g. `ActiveProviderSettings`) fails to compile instead of
/// silently drifting from the types `anima-core` actually registers.
macro_rules! settings_sections {
    ($(($key:literal, $type:ty)),+ $(,)?) => {
        const SETTINGS_SECTIONS: &[(&str, SettingsLoadFn, SettingsSaveFn, SettingsProjection)] = &[
            $((
                $key,
                load_section::<$type>,
                save_section::<$type>,
                SettingsProjection::Public,
                // SAFETY: the projection column is patched per-row below for
                // the three secret-bearing sections (`mcp`, `discord`,
                // `twitter`); every other row is `Public` by construction.
                // The patched rows are named here so review sees them in the
                // table, not as string comparisons in `settings_get`.
                // (See `SECRET_SETTINGS_PROJECTIONS` — applied in
                // `settings_projection()`; kept out of the const literal
                // because `discord_view`/`mcp_view` are defined below.)
            )),+
        ];
    };
}

fn load_section<S: anima_core::settings::SettingsSection>(
    store: &anima_core::settings::SettingsStore,
) -> Result<serde_json::Value, String> {
    serde_json::to_value(
        store
            .load_section::<S>()
            .map_err(|_| "load failed".to_string())?,
    )
    .map_err(|_| "serialize failed".to_string())
}

fn save_section<S: anima_core::settings::SettingsSection>(
    store: &anima_core::settings::SettingsStore,
    patch: serde_json::Value,
) -> Result<(), String> {
    let value = merged_section::<S>(store, patch)?;
    store
        .save(S::KEY, &value)
        .map_err(|_| "save failed".to_string())
}

/// Merge a wire PATCH into one persisted section and return the blob to save.
///
/// `settings.set` is a PATCH. Start from the persisted blob so an older
/// client that sends only the field it edited cannot wipe the rest of the
/// section. Typed deserialization of the merged value still drops unknown
/// fields and rejects invalid shapes before anything is persisted, and remains
/// the allowlist for *incoming* keys. Undeclared keys already in the stored blob
/// are re-injected afterwards so a client-only field survives an unrelated
/// edit; an unknown key present only in the PATCH never reaches storage.
fn merged_section<S: anima_core::settings::SettingsSection>(
    store: &anima_core::settings::SettingsStore,
    patch: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let patch = patch
        .as_object()
        .ok_or_else(|| "invalid settings shape".to_string())?;
    // Capture the raw stored blob before applying the PATCH. Only its
    // undeclared keys are re-injected after the typed round-trip, so an
    // incoming unknown key can never be mistaken for a stored one.
    let stored = store
        .load_opt::<serde_json::Value>(S::KEY)
        .map_err(|_| "load failed".to_string())?
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    let mut merged = stored.clone();
    if S::KEY == anima_core::settings::ConsciousnessSettings::KEY
        && !patch.contains_key("activeCustomModel")
        && ["activeProvider", "activeModel"].iter().any(|key| {
            patch
                .get(*key)
                .is_some_and(|value| Some(value) != stored.get(*key))
        })
    {
        merged.insert("activeCustomModel".into(), "".into());
    }
    if S::KEY == "settings/mcp" {
        // Servers are nested configs, and `env`/`headers`/secret-shaped keys
        // carry credentials. Start from the stored server so a PATCH that
        // omits (or echoes the mask of) a secret cannot overwrite it.
        for (name, incoming) in patch {
            if incoming.is_null() {
                merged.remove(name);
                continue;
            }
            let fields = incoming
                .as_object()
                .ok_or_else(|| "invalid settings shape".to_string())?;
            let base = merged
                .get(name)
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            let mut server = base;
            for (key, value) in fields {
                if value.is_null() {
                    // A null env/headers is a masked/omitted credential in a
                    // client PATCH, not a delete instruction.
                    if key == "env" || key == "headers" {
                        continue;
                    }
                    server.remove(key);
                    continue;
                }
                if key == "env" || key == "headers" {
                    if !value.is_object() {
                        return Err("invalid settings shape".to_string());
                    }
                    let base = server
                        .get(key)
                        .and_then(|v| v.as_object())
                        .cloned()
                        .unwrap_or_default();
                    let mut secret_map = base;
                    for (secret_key, secret_value) in value.as_object().cloned().unwrap_or_default()
                    {
                        if secret_value.is_null() || secret_value.as_str() == Some(MCP_SECRET_MASK)
                        {
                            // Omitted/masked: the stored credential stays.
                            continue;
                        }
                        secret_map.insert(secret_key, secret_value);
                    }
                    server.insert(key.clone(), serde_json::Value::Object(secret_map));
                } else if anima_core::providers::is_secret_config_key(key)
                    && value.as_str() == Some(MCP_SECRET_MASK)
                {
                    // `mcp.config.get` masks `token` (and any credential-shaped
                    // field); echoing that mask back must not rotate it.
                    continue;
                } else if key == "args" {
                    // Echoing masked args must not overwrite stored secrets
                    // with the mask; explicit new values still rotate.
                    let stored_args: Vec<serde_json::Value> = server
                        .get("args")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let restored = match value.as_array() {
                        Some(items) => {
                            serde_json::Value::Array(restore_masked_args(items, &stored_args))
                        }
                        None => value.clone(),
                    };
                    server.insert(key.clone(), restored);
                } else {
                    server.insert(key.clone(), value.clone());
                }
            }
            merged.insert(name.clone(), serde_json::Value::Object(server));
        }
    } else if S::KEY == anima_core::settings::DiscordSettings::KEY {
        // The Discord bot token is write-only: settings.get never returns it.
        // A PATCH that omits or echoes a mask must not wipe the stored secret;
        // only an explicit new token rotates it.
        let mut fields = patch.clone();
        if fields
            .get("token")
            .and_then(|v| v.as_str())
            .is_none_or(|token| token == MCP_SECRET_MASK)
        {
            fields.remove("token");
        }
        for (key, value) in fields {
            if value.is_null() {
                merged.remove(&key);
            } else {
                merged.insert(key, value);
            }
        }
    } else if S::KEY == anima_core::settings::OnboardingSettings::KEY {
        // The wizard draft is a nested blob. A PATCH of one field must keep
        // sibling draft fields and module toggles, like the TS store's merge.
        deep_merge(&mut merged, patch);
    } else {
        for (key, value) in patch {
            if value.is_null() {
                merged.remove(key);
            } else {
                merged.insert(key.clone(), value.clone());
            }
        }
    }
    let parsed: S = serde_json::from_value(serde_json::Value::Object(merged))
        .map_err(|_| "invalid settings shape".to_string())?;
    let mut saved = serde_json::to_value(parsed)
        .map_err(|_| "serialize failed".to_string())?
        .as_object()
        .cloned()
        .unwrap_or_default();
    // Re-inject only keys the typed section does not declare. `or_insert`
    // leaves every declared field — including scrubbed/onboarding and secret
    // fields — exactly as the typed round-trip produced it. A key the PATCH
    // explicitly nulls is a delete, not a stored extra: HashMap-backed
    // sections (e.g. `settings/mcp`) have no declared top-level keys, so
    // without this guard the removed entry would be resurrected here.
    for (key, value) in stored {
        if patch.get(&key).is_some_and(|v| v.is_null()) {
            continue;
        }
        saved.entry(key).or_insert(value);
    }
    Ok(serde_json::Value::Object(saved))
}

/// Recursive object merge for nested settings sections. `null` removes a key;
/// objects merge key-by-key so untouched siblings survive a partial PATCH.
/// For onboarding draft fields the deserializer re-overlays factory defaults,
/// so a `null` there resets to the default rather than deleting the key.
fn deep_merge(
    base: &mut serde_json::Map<String, serde_json::Value>,
    patch: &serde_json::Map<String, serde_json::Value>,
) {
    for (key, value) in patch {
        if value.is_null() {
            base.remove(key);
            continue;
        }
        if let (Some(existing), Some(incoming)) = (base.get_mut(key), value.as_object()) {
            if let Some(existing) = existing.as_object_mut() {
                deep_merge(existing, incoming);
                continue;
            }
        }
        base.insert(key.clone(), value.clone());
    }
}

/// Voice-design records persisted by the `voices` settings section (V-03).
///
/// TS ming3 design records are plain JSON `{id,name,createdAt,designPrompt}`
/// kept in localforage; the daemon section mirrors them so `settings.set`
/// accepts them (unknown sections are rejected per `settings_set`). The
/// record shape stays an opaque map per provider key: fields are validated by
/// the `providers.voices`/`providers.voice_designs.*` handlers, not here.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoiceDesignsSettings {
    /// Per-provider design lists, keyed by speech provider id.
    #[serde(default)]
    designs: std::collections::HashMap<String, Vec<serde_json::Value>>,
}

impl anima_core::settings::SettingsSection for VoiceDesignsSettings {
    const KEY: &'static str = "settings/voices";
}
/// Chat-model favorites persisted by the `model-favorites` settings section.
///
/// The deleted TS client kept favorites in `localStorage` (`BrainModelPicker.vue` /
/// `provider-model-browser.vue`): `{id,name,provider,model,serverWebSearch?,
/// options?}` records plus a tombstone list of deleted `provider::model` (and
/// legacy `provider:model`) keys so auto-seeding never resurrects them. The
/// daemon section mirrors that blob so `settings.set` accepts it (unknown
/// sections are rejected per `settings_set`). Records stay opaque JSON:
/// client-validated, like the voices records above.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelFavoritesSettings {
    #[serde(default)]
    favorites: Vec<serde_json::Value>,
    #[serde(default)]
    deleted_keys: Vec<String>,
}

impl anima_core::settings::SettingsSection for ModelFavoritesSettings {
    const KEY: &'static str = "settings/model-favorites";
}

settings_sections!(
    ("general", anima_core::settings::GeneralSettings),
    ("chat", anima_core::settings::ChatSettings),
    ("theme", anima_core::settings::ThemeSettings),
    ("control-strip", anima_core::settings::ControlStripSettings),
    ("cards", anima_core::settings::CardsSettings),
    ("stage-model", anima_core::settings::StageModelSettings),
    ("captions", anima_core::settings::CaptionsSettings),
    ("stage-window", anima_core::settings::StageWindowSettings),
    ("positioning", anima_core::settings::PositioningSettings),
    ("spine", anima_core::settings::SpineSettings),
    ("mmd", anima_core::settings::MmdSettings),
    ("live2d", anima_core::settings::Live2dSettings),
    ("audio-device", anima_core::settings::AudioDeviceSettings),
    ("user-profile", anima_core::settings::UserProfileSettings),
    // B-H1 (wave60): no `local-llm` row. The core lane gates
    // `LocalLlmSettings` on anima-core's `local-llm` feature, which the
    // daemon builds OFF (`default-features = false`; duplicate-ggml link
    // failure), and the core intent is that the surface is not offered in
    // such builds. `settings.get/set("local-llm")` then fails closed as an
    // unknown section instead of referencing a type that does not exist.
    ("consciousness", anima_core::settings::ConsciousnessSettings),
    ("chat-provider", anima_core::settings::ChatProviderSettings),
    ("speech", anima_core::settings::SpeechSettings),
    ("hearing", anima_core::settings::HearingSettings),
    ("vision", anima_core::settings::VisionSettings),
    ("mcp", anima_core::settings::McpSettings),
    ("discord", anima_core::settings::DiscordSettings),
    ("onboarding", anima_core::settings::OnboardingSettings),
    ("dating-sim", anima_core::settings::DatingSimSettings),
    ("voices", VoiceDesignsSettings),
    ("model-favorites", ModelFavoritesSettings),
    ("factorio", anima_core::settings::FactorioSettings),
    ("twitter", anima_core::settings::TwitterSettings),
);

/// Secret-bearing sections and their token-free projections (H4 policy
/// table). Kept next to the public projection fns so the allowlist has
/// exactly one home; `settings_get` consults this table first and fails
/// closed for any section that is neither registered nor listed here.
const SECRET_SETTINGS_PROJECTIONS: &[(&str, SettingsLoadFn)] = &[
    ("mcp", mcp_view),
    ("discord", discord_view),
    ("twitter", twitter_view),
];

/// All reloadable settings views for recovering from dropped notifications.
pub fn settings_section_names() -> impl Iterator<Item = &'static str> {
    SETTINGS_SECTIONS.iter().map(|(section, ..)| *section)
}

/// Resolve a settings-section name to its typed load/save operations.
///
/// Single source of truth for the supported sections: `settings_get` and
/// `settings_set` both route through here, so registering a section is one edit
/// in [`settings_sections!`].
fn settings_section(section: &str) -> Option<(SettingsLoadFn, SettingsSaveFn)> {
    SETTINGS_SECTIONS
        .iter()
        .find(|(key, _, _, _)| *key == section)
        .map(|(_, load, save, _)| (*load, *save))
}

/// Whether `settings.get` for this section requires the `allowActions`
/// opt-in (H4 gate). True exactly when the section has a secret-bearing
/// projection in [`SECRET_SETTINGS_PROJECTIONS`]; public sections stay
/// ungated reads. The gateway consults this so the gate and the masking
/// policy cannot drift apart.
pub fn settings_section_requires_actions(section: &str) -> bool {
    SECRET_SETTINGS_PROJECTIONS
        .iter()
        .any(|(key, _)| *key == section)
}

/// Projection policy for one section (H4): the secret table wins, then the
/// registered `Public` default; anything else is `None` (fail closed).
fn settings_projection(section: &str) -> Option<SettingsProjection> {
    if let Some((_, view)) = SECRET_SETTINGS_PROJECTIONS
        .iter()
        .find(|(key, _)| *key == section)
    {
        return Some(SettingsProjection::Masked(*view));
    }
    SETTINGS_SECTIONS
        .iter()
        .find(|(key, _, _, _)| *key == section)
        .map(|(_, _, _, projection)| *projection)
}

/// Project the stored Discord section into its token-free wire view.
///
/// Shared by `settings_get` and `discord_settings_get` so the data-layer read
/// and the gateway's dedicated read cannot drift apart.
fn discord_view(store: &anima_core::settings::SettingsStore) -> Result<serde_json::Value, String> {
    let settings: anima_core::settings::DiscordSettings = store
        .load_section()
        .map_err(|_| "load failed".to_string())?;
    serde_json::to_value(settings.public_view()).map_err(|_| "serialize failed".to_string())
}

/// Project the stored MCP section into its secret-free wire view.
///
/// Shared by `settings_get` and `mcp_config_get` so the data-layer read and
/// the gateway's dedicated read cannot drift apart. Fails closed on a
/// missing or undecodable blob rather than echoing stored credentials.
fn mcp_view(store: &anima_core::settings::SettingsStore) -> Result<serde_json::Value, String> {
    let stored = store
        .load_opt::<serde_json::Value>(anima_core::settings::McpSettings::KEY)
        .map_err(|_| "load failed".to_string())?
        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
    Ok(mask_mcp_config(&stored))
}

/// Project the stored Twitter section into its credential-free wire view.
///
/// Shared by `settings_get` and the gateway's dedicated read so the two
/// cannot drift apart. Fails closed on an undecodable blob rather than
/// echoing stored credentials.
fn twitter_view(store: &anima_core::settings::SettingsStore) -> Result<serde_json::Value, String> {
    let settings: anima_core::settings::TwitterSettings = store
        .load_section()
        .map_err(|_| "load failed".to_string())?;
    serde_json::to_value(settings.public_view()).map_err(|_| "serialize failed".to_string())
}

/// Merge a primary PATCH and its mirror selection, then commit both in one
/// transaction so a rejected mirror cannot leave a half-applied selection.
fn save_mirrored<P, M>(
    store: &anima_core::settings::SettingsStore,
    patch: serde_json::Value,
    selection: serde_json::Map<String, serde_json::Value>,
) -> Result<(), String>
where
    P: anima_core::settings::SettingsSection,
    M: anima_core::settings::SettingsSection,
{
    let primary = merged_section::<P>(store, patch)?;
    let mirror = merged_section::<M>(store, serde_json::Value::Object(selection))?;
    store
        .save_pair((P::KEY, &primary), (M::KEY, &mirror))
        .map_err(|_| "save failed".to_string())
}

/// Project a stored provider into secret-free provider metadata.
///
/// `ProviderInfo` has no config field, but system/pooled rows carry managed
/// credentials in their config blob. Strip secret-shaped keys before reading
/// any settings out of it so a future DTO field cannot leak them by accident.
fn provider_info(p: &StoredProvider) -> anima_types::ProviderInfo {
    let public = public_provider_config(p);
    let config = public.as_object();
    anima_types::ProviderInfo {
        id: p.id.clone(),
        kind: serde_json::to_string(&p.kind)
            .unwrap_or_else(|_| "\"unknown\"".to_string())
            .trim_matches('"')
            .to_string(),
        model: config
            .and_then(|o| o.get("model"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        // `ProviderConfig` serializes this as `base_url`; only older/foreign
        // rows carry the camelCase spelling. Reading just `baseUrl` reported
        // an empty base URL for every provider written through the daemon.
        base_url: config
            .and_then(|o| o.get("base_url").or_else(|| o.get("baseUrl")))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        enabled: p.enabled,
        updated_at: p.updated_at,
        instance_id: if p.instance_id.is_empty() {
            None
        } else {
            Some(p.instance_id.clone())
        },
        label: if p.label.is_empty() {
            None
        } else {
            Some(p.label.clone())
        },
        is_primary: p.is_primary,
        config: public,
    }
}

/// Secret-redacted projection of a stored config (V-01/V-02/W4 options-bag).
///
/// One funnel for every config echo: `strip_secret_config_keys` drops
/// secret-shaped keys recursively. Used by `providers.get_instance`,
/// `providers.validate` (via `providers_list` projection) and the
/// `ProviderInfo.config` field so the three paths cannot drift.
fn redacted_config(config: &serde_json::Value) -> serde_json::Value {
    anima_core::providers::strip_secret_config_keys(config)
}

const CUSTOM_SPEECH_ID: &str = "openai-compatible-audio-speech";

fn public_provider_config(row: &StoredProvider) -> serde_json::Value {
    let mut public = redacted_config(&row.config);
    let cloud_stt = cloud_transcription_definition(&row.id).is_some();
    if row.id == CUSTOM_SPEECH_ID || cloud_stt {
        for field in ["base_url", "baseUrl"] {
            if let Some(value) = public.get_mut(field) {
                if value.as_str().map_or(cloud_stt, |url| {
                    !url.is_empty() && provider_endpoint_origin(url).is_none()
                }) {
                    // Legacy endpoints may carry inline credentials. A masked
                    // echo is not an instruction to replace them on disk.
                    *value = MCP_SECRET_MASK.into();
                }
            }
        }
    }
    public
}

fn usable_speech_key(key: &str) -> bool {
    !key.trim().is_empty() && key.trim() != MCP_SECRET_MASK
}

fn speech_field<'a>(
    config: &'a serde_json::Map<String, serde_json::Value>,
    canonical: &str,
    alias: &str,
) -> Option<&'a str> {
    config
        .get(canonical)
        .or_else(|| config.get(alias))
        .and_then(|value| value.as_str())
}

// A newly supplied speech destination may keep an existing credential only
// on the same origin. Missing or malformed origins never establish trust.
fn check_speech_rebinding(
    stored: &serde_json::Map<String, serde_json::Value>,
    incoming: &serde_json::Map<String, serde_json::Value>,
    rotate: bool,
) -> Result<(), String> {
    let old_url = speech_field(stored, "base_url", "baseUrl");
    let new_url = speech_field(incoming, "base_url", "baseUrl");
    if new_url == old_url {
        return Ok(());
    }
    let origin = new_url
        .and_then(provider_endpoint_origin)
        .ok_or_else(|| "providers.save: choose a valid HTTP(S) speech endpoint".to_string())?;
    let Some(old_key) =
        speech_field(stored, "api_key", "apiKey").filter(|key| usable_speech_key(key))
    else {
        return Ok(());
    };
    if old_url.and_then(provider_endpoint_origin).as_ref() == Some(&origin) {
        return Ok(());
    }
    let replaces_key = rotate
        && speech_field(incoming, "api_key", "apiKey")
            .is_some_and(|key| usable_speech_key(key) && key.trim() != old_key.trim());
    if !replaces_key {
        return Err(
            "providers.save: enter a new API key when changing the speech endpoint origin"
                .to_string(),
        );
    }
    Ok(())
}

const UNSUPPORTED_PROVIDER: &str =
    "unsupported provider; choose a local or OpenAI-compatible provider";

fn require_provider_id(id: &str) -> Result<(), String> {
    if is_retired_provider_id(id) {
        return Err(UNSUPPORTED_PROVIDER.to_string());
    }
    Ok(())
}

/// Resolve the original primary or exact instance before checking eligibility.
/// A retired account must not look absent: callers may use a default client
/// for a missing row. `*` addresses only the empty default instance.
pub fn lookup_instance(
    repo: &anima_store::ProviderRepo,
    provider_id: &str,
    instance_id: Option<&str>,
) -> Result<Option<StoredProvider>, String> {
    require_provider_id(provider_id)?;
    if provider_id.is_empty() || provider_id.contains(':') {
        return Err(INVALID_SELECTOR.to_string());
    }
    let row = match instance_id {
        None => repo.get(provider_id),
        Some(want) => repo.get_instance(provider_id, instance_suffix(provider_id, want)?),
    }
    .map_err(|_| "provider query failed".to_string())?;
    if let Some(account) = &row {
        if !is_supported_provider(account) {
            return Err(UNSUPPORTED_PROVIDER.to_string());
        }
        // ProviderRepo::get also returns the newest named account when the
        // primary/default is absent. That account was not selected.
        if instance_id.is_none() && !account.is_primary && !account.instance_id.is_empty() {
            return Err(
                "provider has no primary or default instance; choose a named instance".to_string(),
            );
        }
    }
    Ok(row)
}

// A selector can refer to an unsaved definition or local engine. A saved
// account, however, must pass the same identity gate as an execution request.
fn check_provider_selection(
    repo: &anima_store::ProviderRepo,
    id: Option<&str>,
) -> Result<(), String> {
    if let Some(id) = id.filter(|id| !id.trim().is_empty()) {
        let (family, instance) =
            selection_parts(id.trim()).ok_or_else(|| INVALID_SELECTOR.to_string())?;
        lookup_instance(repo, family, instance)?;
    }
    Ok(())
}

fn canonical_provider_config_key(key: &str) -> &str {
    match key {
        "apiKey" => "api_key",
        "baseUrl" => "base_url",
        "accountId" => "account_id",
        other => other,
    }
}

/// Overlay inline provider config fields (which may use camelCase aliases like
/// `apiKey`/`baseUrl`/`accountId`) onto a stored snake_case config map without
/// leaving duplicate alias keys that would break `ProviderConfig` deserialization.
fn merge_provider_config_overlay(
    base: &mut serde_json::Map<String, serde_json::Value>,
    overlay: &serde_json::Map<String, serde_json::Value>,
) {
    for (alias, canonical) in [
        ("apiKey", "api_key"),
        ("baseUrl", "base_url"),
        ("accountId", "account_id"),
    ] {
        if let Some(val) = base.remove(alias) {
            base.entry(canonical.to_string()).or_insert(val);
        }
    }
    for (k, v) in overlay {
        let canonical = canonical_provider_config_key(k);
        match canonical {
            "api_key" => {
                base.remove("apiKey");
            }
            "base_url" => {
                base.remove("baseUrl");
            }
            "account_id" => {
                base.remove("accountId");
            }
            _ => {}
        }
        base.insert(canonical.to_string(), v.clone());
    }
}

const INVALID_SELECTOR: &str = "invalid provider selector; choose an account again";

/// An omitted instance may select a primary or delete a whole family. An
/// invalid or ambiguous explicit field must never be treated as omission.
pub fn provider_instance_field(payload: &serde_json::Value) -> Result<Option<&str>, String> {
    match (payload.get("instanceId"), payload.get("instance_id")) {
        (None, None) => Ok(None),
        (Some(serde_json::Value::String(id)), None)
        | (None, Some(serde_json::Value::String(id)))
            if id.trim() == id =>
        {
            Ok(Some(id))
        }
        _ => Err(INVALID_SELECTOR.to_string()),
    }
}

// A separate instanceId is a suffix, not a composite selector. Never strip
// repeated prefixes: an old prefixed row and a bare suffix may both exist.
fn instance_suffix<'a>(family: &str, instance: &'a str) -> Result<&'a str, String> {
    if instance.trim() != instance
        || instance
            .strip_prefix(family)
            .is_some_and(|s| s.starts_with(':'))
    {
        return Err(INVALID_SELECTOR.to_string());
    }
    Ok(if instance == "*" { "" } else { instance })
}

/// Split a selector for the gateway. An empty family signals an invalid
/// request; in particular `family:` cannot fall through to the primary.
pub fn split_instance_key(
    provider_id: &str,
    instance_id: Option<&str>,
) -> (String, Option<String>) {
    let Some((family, suffix)) = selection_parts(provider_id.trim()) else {
        return (String::new(), None);
    };
    let instance = match instance_id {
        Some(id) => match instance_suffix(family, id) {
            Ok(id) if suffix.is_none_or(|suffix| suffix == id) => Some(id),
            _ => return (String::new(), None),
        },
        None => suffix,
    };
    (family.to_string(), instance.map(str::to_string))
}

/// Inline forms can name both a definition and an account. They must agree
/// before either validation or discovery can borrow that account's key.
fn probe_instance(
    repo: &anima_store::ProviderRepo,
    definition: &str,
    hint: Option<&str>,
    instance: Option<&str>,
) -> Result<Option<StoredProvider>, String> {
    let (family, selected) = split_instance_key(hint.unwrap_or(definition), instance);
    let row = lookup_instance(repo, &family, selected.as_deref())?;
    if family != definition {
        return Err(INVALID_SELECTOR.to_string());
    }
    Ok(row)
}

/// Whether a config carries any usable credential (presence only, V-02).
///
/// Mirrors TS `redactSecrets` key pattern (`validation.ts:10`):
/// `key|secret|token|password|credential|authorization` on the normalized
/// key. Values are never returned — only the boolean.
fn has_credential(config: &serde_json::Map<String, serde_json::Value>) -> bool {
    fn secret_shaped(key: &str) -> bool {
        let n: String = key
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        [
            "key",
            "secret",
            "token",
            "password",
            "credential",
            "authorization",
        ]
        .iter()
        .any(|p| n.contains(p))
    }
    config
        .iter()
        .any(|(k, v)| secret_shaped(k) && v.as_str().is_some_and(|s| !s.trim().is_empty()))
}

/// Scrub a provider error string before it reaches a wire `reason`.
///
/// Upstream errors can embed the request URL. Replace credential-like
/// query values and `Bearer …` runs with
/// `***`, collapse whitespace, and cap length. Field names survive so the
/// remedy stays actionable.
pub fn sanitize_provider_error(err: &str) -> String {
    let cleaned: String = err
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut scrubbed = cleaned;
    for marker in ["key=", "apikey=", "api_key=", "token=", "access_token="] {
        let mut from = 0;
        while from < scrubbed.len() {
            let lower = scrubbed.to_ascii_lowercase();
            let Some(pos) = lower[from..].find(marker) else {
                break;
            };
            let start = from + pos + marker.len();
            let mut end = start;
            for (i, ch) in scrubbed[start..].char_indices() {
                if ch == '&' || ch == ' ' || ch == '"' || ch == '\'' {
                    end = start + i;
                    break;
                }
                end = start + i + ch.len_utf8();
            }
            if end > start {
                scrubbed.replace_range(start..end, "***");
                from = start + 3;
            } else {
                from = start;
            }
        }
    }
    let mut bearer_from = 0;
    while bearer_from < scrubbed.len() {
        let lower = scrubbed.to_ascii_lowercase();
        let Some(pos) = lower[bearer_from..].find("bearer ") else {
            break;
        };
        let start = bearer_from + pos + "bearer ".len();
        let end = scrubbed[start..]
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
            .map(|i| start + i)
            .unwrap_or(scrubbed.len());
        if end > start {
            scrubbed.replace_range(start..end, "***");
            bearer_from = start + 3;
        } else {
            bearer_from = start;
        }
    }
    let collapsed: String = scrubbed.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(300).collect()
}

/// The complete account projection for one microphone consent decision.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictationReview {
    id: String,
    instance_id: String,
    enabled: bool,
    updated_at: i64,
    guarded_transcription: bool,
}

const INVALID_DICTATION: &str =
    "stt.transcribe: verify the saved transcription account and record again";

struct DictationGuard<'a> {
    instance_id: &'a str,
    updated_at: i64,
}

// A misspelled guard must not downgrade a recording to an unguarded batch.
// Inspect only keys and selection metadata; the audio may be large.
fn transcription_selector(
    value: &serde_json::Value,
) -> Result<(Option<&str>, Option<DictationGuard<'_>>), String> {
    let invalid = || INVALID_DICTATION.to_string();
    let fields = value.as_object().ok_or_else(invalid)?;
    if fields.keys().any(|key| {
        !matches!(
            key.as_str(),
            "path"
                | "audio"
                | "data"
                | "language"
                | "sampleRate"
                | "sample_rate"
                | "model"
                | "providerId"
                | "provider_id"
                | "expectedProviderId"
                | "expectedUpdatedAt"
        )
    }) || (fields.contains_key("providerId") && fields.contains_key("provider_id"))
    {
        return Err(invalid());
    }
    if !fields.contains_key("expectedProviderId") && !fields.contains_key("expectedUpdatedAt") {
        let hint = fields
            .get("providerId")
            .or_else(|| fields.get("provider_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        return Ok((hint, None));
    }
    let original = value["providerId"].as_str().ok_or_else(invalid)?;
    let exact = value["expectedProviderId"].as_str().ok_or_else(invalid)?;
    let updated_at = value["expectedUpdatedAt"]
        .as_i64()
        .filter(|stamp| *stamp > 0)
        .ok_or_else(invalid)?;
    let Some((family, Some(instance_id))) = selection_parts(exact) else {
        return Err(invalid());
    };
    if family == "whisper-local" || (original != family && original != exact) {
        return Err(invalid());
    }
    Ok((
        Some(original),
        Some(DictationGuard {
            instance_id,
            updated_at,
        }),
    ))
}

fn cloud_transcription_definition(id: &str) -> Option<TranscriptionDefinition> {
    TRANSCRIPTION_REGISTRY
        .iter()
        .copied()
        .find(|(family, _, _)| *family == id && *family != "whisper-local")
}

fn stt_cloud_endpoint<'a>(def: &str, base_url: &'a str) -> Result<&'a str, String> {
    let def = def.trim();
    let Some((_, _, default_base)) = cloud_transcription_definition(def) else {
        return Err(format!(
            "stt.transcribe: provider `{def}` is not a cloud transcription provider; use whisper-local for the local engine"
        ));
    };
    let base_url = match base_url.trim() {
        "" => default_base.unwrap_or_default(),
        url => url,
    }
    .trim_end_matches('/');
    if base_url.is_empty() {
        return Err(format!(
            "stt.transcribe: provider `{def}` has no baseUrl; set baseUrl in its saved config (providers.save) and retry"
        ));
    }
    Ok(base_url)
}

// As in the native account editor, don't reserialize an opaque integer that
// serde_json could only represent by rounding it to a floating-point number.
fn ambiguous_stt_number(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Number(n) if n.is_f64() => n
            .as_f64()
            .is_some_and(|v| v <= i64::MIN as f64 || v >= u64::MAX as f64),
        serde_json::Value::Object(map) => map.values().any(ambiguous_stt_number),
        serde_json::Value::Array(values) => values.iter().any(ambiguous_stt_number),
        _ => false,
    }
}

fn stt_patch_field<'a>(
    payload: &'a serde_json::Value,
    canonical: &str,
    alias: &str,
) -> Result<Option<&'a str>, String> {
    let mut edit = None;
    for field in [canonical, alias] {
        let Some(value) = payload.get(field) else {
            continue;
        };
        let value = value
            .as_str()
            .ok_or_else(|| "providers.save: invalid transcription field".to_string())?;
        if value.trim() == MCP_SECRET_MASK || (canonical == "api_key" && value.trim().is_empty()) {
            continue;
        }
        if edit.replace(value).is_some() {
            return Err("providers.save: ambiguous transcription field".to_string());
        }
    }
    Ok(edit)
}

// Patch only the two routing fields. An untouched legacy spelling stays
// untouched; an explicit repair replaces both spellings with one value.
fn patch_cloud_transcription(
    id: &str,
    config: &mut serde_json::Map<String, serde_json::Value>,
    payload: &serde_json::Value,
    rotate: bool,
) -> Result<(), String> {
    let endpoint = stt_patch_field(payload, "base_url", "baseUrl")?;
    let key = stt_patch_field(payload, "api_key", "apiKey")?;
    if endpoint.is_none() && key.is_none() {
        return Ok(());
    }
    let old_keys = ["api_key", "apiKey"].map(|field| {
        config
            .get(field)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|k| usable_speech_key(k))
    });
    let has_key = old_keys.iter().any(Option::is_some);
    let key = key.filter(|_| rotate || !has_key);
    let fresh = rotate && key.is_some_and(|new| !old_keys.contains(&Some(new.trim())));
    let invalid = || "providers.save: configure a valid transcription endpoint".to_string();
    let rebind =
        || "providers.save: enter a new API key for the transcription endpoint".to_string();
    let origin = |url: &str| {
        stt_cloud_endpoint(id, url)
            .ok()
            .and_then(provider_endpoint_origin)
    };
    let bases = [config.get("base_url"), config.get("baseUrl")];
    if let Some(url) = endpoint {
        // Clearing an override can also move the key: compare the effective
        // registry URL in both directions, not just the literal PATCH fields.
        let target = origin(url).ok_or_else(invalid)?;
        if has_key && !fresh {
            let same_origin = if bases == [None, None] {
                origin("").as_ref() == Some(&target)
            } else {
                bases
                    .iter()
                    .flatten()
                    .all(|value| value.as_str().and_then(origin).as_ref() == Some(&target))
            };
            if !same_origin {
                return Err(rebind());
            }
        }
    } else if key.is_some() {
        // Don't bind a newly typed credential to a malformed or ambiguous row.
        let saved = match bases {
            [None, None] => "",
            [Some(v), None] | [None, Some(v)] => v.as_str().ok_or_else(invalid)?,
            [Some(_), Some(_)] => return Err(invalid()),
        };
        origin(saved).ok_or_else(invalid)?;
    }
    if key.is_some() && old_keys.iter().all(Option::is_some) && !fresh {
        return Err(rebind());
    }
    if let Some(url) = endpoint {
        config.remove("baseUrl");
        config.insert("base_url".into(), url.into());
    }
    if let Some(key) = key {
        config.remove("apiKey");
        config.insert("api_key".into(), key.into());
    }
    Ok(())
}

/// All non-local transcription definitions use multipart `/audio/transcriptions`.
/// Credentials and endpoint overrides must come from the selected saved row.
pub(crate) fn stt_cloud_selection(
    def: &str,
    base_url: &str,
    api_key: Option<&str>,
    model: Option<&str>,
) -> Result<(String, Option<String>, Option<String>), String> {
    let base_url = stt_cloud_endpoint(def, base_url)?;
    let api_key = api_key
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_string);
    let model = model.map(str::trim).filter(|m| !m.is_empty());
    if model.is_some_and(anima_stt::stt::openai::is_local_model_path) {
        return Err(
            "stt.transcribe: choose a remote model name instead of a local file".to_string(),
        );
    }
    Ok((base_url.to_string(), api_key, model.map(str::to_string)))
}

fn custom_speech_admission(endpoint: &str, key: Option<&str>) -> Result<(), String> {
    if provider_endpoint_origin(endpoint).is_none() {
        return Err("speech: configure a valid HTTP(S) baseUrl for this account".to_string());
    }
    if !key.is_some_and(usable_speech_key) && !provider_endpoint_is_loopback(endpoint) {
        return Err("speech: save an API key for a non-local speech endpoint".to_string());
    }
    Ok(())
}

/// Whether this canonical speech definition has a daemon synthesizer.
/// Validation, capabilities and `speech.synthesize` use the same catalog.
pub fn speech_synthesize_admits(provider_id: &str) -> bool {
    anima_speech::find_tts_provider(provider_id)
        .is_some_and(|def| def.kind != anima_speech::TtsProviderKind::Unsupported)
}

/// Normalize client aliases to Rust catalog ids before checking capabilities.
pub fn normalize_speech_provider_id(provider_id: &str) -> String {
    match provider_id.trim() {
        "kokoro" => "kokoro-local".to_string(),
        "moss" => "moss-nano-local".to_string(),
        "pocket" => "pocket-tts-local".to_string(),
        "ming3" => "ming3-local".to_string(),
        other => other.to_string(),
    }
}

/// Definitions whose validation must not probe the network (V-02):
/// loopback/local servers (a down local server is not a misconfig verdict)
/// and native in-process engines.
fn definitions_without_probe(definition_id: &str) -> bool {
    if matches!(
        definition_id,
        "llama-cpp-local" | "laya-local" | "openjev-local"
    ) {
        return true;
    }
    let registry = anima_llm::ProviderRegistry::new();
    registry.get(definition_id).is_some_and(|d| {
        d.base_url.is_some_and(|u| {
            let lower = u.to_ascii_lowercase();
            lower.contains("localhost") || lower.contains("127.0.0.1") || lower.contains("[::1]")
        })
    })
}

/// On-device adapters that stay client-side (V-04): the daemon owns
/// lifecycle bookkeeping only and never fakes a load.
const CLIENT_SIDE_ENGINES: &[&str] = &[
    "web-rwkv",
    "web-llm",
    "apple-core-ai",
    "whisper-local",
    "moondream-local",
    "blip-local",
    "moss-nano-local",
    "pocket-tts-local",
    "ming3-local",
];

/// Kokoro stock voices `(id, name, gender, code, title)`.
/// Mirrors `workers/kokoro/constants.ts` `KOKORO_VOICES` + language map.
const KOKORO_VOICES: &[(&str, &str, &str, &str, &str)] = &[
    ("af_heart", "Heart", "Female", "en-US", "English (US)"),
    ("af_alloy", "Alloy", "Female", "en-US", "English (US)"),
    ("af_aoede", "Aoede", "Female", "en-US", "English (US)"),
    ("af_bella", "Bella", "Female", "en-US", "English (US)"),
    ("af_jessica", "Jessica", "Female", "en-US", "English (US)"),
    ("af_kore", "Kore", "Female", "en-US", "English (US)"),
    ("af_nicole", "Nicole", "Female", "en-US", "English (US)"),
    ("af_nova", "Nova", "Female", "en-US", "English (US)"),
    ("af_river", "River", "Female", "en-US", "English (US)"),
    ("af_sarah", "Sarah", "Female", "en-US", "English (US)"),
    ("af_sky", "Sky", "Female", "en-US", "English (US)"),
    ("am_adam", "Adam", "Male", "en-US", "English (US)"),
    ("am_echo", "Echo", "Male", "en-US", "English (US)"),
    ("am_eric", "Eric", "Male", "en-US", "English (US)"),
    ("am_fenrir", "Fenrir", "Male", "en-US", "English (US)"),
    ("am_liam", "Liam", "Male", "en-US", "English (US)"),
    ("am_michael", "Michael", "Male", "en-US", "English (US)"),
    ("am_onyx", "Onyx", "Male", "en-US", "English (US)"),
    ("am_puck", "Puck", "Male", "en-US", "English (US)"),
    ("am_santa", "Santa", "Male", "en-US", "English (US)"),
    ("bf_emma", "Emma", "Female", "en-GB", "English (UK)"),
    ("bf_isabella", "Isabella", "Female", "en-GB", "English (UK)"),
    ("bm_george", "George", "Male", "en-GB", "English (UK)"),
    ("bm_lewis", "Lewis", "Male", "en-GB", "English (UK)"),
    ("bf_alice", "Alice", "Female", "en-GB", "English (UK)"),
    ("bf_lily", "Lily", "Female", "en-GB", "English (UK)"),
    ("bm_daniel", "Daniel", "Male", "en-GB", "English (UK)"),
    ("bm_fable", "Fable", "Male", "en-GB", "English (UK)"),
];

/// Ming3 built-in voices `(id, name, gender, code, title)`.
/// Mirrors `providers/ming3-catalog.ts` `MING3_BUILTIN_VOICES`.
const MING3_BUILTIN_VOICES: &[(&str, &str, &str, &str, &str)] = &[
    ("US_Emma", "US Emma", "female", "en-US", "English (US)"),
    ("US_James", "US James", "male", "en-US", "English (US)"),
    ("US_Stella", "US Stella", "female", "en-US", "English (US)"),
    ("UK_George", "UK George", "male", "en-GB", "English (UK)"),
    (
        "UK_Charlotte",
        "UK Charlotte",
        "female",
        "en-GB",
        "English (UK)",
    ),
];

/// Batch transcription adapters `(id, label, default endpoint)`.
type TranscriptionDefinition = (&'static str, &'static str, Option<&'static str>);
const TRANSCRIPTION_REGISTRY: &[TranscriptionDefinition] = &[
    ("whisper-local", "Whisper (Local)", None),
    (
        "openai-audio-transcription",
        "OpenAI",
        Some("https://api.openai.com/v1"),
    ),
    (
        "openai-compatible-audio-transcription",
        "OpenAI Compatible",
        None,
    ),
    (
        "openrouter-audio-transcription",
        "OpenRouter",
        Some("https://openrouter.ai/api/v1"),
    ),
    (
        "xai-audio-transcription",
        "xAI",
        Some("https://api.x.ai/v1"),
    ),
    (
        "comet-api-transcription",
        "CometAPI",
        Some("https://api.cometapi.com/v1"),
    ),
];

/// Use the same curated free-AI catalog as the local runtime.
const FREE_AI_CATALOG_JSON: &str =
    include_str!("../../anima-core/assets/free-ai-catalog-baseline.json");

/// Coarse, secret-free snapshot of core/store availability.
#[derive(Debug, Clone)]
pub struct CoreSnapshot {
    /// Whether the store/core opened successfully.
    pub available: bool,
    /// Sanitized reason when unavailable (no secrets, no paths).
    pub reason: Option<String>,
    /// Number of persisted sessions (0 when unavailable).
    pub session_count: u64,
    /// Number of persisted messages (0 when unavailable).
    pub message_count: u64,
}

/// Owns the daemon-side core state. Shared via `Arc`; handlers read a
/// snapshot without holding a lock across `.await`.
#[derive(Clone)]
pub struct CoreService {
    inner: Arc<Mutex<CoreInner>>,
}

struct CoreInner {
    core: Option<AppCore>,
    // Includes removed revisions so recreation cannot inherit a consent or deletion guard.
    provider_revision: i64,
    available: bool,
    reason: Option<String>,
    session_count: u64,
    message_count: u64,
    /// Daemon-local Discord lifecycle flag. No client or network connection is
    /// owned here; start/stop only flip this bit.
    discord_running: bool,
    /// In-memory event log service (single writer).
    event_log: anima_core::EventLogService,
    /// Daemon-owned ACP agent registry path (`acp.json` beside the store).
    /// `None` when no platform data dir exists (registry then reads empty).
    acp_registry_path: Option<PathBuf>,
}

/// Shared id normalization for card metadata reads and writes: both paths must
/// trim client-supplied ids identically, otherwise a whitespace-padded id
/// writes one row and reads a different one.
fn normalized_card_id(id: &str) -> Result<&str, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("missing id".to_string());
    }
    Ok(id)
}

impl CoreService {
    /// Open the store using the same rules as Slint: an explicit profile dir
    /// wins, otherwise the platform data dir + `airi-slint/airi.sqlite`.
    pub fn open(profile: Option<PathBuf>) -> Self {
        let (path, acp_registry_path): (PathBuf, Option<PathBuf>) = match profile {
            Some(p) => {
                let registry = p.join(ACP_REGISTRY_FILE);
                (p.join("airi.sqlite"), Some(registry))
            }
            None => match dirs::data_dir() {
                Some(d) => {
                    let dir = d.join("airi-slint");
                    let registry = dir.join(ACP_REGISTRY_FILE);
                    (dir.join("airi.sqlite"), Some(registry))
                }
                None => {
                    return Self::unavailable("no platform data directory".to_string());
                }
            },
        };

        match Database::open(&path) {
            Ok(db) => {
                // `list()`/`list_all()` materialized the entire messages table
                // just to take `.len()`. Two `count(*)` queries give the same
                // status numbers without a full-table scan at startup.
                let (sessions, messages) = Self::quick_counts(&db).unwrap_or((0, 0));
                let core = AppCore::new(db);
                let discord_running = core
                    .settings()
                    .load_opt::<serde_json::Value>("settings/discord")
                    .ok()
                    .flatten()
                    .and_then(|value| value.get("discordRunning").and_then(|v| v.as_bool()))
                    .unwrap_or(false);
                Self {
                    inner: Arc::new(Mutex::new(CoreInner {
                        core: Some(core),
                        provider_revision: 0,
                        available: true,
                        reason: None,
                        session_count: sessions,
                        message_count: messages,
                        discord_running,
                        event_log: anima_core::EventLogService::new(),
                        acp_registry_path,
                    })),
                }
            }
            Err(_) => Self::unavailable("store open failed".to_string()),
        }
    }

    fn unavailable(reason: String) -> Self {
        Self {
            inner: Arc::new(Mutex::new(CoreInner {
                core: None,
                provider_revision: 0,
                available: false,
                reason: Some(reason),
                session_count: 0,
                message_count: 0,
                discord_running: false,
                event_log: anima_core::EventLogService::new(),
                acp_registry_path: None,
            })),
        }
    }

    /// Cheap session/message counts for the health snapshot. Uses the same
    /// public `with_connection` escape hatch `anima_core::vault::stats` uses;
    /// no full-row materialization.
    fn quick_counts(db: &anima_store::Database) -> Result<(u64, u64), String> {
        db.with_connection(|conn| {
            let sessions: i64 =
                conn.query_row("select count(*) from sessions", [], |r| r.get(0))?;
            let messages: i64 =
                conn.query_row("select count(*) from messages", [], |r| r.get(0))?;
            Ok((sessions as u64, messages as u64))
        })
        .map_err(|_| "count query failed".to_string())
    }

    /// Whether core/store is available.
    pub fn available(&self) -> bool {
        self.inner.lock().map(|g| g.available).unwrap_or(false)
    }

    /// Recompute the cached session/message counts from the store.
    /// Best-effort: a failed count leaves the last known counts in place.
    fn refresh_counts_locked(guard: &mut CoreInner) {
        let counts = guard
            .core
            .as_ref()
            .and_then(|core| Self::quick_counts(&core.db).ok());
        if let Some((sessions, messages)) = counts {
            guard.session_count = sessions;
            guard.message_count = messages;
        }
    }

    /// Read a snapshot without holding the lock across await.
    pub fn snapshot(&self) -> Result<CoreSnapshot, String> {
        let g = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        Ok(CoreSnapshot {
            available: g.available,
            reason: g.reason.clone(),
            session_count: g.session_count,
            message_count: g.message_count,
        })
    }

    /// Map a snapshot into the channel wire DTO.
    pub fn status_reply(&self) -> Result<anima_channel::wire::CoreStatusReply, String> {
        let snap = self.snapshot()?;
        Ok(anima_channel::wire::CoreStatusReply {
            app: env!("CARGO_PKG_NAME").to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            core_available: snap.available,
            store_available: snap.available,
            store_health: if snap.available {
                "ok".to_string()
            } else {
                "unavailable".to_string()
            },
            protocol: "airi-channel/1".to_string(),
            session_count: snap.session_count,
            message_count: snap.message_count,
        })
    }

    /// List supported accounts without exposing secrets or changing stored rows.
    pub fn providers_list(&self) -> Result<anima_types::ProvidersListReply, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = &guard.core;
        let Some(core) = core else {
            return Err("store unavailable".to_string());
        };
        let repo = core.provider_repo();
        let providers = repo.list().map_err(|_| "store query failed".to_string())?;
        let infos = providers
            .iter()
            .filter(|row| is_supported_provider(row))
            .map(provider_info)
            .collect();
        Ok(anima_types::ProvidersListReply { providers: infos })
    }

    /// Discover models for one enabled provider. The core mutex is
    /// released before any network model discovery so long-running requests
    /// cannot stall other daemon operations; only non-secret model metadata is
    /// projected onto the wire.
    ///
    /// Unsaved-config form (V-02): when `definitionId` and/or `config` is
    /// present, discovery runs against the live registry definition plus the
    /// inline config (merged over any stored row) without requiring a saved
    /// enabled row — the settings test-connection-before-save flow.
    pub fn providers_models(
        &self,
        request: &anima_channel::wire::ProvidersModelsRequest,
    ) -> Result<anima_types::ProvidersModelsReply, String> {
        if let Some(id) = request.provider_id.as_deref() {
            require_provider_id(id)?;
        }
        if request.definition_id.is_some() || request.config.is_some() {
            return self.providers_models_unsaved(request);
        }
        let (chat, p, settings) = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            let core = guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?;
            let repo = core.provider_repo();
            let provider = if let Some(id) = request.provider_id.as_deref() {
                let (family, instance) = split_instance_key(id, None);
                lookup_instance(&repo, &family, instance.as_deref())?
            } else {
                // An unqualified request is unambiguous only if the original
                // list has one enabled account. Do not promote a hidden sibling.
                let mut rows = repo.list().map_err(|_| "store query failed".to_string())?;
                let mut enabled = rows.iter().enumerate().filter(|(_, row)| row.enabled);
                let Some((index, row)) = enabled.next() else {
                    return Err("provider not found".to_string());
                };
                if enabled.next().is_some()
                    || !is_supported_provider(row)
                    || (!row.is_primary
                        && (!row.instance_id.is_empty()
                            || rows
                                .iter()
                                .any(|other| other.id == row.id && other.is_primary)))
                {
                    return Err("provider not found".to_string());
                }
                Some(rows.swap_remove(index))
            }
            .filter(|row| row.enabled)
            .ok_or_else(|| "provider not found".to_string())?;
            let settings = anima_store::SettingsRepo::new(core.db.clone());
            (core.chat.clone(), provider, settings)
        };
        let models = chat_runtime().block_on(async {
            let resolved = anima_core::chat::resolve_provider(
                &chat.providers,
                &chat.registry(),
                &p.id,
                serde::Deserialize::deserialize(&p.config)
                    .map_err(|_| "invalid provider configuration".to_string())?,
                Some(&settings),
            )
            .await
            .map_err(|_| "provider model discovery failed".to_string())?;
            resolved
                .models()
                .await
                .map_err(|_| "provider model discovery failed".to_string())
        })?;
        Ok(anima_types::ProvidersModelsReply {
            provider_id: p.id.clone(),
            models: models
                .into_iter()
                .map(|m| anima_types::ProviderModelInfo {
                    id: m.id,
                    owned_by: m.owned_by,
                    name: None,
                    description: None,
                    capabilities: Vec::new(),
                    context_length: None,
                })
                .collect(),
        })
    }

    /// Unsaved-config model discovery: build a one-shot client from the live
    /// registry definition plus the caller's inline config and list models.
    /// No row is created; no secret is echoed.
    fn providers_models_unsaved(
        &self,
        request: &anima_channel::wire::ProvidersModelsRequest,
    ) -> Result<anima_types::ProvidersModelsReply, String> {
        let definition_id = request
            .definition_id
            .as_deref()
            .or(request.provider_id.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "providers.models: missing definitionId or providerId; set definitionId to a registry id (see providers.registry) and retry".to_string()
            })?
            .to_string();
        require_provider_id(&definition_id)?;
        let registry = anima_llm::ProviderRegistry::new();
        if registry.get(&definition_id).is_none() {
            return Err(format!(
                "providers.models: unknown definitionId `{definition_id}`; see providers.registry for valid ids and retry"
            ));
        }
        let mut merged = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            let core = guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?;
            let repo = core.provider_repo();
            let row = probe_instance(&repo, &definition_id, request.provider_id.as_deref(), None)?;
            match row.map(|row| row.config) {
                Some(serde_json::Value::Object(config)) => config,
                Some(_) => return Err("invalid provider configuration".to_string()),
                None => serde_json::Map::new(),
            }
        };
        if let Some(cfg) = request.config.as_ref().and_then(|v| v.as_object()) {
            merge_provider_config_overlay(&mut merged, cfg);
        }
        self.discover_models(&registry, definition_id, &serde_json::Value::Object(merged))
    }

    // Validation has already selected an instance. Never overlay the definition's
    // stored row a second time when probing that exact configuration.
    fn discover_models(
        &self,
        registry: &anima_llm::ProviderRegistry,
        definition_id: String,
        config: &serde_json::Value,
    ) -> Result<anima_types::ProvidersModelsReply, String> {
        let cfg: anima_llm::ProviderConfig = serde::Deserialize::deserialize(config)
            .map_err(|_| "invalid provider configuration".to_string())?;
        let settings = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            let core = guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?;
            anima_store::SettingsRepo::new(core.db.clone())
        };
        let chat_providers =
            std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        let models = chat_runtime().block_on(async {
            let resolved = anima_core::chat::resolve_provider(
                &chat_providers,
                registry,
                &definition_id,
                cfg,
                Some(&settings),
            )
            .await
            .map_err(|e| {
                format!(
                    "providers.models: {} (definitionId `{definition_id}`); check baseUrl/apiKey in config and retry",
                    sanitize_provider_error(&e.to_string())
                )
            })?;
            resolved.models().await.map_err(|e| {
                format!(
                    "providers.models: model discovery failed for definitionId `{definition_id}`: {}; check baseUrl/apiKey and retry",
                    sanitize_provider_error(&e.to_string())
                )
            })
        })?;
        Ok(anima_types::ProvidersModelsReply {
            provider_id: definition_id,
            models: models
                .into_iter()
                .map(|m| anima_types::ProviderModelInfo {
                    id: m.id,
                    owned_by: m.owned_by,
                    name: None,
                    description: None,
                    capabilities: Vec::new(),
                    context_length: None,
                })
                .collect(),
        })
    }

    /// Create or update a provider through the daemon-owned `ProviderRepo`.
    /// Accepts the secret only on input; the returned id is safe to put on the
    /// wire. Missing fields keep the stored value so a partial update cannot
    /// silently drop an api key. Credential-shaped keys are preserved unless
    /// the caller opts into rotation with the literal `rotateSecrets: true`.
    pub fn providers_save(&self, payload: &serde_json::Value) -> Result<String, String> {
        let mut guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        let repo = core.provider_repo();
        let id = payload
            .get("id")
            .or_else(|| payload.get("providerId"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing id".to_string())?;
        require_provider_id(id)?;
        if id.contains(':') {
            return Err(INVALID_SELECTOR.to_string());
        }
        // Normalize the wire value once: the definition guard and the save
        // path must agree on what a kind is, padded or not.
        let kind_text = payload
            .get("kind")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(definition_id) = payload
            .get("definitionId")
            .or_else(|| payload.get("definition_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            require_provider_id(definition_id)?;
            let registry = anima_llm::ProviderRegistry::new();
            let def = registry
                .get(definition_id)
                .ok_or_else(|| format!("unknown provider definition: {definition_id}"))?;
            if let Some(text) = kind_text {
                let requested: anima_store::ProviderKind =
                    serde_json::from_value(serde_json::Value::String(text.to_string()))
                        .map_err(|_| format!("unknown provider kind: {text}"))?;
                if serde_json::to_string(&requested).ok().as_deref()
                    != Some(&serde_json::to_string(&def.kind).unwrap_or_default())
                {
                    return Err(format!(
                        "provider kind {text} does not match definition {definition_id}"
                    ));
                }
            }
        }
        let instance_id =
            instance_suffix(id, provider_instance_field(payload)?.unwrap_or_default())?;
        let existing = repo
            .get_instance(id, instance_id)
            .map_err(|_| "provider query failed".to_string())?;
        // Never reuse an old adapter's saved key by changing the kind in a PATCH.
        if existing
            .as_ref()
            .is_some_and(|row| !is_supported_provider(row))
        {
            return Err(UNSUPPORTED_PROVIDER.to_string());
        }
        // A PATCH that omits `kind` (e.g. `{id, enabled:false}`) reuses the stored
        // kind; an explicit unknown kind still errors.
        let kind: anima_store::ProviderKind = match kind_text {
            Some(text) => serde_json::from_value(serde_json::Value::String(text.to_string()))
                .map_err(|_| format!("unknown provider kind: {text}"))?,
            None => existing
                .as_ref()
                .map(|p| p.kind)
                .ok_or_else(|| "missing kind".to_string())?,
        };
        if !is_supported_provider_identity(id, kind) {
            return Err(UNSUPPORTED_PROVIDER.to_string());
        }
        let rotate_secrets = payload
            .get("rotateSecrets")
            .map(|v| {
                v.as_bool()
                    .ok_or_else(|| "rotateSecrets must be a boolean".to_string())
            })
            .transpose()?
            .unwrap_or(false);

        let cloud_stt = cloud_transcription_definition(id).is_some();
        if cloud_stt
            && existing
                .as_ref()
                .is_some_and(|row| !row.config.is_object() || ambiguous_stt_number(&row.config))
        {
            return Err(
                "providers.save: cannot preserve the saved transcription configuration".to_string(),
            );
        }
        let stored_config = existing
            .as_ref()
            .and_then(|p| p.config.as_object().cloned())
            .unwrap_or_default();
        let custom_speech = id == CUSTOM_SPEECH_ID;
        let enabled = payload
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| existing.as_ref().is_none_or(|p| p.enabled));
        // `ProviderConfig` stores snake_case; clients speak the wire's
        // camelCase. Accept both spellings on input. Start from the stored
        // config so a PATCH preserves non-secret extras it does not mention.
        let mut incoming = stored_config.clone();
        for (wire_key, stored_key) in [
            ("model", "model"),
            ("baseUrl", "base_url"),
            ("base_url", "base_url"),
            ("apiKey", "api_key"),
            ("api_key", "api_key"),
            ("accountId", "account_id"),
            ("account_id", "account_id"),
        ] {
            if cloud_stt && matches!(stored_key, "base_url" | "api_key") {
                continue;
            }
            if let Some(value) = payload.get(wire_key).and_then(|v| v.as_str()) {
                if custom_speech
                    && ((stored_key == "api_key" && !usable_speech_key(value))
                        || (stored_key == "base_url" && value.trim() == MCP_SECRET_MASK))
                {
                    continue;
                }
                // Preserve legacy spellings on unrelated edits; an explicit
                // change must replace the old field, never create an alias.
                let target = match stored_key {
                    "api_key" if custom_speech && stored_config.contains_key("apiKey") => "apiKey",
                    "base_url" if custom_speech && stored_config.contains_key("baseUrl") => {
                        "baseUrl"
                    }
                    _ => stored_key,
                };
                incoming.insert(
                    target.to_string(),
                    serde_json::Value::String(value.to_string()),
                );
            }
        }
        if custom_speech {
            check_speech_rebinding(&stored_config, &incoming, rotate_secrets)?;
        }
        if let Some(extra_patch) = payload
            .get("extra_json")
            .or_else(|| payload.get("extraJson"))
            .and_then(|v| v.as_object())
        {
            if cloud_stt && extra_patch.values().any(ambiguous_stt_number) {
                return Err("providers.save: cannot preserve the transcription options".to_string());
            }
            let stored_extra = stored_config
                .get("extra_json")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            let mut incoming_extra = stored_extra.clone();
            for (k, v) in extra_patch {
                if v.is_null() {
                    if rotate_secrets || !anima_core::providers::is_secret_config_key(k) {
                        incoming_extra.remove(k);
                    }
                } else {
                    incoming_extra.insert(k.clone(), v.clone());
                }
            }
            let merged_extra = if rotate_secrets {
                anima_core::providers::merge_config_rotating_secrets(&stored_extra, &incoming_extra)
            } else {
                anima_core::providers::merge_config_preserving_secrets(
                    &stored_extra,
                    &incoming_extra,
                )
            };
            incoming.insert("extra_json".to_string(), merged_extra);
        }
        // By default a client-supplied apiKey must never rotate a
        // daemon-managed credential: stored secret-shaped keys win over every
        // incoming spelling, including camelCase aliases (TS
        // `mergeConfigPreservingSecrets` parity). Only an explicit opt-in lets
        // the new value through for the matching stored key.
        // The rotation merger only replaces known credentials. A first key
        // entered for custom speech creates a credential, even with opt-in.
        let merged = if cloud_stt {
            // The known-only rotation merger cannot create a first key and
            // would restore a second legacy alias after an explicit repair.
            // Other top-level credentials were not editable in the loop above.
            patch_cloud_transcription(id, &mut incoming, payload, rotate_secrets)?;
            serde_json::Value::Object(incoming)
        } else if rotate_secrets
            && (!custom_speech
                || stored_config.contains_key("api_key")
                || stored_config.contains_key("apiKey"))
        {
            anima_core::providers::merge_config_rotating_secrets(&stored_config, &incoming)
        } else {
            anima_core::providers::merge_config_preserving_secrets(&stored_config, &incoming)
        };
        let label = payload
            .get("label")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| {
                existing
                    .as_ref()
                    .map(|p| p.label.clone())
                    .unwrap_or_default()
            });
        let set_primary_explicit = payload
            .get("setPrimary")
            .or_else(|| payload.get("set_primary"))
            .and_then(|v| v.as_bool());
        let is_primary =
            set_primary_explicit.unwrap_or_else(|| existing.as_ref().is_some_and(|p| p.is_primary));

        // Promotion also writes the former primary. Never redirect a bare
        // selector away from a hidden account or demote that account by PATCH.
        if is_primary
            && repo
                .get(id)
                .map_err(|_| "provider query failed".to_string())?
                .is_some_and(|row| !is_supported_provider(&row))
        {
            return Err(UNSUPPORTED_PROVIDER.to_string());
        }
        guard.provider_revision = repo
            .save_instance_if_unchanged(
                &StoredProvider {
                    id: id.to_string(),
                    kind,
                    config: merged,
                    enabled,
                    updated_at: 0,
                    instance_id: instance_id.to_string(),
                    label,
                    is_primary,
                },
                existing.as_ref().map(|row| row.updated_at),
                guard.provider_revision,
            )
            .map_err(|_| "provider save failed".to_string())?;
        Ok(id.to_string())
    }

    /// Remove an exact reviewed account, or an unguarded instance or family.
    /// A reviewed default must be spelled `*`, never an omitted or blank suffix.
    pub fn providers_delete(
        &self,
        id: &str,
        instance_id: Option<&str>,
        expected: Option<i64>,
    ) -> Result<bool, String> {
        if expected.is_some() && instance_id.is_none_or(str::is_empty) {
            return Err(INVALID_SELECTOR.to_string());
        }
        let instance = instance_id
            .map(|suffix| instance_suffix(id, suffix))
            .transpose()?;
        let mut guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let CoreInner {
            core,
            provider_revision,
            ..
        } = &mut *guard;
        let core = core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        // Acquire the cache before committing: a poisoned cache cannot turn a
        // successful deletion into a reported failure or leave a usable client.
        let mut clients = core
            .providers
            .lock()
            .map_err(|_| "lock poisoned".to_string())?;
        let Some(receipt) = anima_core::providers::delete_provider(core, id, instance, expected)
            .map_err(|error| match error {
                anima_core::providers::DeleteError::InvalidConfiguration => {
                    "provider unavailable or changed; review the account again".to_string()
                }
                anima_core::providers::DeleteError::Storage => "provider delete failed".to_string(),
            })?
        else {
            return Ok(false);
        };
        *provider_revision = (*provider_revision).max(receipt.max_deleted_at);
        for suffix in receipt.deleted_instances {
            if clients.is_empty() {
                break;
            }
            let suffix = if suffix.is_empty() {
                clients.remove(id);
                "*"
            } else {
                suffix.as_str()
            };
            clients.remove(&format!("{id}:{suffix}"));
        }
        drop(clients);
        let store = core.settings();
        for key in receipt.changed_keys {
            store.notify_changed(key);
        }
        Ok(true)
    }

    /// Fetch one provider instance by composite key (V-01).
    ///
    /// Accepts a composite `providerId` or a family and separate instance
    /// suffix. Metadata-only `providers.list` rows are insufficient here: this
    /// returns the full secret-redacted config. Unknown ids fail with a
    /// remedy naming the remedy path.
    pub fn providers_get_instance(
        &self,
        provider_id: &str,
        instance_id: Option<&str>,
    ) -> Result<anima_types::ProviderInstanceInfo, String> {
        let (pid, inst) = split_instance_key(provider_id, instance_id);
        if pid.is_empty() {
            return Err(
                "providers.get_instance: missing providerId; send {providerId, instanceId?} and retry"
                    .to_string(),
            );
        }
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        let row = lookup_instance(&core.provider_repo(), &pid, inst.as_deref())?
            .ok_or_else(|| {
                format!(
                    "providers.get_instance: provider `{pid}`{} not found; check providers.list for valid ids and retry",
                    inst.as_ref()
                        .map(|i| format!(":{i}"))
                        .unwrap_or_default()
                )
            })?;
        Ok(anima_types::ProviderInstanceInfo {
            id: row.id.clone(),
            kind: serde_json::to_string(&row.kind)
                .unwrap_or_else(|_| "\"unknown\"".to_string())
                .trim_matches('"')
                .to_string(),
            config: public_provider_config(&row),
            enabled: row.enabled,
            updated_at: row.updated_at,
            instance_id: row.instance_id.clone(),
            label: row.label.clone(),
            is_primary: row.is_primary,
        })
    }

    /// Validate one provider's effective config (V-02).
    ///
    /// Effective config = stored row (if any) under the caller's inline
    /// `config` overlay. Verdict pipeline, cheapest first:
    /// 1. registry — unknown `definitionId` fails naming the field;
    /// 2. required-credential presence (no values echoed);
    /// 3. speech-provider admission for speech definitions;
    /// 4. models probe — skipped for `local`/`chat: false`-only definitions
    ///    and for keyless providers (presence-only verdicts);
    /// 5. config-hash cache — a repeat call with an unchanged config and
    ///    `force: false` returns `cached: true` without re-probing.
    ///
    /// The verdict is recorded via `provider_validation::record_validation`
    /// (hash-only blob, no secrets). The reply is secret-free by type.
    pub fn providers_validate(
        &self,
        payload: &serde_json::Value,
    ) -> Result<anima_types::ProvidersValidateReply, String> {
        use anima_types::ProvidersValidateReply;
        let definition_id = payload
            .get("definitionId")
            .or_else(|| payload.get("definition_id"))
            .or_else(|| payload.get("providerId"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "providers.validate: missing definitionId; send {definitionId, config?} and retry"
                    .to_string()
            })?
            .to_string();
        require_provider_id(&definition_id)?;
        if let Some(id) = payload.get("providerId").and_then(|v| v.as_str()) {
            require_provider_id(id)?;
        }
        let force = payload
            .get("force")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let requested_instance = provider_instance_field(payload)?;
        let hint = payload.get("providerId").and_then(|v| v.as_str());
        // Speech definitions validate against the speech catalog; everything
        // else against the LLM registry. Presence is checked against the
        // effective config either way.
        let speech_def = anima_speech::find_tts_provider(&definition_id);
        let registry = anima_llm::ProviderRegistry::new();
        let llm_def = registry.get(&definition_id);
        if speech_def.is_none() && llm_def.is_none() {
            return Err(format!(
                "providers.validate: unknown definitionId `{definition_id}`; see providers.registry for valid ids and retry"
            ));
        }
        let stored = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            let core = guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?;
            probe_instance(
                &core.provider_repo(),
                &definition_id,
                hint,
                requested_instance,
            )?
        };
        let instance = stored
            .as_ref()
            .map(|row| row.instance_id.as_str())
            .or(requested_instance)
            .or_else(|| hint.and_then(|id| id.trim().split_once(':').map(|(_, suffix)| suffix)))
            .filter(|id| !id.is_empty())
            .unwrap_or("*");
        let instance_key = format!("{definition_id}:{instance}");
        let inline = payload.get("config").and_then(|v| v.as_object());
        if stored.is_none() && instance != "*" && inline.is_none_or(|cfg| cfg.is_empty()) {
            return Ok(ProvidersValidateReply {
                valid: false,
                reason: format!("providers.validate: no stored instance `{instance_key}`; supply config or save the instance first"),
                has_credentials: false,
                cached: false,
            });
        }
        let mut effective = match stored.map(|row| row.config) {
            Some(serde_json::Value::Object(config)) => config,
            Some(_) => return Err("invalid provider configuration".to_string()),
            None => serde_json::Map::new(),
        };
        if let Some(cfg) = inline {
            merge_provider_config_overlay(&mut effective, cfg);
        }
        let requires_key = speech_def.map(|d| d.requires_api_key).unwrap_or_else(|| {
            llm_def.is_some_and(|d| d.credential.fields.iter().any(|f| f.secret && f.required))
        });
        let has_key = has_credential(&effective);
        let effective_value = serde_json::Value::Object(effective);
        let has_credentials = !requires_key || has_key;
        let record = |core: &CoreService, valid: bool, bypassed: bool| -> Result<(), String> {
            let _ = crate::provider_validation::record_validation(
                core,
                &instance_key,
                &effective_value,
                valid,
                valid && !bypassed,
                bypassed,
            );
            Ok(())
        };
        if requires_key && !has_key {
            record(self, false, false)?;
            return Ok(ProvidersValidateReply {
                valid: false,
                reason: format!(
                    "providers.validate: missing apiKey for `{definition_id}`; set apiKey in config (providers.save) and retry"
                ),
                has_credentials: false,
                cached: false,
            });
        }
        let requires_endpoint = speech_def.is_some_and(|def| {
            def.kind == anima_speech::TtsProviderKind::OpenAiCompatible
                && def.default_base_url.is_empty()
        }) || llm_def.is_some_and(|def| {
            def.credential
                .fields
                .iter()
                .any(|field| field.key == "base_url" && field.required)
        });
        if requires_endpoint
            && effective_value
                .get("base_url")
                .or_else(|| effective_value.get("baseUrl"))
                .and_then(|v| v.as_str())
                .is_none_or(|s| s.trim().is_empty())
        {
            record(self, false, false)?;
            return Ok(ProvidersValidateReply {
                valid: false,
                reason: "providers.validate: missing baseUrl; configure the provider endpoint"
                    .to_string(),
                has_credentials,
                cached: false,
            });
        }
        if definition_id == CUSTOM_SPEECH_ID {
            let endpoint = effective_value
                .get("base_url")
                .or_else(|| effective_value.get("baseUrl"))
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let key = effective_value
                .get("api_key")
                .or_else(|| effective_value.get("apiKey"))
                .and_then(|v| v.as_str());
            if let Err(reason) = custom_speech_admission(endpoint, key) {
                record(self, false, false)?;
                return Ok(ProvidersValidateReply {
                    valid: false,
                    reason,
                    has_credentials: key.is_some_and(usable_speech_key),
                    cached: false,
                });
            }
        }
        if let Some(def) = speech_def {
            if !speech_synthesize_admits(&definition_id) {
                record(self, false, false)?;
                return Ok(ProvidersValidateReply {
                    valid: false,
                    reason: format!(
                        "providers.validate: speech provider `{definition_id}` is not admitted by speech.synthesize today ({}); the provider is registered but synthesis needs the client-side adapter",
                        def.note
                    ),
                    has_credentials,
                    cached: false,
                });
            }
            record(self, true, false)?;
            return Ok(ProvidersValidateReply {
                valid: true,
                reason: String::new(),
                has_credentials,
                cached: false,
            });
        }
        let def = llm_def.expect("checked above");
        if !def.compat.chat {
            record(self, true, true)?;
            return Ok(ProvidersValidateReply {
                valid: true,
                reason: String::new(),
                has_credentials,
                cached: false,
            });
        }
        if definitions_without_probe(&definition_id) {
            record(self, true, true)?;
            return Ok(ProvidersValidateReply {
                valid: true,
                reason: String::new(),
                has_credentials,
                cached: false,
            });
        }
        if !force {
            if let Ok(Some(cached)) = crate::provider_validation::cached_is_configured(
                self,
                &instance_key,
                &effective_value,
                false,
            ) {
                return Ok(ProvidersValidateReply {
                    valid: cached,
                    reason: if cached {
                        String::new()
                    } else {
                        format!(
                            "providers.validate: `{definition_id}` failed its last probe; fix baseUrl/apiKey in config and retry with force:true"
                        )
                    },
                    has_credentials,
                    cached: true,
                });
            }
        }
        let probe = self.discover_models(&registry, definition_id.clone(), &effective_value);
        match probe {
            Ok(_) => {
                record(self, true, false)?;
                Ok(ProvidersValidateReply {
                    valid: true,
                    reason: String::new(),
                    has_credentials,
                    cached: false,
                })
            }
            Err(e) => {
                record(self, false, false)?;
                Ok(ProvidersValidateReply {
                    valid: false,
                    reason: format!(
                        "providers.validate: probe failed for `{definition_id}`: {}; check baseUrl/apiKey in providers.save config and retry",
                        sanitize_provider_error(&e)
                    ),
                    has_credentials,
                    cached: false,
                })
            }
        }
    }

    /// Daemon-side voice catalog for one speech provider (V-03).
    ///
    /// Static, secret-free. Providers with a daemon-side catalog
    /// (`kokoro-local`, `ming3-local` built-ins + stored designs) return rows;
    /// providers whose voices are runtime-discovered (remote list APIs)
    /// return an empty list — clients keep their live fetch there.
    pub fn providers_voices(
        &self,
        provider_id: &str,
    ) -> Result<anima_types::ProvidersVoicesReply, String> {
        use anima_types::{ProviderVoiceInfo, ProviderVoiceLanguage, ProvidersVoicesReply};
        let pid = provider_id.trim();
        if pid.is_empty() {
            return Err(
                "providers.voices: missing providerId; send {providerId} and retry".to_string(),
            );
        }
        let mut voices: Vec<ProviderVoiceInfo> = Vec::new();
        if pid == "kokoro-local" {
            voices.extend(KOKORO_VOICES.iter().map(|(id, name, gender, code, title)| {
                ProviderVoiceInfo {
                    id: (*id).to_string(),
                    name: (*name).to_string(),
                    provider: pid.to_string(),
                    description: None,
                    gender: Some((*gender).to_string()),
                    compatible_models: Vec::new(),
                    languages: vec![ProviderVoiceLanguage {
                        code: (*code).to_string(),
                        title: (*title).to_string(),
                    }],
                }
            }));
        }
        if pid == "ming3-local" {
            for (id, name, gender, code, title) in MING3_BUILTIN_VOICES {
                voices.push(ProviderVoiceInfo {
                    id: (*id).to_string(),
                    name: (*name).to_string(),
                    provider: pid.to_string(),
                    description: None,
                    gender: Some((*gender).to_string()),
                    compatible_models: Vec::new(),
                    languages: vec![ProviderVoiceLanguage {
                        code: (*code).to_string(),
                        title: (*title).to_string(),
                    }],
                });
            }
        }
        // Stored design voices ride along for any provider that has them.
        let designs = self.voice_designs_list(pid)?;
        for d in designs {
            let id = d
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if id.is_empty() {
                continue;
            }
            let name = d
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(&id)
                .to_string();
            voices.push(ProviderVoiceInfo {
                id,
                name,
                provider: pid.to_string(),
                description: d
                    .get("designPrompt")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                gender: None,
                compatible_models: Vec::new(),
                languages: Vec::new(),
            });
        }
        Ok(ProvidersVoicesReply {
            provider: pid.to_string(),
            voices,
        })
    }

    /// Stored voice designs for one provider (settings-shaped JSON records).
    pub fn voice_designs_list(&self, provider_id: &str) -> Result<Vec<serde_json::Value>, String> {
        require_provider_id(provider_id)?;
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        let store = core.settings();
        let settings: VoiceDesignsSettings = store
            .load_section()
            .map_err(|_| "load failed".to_string())?;
        Ok(settings
            .designs
            .get(provider_id)
            .cloned()
            .unwrap_or_default())
    }

    /// Create or replace one voice design; returns the stored record (V-03).
    pub fn voice_designs_save(
        &self,
        provider_id: &str,
        record: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let pid = provider_id.trim();
        if pid.is_empty() {
            return Err(
                "providers.voice_designs.save: missing providerId; send {providerId, design} and retry"
                    .to_string(),
            );
        }
        require_provider_id(pid)?;
        let id = record
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "providers.voice_designs.save: design.id is required; include the content-derived id (ming-design-<sha256[:16]>) and retry"
                    .to_string()
            })?
            .to_string();
        if record
            .get("designPrompt")
            .and_then(|v| v.as_str())
            .is_none()
        {
            return Err(
                "providers.voice_designs.save: design.designPrompt is required; include the verbatim design prompt and retry"
                    .to_string(),
            );
        }
        let mut guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_mut()
            .ok_or_else(|| "store unavailable".to_string())?;
        let store = core.settings();
        let mut settings: VoiceDesignsSettings = store
            .load_section()
            .map_err(|_| "load failed".to_string())?;
        let list = settings.designs.entry(pid.to_string()).or_default();
        if let Some(existing) = list
            .iter_mut()
            .find(|r| r.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
        {
            *existing = record.clone();
        } else {
            list.push(record.clone());
        }
        store
            .save(VoiceDesignsSettings::KEY, &settings)
            .map_err(|_| "save failed".to_string())?;
        Ok(record)
    }

    /// Delete one voice design by id; returns whether a row was removed.
    pub fn voice_designs_delete(&self, provider_id: &str, design_id: &str) -> Result<bool, String> {
        let pid = provider_id.trim();
        let did = design_id.trim();
        require_provider_id(pid)?;
        if pid.is_empty() || did.is_empty() {
            return Err(
                "providers.voice_designs.delete: providerId and id are required; send {providerId, id} and retry"
                    .to_string(),
            );
        }
        let mut guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_mut()
            .ok_or_else(|| "store unavailable".to_string())?;
        let store = core.settings();
        let mut settings: VoiceDesignsSettings = store
            .load_section()
            .map_err(|_| "load failed".to_string())?;
        let before = settings.designs.get(pid).map(|v| v.len()).unwrap_or(0);
        if let Some(list) = settings.designs.get_mut(pid) {
            list.retain(|r| r.get("id").and_then(|v| v.as_str()) != Some(did));
        }
        let after = settings.designs.get(pid).map(|v| v.len()).unwrap_or(0);
        if before == after {
            return Ok(false);
        }
        store
            .save(VoiceDesignsSettings::KEY, &settings)
            .map_err(|_| "save failed".to_string())?;
        Ok(true)
    }

    /// Static capability projection for one definition (V-03).
    ///
    /// Live-read per call from the static registry + speech catalog — no
    /// cached copy. Unknown ids fail with a remedy.
    pub fn providers_capabilities(
        &self,
        provider_id: &str,
    ) -> Result<anima_types::ProvidersCapabilitiesReply, String> {
        use anima_types::ProvidersCapabilitiesReply;
        let pid = provider_id.trim();
        if pid.is_empty() {
            return Err(
                "providers.capabilities: missing providerId; send {providerId} and retry"
                    .to_string(),
            );
        }
        require_provider_id(pid)?;
        let registry = anima_llm::ProviderRegistry::new();
        if let Some(def) = registry.get(pid) {
            return Ok(ProvidersCapabilitiesReply {
                provider_id: pid.to_string(),
                label: Some(def.label.to_string()),
                category: "chat".to_string(),
                tasks: if def.compat.chat {
                    vec!["chat".to_string()]
                } else {
                    Vec::new()
                },
                chat: def.compat.chat,
                streaming: def.compat.streaming,
                tools: def.compat.tools,
                models_endpoint: def.compat.models_endpoint,
                speech_synthesize: false,
                requires_api_key: def.credential.fields.iter().any(|f| f.secret && f.required),
                base_url: def.base_url.map(str::to_string),
                default_model: None,
            });
        }
        if let Some(def) = anima_speech::find_tts_provider(pid) {
            return Ok(ProvidersCapabilitiesReply {
                provider_id: pid.to_string(),
                label: Some(def.name.to_string()),
                category: "speech".to_string(),
                tasks: vec!["text-to-speech".to_string()],
                chat: false,
                streaming: false,
                tools: false,
                models_endpoint: false,
                speech_synthesize: speech_synthesize_admits(pid),
                requires_api_key: def.requires_api_key,
                base_url: if def.default_base_url.is_empty() {
                    None
                } else {
                    Some(def.default_base_url.to_string())
                },
                default_model: if def.default_model.is_empty() {
                    None
                } else {
                    Some(def.default_model.to_string())
                },
            });
        }
        Err(format!(
            "providers.capabilities: unknown providerId `{pid}`; see providers.registry for valid ids and retry"
        ))
    }

    /// Local-engine lifecycle handle (V-04).
    ///
    /// The daemon owns lifecycle only: `kokoro-local` has a native Rust
    /// synthesizer, so `load`/`dispose` materialize/release a real handle.
    /// On-device adapters (`web-rwkv`, `web-llm`, `apple-core-ai`,
    /// `whisper-local`, `moondream-local`, `moss-nano-local`,
    /// `pocket-tts-local`, `ming3-local`) stay client-side — this verb
    /// reports `loaded: false` with that note instead of faking a load.
    pub fn providers_load_model(
        &self,
        provider_id: &str,
    ) -> Result<anima_types::ProvidersLoadModelReply, String> {
        use anima_types::ProvidersLoadModelReply;
        let (pid, _inst) = split_instance_key(provider_id, None);
        if pid.is_empty() {
            return Err(
                "providers.load_model: missing providerId; send {providerId} and retry".to_string(),
            );
        }
        require_provider_id(&pid)?;
        if pid == "kokoro-local" {
            // Wave61 H5 adoption: sync `with_config` no longer downloads, so
            // `load_model` materializes the concrete synthesizer and runs
            // the async fetch (`with_config_async` → `ensure_model`) on the
            // in-file `block_on` runtime — same pattern as the synthesize
            // verb. The handle itself is rebuilt per synthesize call, so
            // only the model fetch is adopted here; build stays sync.
            chat_runtime()
                .block_on(anima_speech::KokoroSynthesizer::with_config_async(
                    anima_speech::KokoroConfig::default(),
                ))
                .map_err(|e| {
                    format!(
                        "providers.load_model: kokoro-local failed to build: {e}; check AIRI_QT_KOKORO_MODEL / AIRI_QT_KOKORO_VOICES_DIR and retry"
                    )
                })?;
            return Ok(ProvidersLoadModelReply {
                provider_id: pid,
                loaded: true,
                note: "daemon-native Kokoro synthesizer handle built".to_string(),
            });
        }
        if CLIENT_SIDE_ENGINES.contains(&pid.as_str()) {
            return Ok(ProvidersLoadModelReply {
                provider_id: pid.clone(),
                loaded: false,
                note: format!(
                    "{pid} runs as a client-side on-device adapter; load it in the renderer (daemon owns lifecycle bookkeeping only)"
                ),
            });
        }
        // Remote/HTTP providers need no model load; lifecycle is a no-op
        // success so callers can treat load uniformly.
        Ok(ProvidersLoadModelReply {
            provider_id: pid,
            loaded: false,
            note: "remote provider; no daemon-side model to load".to_string(),
        })
    }

    /// Release a local-engine instance (V-04). Pairs with
    /// [`Self::providers_load_model`]; client-side adapters report
    /// `disposed: false` (nothing daemon-held to release), while the
    /// daemon-native Kokoro handle (rebuilt per synthesize call) reports
    /// `disposed: true`.
    pub fn providers_dispose_instance(
        &self,
        provider_id: &str,
    ) -> Result<anima_types::ProvidersDisposeReply, String> {
        use anima_types::ProvidersDisposeReply;
        let (pid, _inst) = split_instance_key(provider_id, None);
        if pid.is_empty() {
            return Err(
                "providers.dispose_instance: missing providerId; send {providerId} and retry"
                    .to_string(),
            );
        }
        require_provider_id(&pid)?;
        let daemon_held = pid == "kokoro-local";
        Ok(ProvidersDisposeReply {
            provider_id: pid.clone(),
            disposed: daemon_held,
            note: if daemon_held {
                "daemon Kokoro handle released (synthesizer is rebuilt per synthesize call)"
                    .to_string()
            } else if CLIENT_SIDE_ENGINES.contains(&pid.as_str()) {
                format!("{pid} is client-side; dispose it in the renderer")
            } else {
                "remote provider; nothing to dispose".to_string()
            },
        })
    }

    /// Bundled free-AI catalog (V-08, R-019 merge).
    ///
    /// Parsed live per call from the `include_str!` blob so a catalog
    /// refresh is picked up without a cache. Malformed bundled JSON fails
    /// naming the remedy (rebuild / re-bundle), never a stale empty reply.
    pub fn providers_catalog(&self) -> Result<anima_types::ProvidersCatalogReply, String> {
        use anima_types::ProvidersCatalogReply;
        let raw: serde_json::Value = serde_json::from_str(FREE_AI_CATALOG_JSON).map_err(|e| {
            format!(
                "providers.catalog: bundled catalog is malformed ({e}); re-bundle free-ai-catalog-baseline.json and retry"
            )
        })?;
        let get = |k: &str| raw.get(k).cloned().unwrap_or(serde_json::Value::Null);
        let arr = |k: &str| {
            raw.get(k)
                .cloned()
                .filter(|v| v.is_array())
                .unwrap_or_else(|| serde_json::json!([]))
        };
        Ok(ProvidersCatalogReply {
            version: raw
                .get("version")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            generated_at: raw
                .get("generatedAt")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            tier: raw.get("tier").and_then(|v| v.as_str()).map(str::to_string),
            counts: get("counts"),
            platforms: arr("platforms"),
            models: arr("models"),
            quirks: arr("quirks"),
            embeddings: arr("embeddings"),
            transcription_models: arr("transcriptionModels"),
            video_models: arr("videoModels"),
            search_engines: arr("searchEngines"),
            decision_models: arr("decisionModels"),
        })
    }

    /// Registry metadata projection (V-08, R-019 merge).
    ///
    /// Live-read per call: LLM definitions from `ProviderRegistry`, speech
    /// rows from the speech catalog, transcription ids from batch admission.
    /// Clients merge: daemon rows win for shared ids; local-engine
    /// entries the daemon does not know stay client-side.
    pub fn providers_registry(&self) -> Result<anima_types::ProvidersRegistryReply, String> {
        use anima_types::ProvidersRegistryReply;
        let mut rows: Vec<serde_json::Value> = Vec::new();
        let registry = anima_llm::ProviderRegistry::new();
        for def in registry.all() {
            rows.push(serde_json::json!({
                "id": def.id,
                "label": def.label,
                "category": "chat",
                "kind": serde_json::to_string(&def.kind).unwrap_or_else(|_| "\"unknown\"".to_string()).trim_matches('"').to_string(),
                "baseUrl": def.base_url,
                "compat": {
                    "chat": def.compat.chat,
                    "streaming": def.compat.streaming,
                    "tools": def.compat.tools,
                    "modelsEndpoint": def.compat.models_endpoint,
                    "note": def.compat.note,
                },
                "credentials": def.credential.fields.iter().map(|f| serde_json::json!({
                    "key": f.key, "label": f.label, "secret": f.secret, "required": f.required
                })).collect::<Vec<_>>(),
            }));
        }
        for def in anima_speech::TTS_PROVIDER_DEFS {
            rows.push(serde_json::json!({
                "id": def.id,
                "label": def.name,
                "category": "speech",
                "kind": format!("{:?}", def.kind),
                "baseUrl": if def.default_base_url.is_empty() { serde_json::Value::Null } else { serde_json::json!(def.default_base_url) },
                "defaultModel": def.default_model,
                "requiresApiKey": def.requires_api_key,
                "status": format!("{:?}", def.status),
                "compat": { "chat": false, "streaming": false, "tools": false, "modelsEndpoint": false, "note": def.note },
            }));
        }
        for (id, label, base_url) in TRANSCRIPTION_REGISTRY {
            rows.push(serde_json::json!({
                "id": id,
                "label": label,
                "category": "transcription",
                "baseUrl": base_url,
                "compat": { "chat": false, "streaming": false, "tools": false, "modelsEndpoint": false },
            }));
        }
        Ok(ProvidersRegistryReply {
            version: 1,
            providers: serde_json::Value::Array(rows),
        })
    }

    /// Subscribe to the core's internal event bus (used to bridge settings
    /// changes to gateway clients).
    pub fn subscribe_core_events(
        &self,
    ) -> Option<tokio::sync::broadcast::Receiver<anima_core::CoreEvent>> {
        let guard = self.inner.lock().ok()?;
        guard.core.as_ref().map(|core| core.subscribe())
    }

    /// Get a typed settings section.
    pub fn settings_get(
        &self,
        section: &str,
    ) -> Result<anima_channel::wire::SettingsGetReply, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = &guard.core;
        let Some(core) = core else {
            return Err("store unavailable".to_string());
        };
        let store = core.settings();
        // H4: the projection policy is section-table driven, not a
        // hand-written allowlist here. Secret-bearing sections (`mcp`,
        // `discord`, `twitter`) route through their token-free view;
        // every other registered section uses the generic typed load; an
        // unregistered section fails closed instead of echoing a raw blob.
        let value_str = match settings_projection(section) {
            Some(SettingsProjection::Masked(view)) => {
                serde_json::to_string(&view(&store)?).map_err(|_| "serialize failed".to_string())?
            }
            Some(SettingsProjection::Public) => {
                let (load, _) = settings_section(section)
                    .ok_or_else(|| format!("unknown settings section: {section}"))?;
                let value = load(&store)?;
                serde_json::to_string(&value).map_err(|_| "serialize failed".to_string())?
            }
            None => {
                return Err(format!("unknown settings section: {section}"));
            }
        };
        Ok(anima_channel::wire::SettingsGetReply {
            section: section.to_string(),
            settings: value_str,
        })
    }

    /// Load an explicitly persisted section without synthesizing its defaults.
    pub fn saved_settings<S: SettingsSection>(&self) -> Result<Option<S>, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        core.settings()
            .load_opt::<S>(S::KEY)
            .map_err(|_| "load failed".to_string())
    }

    /// Resolve the mirrored chat selection, honoring a custom consciousness model.
    pub fn chat_provider_selection(
        &self,
    ) -> Result<anima_core::settings::ChatProviderSettings, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        let store = core.settings();
        let mut selection = store
            .load_section::<anima_core::settings::ChatProviderSettings>()
            .map_err(|_| "load failed".to_string())?;
        let consciousness = store
            .load_section::<anima_core::settings::ConsciousnessSettings>()
            .map_err(|_| "load failed".to_string())?;
        if !consciousness.active_custom_model.trim().is_empty() {
            selection.active_model = consciousness.active_custom_model.trim().to_string();
        }
        Ok(selection)
    }

    /// Set a typed settings section.
    pub fn settings_set(
        &self,
        section: &str,
        mut settings: serde_json::Value,
    ) -> Result<anima_channel::wire::SettingsSetReply, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = &guard.core;
        let Some(core) = core else {
            return Err("store unavailable".to_string());
        };
        let store = core.settings();
        // Some clients replay the entire form on a one-field edit. An unchanged
        // unavailable selector is inert, not a request to activate or mirror it.
        match section {
            "chat-provider" | "consciousness" | "speech" | "hearing" | "vision" => {
                if let Some(id) = settings.get("activeProvider").and_then(|v| v.as_str()) {
                    if let Err(error) = check_provider_selection(&core.provider_repo(), Some(id)) {
                        let (load, _) = settings_section(section)
                            .ok_or_else(|| "unknown settings section".to_string())?;
                        let previous = load(&store)?;
                        if previous.get("activeProvider") != settings.get("activeProvider") {
                            return Err(error);
                        }
                        if let Some(patch) = settings.as_object_mut() {
                            patch.remove("activeProvider");
                            if matches!(section, "chat-provider" | "consciousness") {
                                for key in ["activeModel", "activeCustomModel"] {
                                    if patch
                                        .get(key)
                                        .is_some_and(|value| Some(value) != previous.get(key))
                                    {
                                        return Err(error);
                                    }
                                    patch.remove(key);
                                }
                            }
                        }
                    }
                }
            }
            "onboarding" => {
                if let Some(draft) = settings.get("onboarding/v3-draft") {
                    // Compare against the same normalized projection as settings.get,
                    // including the legacy speech/hearing aliases of the two selectors.
                    let previous = store
                        .load_section::<anima_core::settings::OnboardingSettings>()
                        .map_err(|_| "load failed".to_string())?;
                    let repo = core.provider_repo();
                    for key in [
                        "llmProvider",
                        "visionProvider",
                        "ttsProvider",
                        "speechProvider",
                        "sttProvider",
                        "hearingProvider",
                    ] {
                        if draft.get(key) != previous.draft.get(key) {
                            check_provider_selection(
                                &repo,
                                draft.get(key).and_then(|v| v.as_str()),
                            )?;
                        }
                    }
                }
            }
            _ => {}
        }
        // Only the chat provider/model selection has a twin section. Other
        // sections also carry an `activeProvider` field (speech, hearing) and
        // must use their normal typed save path.
        let selection = if matches!(section, "chat-provider" | "consciousness") {
            settings
                .as_object()
                .map(|o| {
                    o.iter()
                        .filter(|(key, _)| *key == "activeProvider" || *key == "activeModel")
                        // JSON Merge Patch uses null to restore the typed default.
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect::<serde_json::Map<_, _>>()
                })
                .filter(|o| !o.is_empty())
        } else {
            None
        };
        if let Some(mut selection) = selection {
            // Providers → Use for chat is an explicit catalog selection, even
            // when the chosen pair matches the one hidden by a custom override.
            if section == "chat-provider" {
                selection.insert("activeCustomModel".to_string(), "".into());
            }
            match section {
                "chat-provider" => save_mirrored::<
                    anima_core::settings::ChatProviderSettings,
                    anima_core::settings::ConsciousnessSettings,
                >(&store, settings, selection),
                "consciousness" => save_mirrored::<
                    anima_core::settings::ConsciousnessSettings,
                    anima_core::settings::ChatProviderSettings,
                >(&store, settings, selection),
                // Unknown sections still fail with the same message as before.
                _ => Err(format!("unknown settings section: {section}")),
            }?;
        } else {
            // Unmirrored edits use the existing section table.
            let (_, save) = settings_section(section)
                .ok_or_else(|| format!("unknown settings section: {section}"))?;
            save(&store, settings)?;
        }
        Ok(anima_channel::wire::SettingsSetReply { ok: true })
    }

    /// Secret-free projection of the stored Discord config for `settings.get`.
    ///
    /// The bot token is deliberately absent from the returned shape rather than
    /// redacted from a serialized blob: Discord `MT...` tokens are not covered
    /// by the audit redactor's patterns, so only projection keeps them off the
    /// wire. Writes still go through the gated `settings.set` path.
    pub fn discord_settings_get(&self) -> Result<serde_json::Value, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        discord_view(&core.settings())
    }

    /// Secret-free lifecycle read for `discord.status`.
    ///
    /// The token bit comes from [`discord_view`], the same projection used by
    /// `settings.get`: only a boolean crosses this boundary, never the stored
    /// credential.
    pub fn discord_status(&self) -> Result<anima_channel::wire::DiscordStatusReply, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        let view = discord_view(&core.settings())?;
        let has_token = view
            .get("hasToken")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        Ok(anima_channel::wire::DiscordStatusReply {
            running: guard.discord_running,
            has_token,
        })
    }

    /// Flip the daemon-local Discord lifecycle flag. This is deliberately not
    /// a network login: no token is read and no gateway client is created.
    pub fn discord_set_running(&self, running: bool) -> Result<(), String> {
        let mut guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        guard.discord_running = running;
        if let Some(core) = guard.core.as_ref() {
            let store = core.settings();
            let mut blob = store
                .load_opt::<serde_json::Value>("settings/discord")
                .ok()
                .flatten()
                .unwrap_or_else(|| serde_json::json!({}));
            if let Some(obj) = blob.as_object_mut() {
                obj.insert("discordRunning".to_string(), serde_json::json!(running));
            }
            let _ = store.save("settings/discord", &blob);
        }
        Ok(())
    }

    /// Resolve a custom speech destination and its credential from one saved
    /// account. This private configuration must never cross the RPC boundary.
    pub fn saved_speech_config(
        &self,
        provider_id: &str,
        instance_id: Option<&str>,
    ) -> Result<anima_llm::ProviderConfig, String> {
        let (family, instance) = split_instance_key(provider_id, instance_id);
        if family != CUSTOM_SPEECH_ID {
            return Err(UNSUPPORTED_PROVIDER.to_string());
        }
        let db = self.db().ok_or_else(|| "store unavailable".to_string())?;
        let row = lookup_instance(
            &anima_store::ProviderRepo::new(db),
            &family,
            instance.as_deref(),
        )?
        .filter(|row| row.enabled)
        .ok_or_else(|| "speech.synthesize: select an enabled saved speech account".to_string())?;
        let mut config: anima_llm::ProviderConfig = serde_json::from_value(row.config)
            .map_err(|_| "speech.synthesize: invalid saved speech configuration".to_string())?;
        custom_speech_admission(
            config.base_url.as_deref().unwrap_or_default(),
            config.api_key.as_deref(),
        )?;
        config.api_key = config.api_key.filter(|key| usable_speech_key(key));
        Ok(config)
    }

    fn transcription_account(&self, selector: &str) -> Result<StoredProvider, String> {
        let (id, instance) =
            selection_parts(selector).ok_or_else(|| INVALID_SELECTOR.to_string())?;
        let db = self.db().ok_or_else(|| "store unavailable".to_string())?;
        let row = lookup_instance(&anima_store::ProviderRepo::new(db), id, instance)?.ok_or_else(
            || {
                "stt.transcribe: no saved provider; save it first (providers.save) and retry"
                    .to_string()
            },
        )?;
        if !row.enabled {
            return Err("stt.transcribe: selected provider is disabled".to_string());
        }
        Ok(row)
    }

    // Both review and Finish resolve the original selector. Use this very
    // snapshot for upload, not a second lookup by the reviewed identity.
    fn dictation_account(
        &self,
        selector: &str,
        expected: Option<&DictationGuard<'_>>,
    ) -> Result<StoredProvider, String> {
        let invalid = || INVALID_DICTATION.to_string();
        let row = self
            .transcription_account(selector)
            .map_err(|_| invalid())?;
        if row.updated_at <= 0
            || row.instance_id == "*"
            || instance_suffix(&row.id, &row.instance_id).is_err()
            || expected.is_some_and(|guard| {
                guard.instance_id != row.instance_id || guard.updated_at != row.updated_at
            })
        {
            return Err(invalid());
        }
        let cfg = row.config.as_object().ok_or_else(invalid)?;
        // A malformed override must not silently turn into a registry endpoint.
        if (cfg.contains_key("base_url") && cfg.contains_key("baseUrl"))
            || (cfg.contains_key("api_key") && cfg.contains_key("apiKey"))
            || ["base_url", "baseUrl", "api_key", "apiKey", "model"]
                .iter()
                .any(|key| cfg.get(*key).is_some_and(|v| !v.is_string()))
        {
            return Err(invalid());
        }
        let base = speech_field(cfg, "base_url", "baseUrl").unwrap_or_default();
        let endpoint = stt_cloud_endpoint(&row.id, base).map_err(|_| invalid())?;
        if provider_endpoint_origin(endpoint).is_none()
            || cfg
                .get("model")
                .and_then(|v| v.as_str())
                .is_some_and(anima_stt::stt::openai::is_local_model_path)
        {
            return Err(invalid());
        }
        Ok(row)
    }

    /// Resolve a saved cloud selector for one recording without exposing its configuration.
    pub fn dictation_review(&self, provider_id: &str) -> Result<DictationReview, String> {
        let row = self.dictation_account(provider_id, None)?;
        Ok(DictationReview {
            id: row.id,
            instance_id: row.instance_id,
            enabled: row.enabled,
            updated_at: row.updated_at,
            guarded_transcription: true,
        })
    }

    /// Transcribe audio (WAV or raw s16le PCM, or a file path) to text.
    ///
    /// Without a `provider_id`/`providerId` hint this is the local
    /// Whisper path, unchanged. With a cloud hint the daemon resolves
    /// the row from its own `ProviderRepo`, takes the row-held key and
    /// model (the hint `model` wins over the row default), and runs
    /// the whole-blob OpenAI-compatible client. Client-supplied
    /// credentials are rejected by the gateway handler before this
    /// runs; upstream errors are scrubbed here.
    pub fn stt_transcribe(&self, value: &serde_json::Value) -> Result<String, String> {
        let (hint, expected) = transcription_selector(value)?;
        let hint_model = value
            .get("model")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let cloud = match hint {
            None | Some("whisper-local") => None,
            Some(h) => {
                let row = match &expected {
                    Some(guard) => self.dictation_account(h, Some(guard))?,
                    None => self.transcription_account(h)?,
                };
                let cfg_str = |keys: &[&str]| {
                    keys.iter()
                        .find_map(|key| row.config.get(*key))
                        .and_then(|v| v.as_str())
                };
                let base_url = cfg_str(&["base_url", "baseUrl"]).unwrap_or_default();
                let row_key = cfg_str(&["api_key", "apiKey"]);
                let row_model = hint_model.or_else(|| cfg_str(&["model"]));
                Some(stt_cloud_selection(&row.id, base_url, row_key, row_model)?)
            }
        };
        let bytes = if let Some(path) = value.get("path").and_then(|v| v.as_str()) {
            // Sandbox: only read files inside the daemon's configured media
            // directory (the SQLite parent). Reject traversal and oversized files.
            let db = self.db().ok_or_else(|| "core unavailable".to_string())?;
            let media_dir = db
                .with_connection(|conn| Ok(conn.path().map(PathBuf::from)))
                .ok()
                .flatten()
                .and_then(|p| p.parent().map(PathBuf::from))
                .ok_or_else(|| "media dir unavailable".to_string())?;
            let candidate = std::path::Path::new(path);
            let resolved = if candidate.is_absolute() {
                candidate.to_path_buf()
            } else {
                media_dir.join(candidate)
            };
            let canonical_media = media_dir.canonicalize().map_err(|e| e.to_string())?;
            let canonical_file = resolved.canonicalize().map_err(|e| e.to_string())?;
            if !canonical_file.starts_with(&canonical_media) {
                return Err("path outside media dir".to_string());
            }
            let meta = std::fs::metadata(&canonical_file).map_err(|e| e.to_string())?;
            if meta.len() > 50 * 1024 * 1024 {
                return Err("file too large".to_string());
            }
            std::fs::read(&canonical_file).map_err(|e| e.to_string())?
        } else if let Some(b64) = value
            .get("audio")
            .or_else(|| value.get("data"))
            .and_then(|v| v.as_str())
        {
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64)
                .map_err(|e| e.to_string())?
        } else {
            return Err("missing path or audio".to_string());
        };
        let default_sr = value
            .get("sample_rate")
            .or_else(|| value.get("sampleRate"))
            .and_then(|v| v.as_u64())
            .unwrap_or(16_000) as u32;
        let (pcm, sr) = parse_audio_bytes(&bytes, default_sr);
        if pcm.is_empty() {
            return Err("no audio samples".to_string());
        }
        let language = value
            .get("language")
            .and_then(|v| v.as_str())
            .map(String::from);
        let req = anima_stt::SttRequest {
            pcm_s16le: pcm,
            sample_rate: sr,
            language,
            model: None,
            prompt: None,
        };
        match cloud {
            Some((base_url, api_key, model)) => {
                let client = match model {
                    Some(m) if !m.trim().is_empty() => {
                        anima_stt::OpenAiTranscribeClient::new(base_url, api_key).with_model(m)
                    }
                    _ => anima_stt::OpenAiTranscribeClient::new(base_url, api_key),
                };
                chat_runtime().block_on(async {
                    anima_stt::SttClient::transcribe_pcm(&client, req)
                        .await
                        .map_err(|e| {
                            if expected.is_some() {
                                "stt.transcribe: transcription failed; check the saved account"
                                    .to_string()
                            } else {
                                sanitize_provider_error(&format!("stt.transcribe: {e}"))
                            }
                        })
                })
            }
            None => {
                let client = anima_stt::WhisperLocalClient::new(None);
                chat_runtime().block_on(async {
                    anima_stt::SttClient::transcribe_pcm(&client, req)
                        .await
                        .map_err(|e| sanitize_provider_error(&format!("stt.transcribe: {e}")))
                })
            }
        }
    }

    /// Secret-free view of the daemon-owned MCP config for `mcp.config.get`.
    pub fn mcp_config_get(&self) -> Result<serde_json::Value, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        mcp_view(&core.settings())
    }

    /// Daemon-internal lookup of stored (unmasked) MCP server configs so
    /// gateway `mcp.test`/`mcp.tools_list`/`mcp.tools_call` can resolve echoed
    /// `MCP_SECRET_MASK` placeholders without exposing raw secrets on the wire.
    #[doc(hidden)]
    pub fn mcp_settings_raw(&self) -> Option<anima_core::settings::McpSettings> {
        let guard = self.inner.lock().ok()?;
        let core = guard.core.as_ref()?;
        core.settings().load_section().ok()
    }

    /// Name-only projection of the MCP config for `mcp.status`.
    ///
    /// No transport detail and no secret-bearing field ever reaches the wire.
    pub fn mcp_status(&self) -> Result<serde_json::Value, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        let settings: anima_core::settings::McpSettings = core
            .settings()
            .load_section()
            .map_err(|_| "load failed".to_string())?;
        // TS runtime status skips disabled servers; mirror that so the status
        // projection reflects only servers the daemon may actually connect to.
        let mut names: Vec<&str> = settings
            .iter()
            .filter(|(_, server)| server.enabled)
            .map(|(name, _)| name.as_str())
            .collect();
        names.sort_unstable();
        Ok(serde_json::json!({ "servers": names }))
    }

    /// Resolve a display model descriptor by id.
    pub fn resolve_display_model(
        &self,
        id: &str,
    ) -> Result<anima_types::CatalogDescriptor, String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("missing display model id".to_string());
        }
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = &guard.core;
        let Some(core) = core else {
            return Err("store unavailable".to_string());
        };
        let store = core.settings();
        let settings: anima_core::settings::StageModelSettings = store
            .load_section::<anima_core::settings::StageModelSettings>()
            .map_err(|_| "load failed".to_string())?;
        settings
            .catalog
            .into_iter()
            .find(|e| e.id == id)
            .ok_or_else(|| format!("unknown display model id: {id}"))
    }

    /// List all display model descriptors in the daemon catalog.
    ///
    /// Merge precedence (R-019): the daemon catalog wins on id conflict,
    /// client presets fill gaps; IndexedDB binaries never cross the wire.
    /// This verb returns only the daemon side of that merge.
    pub fn list_display_models(
        &self,
    ) -> Result<anima_channel::wire::DisplayModelListReply, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = &guard.core;
        let Some(core) = core else {
            return Err("store unavailable".to_string());
        };
        let store = core.settings();
        let settings: anima_core::settings::StageModelSettings = store
            .load_section::<anima_core::settings::StageModelSettings>()
            .map_err(|_| "load failed".to_string())?;
        Ok(anima_channel::wire::DisplayModelListReply {
            models: settings.catalog,
        })
    }

    /// Secret-free projection of the stored Twitter config for `settings.get`.
    pub fn twitter_settings_get(&self) -> Result<serde_json::Value, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        twitter_view(&core.settings())
    }

    /// TCP-connect probe for `gaming.ping` (Factorio server reachability).
    ///
    /// One connect attempt with a short timeout; no protocol exchange.
    pub fn gaming_ping(
        &self,
        req: &anima_channel::wire::GamingPingRequest,
    ) -> Result<anima_channel::wire::GamingPingReply, String> {
        use std::net::TcpStream;
        use std::time::Duration;
        let host = req.host.trim();
        if host.is_empty() {
            return Err("missing host".to_string());
        }
        if req.port == 0 {
            return Err("invalid port".to_string());
        }
        let addr = format!("{host}:{}", req.port);
        let started = std::time::Instant::now();
        let stream = TcpStream::connect_timeout(
            &addr.parse().map_err(|_| "invalid host".to_string())?,
            Duration::from_secs(2),
        );
        match stream {
            Ok(_) => Ok(anima_channel::wire::GamingPingReply {
                reachable: true,
                latency_ms: Some(started.elapsed().as_millis() as u64),
            }),
            Err(_) => Ok(anima_channel::wire::GamingPingReply {
                reachable: false,
                latency_ms: None,
            }),
        }
    }

    fn sticker_repo(&self) -> Result<anima_store::StickerRepo, String> {
        let db = self.db().ok_or_else(|| "store unavailable".to_string())?;
        Ok(anima_store::StickerRepo::new(db))
    }

    /// List stickers (metadata only, newest first).
    pub fn stickers_list(&self) -> Result<anima_channel::wire::StickerListReply, String> {
        let repo = self.sticker_repo()?;
        let stickers: Vec<anima_channel::wire::StickerInfo> = repo
            .list()
            .map_err(|_| "store query failed".to_string())?
            .into_iter()
            .map(|s| anima_channel::wire::StickerInfo {
                id: s.id,
                name: s.name,
                size: s.data.len() as u64,
                created_at: s.created_at,
                updated_at: s.updated_at,
                label: s.label,
                character_id: s.character_id,
                mime_type: s.mime_type,
            })
            .collect();
        Ok(anima_channel::wire::StickerListReply { stickers })
    }

    /// Store a sticker from its base64 payload (daemon owns the bytes).
    pub fn stickers_put(
        &self,
        req: &anima_channel::wire::StickerPutRequest,
    ) -> Result<anima_channel::wire::StickerPutReply, String> {
        use base64::Engine;
        let id = req.id.trim();
        if id.is_empty() {
            return Err("missing id".to_string());
        }
        let data = base64::engine::general_purpose::STANDARD
            .decode(&req.data_b64)
            .map_err(|_| "invalid dataB64".to_string())?;
        let repo = self.sticker_repo()?;
        let stored = repo
            .put(
                id,
                &req.name,
                &data,
                req.label.as_deref(),
                req.character_id.as_deref(),
                req.mime_type.as_deref(),
            )
            .map_err(|_| "store query failed".to_string())?;
        Ok(anima_channel::wire::StickerPutReply {
            ok: true,
            sticker: anima_channel::wire::StickerInfo {
                id: stored.id,
                name: stored.name,
                size: stored.data.len() as u64,
                created_at: stored.created_at,
                updated_at: stored.updated_at,
                label: stored.label,
                character_id: stored.character_id,
                mime_type: stored.mime_type,
            },
        })
    }

    /// Fetch one sticker's bytes as base64.
    pub fn stickers_get(&self, id: &str) -> Result<anima_channel::wire::StickerGetReply, String> {
        use base64::Engine;
        let id = id.trim();
        if id.is_empty() {
            return Err("missing id".to_string());
        }
        let repo = self.sticker_repo()?;
        let stored = repo
            .get(id)
            .map_err(|_| "store query failed".to_string())?
            .ok_or_else(|| format!("unknown sticker id: {id}"))?;
        Ok(anima_channel::wire::StickerGetReply {
            id: stored.id,
            name: stored.name,
            data_b64: base64::engine::general_purpose::STANDARD.encode(&stored.data),
        })
    }

    /// Delete one sticker.
    pub fn stickers_delete(
        &self,
        id: &str,
    ) -> Result<anima_channel::wire::StickerDeleteReply, String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("missing id".to_string());
        }
        let repo = self.sticker_repo()?;
        let deleted = repo
            .delete(id)
            .map_err(|_| "store query failed".to_string())?;
        Ok(anima_channel::wire::StickerDeleteReply { deleted })
    }

    pub fn vault_status(&self) -> Result<anima_channel::wire::VaultStatusReply, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = &guard.core;
        let Some(core) = core else {
            return Ok(anima_channel::wire::VaultStatusReply {
                available: false,
                stats: None,
            });
        };
        let (stats, counts) = anima_core::vault::stats_with_counts(&core.db, &[])
            .map_err(|_| "vault stats failed".to_string())?;

        let mut chats = (0u64, 0u64);
        let mut memory_bytes = 0;
        let mut providers = (0u64, 0u64);
        let mut characters = (0u64, 0u64);

        for domain in &stats.domains {
            match domain.id.as_str() {
                "chats" => chats = (domain.count, domain.bytes),
                "memory" => memory_bytes = domain.bytes,
                "providers" => {
                    providers.0 = domain.count;
                    providers.1 = domain.bytes;
                }
                "characters" => {
                    characters.0 = domain.count;
                    characters.1 = domain.bytes;
                }
                _ => {}
            }
        }

        let stats_data = anima_channel::wire::VaultStatsData {
            chats: anima_channel::wire::DomainStatsData {
                sessions: chats.0 as u32,
                messages: counts.messages as u32,
                bytes: chats.1 as u32,
            },
            memory: anima_channel::wire::MemoryStatsData {
                summaries: counts.summaries as u32,
                journal_entries: counts.journal_entries as u32,
                bytes: memory_bytes as u32,
            },
            providers: anima_channel::wire::ProviderStatsData {
                count: providers.0 as u32,
                bytes: providers.1 as u32,
            },
            characters: anima_channel::wire::CharacterStatsData {
                count: characters.0 as u32,
                bytes: characters.1 as u32,
            },
        };
        Ok(anima_channel::wire::VaultStatusReply {
            available: true,
            stats: Some(stats_data),
        })
    }

    /// Persist a user turn into a session through the daemon-owned store
    /// (single writer). Creates the session on demand.
    pub fn chat_send(
        &self,
        session_id: &str,
        content: &str,
    ) -> Result<anima_store::StoredMessage, String> {
        let mut guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let msg = {
            let core = guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?;
            core.append_user_turn_with_session(session_id, content)
                .map_err(|_| "message append failed".to_string())?
        };
        Self::refresh_counts_locked(&mut guard);
        Ok(msg)
    }

    /// Persist a user turn with validated attachment descriptors through the
    /// daemon-owned store (single writer), emitting core events on the SHARED
    /// bus. Creates the session on demand.
    ///
    /// A throwaway `AppCore::new(db)` would emit `MessageAppended` on a private
    /// bus that dies with it, hiding the turn from gateway subscribers.
    pub fn chat_send_with_attachments(
        &self,
        session_id: &str,
        content: &str,
        attachments: &[anima_types::AttachmentDescriptor],
    ) -> Result<anima_store::StoredMessage, String> {
        let mut guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let msg = {
            let core = guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?;
            core.append_user_turn_with_attachments(session_id, content, attachments)
                .map_err(|_| "message append failed".to_string())?
        };
        Self::refresh_counts_locked(&mut guard);
        Ok(msg)
    }

    /// Ensure the requested session row exists before `send_message` runs.
    ///
    /// `ChatService::ensure_session` only honours an explicit id when that row
    /// already exists; otherwise it mints a new id. Without this, passing
    /// `Some(&sid)` would still stream the reply into a different session than
    /// the one returned in `chat.send`'s ack (and `chat.cancel` would flag the
    /// wrong one). This creates the session only — `send_message` writes the
    /// user turn, so there is no duplicate message.
    pub fn ensure_chat_session(&self, session_id: &str) -> Result<(), String> {
        let mut guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        let created = {
            let sessions = anima_store::SessionRepo::new(core.db.clone());
            if sessions
                .get(session_id)
                .map_err(|_| "session query failed".to_string())?
                .is_none()
            {
                sessions
                    .create(session_id, session_id)
                    .map_err(|_| "session create failed".to_string())?;
                true
            } else {
                false
            }
        };
        if created {
            Self::refresh_counts_locked(&mut guard);
        }
        Ok(())
    }

    /// Create a session row with the given title and metadata object.
    ///
    /// Mirrors [`Self::ensure_chat_session`]'s lock + counts-refresh shape so
    /// `sessions.create` rows are counted by `core.status` immediately.
    pub fn session_create(
        &self,
        session_id: &str,
        title: &str,
        metadata: serde_json::Value,
    ) -> Result<anima_store::StoredSession, String> {
        let mut guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        let sessions = anima_store::SessionRepo::new(core.db.clone());
        let created = sessions
            .create(session_id, title)
            .map_err(|_| "session create failed".to_string())?;
        let row = if metadata.as_object().is_some_and(|o| !o.is_empty()) {
            sessions
                .update(session_id, None, Some(&metadata))
                .map_err(|_| "session create failed".to_string())?;
            sessions
                .get(session_id)
                .map_err(|_| "session query failed".to_string())?
                .unwrap_or(created)
        } else {
            created
        };
        Self::refresh_counts_locked(&mut guard);
        Ok(row)
    }

    /// Clone the daemon-owned chat service (single writer), if available.
    pub fn chat_service(&self) -> Option<anima_core::ChatService> {
        let guard = self.inner.lock().ok()?;
        guard.core.as_ref().map(|c| c.chat.clone())
    }

    /// Raw provider rows (configuration may include secrets) for daemon-owned
    /// chat sending. Callers must never serve these over RPC.
    pub fn provider_rows(&self) -> Result<Vec<anima_store::StoredProvider>, String> {
        let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
        let core = guard
            .core
            .as_ref()
            .ok_or_else(|| "store unavailable".to_string())?;
        core.provider_repo()
            .list()
            .map_err(|_| "provider list failed".to_string())
    }

    /// Request cancellation of an in-flight generation.
    ///
    /// A multi-thread runtime is a whole reactor; building one per cancel is
    /// pure overhead, and `block_on` is callable from many threads.
    pub fn chat_stop(&self, session_id: &str) -> Result<bool, String> {
        let svc = self
            .chat_service()
            .ok_or_else(|| "store unavailable".to_string())?;
        chat_runtime()
            .block_on(svc.stop(session_id.to_string()))
            .map_err(|e| e.to_string())
    }

    /// Cancel an in-flight generation for `session_id`.
    ///
    /// `ChatService` owns the single per-turn flag; the daemon registers it
    /// before spawning the background turn, so this is authoritative even for
    /// a cancel arriving immediately after the `chat.send` ack.
    pub fn chat_cancel(&self, session_id: &str) -> bool {
        self.chat_stop(session_id).unwrap_or(false)
    }

    /// Delete a session and its messages through the daemon-owned store.
    ///
    /// The daemon is the only writer: thin clients never touch SQLite. Returns
    /// `true` when the session existed; `false` is a success, not an error, so
    /// a client can treat "already gone" as an idempotent delete. The cached
    /// status counts are refreshed on success so `core.status` does not keep
    /// reporting a deleted session.
    pub fn session_delete(&self, session_id: &str) -> Result<bool, String> {
        let (svc, db) = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            let core = guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?;
            (core.chat.clone(), core.db.clone())
        };
        let deleted = chat_runtime()
            .block_on(svc.delete_session(session_id.to_string()))
            .map_err(|e| e.to_string())?;
        if deleted {
            if let Ok((sessions, messages)) = Self::quick_counts(&db) {
                let mut guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
                guard.session_count = sessions;
                guard.message_count = messages;
            }
        }
        Ok(deleted)
    }

    /// Daemon-owned short-term memory (STMM) service, sharing the store and
    /// provider table. Single writer.
    pub fn stmm_service(&self) -> Option<anima_core::memory::ShortTermMemoryService> {
        let guard = self.inner.lock().ok()?;
        let core = guard.core.as_ref()?;
        Some(
            anima_core::memory::ShortTermMemoryService::with_shared_providers(
                core.db.clone(),
                core.providers.clone(),
                Default::default(),
            ),
        )
    }

    /// Daemon-owned text journal service. Single writer.
    pub fn journal_service(&self) -> Option<anima_core::memory::TextJournalService> {
        let guard = self.inner.lock().ok()?;
        let core = guard.core.as_ref()?;
        Some(anima_core::memory::TextJournalService::new(core.db.clone()))
    }

    /// Daemon-owned event log service. Single writer (in-memory).
    pub fn event_log_service(&self) -> Option<anima_core::EventLogService> {
        let guard = self.inner.lock().ok()?;
        Some(guard.event_log.clone())
    }

    /// Daemon-owned database handle (single writer).
    pub fn db(&self) -> Option<anima_store::Database> {
        let guard = self.inner.lock().ok()?;
        guard.core.as_ref().map(|c| c.db.clone())
    }

    /// Read the daemon-owned local metadata for one card.
    pub fn card_metadata(
        &self,
        card_id: &str,
    ) -> Result<anima_channel::wire::CardMetadataReply, String> {
        let card_id = normalized_card_id(card_id)?;
        let db = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?
                .db
                .clone()
        };
        let repo = anima_store::CardMetadataRepo::new(db);
        let metadata = repo
            .get(card_id)
            .map_err(|_| "store query failed".to_string())?;
        Ok(anima_channel::wire::CardMetadataReply {
            id: card_id.to_string(),
            liked: metadata.liked,
            bookmarked: metadata.bookmarked,
        })
    }

    /// Write the daemon-owned local metadata for one card.
    ///
    /// Both flags are explicit booleans: the daemon never flips a bit on its
    /// own, so a stale client cannot cause an unintended toggle.
    pub fn card_metadata_set(
        &self,
        req: &anima_channel::wire::CardMetadataSetRequest,
    ) -> Result<anima_channel::wire::CardMetadataReply, String> {
        let card_id = normalized_card_id(&req.id)?;
        let liked = req.liked;
        let bookmarked = req.bookmarked;

        let db = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?
                .db
                .clone()
        };
        let repo = anima_store::CardMetadataRepo::new(db);
        repo.set(card_id, liked, bookmarked)
            .map_err(|_| "store write failed".to_string())?;
        Ok(anima_channel::wire::CardMetadataReply {
            id: card_id.to_string(),
            liked,
            bookmarked,
        })
    }

    /// Replace the outfit list selected by the card editor.
    ///
    /// The outfits array is spliced into the stored JSON as-is, so sibling
    /// `extensions.airi` keys and all other card fields survive verbatim.
    pub fn card_outfits_set(&self, req: &serde_json::Value) -> Result<serde_json::Value, String> {
        let id = req
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "missing id".to_string())?;
        let id = normalized_card_id(id)?;
        let outfits = req
            .get("outfits")
            .ok_or_else(|| "missing outfits".to_string())?;
        let Some(items) = outfits.as_array() else {
            return Err("outfits must be an array of objects".to_string());
        };
        for (idx, item) in items.iter().enumerate() {
            if !item.is_object() {
                return Err("outfits must be an array of objects".to_string());
            }
            serde_json::from_value::<anima_core::cards::AiriOutfit>(item.clone())
                .map_err(|err| format!("invalid outfit at index {idx}: {err}"))?;
        }

        let repo = self.card_repo()?;
        let existing = repo
            .get(id)
            .map_err(|_| "store query failed".to_string())?
            .ok_or_else(|| "card not found".to_string())?;
        let mut document: serde_json::Value = serde_json::from_str(&existing.document)
            .map_err(|_| "stored card document is not valid JSON".to_string())?;

        // The editor uses the first AIRI object (wrapped before flat), then
        // falls back to the document's own outfits if that list is absent.
        let extensions_path = ["/data/extensions", "/extensions"]
            .into_iter()
            .find(|path| {
                document
                    .pointer(path)
                    .and_then(|ext| ext.get("airi"))
                    .is_some_and(|v| v.is_object())
            })
            .unwrap_or_else(|| {
                if document.pointer("/data/extensions").is_some() {
                    "/data/extensions"
                } else {
                    "/extensions"
                }
            });
        let canonical = document
            .pointer(extensions_path)
            .and_then(|ext| ext.get("airi"))
            .and_then(|airi| airi.get("outfits"));
        if canonical.is_none_or(|v| v.is_null()) && document["outfits"].is_array() {
            document["outfits"] = outfits.clone();
        } else {
            let extensions = document
                .pointer_mut(extensions_path)
                .ok_or_else(|| "card has no extensions object".to_string())?;
            let airi = extensions
                .as_object_mut()
                .ok_or_else(|| "extensions is not an object".to_string())?
                .entry("airi")
                .or_insert_with(|| serde_json::json!({}));
            airi.as_object_mut()
                .ok_or_else(|| "airi extension is not an object".to_string())?
                .insert("outfits".to_string(), outfits.clone());
        }

        let document =
            serde_json::to_string(&document).map_err(|_| "serialize failed".to_string())?;
        if !repo
            .update(id, &document, &existing.name)
            .map_err(|_| "store write failed".to_string())?
        {
            return Err("card not found".to_string());
        }
        Ok(serde_json::json!({ "id": id, "outfits": outfits }))
    }

    /// Export a session bounded by [`anima_core::sessions::EXPORT_MAX_BYTES`],
    /// returning the JSONL payload when it fits.
    ///
    /// `Ok(Some(jsonl))` = complete snapshot, `Ok(None)` = over the bound with no
    /// payload produced.
    pub fn session_export_bounded_jsonl(&self, session_id: &str) -> Result<Option<String>, String> {
        let db = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?
                .db
                .clone()
        };
        match anima_core::sessions::export_bounded(&db, session_id).map_err(|e| e.to_string())? {
            anima_core::sessions::ExportOutcome::Complete(jsonl) => Ok(Some(jsonl)),
            anima_core::sessions::ExportOutcome::TooLarge { .. } => Ok(None),
        }
    }

    /// Import a JSONL session snapshot into the daemon-owned store.
    pub fn session_import_jsonl(
        &self,
        jsonl: &str,
    ) -> Result<anima_channel::wire::SessionImportReply, String> {
        let db = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?
                .db
                .clone()
        };
        let outcome = anima_core::sessions::import_jsonl(&db, jsonl).map_err(|e| e.to_string())?;
        Ok(anima_channel::wire::SessionImportReply {
            status: match outcome.status {
                anima_core::sessions::ImportStatus::Applied => {
                    anima_channel::wire::SessionImportStatus::Applied
                }
                anima_core::sessions::ImportStatus::Duplicate => {
                    anima_channel::wire::SessionImportStatus::Duplicate
                }
                anima_core::sessions::ImportStatus::Older => {
                    anima_channel::wire::SessionImportStatus::Older
                }
                anima_core::sessions::ImportStatus::Conflict => {
                    anima_channel::wire::SessionImportStatus::Conflict
                }
            },
            revision: outcome.revision,
        })
    }

    /// Daemon-owned card repository handle.
    ///
    /// Clones the `Database` out of the mutex and never holds `inner` across
    /// store I/O, mirroring [`Self::card_metadata`].
    fn card_repo(&self) -> Result<anima_store::CardRepo, String> {
        let db = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?
                .db
                .clone()
        };
        Ok(anima_store::CardRepo::new(db))
    }

    /// Get one card document verbatim; `Ok(None)` when the id is unknown.
    ///
    /// The stored text is returned as-is: no decode/re-encode round trip, so
    /// unknown and extension fields survive; object key order is not guaranteed (serde_json Value).
    pub fn card_get(&self, id: &str) -> Result<Option<serde_json::Value>, String> {
        let id = normalized_card_id(id)?;
        let repo = self.card_repo()?;
        let card = repo.get(id).map_err(|_| "store query failed".to_string())?;
        card.map(|c| {
            serde_json::from_str(&c.document)
                .map_err(|_| "stored card document is not valid JSON".to_string())
        })
        .transpose()
    }

    /// Export a card's stored document as JSON text (`cards.export`).
    ///
    /// Returns the card document verbatim so an export → import round trip is
    /// byte-stable; a missing card is an error.
    pub fn card_export(&self, id: &str) -> Result<String, String> {
        let id = normalized_card_id(id)?;
        let repo = self.card_repo()?;
        let card = repo
            .get(id)
            .map_err(|_| "store query failed".to_string())?
            .ok_or_else(|| "card not found".to_string())?;
        Ok(card.document)
    }

    /// Create a card from a full-fidelity document.
    ///
    /// `req.name` is the authoritative listing name; the document is stored
    /// as JSON text; unknown and extension fields are preserved (key order is not guaranteed).
    pub fn card_create(
        &self,
        req: &anima_channel::wire::CardCreateRequest,
    ) -> Result<anima_channel::wire::CardCreateReply, String> {
        let name = req.name.trim();
        if name.is_empty() {
            return Err("missing name".to_string());
        }
        let document =
            serde_json::to_string(&req.document).map_err(|_| "serialize failed".to_string())?;
        let repo = self.card_repo()?;
        let card = repo
            .insert(&anima_core::new_card_id(), &document, name)
            .map_err(|_| "store write failed".to_string())?;
        Ok(anima_channel::wire::CardCreateReply {
            id: card.id,
            name: card.name,
        })
    }

    /// Atomically create the onboarding starter card and mark onboarding
    /// completed (`onboarding.commit_starter`).
    ///
    /// The `settings/onboarding` blob is produced by the same
    /// [`merged_section`] + typed-validation path as `settings.set` with a
    /// flags-only PATCH, preserving the draft, module toggles and stored
    /// unknown keys. Both writes then land in one SQLite transaction on the
    /// store's single connection: any failure rolls back the card insert
    /// too, so a failed commit never leaves an orphan card or a completion
    /// flag without its card. The `settings.changed` core event is emitted
    /// only after the transaction commits, via
    /// [`SettingsStore::notify_changed`](anima_core::settings::SettingsStore::notify_changed)
    /// — no second settings write.
    pub fn onboarding_commit_starter(
        &self,
        req: &anima_channel::wire::OnboardingCommitStarterRequest,
    ) -> Result<anima_channel::wire::OnboardingCommitStarterReply, String> {
        let name = req.name.trim();
        if name.is_empty() {
            return Err("missing name".to_string());
        }
        let document =
            serde_json::to_string(&req.document).map_err(|_| "serialize failed".to_string())?;
        let (db, store) = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            let core = guard
                .core
                .as_ref()
                .ok_or_else(|| "store unavailable".to_string())?;
            (core.db.clone(), core.settings())
        };
        let patch = serde_json::json!({
            "onboarding/v3-completed": true,
            "onboarding/v3-skipped": false,
        });
        let merged = merged_section::<anima_core::settings::OnboardingSettings>(&store, patch)?;
        let setting_value =
            serde_json::to_string(&merged).map_err(|_| "serialize failed".to_string())?;
        let card = db
            .create_card_and_set_setting(
                &anima_core::new_card_id(),
                &document,
                name,
                anima_core::settings::OnboardingSettings::KEY,
                &setting_value,
            )
            .map_err(|_| "store write failed".to_string())?;
        store.notify_changed(anima_core::settings::OnboardingSettings::KEY);
        Ok(anima_channel::wire::OnboardingCommitStarterReply {
            id: card.id,
            name: card.name,
        })
    }

    /// Import a card from a JSON document or a base64-encoded PNG.
    ///
    /// Exactly one source is required. A name collision is resolved with the
    /// TS-compatible ` (2)`, ` (3)`, … suffix and the stored document's name is
    /// rewritten to match, so export → import round-trips.
    pub fn card_import(
        &self,
        req: &anima_channel::wire::CardImportRequest,
    ) -> Result<anima_channel::wire::CardImportReply, String> {
        use base64::Engine;
        let (document, name) = match (&req.card, &req.png_base64) {
            (Some(card), None) => {
                let name = Self::card_name_from_document(card)?;
                (card.clone(), name)
            }
            (None, Some(png)) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(png)
                    .map_err(|_| "invalid pngBase64".to_string())?;
                let card = anima_core::cards::extract_card_from_png(&bytes)
                    .map_err(|_| "invalid pngBase64".to_string())?;
                let json = anima_core::cards::card_to_json_bytes(&card)
                    .map_err(|_| "invalid pngBase64".to_string())?;
                let value: serde_json::Value =
                    serde_json::from_slice(&json).map_err(|_| "invalid pngBase64".to_string())?;
                let name = card.name().to_string();
                (value, name)
            }
            (Some(_), Some(_)) => {
                return Err("specify either card or pngBase64, not both".to_string());
            }
            (None, None) => return Err("missing card or pngBase64".to_string()),
        };

        let repo = self.card_repo()?;
        let unique = repo
            .unique_name(&name)
            .map_err(|_| "store query failed".to_string())?;
        let renamed = unique != name;
        let document = if renamed {
            Self::rewrite_document_name(&document, &unique)?
        } else {
            document
        };
        let document =
            serde_json::to_string(&document).map_err(|_| "serialize failed".to_string())?;
        let card = repo
            .insert(&anima_core::new_card_id(), &document, &unique)
            .map_err(|_| "store write failed".to_string())?;
        Ok(anima_channel::wire::CardImportReply {
            id: card.id,
            name: card.name,
            renamed,
        })
    }

    /// Replace a card's document (and optionally its name) wholesale.
    ///
    /// A missing id is an error, not a silent success: the client asked to
    /// change a card it can see. The document is stored verbatim.
    pub fn card_update(
        &self,
        req: &anima_channel::wire::CardUpdateRequest,
    ) -> Result<anima_channel::wire::CardUpdateReply, String> {
        let id = normalized_card_id(&req.id)?;
        let repo = self.card_repo()?;
        let existing = repo
            .get(id)
            .map_err(|_| "store query failed".to_string())?
            .ok_or_else(|| "card not found".to_string())?;
        let name = match req.name.as_deref().map(str::trim) {
            Some("") | None => existing.name,
            Some(name) => name.to_string(),
        };
        let document =
            serde_json::to_string(&req.document).map_err(|_| "serialize failed".to_string())?;
        let updated = repo
            .update(id, &document, &name)
            .map_err(|_| "store write failed".to_string())?;
        Ok(anima_channel::wire::CardUpdateReply { updated })
    }

    /// Delete a card. Idempotent: `deleted: false` means it was already gone.
    pub fn card_delete(
        &self,
        req: &anima_channel::wire::CardDeleteRequest,
    ) -> Result<anima_channel::wire::CardDeleteReply, String> {
        let id = normalized_card_id(&req.id)?;
        let repo = self.card_repo()?;
        let deleted = repo
            .delete(id)
            .map_err(|_| "store write failed".to_string())?;
        Ok(anima_channel::wire::CardDeleteReply { deleted })
    }

    /// Card name of a card document, via the shared CC v2/v3 parser.
    fn card_name_from_document(document: &serde_json::Value) -> Result<String, String> {
        let bytes = serde_json::to_vec(document).map_err(|_| "serialize failed".to_string())?;
        let card = anima_core::cards::parse_card_json(&bytes)
            .map_err(|_| "invalid card document".to_string())?;
        Ok(card.name().to_string())
    }

    /// Rewrite a document's name in place, preserving every other field.
    ///
    /// Handles both the spec-wrapped form (`data.name`) and the flat legacy
    /// form (top-level `name`).
    fn rewrite_document_name(
        document: &serde_json::Value,
        name: &str,
    ) -> Result<serde_json::Value, String> {
        let mut doc = document.clone();
        let value = serde_json::Value::String(name.to_string());
        if let Some(data) = doc.get_mut("data").and_then(|v| v.as_object_mut()) {
            data.insert("name".to_string(), value);
        } else if let Some(obj) = doc.as_object_mut() {
            obj.insert("name".to_string(), value);
        } else {
            return Err("invalid card document".to_string());
        }
        Ok(doc)
    }
}

/// Project one stored ACP agent config into its secret-free wire view.
///
/// `env` never crosses the wire (it may hold credentials); secret-shaped
/// CLI args are masked in place. `command`/`args`/`cwd` stay visible so a
/// client can render and edit the registry. Returns `None` for an entry
/// without a non-empty `command` (the TS schema requires `min(1)`).
fn acp_agent_view(name: &str, cfg: &serde_json::Value) -> Option<serde_json::Value> {
    let command = cfg.get("command")?.as_str()?;
    if command.is_empty() {
        return None;
    }
    let args: Vec<serde_json::Value> = cfg
        .get("args")
        .and_then(|v| v.as_array())
        .map(|arr| mask_argv(arr, |v| v.clone()))
        .unwrap_or_default();
    let enabled = cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let permission_policy = cfg
        .get("permissionPolicy")
        .and_then(|v| v.as_str())
        .filter(|p| matches!(*p, "prompt" | "auto-read" | "auto-all"))
        .unwrap_or("prompt");
    let mut view = serde_json::json!({
        "name": name,
        "state": "stopped",
        "command": command,
        "args": args,
        "pid": serde_json::Value::Null,
        "enabled": enabled,
        "permissionPolicy": permission_policy,
    });
    if let Some(cwd) = cfg
        .get("cwd")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        view["cwd"] = serde_json::json!(cwd);
    }
    Some(view)
}

impl CoreService {
    /// List registered ACP agents from the daemon-owned `acp.json`
    /// registry (live-read on every call so edits take effect without a
    /// restart, mirroring the gateway's per-call config read).
    ///
    /// A missing registry is an empty list, not an error — the daemon
    /// never writes one implicitly. A present-but-unreadable or malformed
    /// registry fails closed with a message naming the file and the
    /// remedy, rather than echoing stored config. `env` values (which may
    /// hold credentials) never cross the wire; secret-shaped args are
    /// masked. No agent is spawned here — execution stays on the gated
    /// `acp.run`/`acp.prompt` verbs with an explicit command.
    pub fn acp_list_agents(&self) -> Result<serde_json::Value, String> {
        let path = {
            let guard = self.inner.lock().map_err(|_| "lock poisoned".to_string())?;
            guard.acp_registry_path.clone()
        };
        let Some(path) = path else {
            return Ok(serde_json::json!({ "agents": [] }));
        };
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(serde_json::json!({ "agents": [] }));
            }
            Err(_) => {
                return Err(format!(
                    "acp.json at {} could not be read; check its permissions or remove the file and retry",
                    path.display()
                ));
            }
        };
        let parsed: serde_json::Value = serde_json::from_str(&raw).map_err(|_| {
            format!(
                "acp.json at {} is not valid JSON; fix the file so it contains an agents object mapping names to command entries, or remove it and retry",
                path.display()
            )
        })?;
        let Some(agents) = parsed.get("agents").and_then(|v| v.as_object()) else {
            return Err(format!(
                "acp.json at {} must contain an agents object mapping names to command entries; fix the file or remove it and retry",
                path.display()
            ));
        };
        let mut list: Vec<serde_json::Value> = agents
            .iter()
            .filter_map(|(name, cfg)| acp_agent_view(name, cfg))
            .collect();
        list.sort_by(|a, b| {
            let an = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let bn = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
            an.cmp(bn)
        });
        Ok(serde_json::json!({ "agents": list }))
    }
}

/// The process-wide Tokio runtime for background chat work (turns and cancels).
///
/// Matches the gateway's chat runtime shape.
pub fn chat_runtime() -> &'static tokio::runtime::Runtime {
    use std::sync::OnceLock;
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("daemon chat runtime")
    })
}

fn parse_audio_bytes(bytes: &[u8], default_sr: u32) -> (Vec<i16>, u32) {
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        let mut pos = 12usize;
        let mut sample_rate = default_sr;
        let mut data: Option<&[u8]> = None;
        while pos + 8 <= bytes.len() {
            let id = &bytes[pos..pos + 4];
            let size =
                u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap_or([0; 4])) as usize;
            let chunk_start = pos + 8;
            let chunk_end = (chunk_start + size).min(bytes.len());
            if id == b"fmt " && chunk_start + 8 <= chunk_end {
                sample_rate = u32::from_le_bytes(
                    bytes[chunk_start + 4..chunk_start + 8]
                        .try_into()
                        .unwrap_or([0; 4]),
                );
            } else if id == b"data" {
                data = Some(&bytes[chunk_start..chunk_end]);
                break;
            }
            pos = chunk_start + size;
            if size % 2 == 1 {
                pos += 1;
            }
        }
        if let Some(d) = data {
            let mut samples = Vec::with_capacity(d.len() / 2);
            for i in (0..d.len().saturating_sub(1)).step_by(2) {
                samples.push(i16::from_le_bytes([d[i], d[i + 1]]));
            }
            return (samples, sample_rate);
        }
    }
    let mut samples = Vec::with_capacity(bytes.len() / 2);
    for i in (0..bytes.len().saturating_sub(1)).step_by(2) {
        samples.push(i16::from_le_bytes([bytes[i], bytes[i + 1]]));
    }
    (samples, default_sr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn cards_recent(
        db: &anima_store::Database,
        limit: usize,
    ) -> Result<Vec<anima_store::StoredCard>, String> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        db.with_connection(|conn| {
            let mut stmt = conn.prepare(
                "select id, name, document, created_at, updated_at from cards order by updated_at desc, rowid desc limit ?1",
            )?;
            let rows = stmt.query_map(anima_store::params![limit], |row| {
                Ok(anima_store::StoredCard {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    document: row.get(2)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            })?;
            let cards = rows.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(cards)
        })
        .map_err(|e| e.to_string())
    }

    /// Replay persisted messages via the live paged read (the `chat.history`
    /// handler surface), uncapped so assertions see the whole session.
    fn history_rows(svc: &CoreService, session_id: &str) -> Vec<anima_store::StoredMessage> {
        let db = svc.db().expect("daemon db handle");
        anima_store::MessageRepo::new(db)
            .list_page(session_id, usize::MAX, None)
            .expect("message list")
            .into_iter()
            .map(|(m, _)| m)
            .collect()
    }

    #[test]
    fn settings_registry_rejects_stale_section_names() {
        let expected_keys = [
            "general",
            "chat",
            "theme",
            "control-strip",
            "cards",
            "stage-model",
            "captions",
            "stage-window",
            "positioning",
            "spine",
            "mmd",
            "live2d",
            "audio-device",
            "user-profile",
            // No "local-llm": see the section-table comment (B-H1).
            "consciousness",
            "chat-provider",
            "speech",
            "hearing",
            "vision",
            "mcp",
            "discord",
            "onboarding",
            "dating-sim",
            "voices",
            "model-favorites",
            "factorio",
            "twitter",
        ];
        assert_eq!(SETTINGS_SECTIONS.len(), expected_keys.len());
        for ((key, _, _, _), expected) in SETTINGS_SECTIONS.iter().zip(expected_keys) {
            assert_eq!(
                *key, expected,
                "registry key must not drift or be reordered"
            );
            assert!(
                settings_section(key).is_some(),
                "registered key {key} must resolve"
            );
        }
        assert!(settings_section("chat-provider").is_some());
        for stale in [
            "active-provider",
            "active-chat",
            "activeProvider",
            "faculties",
            "backup",
        ] {
            assert!(
                settings_section(stale).is_none(),
                "stale key {stale} must not resolve"
            );
        }
    }

    #[test]
    fn model_favorites_section_round_trips_opaque_records() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "model-favorites",
            serde_json::json!({
                "favorites": [
                    {
                        "id": "1",
                        "name": "OpenAI (gpt-4o)",
                        "provider": "openai",
                        "model": "gpt-4o",
                        "serverWebSearch": true,
                        "options": { "temperature": 0.7 }
                    }
                ],
                "deletedKeys": ["old::gone", "old:gone"]
            }),
        )
        .unwrap();
        let reply = svc.settings_get("model-favorites").unwrap();
        let blob: serde_json::Value = serde_json::from_str(&reply.settings).unwrap();
        // Opaque fields ride through untouched; the daemon never interprets them.
        assert_eq!(blob["favorites"][0]["serverWebSearch"], true);
        assert_eq!(blob["favorites"][0]["options"]["temperature"], 0.7);
        assert_eq!(
            blob["deletedKeys"],
            serde_json::json!(["old::gone", "old:gone"])
        );
        // An unrelated PATCH of one field preserves the sibling field.
        svc.settings_set(
            "model-favorites",
            serde_json::json!({ "deletedKeys": ["old::gone"] }),
        )
        .unwrap();
        let reply = svc.settings_get("model-favorites").unwrap();
        let blob: serde_json::Value = serde_json::from_str(&reply.settings).unwrap();
        assert_eq!(blob["favorites"].as_array().unwrap().len(), 1);
        assert_eq!(blob["deletedKeys"], serde_json::json!(["old::gone"]));
        // Unknown keys in a PATCH never reach storage (allowlist).
        svc.settings_set("model-favorites", serde_json::json!({ "bogus": 1 }))
            .unwrap();
        let reply = svc.settings_get("model-favorites").unwrap();
        let blob: serde_json::Value = serde_json::from_str(&reply.settings).unwrap();
        assert!(
            blob.get("bogus").is_none(),
            "PATCH-only key must be dropped: {blob}"
        );
    }

    #[test]
    fn partial_settings_reload_preserves_other_section() {
        let dir = tempdir().unwrap();
        {
            let svc = CoreService::open(Some(dir.path().to_path_buf()));
            svc.settings_set(
                "model-favorites",
                serde_json::json!({
                    "favorites": [{ "id": "1", "provider": "openai", "model": "gpt-4o" }],
                    "deletedKeys": ["old::gone"]
                }),
            )
            .unwrap();
            svc.settings_set(
                "voices",
                serde_json::json!({
                    "designs": { "ming3": [{ "id": "v1", "name": "Soft" }] }
                }),
            )
            .unwrap();
            // Update only the model-favorites section.
            svc.settings_set(
                "model-favorites",
                serde_json::json!({ "deletedKeys": ["old::gone", "old2::gone"] }),
            )
            .unwrap();
        }
        // Reload: a fresh CoreService over the same profile directory.
        let reloaded = CoreService::open(Some(dir.path().to_path_buf()));
        let favorites_reply = reloaded.settings_get("model-favorites").unwrap();
        let favorites: serde_json::Value = serde_json::from_str(&favorites_reply.settings).unwrap();
        assert_eq!(
            favorites["deletedKeys"],
            serde_json::json!(["old::gone", "old2::gone"])
        );
        assert_eq!(favorites["favorites"][0]["model"], "gpt-4o");
        let voices_reply = reloaded.settings_get("voices").unwrap();
        let voices: serde_json::Value = serde_json::from_str(&voices_reply.settings).unwrap();
        assert_eq!(voices["designs"]["ming3"][0]["name"], "Soft");
        assert_eq!(voices["designs"]["ming3"][0]["id"], "v1");
    }

    #[test]
    fn discord_mask_echo_and_token_omitted_patches_keep_stored_token() {
        const TOKEN: &str = "MT12345678901234567890AbCdEfGhIjKlMnOpQrStUvWxYz";
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));

        // Read the persisted blob directly, bypassing every wire projection.
        let stored_blob = || -> serde_json::Value {
            let guard = svc.inner.lock().unwrap();
            let core = guard.core.as_ref().expect("core must be available");
            core.settings()
                .load_opt::<serde_json::Value>(anima_core::settings::DiscordSettings::KEY)
                .unwrap()
                .expect("discord blob must be stored")
        };

        svc.settings_set(
            "discord",
            serde_json::json!({ "enabled": true, "token": TOKEN }),
        )
        .unwrap();
        assert_eq!(
            stored_blob()["token"],
            TOKEN,
            "baseline must store the token"
        );

        // A client echoing the mask back must not rotate or wipe the secret.
        svc.settings_set(
            "discord",
            serde_json::json!({ "enabled": false, "token": MCP_SECRET_MASK }),
        )
        .unwrap();
        assert_eq!(stored_blob()["token"], TOKEN, "mask echo changed the token");
        assert_eq!(stored_blob()["enabled"], false);

        // Omitting the token entirely is the common thin-client PATCH shape.
        svc.settings_set(
            "discord",
            serde_json::json!({ "enabled": true, "ownerUsername": "alice" }),
        )
        .unwrap();
        assert_eq!(stored_blob()["token"], TOKEN, "omitted token was wiped");
        assert_eq!(stored_blob()["ownerUsername"], "alice");

        // The data-layer read itself must carry no token, for any caller.
        let reply = svc.settings_get("discord").unwrap();
        assert_eq!(reply.section, "discord");
        assert!(!reply.settings.contains(TOKEN));
        let view: serde_json::Value = serde_json::from_str(&reply.settings).unwrap();
        assert!(view.get("token").is_none());
        assert_eq!(view["hasToken"], true);

        // The assertion can fail: an explicit new token really does rotate.
        const ROTATED: &str = "MT99999999999999999999RotAtEdToKeN";
        svc.settings_set("discord", serde_json::json!({ "token": ROTATED }))
            .unwrap();
        assert_eq!(stored_blob()["token"], ROTATED);
    }

    #[test]
    fn mcp_status_lists_only_enabled_servers() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "mcp",
            serde_json::json!({
                "on": { "transport": "stdio", "command": "a", "enabled": true },
                "off": { "transport": "stdio", "command": "b", "enabled": false },
            }),
        )
        .unwrap();
        assert_eq!(
            svc.mcp_status().unwrap(),
            serde_json::json!({ "servers": ["on"] })
        );
    }

    #[test]
    fn mcp_config_patch_preserves_stored_secrets() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "mcp",
            serde_json::json!({
                "filesystem": {
                    "transport": "stdio",
                    "command": "npx",
                    "args": ["-y", "srv"],
                    "env": { "API_KEY": "ENV-SECRET" },
                    "headers": { "Authorization": "HEADER-SECRET" },
                    "token": "TOKEN-SECRET"
                }
            }),
        )
        .unwrap();

        // The PATCH edits a non-secret field, echoes masks for two secrets and
        // omits `headers` entirely. None of the stored credentials may rotate.
        svc.settings_set(
            "mcp",
            serde_json::json!({
                "filesystem": {
                    "command": "node",
                    "env": { "API_KEY": MCP_SECRET_MASK },
                    "token": MCP_SECRET_MASK
                }
            }),
        )
        .unwrap();

        // settings_get returns the masked projection, so read the stored
        // secrets straight from the settings store instead.
        let raw = anima_store::SettingsRepo::new(svc.db().expect("db"))
            .get::<serde_json::Value>("settings/mcp")
            .unwrap()
            .expect("mcp blob");
        let server = &raw["filesystem"];
        assert_eq!(server["command"], "node");
        assert_eq!(server["token"], "TOKEN-SECRET");
        assert_eq!(server["env"]["API_KEY"], "ENV-SECRET");
        assert_eq!(server["headers"]["Authorization"], "HEADER-SECRET");
        // The wire projection masks the same fields.
        let reply = svc.settings_get("mcp").unwrap();
        let projected: serde_json::Value = serde_json::from_str(&reply.settings).unwrap();
        assert_eq!(projected["filesystem"]["token"], MCP_SECRET_MASK);
        assert_eq!(projected["filesystem"]["env"]["API_KEY"], MCP_SECRET_MASK);
        assert_eq!(
            projected["filesystem"]["headers"]["Authorization"],
            MCP_SECRET_MASK
        );

        // An explicit null is a masked/omitted credential in a client PATCH,
        // not a delete instruction: it must not wipe the stored secrets.
        svc.settings_set(
            "mcp",
            serde_json::json!({
                "filesystem": { "env": null, "headers": null },
            }),
        )
        .unwrap();
        let raw = anima_store::SettingsRepo::new(svc.db().expect("db"))
            .get::<serde_json::Value>("settings/mcp")
            .unwrap()
            .expect("mcp blob");
        assert_eq!(raw["filesystem"]["env"]["API_KEY"], "ENV-SECRET");
        assert_eq!(
            raw["filesystem"]["headers"]["Authorization"],
            "HEADER-SECRET"
        );

        assert!(
            svc.settings_set(
                "mcp",
                serde_json::json!({ "filesystem": { "env": ["API_KEY"] } }),
            )
            .is_err(),
            "a non-object env must be rejected, not silently treated as empty"
        );

        // The read projection is secret-free but still usable for editing.
        let safe = svc.mcp_config_get().unwrap();
        let text = safe.to_string();
        assert!(!text.contains("TOKEN-SECRET"));
        assert!(!text.contains("ENV-SECRET"));
        assert!(!text.contains("HEADER-SECRET"));
        assert_eq!(safe["filesystem"]["token"], MCP_SECRET_MASK);
        assert_eq!(safe["filesystem"]["env"]["API_KEY"], MCP_SECRET_MASK);
        assert_eq!(
            safe["filesystem"]["headers"]["Authorization"],
            MCP_SECRET_MASK
        );
        assert_eq!(safe["filesystem"]["command"], "node");
        assert_eq!(
            svc.mcp_status().unwrap(),
            serde_json::json!({ "servers": ["filesystem"] })
        );
    }

    #[test]
    fn mcp_config_masks_secret_shaped_args() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "mcp",
            serde_json::json!({
                "proxy": {
                    "transport": "stdio",
                    "command": "node",
                    "args": [
                        "server.js",
                        "--token=CLI-TOKEN-SECRET",
                        "--api-key=CLI-KEY-SECRET",
                        "--port=8080",
                        "--verbose",
                        "--token",
                        "TWO-TOKEN-SECRET",
                        "--api-key",
                        "TWO-KEY-SECRET",
                        "--authorization",
                        "AUTH-SECRET",
                        "--port",
                        "8080"
                    ]
                }
            }),
        )
        .unwrap();

        let safe = svc.mcp_config_get().unwrap();
        let text = safe.to_string();
        assert!(!text.contains("CLI-TOKEN-SECRET"), "{text}");
        assert!(!text.contains("CLI-KEY-SECRET"), "{text}");
        assert!(!text.contains("TWO-TOKEN-SECRET"), "{text}");
        assert!(!text.contains("TWO-KEY-SECRET"), "{text}");
        assert!(!text.contains("AUTH-SECRET"), "{text}");
        assert_eq!(
            safe["proxy"]["args"],
            serde_json::json!([
                "server.js",
                format!("--token={MCP_SECRET_MASK}"),
                format!("--api-key={MCP_SECRET_MASK}"),
                "--port=8080",
                "--verbose",
                "--token",
                MCP_SECRET_MASK,
                "--api-key",
                MCP_SECRET_MASK,
                "--authorization",
                MCP_SECRET_MASK,
                "--port",
                "8080"
            ])
        );
        // The non-secret flags and the command survive so the config stays
        // editable, and the stored credentials are untouched.
        assert_eq!(safe["proxy"]["command"], "node");
        let raw = anima_store::SettingsRepo::new(svc.db().expect("db"))
            .get::<serde_json::Value>("settings/mcp")
            .unwrap()
            .expect("mcp blob");
        assert_eq!(raw["proxy"]["args"][1], "--token=CLI-TOKEN-SECRET");
        assert_eq!(raw["proxy"]["args"][6], "TWO-TOKEN-SECRET");
        assert_eq!(raw["proxy"]["args"][8], "TWO-KEY-SECRET");
        assert_eq!(raw["proxy"]["args"][10], "AUTH-SECRET");
    }

    #[test]
    fn mcp_config_masked_args_echo_preserves_stored_secrets() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "mcp",
            serde_json::json!({
                "proxy": {
                    "transport": "stdio",
                    "command": "node",
                    "args": [
                        "server.js",
                        "--token=CLI-TOKEN-SECRET",
                        "--token",
                        "TWO-TOKEN-SECRET",
                        "--port=8080"
                    ]
                }
            }),
        )
        .unwrap();

        // Echo the masked config back with a non-secret edit (`--port`).
        // Both equals and two-token secrets must survive verbatim.
        let safe = svc.mcp_config_get().unwrap();
        let mut patched = safe.clone();
        patched["proxy"]["args"] = serde_json::json!([
            "server.js",
            format!("--token={MCP_SECRET_MASK}"),
            "--token",
            MCP_SECRET_MASK,
            "--port=9090"
        ]);
        svc.settings_set("mcp", patched).unwrap();

        let raw = anima_store::SettingsRepo::new(svc.db().expect("db"))
            .get::<serde_json::Value>("settings/mcp")
            .unwrap()
            .expect("mcp blob");
        assert_eq!(
            raw["proxy"]["args"],
            serde_json::json!([
                "server.js",
                "--token=CLI-TOKEN-SECRET",
                "--token",
                "TWO-TOKEN-SECRET",
                "--port=9090"
            ])
        );

        // An explicit non-mask value still rotates the stored secret.
        svc.settings_set(
            "mcp",
            serde_json::json!({
                "proxy": {
                    "args": [
                        "server.js",
                        "--token=ROTATED-SECRET",
                        "--token",
                        "ROTATED-TWO-SECRET",
                        "--port=9090"
                    ]
                }
            }),
        )
        .unwrap();
        let raw = anima_store::SettingsRepo::new(svc.db().expect("db"))
            .get::<serde_json::Value>("settings/mcp")
            .unwrap()
            .expect("mcp blob");
        assert_eq!(raw["proxy"]["args"][1], "--token=ROTATED-SECRET");
        assert_eq!(raw["proxy"]["args"][3], "ROTATED-TWO-SECRET");

        // Duplicate same-flag secrets restore sequentially without reuse:
        // each masked occurrence keeps its own stored value, in order.
        svc.settings_set(
            "mcp",
            serde_json::json!({
                "proxy": {
                    "args": [
                        "server.js",
                        "--token",
                        "SECRET1",
                        "--token",
                        "SECRET2",
                        "--api-key=DUP-KEY-1",
                        "--api-key=DUP-KEY-2",
                        "--port=9090"
                    ]
                }
            }),
        )
        .unwrap();
        let safe = svc.mcp_config_get().unwrap();
        let mut patched = safe.clone();
        patched["proxy"]["args"][2] = serde_json::json!(MCP_SECRET_MASK);
        patched["proxy"]["args"][4] = serde_json::json!(MCP_SECRET_MASK);
        patched["proxy"]["args"][5] = serde_json::json!(format!("--api-key={MCP_SECRET_MASK}"));
        patched["proxy"]["args"][6] = serde_json::json!(format!("--api-key={MCP_SECRET_MASK}"));
        patched["proxy"]["args"][7] = serde_json::json!("--port=7070");
        svc.settings_set("mcp", patched).unwrap();

        let raw = anima_store::SettingsRepo::new(svc.db().expect("db"))
            .get::<serde_json::Value>("settings/mcp")
            .unwrap()
            .expect("mcp blob");
        assert_eq!(
            raw["proxy"]["args"],
            serde_json::json!([
                "server.js",
                "--token",
                "SECRET1",
                "--token",
                "SECRET2",
                "--api-key=DUP-KEY-1",
                "--api-key=DUP-KEY-2",
                "--port=7070"
            ])
        );
    }

    #[test]
    fn mcp_config_masks_bearer_and_space_separated_args() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "mcp",
            serde_json::json!({
                "proxy": {
                    "transport": "stdio",
                    "command": "node",
                    "args": [
                        "server.js",
                        "Authorization: Bearer ABC.def.ghi",
                        "--auth SUPER-SECRET",
                        "--port=8080"
                    ]
                }
            }),
        )
        .unwrap();

        let safe = svc.mcp_config_get().unwrap();
        let text = safe.to_string();
        assert!(!text.contains("ABC.def.ghi"), "{text}");
        assert!(!text.contains("SUPER-SECRET"), "{text}");
        assert_eq!(
            safe["proxy"]["args"],
            serde_json::json!([
                "server.js",
                format!("Authorization: Bearer {MCP_SECRET_MASK}"),
                format!("--auth {MCP_SECRET_MASK}"),
                "--port=8080"
            ])
        );
        // The stored credential is untouched; only the read view is masked.
        let raw = anima_store::SettingsRepo::new(svc.db().expect("db"))
            .get::<serde_json::Value>("settings/mcp")
            .unwrap()
            .expect("mcp blob");
        assert_eq!(raw["proxy"]["args"][1], "Authorization: Bearer ABC.def.ghi");
    }

    #[test]
    fn mcp_null_patch_removes_server_without_resurrecting_it() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "mcp",
            serde_json::json!({
                "remove-me": { "transport": "stdio", "command": "gone" },
                "keep-me": { "transport": "stdio", "command": "stays" },
            }),
        )
        .unwrap();

        // A null server entry is a delete instruction. `McpSettings` is a
        // HashMap, so the removed name is not a declared field: the stored-key
        // re-injection must not bring it back.
        svc.settings_set("mcp", serde_json::json!({ "remove-me": null }))
            .unwrap();

        let db = svc.db().unwrap();
        let raw: serde_json::Value = anima_store::SettingsRepo::new(db)
            .get("settings/mcp")
            .unwrap()
            .unwrap();
        assert!(
            raw.get("remove-me").is_none(),
            "a null PATCH must delete the server: {raw}"
        );
        assert_eq!(raw["keep-me"]["command"], "stays");
    }

    #[test]
    fn healthy_open_is_available() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        assert!(svc.available());
        let snap = svc.snapshot().unwrap();
        assert!(snap.available);
        assert!(snap.reason.is_none());
    }

    #[test]
    fn reopen_restores_persisted_discord_running_flag() {
        let dir = tempdir().unwrap();
        {
            let svc = CoreService::open(Some(dir.path().to_path_buf()));
            assert!(!svc.discord_status().unwrap().running);
            svc.discord_set_running(true).unwrap();
            assert!(svc.discord_status().unwrap().running);
        }
        // Reopen must rehydrate the lifecycle flag from settings/discord,
        // not reset it to the unavailable/default false.
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        assert!(
            svc.discord_status().unwrap().running,
            "discordRunning=true must survive reopen"
        );
    }

    #[test]
    fn forced_open_error_is_unavailable_not_panic() {
        let dir = tempdir().unwrap();
        // Make a directory at the db path so opening fails.
        let db_path = dir.path().join("airi.sqlite");
        std::fs::create_dir_all(&db_path).unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        assert!(!svc.available());
        let snap = svc.snapshot().unwrap();
        assert!(!snap.available);
        assert!(snap.reason.is_some());
    }

    #[test]
    fn startup_counts_are_cheap_and_accurate() {
        let dir = tempdir().unwrap();
        {
            let svc = CoreService::open(Some(dir.path().to_path_buf()));
            assert_eq!(svc.snapshot().unwrap().session_count, 0);
            svc.chat_send("s1", "one").unwrap();
            // chat_send refreshes the cached counts, so the live snapshot already reflects the insert.
            assert_eq!(svc.snapshot().unwrap().session_count, 1);
            assert_eq!(svc.snapshot().unwrap().message_count, 1);
            svc.chat_send("s2", "two").unwrap();
            assert_eq!(svc.snapshot().unwrap().session_count, 2);
            assert_eq!(svc.snapshot().unwrap().message_count, 2);
        }
        // Reopening must count rows without materializing the messages table.
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let snap = svc.snapshot().unwrap();
        assert_eq!(snap.session_count, 2);
        assert_eq!(snap.message_count, 2);
    }

    #[test]
    fn chat_send_creates_one_session_and_one_user_turn() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.chat_send("atomic", "first").unwrap();
        svc.chat_send("atomic", "second").unwrap();

        let snap = svc.snapshot().unwrap();
        assert_eq!(snap.session_count, 1);
        assert_eq!(snap.message_count, 2);

        let turns = history_rows(&svc, "atomic");
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].content, "first");
        assert_eq!(turns[1].content, "second");
        assert!(turns
            .iter()
            .all(|m| m.role == "user" && m.session_id == "atomic"));

        // Reopen recomputes counts from disk: exactly one session, two turns.
        let snap = CoreService::open(Some(dir.path().to_path_buf()))
            .snapshot()
            .unwrap();
        assert_eq!(snap.session_count, 1);
        assert_eq!(snap.message_count, 2);
    }

    #[test]
    fn chat_send_failed_message_insert_leaves_no_session() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let db = svc.db().expect("daemon db handle");
        db.with_connection(|conn| {
            conn.execute_batch(
                "create trigger reject_message before insert on messages
                 begin select raise(abort, 'forced message failure'); end;",
            )?;
            Ok(())
        })
        .expect("install message rejection trigger");

        let err = svc
            .chat_send("rolled-back", "hello")
            .expect_err("message insert fails");
        assert_eq!(err, "message append failed");

        let sessions = anima_store::SessionRepo::new(db);
        assert!(sessions.get("rolled-back").unwrap().is_none());
        let snap = svc.snapshot().unwrap();
        assert_eq!(snap.session_count, 0);
        assert_eq!(snap.message_count, 0);
    }

    #[test]
    fn cancel_without_a_turn_is_honest() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        assert!(!svc.chat_cancel("s1"));
    }

    #[test]
    fn card_metadata_whitespace_padded_id_round_trips() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));

        let written = svc
            .card_metadata_set(&anima_channel::wire::CardMetadataSetRequest {
                id: "  card-1\t".to_string(),
                liked: true,
                bookmarked: false,
            })
            .expect("padded write succeeds");
        let read = svc
            .card_metadata("  card-1\t")
            .expect("padded read succeeds");

        assert_eq!(written.id, "card-1");
        assert_eq!(read.id, "card-1");
        assert!(read.liked);
        assert!(!read.bookmarked);
        assert!(read.liked);
        assert!(!read.bookmarked);

        // Same trimmed id reads the same row the padded write landed in.
        assert_eq!(svc.card_metadata("card-1").unwrap(), written);
        assert_eq!(svc.card_metadata("  \t ").unwrap_err(), "missing id");
    }

    #[test]
    fn card_metadata_io_releases_core_mutex() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let db = svc.db().unwrap();

        // Hold the SQLite connection so the metadata read below blocks on I/O.
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = {
            let db = db.clone();
            std::thread::spawn(move || {
                db.with_connection(|_| {
                    held_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Ok(())
                })
                .unwrap();
            })
        };
        held_rx.recv().unwrap();

        let io_svc = svc.clone();
        let io = std::thread::spawn(move || io_svc.card_metadata("card-1"));
        // Give the reader time to reach the blocked connection lock.
        std::thread::sleep(std::time::Duration::from_millis(100));
        let core_mutex_free = svc.inner.try_lock().is_ok();

        release_tx.send(()).unwrap();
        io.join().unwrap().unwrap();
        holder.join().unwrap();

        // The daemon-wide core mutex must stay reachable while store I/O is in
        // flight; holding it across the 5s busy_timeout would stall every other
        // CoreService caller.
        assert!(core_mutex_free);
    }

    #[test]
    fn providers_list_scrubs_system_row_secrets_before_wire_projection() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let db = svc.db().unwrap();
        let repo = anima_store::ProviderRepo::new(db);
        repo.upsert(&StoredProvider {
            id: "system-pool".to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config: serde_json::json!({
                "model": "gpt-pooled",
                "apiKey": "SYSTEM-SECRET",
                "credentials": { "region": "us-east", "accessToken": "NESTED-SECRET" },
            }),
            enabled: true,
            updated_at: 1,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        })
        .unwrap();

        let reply = svc.providers_list().unwrap();
        let text = serde_json::to_string(&reply).unwrap();
        assert!(!text.contains("SYSTEM-SECRET"));
        assert!(!text.contains("NESTED-SECRET"));
        assert_eq!(reply.providers[0].model, "gpt-pooled");
    }

    struct DiscoveryProvider;

    #[async_trait::async_trait]
    impl anima_llm::ChatProvider for DiscoveryProvider {
        fn id(&self) -> &str {
            "discoverable"
        }

        async fn models(&self) -> Result<Vec<anima_llm::ModelInfo>, anima_llm::LlmError> {
            Ok(vec![anima_llm::ModelInfo {
                id: "public-model".to_string(),
                owned_by: Some("public-owner".to_string()),
            }])
        }

        async fn stream(
            &self,
            _request: anima_llm::ChatRequest,
        ) -> Result<anima_llm::ChatStream, anima_llm::LlmError> {
            Err(anima_llm::LlmError::UnsupportedProvider(
                "test provider".to_string(),
            ))
        }
    }

    #[test]
    fn providers_models_unknown_provider_is_rejected_without_model_lookup() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let err = svc
            .providers_models(&anima_channel::wire::ProvidersModelsRequest {
                provider_id: Some("missing".to_string()),
                definition_id: None,
                config: None,
            })
            .unwrap_err();
        assert_eq!(err, "provider not found");
    }

    #[test]
    fn providers_models_uses_registered_provider_and_projects_only_public_model_metadata() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let chat = svc.chat_service().unwrap();
        chat.register_client("discoverable", std::sync::Arc::new(DiscoveryProvider));
        let db = svc.db().unwrap();
        let repo = anima_store::ProviderRepo::new(db);
        repo.upsert(&StoredProvider {
            id: "discoverable".to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config: serde_json::json!({ "apiKey": "DISCOVERY-SECRET" }),
            enabled: true,
            updated_at: 1,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        })
        .unwrap();

        let reply = svc
            .providers_models(&anima_channel::wire::ProvidersModelsRequest {
                provider_id: Some("discoverable".to_string()),
                definition_id: None,
                config: None,
            })
            .unwrap();
        let text = serde_json::to_string(&reply).unwrap();
        assert!(text.contains("public-model"));
        assert!(text.contains("public-owner"));
        assert!(!text.contains("DISCOVERY-SECRET"));
    }

    #[test]
    fn providers_save_padded_kind_matches_definition_and_persists() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        repo.upsert(&StoredProvider {
            id: "padded".to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config: serde_json::json!({ "model": "old-model" }),
            enabled: true,
            updated_at: 1,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        })
        .unwrap();

        svc.providers_save(&serde_json::json!({
            "id": "padded",
            "definitionId": "openai",
            "kind": "  open-ai-compatible \n",
            "model": "new-model",
        }))
        .expect("padded kind must pass the definition guard");

        let stored = repo.get("padded").unwrap().unwrap();
        assert_eq!(stored.kind, anima_store::ProviderKind::OpenAiCompatible);
        assert_eq!(stored.config["model"], "new-model");

        // Without a definitionId the same padded kind already worked; it
        // must stay valid and keep its error semantics for unknown kinds.
        let err = svc
            .providers_save(&serde_json::json!({
                "id": "padded",
                "kind": "  unknown \n",
            }))
            .expect_err("unknown kind still errors");
        assert!(err.contains("unknown provider kind"), "{err}");
    }

    #[test]
    fn providers_save_patch_preserves_extras_and_managed_credential() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let db = svc.db().unwrap();
        let repo = anima_store::ProviderRepo::new(db);
        repo.upsert(&StoredProvider {
            id: "managed".to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config: serde_json::json!({
                "model": "old-model",
                "api_key": "MANAGED-SECRET",
                "account_id": "acct-1",
                "headers": { "x-region": "eu", "authorization": "BEARER-OLD" },
            }),
            enabled: true,
            updated_at: 1,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        })
        .unwrap();

        svc.providers_save(&serde_json::json!({
            "id": "managed",
            "kind": "open-ai-compatible",
            "model": "new-model",
            "apiKey": "CLIENT-ROTATION",
            "api_key": "CLIENT-ROTATION-SNAKE",
        }))
        .unwrap();

        let stored = repo.get("managed").unwrap().unwrap();
        assert_eq!(stored.config["model"], "new-model");
        assert_eq!(stored.config["api_key"], "MANAGED-SECRET");
        assert_eq!(stored.config["account_id"], "acct-1");
        assert_eq!(stored.config["headers"]["x-region"], "eu");
        assert_eq!(stored.config["headers"]["authorization"], "BEARER-OLD");
        assert!(!stored.config.to_string().contains("CLIENT-ROTATION"));
    }

    #[test]
    fn providers_save_explicit_rotation_replaces_managed_secret_and_keeps_extras() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let db = svc.db().unwrap();
        let repo = anima_store::ProviderRepo::new(db);
        repo.upsert(&StoredProvider {
            id: "managed".to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config: serde_json::json!({
                "model": "old-model",
                "api_key": "MANAGED-SECRET",
                "account_id": "acct-1",
                "headers": { "x-region": "eu", "authorization": "BEARER-OLD" },
            }),
            enabled: true,
            updated_at: 1,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        })
        .unwrap();

        svc.providers_save(&serde_json::json!({
            "id": "managed",
            "kind": "open-ai-compatible",
            "model": "new-model",
            "apiKey": "ROTATED-KEY",
            "rotateSecrets": true,
        }))
        .unwrap();

        let stored = repo.get("managed").unwrap().unwrap();
        assert_eq!(stored.config["model"], "new-model");
        assert_eq!(stored.config["api_key"], "ROTATED-KEY");
        assert_eq!(stored.config["account_id"], "acct-1");
        assert_eq!(stored.config["headers"]["x-region"], "eu");
        assert_eq!(stored.config["headers"]["authorization"], "BEARER-OLD");
        assert!(!stored.config.to_string().contains("MANAGED-SECRET"));
    }

    #[test]
    fn providers_save_rejects_non_true_rotation_flag() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        repo.upsert(&StoredProvider {
            id: "p1".to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config: serde_json::json!({ "api_key": "MANAGED-KEY" }),
            enabled: true,
            updated_at: 1,
            instance_id: String::new(),
            label: String::new(),
            is_primary: false,
        })
        .unwrap();
        for flag in [
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::json!(null),
        ] {
            let err = svc
                .providers_save(&serde_json::json!({
                    "id": "p1",
                    "kind": "open-ai-compatible",
                    "apiKey": "ROTATED-KEY",
                    "rotateSecrets": flag,
                }))
                .expect_err("only a boolean rotateSecrets value is valid");
            assert!(err.contains("rotateSecrets"), "{err}");
        }

        svc.providers_save(&serde_json::json!({
            "id": "p1",
            "kind": "open-ai-compatible",
            "apiKey": "NOT-ROTATED",
            "rotateSecrets": false,
        }))
        .unwrap();
        let stored = repo.get("p1").unwrap().unwrap();
        assert_eq!(
            stored.config["api_key"], "MANAGED-KEY",
            "false preserves default behavior"
        );
    }

    fn card_document() -> serde_json::Value {
        serde_json::json!({
            "spec": "chara_card_v2",
            "data": {
                "name": "Lain",
                "description": "wired",
                "extensions": { "airi": { "cognition": { "enabled": true } } },
                "x_vendor_probe": { "nested": [1, 2, 3] }
            }
        })
    }

    #[test]
    fn card_outfits_set_reopens_at_the_original_source() {
        use serde_json::json;
        for (mut document, path) in [
            (json!({"name":"Lain", "outfits":[{"id":"old"}]}), "/outfits"),
            (
                json!({"name":"Lain", "extensions":{"airi":{"keep":true}}, "outfits":[]}),
                "/outfits",
            ),
            (
                json!({"name":"Lain", "extensions":{"airi":{"outfits":[], "keep":true}}, "outfits":[{"id":"legacy"}]}),
                "/extensions/airi/outfits",
            ),
            (
                json!({"spec":"chara_card_v2", "data":{"name":"Lain", "extensions":{"airi":{"outfits":[], "keep":true}}}, "outfits":[]}),
                "/data/extensions/airi/outfits",
            ),
        ] {
            let dir = tempdir().unwrap();
            let svc = CoreService::open(Some(dir.path().to_path_buf()));
            let card = svc
                .card_create(&anima_channel::wire::CardCreateRequest {
                    name: "Lain".into(),
                    document: document.clone(),
                })
                .unwrap();
            let outfits = json!([{"id":"new", "displayModelId":"winter"}]);
            svc.card_outfits_set(&json!({"id":card.id, "outfits":outfits}))
                .unwrap();
            drop(svc);
            *document.pointer_mut(path).unwrap() = outfits;
            let reopened = CoreService::open(Some(dir.path().to_path_buf()));
            assert_eq!(reopened.card_get(&card.id).unwrap().unwrap(), document);
        }
    }

    #[test]
    fn card_create_get_list_round_trip_full_fidelity() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let created = svc
            .card_create(&anima_channel::wire::CardCreateRequest {
                name: "Lain".to_string(),
                document: card_document(),
            })
            .unwrap();
        assert_eq!(created.name, "Lain");

        let got = svc.card_get(&created.id).unwrap().unwrap();
        assert_eq!(got, card_document());
        assert_eq!(got["data"]["x_vendor_probe"]["nested"][2], 3);

        let listed = cards_recent(&svc.db().unwrap(), 50).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, created.id);
        assert_eq!(listed[0].name, "Lain");
    }

    #[test]
    fn card_get_unknown_id_is_none_and_blank_id_is_rejected() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        assert!(svc.card_get("nope").unwrap().is_none());
        assert_eq!(svc.card_get("   ").unwrap_err(), "missing id");
    }

    #[test]
    fn card_list_honours_limit() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        for i in 0..3 {
            svc.card_create(&anima_channel::wire::CardCreateRequest {
                name: format!("Card {i}"),
                document: serde_json::json!({ "name": format!("Card {i}") }),
            })
            .unwrap();
        }
        let db = svc.db().unwrap();
        assert_eq!(cards_recent(&db, 2).unwrap().len(), 2);
        assert!(cards_recent(&db, 0).unwrap().is_empty());
    }

    #[test]
    fn card_create_rejects_blank_name() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let err = svc
            .card_create(&anima_channel::wire::CardCreateRequest {
                name: "   ".to_string(),
                document: card_document(),
            })
            .unwrap_err();
        assert_eq!(err, "missing name");
    }

    #[test]
    fn onboarding_commit_starter_creates_card_and_flags_together_preserving_draft() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "onboarding",
            serde_json::json!({
                "onboarding/v3-draft": {
                    "userName": "Ada",
                    "experienceArchetype": "copilot",
                    "modules": { "speech": false, "hearing": true }
                },
                "onboarding/v3-skipped": true
            }),
        )
        .unwrap();
        // Seed an undeclared stored key directly: incoming unknown keys are
        // dropped by the typed merge, stored ones must survive it.
        anima_store::SettingsRepo::new(svc.db().unwrap())
            .set(
                "settings/onboarding",
                &serde_json::json!({
                    "onboarding/v3-draft": serde_json::from_str::<serde_json::Value>(
                        &svc.settings_get("onboarding").unwrap().settings
                    )
                    .unwrap()["onboarding/v3-draft"],
                    "onboarding/v3-skipped": true,
                    "customUnknownKey": "keep-me"
                }),
            )
            .unwrap();

        let mut rx = svc.subscribe_core_events().unwrap();
        let created = svc
            .onboarding_commit_starter(&anima_channel::wire::OnboardingCommitStarterRequest {
                name: "  Aria  ".to_string(),
                document: card_document(),
            })
            .unwrap();
        assert_eq!(created.name, "Aria");
        assert_eq!(
            svc.card_get(&created.id).unwrap().unwrap(),
            card_document(),
            "starter card is stored verbatim in the same commit"
        );

        let reply = svc.settings_get("onboarding").unwrap();
        let stored: serde_json::Value = serde_json::from_str(&reply.settings).unwrap();
        assert_eq!(stored["onboarding/v3-completed"], true);
        assert_eq!(stored["onboarding/v3-skipped"], false);
        let draft = &stored["onboarding/v3-draft"];
        assert_eq!(draft["userName"], "Ada", "draft survives the atomic commit");
        assert_eq!(draft["experienceArchetype"], "copilot");
        assert_eq!(draft["modules"]["speech"], false);
        assert_eq!(draft["modules"]["hearing"], true);
        // `settings.get` is a typed load, so undeclared keys only surface in
        // the raw stored blob — assert there, like the onboarding PATCH test.
        let raw: serde_json::Value = anima_store::SettingsRepo::new(svc.db().unwrap())
            .get::<serde_json::Value>(anima_core::settings::OnboardingSettings::KEY)
            .unwrap()
            .expect("onboarding blob persisted");
        assert_eq!(
            raw["customUnknownKey"], "keep-me",
            "stored unknown onboarding keys survive the typed round-trip"
        );
        let (_, single_tx_ts) = anima_store::SettingsRepo::new(svc.db().unwrap())
            .get_with_updated_at::<serde_json::Value>(anima_core::settings::OnboardingSettings::KEY)
            .unwrap()
            .expect("onboarding blob persisted");

        match rx
            .try_recv()
            .expect("settings.changed core event after commit")
        {
            anima_core::CoreEvent::SettingsChanged { key } => {
                assert_eq!(key, anima_core::settings::OnboardingSettings::KEY)
            }
            other => panic!("expected SettingsChanged for onboarding, got {other:?}"),
        }
        // Exactly one event (the channel would hold a second save's event),
        // and the stored stamp is still the transaction's — no re-save
        // after the commit may bump it.
        assert!(
            rx.try_recv().is_err(),
            "commit must emit exactly one SettingsChanged, not one per write"
        );
        let (_, after_event_ts) = anima_store::SettingsRepo::new(svc.db().unwrap())
            .get_with_updated_at::<serde_json::Value>(anima_core::settings::OnboardingSettings::KEY)
            .unwrap()
            .expect("onboarding blob persisted");
        assert_eq!(
            after_event_ts, single_tx_ts,
            "event emission must not perform a second settings write"
        );
    }

    #[test]
    fn onboarding_commit_starter_rejects_blank_name_without_writes() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let err = svc
            .onboarding_commit_starter(&anima_channel::wire::OnboardingCommitStarterRequest {
                name: "   ".to_string(),
                document: card_document(),
            })
            .unwrap_err();
        assert_eq!(err, "missing name");
        let db = svc.db().unwrap();
        assert!(cards_recent(&db, 50).unwrap().is_empty(), "no card written");
        let reply = svc.settings_get("onboarding").unwrap();
        let stored: serde_json::Value = serde_json::from_str(&reply.settings).unwrap();
        assert_eq!(stored["onboarding/v3-completed"], false);
        assert_eq!(stored["onboarding/v3-skipped"], false);
    }

    #[test]
    fn onboarding_commit_starter_rolls_back_card_when_settings_write_aborts() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.db()
            .unwrap()
            .with_connection(|conn| {
                conn.execute_batch(
                    "create trigger onboarding_abort before insert on settings
                     when new.key = 'settings/onboarding'
                     begin select raise(abort, 'forced onboarding failure'); end",
                )?;
                Ok(())
            })
            .unwrap();

        let err = svc
            .onboarding_commit_starter(&anima_channel::wire::OnboardingCommitStarterRequest {
                name: "Aria".to_string(),
                document: card_document(),
            })
            .unwrap_err();
        assert_eq!(err, "store write failed");
        let db = svc.db().unwrap();
        assert!(
            cards_recent(&db, 50).unwrap().is_empty(),
            "aborted commit must not leave an orphan starter card"
        );
    }

    #[test]
    fn card_import_renames_on_collision_and_rewrites_document_name() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let req = anima_channel::wire::CardImportRequest {
            card: Some(card_document()),
            png_base64: None,
        };
        let first = svc.card_import(&req).unwrap();
        assert_eq!(first.name, "Lain");
        assert!(!first.renamed);

        let second = svc.card_import(&req).unwrap();
        assert!(second.renamed);
        assert_eq!(second.name, "Lain (2)");
        assert_ne!(first.id, second.id);

        // The stored document carries the unique name so export → import
        // round-trips instead of colliding again.
        let doc = svc.card_get(&second.id).unwrap().unwrap();
        assert_eq!(doc["data"]["name"], "Lain (2)");
        assert_eq!(doc["data"]["description"], "wired");
    }

    #[test]
    fn card_import_collision_preserves_distinct_opaque_documents() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let first_doc = serde_json::json!({
            "spec": "chara_card_v2",
            "data": {
                "name": "Lain",
                "description": "first",
                "x_vendor_probe": {
                    "name": "not the card name",
                    "nothing": null,
                    "items": [1, "two", {"nested_name": "first"}]
                }
            }
        });
        let second_doc = serde_json::json!({
            "spec": "chara_card_v2",
            "data": {
                "name": "Lain",
                "description": "second",
                "x_vendor_probe": {
                    "name": "also not the card name",
                    "nothing": null,
                    "items": [true, 2.5, [{"deep": "second"}]]
                }
            }
        });
        let first = svc
            .card_import(&anima_channel::wire::CardImportRequest {
                card: Some(first_doc.clone()),
                png_base64: None,
            })
            .unwrap();
        let second = svc
            .card_import(&anima_channel::wire::CardImportRequest {
                card: Some(second_doc.clone()),
                png_base64: None,
            })
            .unwrap();
        assert_eq!(first.name, "Lain");
        assert!(!first.renamed);
        assert_eq!(second.name, "Lain (2)");
        assert!(second.renamed);
        assert_ne!(first.id, second.id);

        let first_exported: serde_json::Value =
            serde_json::from_str(&svc.card_export(&first.id).unwrap()).unwrap();
        assert_eq!(first_exported, first_doc);
        let mut expected_second = second_doc;
        expected_second["data"]["name"] = serde_json::json!("Lain (2)");
        let second_exported: serde_json::Value =
            serde_json::from_str(&svc.card_export(&second.id).unwrap()).unwrap();
        assert_eq!(second_exported, expected_second);
        // Re-reading the first card after the collision catches an overwrite.
        assert_eq!(svc.card_get(&first.id).unwrap().unwrap(), first_doc);
    }

    #[test]
    fn card_import_requires_exactly_one_source() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let missing = anima_channel::wire::CardImportRequest {
            card: None,
            png_base64: None,
        };
        assert_eq!(
            svc.card_import(&missing).unwrap_err(),
            "missing card or pngBase64"
        );
        let both = anima_channel::wire::CardImportRequest {
            card: Some(card_document()),
            png_base64: Some("AAAA".to_string()),
        };
        assert!(svc.card_import(&both).unwrap_err().contains("not both"));
    }

    /// A 1x1 opaque PNG carrying `keyword`/`text`, built with the `png` crate
    /// (the same fixture pattern `anima-core`'s own PNG-read tests use).
    fn png_with_text_chunk(keyword: &str, text: &str) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, 1, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .add_text_chunk(keyword.to_string(), text.to_string())
                .unwrap();
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[0, 0, 0]).unwrap();
        }
        out
    }

    #[test]
    fn card_import_from_png_extracts_embedded_card() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        // Build a real PNG with an embedded `chara` payload, then import it
        // through the base64 path.
        let card = anima_core::cards::parse_card_json(
            serde_json::to_vec(&card_document()).unwrap().as_slice(),
        )
        .unwrap();
        use base64::Engine;
        let payload = base64::engine::general_purpose::STANDARD
            .encode(anima_core::cards::card_to_json_bytes(&card).unwrap());
        let png = png_with_text_chunk("chara", &payload);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let imported = svc
            .card_import(&anima_channel::wire::CardImportRequest {
                card: None,
                png_base64: Some(b64),
            })
            .unwrap();
        assert_eq!(imported.name, "Lain");
        assert!(!imported.renamed);
        let doc = svc.card_get(&imported.id).unwrap().unwrap();
        assert_eq!(doc["data"]["name"], "Lain");
    }

    #[test]
    fn card_update_replaces_document_and_missing_id_is_an_error() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let created = svc
            .card_create(&anima_channel::wire::CardCreateRequest {
                name: "Old".to_string(),
                document: serde_json::json!({ "spec": "chara_card_v2", "data": { "name": "Old" } }),
            })
            .unwrap();

        let updated = svc
            .card_update(&anima_channel::wire::CardUpdateRequest {
                id: created.id.clone(),
                name: None,
                document: serde_json::json!({
                    "spec": "chara_card_v2",
                    "data": { "name": "New", "x_extra": true }
                }),
            })
            .unwrap();
        assert!(updated.updated);
        let doc = svc.card_get(&created.id).unwrap().unwrap();
        assert_eq!(doc["data"]["name"], "New");
        assert_eq!(doc["data"]["x_extra"], true);
        // No name override: the listing name is unchanged.
        assert_eq!(cards_recent(&svc.db().unwrap(), 50).unwrap()[0].name, "Old");

        let err = svc
            .card_update(&anima_channel::wire::CardUpdateRequest {
                id: "missing".to_string(),
                name: None,
                document: serde_json::json!({}),
            })
            .unwrap_err();
        assert_eq!(err, "card not found");
    }

    #[test]
    fn card_delete_is_idempotent() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let created = svc
            .card_create(&anima_channel::wire::CardCreateRequest {
                name: "Temp".to_string(),
                document: serde_json::json!({ "name": "Temp" }),
            })
            .unwrap();
        let first = svc
            .card_delete(&anima_channel::wire::CardDeleteRequest {
                id: created.id.clone(),
            })
            .unwrap();
        assert!(first.deleted);
        let second = svc
            .card_delete(&anima_channel::wire::CardDeleteRequest { id: created.id })
            .unwrap();
        assert!(!second.deleted, "already-gone is a success, not an error");
        assert!(cards_recent(&svc.db().unwrap(), 50).unwrap().is_empty());
    }

    #[test]
    fn card_io_releases_core_mutex() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let db = svc.db().unwrap();

        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = {
            let db = db.clone();
            std::thread::spawn(move || {
                db.with_connection(|_| {
                    held_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Ok(())
                })
                .unwrap();
            })
        };
        held_rx.recv().unwrap();

        let io_svc = svc.clone();
        let io = std::thread::spawn(move || {
            let db2 = io_svc.db().unwrap();
            cards_recent(&db2, 10)
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        let core_mutex_free = svc.inner.try_lock().is_ok();

        release_tx.send(()).unwrap();
        io.join().unwrap().unwrap();
        holder.join().unwrap();

        assert!(core_mutex_free);
    }

    #[test]
    fn settings_set_merges_partial_section_without_clobbering_other_keys() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "captions",
            serde_json::json!({
                "enabled": true,
                "fontSize": 140.0,
                "opacity": 55.0,
                "docking": "bottom",
            }),
        )
        .unwrap();
        // A second client edits one field of the section it loaded earlier.
        svc.settings_set("captions", serde_json::json!({ "opacity": 20.0 }))
            .unwrap();
        let reply = svc.settings_get("captions").unwrap();
        let value: serde_json::Value = serde_json::from_str(&reply.settings).unwrap();
        assert_eq!(value["enabled"], true);
        assert_eq!(value["fontSize"], 140.0);
        assert_eq!(value["opacity"], 20.0);
        assert_eq!(value["docking"], "bottom");
    }

    #[test]
    fn settings_control_strip_favorites_round_trip() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "control-strip",
            serde_json::json!({
                "avatarFavoritesByChar": { "card-a": ["model-1", "model-2"] },
                "voiceFavorites": ["provider:voice-1", "provider:voice-2", "provider:voice-3"],
                "characterFavoritesGlobal": ["card-a", "card-b", "card-c"],
            }),
        )
        .unwrap();

        let reply = svc.settings_get("control-strip").unwrap();
        assert_eq!(reply.section, "control-strip");
        let value: serde_json::Value = serde_json::from_str(&reply.settings).unwrap();
        assert_eq!(
            value["avatarFavoritesByChar"],
            serde_json::json!({ "card-a": ["model-1", "model-2"] })
        );
        assert_eq!(
            value["voiceFavorites"],
            serde_json::json!(["provider:voice-1", "provider:voice-2", "provider:voice-3"])
        );
        assert_eq!(
            value["characterFavoritesGlobal"],
            serde_json::json!(["card-a", "card-b", "card-c"])
        );

        // An unrelated partial edit must not wipe the favorites.
        svc.settings_set("control-strip", serde_json::json!({ "collapsed": true }))
            .unwrap();
        let reply = svc.settings_get("control-strip").unwrap();
        let value: serde_json::Value = serde_json::from_str(&reply.settings).unwrap();
        assert_eq!(value["collapsed"], true);
        assert_eq!(
            value["voiceFavorites"],
            serde_json::json!(["provider:voice-1", "provider:voice-2", "provider:voice-3"])
        );
    }

    #[test]
    fn settings_set_keeps_unknown_wire_keys_out_of_the_stored_section() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "general",
            serde_json::json!({
                "language": "ja",
                "futureField": "must-not-be-persisted",
            }),
        )
        .unwrap();
        let reply = svc.settings_get("general").unwrap();
        assert!(
            !reply.settings.contains("futureField"),
            "{}",
            reply.settings
        );
    }

    #[test]
    fn settings_set_preserves_stored_unknown_keys_but_drops_incoming_unknown_keys() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let db = svc.db().unwrap();
        let repo = anima_store::SettingsRepo::new(db);
        // Seed the raw blob directly: `activeSessionId` and `legacyFlag` are
        // not declared by `ChatSettings`, so a typed round-trip must keep them.
        repo.set(
            "settings/chat",
            &serde_json::json!({
                "sendMode": "ctrl-enter",
                "activeSessionId": "kept-session",
                "legacyFlag": 7,
            }),
        )
        .unwrap();

        svc.settings_set(
            "chat",
            serde_json::json!({
                "sendMode": "enter",
                "futureField": "must-not-be-persisted",
            }),
        )
        .unwrap();

        let stored: serde_json::Value = repo
            .get("settings/chat")
            .unwrap()
            .expect("chat blob must still be stored");
        assert_eq!(stored["sendMode"], "enter");
        assert_eq!(stored["activeSessionId"], "kept-session");
        assert_eq!(stored["legacyFlag"], 7);
        assert!(
            stored.get("futureField").is_none(),
            "incoming undeclared keys must never be persisted: {stored}"
        );
    }

    #[test]
    fn consciousness_selection_is_authoritative_for_chat_provider() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "consciousness",
            serde_json::json!({
                "activeProvider": "chosen",
                "activeModel": "chosen-model",
            }),
        )
        .unwrap();
        let read = |section: &str| -> serde_json::Value {
            let reply = svc.settings_get(section).unwrap();
            serde_json::from_str(&reply.settings).unwrap()
        };
        assert_eq!(read("chat-provider")["activeProvider"], "chosen");
        assert_eq!(read("chat-provider")["activeModel"], "chosen-model");
        // Explicit chat-provider writes are mirrored to consciousness too.
        svc.settings_set(
            "chat-provider",
            serde_json::json!({
                "activeProvider": "other",
                "activeModel": "other-model",
            }),
        )
        .unwrap();
        assert_eq!(read("consciousness")["activeProvider"], "other");
        assert_eq!(read("consciousness")["activeModel"], "other-model");
        // A partial edit still preserves the authoritative model from the twin.
        svc.settings_set(
            "consciousness",
            serde_json::json!({ "activeProvider": "third" }),
        )
        .unwrap();
        assert_eq!(read("chat-provider")["activeProvider"], "third");
        assert_eq!(read("chat-provider")["activeModel"], "other-model");
    }

    #[test]
    fn explicit_chat_choice_replaces_custom_override_but_unrelated_edits_preserve_it() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let pair = serde_json::json!({"activeProvider":"openai", "activeModel":"catalog"});
        let mut custom = pair.clone();
        custom["activeCustomModel"] = "private".into();
        svc.settings_set("consciousness", custom).unwrap();
        svc.settings_set("hearing", serde_json::json!({"vadThreshold":0.8}))
            .unwrap();
        assert_eq!(
            svc.chat_provider_selection().unwrap().active_model,
            "private"
        );
        svc.settings_set("chat-provider", pair).unwrap();
        assert_eq!(
            svc.chat_provider_selection().unwrap().active_model,
            "catalog"
        );
        let saved = svc
            .saved_settings::<anima_core::settings::ConsciousnessSettings>()
            .unwrap()
            .unwrap();
        assert!(saved.active_custom_model.is_empty());
        svc.settings_set(
            "consciousness",
            serde_json::json!({
                "activeProvider":"chosen", "activeModel":"other", "activeCustomModel":"explicit"
            }),
        )
        .unwrap();
        assert_eq!(
            svc.chat_provider_selection().unwrap().active_model,
            "explicit"
        );
    }

    #[test]
    fn stale_settings_replay_preserves_draft_and_vad_without_reactivating_retired_accounts() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let repo = anima_store::SettingsRepo::new(svc.db().unwrap());
        repo.set("settings/onboarding", &serde_json::json!({"onboarding/v3-draft":{
            "llmProvider":"anthropic", "hearingProvider":"deepgram-transcription", "userName":"Before"
        }})).unwrap();
        repo.set(
            "settings/hearing",
            &serde_json::json!({
                "activeProvider":"deepgram-transcription", "vadThreshold":0.4
            }),
        )
        .unwrap();
        let read = |section| {
            serde_json::from_str::<serde_json::Value>(&svc.settings_get(section).unwrap().settings)
                .unwrap()
        };
        let mut setup = read("onboarding");
        setup["onboarding/v3-draft"]["userName"] = "After".into();
        svc.settings_set("onboarding", setup.clone()).unwrap();
        let draft = &read("onboarding")["onboarding/v3-draft"];
        assert_eq!(draft["userName"], "After");
        assert_eq!(draft["llmProvider"], "anthropic");
        assert_eq!(draft["sttProvider"], "deepgram-transcription");
        setup["onboarding/v3-draft"]["llmProvider"] = "google-generative-ai".into();
        assert!(svc.settings_set("onboarding", setup).is_err());
        let mut hearing = read("hearing");
        hearing["vadThreshold"] = 0.8.into();
        svc.settings_set("hearing", hearing.clone()).unwrap();
        assert_eq!(read("hearing")["activeProvider"], "deepgram-transcription");
        assert_eq!(read("hearing")["vadThreshold"], 0.8);
        hearing["activeProvider"] = "aliyun-nls-transcription".into();
        assert!(svc.settings_set("hearing", hearing).is_err());
        assert_eq!(read("hearing")["activeProvider"], "deepgram-transcription");
    }

    #[test]
    fn null_selection_resets_both_sections_and_preserves_omitted_fields() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.settings_set(
            "chat-provider",
            serde_json::json!({"activeProvider":"a", "activeModel":"b"}),
        )
        .unwrap();
        svc.settings_set("consciousness", serde_json::json!({"activeProvider": null}))
            .unwrap();
        let read = |section| {
            serde_json::from_str::<serde_json::Value>(&svc.settings_get(section).unwrap().settings)
                .unwrap()
        };
        for section in ["chat-provider", "consciousness"] {
            let selection = read(section);
            assert_eq!(selection["activeProvider"], "");
            assert_eq!(selection["activeModel"], "b");
        }
        svc.settings_set(
            "chat-provider",
            serde_json::json!({"activeProvider":null,"activeModel":null}),
        )
        .unwrap();
        for section in ["chat-provider", "consciousness"] {
            let selection = read(section);
            assert_eq!(selection["activeProvider"], "");
            assert_eq!(selection["activeModel"], "");
        }
    }

    #[test]
    fn vault_status_distinguishes_memory_rows_and_preserves_aggregate() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let db = svc.db().unwrap();
        db.with_connection(|conn| {
            conn.execute_batch(
                "INSERT INTO summaries(id, day, content, created_at) VALUES ('s', 'today', 's', 1);
                 INSERT INTO journal_entries(id, content, created_at, updated_at) VALUES ('j1', 'a', 1, 1), ('j2', 'b', 1, 1);
                 INSERT INTO memory_embeddings(id, kind, content, vector, created_at) VALUES
                    ('e1', 'summary', 'a', '[]', 1), ('e2', 'journal', 'b', '[]', 1), ('e3', 'journal', 'c', '[]', 1);",
            )?;
            Ok(())
        }).unwrap();
        let stats = anima_core::vault::stats(&db, &[]).unwrap();
        let domain = stats.domains.iter().find(|d| d.id == "memory").unwrap();
        assert_eq!(domain.count, 6);
        let memory = svc.vault_status().unwrap().stats.unwrap().memory;
        assert_eq!(memory.summaries, 1);
        assert_eq!(memory.journal_entries, 2);
        assert_eq!(memory.bytes as u64, domain.bytes);
    }

    /// A partially applied dual-section write would leave Providers and
    /// Modules disagreeing about the active chat provider after a crash or a
    /// rejected second write; both sections must commit or neither.
    #[test]
    fn settings_set_mirror_failure_rolls_back_primary_write() {
        let dir = tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let svc = CoreService::open(Some(path.clone()));
        svc.settings_set(
            "chat-provider",
            serde_json::json!({
                "activeProvider": "before",
                "activeModel": "before-model",
            }),
        )
        .unwrap();
        // Give the twin row a future timestamp. Both typed merges succeed, but
        // the twin's upsert is rejected inside the transaction by the same
        // staleness guard `SettingsRepo::set` uses. A sequential writer would
        // have already committed "after" to the primary at that point.
        let db = anima_store::Database::open(&path.join("airi.sqlite")).unwrap();
        db.with_connection(|conn| {
            use anima_store::params;
            conn.execute(
                "update settings set updated_at = ?1 where key = ?2",
                params![i64::MAX / 2, "settings/consciousness"],
            )?;
            Ok(())
        })
        .unwrap();
        let result = svc.settings_set(
            "chat-provider",
            serde_json::json!({
                "activeProvider": "after",
                "activeModel": "after-model",
            }),
        );
        assert!(result.is_err(), "the stale twin write must fail loudly");
        let raw = |key: &str| -> String {
            db.with_connection(|conn| {
                conn.query_row(
                    "select value from settings where key = ?1",
                    anima_store::params![key],
                    |row| row.get::<_, String>(0),
                )
                .map_err(Into::into)
            })
            .unwrap()
        };
        let primary: serde_json::Value =
            serde_json::from_str(&raw("settings/chat-provider")).unwrap();
        assert_eq!(
            primary["activeProvider"], "before",
            "primary must roll back"
        );
        assert_eq!(
            primary["activeModel"], "before-model",
            "primary must roll back"
        );
    }

    #[test]
    fn providers_save_rejects_unknown_provider_definition() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let err = svc
            .providers_save(&serde_json::json!({
                "id": "p1",
                "kind": "open-ai-compatible",
                "definitionId": "not-a-real-definition",
            }))
            .unwrap_err();
        assert!(err.contains("not-a-real-definition"), "{err}");
        assert!(svc.providers_list().unwrap().providers.is_empty());
        svc.providers_save(&serde_json::json!({
            "id": "p1",
            "kind": "open-ai-compatible",
            "definitionId": "openai",
        }))
        .unwrap();
        assert_eq!(svc.providers_list().unwrap().providers.len(), 1);
    }

    /// airi-vcxy.2: `settings.set("onboarding", ...)` is a PATCH — a draft
    /// edit must not reset sibling draft fields, module toggles or flags.
    #[test]
    fn onboarding_partial_patch_preserves_sibling_fields() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));

        let defaults = svc.settings_get("onboarding").unwrap();
        let initial: serde_json::Value = serde_json::from_str(&defaults.settings).unwrap();
        assert_eq!(
            initial["onboarding/v3-draft"]["experienceArchetype"],
            "casual"
        );
        assert_eq!(initial["onboarding/v3-draft"]["userName"], "Richy");
        assert_eq!(initial["onboarding/v3-completed"], false);

        svc.settings_set(
            "onboarding",
            serde_json::json!({
                "onboarding/v3-draft": {
                    "experienceArchetype": "copilot",
                    "modules": { "hearing": true, "speech": false },
                    "llmApiKey": "sk-leak"
                },
                "onboarding/v3-completed": true
            }),
        )
        .unwrap();

        let read = |svc: &CoreService| -> serde_json::Value {
            let reply = svc.settings_get("onboarding").unwrap();
            serde_json::from_str(&reply.settings).unwrap()
        };
        let stored = read(&svc);
        let draft = &stored["onboarding/v3-draft"];
        assert_eq!(draft["experienceArchetype"], "copilot");
        assert_eq!(draft["userName"], "Richy", "sibling draft field survived");
        assert_eq!(draft["sttProvider"], "whisper-local");
        assert_eq!(draft["modules"]["hearing"], true);
        assert_eq!(draft["modules"]["speech"], false);
        assert_eq!(
            draft["modules"]["proactivity"], false,
            "sibling module toggle survived"
        );
        assert_eq!(stored["onboarding/v3-completed"], true);
        assert!(draft.get("llmApiKey").is_none());

        // A second, single-field PATCH keeps every sibling and both flags.
        svc.settings_set(
            "onboarding",
            serde_json::json!({
                "onboarding/v3-draft": { "userName": "Ada" },
                "onboarding/v3-skipped": true
            }),
        )
        .unwrap();
        let stored = read(&svc);
        let draft = &stored["onboarding/v3-draft"];
        assert_eq!(draft["userName"], "Ada");
        assert_eq!(draft["experienceArchetype"], "copilot");
        assert_eq!(draft["sttProvider"], "whisper-local");
        assert_eq!(draft["modules"]["speech"], false);
        assert_eq!(stored["onboarding/v3-completed"], true);
        assert_eq!(stored["onboarding/v3-skipped"], true);

        // The raw stored blob must not carry a credential either.
        let db = svc.db().unwrap();
        let store =
            anima_core::settings::SettingsStore::new(db, tokio::sync::broadcast::channel(1).0);
        let raw: serde_json::Value = store
            .load_opt(anima_core::settings::OnboardingSettings::KEY)
            .unwrap()
            .unwrap();
        assert!(raw["onboarding/v3-draft"].get("llmApiKey").is_none());
    }
    #[test]
    fn acp_list_agents_missing_registry_is_empty() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        assert_eq!(
            svc.acp_list_agents().unwrap(),
            serde_json::json!({ "agents": [] })
        );
    }

    #[test]
    fn acp_list_agents_projects_registry_without_secrets() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let registry = serde_json::json!({
            "agents": {
                "codex": {
                    "command": "codex",
                    "args": ["--token=CLI-SECRET", "--token", "SECRET", "--api-key", "SECOND", "--port", "8080"],
                    "env": { "API_KEY": "ENV-SECRET" },
                    "cwd": "/tmp/work",
                    "enabled": false,
                    "permissionPolicy": "auto-read"
                }
            }
        });
        std::fs::write(dir.path().join("acp.json"), registry.to_string()).unwrap();

        let reply = svc.acp_list_agents().unwrap();
        let text = reply.to_string();
        assert!(!text.contains("CLI-SECRET"), "{text}");
        assert!(!text.contains("SECRET"), "{text}");
        assert!(!text.contains("SECOND"), "{text}");
        assert!(!text.contains("ENV-SECRET"), "{text}");
        assert!(!text.contains("API_KEY"), "{text}");
        let agents = reply["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 1);
        let agent = &agents[0];
        assert_eq!(agent["name"], "codex");
        assert_eq!(agent["state"], "stopped");
        assert_eq!(agent["command"], "codex");
        assert_eq!(
            agent["args"],
            serde_json::json!([
                format!("--token={MCP_SECRET_MASK}"),
                "--token",
                MCP_SECRET_MASK,
                "--api-key",
                MCP_SECRET_MASK,
                "--port",
                "8080"
            ])
        );
        assert!(agent["pid"].is_null());
        assert_eq!(agent["enabled"], false);
        assert_eq!(agent["permissionPolicy"], "auto-read");
        assert_eq!(agent["cwd"], "/tmp/work");
        assert!(agent.get("env").is_none());
        // The raw registry file is untouched.
        assert_eq!(
            std::fs::read_to_string(dir.path().join("acp.json")).unwrap(),
            registry.to_string()
        );
    }

    #[test]
    fn acp_list_agents_skips_entries_without_command() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        std::fs::write(
            dir.path().join("acp.json"),
            serde_json::json!({
                "agents": {
                    "broken": { "args": ["--flag"] },
                    "empty": { "command": "" },
                    "ok": { "command": "true" }
                }
            })
            .to_string(),
        )
        .unwrap();
        let reply = svc.acp_list_agents().unwrap();
        let agents = reply["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0]["name"], "ok");
    }

    #[test]
    fn acp_list_agents_malformed_registry_errors_with_remedy() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        std::fs::write(dir.path().join("acp.json"), "{not json").unwrap();
        let err = svc.acp_list_agents().unwrap_err();
        assert!(err.contains("acp.json"), "{err}");
        assert!(err.contains("remove it and retry"), "{err}");

        std::fs::write(
            dir.path().join("acp.json"),
            serde_json::json!({ "nope": {} }).to_string(),
        )
        .unwrap();
        let err = svc.acp_list_agents().unwrap_err();
        assert!(err.contains("agents object"), "{err}");
    }

    fn seed_instance(svc: &CoreService, id: &str, instance_id: &str, config: serde_json::Value) {
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        repo.upsert(&StoredProvider {
            id: id.to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config,
            enabled: true,
            updated_at: 1,
            instance_id: instance_id.to_string(),
            label: String::new(),
            is_primary: false,
        })
        .unwrap();
    }

    #[test]
    fn providers_get_instance_splits_composite_and_redacts_secrets() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        seed_instance(
            &svc,
            "openai",
            "prod",
            serde_json::json!({ "apiKey": "SECRET-KEY", "model": "gpt-4o" }),
        );
        let reply = svc.providers_get_instance("openai:prod", None).unwrap();
        assert_eq!(reply.id, "openai");
        assert_eq!(reply.instance_id, "prod");
        assert!(
            reply.config.get("apiKey").is_none(),
            "secret key must not echo"
        );
        assert_eq!(reply.config["model"], "gpt-4o");
        assert!(svc
            .providers_get_instance("openai:openai:prod", None)
            .is_err());
        assert!(svc
            .providers_get_instance("openai:prod", Some("other"))
            .is_err());
        // Missing provider names the remedy.
        let err = svc.providers_get_instance("nope", None).unwrap_err();
        assert!(err.contains("providers.list"), "{err}");
    }

    #[test]
    fn providers_get_instance_legacy_row_projects_empty_instance() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        seed_instance(&svc, "openai", "", serde_json::json!({ "model": "gpt-4o" }));
        let reply = svc.providers_get_instance("openai", None).unwrap();
        assert_eq!(reply.instance_id, "");
    }

    #[test]
    fn retired_provider_cannot_be_reclassified_or_activated_by_an_alias() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        let legacy = StoredProvider {
            id: "openai".into(),
            instance_id: "former".into(),
            kind: anima_store::ProviderKind::GoogleGemini,
            config: serde_json::json!({"api_key":"legacy-secret", "model":"old"}),
            enabled: true,
            updated_at: 9,
            label: String::new(),
            is_primary: true,
        };
        repo.upsert(&legacy).unwrap();
        seed_instance(&svc, "openai", "", serde_json::json!({"model":"current"}));
        seed_instance(
            &svc,
            "deepgram-transcription",
            "",
            serde_json::json!({"api_key":"old"}),
        );
        let visible = svc.providers_list().unwrap().providers;
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].model, "current");
        assert!(svc.providers_get_instance("openai", None).is_err());
        assert_eq!(
            svc.providers_get_instance("openai:*", None).unwrap().config["model"],
            "current"
        );
        assert!(svc
            .providers_save(&serde_json::json!({
                "id":"openai", "instanceId":"former", "kind":"open-ai-compatible", "enabled":true
            }))
            .is_err());
        assert!(svc.providers_delete("openai", None, None).is_err());
        assert!(svc
            .providers_save(&serde_json::json!({
                "id":"openai", "instanceId":"*", "setPrimary":true, "model":"redirect"
            }))
            .is_err());
        assert_eq!(
            repo.get_instance("openai", "").unwrap().unwrap().config["model"],
            "current"
        );
        for id in ["openai", "openai:former", " GOOGLE-GENERATIVE-AI:prod "] {
            assert!(svc
                .settings_set("consciousness", serde_json::json!({"activeProvider":id}))
                .is_err());
        }
        assert!(svc
            .chat_provider_selection()
            .unwrap()
            .active_provider
            .is_empty());
        assert_eq!(
            repo.get_instance("openai", "former").unwrap().unwrap(),
            legacy
        );
        repo.upsert(&StoredProvider {
            enabled: false,
            ..legacy
        })
        .unwrap();
        assert_eq!(
            svc.providers_models(&anima_channel::wire::ProvidersModelsRequest {
                provider_id: None,
                definition_id: None,
                config: None,
            })
            .unwrap_err(),
            "provider not found"
        );
    }

    #[test]
    fn retired_provider_blocks_validation_cache_discovery_and_transcription() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        let row = StoredProvider {
            id: "openai".into(),
            instance_id: String::new(),
            kind: anima_store::ProviderKind::Anthropic,
            config: serde_json::json!({"api_key":"old-secret", "base_url":"invalid"}),
            enabled: true,
            updated_at: 1,
            label: String::new(),
            is_primary: false,
        };
        repo.upsert(&row).unwrap();
        crate::provider_validation::record_validation(
            &svc,
            "openai:*",
            &row.config,
            true,
            true,
            false,
        )
        .unwrap();
        for definition in ["openai", "openai-compatible"] {
            let err = svc
                .providers_validate(
                    &serde_json::json!({"definitionId":definition, "providerId":"openai"}),
                )
                .unwrap_err();
            assert_eq!(err, UNSUPPORTED_PROVIDER);
        }
        for definition_id in [
            None,
            Some("openai".to_string()),
            Some("openai-compatible".to_string()),
        ] {
            let err = svc
                .providers_models(&anima_channel::wire::ProvidersModelsRequest {
                    provider_id: Some("openai".to_string()),
                    definition_id,
                    config: None,
                })
                .unwrap_err();
            assert_eq!(err, UNSUPPORTED_PROVIDER);
        }
        for payload in [
            serde_json::json!({"id":"anthropic", "kind":"open-ai-compatible"}),
            serde_json::json!({"id":"custom", "kind":"aws-bedrock"}),
            serde_json::json!({"id":"custom", "kind":"local-server", "definitionId":"google-generative-ai"}),
        ] {
            assert_eq!(
                svc.providers_save(&payload).unwrap_err(),
                UNSUPPORTED_PROVIDER
            );
        }
        repo.upsert(&StoredProvider {
            id: "openai-audio-transcription".into(),
            ..row
        })
        .unwrap();
        for provider in ["deepgram-transcription", "openai-audio-transcription"] {
            let err = svc
                .stt_transcribe(&serde_json::json!({"providerId":provider}))
                .unwrap_err();
            assert_eq!(err, UNSUPPORTED_PROVIDER);
        }
    }

    #[test]
    fn providers_validate_isolates_named_instances() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let config = serde_json::json!({"api_key":"test-only"});
        seed_instance(&svc, "openai", "prod", config.clone());
        crate::provider_validation::record_validation(
            &svc,
            "openai:prod",
            &config,
            true,
            true,
            false,
        )
        .unwrap();
        let validate = |id| {
            svc.providers_validate(&serde_json::json!({"definitionId":"openai", "instanceId":id}))
                .unwrap()
        };
        let prod = validate("prod");
        assert!(prod.valid && prod.cached);
        seed_instance(&svc, "openai", "", serde_json::json!({}));
        let exact = svc
            .providers_validate(&serde_json::json!({
                "definitionId":"openai", "providerId":"openai:prod"
            }))
            .unwrap();
        assert!(exact.valid && exact.cached);
        assert!(svc
            .providers_validate(&serde_json::json!({
                "definitionId":"openai", "providerId":"openai:prod", "instanceId":"*"
            }))
            .is_err());
        assert!(!validate("*").has_credentials);
        for mut invalid in [
            serde_json::json!({"instanceId":null}),
            serde_json::json!({"instance_id":42}),
            serde_json::json!({"instanceId":"*", "instance_id":"prod"}),
            serde_json::json!({"instanceId":"  "}),
        ] {
            invalid["id"] = "openai".into();
            invalid["definitionId"] = "openai".into();
            invalid["model"] = "unintended".into();
            assert!(svc.providers_save(&invalid).is_err());
            assert!(svc.providers_validate(&invalid).is_err());
        }
        assert!(svc
            .providers_get_instance("openai:*", None)
            .unwrap()
            .config
            .get("model")
            .is_none());
        let staging = validate("staging");
        assert!(!staging.valid && !staging.cached && !staging.has_credentials);
        assert!(crate::provider_validation::state(&svc, "openai:staging")
            .unwrap()
            .is_none());
    }

    #[test]
    fn providers_validate_missing_credential_is_invalid_not_error() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let reply = svc
            .providers_validate(&serde_json::json!({
                "providerId": "openai",
                "config": { "model": "gpt-4o" }
            }))
            .unwrap();
        assert!(!reply.valid);
        assert!(!reply.has_credentials);
        assert!(reply.reason.contains("apiKey"), "{}", reply.reason);
    }

    #[test]
    fn providers_validate_speech_admission_and_unknown_definition() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        // Kokoro needs no credential and must validate without network.
        let reply = svc
            .providers_validate(&serde_json::json!({ "providerId": "kokoro-local" }))
            .unwrap();
        assert!(reply.valid, "{}", reply.reason);
        // Unknown definition is an RPC error naming the registry remedy,
        // never a cached verdict or a panic.
        let err = svc
            .providers_validate(&serde_json::json!({ "providerId": "no-such-def" }))
            .unwrap_err();
        assert!(err.contains("providers.registry"), "{err}");
    }

    #[test]
    fn providers_validate_loopback_definition_skips_probe() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        seed_instance(
            &svc,
            "llama-cpp-local",
            "",
            serde_json::json!({ "model": "local" }),
        );
        let reply = svc
            .providers_validate(&serde_json::json!({ "providerId": "llama-cpp-local" }))
            .unwrap();
        assert!(reply.valid, "{}", reply.reason);
    }

    #[test]
    fn voice_designs_round_trip_through_voices_section() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let saved = svc
            .voice_designs_save(
                "ming3-local",
                serde_json::json!({ "id": "v1", "name": "V", "designPrompt": "warm" }),
            )
            .unwrap();
        assert_eq!(saved["id"], "v1");
        let list = svc.voice_designs_list("ming3-local").unwrap();
        assert_eq!(list.len(), 1);
        // The design rides along on providers.voices.
        let voices = svc.providers_voices("ming3-local").unwrap();
        assert!(voices.voices.iter().any(|v| v.id == "v1"));
        assert!(svc.voice_designs_delete("ming3-local", "v1").unwrap());
        assert!(svc.voice_designs_list("ming3-local").unwrap().is_empty());
        // Missing prompt is rejected with a remedy.
        let err = svc
            .voice_designs_save("ming3-local", serde_json::json!({ "id": "v2" }))
            .unwrap_err();
        assert!(err.contains("designPrompt"), "{err}");
    }

    #[test]
    fn providers_voices_kokoro_catalog_and_unknown_provider() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let reply = svc.providers_voices("kokoro-local").unwrap();
        assert!(!reply.voices.is_empty());
        assert!(reply.voices.iter().any(|v| v.id == "af_heart"));
        assert!(svc.providers_voices("kokoro").is_ok());
    }

    #[test]
    fn providers_load_dispose_client_side_engine_reports_not_loaded() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let loaded = svc.providers_load_model("moss-nano-local").unwrap();
        assert!(!loaded.loaded);
        assert!(loaded.note.contains("client-side"), "{}", loaded.note);
        let disposed = svc.providers_dispose_instance("moss-nano-local").unwrap();
        assert!(!disposed.disposed);
    }

    #[test]
    fn providers_catalog_and_registry_envelopes_are_populated() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let catalog = svc.providers_catalog().unwrap();
        assert!(!catalog.platforms.as_array().unwrap().is_empty());
        assert!(!catalog.models.as_array().unwrap().is_empty());
        let registry = svc.providers_registry().unwrap();
        let providers = registry.providers.as_array().unwrap();
        assert!(providers.iter().any(|p| p["id"] == "openai"));
        assert!(providers.iter().any(|p| p["id"] == "kokoro-local"));
    }

    #[test]
    fn providers_models_unsaved_unknown_definition_names_registry() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let err = svc
            .providers_models(&anima_channel::wire::ProvidersModelsRequest {
                provider_id: None,
                definition_id: Some("no-such-def".to_string()),
                config: Some(serde_json::json!({ "apiKey": "k" })),
            })
            .unwrap_err();
        assert!(err.contains("providers.registry"), "{err}");
    }

    #[test]
    fn malformed_selectors_cannot_route_to_primary_or_named_siblings() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        svc.chat_service()
            .unwrap()
            .register_client("discoverable", Arc::new(DiscoveryProvider));
        for suffix in ["", "prod"] {
            seed_instance(&svc, "discoverable", suffix, serde_json::json!({}));
        }
        let models = |id: &str| {
            svc.providers_models(&anima_channel::wire::ProvidersModelsRequest {
                provider_id: Some(id.to_string()),
                definition_id: None,
                config: None,
            })
        };
        for malformed in [
            "discoverable:",
            "discoverable:discoverable:prod",
            "discoverable: prod",
        ] {
            assert!(models(malformed).is_err());
            assert!(svc
                .settings_set(
                    "chat-provider",
                    serde_json::json!({"activeProvider":malformed})
                )
                .is_err());
        }
        assert_eq!(
            models("discoverable:prod").unwrap().models[0].id,
            "public-model"
        );
        assert_eq!(
            models("discoverable:*").unwrap().models[0].id,
            "public-model"
        );
    }

    #[test]
    fn sanitize_provider_error_scrubs_key_query_and_bearer() {
        let out =
            sanitize_provider_error("401 GET https://x/v1?key=SECRET123 Bearer abc.def.ghi denied");
        assert!(!out.contains("SECRET123"), "{out}");
        assert!(!out.contains("abc.def.ghi"), "{out}");
        assert!(out.contains("***"), "{out}");
    }

    #[test]
    fn stt_cloud_selection_admits_openai_compatible_rows() {
        for id in [
            "openai-audio-transcription",
            "openai-compatible-audio-transcription",
            "openrouter-audio-transcription",
            "xai-audio-transcription",
            "comet-api-transcription",
        ] {
            let sel = stt_cloud_selection(
                id,
                "https://api.example.test/v1/",
                Some(" row-key "),
                Some("whisper-1"),
            )
            .unwrap();
            assert_eq!(sel.0, "https://api.example.test/v1", "{id}");
            assert_eq!(sel.1.as_deref(), Some("row-key"), "{id}");
            assert_eq!(sel.2.as_deref(), Some("whisper-1"), "{id}");
        }
        let no_model = stt_cloud_selection(
            "openai-audio-transcription",
            "https://api.openai.com/v1",
            None,
            Some("  "),
        )
        .unwrap();
        assert!(no_model.2.is_none());
    }

    #[test]
    fn stt_cloud_selection_rejects_local_and_unknown_ids() {
        for id in [
            "whisper-local",
            "deepgram-transcription",
            "aliyun-nls-transcription",
            "browser-web-speech-api",
            "mimo-audio-transcription",
            "bogus",
        ] {
            let err = stt_cloud_selection(id, "https://api.example.test/v1", Some("k"), None)
                .unwrap_err();
            assert!(
                err.contains("not a cloud transcription provider"),
                "{id}: {err}"
            );
        }
    }

    #[test]
    fn stt_cloud_selection_requires_saved_base_url() {
        let err = stt_cloud_selection(
            "openai-compatible-audio-transcription",
            "  ",
            Some("k"),
            None,
        )
        .unwrap_err();
        assert!(err.contains("no baseUrl"), "{err}");
    }

    #[test]
    fn dictation_review_rejects_malformed_or_ineligible_cloud_accounts() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let id = "openai-audio-transcription";
        for other in ["whisper-local", "openai", "deepgram-transcription"] {
            seed_instance(&svc, other, "", serde_json::json!({}));
            assert_eq!(svc.dictation_review(other).unwrap_err(), INVALID_DICTATION);
        }
        for config in [
            serde_json::json!([]),
            serde_json::json!({"baseUrl":false}),
            serde_json::json!({"baseUrl":"https://private-token@host.example/v1"}),
            serde_json::json!({"baseUrl":"https://first.example", "base_url":"https://other.example"}),
            serde_json::json!({"model":"/private-model.bin"}),
        ] {
            seed_instance(&svc, id, "", config);
            assert_eq!(svc.dictation_review(id).unwrap_err(), INVALID_DICTATION);
        }
        let conflicting = serde_json::json!({
            "baseUrl":"https://first.example/v1", "base_url":"https://other.example/v1",
            "apiKey":"old-one", "api_key":"old-two", "opaque":[42]
        });
        seed_instance(&svc, id, "", conflicting.clone());
        svc.providers_save(&serde_json::json!({"id":id,"label":"unrelated"}))
            .unwrap();
        let accounts = anima_store::ProviderRepo::new(svc.db().unwrap());
        let before = accounts.get(id).unwrap().unwrap();
        assert!(before.config == conflicting);
        assert_eq!(svc.dictation_review(id).unwrap_err(), INVALID_DICTATION);
        for candidate in ["old-one", "old-two"] {
            assert!(svc.providers_save(&serde_json::json!({
                "id":id, "baseUrl":"https://first.example/v2", "rotateSecrets":true, "apiKey":candidate
            })).is_err());
        }
        assert!(accounts.get(id).unwrap().unwrap() == before);
        svc.providers_save(&serde_json::json!({
            "id":id, "baseUrl":"https://first.example/v2", "rotateSecrets":true, "apiKey":"fresh"
        }))
        .unwrap();
        let repaired = accounts.get(id).unwrap().unwrap();
        assert!(
            repaired.config
                == serde_json::json!({
                    "base_url":"https://first.example/v2", "api_key":"fresh", "opaque":[42]
                })
        );
        assert_eq!(
            svc.dictation_review(id).unwrap().updated_at,
            repaired.updated_at
        );
        seed_instance(
            &svc,
            id,
            "",
            serde_json::json!({"model":"private-model", "apiKey":"private-key"}),
        );
        assert_eq!(
            serde_json::to_value(svc.dictation_review(id).unwrap()).unwrap(),
            serde_json::json!({"id":id,"instanceId":"","enabled":true,"updatedAt":1,"guardedTranscription":true})
        );
        for selector in [format!("{id}:"), format!(" {id}"), format!("{id}:missing")] {
            assert_eq!(
                svc.dictation_review(&selector).unwrap_err(),
                INVALID_DICTATION
            );
        }
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        seed_instance(&svc, id, "*", serde_json::json!({}));
        repo.set_primary(id, "*").unwrap();
        assert_eq!(svc.dictation_review(id).unwrap_err(), INVALID_DICTATION);
        svc.providers_save(&serde_json::json!({"id":id,"enabled":false}))
            .unwrap();
        assert_eq!(
            svc.dictation_review(&format!("{id}:*")).unwrap_err(),
            INVALID_DICTATION
        );
    }

    #[test]
    fn guarded_dictation_binds_same_stamp_primary_and_endpoint_revision() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let id = "openai-compatible-audio-transcription";
        for instance in ["", "desk:mic"] {
            seed_instance(
                &svc,
                id,
                instance,
                serde_json::json!({"base_url":"https://first.example/v1"}),
            );
        }
        let original = svc.dictation_review(id).unwrap();
        let mut request = serde_json::json!({
            "providerId":id, "expectedProviderId":format!("{id}:*"),
            "expectedUpdatedAt":original.updated_at, "audio":""
        });
        // An empty clip reaches the audio boundary only after a successful admission.
        assert_eq!(
            svc.stt_transcribe(&request).unwrap_err(),
            "no audio samples"
        );
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        repo.set_primary(id, "desk:mic").unwrap();
        let current = svc.dictation_review(id).unwrap();
        assert_eq!(current.updated_at, original.updated_at);
        assert_eq!(current.instance_id, "desk:mic");
        assert_eq!(svc.stt_transcribe(&request).unwrap_err(), INVALID_DICTATION);
        request["providerId"] = format!("{id}:*").into();
        assert_eq!(
            svc.stt_transcribe(&request).unwrap_err(),
            "no audio samples"
        );
        request["providerId"] = id.into();
        request["expectedProviderId"] = format!("{id}:desk:mic").into();
        assert_eq!(
            svc.stt_transcribe(&request).unwrap_err(),
            "no audio samples"
        );
        svc.providers_save(&serde_json::json!({
            "id":id, "instanceId":"desk:mic", "baseUrl":"https://replacement.example/v1"
        }))
        .unwrap();
        assert_eq!(svc.stt_transcribe(&request).unwrap_err(), INVALID_DICTATION);
        let replacement = svc.dictation_review(id).unwrap();
        assert!(replacement.updated_at > current.updated_at);
        request["expectedUpdatedAt"] = replacement.updated_at.into();
        assert_eq!(
            svc.stt_transcribe(&request).unwrap_err(),
            "no audio samples"
        );

        seed_instance(
            &svc,
            id,
            "legacy",
            serde_json::json!({
                "baseUrl":"https://first.example/v1", "apiKey":"old-key", "extra_json":{"region":"old"}
            }),
        );
        let legacy = format!("{id}:legacy");
        let review = svc.dictation_review(&legacy).unwrap();
        request["providerId"] = legacy.as_str().into();
        request["expectedProviderId"] = legacy.as_str().into();
        request["expectedUpdatedAt"] = review.updated_at.into();
        svc.providers_save(&serde_json::json!({
            "id":id, "instanceId":"legacy", "baseUrl":"https://first.example:443/v2"
        }))
        .unwrap();
        assert_eq!(svc.stt_transcribe(&request).unwrap_err(), INVALID_DICTATION);
        let edited = repo.get_instance(id, "legacy").unwrap().unwrap();
        assert!(
            edited.config
                == serde_json::json!({
                    "base_url":"https://first.example:443/v2", "apiKey":"old-key", "extra_json":{"region":"old"}
                })
        );
        request["expectedUpdatedAt"] = svc.dictation_review(&legacy).unwrap().updated_at.into();
        assert_eq!(
            svc.stt_transcribe(&request).unwrap_err(),
            "no audio samples"
        );
    }

    #[test]
    fn cloud_transcription_save_requires_fresh_key_when_rebinding_origin() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        let id = "openai-audio-transcription";
        let save = |mut edit: serde_json::Value| {
            edit["id"] = id.into();
            svc.providers_save(&edit)
        };
        save(serde_json::json!({
            "kind":"open-ai-compatible", "baseUrl":"https://proxy.example/v1",
            "apiKey":"first-key", "rotateSecrets":true
        }))
        .unwrap();
        let original = repo.get(id).unwrap().unwrap();
        assert!(original.config["api_key"] == "first-key");
        for patch in [
            serde_json::json!({"baseUrl":""}),
            serde_json::json!({"baseUrl":"", "apiKey":"replacement"}),
            serde_json::json!({"baseUrl":"", "rotateSecrets":true}),
            serde_json::json!({"base_url":"https://proxy.example:444", "api_key":" ", "rotateSecrets":true}),
            serde_json::json!({"base_url":"http://proxy.example", "apiKey":MCP_SECRET_MASK, "rotateSecrets":true}),
            serde_json::json!({"baseUrl":"https://other.example", "apiKey":" first-key ", "rotateSecrets":true}),
            serde_json::json!({"baseUrl":"https://private@other.example", "apiKey":"replacement", "rotateSecrets":true}),
            serde_json::json!({"baseUrl":"https://proxy.example/v2", "base_url":"https://other.example"}),
            serde_json::json!({"apiKey":"first-key", "api_key":"other", "rotateSecrets":true}),
        ] {
            let err = save(patch).unwrap_err();
            assert!(
                !err.contains(".example")
                    && !err.contains("first-key")
                    && !err.contains("replacement")
            );
            assert!(repo.get(id).unwrap().unwrap() == original);
        }
        save(serde_json::json!({"baseUrl":"", "api_key":"replacement", "rotateSecrets":true}))
            .unwrap();
        let restored = repo.get(id).unwrap().unwrap();
        assert!(restored.config["api_key"] == "replacement");
        assert_eq!(restored.config["base_url"], "");
        assert!(restored.updated_at > original.updated_at);
        assert!(save(serde_json::json!({"baseUrl":"https://proxy.example/v1"})).is_err());
        save(serde_json::json!({"base_url":"https://api.openai.com:443/v2", "apiKey":MCP_SECRET_MASK, "rotateSecrets":true})).unwrap();
        let edited = repo.get(id).unwrap().unwrap();
        assert!(edited.config["api_key"] == "replacement");
        assert_eq!(
            svc.dictation_review(id).unwrap().updated_at,
            edited.updated_at
        );
    }

    #[test]
    fn cloud_transcription_masks_legacy_urls_and_preserves_masked_echoes() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let db = svc.db().unwrap();
        let id = "openai-compatible-audio-transcription";
        seed_instance(&svc, id, "", serde_json::json!({}));
        let stored = || -> (String, i64) {
            db.with_connection(|conn| {
                Ok(conn.query_row(
                    "SELECT config, updated_at FROM providers WHERE id = ?1 AND instance_id = ''",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .unwrap()
        };
        for (field, url) in [
            ("baseUrl", "https://user:private-password@proxy.example/v1"),
            ("base_url", "https://proxy.example/v1?token=private-query"),
        ] {
            for number in ["18446744073709551617", "18446744073709551615"] {
                let raw = format!(
                    r#"{{"{field}":"{url}","apiKey":"private-key","vendor":[{{"number":{number}}}]}}"#
                );
                db.with_connection(|conn| {
                    conn.execute("UPDATE providers SET config = ?1, updated_at = 7 WHERE id = ?2 AND instance_id = ''",
                        anima_store::params![raw, id])?;
                    Ok(())
                }).unwrap();
                let listed = svc.providers_list().unwrap().providers.remove(0);
                let instance = svc.providers_get_instance(id, None).unwrap();
                assert!(listed.base_url == MCP_SECRET_MASK);
                assert!(listed.config[field] == MCP_SECRET_MASK);
                assert!(instance.config[field] == MCP_SECRET_MASK);
                assert!(!listed.config.to_string().contains("private-"));
                assert!(!instance.config.to_string().contains("private-"));
                assert!(svc.dictation_review(id).unwrap_err() == INVALID_DICTATION);
                let mut edit = serde_json::json!({"id":id,"label":"renamed","apiKey":MCP_SECRET_MASK,"rotateSecrets":true});
                edit[field] = instance.config[field].clone();
                let result = svc.providers_save(&edit);
                let (after, stamp) = stored();
                if number == "18446744073709551617" {
                    assert!(result.is_err());
                    assert!(after == raw);
                    assert_eq!(stamp, 7);
                    continue;
                }
                result.unwrap();
                assert!(stamp > 7);
                assert_eq!(
                    svc.providers_get_instance(id, None).unwrap().label,
                    "renamed"
                );
                let options: serde_json::Value =
                    serde_json::from_str(r#"{"nested":[18446744073709551617]}"#).unwrap();
                assert!(svc
                    .providers_save(&serde_json::json!({"id":id,"extraJson":options}))
                    .is_err());
                let saved: serde_json::Value = serde_json::from_str(&after).unwrap();
                assert!(saved == serde_json::from_str::<serde_json::Value>(&raw).unwrap());
                assert_eq!(saved["vendor"][0]["number"].as_u64(), Some(u64::MAX));
                assert!(svc
                    .providers_save(
                        &serde_json::json!({"id":id,"baseUrl":"https://proxy.example/v1"})
                    )
                    .is_err());
                assert!(stored() == (after, stamp));
                svc.providers_save(&serde_json::json!({
                    "id":id,"baseUrl":"https://proxy.example/v1", "apiKey":"repaired", "rotateSecrets":true
                })).unwrap();
                assert!(svc.dictation_review(id).unwrap().updated_at > stamp);
            }
        }
    }

    #[test]
    fn guarded_dictation_rejects_partial_or_ambiguous_consent_before_audio() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let id = "openai-audio-transcription";
        seed_instance(&svc, id, "", serde_json::json!({}));
        let exact = format!("{id}:*");
        let valid =
            serde_json::json!({"providerId":id,"expectedProviderId":exact,"expectedUpdatedAt":1});
        let reject = |request: &serde_json::Value| {
            assert_eq!(svc.stt_transcribe(request).unwrap_err(), INVALID_DICTATION);
        };
        for key in ["providerId", "expectedProviderId", "expectedUpdatedAt"] {
            let mut partial = valid.clone();
            partial.as_object_mut().unwrap().remove(key);
            reject(&partial);
        }
        for (key, field) in [
            ("expectedUpdatedAt", serde_json::json!(0)),
            ("expectedUpdatedAt", serde_json::json!(1.0)),
            ("expectedUpdatedAt", serde_json::json!("1")),
            ("expectedUpdatedAt", serde_json::json!(null)),
            ("expectedUpdatedAt", serde_json::json!(u64::MAX)),
            ("expectedProviderId", serde_json::json!(id)),
            ("expectedProviderId", serde_json::json!(format!("{id}:"))),
            (
                "expectedProviderId",
                serde_json::json!(format!("{id}:{id}:*")),
            ),
            (
                "expectedProviderId",
                serde_json::json!("openrouter-audio-transcription:*"),
            ),
            ("providerId", serde_json::json!("whisper-local")),
            ("provider_id", serde_json::json!(id)),
            ("instanceId", serde_json::json!("*")),
            ("expected_provider_id", serde_json::json!(exact)),
        ] {
            let mut invalid = valid.clone();
            invalid[key] = field;
            reject(&invalid);
        }
        reject(
            &serde_json::json!({"providerId":id, "expected_provider_id":exact, "expected_updated_at":1}),
        );
        reject(
            &serde_json::json!({"provider_id":id, "expectedProviderId":exact, "expectedUpdatedAt":1}),
        );
        for batch in [
            serde_json::json!({"provider_id":id}),
            serde_json::json!({"providerId":"whisper-local"}),
        ] {
            assert_eq!(
                svc.stt_transcribe(&batch).unwrap_err(),
                "missing path or audio"
            );
        }
    }

    #[test]
    fn reviewed_delete_pins_bare_hearing_and_evicts_only_committed_accounts() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let id = "openai-audio-transcription";
        let exact = format!("{id}:desk:mic");
        let default = format!("{id}:*");
        let chat = svc.chat_service().unwrap();
        for instance in ["", "desk:mic"] {
            seed_instance(&svc, id, instance, serde_json::json!({}));
        }
        for key in [id, &default, &exact] {
            chat.register_client(key, Arc::new(DiscoveryProvider));
        }
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        repo.set_primary(id, "desk:mic").unwrap();
        svc.settings_set("hearing", serde_json::json!({"activeProvider":id}))
            .unwrap();
        let hearing = || {
            svc.saved_settings::<anima_core::settings::HearingSettings>()
                .unwrap()
                .unwrap()
                .active_provider
        };
        let mut events = svc.subscribe_core_events().unwrap();
        let reviewed = svc.dictation_review(id).unwrap();
        svc.providers_save(
            &serde_json::json!({"id":id,"instanceId":"desk:mic","model":"replacement"}),
        )
        .unwrap();
        assert!(svc
            .providers_delete(id, Some("desk:mic"), Some(reviewed.updated_at))
            .is_err());
        assert_eq!(hearing(), id);
        assert!(events.try_recv().is_err());
        assert!(chat.providers.lock().unwrap().contains_key(&exact));
        let replacement = svc.dictation_review(id).unwrap();
        assert_eq!(replacement.instance_id, "desk:mic");
        assert!(svc
            .providers_delete(id, Some("desk:mic"), Some(replacement.updated_at))
            .unwrap());
        assert_eq!(hearing(), exact);
        assert!(svc.dictation_review(&hearing()).is_err());
        assert!(svc.dictation_review(&default).is_ok());
        assert!(
            matches!(events.try_recv().unwrap(), anima_core::CoreEvent::SettingsChanged { key }
            if key == anima_core::settings::HearingSettings::KEY)
        );
        {
            let clients = chat.providers.lock().unwrap();
            assert!(!clients.contains_key(&exact));
            assert!(clients.contains_key(id) && clients.contains_key(&default));
        }
        assert!(svc
            .providers_delete(id, Some("desk:mic"), Some(replacement.updated_at))
            .is_err());
        assert!(!svc.providers_delete(id, Some("desk:mic"), None).unwrap());
        assert!(svc.providers_delete(id, Some("*"), None).unwrap());
        assert!(chat.providers.lock().unwrap().is_empty());
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn exact_and_family_deletion_keep_recreated_accounts_above_the_reviewed_revision() {
        let id = "openai-audio-transcription";
        for family in [false, true] {
            let dir = tempdir().unwrap();
            let svc = CoreService::open(Some(dir.path().to_path_buf()));
            let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
            // Seed a future clock independently of CoreService's save clock.
            let stamp = i64::MAX - 10;
            for (instance, updated_at) in [("", stamp), ("other", stamp + 1)] {
                repo.upsert(&StoredProvider {
                    id: id.into(),
                    kind: anima_store::ProviderKind::OpenAiCompatible,
                    config: serde_json::json!({}),
                    enabled: true,
                    updated_at,
                    instance_id: instance.into(),
                    label: String::new(),
                    is_primary: false,
                })
                .unwrap();
            }
            for invalid in [None, Some("")] {
                assert!(svc.providers_delete(id, invalid, Some(stamp)).is_err());
            }
            if family {
                assert!(svc.providers_delete(id, None, None).unwrap());
                assert!(!svc.providers_delete(id, None, None).unwrap());
            } else {
                assert!(svc.providers_delete(id, Some("*"), Some(stamp)).unwrap());
            }
            assert_eq!(repo.get_instance(id, "other").unwrap().is_none(), family);
            assert!(svc.providers_delete(id, Some("*"), Some(stamp)).is_err());
            svc.providers_save(&serde_json::json!({"id":id,"kind":"open-ai-compatible"}))
                .unwrap();
            let replacement = svc.dictation_review(id).unwrap();
            assert!(replacement.updated_at > if family { stamp + 1 } else { stamp });
            assert!(svc.providers_delete(id, Some("*"), Some(stamp)).is_err());
            assert_eq!(
                svc.dictation_review(id).unwrap().updated_at,
                replacement.updated_at
            );
            let request = serde_json::json!({
                "providerId":id,"expectedProviderId":format!("{id}:*"),"expectedUpdatedAt":stamp
            });
            assert_eq!(svc.stt_transcribe(&request).unwrap_err(), INVALID_DICTATION);
        }
    }

    #[test]
    fn stt_transcribe_missing_audio_and_cloud_row_errors_are_typed() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        // Absent-hint bounds unchanged: neither path nor audio.
        let err = svc.stt_transcribe(&serde_json::json!({})).unwrap_err();
        assert_eq!(err, "missing path or audio");
        // Empty blob still fails before any client runs (both legs share bounds).
        let err = svc
            .stt_transcribe(&serde_json::json!({ "audio": "" }))
            .unwrap_err();
        assert_eq!(err, "no audio samples");
        // Unknown cloud id: row lookup fails with a typed remedy, no network.
        let err = svc
            .stt_transcribe(&serde_json::json!({ "providerId": "no-such-stt", "audio": "AA==" }))
            .unwrap_err();
        assert!(err.contains("no saved provider"), "{err}");
        // Saved cloud row without baseUrl (openai-compatible has no registry default).
        let db = svc.db().unwrap();
        anima_store::ProviderRepo::new(db)
            .upsert(&StoredProvider {
                id: "openai-compatible-audio-transcription".to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "apiKey": "ROW-SECRET" }),
                enabled: true,
                updated_at: 1,
                instance_id: String::new(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();
        let err = svc
            .stt_transcribe(&serde_json::json!({ "providerId": "openai-compatible-audio-transcription", "audio": "AA==" }))
            .unwrap_err();
        assert!(err.contains("no baseUrl"), "{err}");
        assert!(!err.contains("ROW-SECRET"), "{err}");
    }

    #[test]
    fn stt_transcribe_path_outside_media_dir_is_rejected() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let err = svc
            .stt_transcribe(&serde_json::json!({ "path": "/etc/hostname" }))
            .unwrap_err();
        assert_eq!(err, "path outside media dir");
    }

    #[test]
    fn saved_custom_speech_binds_the_exact_credential_and_allows_keyless_loopback() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let save = |mut payload: serde_json::Value| {
            payload["id"] = CUSTOM_SPEECH_ID.into();
            payload["kind"] = "open-ai-compatible".into();
            svc.providers_save(&payload)
        };
        save(serde_json::json!({"baseUrl":"http://localhost:8080/v1"})).unwrap();
        save(serde_json::json!({"instanceId":"work", "setPrimary":true,
            "baseUrl":"https://speech.example/v1", "apiKey":"old-key", "rotateSecrets":true}))
        .unwrap();
        let default = svc
            .saved_speech_config(CUSTOM_SPEECH_ID, Some("*"))
            .unwrap();
        assert!(default.api_key.is_none());
        assert_eq!(
            default.base_url.as_deref(),
            Some("http://localhost:8080/v1")
        );
        let work = || svc.saved_speech_config(CUSTOM_SPEECH_ID, None).unwrap();
        assert_eq!(work().api_key.as_deref(), Some("old-key"));
        assert!(svc
            .saved_speech_config(CUSTOM_SPEECH_ID, Some("missing"))
            .is_err());
        for key in ["", MCP_SECRET_MASK, "old-key"] {
            let err = save(
                serde_json::json!({"instanceId":"work", "baseUrl":"https://different.example/v1",
                "rotateSecrets":true, "apiKey":key}),
            )
            .unwrap_err();
            assert!(!err.contains("different.example") && !err.contains("old-key"));
        }
        assert!(save(serde_json::json!({"instanceId":"work", "base_url":"https://speech.example:444/v1", "api_key":"new"})).is_err());
        assert_eq!(
            work().base_url.as_deref(),
            Some("https://speech.example/v1")
        );
        save(serde_json::json!({"instanceId":"work", "baseUrl":"https://speech.example:443/v2"}))
            .unwrap();
        assert_eq!(work().api_key.as_deref(), Some("old-key"));
        save(
            serde_json::json!({"instanceId":"work", "baseUrl":"https://different.example/v1",
            "apiKey":"fresh-key", "rotateSecrets":true}),
        )
        .unwrap();
        assert_eq!(work().api_key.as_deref(), Some("fresh-key"));
        assert_eq!(
            work().base_url.as_deref(),
            Some("https://different.example/v1")
        );
        save(serde_json::json!({"instanceId":"keyless", "baseUrl":"https://remote.example/v1"}))
            .unwrap();
        assert!(svc
            .saved_speech_config(CUSTOM_SPEECH_ID, Some("keyless"))
            .is_err());
        save(serde_json::json!({"instanceId":"work", "enabled":false})).unwrap();
        assert!(svc.saved_speech_config(CUSTOM_SPEECH_ID, None).is_err());
    }

    #[test]
    fn custom_speech_legacy_url_is_inert_masked_and_preserved_on_unrelated_edits() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let private = "https://name:private-url@speech.example/v1?key=private-key";
        seed_instance(
            &svc,
            CUSTOM_SPEECH_ID,
            "",
            serde_json::json!({"baseUrl":private, "apiKey":"private-key"}),
        );
        let public = svc.providers_list().unwrap().providers.remove(0);
        assert_eq!(public.base_url, MCP_SECRET_MASK);
        assert!(!public.config.to_string().contains("private-"));
        let err = svc.saved_speech_config(CUSTOM_SPEECH_ID, None).unwrap_err();
        assert!(!err.contains("private-"));
        svc.providers_save(&serde_json::json!({"id":CUSTOM_SPEECH_ID, "label":"renamed", "baseUrl":public.base_url})).unwrap();
        let row = anima_store::ProviderRepo::new(svc.db().unwrap())
            .get(CUSTOM_SPEECH_ID)
            .unwrap()
            .unwrap();
        assert_eq!(row.label, "renamed");
        assert_eq!(
            row.config,
            serde_json::json!({"baseUrl":private, "apiKey":"private-key"})
        );
    }

    #[test]
    fn cloud_transcription_rejects_local_saved_models_and_hints_before_audio_access() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let id = "openai-compatible-audio-transcription";
        seed_instance(
            &svc,
            id,
            "",
            serde_json::json!({"base_url":"http://127.0.0.1:1", "model":"/private/voice.bin"}),
        );
        for hint in [
            None,
            Some("file:anima-managed/whisper"),
            Some(r"C:\private\voice.bin"),
        ] {
            let err = svc
                .stt_transcribe(&serde_json::json!({"providerId":id, "model":hint}))
                .unwrap_err();
            assert!(err.contains("remote model name") && !err.contains("private"));
        }
        let err = svc
            .stt_transcribe(&serde_json::json!({"providerId":id, "model":"org/voice.bin"}))
            .unwrap_err();
        assert_eq!(err, "missing path or audio");
    }

    #[test]
    fn speech_admission_matches_direct_synthesis_and_requires_a_custom_endpoint() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        for id in [
            "kokoro-local",
            "openai-audio-speech",
            "openrouter-audio-speech",
        ] {
            assert!(svc.providers_capabilities(id).unwrap().speech_synthesize);
        }
        for id in ["ming3-local", "virtual-audio-studio"] {
            assert!(!svc.providers_capabilities(id).unwrap().speech_synthesize);
        }
        for id in [
            "elevenlabs-native",
            "google-gemini-audio-speech",
            "deepgram-tts",
        ] {
            assert!(svc.providers_capabilities(id).is_err());
            assert!(svc.providers_load_model(id).is_err());
        }
        let mut payload = serde_json::json!({"providerId":"openai-compatible-audio-speech"});
        let missing = svc.providers_validate(&payload).unwrap();
        assert!(!missing.valid && missing.reason.contains("baseUrl"));
        payload["config"] = serde_json::json!({"baseUrl":"http://localhost:8095/v1"});
        assert!(svc.providers_validate(&payload).unwrap().valid);
    }

    #[test]
    fn stickers_put_persists_metadata_and_list_returns_it() {
        use base64::Engine;
        let dir = tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let svc = CoreService::open(Some(path.clone()));
        let req = anima_channel::wire::StickerPutRequest {
            id: "s1".to_string(),
            name: "cat".to_string(),
            data_b64: base64::engine::general_purpose::STANDARD.encode(b"png-bytes"),
            label: Some("Cat".to_string()),
            character_id: Some("hero".to_string()),
            mime_type: Some("image/png".to_string()),
        };
        let reply = svc.stickers_put(&req).unwrap();
        assert!(reply.ok);
        assert_eq!(reply.sticker.label.as_deref(), Some("Cat"));
        assert_eq!(reply.sticker.character_id.as_deref(), Some("hero"));
        assert_eq!(reply.sticker.mime_type.as_deref(), Some("image/png"));

        let listed = svc.stickers_list().unwrap();
        assert_eq!(listed.stickers.len(), 1);
        assert_eq!(listed.stickers[0].label.as_deref(), Some("Cat"));
        assert_eq!(listed.stickers[0].character_id.as_deref(), Some("hero"));
        assert_eq!(listed.stickers[0].mime_type.as_deref(), Some("image/png"));
        drop(svc);

        // Metadata survives a store reopen; a bare put stores NULLs.
        let reopened = CoreService::open(Some(path));
        let listed = reopened.stickers_list().unwrap();
        assert_eq!(listed.stickers[0].label.as_deref(), Some("Cat"));
        let bare = anima_channel::wire::StickerPutRequest {
            id: "s2".to_string(),
            name: "bare".to_string(),
            data_b64: base64::engine::general_purpose::STANDARD.encode(b"x"),
            label: None,
            character_id: None,
            mime_type: None,
        };
        let reply = reopened.stickers_put(&bare).unwrap();
        assert!(reply.sticker.label.is_none());
        assert!(reply.sticker.character_id.is_none());
        assert!(reply.sticker.mime_type.is_none());
    }
}

#[cfg(test)]
mod tdd_w043_tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn mask_secret_map_masks_only_string_leaves_recursively() {
        let v = serde_json::json!({
            "a": "secret",
            "n": 42,
            "b": true,
            "z": null,
            "obj": { "deep": "s2", "arr": [1, "s3", { "x": "s4" }] }
        });
        let out = mask_secret_map(&v);
        assert_eq!(out["a"], MCP_SECRET_MASK);
        assert_eq!(out["n"], 42);
        assert_eq!(out["b"], true);
        assert!(out["z"].is_null());
        assert_eq!(out["obj"]["deep"], MCP_SECRET_MASK);
        assert_eq!(out["obj"]["arr"][0], 1);
        assert_eq!(out["obj"]["arr"][1], MCP_SECRET_MASK);
        assert_eq!(out["obj"]["arr"][2]["x"], MCP_SECRET_MASK);
        // Top-level scalars: strings mask, others pass through unchanged.
        assert_eq!(mask_secret_map(&serde_json::json!("hi")), MCP_SECRET_MASK);
        assert_eq!(mask_secret_map(&serde_json::json!(7)), 7);
        assert!(mask_secret_map(&serde_json::Value::Null).is_null());
    }

    #[test]
    fn mask_mcp_value_and_config_cover_env_headers_and_bad_shapes() {
        // env/headers wholesale masking; scalar non-string passes through.
        let env = mask_mcp_value(Some("env"), &serde_json::json!({ "TOKEN": "abc" }));
        assert_eq!(env["TOKEN"], MCP_SECRET_MASK);
        assert_eq!(
            mask_mcp_value(Some("env"), &serde_json::json!("abc")),
            MCP_SECRET_MASK
        );
        // Nested objects under env mask every string leaf, keep scalars.
        assert_eq!(
            mask_mcp_value(Some("headers"), &serde_json::json!({ "h": { "n": 1 } }))["h"]["n"],
            1
        );
        assert_eq!(mask_mcp_value(Some("env"), &serde_json::json!(5)), 5);
        // Secret-shaped key at any depth masks; ordinary keys survive.
        let out = mask_mcp_value(
            None,
            &serde_json::json!({ "url": "https://x", "clientSecret": "shh", "n": { "apiKey": "k" } }),
        );
        assert_eq!(out["url"], "https://x");
        assert_eq!(out["clientSecret"], MCP_SECRET_MASK);
        assert_eq!(out["n"]["apiKey"], MCP_SECRET_MASK);
        // Two-token argv masks the secret but preserves an env-var reference.
        let args = mask_mcp_value(
            Some("args"),
            &serde_json::json!(["--token", "abc123", "--other", "${TOKEN}", "plain"]),
        );
        assert_eq!(args[0], "--token");
        assert_eq!(args[1], MCP_SECRET_MASK);
        assert_eq!(args[3], "${TOKEN}");
        assert_eq!(args[4], "plain");
        // Non-object top level fails closed to an empty server map.
        for bad in [
            serde_json::json!([]),
            serde_json::json!("x"),
            serde_json::json!(null),
            serde_json::json!(3),
        ] {
            assert_eq!(mask_mcp_config(&bad), serde_json::json!({}));
        }
        // Server name itself is never mistaken for a secret field.
        let cfg = mask_mcp_config(&serde_json::json!({ "token-server": { "command": "run" } }));
        assert_eq!(cfg["token-server"]["command"], "run");
    }

    #[test]
    fn restore_masked_args_equals_form_consumes_distinct_stored_secrets() {
        let stored = vec![
            serde_json::json!("--token=AAAA"),
            serde_json::json!("--token=BBBB"),
            serde_json::json!("--other=CCCC"),
        ];
        let incoming = vec![
            serde_json::json!(format!("--token={MCP_SECRET_MASK}")),
            serde_json::json!(format!("--TOKEN={MCP_SECRET_MASK}")),
            serde_json::json!(format!("--token={MCP_SECRET_MASK}")),
            serde_json::json!("--token=ROTATED"),
            serde_json::json!(42),
        ];
        let out = restore_masked_args(&incoming, &stored);
        assert_eq!(out[0], "--token=AAAA");
        // Case-insensitive flag match restores the next unused stored string verbatim.
        assert_eq!(out[1], "--token=BBBB");
        // No stored occurrence left: mask kept verbatim, not reused.
        assert_eq!(out[2], format!("--token={MCP_SECRET_MASK}"));
        // Explicit rotation is never overwritten.
        assert_eq!(out[3], "--token=ROTATED");
        assert_eq!(out[4], 42);
    }

    #[test]
    fn restore_masked_args_two_token_and_one_string_forms() {
        let stored = vec![
            serde_json::json!("--token"),
            serde_json::json!("SECRET1"),
            serde_json::json!("--auth SECRET2"),
            serde_json::json!("--token"),
            serde_json::json!("SECRET3"),
        ];
        let incoming = vec![
            serde_json::json!("--token"),
            serde_json::json!(MCP_SECRET_MASK),
            serde_json::json!(format!("--auth {MCP_SECRET_MASK}")),
            // Second token pair with only SECRET3 left restores it; a third
            // unmatched pair (below) keeps the mask.
            serde_json::json!("--token"),
            serde_json::json!(MCP_SECRET_MASK),
            serde_json::json!("--token"),
            serde_json::json!(MCP_SECRET_MASK),
            serde_json::json!("--token"),
        ];
        let out = restore_masked_args(&incoming, &stored);
        assert_eq!(out[0], "--token");
        assert_eq!(out[1], "SECRET1");
        assert_eq!(out[2], "--auth SECRET2");
        assert_eq!(out[3], "--token");
        assert_eq!(out[4], "SECRET3");
        assert_eq!(out[6], MCP_SECRET_MASK);
        // Bare secret flag at end of argv passes through untouched.
        assert_eq!(out[7], "--token");
        // Empty stored list: every mask preserved, nothing invented.
        let out = restore_masked_args(&incoming[..2], &[]);
        assert_eq!(out[1], MCP_SECRET_MASK);
    }

    #[test]
    fn deep_merge_null_deletes_and_nested_objects_preserve_siblings() {
        let mut base: serde_json::Map<String, serde_json::Value> = serde_json::json!({
            "keep": 1, "gone": 2,
            "nested": { "a": 1, "b": 2 },
            "scalar": 9
        })
        .as_object()
        .unwrap()
        .clone();
        let patch: serde_json::Map<String, serde_json::Value> = serde_json::json!({
            "gone": null,
            "nested": { "b": null, "c": 3 },
            "scalar": { "now": "object" },
            "added": [1, 2]
        })
        .as_object()
        .unwrap()
        .clone();
        deep_merge(&mut base, &patch);
        assert!(base.get("gone").is_none());
        assert_eq!(base["nested"], serde_json::json!({ "a": 1, "c": 3 }));
        assert_eq!(base["scalar"], serde_json::json!({ "now": "object" }));
        assert_eq!(base["added"], serde_json::json!([1, 2]));
        assert_eq!(base["keep"], 1);
        // Object patch over a non-object base value replaces wholesale.
        let mut base2: serde_json::Map<String, serde_json::Value> =
            serde_json::json!({ "k": "text" })
                .as_object()
                .unwrap()
                .clone();
        let patch2: serde_json::Map<String, serde_json::Value> =
            serde_json::json!({ "k": { "x": 1 } })
                .as_object()
                .unwrap()
                .clone();
        deep_merge(&mut base2, &patch2);
        assert_eq!(base2["k"], serde_json::json!({ "x": 1 }));
    }

    fn wav_bytes(
        pcm: &[u8],
        sample_rate: u32,
        odd_junk_chunk: bool,
        declared_data: Option<u32>,
    ) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&[0u8; 4]);
        v.extend_from_slice(b"WAVE");
        v.extend_from_slice(b"fmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&sample_rate.to_le_bytes());
        v.extend_from_slice(&[0u8; 4]);
        v.extend_from_slice(&[0u8; 2]);
        v.extend_from_slice(&[0u8; 2]);
        if odd_junk_chunk {
            v.extend_from_slice(b"JUNK");
            v.extend_from_slice(&1u32.to_le_bytes());
            v.push(0xAB);
            v.push(0); // odd-size padding byte
        }
        v.extend_from_slice(b"data");
        v.extend_from_slice(&declared_data.unwrap_or(pcm.len() as u32).to_le_bytes());
        v.extend_from_slice(pcm);
        v
    }

    #[test]
    fn parse_audio_bytes_handles_wav_padding_truncation_and_raw_fallback() {
        let pcm = [1u8, 0, 2, 0, 0xFF, 0x7F];
        let (samples, sr) = parse_audio_bytes(&wav_bytes(&pcm, 44100, true, None), 8000);
        assert_eq!(sr, 44100);
        assert_eq!(samples, vec![1, 2, 32767]);
        // Truncated data chunk is clamped, not a panic or OOB read.
        let (samples, sr) = parse_audio_bytes(&wav_bytes(&pcm, 22050, false, Some(10_000)), 8000);
        assert_eq!(sr, 22050);
        assert_eq!(samples, vec![1, 2, 32767]);
        // Raw PCM: odd trailing byte dropped, caller rate used.
        let (samples, sr) = parse_audio_bytes(&[1, 0, 2, 0, 99], 16000);
        assert_eq!((samples, sr), (vec![1, 2], 16000));
        // Empty input is empty at the default rate.
        assert_eq!(parse_audio_bytes(&[], 48000), (Vec::<i16>::new(), 48000));
        // RIFF header with no data chunk falls back to raw decoding.
        let mut no_data = Vec::new();
        no_data.extend_from_slice(b"RIFF");
        no_data.extend_from_slice(&[12, 0, 0, 0]);
        no_data.extend_from_slice(b"WAVE");
        let (samples, sr) = parse_audio_bytes(&no_data, 8000);
        assert_eq!(sr, 8000);
        assert_eq!(samples.len(), no_data.len() / 2);
    }

    #[test]
    fn explicit_default_delete_leaves_named_primary_and_its_credentials_intact() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        for (instance, primary, model) in [("*", false, "default"), ("work", true, "named")] {
            svc.providers_save(&serde_json::json!({
                "id":"openai", "kind":"open-ai-compatible", "instanceId":instance,
                "model":model, "apiKey":model, "setPrimary":primary
            }))
            .unwrap();
        }
        assert_eq!(
            svc.providers_get_instance("openai", None).unwrap().config["model"],
            "named"
        );
        for default in ["", "*"] {
            assert_eq!(
                svc.providers_get_instance("openai", Some(default))
                    .unwrap()
                    .config["model"],
                "default"
            );
        }
        assert!(svc.providers_delete("openai", Some("*"), None).unwrap());
        assert!(!svc.providers_delete("openai", Some("*"), None).unwrap());
        assert!(svc.providers_get_instance("openai:*", None).is_err());
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        let survivor = repo.get("openai").unwrap().unwrap();
        assert!(survivor.is_primary);
        assert_eq!(survivor.instance_id, "work");
        assert_eq!(survivor.config["api_key"], "named");
        // Single colon inside suffix is kept as part of the instance name.
        assert_eq!(
            split_instance_key("openai:prod:extra", None),
            ("openai".into(), Some("prod:extra".into()))
        );
    }

    #[test]
    fn has_credential_requires_nonblank_string_secret_value() {
        let check = |v: serde_json::Value| has_credential(v.as_object().unwrap());
        assert!(!check(serde_json::json!({})));
        assert!(!check(serde_json::json!({ "apiKey": "   " })));
        assert!(!check(serde_json::json!({ "token": 12345 })));
        assert!(!check(serde_json::json!({ "model": "gpt-4o" })));
        // Nested secret-shaped keys are not scanned at this level.
        assert!(!check(serde_json::json!({ "opts": { "apiKey": "k" } })));
        assert!(check(serde_json::json!({ "API-Key": "k" })));
        assert!(check(serde_json::json!({ "my_password_field": "p" })));
        assert!(check(serde_json::json!({ "Authorization": "Bearer x" })));
    }

    #[test]
    fn provider_info_prefers_snake_base_url_and_redacts_config() {
        let p = StoredProvider {
            id: "openai".to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config: serde_json::json!({
                "model": "gpt-4o", "apiKey": "SECRET", "base_url": "https://sn.example/v1",
                "baseUrl": "https://camel.example/v1", "nested": { "token": "T" }
            }),
            enabled: true,
            updated_at: 7,
            instance_id: String::new(),
            label: String::new(),
            is_primary: true,
        };
        let info = provider_info(&p);
        assert_eq!(info.id, "openai");
        assert_eq!(info.kind, "open-ai-compatible");
        assert_eq!(info.model, "gpt-4o");
        assert_eq!(info.base_url, "https://sn.example/v1");
        assert!(info.instance_id.is_none() && info.label.is_none());
        assert!(info.is_primary && info.enabled && info.updated_at == 7);
        assert!(info.config.get("apiKey").is_none());
        assert_eq!(
            redacted_config(&serde_json::json!({ "apiKey": "x", "model": "m" })),
            serde_json::json!({ "model": "m" })
        );
        // CamelCase-only rows still resolve; missing fields default empty.
        let p2 = StoredProvider {
            config: serde_json::json!({ "baseUrl": "https://camel.example/v1" }),
            ..p.clone()
        };
        let info2 = provider_info(&p2);
        assert_eq!(info2.base_url, "https://camel.example/v1");
        assert_eq!(info2.model, "");
        // Non-object config yields empty model/base instead of panicking.
        let p3 = StoredProvider {
            config: serde_json::json!("nope"),
            ..p
        };
        let info3 = provider_info(&p3);
        assert_eq!(info3.model, "");
        assert_eq!(info3.base_url, "");
    }

    #[test]
    fn definitions_without_probe_skips_loopback_and_local_engines() {
        for id in [
            "llama-cpp-local",
            "laya-local",
            "openjev-local",
            "lm-studio",
            "ollama",
        ] {
            assert!(definitions_without_probe(id), "{id} must skip probing");
        }
        for id in ["openai", "bogus-definitely-unknown"] {
            assert!(!definitions_without_probe(id), "{id} must probe");
        }
    }

    #[test]
    fn sanitize_provider_error_caps_length_and_handles_edge_markers() {
        // Length cap at 300 chars.
        let long = sanitize_provider_error(&"x".repeat(400));
        assert_eq!(long.chars().count(), 300);
        // Control characters collapse to single spaces.
        assert_eq!(sanitize_provider_error("a\tb\nc\rd"), "a b c d");
        // Each query marker scrubs only its own value, stopping at &.
        let out = sanitize_provider_error("GET ?token=SECRET&next=1&apikey=K2 denied");
        assert!(!out.contains("SECRET") && !out.contains("K2"), "{out}");
        assert!(out.contains("next=1"), "{out}");
        // Empty marker values and a trailing bare Bearer do not panic.
        assert_eq!(sanitize_provider_error("failed key="), "failed key=");
        assert_eq!(sanitize_provider_error("Bearer "), "Bearer");
        assert_eq!(sanitize_provider_error(""), "");
    }

    #[test]
    fn settings_projection_policy_and_requires_actions() {
        for secret in ["mcp", "discord", "twitter"] {
            assert!(
                matches!(
                    settings_projection(secret),
                    Some(SettingsProjection::Masked(_))
                ),
                "{secret} must project through its masked view"
            );
            assert!(settings_section_requires_actions(secret), "{secret}");
        }
        for public in ["general", "chat", "voices", "model-favorites"] {
            assert!(
                matches!(
                    settings_projection(public),
                    Some(SettingsProjection::Public)
                ),
                "{public} must stay public"
            );
            assert!(!settings_section_requires_actions(public), "{public}");
        }
        assert!(settings_projection("no-such-section").is_none());
        assert!(!settings_section_requires_actions("no-such-section"));
        // Registered names are unique and resolvable.
        let names: Vec<&str> = settings_section_names().collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(names.len(), sorted.len());
    }

    #[test]
    fn acp_agent_view_rejects_bad_commands_and_applies_defaults() {
        assert!(acp_agent_view("a", &serde_json::json!({})).is_none());
        assert!(acp_agent_view("a", &serde_json::json!({ "command": "" })).is_none());
        assert!(acp_agent_view("a", &serde_json::json!({ "command": 3 })).is_none());
        let view = acp_agent_view(
            "agent1",
            &serde_json::json!({
                "command": "run", "args": ["--token=SEKRET", "--verbose"],
                "permissionPolicy": "bogus", "env": { "K": "v" }, "cwd": ""
            }),
        )
        .unwrap();
        assert_eq!(view["name"], "agent1");
        assert_eq!(view["state"], "stopped");
        assert!(view["pid"].is_null());
        assert_eq!(view["enabled"], true);
        assert_eq!(view["permissionPolicy"], "prompt");
        assert_eq!(view["args"][0], format!("--token={MCP_SECRET_MASK}"));
        assert_eq!(view["args"][1], "--verbose");
        assert!(view.get("env").is_none(), "env must never cross the wire");
        assert!(view.get("cwd").is_none(), "empty cwd is omitted");
        // Explicit values win over defaults; non-array args default empty.
        let view2 = acp_agent_view(
            "b",
            &serde_json::json!({
                "command": "go", "enabled": false,
                "permissionPolicy": "auto-read", "cwd": "/tmp/x", "args": "nope"
            }),
        )
        .unwrap();
        assert_eq!(view2["enabled"], false);
        assert_eq!(view2["permissionPolicy"], "auto-read");
        assert_eq!(view2["cwd"], "/tmp/x");
        assert_eq!(view2["args"], serde_json::json!([]));
    }

    #[test]
    fn lookup_instance_wildcard_matches_only_legacy_default_row() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        let seed = |id: &str, instance_id: &str| {
            repo.upsert(&StoredProvider {
                id: id.to_string(),
                kind: anima_store::ProviderKind::OpenAiCompatible,
                config: serde_json::json!({ "model": "m" }),
                enabled: true,
                updated_at: 1,
                instance_id: instance_id.to_string(),
                label: String::new(),
                is_primary: false,
            })
            .unwrap();
        };
        seed("legacy", "");
        seed("named", "prod");
        // No instance filter returns the row; "*" matches the legacy row.
        assert!(lookup_instance(&repo, "legacy", None).unwrap().is_some());
        assert!(lookup_instance(&repo, "legacy", Some("*"))
            .unwrap()
            .is_some());
        assert!(lookup_instance(&repo, "legacy", Some(""))
            .unwrap()
            .is_some());
        // Neither a bare family nor "*" may promote a non-primary sibling.
        assert!(lookup_instance(&repo, "named", None).is_err());
        assert!(lookup_instance(&repo, "named", Some("*"))
            .unwrap()
            .is_none());
        assert!(lookup_instance(&repo, "named", Some("prod"))
            .unwrap()
            .is_some());
        assert!(lookup_instance(&repo, "named", Some("other"))
            .unwrap()
            .is_none());
        // Unknown provider is None, not an error.
        assert!(lookup_instance(&repo, "ghost", None).unwrap().is_none());
        // normalized_card_id shares the trim/blank contract.
        assert_eq!(normalized_card_id("  abc  ").unwrap(), "abc");
        assert_eq!(normalized_card_id(" \t").unwrap_err(), "missing id");
    }

    #[test]
    fn providers_models_unsaved_merges_camel_case_over_snake_case_without_wipe() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"data":[{"id":"merged-ok","owned_by":"test"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            req
        });

        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());
        repo.upsert(&StoredProvider {
            id: "openai".to_string(),
            kind: anima_store::ProviderKind::OpenAiCompatible,
            config: serde_json::json!({
                "api_key": "STORED-SECRET-TOKEN",
                "base_url": "http://127.0.0.1:1/stale",
            }),
            enabled: true,
            updated_at: 1,
            instance_id: String::new(),
            label: String::new(),
            is_primary: true,
        })
        .unwrap();

        let reply = svc
            .providers_models(&anima_channel::wire::ProvidersModelsRequest {
                provider_id: None,
                definition_id: Some("openai".to_string()),
                config: Some(serde_json::json!({
                    "baseUrl": format!("http://{addr}/v1"),
                })),
            })
            .expect("camelCase baseUrl over snake_case stored row must not wipe config");
        assert_eq!(reply.models.len(), 1);
        assert_eq!(reply.models[0].id, "merged-ok");

        let captured = server.join().unwrap();
        assert!(
            captured
                .to_ascii_lowercase()
                .contains("authorization: bearer stored-secret-token"),
            "stored api_key must survive camelCase overlay: {captured}"
        );
    }

    #[test]
    fn providers_save_preserves_account_id_extra_json_and_isolated_instances() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let repo = anima_store::ProviderRepo::new(svc.db().unwrap());

        svc.providers_save(&serde_json::json!({
            "id": "cloudflare-workers-ai",
            "kind": "open-ai-compatible",
            "apiKey": "KEY-PRIMARY",
            "accountId": "acct-primary",
            "extra_json": { "region": "eu" },
            "label": "Primary CF",
            "setPrimary": true,
        }))
        .unwrap();

        svc.providers_save(&serde_json::json!({
            "id": "cloudflare-workers-ai",
            "instanceId": "secondary",
            "kind": "open-ai-compatible",
            "apiKey": "KEY-SECONDARY",
            "accountId": "acct-secondary",
            "extraJson": { "region": "us" },
            "label": "Secondary CF",
        }))
        .unwrap();

        let primary = repo
            .get_instance("cloudflare-workers-ai", "")
            .unwrap()
            .expect("primary instance must remain after saving secondary");
        let secondary = repo
            .get_instance("cloudflare-workers-ai", "secondary")
            .unwrap()
            .expect("secondary instance must be stored");

        assert_eq!(primary.config["api_key"], "KEY-PRIMARY");
        assert_eq!(primary.config["account_id"], "acct-primary");
        assert_eq!(primary.config["extra_json"]["region"], "eu");

        assert_eq!(secondary.config["api_key"], "KEY-SECONDARY");
        assert_eq!(secondary.config["account_id"], "acct-secondary");
        assert_eq!(secondary.config["extra_json"]["region"], "us");

        // Patching secondary must preserve its own secrets, account_id, and extra_json.
        svc.providers_save(&serde_json::json!({
            "id": "cloudflare-workers-ai",
            "instanceId": "secondary",
            "model": "cf-model-v2",
        }))
        .unwrap();
        let sec_after = repo
            .get_instance("cloudflare-workers-ai", "secondary")
            .unwrap()
            .unwrap();
        assert_eq!(sec_after.config["api_key"], "KEY-SECONDARY");
        assert_eq!(sec_after.config["account_id"], "acct-secondary");
        assert_eq!(sec_after.config["extra_json"]["region"], "us");
        assert_eq!(sec_after.config["model"], "cf-model-v2");
        assert_eq!(sec_after.label, "Secondary CF");
    }

    #[test]
    fn card_outfits_set_rejects_invalid_outfit_schema_before_write() {
        let dir = tempdir().unwrap();
        let svc = CoreService::open(Some(dir.path().to_path_buf()));
        let card = svc
            .card_create(&anima_channel::wire::CardCreateRequest {
                name: "SchemaCheck".into(),
                document: serde_json::json!({
                    "spec": "chara_card_v2",
                    "data": {
                        "name": "SchemaCheck",
                        "extensions": {
                            "airi": {
                                "outfits": [{ "id": "orig", "name": "Orig" }]
                            }
                        }
                    }
                }),
            })
            .unwrap();

        let err = svc
            .card_outfits_set(&serde_json::json!({
                "id": card.id,
                "outfits": [{
                    "id": "bad",
                    "name": "Bad",
                    "expressions": ["warm_smile"]
                }]
            }))
            .expect_err("array expressions violates AiriOutfit schema and must fail");
        assert!(
            err.to_ascii_lowercase().contains("invalid outfit"),
            "error must name invalid outfit: {err}"
        );

        let stored = svc.card_get(&card.id).unwrap().unwrap();
        assert_eq!(
            stored["data"]["extensions"]["airi"]["outfits"],
            serde_json::json!([{ "id": "orig", "name": "Orig" }]),
            "rejected write must leave stored card untouched"
        );
    }
}
