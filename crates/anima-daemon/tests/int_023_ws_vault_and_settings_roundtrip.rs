// SPDX-License-Identifier: MIT
//! Deterministic live-daemon WebSocket integration coverage for the settings
//! partial-merge contract and the vault archive collect → inspect → apply
//! roundtrip (cards / chats / memory / settings) with provider-secret and
//! secret-setting exclusion.
//!
//! Every test spawns an isolated `anima-daemon` binary in its own tempdir
//! (see `common::TestDaemon`), so assertions never depend on host state and
//! the same archive can be applied onto a second, independent daemon process.

mod common;

use std::time::Duration;

use base64::Engine as _;
use common::TestDaemon;
use serde_json::{json, Value};

const MERGE_TIMEOUT: Duration = Duration::from_secs(5);

fn card_document(name: &str, description: &str) -> Value {
    json!({
        "spec": "chara_card_v2",
        "spec_version": "2.0",
        "data": {
            "name": name,
            "description": description,
            "extensions": { "airi": { "version": "1", "outfits": [] } }
        }
    })
}

/// Two-message session snapshot in the JSONL shape `sessions.import` accepts.
fn session_jsonl(session_id: &str, title: &str) -> String {
    let header = json!({
        "type": "session",
        "session": {
            "id": session_id,
            "title": title,
            "created_at": 1_700_000_000_000i64,
            "updated_at": 1_700_000_020_000i64,
            "metadata": { "characterId": "char-int023", "universeId": "univ-int023" }
        }
    });
    let first = json!({
        "type": "message",
        "message": {
            "id": "int023-m1",
            "session_id": session_id,
            "role": "user",
            "content": "Plan a quiet stargazing trip.",
            "created_at": 1_700_000_010_000i64,
            "metadata": {}
        }
    });
    let second = json!({
        "type": "message",
        "message": {
            "id": "int023-m2",
            "session_id": session_id,
            "role": "assistant",
            "content": "Bring a thermos and a blanket.",
            "created_at": 1_700_000_020_000i64,
            "metadata": {}
        }
    });
    format!("{header}\n{first}\n{second}\n")
}

fn parsed_section(reply: &Value) -> Value {
    let raw = reply["settings"]
        .as_str()
        .unwrap_or_else(|| panic!("settings.get must carry a string payload: {reply}"));
    serde_json::from_str(raw).unwrap_or_else(|e| panic!("settings payload is not JSON: {e}"))
}

#[tokio::test]
async fn settings_partial_merge_preserves_siblings_and_emits_changed() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;
    client.subscribe(&["settings.changed"]).await;

    // Seed a fully-populated section through one write.
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "general",
                "settings": {
                    "language": "ja",
                    "disableTransitions": false,
                    "autostart": false,
                    "remoteSyncEnabled": true
                }
            }),
        )
        .await;
    let seeded = client
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("general"),
            MERGE_TIMEOUT,
        )
        .await;
    assert_eq!(seeded["topic"], "settings.changed");

    // PATCH only `autostart`: every sibling must survive untouched.
    client
        .rpc_expect_ok(
            "settings.set",
            json!({ "section": "general", "settings": { "autostart": true } }),
        )
        .await;
    let changed = client
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("general"),
            MERGE_TIMEOUT,
        )
        .await;
    assert_eq!(changed["topic"], "settings.changed");
    assert_eq!(changed["data"]["section"], "general");
    assert!(
        changed["data"].get("settings").is_none(),
        "settings.changed carries only the section, never values: {changed}"
    );

    let after = parsed_section(
        &client
            .rpc_expect_ok("settings.get", json!({ "section": "general" }))
            .await,
    );
    assert_eq!(after["language"], "ja");
    assert_eq!(after["disableTransitions"], false);
    assert_eq!(after["remoteSyncEnabled"], true);
    assert_eq!(after["autostart"], true);

    // An undeclared key that exists only in the PATCH never reaches storage.
    client
        .rpc_expect_ok(
            "settings.set",
            json!({ "section": "general", "settings": { "int023FutureField": "leak" } }),
        )
        .await;
    let _ = client
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("general"),
            MERGE_TIMEOUT,
        )
        .await;
    let after_unknown = parsed_section(
        &client
            .rpc_expect_ok("settings.get", json!({ "section": "general" }))
            .await,
    );
    assert!(
        after_unknown.get("int023FutureField").is_none(),
        "unknown PATCH key must not persist: {after_unknown}"
    );

    // A `null` for a declared field is a delete; it must not resurrect the old value.
    client
        .rpc_expect_ok(
            "settings.set",
            json!({ "section": "general", "settings": { "language": null } }),
        )
        .await;
    let _ = client
        .next_event_matching(
            "settings.changed",
            |ev| ev["data"]["section"].as_str() == Some("general"),
            MERGE_TIMEOUT,
        )
        .await;
    let after_delete = parsed_section(
        &client
            .rpc_expect_ok("settings.get", json!({ "section": "general" }))
            .await,
    );
    assert_ne!(
        after_delete["language"].as_str().unwrap_or(""),
        "ja",
        "nulling `language` must not keep the old value: {after_delete}"
    );

    // An unregistered section fails closed instead of echoing a raw blob.
    client
        .rpc_expect_err(
            "settings.get",
            json!({ "section": "int023-not-a-section" }),
            "rpc_handler_error",
        )
        .await;

    client.close().await;
}

