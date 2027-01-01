//! Offline, deterministic integration tests for the `anima_channel` control-plane
//! D-Bus gateway config contract: `GatewayControlStatus` snapshot serialization,
//! `GatewayControlApply` patch validation, and token regeneration via
//! `ChannelConfig::healed` / `load_or_heal`. No live D-Bus, no network.

use anima_channel::config::{load_or_heal, ChannelConfig, DEFAULT_HOSTNAME};
use anima_channel::control::{GatewayControlApply, GatewayControlStatus};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
#[test]
fn status_serializes_exact_field_order_and_keys() {
    // Snapshot contract: field order matches the historical payload; None
    // serializes as explicit `null` (no skip_serializing_if).
    let status = GatewayControlStatus {
        hostname: "127.0.0.1".into(),
        port: 6121,
        tls_enabled: false,
        bound: true,
        last_error: None,
        adopted_from: None,
        ca_cert_path: None,
        auth_token: "deadbeef-0000-4000-8000-000000000000".into(),
    };
    let s = serde_json::to_string(&status).unwrap();
    assert_eq!(
        s,
        r#"{"hostname":"127.0.0.1","port":6121,"tlsEnabled":false,"bound":true,"lastError":null,"adoptedFrom":null,"caCertPath":null,"authToken":"deadbeef-0000-4000-8000-000000000000"}"#
    );

    // Serialized value exposes every key, even null ones.
    let v = serde_json::to_value(&status).unwrap();
    assert_eq!(v["hostname"], json!("127.0.0.1"));
    assert_eq!(v["port"], json!(6121));
    assert_eq!(v["tlsEnabled"], json!(false));
    assert_eq!(v["bound"], json!(true));
    assert_eq!(v["lastError"], json!(null));
    assert_eq!(v["adoptedFrom"], json!(null));
    assert_eq!(v["caCertPath"], json!(null));
    assert_eq!(
        v["authToken"],
        json!("deadbeef-0000-4000-8000-000000000000")
    );
}

#[test]
fn status_deserializes_absent_optionals_as_none() {
    let base =
        r#"{"hostname":"127.0.0.1","port":6121,"tlsEnabled":false,"bound":true,"authToken":"tok"}"#;
    let v: GatewayControlStatus = serde_json::from_str(base).unwrap();
    assert_eq!(v.hostname, "127.0.0.1");
    assert_eq!(v.port, 6121);
    assert!(!v.tls_enabled);
    assert!(v.bound);
    assert_eq!(v.last_error, None);
    assert_eq!(v.adopted_from, None);
    assert_eq!(v.ca_cert_path, None);
    assert_eq!(v.auth_token, "tok");
}

#[test]
fn status_rejects_missing_required_fields() {
    // hostname, port, tlsEnabled, bound, authToken are all required.
    for raw in [
        r#"{"port":6121,"tlsEnabled":false,"bound":true,"authToken":"tok"}"#,
        r#"{"hostname":"h","tlsEnabled":false,"bound":true,"authToken":"tok"}"#,
        r#"{"hostname":"h","port":6121,"bound":true,"authToken":"tok"}"#,
        r#"{"hostname":"h","port":6121,"tlsEnabled":false,"authToken":"tok"}"#,
        r#"{"hostname":"h","port":6121,"tlsEnabled":false,"bound":true}"#,
        "not json",
        "{}",
    ] {
        assert!(
            serde_json::from_str::<GatewayControlStatus>(raw).is_err(),
            "raw: {raw}"
        );
    }
}

#[test]
fn apply_missing_fields_are_none() {
    let v: GatewayControlApply = serde_json::from_str("{}").unwrap();
    assert_eq!(v.websocket_tls_config, None);
    assert_eq!(v.tls_config, None);
    assert_eq!(v.auth_token, None);
    assert_eq!(v.hostname, None);
}

