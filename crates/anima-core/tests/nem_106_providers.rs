// Integration tests for `crates/anima-core/src/providers.rs`.
// Exercises only the public exports: secret stripping, provider resolution,
// primary-instance infix, argv masking, plus `StoredProvider`/`ProviderRepo`
// persistence from `anima-store`.

use anima_core::providers::{
    clean_instance_infix, is_secret_config_key, mask_argv, mask_secret_arg,
    merge_config_preserving_secrets, merge_config_rotating_secrets, resolve_provider,
    resolve_provider_selection, strip_secret_config_keys, ENV_API_KEY, ENV_MODEL, ENV_PROVIDER,
    MCP_SECRET_MASK, PRIMARY_INSTANCE_INFIX,
};
use anima_core::AppCore;
use anima_store::{Database, ProviderKind, StoredProvider};
use tempfile::tempdir;

fn row(id: &str, enabled: bool, config: serde_json::Value) -> StoredProvider {
    StoredProvider {
        id: id.to_string(),
        kind: ProviderKind::OpenAiCompatible,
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

fn temp_db() -> (tempfile::TempDir, Database) {
    let dir = tempdir().expect("tempdir");
    let db = Database::open(&dir.path().join("providers.sqlite")).expect("open db");
    (dir, db)
}

#[test]
fn secret_stripping_on_list_reply_removes_credentials_everywhere() {
    let raw = serde_json::json!({
        "apiKey": "TOP-SECRET",
        "base_url": "https://example.test/v1",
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
    assert!(safe["credentials"].is_null());
    assert_eq!(safe["extra"][0]["maxTokens"], 100);
    assert_eq!(safe["maxTokens"], 500);
    assert_eq!(safe["tokenizer"], "cl100k");
    assert!(is_secret_config_key("apiKey"));
    assert!(is_secret_config_key("auth-header"));
    assert!(is_secret_config_key("secretAccessKey"));
    assert!(!is_secret_config_key("maxTokens"));

    // Patch must never overwrite stored secrets.
    let existing = serde_json::json!({ "api_key": "STORED-SECRET", "maxTokens": 100 })
        .as_object()
        .unwrap()
        .clone();
    let incoming = serde_json::json!({ "apiKey": "CLIENT-SECRET", "maxTokens": 200 })
        .as_object()
        .unwrap()
        .clone();
    let merged = merge_config_preserving_secrets(&existing, &incoming);
    assert_eq!(merged["api_key"], "STORED-SECRET");
    assert_eq!(merged["maxTokens"], 200);

    // Rotation replaces a matching secret by normalized name only.
    let existing = serde_json::json!({ "api_key": "OLD-KEY", "maxTokens": 100 })
        .as_object()
        .unwrap()
        .clone();
    let incoming = serde_json::json!({ "apiKey": "NEW-KEY", "maxTokens": 200 })
        .as_object()
        .unwrap()
        .clone();
    let merged = merge_config_rotating_secrets(&existing, &incoming);
    assert_eq!(merged["api_key"], "NEW-KEY");
    assert!(merged.get("apiKey").is_none());
    assert_eq!(merged["maxTokens"], 200);
}

#[test]
fn primary_provider_selection_env_then_rows_then_active() {
    // Env override wins over stored rows.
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

    // Blank env id falls through to stored rows.
    let env = env_fn(&[(ENV_PROVIDER, "   ")]);
    let r = resolve_provider(env, &rows).unwrap();
    assert_eq!(r.id, "openai");
    assert_eq!(r.model, "stored-model");

    // First enabled row wins; disabled rows skipped.
    let rows = [
        row("disabled-one", false, serde_json::json!({ "model": "x" })),
        row("enabled-one", true, serde_json::json!({ "model": "y" })),
        row("enabled-two", true, serde_json::json!({ "model": "z" })),
    ];
    let r = resolve_provider(empty_env, &rows).unwrap();
    assert_eq!(r.id, "enabled-one");
    assert_eq!(r.model, "y");

    // Active selection takes precedence over env and row order.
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

    // Stale or disabled active selection fails closed.
    let rows = [
        row("chosen", false, serde_json::json!({ "model": "m" })),
        row("fallback", true, serde_json::json!({ "model": "m" })),
    ];
    assert!(resolve_provider_selection(empty_env, &rows, "chosen", "m").is_none());
    assert!(resolve_provider_selection(empty_env, &rows, "gone", "m").is_none());

    // Nothing configured resolves to None.
    assert!(resolve_provider(empty_env, &[]).is_none());
}

#[test]
fn provider_save_delete_round_trip_persists_instances() {
    let (_dir, db) = temp_db();
    let core = AppCore::new(db.clone());
    let repo = core.provider_repo();

    assert!(repo.list().unwrap().is_empty());
    assert!(repo.get("p1").unwrap().is_none());

    let row = StoredProvider {
        id: "p1".to_string(),
        kind: ProviderKind::OpenAiCompatible,
        config: serde_json::json!({ "baseUrl": "http://x" }),
        enabled: true,
        updated_at: 0,
        instance_id: String::new(),
        label: "Primary".to_string(),
        is_primary: true,
    };
    repo.upsert(&row).unwrap();

    let got = repo.get("p1").unwrap().unwrap();
    assert_eq!(got.kind, ProviderKind::OpenAiCompatible);
    assert_eq!(got.config["baseUrl"], "http://x");
    assert!(got.enabled && got.is_primary);
    assert_eq!(got.label, "Primary");
    assert!(got.updated_at > 0);

    // Update in place.
    let mut updated = got.clone();
    updated.enabled = false;
    updated.label = "Renamed".to_string();
    repo.upsert(&updated).unwrap();
    let list = repo.list().unwrap();
    assert_eq!(list.len(), 1);
    assert!(!list[0].enabled);
    assert_eq!(list[0].label, "Renamed");

    // Delete all instances by id.
    assert!(repo.delete("p1").unwrap());
    assert!(repo.list().unwrap().is_empty());
    assert!(repo.get("p1").unwrap().is_none());
    assert!(!repo.delete("p1").unwrap());
}

#[test]
fn missing_and_unknown_instances_return_none_or_false() {
    let (_dir, db) = temp_db();
    let core = AppCore::new(db.clone());
    let repo = core.provider_repo();

    // Unknown id: get returns None, delete returns false.
    assert!(repo.get("nope").unwrap().is_none());
    assert!(!repo.delete("nope").unwrap());

    // Unknown instance: get_instance returns None, delete_instance returns false.
    assert!(repo.get_instance("p1", "inst-a").unwrap().is_none());
    assert!(!repo.delete_instance("p1", "inst-a").unwrap());

    // Upsert two instances, delete only one leaves the other.
    let a = StoredProvider {
        id: "p1".to_string(),
        kind: ProviderKind::OpenAiCompatible,
        config: serde_json::json!({}),
        enabled: true,
        updated_at: 0,
        instance_id: "inst-a".to_string(),
        label: "A".to_string(),
        is_primary: false,
    };
    let b = StoredProvider {
        id: "p1".to_string(),
        kind: ProviderKind::OpenAiCompatible,
        config: serde_json::json!({}),
        enabled: true,
        updated_at: 0,
        instance_id: "inst-b".to_string(),
        label: "B".to_string(),
        is_primary: false,
    };
    repo.upsert(&a).unwrap();
    repo.upsert(&b).unwrap();
    assert_eq!(repo.list().unwrap().len(), 2);

    assert!(repo.delete_instance("p1", "inst-a").unwrap());
    let list = repo.list().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].instance_id, "inst-b");
    assert!(repo.get_instance("p1", "inst-a").unwrap().is_none());
    assert!(!repo.delete_instance("p1", "inst-a").unwrap());
}

#[test]
fn clean_instance_infix_normalizes_dirty_keys() {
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
    assert_eq!(
        masked(&["--token=SECRET"]),
        [format!("--token={MCP_SECRET_MASK}")]
    );
    assert_eq!(masked(&["--token", "SECRET"]), ["--token", MCP_SECRET_MASK]);
    assert_eq!(
        masked(&["--auth SECRET"]),
        [format!("--auth {MCP_SECRET_MASK}")]
    );
    assert_eq!(masked(&["--token=${MY_TOKEN}"]), ["--token=${MY_TOKEN}"]);
    assert_eq!(
        masked(&["--token", "${MY_TOKEN}"]),
        ["--token", "${MY_TOKEN}"]
    );
    assert_eq!(
        masked(&["--port=8080", "--port", "8080", "--verbose", "server.js"]),
        ["--port=8080", "--port", "8080", "--verbose", "server.js"]
    );
    assert_eq!(
        mask_secret_arg("--bearer abc123"),
        format!("--bearer {MCP_SECRET_MASK}")
    );
    assert_eq!(mask_secret_arg("server.js"), "server.js");
}
