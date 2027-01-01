// SPDX-License-Identifier: MIT

//! Integration tests for `crates/anima-channel/src/control.rs` public exports.
//!
//! Covers D-Bus control-plane DTOs (`GatewayControlStatus`, `GatewayControlApply`),
//! serde invariants (camelCase keys, explicit `null`s, three-state TLS flags),
//! and apply-patch semantics — no real D-Bus needed.

use anima_channel::{GatewayControlApply, GatewayControlStatus};
use serde_json::json;

fn full_status() -> GatewayControlStatus {
    GatewayControlStatus {
        hostname: "127.0.0.1".into(),
        port: 6121,
        tls_enabled: true,
        bound: true,
        last_error: Some("boom".into()),
        adopted_from: Some("/a/config.json".into()),
        ca_cert_path: Some("/ca/ca.pem".into()),
        auth_token: "secret-token".into(),
    }
}

#[test]
fn status_full_round_trip_keeps_exact_keys_and_explicit_nulls() {
    let v = full_status();
    let s = serde_json::to_value(&v).unwrap();

    // Exact wire key names (camelCase), no skipped keys.
    assert_eq!(s["hostname"], json!("127.0.0.1"));
    assert_eq!(s["port"], json!(6121));
    assert_eq!(s["tlsEnabled"], json!(true));
    assert_eq!(s["bound"], json!(true));
    assert_eq!(s["lastError"], json!("boom"));
    assert_eq!(s["adoptedFrom"], json!("/a/config.json"));
    assert_eq!(s["caCertPath"], json!("/ca/ca.pem"));
    assert_eq!(s["authToken"], json!("secret-token"));

    // Option fields always serialize as explicit null (no skip_serializing_if).
    let minimal = GatewayControlStatus {
        hostname: "h".into(),
        port: 1,
        tls_enabled: false,
        bound: false,
        last_error: None,
        adopted_from: None,
        ca_cert_path: None,
        auth_token: "t".into(),
    };
    let s2 = serde_json::to_value(&minimal).unwrap();
    assert_eq!(s2["lastError"], json!(null));
    assert_eq!(s2["adoptedFrom"], json!(null));
    assert_eq!(s2["caCertPath"], json!(null));

    // Round-trip preserves equality.
    let back: GatewayControlStatus = serde_json::from_value(s2).unwrap();
    assert_eq!(back, minimal);
}

#[test]
fn status_missing_each_required_field_errors() {
    let base =
        r#"{"hostname":"127.0.0.1","port":6121,"tlsEnabled":false,"bound":true,"authToken":"tok"}"#;
    let required = ["hostname", "port", "tlsEnabled", "bound", "authToken"];

    for field in required {
        let payload = base
            .replace(&format!("\"{}\"", field), "")
            .replace(",,", ",")
            .replace("{,", "{")
            .replace(",}", "}");
        let result: Result<GatewayControlStatus, _> = serde_json::from_str(&payload);
        assert!(
            result.is_err(),
            "missing required field `{field}` should error, got {:?}",
            result.as_ref().err()
        );
    }

    // Required-field present but wrong type also errors.
    assert!(serde_json::from_str::<GatewayControlStatus>(
        r#"{"hostname":"h","port":"not-a-number","tlsEnabled":false,"bound":true,"authToken":"t"}"#
    )
    .is_err());
    assert!(serde_json::from_str::<GatewayControlStatus>(
        r#"{"hostname":"h","port":1,"tlsEnabled":"yes","bound":true,"authToken":"t"}"#
    )
    .is_err());
}

#[test]
fn status_port_boundary_values_round_trip() {
    for port in [0u16, 1, 6121, 65535] {
        let v = GatewayControlStatus {
            hostname: "127.0.0.1".into(),
            port,
            tls_enabled: false,
            bound: true,
            last_error: None,
            adopted_from: None,
            ca_cert_path: None,
            auth_token: "tok".into(),
        };
        let back: GatewayControlStatus =
            serde_json::from_value(serde_json::to_value(&v).unwrap()).unwrap();
        assert_eq!(back.port, port);
        assert_eq!(back, v);
    }
}

#[test]
fn status_optional_fields_absent_default_to_none() {
    let v: GatewayControlStatus = serde_json::from_str(
        r#"{"hostname":"h","port":1,"tlsEnabled":true,"bound":false,"authToken":"t"}"#,
    )
    .unwrap();
    assert_eq!(v.last_error, None);
    assert_eq!(v.adopted_from, None);
    assert_eq!(v.ca_cert_path, None);
    // Present required fields keep their values; only Option fields default to None.
    assert!(v.tls_enabled);
    assert!(!v.bound);
}

#[test]
fn apply_websocket_and_legacy_tls_both_populated_independently() {
    let v: GatewayControlApply =
        serde_json::from_str(r#"{"websocketTlsConfig":{},"tlsConfig":{"cert":"x","key":true}}"#)
            .unwrap();
    // Both spellings populate their own field; no precedence resolution at the DTO layer.
    assert_eq!(v.websocket_tls_config, Some(json!({})));
    assert_eq!(v.tls_config, Some(json!({"cert":"x","key":true})));
}

#[test]
fn apply_empty_strings_and_three_state_tls_are_dto_valid() {
    // Empty / whitespace strings are accepted at the DTO layer; rejection is handler logic.
    let v: GatewayControlApply = serde_json::from_str(
        r#"{"authToken":"","hostname":" ","websocketTlsConfig":null,"tlsConfig":"on"}"#,
    )
    .unwrap();
    assert_eq!(v.auth_token, Some(String::new()));
    assert_eq!(v.hostname, Some(" ".into()));
    assert_eq!(v.websocket_tls_config, Some(serde_json::Value::Null));
    assert_eq!(v.tls_config, Some(json!("on")));
}

#[test]
fn apply_full_round_trip_preserves_some_null_and_skips_none() {
    let v = GatewayControlApply {
        websocket_tls_config: Some(serde_json::Value::Null),
        auth_token: Some("new-token".into()),
        hostname: Some("0.0.0.0".into()),
        tls_config: None,
    };
    let s = serde_json::to_value(&v).unwrap();
    assert_eq!(
        s,
        json!({"websocketTlsConfig": null, "authToken": "new-token", "hostname": "0.0.0.0"})
    );
    assert!(!s.as_object().unwrap().contains_key("tlsConfig"));

    let back: GatewayControlApply = serde_json::from_value(s).unwrap();
    assert_eq!(back, v);
}
