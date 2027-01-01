// SPDX-License-Identifier: MIT
//! Deterministic SQLite-backed integration tests for the anima-core
//! provider-service surface: save/list secret stripping, primary selection,
//! validation-style credential presence detection, and delete.
//!
//! Every case runs against a fresh temp-dir SQLite database through the
//! public `anima_core` exports (`AppCore`/`ProviderRepo` plus the
//! `providers` module) and `anima_store` row types. The "validation cache"
//! leg mirrors the daemon's presence-only credential check (the shape of
//! `has_credential`): it records *whether* a stored config carries a usable
//! credential, never the credential itself.

use anima_core::providers::{
    clean_instance_infix, is_secret_config_key, is_secret_key, merge_config_preserving_secrets,
    merge_config_rotating_secrets, resolve_provider, resolve_provider_selection,
    strip_secret_config_keys, PRIMARY_INSTANCE_INFIX,
};
use anima_core::AppCore;
use anima_store::{Database, ProviderKind, StoredProvider};
use tempfile::tempdir;

/// Deterministic wall-clock stub so row ordering assertions never race the
/// real clock: `updated_at` values are exactly the sequence numbers.
const TS_BASE: i64 = 1_700_000_000_000;

fn row(
    id: &str,
    instance_id: &str,
    enabled: bool,
    is_primary: bool,
    label: &str,
    config: serde_json::Value,
    updated_at: i64,
) -> StoredProvider {
    StoredProvider {
        id: id.to_string(),
        kind: ProviderKind::OpenAiCompatible,
        config,
        enabled,
        updated_at,
        instance_id: instance_id.to_string(),
        label: label.to_string(),
        is_primary,
    }
}

fn temp_db() -> (tempfile::TempDir, Database) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join("providers.sqlite")).expect("open db");
    (dir, db)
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

/// Presence-only credential check: the validation-cache analogue. Mirrors
/// the daemon `has_credential` policy — a secret-shaped key (normalized
/// name containing one of the credential words) whose value is a non-null
/// JSON value — and returns only a boolean, never the credential itself.
fn config_has_credential(config: &serde_json::Map<String, serde_json::Value>) -> bool {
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
    config.iter().any(|(key, value)| {
        secret_shaped(key) && value.as_str().is_some_and(|s| !s.trim().is_empty())
    })
}

fn credential_present(config: &StoredProvider) -> bool {
    match &config.config {
        serde_json::Value::Object(map) => config_has_credential(map),
        _ => false,
    }
}

fn assert_no_secret(text: &str, secrets: &[&str]) {
    for secret in secrets {
        assert!(!text.contains(secret), "secret {secret} leaked into {text}");
    }
}

#[test]
fn save_persists_config_and_strips_secrets_only_on_the_wire_projection() {
    let (_dir, db) = temp_db();
    let repo = anima_store::ProviderRepo::new(db.clone());

    let stored = row(
        "openai",
        "",
        true,
        true,
        "Production",
        serde_json::json!({
            "api_key": "STORED-TOP-SECRET",
            "model": "gpt-test",
            "base_url": "https://stored.example/v1",
            "headers": { "auth_header": "STORED-NESTED-SECRET", "region": "us-east" },
            "maxTokens": 512,
        }),
        TS_BASE,
    );
    repo.upsert(&stored).unwrap();

    // Stored rows keep credentials intact (the daemon owns them).
    let got = repo.get("openai").unwrap().expect("row saved");
    assert_eq!(got.config["api_key"], "STORED-TOP-SECRET");
    assert_eq!(got.config["headers"]["auth_header"], "STORED-NESTED-SECRET");
    assert_eq!(got.config["base_url"], "https://stored.example/v1");
    assert_eq!(got.config["maxTokens"], 512);

    // The wire projection strips every secret-shaped key, recursively, and
    // keeps only non-secret metadata.
    let stripped = strip_secret_config_keys(&got.config);
    let text = stripped.to_string();
    assert_no_secret(&text, &["STORED-TOP-SECRET", "STORED-NESTED-SECRET"]);
    assert_eq!(stripped["model"], "gpt-test");
    assert_eq!(stripped["base_url"], "https://stored.example/v1");
    assert_eq!(stripped["maxTokens"], 512);
    assert_eq!(stripped["headers"]["region"], "us-east");
    assert!(stripped.get("api_key").is_none());
    assert!(stripped["headers"].get("auth_header").is_none());

    // List projects the same stripped shape; ordering is deterministic via
    // the explicit updated_at.
    let list = repo.list().unwrap();
    assert_eq!(list.len(), 1);
    let projected = strip_secret_config_keys(&list[0].config);
    assert_no_secret(
        &projected.to_string(),
        &["STORED-TOP-SECRET", "STORED-NESTED-SECRET"],
    );
    assert_eq!(projected["model"], "gpt-test");
}

