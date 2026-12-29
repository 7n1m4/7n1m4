// SPDX-License-Identifier: MIT
//! Live loopback WebSocket integration tests for the provider lifecycle verbs:
//! `providers.save`, `providers.list` (secret stripping), `providers.get_instance`,
//! `providers.delete` (and a deterministic `providers.validate` error case).
//!
//! Spawns the real compiled `anima-daemon` binary via the shared `TestDaemon`
//! harness (isolated private session D-Bus + TempDir, zero host state).

mod common;

use common::{TestDaemon, WsClient};
use serde_json::{json, Value};

const PRIMARY_SECRET: &str = "sk-int111-primary-super-secret-1111";
const SECONDARY_SECRET: &str = "sk-int111-secondary-super-secret-2222";

/// Save a primary `openai` instance pointing at a throwaway loopback URL.
async fn save_primary_openai(client: &mut WsClient) -> Value {
    client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "openai",
                "definitionId": "openai",
                "kind": "open-ai-compatible",
                "baseUrl": "http://127.0.0.1:1/v1",
                "apiKey": PRIMARY_SECRET,
                "model": "gpt-4o-int111",
                "enabled": true,
                "setPrimary": true
            }),
        )
        .await
}

#[tokio::test]
async fn ws_providers_save_and_list_strip_secrets() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let saved = save_primary_openai(&mut client).await;
    assert_eq!(saved["ok"], true);
    assert_eq!(saved["id"], "openai");
    // The save reply must never echo the write-only credential.
    assert!(!saved.to_string().contains(PRIMARY_SECRET), "{saved}");

    // providers.list must never carry the secret on the wire.
    let listed = client.rpc_expect_ok("providers.list", json!({})).await;
    let list_str = listed.to_string();
    assert!(
        !list_str.contains(PRIMARY_SECRET),
        "providers.list leaked apiKey: {list_str}"
    );

    let providers = listed["providers"].as_array().expect("providers array");
    let row = providers
        .iter()
        .find(|p| p["id"] == "openai")
        .expect("saved openai provider missing from providers.list: {listed}");
    assert_eq!(row["kind"], "open-ai-compatible");
    assert_eq!(row["model"], "gpt-4o-int111");
    assert_eq!(row["baseUrl"], "http://127.0.0.1:1/v1");
    assert_eq!(row["enabled"], true);
    assert_eq!(row["isPrimary"], true);
    // `config` must be present but free of secret-shaped keys.
    assert!(
        row.get("config").is_some(),
        "row.config must be present: {row}"
    );
    assert!(
        !row.to_string().contains(PRIMARY_SECRET),
        "row.config leaked apiKey: {row}"
    );

    client.close().await;
}

#[tokio::test]
async fn ws_providers_get_instance_secret_free_and_unknown_errors() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    save_primary_openai(&mut client).await;

    // Full instance info, secret-free.
    let inst = client
        .rpc_expect_ok(
            "providers.get_instance",
            json!({ "providerId": "openai", "instanceId": "" }),
        )
        .await;
    assert_eq!(inst["id"], "openai");
    assert_eq!(inst["kind"], "open-ai-compatible");
    assert_eq!(inst["instanceId"], "");
    assert_eq!(inst["enabled"], true);
    assert_eq!(inst["isPrimary"], true);
    assert!(!inst.to_string().contains(PRIMARY_SECRET), "{inst}");

    // Single composite key form also works: `providerId:instanceId`.
    let inst_composite = client
        .rpc_expect_ok(
            "providers.get_instance",
            json!({ "providerId": "openai:*" }),
        )
        .await;
    assert_eq!(inst_composite["id"], "openai");
    for malformed in ["openai:", "openai:openai:*"] {
        client
            .rpc_expect_err(
                "providers.get_instance",
                json!({ "providerId": malformed }),
                "rpc_handler_error",
            )
            .await;
    }

    // Unknown provider fails with a typed handler error, never a leak.
    client
        .rpc_expect_err(
            "providers.get_instance",
            json!({ "providerId": "does-not-exist-int111", "instanceId": "" }),
            "rpc_handler_error",
        )
        .await;

    client.close().await;
}

#[tokio::test]
async fn ws_providers_delete_idempotent_and_empties_projection() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    save_primary_openai(&mut client).await;

    let deleted = client
        .rpc_expect_ok("providers.delete", json!({ "id": "openai" }))
        .await;
    assert_eq!(deleted["deleted"], true);

    // Deleting again is idempotent: no row left to remove.
    let deleted_again = client
        .rpc_expect_ok("providers.delete", json!({ "id": "openai" }))
        .await;
    assert_eq!(deleted_again["deleted"], false);

    // The provider must disappear from the projection entirely.
    let final_list = client.rpc_expect_ok("providers.list", json!({})).await;
    assert!(
        final_list["providers"]
            .as_array()
            .expect("providers array")
            .iter()
            .all(|p| p["id"] != "openai"),
        "deleted provider must disappear from the projection: {final_list}"
    );
    assert!(
        !final_list.to_string().contains(PRIMARY_SECRET),
        "secret must not survive deletion: {final_list}"
    );

    client.close().await;
}

