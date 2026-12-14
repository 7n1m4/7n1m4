// SPDX-License-Identifier: GPL-3.0-or-later

//! Daemon streaming-STT sessions (`stt_session.*`), mirroring the
//! `live_session.*` relay (`live_relay.rs`).
//!
//! State model: one registry per handler map. Each session owns one
//! [`anima_stt::SttStream`] opened against Deepgram with a daemon-held
//! provider key (never a client-supplied one). A forwarder task pumps
//! `SttEvent::Interim`/`Final` onto the daemon bus as `stt_session.frame`
//! events; `stt_session.send` forwards one base64 PCM16 chunk into the
//! stream. The session id is minted server-side (`uuid_v4`) — clients
//! never choose it.
//!
//! Bounds mirror the relay: at most [`MAX_STT_SESSIONS`] sessions, idle
//! expiry after [`SESSION_TTL`], plus an absolute [`MAX_SESSION_AGE`]
//! hard cap so an actively-fed session cannot live forever. Sessions are
//! swept lazily on every mutating call (there is no per-connection hook
//! in `anima-channel`); `stt_session.close` is the explicit teardown.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anima_stt::{DeepgramStreamingClient, SttError, SttEvent, SttStream};
use tokio::sync::{broadcast, Mutex};

use crate::events::EventPublisher;

/// Hard cap on simultaneous streaming-STT sessions per handler map.
pub const MAX_STT_SESSIONS: usize = 8;
/// Idle lifetime of a session; swept lazily on mutating calls.
pub const SESSION_TTL: Duration = Duration::from_secs(15 * 60);
/// Absolute session lifetime cap (4h), even while audio keeps flowing.
pub const MAX_SESSION_AGE: Duration = Duration::from_secs(4 * 60 * 60);
/// Default Deepgram provider-row id resolved when the client sends no hint.
pub const DEFAULT_PROVIDER_ID: &str = "deepgram-transcription";
// NOTE (E-H3, wave60): the daemon-local `DEFAULT_MODEL` copy is deleted.
// The gateway falls back to `anima_stt::stt::DEEPGRAM_DEFAULT_MODEL` — the
// single source of truth — so the daemon path and direct library users
// of `DeepgramStreamingClient` can never diverge.
/// Max decoded PCM bytes per `stt_session.send` chunk (64 KiB ≈ 2 s at
/// 16 kHz mono s16).
pub const MAX_CHUNK_BYTES: usize = 64 * 1024;
/// Max transcript bytes published per `stt_session.frame`.
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
/// Upstream handshake deadline.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// One live streaming session: the upstream stream plus lifecycle stamps.
struct SttSession {
    stream: SttStream,
    created: Instant,
    last_used: Instant,
}

/// Shared session registry. Cloneable; all clones share one session map.
#[derive(Clone, Default)]
pub struct SttSessionRegistry {
    sessions: Arc<Mutex<HashMap<String, SttSession>>>,
}

impl SttSessionRegistry {
    /// Open a Deepgram streaming session.
    ///
    /// Fails cleanly (typed `String` error, no panic) when `api_key` is
    /// blank, the session cap is reached, or the upstream handshake
    /// fails/times out. On success returns the server-minted session id
    /// and spawns the event forwarder that publishes
    /// `stt_session.frame` events. Upstream error text is scrubbed
    /// (`core::sanitize_provider_error`) before it can reach a client.
    pub async fn connect(
        &self,
        api_key: &str,
        base_url: Option<&str>,
        model: Option<&str>,
        language: Option<&str>,
        publisher: &EventPublisher,
    ) -> Result<String, String> {
        if api_key.trim().is_empty() {
            return Err(format!(
                "stt_session: no Deepgram API key configured; save a `{DEFAULT_PROVIDER_ID}` provider with an apiKey (providers.save) and retry"
            ));
        }
        let mut client =
            DeepgramStreamingClient::new(Some(api_key.to_string())).map_err(|e| scrub(&e))?;
        if let Some(base_url) = base_url.map(str::trim).filter(|s| !s.is_empty()) {
            client = client.with_base_url(base_url);
        }
        if let Some(model) = model.map(str::trim).filter(|s| !s.is_empty()) {
            client = client.with_model(model);
        }
        if let Some(language) = language.map(str::trim).filter(|s| !s.is_empty()) {
            client = client.with_language(language);
        }
        let stream = tokio::time::timeout(CONNECT_TIMEOUT, client.connect())
            .await
            .map_err(|_| "stt_session: upstream connect timed out".to_string())?
            .map_err(|e| format!("stt_session: upstream connect failed: {}", scrub(&e)))?;

        let session_id = format!("stt-{}", anima_channel::uuid::uuid_v4());
        let mut events_rx = stream.events.resubscribe();
        {
            let mut sessions = self.sessions.lock().await;
            sweep_locked(&mut sessions);
            if sessions.len() >= MAX_STT_SESSIONS {
                drop(sessions);
                let _ = stream.finish().await;
                return Err(format!(
                    "stt_session: too many concurrent sessions (max {MAX_STT_SESSIONS}); close one and retry"
                ));
            }
            let now = Instant::now();
            sessions.insert(
                session_id.clone(),
                SttSession {
                    stream,
                    created: now,
                    last_used: now,
                },
            );
        }

        // Forwarder: pump provider events onto the bus until the session
        // ends (registry entry removed by close/sweep) or the provider
        // closes the broadcast. The 1s poll bounds how long a closed
        // session's forwarder lingers when the provider stays silent.
        let publisher = publisher.clone();
        let forwarder_id = session_id.clone();
        let registry = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                        if !registry.contains(&forwarder_id).await {
                            break;
                        }
                    }
                    next = events_rx.recv() => {
                        match next {
                            Ok(event) => {
                                if !registry.contains(&forwarder_id).await {
                                    break;
                                }
                                publish(&publisher, &forwarder_id, event);
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });
        Ok(session_id)
    }

