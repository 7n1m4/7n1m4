// SPDX-License-Identifier: MIT
//! Integration tests for `crates/anima-a11y/src/discover.rs`.
//!
//! These tests never touch a live desktop session bus. They cover:
//!   * AT-SPI bus address parsing/validation (pure string handling);
//!   * error paths when the bus is unavailable (connecting to a nonexistent
//!     socket deterministically fails);
//!   * pure helper behavior (`ProbeResult`).
//!
//! The connection-dependent discovery functions (`fetch_a11y_address`,
//! `fetch_is_enabled`, `probe`) are asserted at the API level (signatures and
//! constants) because constructing a `dbus::blocking::Connection` requires a
//! live bus, which these tests intentionally do not require.

use anima_a11y::discover::{
    fetch_a11y_address, fetch_is_enabled, probe, ProbeResult, A11Y_BUS_INTERFACE, A11Y_BUS_OBJECT,
    A11Y_STATUS_INTERFACE, PROPERTIES_INTERFACE,
};
use dbus::blocking::Connection;

/// Test-local pure helper: whether a string looks like a well-formed AT-SPI
/// bus address (non-empty, recognized scheme). Not production logic.
fn looks_like_atspi_address(addr: &str) -> bool {
    let trimmed = addr.trim();
    !trimmed.is_empty()
        && (trimmed.starts_with("unix:")
            || trimmed.starts_with("tcp:")
            || trimmed.starts_with("abstract:"))
}

/// Test-local pure helper: extract the unix socket path from an address.
fn atspi_unix_socket_path(addr: &str) -> Option<&str> {
    addr.strip_prefix("unix:path=")
}

#[test]
fn probe_result_available_true_without_unavailable_reason() {
    assert!(ProbeResult {
        address: Some("unix:path=/run/user/1000/at-spi/bus_0".to_string()),
        enabled: Some(true),
        unavailable_reason: None,
    }
    .available());
    assert!(ProbeResult {
        address: None,
        enabled: None,
        unavailable_reason: None,
    }
    .available());
}

#[test]
fn probe_result_available_false_when_unavailable_reason_present() {
    assert!(!ProbeResult {
        address: None,
        enabled: None,
        unavailable_reason: Some("no bus".to_string()),
    }
    .available());
    assert!(!ProbeResult {
        address: Some("unix:path=/run/user/1000/at-spi/bus_0".to_string()),
        enabled: Some(true),
        unavailable_reason: Some("timeout".to_string()),
    }
    .available());
    assert!(!ProbeResult {
        address: Some("unix:path=/run/user/1000/at-spi/bus_0".to_string()),
        enabled: Some(false),
        unavailable_reason: Some("timeout".to_string()),
    }
    .available());
}

#[test]
fn probe_result_summary_unavailable_embeds_reason_verbatim() {
    let r = ProbeResult {
        address: None,
        enabled: None,
        unavailable_reason: Some("org.a11y.Bus.GetAddress failed: boom".to_string()),
    };
    assert_eq!(
        r.summary_line(),
        "unavailable (org.a11y.Bus.GetAddress failed: boom)"
    );
    let r = ProbeResult {
        address: None,
        enabled: None,
        unavailable_reason: Some("".to_string()),
    };
    assert_eq!(r.summary_line(), "unavailable ()");
    assert!(!r.available());
}

#[test]
fn probe_result_summary_available_redacts_address() {
    let r = ProbeResult {
        address: Some("SECRET_ADDRESS_VALUE".to_string()),
        enabled: Some(true),
        unavailable_reason: None,
    };
    assert!(r.available());
    assert!(!r.summary_line().contains("SECRET_ADDRESS_VALUE"));
    assert!(!r.summary_line().contains('\n'));
    assert_eq!(
        r.summary_line(),
        "available (a11y bus address fetched; apps are asked to build trees)"
    );

    let r = ProbeResult {
        address: Some("unix:path=/run/user/1000/at-spi/bus_0".to_string()),
        enabled: Some(false),
        unavailable_reason: None,
    };
    assert!(!r.summary_line().contains("unix:path="));
    assert!(!r.summary_line().contains("/run/user/1000/at-spi/bus_0"));
    assert!(r.summary_line().contains("IsEnabled=false"));

    let r = ProbeResult {
        address: Some("unix:path=/run/user/1000/at-spi/bus_0".to_string()),
        enabled: None,
        unavailable_reason: None,
    };
    assert!(r.summary_line().contains("IsEnabled unread"));
}