#[test]
fn secret_shaped_key_policy_recognizes_every_exposed_shape() {
    for key in [
        "apiKey",
        "api_key",
        "auth-header",
        "authorization",
        "accessToken",
        "secretAccessKey",
        "password",
        "credential",
        "bearerToken",
    ] {
        assert!(is_secret_config_key(key), "{key} must be secret-shaped");
    }
    for key in [
        "maxTokens",
        "base_url",
        "model",
        "region",
        "tokenizer",
        "top_p",
    ] {
        assert!(
            !is_secret_config_key(key),
            "{key} must not be secret-shaped"
        );
    }
    // Storage-key half of the backup/sync policy.
    assert!(is_secret_key("local:providers/openai"));
    assert!(is_secret_key("settings/credentials/openai"));
    assert!(is_secret_key("settings/mcp/config"));
    assert!(!is_secret_key("settings/chat/pacing"));

    // Recursive strip drops nested credential objects and array items too.
    let raw = serde_json::json!({
        "api_key": "TOP",
        "nested": { "access_token": "MID", "keep": 1 },
        "items": [ { "auth_header": "LOW", "port": 80 } ],
    });
    let safe = strip_secret_config_keys(&raw);
    assert_no_secret(&safe.to_string(), &["TOP", "MID", "LOW"]);
    assert_eq!(safe["nested"]["keep"], 1);
    assert_eq!(safe["items"][0]["port"], 80);
    assert!(safe["nested"].get("access_token").is_none());
    assert!(safe["items"][0].get("auth_header").is_none());
}

#[test]
fn save_patch_preserves_managed_credentials_but_explicit_rotation_replaces() {
    let (_dir, db) = temp_db();
    let repo = anima_store::ProviderRepo::new(db.clone());

    let existing = row(
        "anthropic",
        "",
        true,
        false,
        "",
        serde_json::json!({ "api_key": "OLD-KEY", "maxTokens": 100 }),
        TS_BASE,
    );
    repo.upsert(&existing).unwrap();
    let stored = repo.get("anthropic").unwrap().unwrap();
    let stored_map = stored.config.as_object().unwrap().clone();

    // A plain patch echoing a secret key can never overwrite the stored
    // credential: the incoming secret value is discarded (the stored value
    // wins), while non-secret fields apply.
    let incoming = serde_json::json!({ "apiKey": "CLIENT-SECRET", "maxTokens": 200 })
        .as_object()
        .unwrap()
        .clone();
    let merged = merge_config_preserving_secrets(&stored_map, &incoming);
    assert_eq!(merged["api_key"], "OLD-KEY");
    assert_eq!(merged["maxTokens"], 200);
    // The incoming spelling never becomes the credential-bearing field;
    // the stored snake_case key is the only one holding a value.
    assert!(merged.get("apiKey").is_none() || merged["apiKey"] != merged["api_key"]);

    // Persist the merge; the stored credential survives unchanged.
    let mut patched = stored.clone();
    patched.config = merged;
    repo.upsert(&patched).unwrap();
    let after_patch = repo.get("anthropic").unwrap().unwrap();
    assert_eq!(after_patch.config["api_key"], "OLD-KEY");
    assert_eq!(after_patch.config["maxTokens"], 200);

    // Explicit rotation replaces the stored credential (normalized-name
    // match across camelCase/snake_case) and never duplicates the field.
    let rotated_map = after_patch.config.as_object().unwrap().clone();
    let rotation = serde_json::json!({ "apiKey": "NEW-KEY", "maxTokens": 300 })
        .as_object()
        .unwrap()
        .clone();
    let merged = merge_config_rotating_secrets(&rotated_map, &rotation);
    assert_eq!(merged["api_key"], "NEW-KEY");
    assert!(merged.get("apiKey").is_none());
    assert_eq!(merged["maxTokens"], 300);

    let mut rotated = after_patch;
    rotated.config = merged;
    repo.upsert(&rotated).unwrap();
    let after_rotation = repo.get("anthropic").unwrap().unwrap();
    assert_eq!(after_rotation.config["api_key"], "NEW-KEY");
    // The stale credential is gone from the stored row.
    assert_no_secret(&after_rotation.config.to_string(), &["OLD-KEY"]);
}

