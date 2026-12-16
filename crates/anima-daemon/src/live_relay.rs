// SPDX-License-Identifier: MIT

//! Daemon Gemini Live Bidi relay (`live_session.*`, leg-1).
//!
//! State model: one registry per handler map, keyed by the client-chosen
//! relay `sessionId`. Each session owns one upstream
//! `wss://generativelanguage.googleapis.com/...BidiGenerateContent`
//! connection opened with the daemon-held Google key (never a
//! client-supplied one). A reader task forwards every upstream text frame
//! verbatim onto the daemon event bus as `live_session.frame` events;
//! `live_session.send` forwards one client message verbatim upstream.
//!
//! The registry is bounded and sessions expire after
//! [`SESSION_TTL`] of inactivity, swept on every mutating call. There is
//! no per-connection teardown hook in `anima-channel` (renderer handlers
//! are connection-agnostic), so a disconnected client's session dies by
//! TTL rather than instantly; `live_session.close` is the explicit path.
//! The upstream socket is split: the writer half lives in the registry
//! behind a mutex, the reader half in a spawned task that also owns the
//! `inlet` shutdown signal so close exits the reader promptly.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Mutex, Notify};
use tokio_tungstenite::tungstenite::Message;

use crate::events::EventPublisher;

/// Gemini Live Bidi endpoint (the deleted TS client's `GEMINI_LIVE_WS_BASE`,
/// `packages/stage-ui/src/stores/modules/gemini-live-seams.ts:6`).
pub const LIVE_WS_BASE: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContent";

/// Hard cap on simultaneous relay sessions per handler map.
pub const MAX_LIVE_SESSIONS: usize = 8;
/// Idle lifetime of a relay session; swept lazily on mutating calls.
pub const SESSION_TTL: Duration = Duration::from_secs(15 * 60);
/// Deadline for the upstream WSS handshake.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

type UpstreamWriter = futures_util::stream::SplitSink<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    Message,
>;

struct LiveSession {
    writer: Arc<Mutex<UpstreamWriter>>,
    inlet: Arc<Notify>,
    last_used: std::time::Instant,
}

/// Shared relay registry. Cloneable; all clones share one session map.
#[derive(Clone, Default)]
pub struct LiveRelayRegistry {
    sessions: Arc<Mutex<HashMap<String, LiveSession>>>,
}