#[tokio::test]
async fn ws_providers_partial_patch_preserves_state_and_secret() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    save_primary_openai(&mut client).await;

    // Partial PATCH: only `model` changes; `baseUrl`, `enabled` and the stored
    // credential must survive. Omitting `kind` reuses the stored kind.
    client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "openai",
                "model": "gpt-4o-int111-v2",
            }),
        )
        .await;

    let listed = client.rpc_expect_ok("providers.list", json!({})).await;
    let row = listed["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .find(|p| p["id"] == "openai")
        .expect("provider must still be listed after a partial patch");
    assert_eq!(row["model"], "gpt-4o-int111-v2");
    assert_eq!(row["baseUrl"], "http://127.0.0.1:1/v1");
    assert_eq!(row["enabled"], true);
    assert_eq!(row["kind"], "open-ai-compatible");
    assert!(!listed.to_string().contains(PRIMARY_SECRET), "{listed}");

    // A credential-only PATCH without `rotateSecrets: true` must neither leak
    // the new key on the wire nor clobber non-secret fields.
    client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "openai",
                "apiKey": "sk-int111-client-injection-attempt",
                "enabled": false,
            }),
        )
        .await;

    let listed_after = client.rpc_expect_ok("providers.list", json!({})).await;
    assert!(
        !listed_after
            .to_string()
            .contains("sk-int111-client-injection-attempt"),
        "an unrotated client key leaked onto the wire: {listed_after}"
    );
    let row_after = listed_after["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .find(|p| p["id"] == "openai")
        .expect("provider must still be listed");
    assert_eq!(
        row_after["model"], "gpt-4o-int111-v2",
        "a credential-only PATCH must not drop non-secret fields"
    );
    assert_eq!(row_after["enabled"], false);

    client.close().await;
}

#[tokio::test]
async fn ws_providers_multiple_instances_and_per_instance_get_delete() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    save_primary_openai(&mut client).await;

    // Named secondary instance sharing the same `id` family is not possible
    // (id is the family key), so save a distinct provider id as the secondary.
    let save_secondary = client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "openai-compatible",
                "definitionId": "openai-compatible",
                "kind": "open-ai-compatible",
                "instanceId": "secondary",
                "label": "Secondary Mock",
                "baseUrl": "http://127.0.0.1:2/v1",
                "apiKey": SECONDARY_SECRET,
                "model": "mock-mini",
                "enabled": true,
            }),
        )
        .await;
    assert_eq!(save_secondary["ok"], true);

    let listed = client.rpc_expect_ok("providers.list", json!({})).await;
    let providers = listed["providers"].as_array().expect("providers array");
    assert_eq!(providers.len(), 2);
    assert!(
        providers.iter().any(|p| p["id"] == "openai"),
        "primary missing from list: {listed}"
    );
    assert!(
        providers.iter().any(|p| p["id"] == "openai-compatible"),
        "secondary missing from list: {listed}"
    );
    assert!(!listed.to_string().contains(PRIMARY_SECRET), "{listed}");
    assert!(!listed.to_string().contains(SECONDARY_SECRET), "{listed}");

    // Per-instance get_instance.
    let primary_inst = client
        .rpc_expect_ok(
            "providers.get_instance",
            json!({ "providerId": "openai", "instanceId": "" }),
        )
        .await;
    assert_eq!(primary_inst["id"], "openai");
    assert_eq!(primary_inst["instanceId"], "");

    let sec_inst = client
        .rpc_expect_ok(
            "providers.get_instance",
            json!({ "providerId": "openai-compatible", "instanceId": "secondary" }),
        )
        .await;
    assert_eq!(sec_inst["id"], "openai-compatible");
    assert_eq!(sec_inst["instanceId"], "secondary");
    assert_eq!(sec_inst["label"], "Secondary Mock");
    assert!(!sec_inst.to_string().contains(SECONDARY_SECRET));

    // Delete only the named secondary instance; the primary survives.
    let deleted_sec = client
        .rpc_expect_ok(
            "providers.delete",
            json!({ "id": "openai-compatible", "instanceId": "secondary" }),
        )
        .await;
    assert_eq!(deleted_sec["deleted"], true);

    let after = client.rpc_expect_ok("providers.list", json!({})).await;
    let remaining: Vec<&str> = after["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .filter_map(|p| p["id"].as_str())
        .collect();
    assert_eq!(remaining, vec!["openai"]);
    assert!(!after.to_string().contains(SECONDARY_SECRET), "{after}");

    client.close().await;
}

#[tokio::test]
async fn ws_providers_validate_unknown_definition_errors_deterministically() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    // An unknown definition must fail before any network probe is issued.
    client
        .rpc_expect_err(
            "providers.validate",
            json!({ "definitionId": "nonexistent-provider-int111-xyz" }),
            "rpc_handler_error",
        )
        .await;

    client.close().await;
}

#[tokio::test]
async fn ws_providers_list_empty_on_fresh_daemon() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let listed = client.rpc_expect_ok("providers.list", json!({})).await;
    let providers = listed["providers"].as_array().expect("providers array");
    assert!(
        providers.is_empty(),
        "fresh daemon must list no providers: {listed}"
    );

    client.close().await;
}
