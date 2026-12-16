// SPDX-License-Identifier: MIT

//! D-Bus control-plane DTOs for the daemon's gateway surface
//! (`org.moeru.airi.Daemon1`: `GetGatewayConfig` / `ApplyGatewayConfig` /
//! `RegenerateGatewayToken`).
//!
//! These mirror the JSON payloads exchanged with the D-Bus handlers
//! (see `docs/design-daemon-gateway.md`, increment 2).
//!
//! Field names match the hand-built payloads byte-for-byte: `tlsEnabled`,
//! `lastError`, `adoptedFrom`, `caCertPath`, `authToken`,
//! `websocketTlsConfig`. Do not rename them without migrating the callers.

use serde::{Deserialize, Serialize};

/// Reply of `GetGatewayConfig`. Field order matches the historical payload;
/// `None`s serialize as explicit `null` (no `skip_serializing_if`) so older
/// consumers see the same keys as before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatewayControlStatus {
    /// Bind address (`127.0.0.1` by default).
    pub hostname: String,
    /// Port the gateway listens on.
    pub port: u16,
    /// Whether the bound transport is `wss://` (flag or enforced non-loopback).
    #[serde(rename = "tlsEnabled")]
    pub tls_enabled: bool,
    /// Whether the listener is currently bound.
    pub bound: bool,
    /// Why the listener is not bound, if it is not.
    #[serde(rename = "lastError", default)]
    pub last_error: Option<String>,
    /// Path of the desktop-app config this daemon adopted at first start, if any.
    #[serde(rename = "adoptedFrom", default)]
    pub adopted_from: Option<String>,
    /// Path of the CA certificate clients must trust, present only once minted.
    #[serde(rename = "caCertPath", default)]
    pub ca_cert_path: Option<String>,
    /// Shared secret clients must present. The local D-Bus client is trusted
    /// with this value.
    #[serde(rename = "authToken")]
    pub auth_token: String,
}

/// Deserialize a present key (including `null`) as `Some(value)`.
///
/// Paired with `#[serde(default)]`, this is how the TLS flag fields keep
/// three states straight: absent = `None` (keep), `null` = `Some(null)`
/// (disable), anything else = `Some(v)` (enable). Plain `Option<T>` would
/// collapse an explicit `null` into `None`, losing the "disable" signal.
fn deserialize_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Ok(Some(T::deserialize(deserializer)?))
}

/// Patch payload of `ApplyGatewayConfig`.
///
/// All fields are optional; absent means "keep the current value".
/// `websocketTlsConfig` is an opaque TLS flag: `null` disables TLS, any
/// other value (object, even `{}`) enables it. The legacy `tlsConfig`
/// spelling takes precedence when both keys are present.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GatewayControlApply {
    /// Opaque TLS flag: `null` = disable, present (any JSON value) = enable.
    #[serde(
        rename = "websocketTlsConfig",
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub websocket_tls_config: Option<serde_json::Value>,
    /// New shared secret; empty/whitespace is rejected (kept as-is).
    #[serde(rename = "authToken", default, skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
    /// New bind address; empty/whitespace is rejected (kept as-is).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    /// Legacy alias for `websocketTlsConfig` with the same three states
    /// (absent / `null` / other value).
    #[serde(
        rename = "tlsConfig",
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub tls_config: Option<serde_json::Value>,
}

#[cfg(test)]
mod tdd_w097_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn apply_missing_fields_are_none() {
        let v: GatewayControlApply = serde_json::from_str("{}").unwrap();
        assert_eq!(v.websocket_tls_config, None);
        assert_eq!(v.tls_config, None);
        assert_eq!(v.auth_token, None);
        assert_eq!(v.hostname, None);
    }

    #[test]
    fn apply_null_tls_is_some_null_distinct_from_missing() {
        let v: GatewayControlApply =
            serde_json::from_str(r#"{"websocketTlsConfig":null,"tlsConfig":null}"#).unwrap();
        assert_eq!(v.websocket_tls_config, Some(serde_json::Value::Null));
        assert_eq!(v.tls_config, Some(serde_json::Value::Null));
    }

    #[test]
    fn apply_present_tls_values_are_some_value() {
        let v: GatewayControlApply = serde_json::from_str(
            r#"{"websocketTlsConfig":{},"tlsConfig":{"cert":"x","key":true}}"#,
        )
        .unwrap();
        assert_eq!(v.websocket_tls_config, Some(json!({})));
        assert_eq!(v.tls_config, Some(json!({"cert":"x","key":true})));
        // Non-object present values also enable (Some), per deserialize_some.
        let v2: GatewayControlApply =
            serde_json::from_str(r#"{"websocketTlsConfig":"on"}"#).unwrap();
        assert_eq!(v2.websocket_tls_config, Some(json!("on")));
    }

    #[test]
    fn apply_serialize_skips_none_but_keeps_some_null() {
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
    fn apply_invalid_json_and_wrong_types_error() {
        assert!(serde_json::from_str::<GatewayControlApply>(r#"{"websocketTlsConfig":}"#).is_err());
        assert!(serde_json::from_str::<GatewayControlApply>(r#"{"authToken":123}"#).is_err());
        assert!(serde_json::from_str::<GatewayControlApply>("not json").is_err());
        assert!(serde_json::from_str::<GatewayControlApply>("[1,2]").is_err());
    }

    #[test]
    fn status_optional_fields_default_and_null_are_none() {
        let base = r#"{"hostname":"127.0.0.1","port":6121,"tlsEnabled":false,"bound":true,"authToken":"tok"}"#;
        let v: GatewayControlStatus = serde_json::from_str(base).unwrap();
        assert_eq!(v.last_error, None);
        assert_eq!(v.adopted_from, None);
        assert_eq!(v.ca_cert_path, None);
        assert_eq!(v.port, 6121);
        assert!(!v.tls_enabled && v.bound);
        let with_vals = r#"{"hostname":"h","port":1,"tlsEnabled":true,"bound":false,"lastError":"boom","adoptedFrom":"/a","caCertPath":null,"authToken":"t"}"#;
        let v2: GatewayControlStatus = serde_json::from_str(with_vals).unwrap();
        assert_eq!(v2.last_error.as_deref(), Some("boom"));
        assert_eq!(v2.adopted_from.as_deref(), Some("/a"));
        assert_eq!(v2.ca_cert_path, None);
        // Status always serializes option keys as explicit null (no skip).
        let s = serde_json::to_value(&v).unwrap();
        assert_eq!(s["lastError"], json!(null));
        assert_eq!(s["caCertPath"], json!(null));
        assert!(serde_json::from_str::<GatewayControlStatus>(r#"{"hostname":"h"}"#).is_err());
    }
}