impl LiveRelayRegistry {
    /// Open an upstream Bidi session for `session_id`.
    ///
    /// Fails cleanly (typed `String` error, no panic) when `api_key` is
    /// blank, the session cap is reached, the handshake fails/times out,
    /// or the optional `setup` frame cannot be sent. Re-connecting an
    /// existing id replaces the old session. The published `api_key`
    /// never appears in error text: upstream errors are scrubbed through
    /// the same `key=` marker list the provider surface uses.
    pub async fn connect(
        &self,
        session_id: &str,
        api_key: &str,
        setup: Option<String>,
        publisher: &EventPublisher,
    ) -> Result<(), String> {
        let api_key = api_key.trim();
        if api_key.is_empty() {
            return Err(
                "live_session: no Google API key configured; save a `google-generative-ai` provider with an apiKey (providers.save) and retry"
                    .to_string(),
            );
        }
        let endpoint = format!("{LIVE_WS_BASE}?key={api_key}");
        let request =
            tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
                endpoint.as_str(),
            )
            .map_err(|e| format!("live_session: invalid upstream endpoint: {e}"))?;
        let connect = tokio_tungstenite::connect_async(request);
        let (stream, _response) = match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
            Ok(Ok(pair)) => pair,
            Ok(Err(e)) => {
                return Err(format!(
                    "live_session: upstream connect failed: {}",
                    scrub_key(&e.to_string())
                ));
            }
            Err(_) => {
                return Err(format!(
                    "live_session: upstream connect timed out after {CONNECT_TIMEOUT:?}"
                ));
            }
        };
        let (writer_half, reader_half) = stream.split();
        let writer = Arc::new(Mutex::new(writer_half));
        let inlet = Arc::new(Notify::new());

        // Optional setup frame goes first, before the session is visible,
        // so a failed setup cannot leave a half-open relay behind.
        if let Some(frame) = setup {
            let mut guard = writer.lock().await;
            guard.send(Message::Text(frame)).await.map_err(|e| {
                format!(
                    "live_session: setup send failed: {}",
                    scrub_key(&e.to_string())
                )
            })?;
        }

        let mut replaced;
        {
            let mut sessions = self.sessions.lock().await;
            self.sweep_locked(&mut sessions);
            replaced = sessions.remove(session_id);
            if sessions.len() >= MAX_LIVE_SESSIONS {
                if let Some(old) = replaced.take() {
                    sessions.insert(session_id.to_string(), old);
                }
                return Err(format!(
                    "live_session: too many concurrent sessions (max {MAX_LIVE_SESSIONS}); close one and retry"
                ));
            }
            sessions.insert(
                session_id.to_string(),
                LiveSession {
                    writer: Arc::clone(&writer),
                    inlet: Arc::clone(&inlet),
                    last_used: std::time::Instant::now(),
                },
            );
        }
        if let Some(old) = replaced {
            close_writer(&old.writer, &old.inlet).await;
        }

        // Reader task: forward every upstream text frame verbatim onto the
        // daemon bus; exit on close signal, upstream close, or error.
        let publisher = publisher.clone();
        let session_id = session_id.to_string();
        let mut reader = reader_half;
        let inlet_task = Arc::clone(&inlet);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = inlet_task.notified() => break,
                    next = reader.next() => {
                        match next {
                            Some(Ok(Message::Text(text))) => {
                                publisher.live_session_frame(session_id.clone(), text);
                            }
                            Some(Ok(Message::Close(_))) | None => break,
                            Some(Ok(_)) => {}
                            Some(Err(e)) => {
                                publisher.live_session_frame(
                                    session_id.clone(),
                                    serde_json::json!({ "error": scrub_key(&e.to_string()) }).to_string(),
                                );
                                break;
                            }
                        }
                    }
                }
            }
        });
        Ok(())
    }

    /// Forward one client message verbatim upstream.
    ///
    /// `Err` when no session exists for `session_id` (send-before-connect)
    /// or the upstream write fails (the dead session is evicted then).
    pub async fn send(&self, session_id: &str, message: &str) -> Result<(), String> {
        let writer = {
            let mut sessions = self.sessions.lock().await;
            self.sweep_locked(&mut sessions);
            match sessions.get_mut(session_id) {
                Some(session) => {
                    session.last_used = std::time::Instant::now();
                    Arc::clone(&session.writer)
                }
                None => {
                    return Err(format!(
                        "live_session: unknown session `{session_id}`; call live_session.connect first"
                    ));
                }
            }
        };
        let mut guard = writer.lock().await;
        match guard.send(Message::Text(message.to_string())).await {
            Ok(()) => Ok(()),
            Err(e) => {
                drop(guard);
                self.close(session_id).await;
                Err(format!(
                    "live_session: upstream send failed: {}",
                    scrub_key(&e.to_string())
                ))
            }
        }
    }

    /// Tear down one session. Idempotent: returns whether a session
    /// actually existed.
    pub async fn close(&self, session_id: &str) -> bool {
        let removed = {
            let mut sessions = self.sessions.lock().await;
            sessions.remove(session_id)
        };
        match removed {
            Some(session) => {
                close_writer(&session.writer, &session.inlet).await;
                true
            }
            None => false,
        }
    }

    /// Number of live sessions (diagnostics/tests).
    #[cfg(test)]
    pub async fn len(&self) -> usize {
        self.sessions.lock().await.len()
    }

    /// Drop sessions idle past [`SESSION_TTL`], closing their upstreams.
    fn sweep_locked(&self, sessions: &mut HashMap<String, LiveSession>) {
        let now = std::time::Instant::now();
        let expired: Vec<String> = sessions
            .iter()
            .filter(|(_, s)| now.duration_since(s.last_used) >= SESSION_TTL)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            if let Some(session) = sessions.remove(&id) {
                let writer = session.writer;
                let inlet = session.inlet;
                tokio::spawn(async move {
                    close_writer(&writer, &inlet).await;
                });
            }
        }
    }
}

async fn close_writer(writer: &Arc<Mutex<UpstreamWriter>>, inlet: &Arc<Notify>) {
    inlet.notify_waiters();
    let mut guard = writer.lock().await;
    let _ = guard.send(Message::Close(None)).await;
    let _ = guard.flush().await;
}

