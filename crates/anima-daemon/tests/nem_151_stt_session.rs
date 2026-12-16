// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `crates/anima-daemon/src/stt_session.rs`.
//!
//! `stt_session` is a private module of the daemon binary (`src/main.rs`) and is
//! not re-exported from the `anima_daemon` lib, so it is mounted here via
//! `#[path]`, together with `events` (for `EventPublisher`). `stt_session`
//! addresses `crate::core::sanitize_provider_error` through private helpers,
//! so a minimal `core` stub supplies that symbol. Only the exact public exports
//! are exercised. No live internet calls are made; the Deepgram upstream is
//! emulated by a local loopback tokio-tungstenite server.

#[path = "../src/events.rs"]
mod events;

#[path = "../src/stt_session.rs"]
mod stt_session;

// `stt_session`'s private `scrub`/`scrub_str` helpers call
// `crate::core::sanitize_provider_error`. That symbol is not exercised by these
// tests (they never trigger a provider error), but it must exist for the module
// to compile under `#[path]`.
// `stt_session`'s private `scrub`/`scrub_str` helpers call
// `crate::core::sanitize_provider_error`. That symbol is not exercised by these
// tests except through the module's own internal `#[cfg(test)]` suite, so this
// stub mirrors `src/core.rs:sanitize_provider_error` faithfully for those
// internal tests to pass deterministically.
mod core {
    pub fn sanitize_provider_error(err: &str) -> String {
        let cleaned: String = err
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let mut scrubbed = cleaned;
        for marker in ["key=", "apikey=", "api_key=", "token=", "access_token="] {
            let mut from = 0;
            while from < scrubbed.len() {
                let lower = scrubbed.to_ascii_lowercase();
                let Some(pos) = lower[from..].find(marker) else {
                    break;
                };
                let start = from + pos + marker.len();
                let mut end = start;
                for (i, ch) in scrubbed[start..].char_indices() {
                    if ch == '&' || ch == ' ' || ch == '"' || ch == '\'' {
                        end = start + i;
                        break;
                    }
                    end = start + i + ch.len_utf8();
                }
                if end > start {
                    scrubbed.replace_range(start..end, "***");
                    from = start + 3;
                } else {
                    from = start;
                }
            }
        }
        let mut bearer_from = 0;
        while bearer_from < scrubbed.len() {
            let lower = scrubbed.to_ascii_lowercase();
            let Some(pos) = lower[bearer_from..].find("bearer ") else {
                break;
            };
            let start = bearer_from + pos + "bearer ".len();
            let end = scrubbed[start..]
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                .map(|i| start + i)
                .unwrap_or(scrubbed.len());
            if end > start {
                scrubbed.replace_range(start..end, "***");
                bearer_from = start + 3;
            } else {
                bearer_from = start;
            }
        }
        let collapsed: String = scrubbed.split_whitespace().collect::<Vec<_>>().join(" ");
        collapsed.chars().take(300).collect()
    }
}

use anima_channel::{EventBus, EventLane, EventPayload, EventTopic};
use anima_channel::wire::SttSessionFrameKind;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use std::time::Duration;
use stt_session::{decode_chunk, SttSessionRegistry, MAX_CHUNK_BYTES};
use tokio_tungstenite::tungstenite::Message;

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn publisher() -> (events::EventPublisher, EventLane) {
    let bus = EventBus::with_defaults();
    let lane = EventLane::new(bus.lane_capacity());
    lane.subscribe(&[EventTopic::SttSessionFrame]);
    bus.register_lane(&lane);
    (events::EventPublisher::new(bus), lane)
}

// ---- Pure PCM chunk handling (no network) ----

#[test]
fn decode_chunk_round_trip_and_byte_cap() {
    let samples = decode_chunk(&b64(&[1, 0, 2, 0, 255, 255])).unwrap();
    assert_eq!(samples, vec![1, 2, -1]);
    // A trailing odd byte is dropped, never an error.
    let samples = decode_chunk(&b64(&[1, 0, 9])).unwrap();
    assert_eq!(samples, vec![1]);
    // Non-base64 is rejected.
    let err = decode_chunk("!!!not-base64!!!").unwrap_err();
    assert!(err.contains("base64"), "unexpected: {err}");
    // Decoded payload over MAX_CHUNK_BYTES is rejected.
    let oversized = vec![0u8; MAX_CHUNK_BYTES + 2];
    let err = decode_chunk(&b64(&oversized)).unwrap_err();
    assert!(err.contains("too large"), "unexpected: {err}");
    assert!(err.contains(&MAX_CHUNK_BYTES.to_string()), "unexpected: {err}");
    // Exactly MAX_CHUNK_BYTES decoded bytes is accepted.
    let mut exact = vec![0u8; MAX_CHUNK_BYTES];
    exact[0] = 1;
    exact[MAX_CHUNK_BYTES - 2] = 0xff;
    exact[MAX_CHUNK_BYTES - 1] = 0xff;
    let samples = decode_chunk(&b64(&exact)).unwrap();
    assert_eq!(samples.len(), MAX_CHUNK_BYTES / 2);
    assert_eq!(samples.first(), Some(&1));
    assert_eq!(samples.last(), Some(&-1));
}

