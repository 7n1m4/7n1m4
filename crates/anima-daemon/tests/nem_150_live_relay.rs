// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the Gemini Live Bidi relay
//! in `crates/anima-daemon/src/live_relay.rs`.
//!
//! Only the public surface of `live_relay.rs` is exercised:
//! `LIVE_WS_BASE`, `MAX_LIVE_SESSIONS`, `SESSION_TTL`, `CONNECT_TIMEOUT`,
//! `LiveRelayRegistry::{connect, send, close, len}`.
//!
//! No test opens a network connection: blank-key rejection is the only
//! `connect` path exercised, and it fails before any upstream handshake.

#[path = "../src/events.rs"]
mod events;

#[path = "../src/live_relay.rs"]
mod live_relay;

use live_relay::{LiveRelayRegistry, CONNECT_TIMEOUT, LIVE_WS_BASE, MAX_LIVE_SESSIONS, SESSION_TTL};

fn publisher() -> events::EventPublisher {
    events::EventPublisher::new(anima_channel::EventBus::with_defaults())
}

// --- public constants ---

#[test]
fn relay_constants_pin_endpoint_cap_and_timeouts() {
    assert!(LIVE_WS_BASE.starts_with("wss://generativelanguage.googleapis.com/"));
    assert!(LIVE_WS_BASE.contains("BidiGenerateContent"));
    assert_eq!(MAX_LIVE_SESSIONS, 8);
    assert_eq!(SESSION_TTL, std::time::Duration::from_secs(15 * 60));
    assert_eq!(CONNECT_TIMEOUT, std::time::Duration::from_secs(15));
}

// --- session registry / lifecycle: blank key rejection ---

#[tokio::test]
async fn connect_blank_key_fails_cleanly_without_registering() {
    let reg = LiveRelayRegistry::default();
    for key in ["", " ", " \t\n "] {
        let err = reg.connect("s1", key, None, &publisher()).await.unwrap_err();
        assert!(
            err.contains("no Google API key"),
            "key {key:?}: unexpected error: {err}"
        );
    }
    assert_eq!(reg.len().await, 0, "no session may be registered after blank-key connects");
}

// --- unknown session rejection ---

#[tokio::test]
async fn send_unknown_session_is_rejected() {
    let reg = LiveRelayRegistry::default();
    let err = reg.send("ghost", "{}").await.unwrap_err();
    assert!(
        err.contains("unknown session"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn close_unknown_session_returns_false() {
    let reg = LiveRelayRegistry::default();
    assert!(!reg.close("ghost").await);
}

// --- close idempotency ---

#[tokio::test]
async fn close_is_idempotent() {
    let reg = LiveRelayRegistry::default();
    assert!(!reg.close("ghost").await);
    assert!(!reg.close("ghost").await);
}

// --- len diagnostic ---

#[tokio::test]
async fn len_stays_zero_after_failed_operations() {
    let reg = LiveRelayRegistry::default();
    assert_eq!(reg.len().await, 0);
    let _ = reg.connect("s1", "   ", None, &publisher()).await;
    assert_eq!(reg.len().await, 0);
    let _ = reg.send("s1", "{}").await;
    assert_eq!(reg.len().await, 0);
}