#[test]
fn apply_null_tls_distinct_from_missing() {
    // `null` deserializes as Some(Null), distinct from absent (None).
    let v: GatewayControlApply = serde_json::from_str(r#"{"websocketTlsConfig":null}"#).unwrap();
    assert_eq!(v.websocket_tls_config, Some(serde_json::Value::Null));
    assert_eq!(v.tls_config, None);

    let v: GatewayControlApply =
        serde_json::from_str(r#"{"websocketTlsConfig":null,"tlsConfig":null}"#).unwrap();
    assert_eq!(v.websocket_tls_config, Some(serde_json::Value::Null));
    assert_eq!(v.tls_config, Some(serde_json::Value::Null));
}

#[test]
fn apply_present_tls_enables() {
    // Any present (non-null) value enables TLS: object, string, etc.
    let v: GatewayControlApply = serde_json::from_str(r#"{"websocketTlsConfig":{}}"#).unwrap();
    assert_eq!(v.websocket_tls_config, Some(json!({})));
    let v: GatewayControlApply =
        serde_json::from_str(r#"{"websocketTlsConfig":{"cert":"x","key":true}}"#).unwrap();
    assert_eq!(v.websocket_tls_config, Some(json!({"cert":"x","key":true})));
    let v: GatewayControlApply = serde_json::from_str(r#"{"websocketTlsConfig":"on"}"#).unwrap();
    assert_eq!(v.websocket_tls_config, Some(json!("on")));
    // Legacy alias also enables.
    let v: GatewayControlApply = serde_json::from_str(r#"{"tlsConfig":{}}"#).unwrap();
    assert_eq!(v.tls_config, Some(json!({})));
}

#[test]
fn apply_serialize_skips_none_keeps_some_null() {
    let absent = GatewayControlApply {
        websocket_tls_config: None,
        auth_token: None,
        hostname: None,
        tls_config: None,
    };
    assert_eq!(serde_json::to_value(&absent).unwrap(), json!({}));

    let null_tls = GatewayControlApply {
        websocket_tls_config: Some(serde_json::Value::Null),
        auth_token: None,
        hostname: Some("127.0.0.1".into()),
        tls_config: None,
    };
    assert_eq!(
        serde_json::to_value(&null_tls).unwrap(),
        json!({"websocketTlsConfig": null, "hostname": "127.0.0.1"})
    );
    // Round-trip: serialized Some(null) reads back as Some(null), not None.
    let back: GatewayControlApply =
        serde_json::from_value(serde_json::to_value(&null_tls).unwrap()).unwrap();
    assert_eq!(back.websocket_tls_config, Some(serde_json::Value::Null));
    assert_eq!(back.hostname.as_deref(), Some("127.0.0.1"));
}

#[test]
fn apply_rejects_wrong_types_and_invalid_json() {
    assert!(serde_json::from_str::<GatewayControlApply>(r#"{"websocketTlsConfig":}"#).is_err());
    assert!(serde_json::from_str::<GatewayControlApply>(r#"{"authToken":123}"#).is_err());
    assert!(serde_json::from_str::<GatewayControlApply>("not json").is_err());
    assert!(serde_json::from_str::<GatewayControlApply>("[1,2]").is_err());
    assert!(serde_json::from_str::<GatewayControlApply>(r#"{"hostname":[]}"#).is_err());
}

#[test]
fn healed_config_is_loopback_fail_closed_uuidv4() {
    // Token regeneration contract: fresh config is loopback-only, fail-closed,
    // with a canonical UUIDv4 token.
    let a = ChannelConfig::healed();
    let b = ChannelConfig::healed();
    assert_eq!(a.hostname, DEFAULT_HOSTNAME);
    assert_eq!(a.hostname, "127.0.0.1");
    assert_eq!(a.tls_config, None);
    assert_eq!(a.allow_actions, None);
    assert_eq!(a.auth_token.len(), 36);
    assert_eq!(a.auth_token.matches('-').count(), 4);
    assert_eq!(&a.auth_token[14..15], "4", "UUIDv4 version nibble");
    assert!(a
        .auth_token
        .chars()
        .all(|c| c == '-' || c.is_ascii_hexdigit()));
    assert_ne!(a.auth_token, b.auth_token, "fresh tokens must differ");
}

#[test]
fn load_or_heal_missing_file_creates_and_preserves_token() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .join("nested")
        .join("server-channel")
        .join("config.json");

    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.hostname, DEFAULT_HOSTNAME);
    assert_eq!(cfg.auth_token.len(), 36);
    assert!(path.exists());

    // Second load preserves the generated token (no spurious regeneration).
    let again = load_or_heal(&path).unwrap();
    assert_eq!(again, cfg);

    // File is owner-only (0600).
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "config.json must be owner-only");
}

#[test]
fn load_or_heal_invalid_json_regenerates_token() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, "{ not json !").unwrap();

    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.hostname, DEFAULT_HOSTNAME);
    assert_eq!(cfg.auth_token.len(), 36);

    let rewritten: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(rewritten["authToken"].as_str().unwrap(), cfg.auth_token);

    // Healing an unparseable config drops any allowActions opt-in (fail-closed).
    assert_eq!(cfg.allow_actions, None);
}

#[test]
fn load_or_heal_valid_config_is_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{ "hostname": "0.0.0.0", "authToken": "keep-me", "tlsConfig": {} }"#,
    )
    .unwrap();

    let cfg = load_or_heal(&path).unwrap();
    assert_eq!(cfg.hostname, "0.0.0.0");
    assert_eq!(cfg.auth_token, "keep-me");
    assert_eq!(cfg.tls_config, Some(serde_json::json!({})));
    // A valid config is returned unchanged, not rewritten.
    let again = load_or_heal(&path).unwrap();
    assert_eq!(again, cfg);
}