#[tokio::test]
async fn providers_save_never_echoes_secrets_and_partial_patch_preserves_state() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let stored_key = "int023-provider-super-secret-key";
    let nested_key = "int023-nested-access-token";

    let saved = client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "int023-provider",
                "kind": "open-ai-compatible",
                "model": "gpt-int023",
                "baseUrl": "https://int023.example/v1",
                "apiKey": stored_key,
                "enabled": true
            }),
        )
        .await;
    assert_eq!(saved["ok"], true);
    assert_eq!(saved["id"], "int023-provider");
    assert!(
        !saved.to_string().contains(stored_key),
        "providers.save must not echo the api key: {saved}"
    );

    // Nested (extraJson) credentials are redacted too, while non-secret
    // sibling fields stay visible.
    client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "int023-nested",
                "kind": "open-ai-compatible",
                "model": "gpt-int023-nested",
                "extraJson": {
                    "accessToken": nested_key,
                    "note": "visible-metadata"
                },
                "enabled": true
            }),
        )
        .await;

    let listed = client.rpc_expect_ok("providers.list", json!({})).await;
    assert!(!listed.to_string().contains(stored_key), "{listed}");
    assert!(!listed.to_string().contains(nested_key), "{listed}");

    let row = listed["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .find(|p| p["id"] == "int023-provider")
        .expect("saved provider must be listed");
    assert_eq!(row["model"], "gpt-int023");
    assert_eq!(row["baseUrl"], "https://int023.example/v1");
    assert_eq!(row["enabled"], true);
    assert!(
        row.get("config").and_then(|c| c.get("apiKey")).is_none(),
        "ProviderInfo.config must not carry apiKey: {row}"
    );

    let nested_row = listed["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .find(|p| p["id"] == "int023-nested")
        .expect("nested provider must be listed");
    assert_eq!(nested_row["model"], "gpt-int023-nested");
    assert_eq!(
        nested_row["config"]["extra_json"]["note"], "visible-metadata",
        "non-secret extra_json siblings must survive redaction: {nested_row}"
    );

    // Partial PATCH (model only) must not drop the stored credential, the base
    // URL or the enabled flag.
    client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "int023-provider",
                "kind": "open-ai-compatible",
                "model": "gpt-int023-v2"
            }),
        )
        .await;
    let listed_after = client.rpc_expect_ok("providers.list", json!({})).await;
    let row_after = listed_after["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .find(|p| p["id"] == "int023-provider")
        .expect("provider must still be listed after a partial patch");
    assert_eq!(row_after["model"], "gpt-int023-v2");
    assert_eq!(row_after["baseUrl"], "https://int023.example/v1");
    assert_eq!(row_after["enabled"], true);
    assert!(
        !listed_after.to_string().contains(stored_key),
        "{listed_after}"
    );

    // A client-sent apiKey without the rotation opt-in must not appear on the
    // wire, and must not clobber the patched model either.
    client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "int023-provider",
                "kind": "open-ai-compatible",
                "apiKey": "int023-client-injection-attempt",
                "enabled": false
            }),
        )
        .await;
    let listed_inert = client.rpc_expect_ok("providers.list", json!({})).await;
    assert!(
        !listed_inert
            .to_string()
            .contains("int023-client-injection-attempt"),
        "an unrotated client key leaked onto the wire: {listed_inert}"
    );
    let row_inert = listed_inert["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .find(|p| p["id"] == "int023-provider")
        .expect("provider must still be listed");
    assert_eq!(
        row_inert["model"], "gpt-int023-v2",
        "a credential-only PATCH must not drop non-secret fields"
    );

    // Delete is idempotent and empties the projection.
    let deleted = client
        .rpc_expect_ok("providers.delete", json!({ "id": "int023-provider" }))
        .await;
    assert_eq!(deleted["deleted"], true);
    let deleted_again = client
        .rpc_expect_ok("providers.delete", json!({ "id": "int023-provider" }))
        .await;
    assert_eq!(deleted_again["deleted"], false);
    let final_list = client.rpc_expect_ok("providers.list", json!({})).await;
    assert!(
        final_list["providers"]
            .as_array()
            .expect("providers array")
            .iter()
            .all(|p| p["id"] != "int023-provider"),
        "deleted provider must disappear from the projection: {final_list}"
    );

    client.close().await;
}