/// Scrub a credential out of an upstream error string. Mirrors the
/// `key=` marker list in `core::sanitize_provider_error`: Gemini puts the
/// key in the URL query, and tungstenite errors can embed the URL.
fn scrub_key(text: &str) -> String {
    let mut out = text.to_string();
    // NOTICE: scan left-to-right with a cursor. Re-scanning from the start
    // after `key=` -> `key=***` loops forever (the marker survives its own
    // redaction), which the core sanitizer avoids by advancing past each
    // replacement.
    for marker in ["key=", "apikey=", "api_key=", "token=", "access_token="] {
        let mut from = 0;
        while from < out.len() {
            let Some(pos) = out[from..].find(marker) else {
                break;
            };
            let start = from + pos + marker.len();
            let end = out[start..]
                .find(|c: char| c.is_whitespace() || c == '&' || c == '"' || c == '\'')
                .map(|i| start + i)
                .unwrap_or(out.len());
            out.replace_range(start..end, "***");
            from = start + 3;
        }
    }
    out.chars().take(512).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> LiveRelayRegistry {
        LiveRelayRegistry::default()
    }

    fn publisher() -> EventPublisher {
        EventPublisher::new(anima_channel::EventBus::with_defaults())
    }

    #[tokio::test]
    async fn connect_with_blank_key_fails_cleanly_without_a_session() {
        let reg = registry();
        let err = reg
            .connect("s1", "   ", None, &publisher())
            .await
            .unwrap_err();
        assert!(err.contains("no Google API key"), "unexpected error: {err}");
        assert_eq!(reg.len().await, 0);
    }

    #[tokio::test]
    async fn send_before_connect_is_rejected() {
        let reg = registry();
        let err = reg.send("ghost", "{}").await.unwrap_err();
        assert!(err.contains("unknown session"), "unexpected error: {err}");
    }

    #[tokio::test]
    async fn close_is_idempotent() {
        let reg = registry();
        assert!(!reg.close("ghost").await);
        assert!(!reg.close("ghost").await);
    }

    #[test]
    fn scrub_key_hides_url_query_credentials() {
        let scrubbed = scrub_key("handshake failed with url ?key=SECRET123&x=1");
        assert!(!scrubbed.contains("SECRET123"), "key leaked: {scrubbed}");
        assert!(scrubbed.contains("key=***"));
    }

    #[test]
    fn scrub_key_redacts_other_markers_and_repeated_secrets_at_end_of_string() {
        // Upstream errors embed the credential in varied query params, often
        // last (no `&`/quote terminator), and may repeat the same secret.
        let scrubbed =
            scrub_key("failed token=TOKENSECRET1 next api_key=KEYSECRET2 retry key=KEYSECRET2");
        for secret in ["TOKENSECRET1", "KEYSECRET2"] {
            assert!(!scrubbed.contains(secret), "credential leaked: {scrubbed}");
        }
        assert!(
            scrubbed.contains("token=***"),
            "unexpected scrub: {scrubbed}"
        );
        assert!(
            scrubbed.ends_with("key=***"),
            "unexpected scrub: {scrubbed}"
        );
    }
}

#[cfg(test)]
mod tdd_w048_tests {
    use super::*;

    fn publisher() -> EventPublisher {
        EventPublisher::new(anima_channel::EventBus::with_defaults())
    }