#[test]
fn primary_instance_selection_is_deterministic_across_list_and_get() {
    let (_dir, db) = temp_db();
    let repo = anima_store::ProviderRepo::new(db.clone());

    // Three instances of one provider, newest last; none primary yet.
    repo.upsert(&row(
        "shared",
        "",
        true,
        false,
        "Legacy",
        serde_json::json!({"model": "legacy"}),
        TS_BASE,
    ))
    .unwrap();
    repo.upsert(&row(
        "shared",
        "work",
        true,
        false,
        "Work",
        serde_json::json!({"model": "work"}),
        TS_BASE + 1,
    ))
    .unwrap();
    repo.upsert(&row(
        "shared",
        "staging",
        true,
        false,
        "Staging",
        serde_json::json!({"model": "staging"}),
        TS_BASE + 2,
    ))
    .unwrap();

    // No primary: get prefers the default "" instance, then newest.
    let first = repo.get("shared").unwrap().expect("get");
    assert_eq!(first.instance_id, "");

    // Marking an instance primary demotes all others for that id.
    repo.set_primary("shared", "work").unwrap();
    let got = repo.get("shared").unwrap().expect("get after primary");
    assert_eq!(got.instance_id, "work");
    assert!(got.is_primary);

    let list = repo.list().unwrap();
    assert_eq!(list.len(), 3);
    let primaries: Vec<_> = list.iter().filter(|p| p.is_primary).collect();
    assert_eq!(primaries.len(), 1, "exactly one primary per provider id");
    assert_eq!(primaries[0].instance_id, "work");

    // Re-pointing primary moves the flag and leaves the old row demoted.
    repo.set_primary("shared", "staging").unwrap();
    assert!(repo.get("shared").unwrap().unwrap().is_primary);
    assert_eq!(repo.get("shared").unwrap().unwrap().instance_id, "staging");
    assert!(
        !repo
            .get_instance("shared", "work")
            .unwrap()
            .unwrap()
            .is_primary
    );

    // A different provider id keeps its own primary row.
    repo.upsert(&row(
        "other",
        "",
        true,
        true,
        "Other",
        serde_json::json!({}),
        TS_BASE + 3,
    ))
    .unwrap();
    let others: Vec<_> = repo
        .list()
        .unwrap()
        .into_iter()
        .filter(|p| p.id == "other")
        .collect();
    assert!(others.iter().all(|p| p.is_primary));
    assert!(repo.get("shared").unwrap().unwrap().is_primary);
}