#[tokio::test]
async fn vault_archive_roundtrip_restores_cards_sessions_memory_and_settings() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    // Seed the vault: a card, an imported session with two messages, a journal
    // entry and one non-secret settings row.
    let card = client
        .rpc_expect_ok(
            "cards.create",
            json!({
                "name": "Int023 Hana",
                "document": card_document("Int023 Hana", "roundtrip fixture")
            }),
        )
        .await;
    let card_id = card["id"].as_str().expect("card id").to_string();

    let session_id = "int023-session-roundtrip";
    client
        .rpc_expect_ok(
            "sessions.import",
            json!({ "jsonl": session_jsonl(session_id, "Int023 Imported") }),
        )
        .await;

    client
        .rpc_expect_ok(
            "journal.append",
            json!({ "content": "Int023 vault roundtrip note", "kind": "note" }),
        )
        .await;

    // A daily summary too, so the memory domain carries a summaries row.
    client
        .rpc_expect_ok(
            "stmm.upsert",
            json!({
                "blocks": [{
                    "id": "int023-summary-1",
                    "day": "2026-12-15",
                    "content": "Talked about constellations with Hana.",
                    "sourceSessionIds": ["int023-session-roundtrip"],
                    "tokenEstimate": 24,
                    "createdAt": 1_700_000_300_000i64,
                    "characterId": "char-int023",
                    "universeId": "univ-int023"
                }]
            }),
        )
        .await;

    client
        .rpc_expect_ok(
            "settings.set",
            json!({ "section": "general", "settings": { "language": "fr" } }),
        )
        .await;

    // Collect chats+characters+memory (settings ride along with those domains).
    let collected = client
        .rpc_expect_ok(
            "vault.archive.collect",
            json!({ "domains": ["characters", "chats", "memory"] }),
        )
        .await;
    let archive_b64 = collected["archive"]
        .as_str()
        .expect("archive b64")
        .to_string();
    assert!(collected["bytes"].as_u64().unwrap_or(0) > 0);
    assert_eq!(
        collected["domains"],
        json!(["characters", "chats", "memory"]),
        "collect must report the requested domains: {collected}"
    );

    let inspected = client
        .rpc_expect_ok("vault.archive.inspect", json!({ "archive": archive_b64 }))
        .await;
    assert_eq!(inspected["format"], "airi-vault");
    assert_eq!(inspected["includesSecrets"], false);
    assert_eq!(inspected["sessionCount"], 1, "{inspected}");
    assert_eq!(inspected["messageCount"], 2, "{inspected}");
    let names = inspected["companionNames"]
        .as_array()
        .expect("companion_names");
    assert!(
        names.iter().any(|n| n == "Int023 Hana"),
        "archive must carry the card name: {inspected}"
    );
    let domain_ids: Vec<&str> = inspected["domains"]
        .as_array()
        .expect("domains")
        .iter()
        .filter_map(|d| d["id"].as_str())
        .collect();
    // `inspect` reports memory entries per file, so the memory domain appears
    // as `memory/<file>` ids; chats/characters keep their bare domain ids.
    for expected in ["chats", "characters"] {
        assert!(
            domain_ids.contains(&expected),
            "archive must report the {expected} domain: {inspected}"
        );
    }
    assert!(
        domain_ids.iter().any(|id| id.starts_with("memory/")),
        "archive must report the memory sub-files: {inspected}"
    );
    assert!(
        domain_ids.contains(&"settings"),
        "archive must report the non-secret settings rows: {inspected}"
    );

    // Apply onto a fresh, otherwise-empty daemon: a real cross-process restore.
    let fresh = TestDaemon::start();
    let mut fresh_client = fresh.connect().await;
    // Modify the fresh state first: a foreign card must survive the restore.
    let foreign = fresh_client
        .rpc_expect_ok(
            "cards.create",
            json!({
                "name": "Int023 Foreign",
                "document": card_document("Int023 Foreign", "must survive the restore")
            }),
        )
        .await;

    let applied = fresh_client
        .rpc_expect_ok("vault.archive.apply", json!({ "archive": archive_b64 }))
        .await;
    assert_eq!(applied["sessionsInserted"], 1, "{applied}");
    assert_eq!(applied["messagesInserted"], 2, "{applied}");
    assert!(
        applied["summariesInserted"].as_u64().unwrap_or(0) >= 1,
        "{applied}"
    );
    assert!(
        applied["journalEntriesInserted"].as_u64().unwrap_or(0) >= 1,
        "{applied}"
    );
    let applied_domains = applied["applied"].as_array().expect("applied domains");
    for expected in ["chats", "memory", "settings", "characters"] {
        assert!(
            applied_domains.iter().any(|d| d == expected),
            "restore must apply the {expected} domain: {applied}"
        );
    }

    // Restored session history, byte-identical messages.
    let history = fresh_client
        .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
        .await;
    let messages = history["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 2, "{history}");
    assert_eq!(messages[0]["id"], "int023-m1");
    assert_eq!(messages[0]["content"], "Plan a quiet stargazing trip.");
    assert_eq!(messages[1]["id"], "int023-m2");
    assert_eq!(messages[1]["content"], "Bring a thermos and a blanket.");

    // Restored card keeps its document and the foreign card is untouched.
    let restored = fresh_client
        .rpc_expect_ok("cards.get", json!({ "id": card_id }))
        .await;
    assert_eq!(restored["card"]["data"]["name"], "Int023 Hana");
    assert_eq!(restored["card"]["data"]["description"], "roundtrip fixture");
    let foreign_still_there = fresh_client
        .rpc_expect_ok("cards.get", json!({ "id": foreign["id"] }))
        .await;
    assert_eq!(
        foreign_still_there["card"]["data"]["name"],
        "Int023 Foreign"
    );

    // Restored settings row (language = fr) wins over nothing and is visible.
    let restored_general = parsed_section(
        &fresh_client
            .rpc_expect_ok("settings.get", json!({ "section": "general" }))
            .await,
    );
    assert_eq!(restored_general["language"], "fr");

    // Re-applying the same archive onto the restored daemon is idempotent.
    let reapplied = fresh_client
        .rpc_expect_ok("vault.archive.apply", json!({ "archive": archive_b64 }))
        .await;
    assert_eq!(reapplied["sessionsInserted"], 0, "{reapplied}");
    assert_eq!(reapplied["messagesInserted"], 0, "{reapplied}");
    assert!(
        reapplied["sessionsSkipped"].as_u64().unwrap_or(0) >= 1,
        "{reapplied}"
    );
    assert!(
        reapplied["messagesSkipped"].as_u64().unwrap_or(0) >= 2,
        "{reapplied}"
    );
    // Existing rows still win after the idempotent re-apply.
    let history_after = fresh_client
        .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
        .await;
    assert_eq!(
        history_after["messages"]
            .as_array()
            .expect("messages")
            .len(),
        2
    );
    let reapplied_general = parsed_section(
        &fresh_client
            .rpc_expect_ok("settings.get", json!({ "section": "general" }))
            .await,
    );
    assert_eq!(reapplied_general["language"], "fr");

    fresh_client.close().await;
    client.close().await;
}