    /// Forward one decoded PCM chunk (s16le samples) into the session.
    ///
    /// `Err` when no session exists (send-before-connect, expired, or
    /// already closed) or the upstream write fails (the dead session is
    /// evicted, mirroring `live_session.send`). The send awaits while
    /// holding the map lock; the upstream writer is a bounded mpsc fed
    /// by its own task, so this cannot deadlock against the map, and it
    /// keeps per-session chunk order strict.
    pub async fn send(&self, session_id: &str, samples: &[i16]) -> Result<(), String> {
        let mut sessions = self.sessions.lock().await;
        sweep_locked(&mut sessions);
        let Some(session) = sessions.get_mut(session_id) else {
            return Err(format!(
                "stt_session: unknown session `{session_id}`; call stt_session.connect first"
            ));
        };
        session.last_used = Instant::now();
        match session.stream.send_pcm(samples).await {
            Ok(()) => Ok(()),
            Err(e) => {
                let dead = sessions.remove(session_id);
                drop(sessions);
                if let Some(dead) = dead {
                    let _ = dead.stream.finish().await;
                }
                Err(format!("stt_session: upstream send failed: {}", scrub(&e)))
            }
        }
    }

    /// Tear down one session. Idempotent: returns whether a session
    /// actually existed. Closing asks the provider to finish
    /// (`CloseStream`); trailing final events still publish.
    pub async fn close(&self, session_id: &str) -> bool {
        let removed = {
            let mut sessions = self.sessions.lock().await;
            sessions.remove(session_id)
        };
        match removed {
            Some(session) => {
                let _ = session.stream.finish().await;
                true
            }
            None => false,
        }
    }

    /// Whether a session currently exists (forwarder liveness check).
    async fn contains(&self, session_id: &str) -> bool {
        self.sessions.lock().await.contains_key(session_id)
    }

    /// Number of live sessions (diagnostics/tests).
    #[cfg(test)]
    pub async fn len(&self) -> usize {
        self.sessions.lock().await.len()
    }
}

/// True when a session is past its idle TTL or its absolute age cap.
fn is_expired(created: Instant, last_used: Instant, now: Instant) -> bool {
    now.duration_since(last_used) >= SESSION_TTL || now.duration_since(created) >= MAX_SESSION_AGE
}

/// Drop expired sessions, finishing their upstreams.
fn sweep_locked(sessions: &mut HashMap<String, SttSession>) {
    let now = Instant::now();
    let expired: Vec<String> = sessions
        .iter()
        .filter(|(_, s)| is_expired(s.created, s.last_used, now))
        .map(|(id, _)| id.clone())
        .collect();
    for id in expired {
        if let Some(session) = sessions.remove(&id) {
            let stream = session.stream;
            tokio::spawn(async move {
                let _ = stream.finish().await;
            });
        }
    }
}

/// One provider event → one bus frame. Error text is scrubbed and the
/// frame carries `kind: "error"` (never a credential-shaped leak);
/// interim/final text is byte-capped at [`MAX_TEXT_BYTES`].
fn publish(publisher: &EventPublisher, session_id: &str, event: SttEvent) {
    match event {
        SttEvent::Interim { text } => publisher.stt_session_frame(
            session_id,
            anima_channel::wire::SttSessionFrameKind::Interim,
            cap_text(&text),
            None,
        ),
        SttEvent::Final { text } => publisher.stt_session_frame(
            session_id,
            anima_channel::wire::SttSessionFrameKind::Final,
            cap_text(&text),
            None,
        ),
        SttEvent::Error { message } => publisher.stt_session_frame(
            session_id,
            anima_channel::wire::SttSessionFrameKind::Error,
            String::new(),
            Some(scrub_str(&message)),
        ),
    }
}