    /// Build a loopback tungstenite pair, register its client writer half
    /// as a fake session, and return the server (peer) half.
    async fn insert_fake_session(
        reg: &LiveRelayRegistry,
        id: &str,
        last_used: std::time::Instant,
    ) -> tokio_tungstenite::WebSocketStream<tokio::net::TcpStream> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accept = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            tokio_tungstenite::accept_async(stream).await.unwrap()
        });
        let (client, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/"))
            .await
            .unwrap();
        let peer = accept.await.unwrap();
        let (writer_half, _reader_half) = client.split();
        reg.sessions.lock().await.insert(
            id.to_string(),
            LiveSession {
                writer: Arc::new(Mutex::new(writer_half)),
                inlet: Arc::new(Notify::new()),
                last_used,
            },
        );
        peer
    }

    async fn next_message(
        peer: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    ) -> Message {
        tokio::time::timeout(Duration::from_secs(2), peer.next())
            .await
            .expect("peer frame timed out")
            .expect("peer stream ended")
            .unwrap()
    }

    #[test]
    fn scrub_redacts_quoted_secret_values_for_all_marker_spellings() {
        let scrubbed = scrub_key(
            "\"apikey=SECRET_A\" access_token=SECRET_B' token=SECRET_C key=SECRET_D api_key=SECRET_E",
        );
        for secret in ["SECRET_A", "SECRET_B", "SECRET_C", "SECRET_D", "SECRET_E"] {
            assert!(!scrubbed.contains(secret), "credential leaked: {scrubbed}");
        }
        for marker in ["apikey=***", "access_token=***", "token=***", "key=***", "api_key=***"] {
            assert!(scrubbed.contains(marker), "missing {marker} in {scrubbed}");
        }
    }

    #[test]
    fn scrub_handles_empty_marker_repeated_markers_and_clean_text() {
        assert_eq!(scrub_key(""), "");
        assert_eq!(scrub_key("plain error, no credentials"), "plain error, no credentials");
        assert_eq!(scrub_key("tail key="), "tail key=***");
        assert_eq!(scrub_key("key=&next=1"), "key=***&next=1");
        let scrubbed = scrub_key("key=FIRSTSECRET key=SECONDSECRET end");
        assert!(!scrubbed.contains("FIRSTSECRET"), "leaked: {scrubbed}");
        assert!(!scrubbed.contains("SECONDSECRET"), "leaked: {scrubbed}");
        assert_eq!(scrubbed, "key=*** key=*** end");
    }

    #[test]
    fn scrub_truncates_output_to_512_chars() {
        let scrubbed = scrub_key(&format!("key=TOPSECRET {}", "x".repeat(600)));
        assert!(!scrubbed.contains("TOPSECRET"), "leaked: {scrubbed}");
        assert_eq!(scrubbed.chars().count(), 512);
        assert_eq!(scrub_key(&"y".repeat(600)).chars().count(), 512);
    }

    #[test]
    fn relay_constants_pin_endpoint_cap_and_timeouts() {
        assert!(LIVE_WS_BASE.starts_with("wss://generativelanguage.googleapis.com/"));
        assert!(LIVE_WS_BASE.contains("BidiGenerateContent"));
        assert_eq!(MAX_LIVE_SESSIONS, 8);
        assert_eq!(SESSION_TTL, Duration::from_secs(15 * 60));
        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(15));
    }

    #[tokio::test]
    async fn connect_rejects_blank_api_key_variants_without_registering() {
        let reg = LiveRelayRegistry::default();
        for key in ["", " ", " \t\n "] {
            let err = reg.connect("s", key, None, &publisher()).await.unwrap_err();
            assert!(err.contains("no Google API key"), "key {key:?}: {err}");
        }
        assert_eq!(reg.len().await, 0);
    }

    #[tokio::test]
    async fn cloned_registry_shares_sessions_and_clone_close_sends_close_frame() {
        let reg = LiveRelayRegistry::default();
        let clone = reg.clone();
        let mut peer = insert_fake_session(
            &reg,
            "shared",
            std::time::Instant::now() - Duration::from_secs(1),
        )
        .await;
        assert_eq!(reg.len().await, 1);
        assert_eq!(clone.len().await, 1);
        assert!(clone.close("shared").await);
        assert_eq!(reg.len().await, 0);
        assert!(!clone.close("shared").await);
        assert!(
            matches!(next_message(&mut peer).await, Message::Close(_)),
            "expected a Close frame from close_writer"
        );
    }

    #[tokio::test]
    async fn send_forwards_verbatim_and_refreshes_last_used() {
        let reg = LiveRelayRegistry::default();
        let old = std::time::Instant::now() - Duration::from_secs(120);
        let mut peer = insert_fake_session(&reg, "s1", old).await;
        reg.send("s1", "{\"setup\":true} key=client-supplied-not-scrubbed")
            .await
            .unwrap();
        match next_message(&mut peer).await {
            Message::Text(text) => {
                assert_eq!(text, "{\"setup\":true} key=client-supplied-not-scrubbed")
            }
            other => panic!("expected Text frame, got {other:?}"),
        }
        let sessions = reg.sessions.lock().await;
        let session = sessions.get("s1").expect("session retained after send");
        assert!(session.last_used > old, "last_used not refreshed on send");
    }

    #[tokio::test]
    async fn send_failure_evicts_dead_session() {
        let reg = LiveRelayRegistry::default();
        let peer = insert_fake_session(
            &reg,
            "dead",
            std::time::Instant::now() - Duration::from_secs(1),
        )
        .await;
        drop(peer);
        let payload = "x".repeat(65536);
        let mut failure = None;
        for _ in 0..64 {
            match reg.send("dead", &payload).await {
                Ok(()) => {}
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
        }
        let err = failure.expect("send to a dropped peer must eventually fail");
        assert!(err.contains("upstream send failed"), "unexpected error: {err}");
        assert_eq!(reg.len().await, 0, "dead session must be evicted after send failure");
    }

    #[tokio::test]
    async fn sweep_on_send_retains_fresh_and_evicts_expired_sessions() {
        let reg = LiveRelayRegistry::default();
        let now = std::time::Instant::now();
        let _expired_peer = insert_fake_session(
            &reg,
            "stale",
            now - SESSION_TTL - Duration::from_secs(1),
        )
        .await;
        let mut fresh_peer =
            insert_fake_session(&reg, "fresh", now - Duration::from_secs(1)).await;
        assert_eq!(reg.len().await, 2);
        // `send` sweeps first: the expired session is dropped, the fresh
        // one still forwards.
        reg.send("fresh", "ping").await.unwrap();
        assert_eq!(reg.len().await, 1);
        match next_message(&mut fresh_peer).await {
            Message::Text(text) => assert_eq!(text, "ping"),
            other => panic!("expected Text frame, got {other:?}"),
        }
        let err = reg.send("stale", "ping").await.unwrap_err();
        assert!(err.contains("unknown session"), "unexpected error: {err}");
    }
}