#[tokio::test]
async fn vault_archive_excludes_provider_credentials_and_secret_settings() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    let provider_key = "int023-api-key-should-never-leak";
    let mcp_secret = "int023-mcp-env-token-should-never-leak";
    let mcp_server = "int023-server";

    // A stored provider credential and a secret-bearing MCP server.
    client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "int023-secret-provider",
                "kind": "open-ai-compatible",
                "model": "gpt-int023",
                "apiKey": provider_key,
                "enabled": true
            }),
        )
        .await;
    client
        .rpc_expect_ok(
            "settings.set",
            json!({
                "section": "mcp",
                "settings": {
                    "int023-server": {
                        "transport": "stdio",
                        "command": "echo",
                        "env": { "API_KEY": mcp_secret },
                        "enabled": true
                    }
                }
            }),
        )
        .await;

    // Make sure the masks are live on the read paths before collecting.
    let listed = client.rpc_expect_ok("providers.list", json!({})).await;
    assert!(!listed.to_string().contains(provider_key), "{listed}");
    let mcp_read = client
        .rpc_expect_ok("settings.get", json!({ "section": "mcp" }))
        .await;
    assert!(
        !mcp_read.to_string().contains(mcp_secret),
        "settings.get(mcp) leaked a secret: {mcp_read}"
    );

    // Session so the chats domain is non-trivial.
    client
        .rpc_expect_ok(
            "sessions.import",
            json!({ "jsonl": session_jsonl("int023-secret-session", "Secret Session") }),
        )
        .await;

    // Collect WITHOUT the providers domain (which the gateway rejects outright):
    // the archive must be secret-free end to end.
    let collected = client
        .rpc_expect_ok(
            "vault.archive.collect",
            json!({ "domains": ["characters", "chats", "memory"] }),
        )
        .await;
    let archive_b64 = collected["archive"]
        .as_str()
        .expect("archive b64")
        .to_string();
    let archive = base64::engine::general_purpose::STANDARD
        .decode(archive_b64.as_bytes())
        .expect("archive must be base64");
    for forbidden in [provider_key, mcp_secret, mcp_server] {
        assert!(
            !archive
                .windows(forbidden.len())
                .any(|w| w == forbidden.as_bytes()),
            "vault archive must not contain `{forbidden}`"
        );
    }
    assert!(
        !archive_b64.contains(provider_key),
        "the base64 transport must not carry the provider key"
    );

    let inspected = client
        .rpc_expect_ok("vault.archive.inspect", json!({ "archive": archive_b64 }))
        .await;
    assert_eq!(inspected["format"], "airi-vault");
    assert_eq!(
        inspected["includesSecrets"], false,
        "an archive without the providers domain must not advertise secrets: {inspected}"
    );

    // Applying it to a clean daemon restores no provider row and no secret
    // settings row, while still restoring the chats domain.
    let fresh = TestDaemon::start();
    let mut fresh_client = fresh.connect().await;
    let applied = fresh_client
        .rpc_expect_ok("vault.archive.apply", json!({ "archive": archive_b64 }))
        .await;
    assert!(
        applied["sessionsInserted"].as_u64().unwrap_or(0) >= 1,
        "{applied}"
    );
    assert!(
        !applied["applied"]
            .as_array()
            .expect("applied domains")
            .iter()
            .any(|d| d == "providers"),
        "a providers-less archive must not claim a providers restore: {applied}"
    );
    assert!(
        applied["notApplied"]
            .as_array()
            .map(|v| v.iter().any(|n| n == "characters"))
            .unwrap_or(false),
        "characters must be reported as not applied when absent: {applied}"
    );

    let fresh_providers = fresh_client
        .rpc_expect_ok("providers.list", json!({}))
        .await;
    assert!(
        fresh_providers["providers"]
            .as_array()
            .expect("providers array")
            .is_empty(),
        "a providers-less archive must not restore provider rows: {fresh_providers}"
    );
    let fresh_mcp = fresh_client
        .rpc_expect_ok("settings.get", json!({ "section": "mcp" }))
        .await;
    assert!(
        !fresh_mcp.to_string().contains(mcp_secret),
        "restoring an archive must not reintroduce the MCP secret: {fresh_mcp}"
    );

    // The source daemon is untouched by the collect/apply cycle.
    let source_providers = client.rpc_expect_ok("providers.list", json!({})).await;
    assert!(
        source_providers["providers"]
            .as_array()
            .expect("providers array")
            .iter()
            .any(|p| p["id"] == "int023-secret-provider"),
        "collect must not delete provider rows: {source_providers}"
    );
    let source_mcp = parsed_section(
        &client
            .rpc_expect_ok("settings.get", json!({ "section": "mcp" }))
            .await,
    );
    assert!(
        source_mcp.get(mcp_server).is_some(),
        "collect must not delete the MCP server: {source_mcp}"
    );

    fresh_client.close().await;
    client.close().await;
}