#[test]
fn resolve_provider_from_stored_rows_prefers_active_then_env_then_order() {
    let (_dir, db) = temp_db();
    let repo = anima_store::ProviderRepo::new(db.clone());

    repo.upsert(&row(
        "alpha",
        "",
        false,
        false,
        "",
        serde_json::json!({"model": "a"}),
        TS_BASE,
    ))
    .unwrap();
    repo.upsert(&row(
        "beta",
        "",
        true,
        false,
        "",
        serde_json::json!({"api_key": "sk-beta", "model": "b", "base_url": "https://beta.example"}),
        TS_BASE + 1,
    ))
    .unwrap();
    repo.upsert(&row(
        "gamma",
        "",
        true,
        false,
        "",
        serde_json::json!({"model": "g"}),
        TS_BASE + 2,
    ))
    .unwrap();

    // Deterministic ordering: newest first, so the first enabled row is gamma.
    let rows = repo.list().unwrap();
    let r = resolve_provider(empty_env, &rows).unwrap();
    assert_eq!(r.id, "gamma");
    assert_eq!(r.model, "g");
    assert!(r.config.api_key.is_none());

    // Active selection wins over env and row order; credentials stay with
    // the stored row, the model is overridden.
    let env = env_fn(&[
        (anima_core::providers::ENV_PROVIDER, "beta"),
        (anima_core::providers::ENV_API_KEY, "sk-env"),
        (anima_core::providers::ENV_MODEL, "env-model"),
    ]);
    let r = resolve_provider_selection(&env, &rows, "beta", "picked-model").unwrap();
    assert_eq!(r.id, "beta");
    assert_eq!(r.model, "picked-model");
    assert_eq!(r.config.api_key.as_deref(), Some("sk-beta"));
    assert_eq!(r.config.base_url.as_deref(), Some("https://beta.example"));

    // Blank active id defers to env.
    let r = resolve_provider_selection(empty_env, &rows, "", "").unwrap();
    assert_eq!(r.id, "gamma");

    // Stale or disabled active selection fails closed.
    assert!(resolve_provider_selection(empty_env, &rows, "alpha", "").is_none());
    assert!(resolve_provider_selection(empty_env, &rows, "ghost", "").is_none());

    // Env-only override applies when no active row exists.
    let r = resolve_provider(env, &rows).unwrap();
    assert_eq!(r.id, "beta");
    assert_eq!(r.model, "env-model");
    assert_eq!(r.config.api_key.as_deref(), Some("sk-env"));

    // An enabled row always resolves; deleting every row makes it none.
    let r = resolve_provider(empty_env, &repo.list().unwrap()).unwrap();
    assert_eq!(r.id, "gamma");
    assert!(repo.delete("alpha").unwrap());
    assert!(repo.delete("beta").unwrap());
    assert!(repo.delete("gamma").unwrap());
    assert!(resolve_provider(empty_env, &repo.list().unwrap()).is_none());
}

#[test]
fn validation_cache_style_presence_check_survives_reopen_without_storing_values() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("validation-cache.sqlite");

    // No cached state before anything is saved.
    {
        let db = Database::open(&path).expect("open");
        let repo = anima_store::ProviderRepo::new(db);
        assert!(repo.list().unwrap().is_empty());
    }

    // Save three rows with differing credential shapes; record the
    // presence-only verdicts (the cache) — never the values.
    let cache: Vec<(String, bool)> = {
        let db = Database::open(&path).expect("open");
        let repo = anima_store::ProviderRepo::new(db);
        let cases = [
            (
                "openai",
                serde_json::json!({"api_key": "sk-live-1", "model": "m"}),
            ),
            ("gemini", serde_json::json!({"model": "m", "maxTokens": 8})),
            (
                "bedrock",
                serde_json::json!({"aws_access_token": "tok", "region": "us"}),
            ),
        ];
        let mut cache = Vec::new();
        for (id, config) in cases {
            repo.upsert(&row(id, "", true, false, "", config, TS_BASE))
                .unwrap();
            let stored = repo.get(id).unwrap().unwrap();
            cache.push((id.to_string(), credential_present(&stored)));
        }
        cache
    };
    assert_eq!(
        cache,
        vec![
            ("openai".to_string(), true),
            ("gemini".to_string(), false),
            ("bedrock".to_string(), true),
        ]
    );

    // Reopen: cached verdicts replay deterministically from the stored
    // rows alone, and the credential values are still retrievable by the
    // owner but absent from the stripped projection.
    let db = Database::open(&path).expect("reopen");
    let repo = anima_store::ProviderRepo::new(db.clone());
    let rows = repo.list().unwrap();
    assert_eq!(rows.len(), 3);
    let mut replayed = Vec::new();
    for stored in &rows {
        replayed.push((stored.id.clone(), credential_present(stored)));
        let projected = strip_secret_config_keys(&stored.config).to_string();
        assert_no_secret(&projected, &["sk-live-1", "tok"]);
    }
    replayed.sort();
    let mut expected = cache.clone();
    expected.sort();
    assert_eq!(replayed, expected);

    // Core aggregate sees the same rows through its own repo handle.
    let core = AppCore::new(db);
    let core_rows = core.provider_repo().list().unwrap();
    assert_eq!(core_rows.len(), 3);
}