#[test]
fn probe_result_clone_eq_and_distinguishes_fields() {
    let a = ProbeResult {
        address: Some("unix:path=/run/user/1000/at-spi/bus_0".to_string()),
        enabled: Some(false),
        unavailable_reason: None,
    };
    assert_eq!(a, a.clone());
    assert_ne!(
        a,
        ProbeResult {
            address: Some("unix:path=/run/user/1000/at-spi/bus_0".to_string()),
            enabled: Some(true),
            unavailable_reason: None,
        }
    );
    assert_ne!(
        a,
        ProbeResult {
            address: None,
            enabled: Some(false),
            unavailable_reason: None,
        }
    );
    assert_ne!(
        a,
        ProbeResult {
            address: Some("unix:path=/run/user/1000/at-spi/bus_0".to_string()),
            enabled: Some(false),
            unavailable_reason: Some("x".to_string()),
        }
    );
}

#[test]
fn discover_public_api_signatures_and_constants() {
    // Public API signatures compile and match the declared contract.
    let _: fn(&Connection) -> Result<String, String> = fetch_a11y_address;
    let _: fn(&Connection) -> Result<bool, String> = fetch_is_enabled;
    let _: fn(&Connection) -> ProbeResult = probe;

    // AT-SPI well-known names/paths match the at-spi2 specification.
    assert_eq!(A11Y_BUS_OBJECT, "/org/a11y/bus");
    assert_eq!(A11Y_BUS_INTERFACE, "org.a11y.Bus");
    assert_eq!(A11Y_STATUS_INTERFACE, "org.a11y.Status");
    assert_eq!(PROPERTIES_INTERFACE, "org.freedesktop.DBus.Properties");
}

#[test]
fn atspi_address_parsing_accepts_well_formed_addresses() {
    assert!(looks_like_atspi_address(
        "unix:path=/run/user/1000/at-spi/bus_0"
    ));
    assert!(looks_like_atspi_address("unix:path=/tmp/at-spi/bus"));
    assert!(looks_like_atspi_address("tcp:host=127.0.0.1,port=0"));
    assert!(looks_like_atspi_address("  unix:path=/tmp/bus  "));

    assert_eq!(
        atspi_unix_socket_path("unix:path=/run/user/1000/at-spi/bus_0"),
        Some("/run/user/1000/at-spi/bus_0")
    );
    assert_eq!(atspi_unix_socket_path("tcp:host=127.0.0.1,port=0"), None);
    assert_eq!(atspi_unix_socket_path(""), None);
}

#[test]
fn atspi_address_parsing_rejects_malformed_addresses() {
    assert!(!looks_like_atspi_address(""));
    assert!(!looks_like_atspi_address("   "));
    assert!(!looks_like_atspi_address("not-an-address"));
    assert!(!looks_like_atspi_address("http://example.com/bus"));
    assert_eq!(atspi_unix_socket_path("   "), None);
    assert_eq!(atspi_unix_socket_path("garbage"), None);
}

#[test]
fn bus_unavailable_connection_open_fails_deterministically() {
    // A nonexistent socket path can never be opened: this is the error path
    // every discovery step degrades from when the a11y bus is unavailable.
    let result = Connection::new_address("unix:path=/definitely/not/an/a11y/socket");
    assert!(result.is_err());
    match result {
        Err(err) => {
            let s = err.to_string();
            assert!(!s.is_empty());
        }
        Ok(_) => panic!("expected connection open to fail"),
    }
}