/// Truncate `text` to [`MAX_TEXT_BYTES`] on a char boundary.
fn cap_text(text: &str) -> String {
    if text.len() <= MAX_TEXT_BYTES {
        return text.to_string();
    }
    let mut end = MAX_TEXT_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Scrub a provider/transport error for the wire.
fn scrub(err: &SttError) -> String {
    crate::core::sanitize_provider_error(&err.to_string())
}

/// Scrub a raw provider message for the wire.
fn scrub_str(message: &str) -> String {
    crate::core::sanitize_provider_error(message)
}

/// Decode a base64 PCM16 chunk into s16le samples.
///
/// Pure and bounded: rejects non-base64 input and decoded payloads over
/// [`MAX_CHUNK_BYTES`]; a trailing odd byte is dropped (odd lengths are
/// not valid s16). Samples are 16 kHz mono s16le by wire contract.
pub fn decode_chunk(audio_b64: &str) -> Result<Vec<i16>, String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(audio_b64.trim())
        .map_err(|_| "stt_session: audio is not valid base64".to_string())?;
    if bytes.len() > MAX_CHUNK_BYTES {
        return Err(format!(
            "stt_session: audio chunk too large (max {MAX_CHUNK_BYTES} decoded bytes)"
        ));
    }
    let mut samples = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        samples.push(i16::from_le_bytes([pair[0], pair[1]]));
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn publisher() -> EventPublisher {
        EventPublisher::new(anima_channel::EventBus::with_defaults())
    }

    #[test]
    fn decode_chunk_round_trip_and_bounds() {
        let samples = decode_chunk(&b64(&[1, 0, 2, 0, 255, 255])).unwrap();
        assert_eq!(samples, vec![1, 2, -1]);
        // Odd trailing byte is dropped, not an error.
        let samples = decode_chunk(&b64(&[1, 0, 9])).unwrap();
        assert_eq!(samples, vec![1]);
        let err = decode_chunk("!!!not-base64!!!").unwrap_err();
        assert!(err.contains("base64"), "unexpected: {err}");
        let oversized = vec![0u8; MAX_CHUNK_BYTES + 2];
        let err = decode_chunk(&b64(&oversized)).unwrap_err();
        assert!(err.contains("too large"), "unexpected: {err}");
    }

    #[test]
    fn cap_text_respects_byte_cap_on_char_boundary() {
        let long = "é".repeat(MAX_TEXT_BYTES);
        let capped = cap_text(&long);
        assert!(capped.len() <= MAX_TEXT_BYTES, "len {}", capped.len());
        assert!(capped.is_char_boundary(capped.len()));
        assert_eq!(cap_text("short"), "short");
    }

    #[test]
    fn expiry_covers_idle_ttl_and_absolute_age() {
        let now = Instant::now();
        // Fresh session: not expired.
        assert!(!is_expired(now, now, now));
        // Idle past TTL (age also past TTL, but under the 4h cap only
        // matters when last_used is recent — covered next).
        assert!(is_expired(
            now - Duration::from_secs(16 * 60),
            now - SESSION_TTL,
            now
        ));
        // Recently used but older than the absolute cap: expired.
        assert!(is_expired(now - MAX_SESSION_AGE, now, now));
        // Recently created and used: alive.
        assert!(!is_expired(
            now - Duration::from_secs(60),
            now - Duration::from_secs(30),
            now
        ));
    }

    #[test]
    fn scrub_hides_credential_markers() {
        let scrubbed = scrub_str("connect failed api_key=SECRET123 retry");
        assert!(!scrubbed.contains("SECRET123"), "key leaked: {scrubbed}");
        assert!(scrubbed.contains("***"));
    }

    #[tokio::test]
    async fn connect_with_blank_key_fails_cleanly_without_a_session() {
        let reg = SttSessionRegistry::default();
        let err = reg
            .connect("   ", None, None, None, &publisher())
            .await
            .unwrap_err();
        assert!(
            err.contains("no Deepgram API key"),
            "unexpected error: {err}"
        );
        assert_eq!(reg.len().await, 0);
    }

    #[tokio::test]
    async fn send_before_connect_is_rejected() {
        let reg = SttSessionRegistry::default();
        let err = reg.send("ghost", &[1, 2, 3]).await.unwrap_err();
        assert!(err.contains("unknown session"), "unexpected error: {err}");
    }

    #[tokio::test]
    async fn close_is_idempotent() {
        let reg = SttSessionRegistry::default();
        assert!(!reg.close("ghost").await);
        assert!(!reg.close("ghost").await);
    }
}