#[test]
fn delete_removes_instances_and_never_touches_other_providers() {
    let (_dir, db) = temp_db();
    let repo = anima_store::ProviderRepo::new(db.clone());

    repo.upsert(&row(
        "doomed",
        "",
        true,
        true,
        "A",
        serde_json::json!({"api_key": "k1"}),
        TS_BASE,
    ))
    .unwrap();
    repo.upsert(&row(
        "doomed",
        "extra",
        true,
        false,
        "B",
        serde_json::json!({"api_key": "k2"}),
        TS_BASE + 1,
    ))
    .unwrap();
    repo.upsert(&row(
        "keeper",
        "",
        true,
        false,
        "C",
        serde_json::json!({"api_key": "k3"}),
        TS_BASE + 2,
    ))
    .unwrap();

    // One instance delete leaves siblings and other providers alone.
    assert!(repo.delete_instance("doomed", "extra").unwrap());
    assert!(repo.get_instance("doomed", "extra").unwrap().is_none());
    assert_eq!(repo.list().unwrap().len(), 2);
    assert!(repo.get("doomed").unwrap().is_some());
    assert!(repo.get("keeper").unwrap().is_some());

    // Deleting by id removes every remaining instance of that provider.
    assert!(repo.delete("doomed").unwrap());
    assert!(repo.get("doomed").unwrap().is_none());
    assert!(repo.get_instance("doomed", "").unwrap().is_none());
    let list = repo.list().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "keeper");

    // Idempotence: second deletes report false and change nothing.
    assert!(!repo.delete("doomed").unwrap());
    assert!(!repo.delete_instance("doomed", "extra").unwrap());
    assert!(!repo.delete("nope").unwrap());
    assert_eq!(repo.list().unwrap().len(), 1);

    // Deleting the last row leaves an empty, still-queryable store.
    assert!(repo.delete("keeper").unwrap());
    assert!(repo.list().unwrap().is_empty());
}

#[test]
fn dirty_instance_keys_normalize_to_the_primary_infix() {
    // Wire-level instance keys may carry the provider prefix, be empty, or
    // be the primary infix; all must address the same secret-bearing row.
    assert_eq!(clean_instance_infix("openai", None), PRIMARY_INSTANCE_INFIX);
    assert_eq!(
        clean_instance_infix("openai", Some("")),
        PRIMARY_INSTANCE_INFIX
    );
    assert_eq!(
        clean_instance_infix("openai", Some("*")),
        PRIMARY_INSTANCE_INFIX
    );
    assert_eq!(clean_instance_infix("openai", Some("openai:work")), "work");
    assert_eq!(
        clean_instance_infix("openai", Some("openai:openai:deep")),
        "deep"
    );
    assert_eq!(clean_instance_infix("openai", Some("work")), "work");

    // The normalized key addresses the stored instance row.
    let (_dir, db) = temp_db();
    let repo = anima_store::ProviderRepo::new(db.clone());
    repo.upsert(&row(
        "openai",
        "work",
        true,
        false,
        "",
        serde_json::json!({}),
        TS_BASE,
    ))
    .unwrap();
    let key = clean_instance_infix("openai", Some("openai:work"));
    let got = repo
        .get_instance("openai", &key)
        .unwrap()
        .expect("normalized key resolves");
    assert_eq!(got.instance_id, "work");
    // The primary infix does not match a named-instance row.
    assert!(repo
        .get_instance("openai", &clean_instance_infix("openai", None))
        .unwrap()
        .is_none());
}