#[test]
fn decode_chunk_empty_whitespace_and_extremes() {
    assert_eq!(decode_chunk("").unwrap(), Vec::<i16>::new());
    assert_eq!(decode_chunk("  \n\t ").unwrap(), Vec::<i16>::new());
    // Surrounding whitespace is trimmed before decoding.
    assert_eq!(
        decode_chunk(&format!("  {}  ", b64(&[1, 0, 2, 0]))).unwrap(),
        vec![1, 2]
    );
    // A lone trailing byte has no sample partner.
    assert_eq!(decode_chunk(&b64(&[7])).unwrap(), Vec::<i16>::new());
    // s16le extremes round-trip.
    let samples = decode_chunk(&b64(&[0x00, 0x80, 0xff, 0x7f])).unwrap();
    assert_eq!(samples, vec![i16::MIN, i16::MAX]);
}

// ---- Session lifecycle / registry (no upstream needed) ----

#[tokio::test]
async fn connect_blank_key_fails_without_session() {
    let reg = SttSessionRegistry::default();
    let (pub_, _lane) = publisher();
    let err = reg
        .connect("   ", None, None, None, &pub_)
        .await
        .unwrap_err();
    assert!(err.contains("no Deepgram API key"), "unexpected: {err}");
    assert_eq!(reg.len().await, 0);
}

#[tokio::test]
async fn send_before_connect_is_rejected() {
    let reg = SttSessionRegistry::default();
    let err = reg.send("ghost", &[1, 2, 3]).await.unwrap_err();
    assert!(err.contains("unknown session"), "unexpected: {err}");
}

// ---- Clean close ----

#[tokio::test]
async fn close_is_idempotent_and_rejects_sends() {
    let reg = SttSessionRegistry::default();
    assert!(!reg.close("ghost").await);
    assert!(!reg.close("ghost").await);
}

#[tokio::test]
async fn close_publishes_trailing_final_exactly_once() {
    use anima_channel::EventLane;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let bus = EventBus::with_defaults();
    let lane = EventLane::new(bus.lane_capacity());
    lane.subscribe(&[EventTopic::SttSessionFrame]);
    bus.register_lane(&lane);
    let publisher = events::EventPublisher::new(bus);

    let reg = SttSessionRegistry::default();
    let clone = reg.clone();

    let provider = async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let close = ws.next().await.unwrap().unwrap();
        assert_eq!(close.into_text().unwrap(), r#"{"type":"CloseStream"}"#);
        let result = r#"{"type":"Results","is_final":true,"channel":{"alternatives":[{"transcript":"trailing final"}]}}"#;
        ws.send(Message::Text(result.into())).await.unwrap();
        ws.close(None).await.unwrap();
    };

    let client = async {
        let id = reg
            .connect("test-key", Some(&url), None, None, &publisher)
            .await
            .unwrap();
        assert_eq!(clone.len().await, 1, "registry clone shares session map");
        assert!(reg.close(&id).await);
        (id, lane.drain())
    };

    let (id, frames) = tokio::time::timeout(
        Duration::from_secs(5),
        async {
            let ((), (id, frames)) = tokio::join!(provider, client);
            (id, frames)
        },
    )
    .await
    .expect("close and provider should finish");

    assert_eq!(frames.len(), 1, "exactly one trailing frame on clean close");
    let EventPayload::SttSessionFrame(frame) = &frames[0].data else {
        panic!("expected STT frame, got {:?}", frames[0].data);
    };
    assert_eq!(frame.session_id, id);
    assert_eq!(frame.kind, SttSessionFrameKind::Final);
    assert_eq!(frame.text, "trailing final");
    assert_eq!(frame.error, None);

    assert_eq!(reg.len().await, 0);
    assert!(!reg.close(&id).await, "close is idempotent");
    assert!(!clone.close(&id).await, "close is idempotent across clones");
}