#[tokio::test]
async fn vault_archive_collect_rejects_unsafe_domains_and_malformed_archives() {
    let daemon = TestDaemon::start();
    let mut client = daemon.connect().await;

    // The providers domain is refused outright: its rows carry credentials.
    client
        .rpc_expect_err(
            "vault.archive.collect",
            json!({ "domains": ["providers"] }),
            "rpc_handler_error",
        )
        .await;
    // Unsupported domains fail closed instead of archiving an empty set.
    client
        .rpc_expect_err(
            "vault.archive.collect",
            json!({ "domains": ["backgrounds"] }),
            "rpc_handler_error",
        )
        .await;
    // A mixed selection containing an unsupported domain is rejected wholesale.
    client
        .rpc_expect_err(
            "vault.archive.collect",
            json!({ "domains": ["chats", "backgrounds"] }),
            "rpc_handler_error",
        )
        .await;
    // Empty selections are rejected rather than producing a header-only archive.
    client
        .rpc_expect_err(
            "vault.archive.collect",
            json!({ "domains": [] }),
            "rpc_handler_error",
        )
        .await;
    // Missing domain list is rejected too.
    client
        .rpc_expect_err("vault.archive.collect", json!({}), "rpc_handler_error")
        .await;

    // inspect/apply validate the base64 + container before touching state.
    client
        .rpc_expect_err(
            "vault.archive.inspect",
            json!({ "archive": "!!!not-base64!!!" }),
            "rpc_handler_error",
        )
        .await;
    client
        .rpc_expect_err(
            "vault.archive.inspect",
            json!({ "archive": "" }),
            "rpc_handler_error",
        )
        .await;
    client
        .rpc_expect_err(
            "vault.archive.apply",
            json!({ "archive": "!!!not-base64!!!" }),
            "rpc_handler_error",
        )
        .await;
    // A valid base64 blob that is not an airi-vault archive is rejected, not
    // partially applied.
    client
        .rpc_expect_err(
            "vault.archive.apply",
            json!({ "archive": base64::engine::general_purpose::STANDARD.encode(b"definitely not a zip") }),
            "rpc_handler_error",
        )
        .await;

    // Seed a chats-only source so the restore assertions have real rows.
    client
        .rpc_expect_ok(
            "sessions.import",
            json!({ "jsonl": session_jsonl("int023-chats-only-session", "Chats Only") }),
        )
        .await;

    // A successful collect with only chats still inspects cleanly (no secrets).
    let collected = client
        .rpc_expect_ok("vault.archive.collect", json!({ "domains": ["chats"] }))
        .await;
    let inspected = client
        .rpc_expect_ok(
            "vault.archive.inspect",
            json!({ "archive": collected["archive"] }),
        )
        .await;
    assert_eq!(inspected["format"], "airi-vault");
    assert_eq!(inspected["includesSecrets"], false);
    assert!(inspected["domains"]
        .as_array()
        .expect("domains")
        .iter()
        .all(|d| d["id"].as_str() != Some("providers")));

    // apply on a clean daemon with a chats-only archive restores sessions and
    // reports settings/characters as not present (not applied).
    let fresh = TestDaemon::start();
    let mut fresh_client = fresh.connect().await;
    let applied = fresh_client
        .rpc_expect_ok(
            "vault.archive.apply",
            json!({ "archive": collected["archive"] }),
        )
        .await;
    assert!(
        applied["sessionsInserted"].as_u64().unwrap_or(0) >= 1,
        "{applied}"
    );
    assert!(
        applied["messagesInserted"].as_u64().unwrap_or(0) >= 1,
        "{applied}"
    );
    assert!(
        !applied["applied"]
            .as_array()
            .expect("applied domains")
            .iter()
            .any(|d| d == "characters"),
        "a chats-only archive must not claim a characters restore: {applied}"
    );

    fresh_client.close().await;
    client.close().await;
}
