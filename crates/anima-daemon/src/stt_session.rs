// SPDX-License-Identifier: MIT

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
/// Total budget for queueing CloseStream and draining provider events.
const CLOSE_GRACE: Duration = Duration::from_secs(1);

/// One live streaming session: the upstream stream plus lifecycle stamps.
struct SttSession {
    stream: SttStream,
    forwarder: tokio::task::JoinHandle<()>,
    created: Instant,
    last_used: Instant,
}

impl SttSession {
    async fn finish(mut self) {
        // finish() only queues CloseStream. Join the forwarder so a trailing
        // final is on the bus before the close RPC can acknowledge shutdown.
        let drain = async {
            let _ = self.stream.finish().await;
            let _ = (&mut self.forwarder).await;
        };
        if tokio::time::timeout(CLOSE_GRACE, drain).await.is_err() {
            self.forwarder.abort();
            let _ = (&mut self.forwarder).await;
        }
    }
}

impl Drop for SttSession {
    fn drop(&mut self) {
        // Dropping the registry or cancelling close must not detach the task.
        self.forwarder.abort();
    }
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
            let publisher = publisher.clone();
            let forwarder_id = session_id.clone();
            let forwarder = tokio::spawn(async move {
                loop {
                    match events_rx.recv().await {
                        Ok(event) => publish(&publisher, &forwarder_id, event),
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
            let now = Instant::now();
            sessions.insert(
                session_id.clone(),
                SttSession {
                    stream,
                    forwarder,
                    created: now,
                    last_used: now,
                },
            );
        }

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
                    dead.finish().await;
                }
                Err(format!("stt_session: upstream send failed: {}", scrub(&e)))
            }
        }
    }

    /// Tear down one session. Idempotent: returns whether a session
    /// actually existed. Reject new sends immediately, then drain trailing
    /// events outside the registry lock for up to one second.
    pub async fn close(&self, session_id: &str) -> bool {
        let removed = {
            let mut sessions = self.sessions.lock().await;
            sessions.remove(session_id)
        };
        match removed {
            Some(session) => {
                session.finish().await;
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
            tokio::spawn(session.finish());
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
            cap_text_owned(text),
            None,
        ),
        SttEvent::Final { text } => publisher.stt_session_frame(
            session_id,
            anima_channel::wire::SttSessionFrameKind::Final,
            cap_text_owned(text),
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
fn cap_text_owned(mut text: String) -> String {
    if text.len() <= MAX_TEXT_BYTES {
        return text;
    }
    let mut end = MAX_TEXT_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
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
    fn decode_chunk_at_exact_byte_cap_is_accepted() {
        let mut bytes = vec![0u8; MAX_CHUNK_BYTES];
        bytes[0] = 1;
        bytes[MAX_CHUNK_BYTES - 2] = 0xff;
        bytes[MAX_CHUNK_BYTES - 1] = 0xff;
        let samples = decode_chunk(&b64(&bytes)).unwrap();
        assert_eq!(samples.len(), MAX_CHUNK_BYTES / 2);
        assert_eq!(samples.first(), Some(&1));
        assert_eq!(samples.last(), Some(&-1));
        assert!(samples[1..samples.len() - 1].iter().all(|&s| s == 0));
    }

    #[test]
    fn cap_text_respects_byte_cap_on_char_boundary() {
        let long = "é".repeat(MAX_TEXT_BYTES);
        let capped = cap_text_owned(long);
        assert!(capped.len() <= MAX_TEXT_BYTES, "len {}", capped.len());
        assert!(capped.is_char_boundary(capped.len()));
        assert_eq!(cap_text_owned("short".to_owned()), "short");
    }

    #[test]
    fn unicode_transcript_budget_keeps_whole_characters() {
        // 猫 is 3 bytes, 🐱 is 4 bytes: a split straddling the byte budget
        // must drop the whole character, never emit a partial one.
        let filler = MAX_TEXT_BYTES - 2;
        let text = format!("{}猫🐱tail", "a".repeat(filler));
        let capped = cap_text_owned(text);
        assert_eq!(capped.len(), filler);
        assert!(capped.len() <= MAX_TEXT_BYTES);
        assert!(capped.is_char_boundary(capped.len()));
        assert_eq!(capped, "a".repeat(filler));
        assert!(capped.chars().all(|c| c == 'a'));

        let filler = MAX_TEXT_BYTES - 3;
        let text = format!("{}🐱tail", "b".repeat(filler));
        let capped = cap_text_owned(text);
        assert_eq!(capped.len(), filler);
        assert!(capped.is_char_boundary(capped.len()));
        assert_eq!(capped, "b".repeat(filler));
        assert!(capped.chars().all(|c| c == 'b'));

        // Exact fits are kept whole.
        let exact_cat = format!("{}猫", "a".repeat(MAX_TEXT_BYTES - 3));
        let capped = cap_text_owned(exact_cat.clone());
        assert_eq!(capped, exact_cat);
        assert_eq!(capped.chars().last(), Some('猫'));
        let exact_emoji = format!("{}🐱", "a".repeat(MAX_TEXT_BYTES - 4));
        let capped = cap_text_owned(exact_emoji.clone());
        assert_eq!(capped, exact_emoji);
        assert_eq!(capped.chars().last(), Some('🐱'));
        assert!(!capped.contains('\u{fffd}'));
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

    #[tokio::test]
    async fn close_publishes_trailing_final_exactly_once() {
        use anima_channel::{EventBus, EventLane, EventPayload, EventTopic};
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::{accept_async, tungstenite::Message};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let bus = EventBus::with_defaults();
        let lane = EventLane::new(bus.lane_capacity());
        lane.subscribe(&[EventTopic::SttSessionFrame]);
        bus.register_lane(&lane);
        let publisher = EventPublisher::new(bus);

        let provider = async {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(socket).await.unwrap();
            let close = ws.next().await.unwrap().unwrap();
            assert_eq!(close.into_text().unwrap(), r#"{"type":"CloseStream"}"#);
            let result = r#"{"type":"Results","is_final":true,"channel":{"alternatives":[{"transcript":"trailing final"}]}}"#;
            ws.send(Message::Text(result.into())).await.unwrap();
            ws.close(None).await.unwrap();
        };
        let client = async {
            let reg = SttSessionRegistry::default();
            let id = reg
                .connect("test-key", Some(&url), None, None, &publisher)
                .await
                .unwrap();
            assert!(reg.close(&id).await);
            (id, lane.drain())
        };
        let ((), (id, frames)) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(provider, client)
        })
        .await
        .expect("provider and forwarder should finish");
        assert_eq!(frames.len(), 1);
        let EventPayload::SttSessionFrame(frame) = &frames[0].data else {
            panic!("expected STT frame");
        };
        assert_eq!(frame.session_id, id);
        assert_eq!(frame.kind, anima_channel::wire::SttSessionFrameKind::Final);
        assert_eq!(frame.text, "trailing final");
    }

    #[tokio::test]
    async fn close_rejects_sends_while_waiting_for_a_stalled_provider() {
        use futures_util::StreamExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let reg = SttSessionRegistry::default();
        let publisher = publisher();
        let (id, mut ws) = tokio::join!(
            reg.connect("test-key", Some(&url), None, None, &publisher),
            async {
                let (socket, _) = listener.accept().await.unwrap();
                tokio_tungstenite::accept_async(socket).await.unwrap()
            }
        );
        let id = id.unwrap();
        let close = reg.close(&id);
        tokio::pin!(close);
        tokio::time::timeout(Duration::from_secs(3), async {
            tokio::select! {
                _ = &mut close => panic!("close returned before provider flush"),
                message = ws.next() => {
                    assert_eq!(message.unwrap().unwrap().into_text().unwrap(), r#"{"type":"CloseStream"}"#);
                }
            }
            assert!(reg.send(&id, &[1]).await.unwrap_err().contains("unknown session"));
            // Keep the socket open without acknowledging the close handshake.
            assert!(close.await);
            assert!(!reg.close(&id).await);
        })
        .await
        .expect("stalled provider must not block shutdown");
    }
}

#[cfg(test)]
mod tdd_w049_tests {
    use super::*;
    use base64::Engine;
    use futures_util::SinkExt;

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn publisher() -> EventPublisher {
        EventPublisher::new(anima_channel::EventBus::with_defaults())
    }

    #[test]
    fn decode_empty_whitespace_trim_and_i16_extremes() {
        assert_eq!(decode_chunk("").unwrap(), Vec::<i16>::new());
        assert_eq!(decode_chunk("  \n\t ").unwrap(), Vec::<i16>::new());
        // Surrounding whitespace is trimmed before decoding.
        assert_eq!(decode_chunk(&format!("  {}  ", b64(&[1, 0, 2, 0]))).unwrap(), vec![1, 2]);
        // A lone trailing byte has no sample partner and is dropped.
        assert_eq!(decode_chunk(&b64(&[7])).unwrap(), Vec::<i16>::new());
        // s16le extremes round-trip.
        let samples = decode_chunk(&b64(&[0x00, 0x80, 0xff, 0x7f])).unwrap();
        assert_eq!(samples, vec![i16::MIN, i16::MAX]);
    }

    #[test]
    fn decode_chunk_odd_byte_over_cap_is_rejected() {
        // MAX_CHUNK_BYTES + 1 decodes to an even sample count if the odd
        // byte were dropped first; the cap applies to decoded bytes.
        let oversized = vec![0u8; MAX_CHUNK_BYTES + 1];
        let err = decode_chunk(&b64(&oversized)).unwrap_err();
        assert!(err.contains("too large"), "unexpected: {err}");
        assert!(err.contains(&MAX_CHUNK_BYTES.to_string()), "unexpected: {err}");
        // One byte under the cap (odd) is accepted and drops the tail.
        let under = vec![0u8; MAX_CHUNK_BYTES - 1];
        let samples = decode_chunk(&b64(&under)).unwrap();
        assert_eq!(samples.len(), (MAX_CHUNK_BYTES - 1) / 2);
    }

    #[test]
    fn cap_text_exact_cap_and_one_over() {
        let exact = "a".repeat(MAX_TEXT_BYTES);
        let capped = cap_text_owned(exact.clone());
        assert_eq!(capped.len(), MAX_TEXT_BYTES);
        assert_eq!(capped, exact);
        let over = cap_text_owned("a".repeat(MAX_TEXT_BYTES + 1));
        assert_eq!(over.len(), MAX_TEXT_BYTES);
        assert!(over.chars().all(|c| c == 'a'));
        assert_eq!(cap_text_owned(String::new()), "");
    }

    #[test]
    fn expiry_just_under_ttl_and_age_caps_stays_alive() {
        let now = Instant::now();
        let just_under_ttl = now - (SESSION_TTL - Duration::from_secs(1));
        assert!(!is_expired(just_under_ttl, just_under_ttl, now));
        // Fresh activity does not save a session at the absolute cap,
        // but one second under it is still alive.
        let just_under_age = now - (MAX_SESSION_AGE - Duration::from_secs(1));
        assert!(!is_expired(just_under_age, now, now));
        assert!(!is_expired(just_under_age, just_under_ttl, now));
    }

    #[test]
    fn scrub_covers_bearer_token_control_chars_and_length_cap() {
        let scrubbed = scrub_str("Authorization: Bearer abc123secret rest");
        assert!(!scrubbed.contains("abc123secret"), "leaked: {scrubbed}");
        assert!(scrubbed.contains("***"), "unexpected: {scrubbed}");

        let scrubbed = scrub_str("fail\ntoken=toksecretvalue\tend");
        assert!(!scrubbed.contains("toksecretvalue"), "leaked: {scrubbed}");
        assert!(!scrubbed.contains('\n') && !scrubbed.contains('\t'), "control leaked: {scrubbed:?}");
        assert!(scrubbed.contains("***"), "unexpected: {scrubbed}");

        let long = scrub_str(&"a".repeat(400));
        assert_eq!(long.chars().count(), 300);
        assert!(long.chars().all(|c| c == 'a'));
    }

    #[test]
    fn scrub_stt_error_variants_hide_secrets() {
        let err = SttError::Provider {
            status: 401,
            body: "bad credential api_key=SECRET123".to_owned(),
        };
        let scrubbed = scrub(&err);
        assert!(!scrubbed.contains("SECRET123"), "leaked: {scrubbed}");
        assert!(scrubbed.contains("401"), "unexpected: {scrubbed}");
        assert!(scrubbed.contains("***"), "unexpected: {scrubbed}");

        let scrubbed = scrub(&SttError::WebSocket(" dial failed access_token=tok999&x=1".to_owned()));
        assert!(!scrubbed.contains("tok999"), "leaked: {scrubbed}");

        assert_eq!(scrub(&SttError::Finished), "stream is already finished");
    }

    #[test]
    fn publish_maps_interim_final_and_scrubbed_error_frames() {
        use anima_channel::{EventBus, EventLane, EventPayload, EventTopic};

        let bus = EventBus::with_defaults();
        let lane = EventLane::new(bus.lane_capacity());
        lane.subscribe(&[EventTopic::SttSessionFrame]);
        bus.register_lane(&lane);
        let publisher = EventPublisher::new(bus);

        publish(&publisher, "sess-1", SttEvent::Interim { text: "hel".to_owned() });
        publish(&publisher, "sess-1", SttEvent::Final { text: "x".repeat(MAX_TEXT_BYTES + 10) });
        publish(
            &publisher,
            "sess-1",
            SttEvent::Error { message: "upstream api_key=SECRET123 blew up".to_owned() },
        );

        let frames = lane.drain();
        assert_eq!(frames.len(), 3);
        let payloads: Vec<&EventPayload> = frames.iter().map(|f| &f.data).collect();

        let EventPayload::SttSessionFrame(frame) = payloads[0] else {
            panic!("expected interim frame, got {:?}", payloads[0]);
        };
        assert_eq!(frame.session_id, "sess-1");
        assert_eq!(frame.kind, anima_channel::wire::SttSessionFrameKind::Interim);
        assert_eq!(frame.text, "hel");
        assert_eq!(frame.error, None);

        let EventPayload::SttSessionFrame(frame) = payloads[1] else {
            panic!("expected final frame, got {:?}", payloads[1]);
        };
        assert_eq!(frame.kind, anima_channel::wire::SttSessionFrameKind::Final);
        assert_eq!(frame.text.len(), MAX_TEXT_BYTES);
        assert_eq!(frame.error, None);

        let EventPayload::SttSessionFrame(frame) = payloads[2] else {
            panic!("expected error frame, got {:?}", payloads[2]);
        };
        assert_eq!(frame.kind, anima_channel::wire::SttSessionFrameKind::Error);
        assert_eq!(frame.text, "");
        let message = frame.error.as_deref().expect("error frame carries scrubbed message");
        assert!(!message.contains("SECRET123"), "leaked: {message}");
        assert!(message.contains("***"), "unexpected: {message}");
    }

    #[tokio::test]
    async fn connect_to_closed_upstream_fails_without_creating_session() {
        // Bind then drop so the port is guaranteed closed (offline loopback).
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let url = format!("ws://{addr}");

        let reg = SttSessionRegistry::default();
        let err = tokio::time::timeout(
            Duration::from_secs(5),
            reg.connect("test-key", Some(&url), None, None, &publisher()),
        )
        .await
        .expect("refused upstream must fail fast, not hang")
        .unwrap_err();
        assert!(err.contains("upstream connect failed"), "unexpected error: {err}");
        assert_eq!(reg.len().await, 0);
    }

    #[tokio::test]
    async fn sweep_expires_backdated_session_on_send() {
        use futures_util::StreamExt;
        use tokio_tungstenite::{accept_async, tungstenite::Message};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let provider = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(socket).await.unwrap();
            let close = ws.next().await.unwrap().unwrap();
            assert_eq!(close.into_text().unwrap(), r#"{"type":"CloseStream"}"#);
            let _ = ws.send(Message::Close(None)).await;
            let _ = ws.close(None).await;
        });

        let reg = SttSessionRegistry::default();
        let id = reg.connect("test-key", Some(&url), None, None, &publisher()).await.unwrap();
        assert_eq!(reg.len().await, 1);

        {
            let mut sessions = reg.sessions.lock().await;
            let session = sessions.get_mut(&id).expect("session present");
            let past = Instant::now() - SESSION_TTL - Duration::from_secs(1);
            session.created = past;
            session.last_used = past;
        }

        let err = tokio::time::timeout(Duration::from_secs(3), reg.send(&id, &[1, 2]))
            .await
            .expect("send after sweep must not hang")
            .unwrap_err();
        assert!(err.contains("unknown session"), "unexpected error: {err}");
        assert_eq!(reg.len().await, 0);

        tokio::time::timeout(Duration::from_secs(3), provider)
            .await
            .expect("provider should observe CloseStream from swept session")
            .unwrap();
    }

    #[tokio::test]
    async fn registry_clone_shares_session_map_for_close() {
        use futures_util::StreamExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let provider = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
            let close = ws.next().await.unwrap().unwrap();
            assert_eq!(close.into_text().unwrap(), r#"{"type":"CloseStream"}"#);
            let _ = ws.close(None).await;
        });

        let reg = SttSessionRegistry::default();
        let clone = reg.clone();
        let id = tokio::time::timeout(
            Duration::from_secs(3),
            reg.connect("test-key", Some(&url), None, None, &publisher()),
        )
        .await
        .expect("loopback connect must finish")
        .unwrap();
        assert_eq!(clone.len().await, 1);

        assert!(clone.close(&id).await);
        assert_eq!(reg.len().await, 0);
        assert!(!reg.close(&id).await);
        assert!(!clone.close(&id).await);

        tokio::time::timeout(Duration::from_secs(3), provider)
            .await
            .expect("provider should observe CloseStream")
            .unwrap();
    }
}
