// SPDX-License-Identifier: MIT

//! Deterministic integration tests for `crates/anima-channel/src/config.rs`.
//!
//! Only exact public exports are exercised: `DEFAULT_HOSTNAME`, `ChannelConfig`
//! (pub fields + `healed()`), `ConfigError`, and `load_or_heal`. Private helpers
//! (`parse_config`, `heal_in_place`, `write_config`) are intentionally not
//! called directly; invalid-config behavior is observed through `load_or_heal`.

use std::fs;

use anima_channel::config::{load_or_heal, ChannelConfig, DEFAULT_HOSTNAME};

#[test]
fn default_loopback_bind_and_fail_closed() {
    // Missing file → healed config binds loopback, fresh token, fail-closed.
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .join("nested")
        .join("server-channel")
        .join("config.json");

    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.hostname, DEFAULT_HOSTNAME);
    assert_eq!(cfg.hostname, "127.0.0.1");
    assert_eq!(cfg.auth_token.len(), 36);
    assert_eq!(cfg.tls_config, None);
    assert_eq!(cfg.allow_actions, None);
    assert!(path.exists());

    // Second load preserves the generated token (idempotent heal).
    let again = load_or_heal(&path).unwrap();
    assert_eq!(again, cfg);

    // File is created owner-only (0600).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn non_loopback_heal_stays_fail_closed_and_preserves_hostname() {
    // Parseable-but-unusable config (empty token) with a non-loopback
    // hostname: heal regenerates the token, preserves the non-loopback
    // hostname, but stays fail-closed (allow_actions dropped).
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(
        &path,
        r#"{ "hostname": "0.0.0.0", "authToken": "", "tlsConfig": {}, "allowActions": true }"#,
    )
    .unwrap();

    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.hostname, "0.0.0.0");
    assert_ne!(cfg.hostname, DEFAULT_HOSTNAME);
    assert_eq!(cfg.auth_token.len(), 36);
    assert_ne!(cfg.auth_token, "");
    assert_eq!(cfg.tls_config, Some(serde_json::json!({})));
    assert_eq!(cfg.allow_actions, None);

    // Re-healing is stable.
    let again = load_or_heal(&path).unwrap();
    assert_eq!(again, cfg);
    assert_eq!(again.allow_actions, None);
}

#[test]
fn serde_round_trip_omits_none_and_preserves_some() {
    // Healed config serializes without tlsConfig/allowActions and round-trips.
    let healed = ChannelConfig::healed();
    let v: serde_json::Value =
        serde_json::from_str(&serde_json::to_string(&healed).unwrap()).unwrap();
    assert_eq!(v["hostname"], DEFAULT_HOSTNAME);
    assert_eq!(v["authToken"].as_str().unwrap().len(), 36);
    assert!(v.get("tlsConfig").is_none());
    assert!(v.get("allowActions").is_none());

    // Full config with Some fields round-trips verbatim.
    let mut full = ChannelConfig::healed();
    full.hostname = "10.0.0.9".to_string();
    full.auth_token = "fixed-token-1234".to_string();
    full.tls_config = Some(serde_json::json!({"ca": "x"}));
    full.allow_actions = Some(true);

    let v: serde_json::Value =
        serde_json::from_str(&serde_json::to_string(&full).unwrap()).unwrap();
    assert_eq!(v["hostname"], "10.0.0.9");
    assert_eq!(v["authToken"], "fixed-token-1234");
    assert_eq!(v["tlsConfig"], serde_json::json!({"ca": "x"}));
    assert_eq!(v["allowActions"], true);

    let back: ChannelConfig = serde_json::from_value(v).unwrap();
    assert_eq!(back, full);
}

#[test]
fn invalid_config_regenerates_fresh_token() {
    // Unparseable JSON → heal, fresh token, loopback default, file rewritten.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    fs::write(&path, "{ not json !").unwrap();

    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.hostname, DEFAULT_HOSTNAME);
    assert_eq!(cfg.auth_token.len(), 36);
    assert_eq!(cfg.allow_actions, None);

    let rewritten: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(rewritten["authToken"].as_str().unwrap(), cfg.auth_token);
    assert!(rewritten.get("allowActions").is_none());

    // A second heal does not rotate the token.
    let again = load_or_heal(&path).unwrap();
    assert_eq!(again, cfg);
}

#[test]
fn tls_config_opaque_flag_invariants() {
    let dir = tempfile::tempdir().unwrap();

    // tlsConfig: {} (object) => TLS enabled, preserved verbatim.
    let path = dir.path().join("object.json");
    fs::write(
        &path,
        r#"{ "hostname": "127.0.0.1", "authToken": "tok", "tlsConfig": {} }"#,
    )
    .unwrap();
    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.tls_config, Some(serde_json::json!({})));
    assert_eq!(cfg.auth_token, "tok");

    // tlsConfig: null => plaintext, dropped.
    let path = dir.path().join("null.json");
    fs::write(
        &path,
        r#"{ "hostname": "127.0.0.1", "authToken": "tok", "tlsConfig": null }"#,
    )
    .unwrap();
    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.tls_config, None);

    // tlsConfig absent => plaintext.
    let path = dir.path().join("absent.json");
    fs::write(&path, r#"{ "hostname": "127.0.0.1", "authToken": "tok" }"#).unwrap();
    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.tls_config, None);

    // Non-bool opaque values are preserved as-is (opaque flag object).
    let path = dir.path().join("opaque.json");
    fs::write(
        &path,
        r#"{ "hostname": "127.0.0.1", "authToken": "tok", "tlsConfig": "on" }"#,
    )
    .unwrap();
    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.tls_config, Some(serde_json::json!("on")));
}

#[test]
fn empty_or_missing_auth_token_regenerates() {
    let dir = tempfile::tempdir().unwrap();

    // Empty token.
    let path = dir.path().join("empty.json");
    fs::write(&path, r#"{ "hostname": "127.0.0.1", "authToken": "" }"#).unwrap();
    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.auth_token.len(), 36);
    assert_ne!(cfg.auth_token, "");

    // Whitespace-only token.
    let path = dir.path().join("ws.json");
    fs::write(&path, r#"{ "hostname": "127.0.0.1", "authToken": "   " }"#).unwrap();
    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.auth_token.len(), 36);

    // Missing authToken key entirely.
    let path = dir.path().join("missing.json");
    fs::write(&path, r#"{ "hostname": "127.0.0.1" }"#).unwrap();
    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.auth_token.len(), 36);

    // Valid token is preserved unchanged.
    let path = dir.path().join("valid.json");
    fs::write(
        &path,
        r#"{ "hostname": "127.0.0.1", "authToken": "keep-me" }"#,
    )
    .unwrap();
    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.auth_token, "keep-me");
}
