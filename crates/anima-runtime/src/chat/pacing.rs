// SPDX-License-Identifier: MIT

//! One explicitly reviewed utterance, owned by a single composer admission.

use super::{AdmissionState, Turn, TurnAdmission, TurnOutcome};
use crate::voice::{self, FillerTicket, VoiceRoute};
use crate::{RuntimeError, RuntimeHandle, Services};
use anima_core::cards::parse_card_json;
use anima_store::{CardRepo, StoredCard};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

pub(super) type Revision = [u8; 32];

// Timestamps alone can collide on consecutive edits. Do not retain the whole
// private document in either the review control or a completed turn.
pub(super) fn revision(card: &StoredCard) -> Revision {
    Sha256::new()
        .chain_update(card.created_at.to_le_bytes())
        .chain_update(card.updated_at.to_le_bytes())
        .chain_update(card.document.as_bytes())
        .finalize()
        .into()
}

/// A disclosure, not permission. Only moving this into a fresh admission can
/// authorize one additional synthesis on the reviewed profile and voice route.
pub struct FillerOffer {
    card: String,
    revision: Revision,
    route: VoiceRoute,
    text: String,
    delay: Duration,
    preparation: Duration,
    playback: Duration,
}

impl FillerOffer {
    /// Exact authored words to show before asking for permission.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Stop or a change of playback settings invalidates this disclosure.
    pub fn output_changed(&self) -> bool {
        self.route.output_changed()
    }

    pub(super) fn bind(
        self: Box<Self>,
        turn: &Turn,
        services: &Services,
        revision: Option<Revision>,
    ) {
        if self.card != turn.character_id
            || Some(self.revision) != revision
            || self.output_changed()
            || !self
                .route
                .handle
                .acquire()
                .is_ok_and(|owner| std::ptr::eq(&*owner, services))
        {
            return;
        }
        turn.pacing.get_or_init(|| {
            Box::new(Pacing {
                delay: self.delay,
                state: Mutex::new(Opportunity {
                    offer: Some(self),
                    ticket: None,
                    prefix: Some(String::new()),
                }),
            })
        });
    }
}

fn plain(text: &str) -> bool {
    // Restrict the disclosure itself, before rendering or any UST processing.
    // In particular a letter can still be an invisible Hangul filler.
    static PLAIN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\A[\p{L}\p{Nd} '’.,!?…。、！？\-&&[^\p{Default_Ignorable_Code_Point}]]+\z")
            .expect("plain spoken phrase")
    });
    text.len() <= 4 * 80
        && text.chars().count() <= 80
        && text.trim() == text
        && text.chars().any(char::is_alphanumeric)
        && PLAIN.is_match(text)
        && voice::filler_phrase(text)
}

fn budget(ms: Option<f64>, cap: u64) -> Option<Duration> {
    let ms = ms.unwrap_or(cap as f64).min(cap as f64) as u64;
    (ms > 0).then(|| Duration::from_millis(ms))
}

fn review(card: StoredCard, route: VoiceRoute) -> Option<FillerOffer> {
    let parsed = parse_card_json(card.document.as_bytes()).ok()?;
    let policy = parsed.airi_extension()?.acting.as_ref()?.pacing.as_ref()?;
    if !policy.enabled || policy.max_fillers_per_turn.is_some_and(|n| n < 1.) {
        return None;
    }
    let min = policy.arm_min_ms.unwrap_or(900.).max(900.);
    let max = policy.arm_max_ms.unwrap_or(3500.).min(3500.);
    if min > max {
        return None;
    }
    let preparation = budget(policy.max_filler_synthesis_budget_ms, 3200)?
        .min(budget(policy.max_synthesis_budget_ms, 3200)?);
    let playback = budget(policy.max_filler_duration_ms, 10_000)?;
    let phrase = policy
        .fillers
        .as_ref()?
        .iter()
        .find(|f| f.enabled && plain(&f.text))?;
    Some(FillerOffer {
        revision: revision(&card),
        card: card.id,
        route,
        text: phrase.text.clone(),
        delay: Duration::from_millis(1800_f64.clamp(min, max) as u64),
        preparation,
        playback,
    })
}

impl RuntimeHandle {
    /// Read one safe phrase without opening an engine or contacting a provider.
    /// Imported card settings never enable this by themselves.
    pub async fn review_filler(&self, card_id: &str) -> Result<Option<FillerOffer>, RuntimeError> {
        let route = self.voice_route().map_err(|_| RuntimeError::Closed)?;
        let id = card_id.to_owned();
        self.read(move |services| {
            let Ok(speech) = voice::saved_speech(services) else {
                return Ok(None);
            };
            let provider = if voice::is_virtual_provider(&speech.active_provider) {
                voice::selected_profile(&speech)
                    .and_then(|p| p.get("baseProvider")?.as_str())
                    .unwrap_or_default()
            } else {
                &speech.active_provider
            };
            if !speech.enabled
                || !(speech.output_volume > 0. && speech.output_volume <= 1.)
                || !crate::engines::engine_selection(provider).is_some_and(|(family, _)| {
                    family != "speech-noop" && crate::engines::speech_family(family)
                })
            {
                return Ok(None);
            }
            let card = CardRepo::new(services.core.db.clone()).get(&id)?;
            Ok(card
                .and_then(|card| review(card, route))
                .filter(|o| !o.output_changed()))
        })
        .await
    }
}

impl TurnAdmission {
    /// Consume the reviewed disclosure for this submission only, never a retry.
    pub fn with_filler(offer: FillerOffer) -> Self {
        Self(Arc::new(Mutex::new(AdmissionState::Reviewed(Box::new(
            offer,
        )))))
    }

    /// Revoke only this phrase, even during playback or after turn completion.
    pub fn cancel_filler(&self) {
        let mut state = self.state();
        match &*state {
            AdmissionState::Reviewed(_) => *state = AdmissionState::Pending,
            AdmissionState::Claimed(turn) => {
                if let Some(turn) = turn.upgrade() {
                    turn.cancel_filler();
                }
            }
            AdmissionState::Pending | AdmissionState::Cancelled => {}
        }
    }
}

impl Turn {
    pub(super) fn cancel_filler(&self) {
        if let Some(pacing) = self.pacing.get() {
            pacing.cancel();
        }
    }
}

pub(super) struct Pacing {
    delay: Duration,
    state: Mutex<Opportunity>,
}

struct Opportunity {
    offer: Option<Box<FillerOffer>>,
    ticket: Option<FillerTicket>,
    // Only retain an ambiguous leading fragment (e.g. a split ACT marker).
    prefix: Option<String>,
}

impl Opportunity {
    fn answer(&mut self) {
        self.offer = None;
        self.prefix = None;
        if let Some(ticket) = &self.ticket {
            ticket.cancel_if_unstarted();
        }
    }
}

impl Pacing {
    fn state(&self) -> MutexGuard<'_, Opportunity> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) async fn during<T>(
        &self,
        started: tokio::time::Instant,
        generation: impl Future<Output = T>,
    ) -> T {
        tokio::pin!(generation);
        tokio::select! {
            biased;
            result = &mut generation => return result,
            _ = tokio::time::sleep_until(started + self.delay) => {
                let mut state = self.state();
                if let Some(offer) = state.offer.take() {
                    state.ticket = offer.route.try_filler(offer.text, offer.preparation, offer.playback);
                }
            }
        }
        generation.await
    }

    pub(super) fn produced(&self, delta: &str) {
        let mut state = self.state();
        let Some(prefix) = &mut state.prefix else {
            return;
        };
        // Fail silent on oversized ambiguous input rather than retaining or
        // rescanning arbitrary model output. Reuse caption marker semantics.
        if delta.len() <= 1024 - prefix.len() {
            prefix.push_str(delta);
            if voice::caption_text(prefix)
                .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                .is_empty()
            {
                return;
            }
        }
        state.answer();
    }

    pub(super) fn finish(&self, outcome: TurnOutcome) {
        if outcome == TurnOutcome::Complete {
            self.state().answer();
        } else {
            self.cancel();
        }
    }

    fn cancel(&self) {
        let mut state = self.state();
        state.offer = None;
        state.prefix = None;
        if let Some(ticket) = state.ticket.take() {
            ticket.cancel();
        }
    }
}

impl Drop for Pacing {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::{Meter, Pcm, VoiceBackend, VoiceError, VoiceEvent, VoiceSettings};
    use crate::{ProfilePaths, Runtime};
    use anima_core::settings::SpeechSettings;
    use anima_llm::{ChatChunk, ChatProvider, ChatRequest, ChatStream, LlmError, ModelInfo, Role};
    use anima_types::ChatSendRequest;
    use async_trait::async_trait;
    use futures_util::stream;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::{mpsc, oneshot};
    use tokio::time::timeout;

    type Chunks = mpsc::UnboundedSender<Result<ChatChunk, LlmError>>;
    struct Provider(mpsc::UnboundedSender<Chunks>);

    #[async_trait]
    impl ChatProvider for Provider {
        fn id(&self) -> &str {
            "controlled"
        }

        async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
            Err(LlmError::Provider("no discovery".into()))
        }

        async fn stream(&self, request: ChatRequest) -> Result<ChatStream, LlmError> {
            if request.messages.iter().any(|m| m.role == Role::System) {
                return Err(LlmError::Provider("not a turn".into()));
            }
            let (tx, rx) = mpsc::unbounded_channel();
            self.0.send(tx).unwrap();
            if request
                .messages
                .iter()
                .any(|m| m.role == Role::User && m.content == "tie")
            {
                tokio::time::sleep(Duration::from_millis(1800)).await;
                return Err(LlmError::Provider("failed at the deadline".into()));
            }
            Ok(Box::pin(stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|item| (item, rx))
            })))
        }
    }

    struct Output {
        prepare: mpsc::UnboundedSender<(String, oneshot::Sender<Result<(), VoiceError>>)>,
        play: mpsc::UnboundedSender<Arc<AtomicBool>>,
        stopped: std::sync::mpsc::Sender<()>,
    }

    #[async_trait]
    impl VoiceBackend for Output {
        async fn settings(&self) -> Result<VoiceSettings, VoiceError> {
            Ok(VoiceSettings::default())
        }

        async fn synthesize(&self, text: &str) -> Result<Pcm, VoiceError> {
            let (tx, rx) = oneshot::channel();
            self.prepare.send((text.into(), tx)).unwrap();
            rx.await.unwrap()?;
            Ok(Pcm {
                samples: vec![0.1; 160],
                rate: 16000,
                channels: 1,
            })
        }

        async fn play(
            &self,
            _: Pcm,
            _: &VoiceSettings,
            cancel: Arc<AtomicBool>,
            _: Meter,
        ) -> Result<(), VoiceError> {
            self.play.send(cancel).unwrap();
            std::future::pending().await
        }

        fn event(&self, event: VoiceEvent) {
            if matches!(event, VoiceEvent::Stopped) {
                let _ = self.stopped.send(());
            }
        }
    }

    async fn next<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
        timeout(Duration::from_secs(1), rx.recv())
            .await
            .unwrap()
            .unwrap()
    }

    async fn observed(handle: &RuntimeHandle, id: &str, text: &str, outcome: Option<TurnOutcome>) {
        let mut sub = handle.subscribe_turn(id).await.unwrap();
        timeout(Duration::from_secs(1), async {
            while !sub
                .snapshot()
                .is_some_and(|s| s.text == text && s.outcome == outcome)
            {
                sub.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn reviewed_filler_follows_the_producer_not_the_view_and_never_becomes_a_turn() {
        let temporary = tempfile::tempdir().unwrap();
        let (provider, mut calls) = mpsc::unbounded_channel();
        let runtime = Runtime::open_with_providers(
            ProfilePaths::preview(temporary.path()).unwrap(),
            HashMap::from([(
                "controlled".into(),
                Arc::new(Provider(provider)) as Arc<dyn ChatProvider>,
            )]),
        )
        .unwrap();
        let handle = runtime.handle();
        handle
            .select_provider("controlled", "chat-model")
            .await
            .unwrap();
        handle
            .update::<SpeechSettings>(|s| {
                s.active_provider = "kokoro-local".into();
                s.enabled = true;
                s.output_volume = 1.;
            })
            .await
            .unwrap();
        let document = |name| {
            serde_json::json!({
                "name": name, "extensions": {"airi": {"acting": {"pacing": {
                    "enabled": true, "fillers": [{"enabled": true, "text": "Let me think."}]
                }}}}
            })
            .to_string()
        };
        let card = handle.create_card("Mira", document("Mira")).await.unwrap();
        let (prepare, mut prepared) = mpsc::unbounded_channel();
        let (play, mut playing) = mpsc::unbounded_channel();
        for case in [
            "fast",
            "tie",
            "stale",
            "decline",
            "preparing",
            "unavailable",
            "stop",
            "failure",
            "playing",
        ] {
            let session = handle
                .create_session_with_metadata(case, serde_json::json!({"characterId": card.id}))
                .await
                .unwrap();
            let id = session.id.as_str();
            let (stopped, stop_event) = std::sync::mpsc::channel();
            let output = Arc::new(Output {
                prepare: prepare.clone(),
                play: play.clone(),
                stopped,
            });
            let mut offer = handle.review_filler(&card.id).await.unwrap().unwrap();
            offer.route = offer.route.with_filler_backend(output.clone());
            let admission = TurnAdmission::with_filler(offer);
            if case == "stale" {
                handle
                    .update_card(&card.id, None, document("Renamed"))
                    .await
                    .unwrap();
            }
            let request = |trigger_only| ChatSendRequest {
                session_id: id.into(),
                content: if trigger_only {
                    String::new()
                } else {
                    case.into()
                },
                gen_ui: false,
                persona: None,
                attachments: vec![],
                tools_enabled: false,
                trigger_only,
                scene_hint: None,
            };
            let reply = handle
                .send_for_character(
                    request(false),
                    &card.id,
                    handle.history_revision(id).unwrap(),
                    None,
                    &admission,
                )
                .await
                .unwrap();
            let chunks = next(&mut calls).await;
            let send = |s: &str| chunks.send(Ok(ChatChunk::text(s))).unwrap();
            let mut prefix = "";
            if case == "fast" {
                send("Yes");
                observed(&handle, id, "Yes", None).await;
            } else if case == "decline" {
                admission.cancel_filler();
            } else if case == "preparing" {
                send(" <");
                send("|ACT:smile|>");
                prefix = " <|ACT:smile|>";
                observed(&handle, id, prefix, None).await;
            }
            assert!(timeout(Duration::from_millis(1700), prepared.recv())
                .await
                .is_err());
            let mut started = None;
            if matches!(case, "fast" | "tie" | "stale" | "decline") {
                assert!(timeout(Duration::from_millis(500), prepared.recv())
                    .await
                    .is_err());
            } else {
                let (text, mut release) = next(&mut prepared).await;
                assert_eq!(text, "Let me think.");
                match case {
                    "preparing" => {
                        send("Yes");
                        // No subscription or Rune frame is needed to halt synthesis.
                        timeout(Duration::from_millis(100), release.closed())
                            .await
                            .unwrap();
                    }
                    "unavailable" => release.send(Err(VoiceError::Unavailable)).unwrap(),
                    _ => {
                        release.send(Ok(())).unwrap();
                        started = Some(next(&mut playing).await);
                    }
                }
            }
            let expected = match case {
                "stop" => {
                    // The terminal writer holds this lock across SQLite. The
                    // device must still stop before that writer can resume.
                    let turn = handle.acquire().unwrap().turns.get(id).unwrap();
                    let stop = {
                        let _seal = turn.state();
                        let caller = handle.clone();
                        let executor = tokio::runtime::Handle::current();
                        let target = turn.clone();
                        let stop = tokio::task::spawn_blocking(move || {
                            executor.block_on(caller.stop(&target.session_id, &target.message_id))
                        });
                        stop_event.recv_timeout(Duration::from_secs(3)).unwrap();
                        assert!(started.as_ref().unwrap().load(Ordering::SeqCst));
                        stop
                    };
                    assert!(stop.await.unwrap().unwrap());
                    TurnOutcome::Cancelled
                }
                "tie" => TurnOutcome::Failed,
                "failure" => {
                    chunks
                        .send(Err(LlmError::Provider("failed".into())))
                        .unwrap();
                    TurnOutcome::Failed
                }
                _ => {
                    if !matches!(case, "fast" | "preparing") {
                        send("Yes");
                    }
                    chunks.send(Ok(ChatChunk::finish("stop"))).unwrap();
                    TurnOutcome::Complete
                }
            };
            drop(chunks);
            let complete = expected == TurnOutcome::Complete;
            let answer = if complete {
                format!("{prefix}Yes")
            } else {
                String::new()
            };
            observed(&handle, id, &answer, Some(expected)).await;
            if let Some(cancelled) = started {
                if complete {
                    assert!(
                        !cancelled.load(Ordering::SeqCst),
                        "already playing yields to the queued answer"
                    );
                    admission.cancel_filler();
                }
                assert!(cancelled.load(Ordering::SeqCst), "{case}");
            }
            let history = handle.history(id).await.unwrap();
            assert_eq!(history.len(), if complete { 2 } else { 1 });
            assert_eq!(history[0].content, case);
            if complete {
                assert_eq!(history[1].content, answer);
            }
            if case == "failure" {
                // Even a fresh explicit grant cannot attach to a replayed question.
                let mut offer = handle.review_filler(&card.id).await.unwrap().unwrap();
                offer.route = offer.route.with_filler_backend(output.clone());
                handle
                    .send_for_character(
                        request(true),
                        &card.id,
                        handle.history_revision(id).unwrap(),
                        Some(&reply.message_id),
                        &TurnAdmission::with_filler(offer),
                    )
                    .await
                    .unwrap();
                let retry = next(&mut calls).await;
                assert!(timeout(Duration::from_millis(2200), prepared.recv())
                    .await
                    .is_err());
                retry.send(Ok(ChatChunk::text("Recovered"))).unwrap();
                retry.send(Ok(ChatChunk::finish("stop"))).unwrap();
                drop(retry);
                observed(&handle, id, "Recovered", Some(TurnOutcome::Complete)).await;
                let rows = handle.history(id).await.unwrap();
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0].id, history[0].id);
                assert_eq!(rows[1].content, "Recovered");
            }
            assert!(
                calls.is_empty() && prepared.is_empty() && playing.is_empty(),
                "{case}"
            );
        }
        runtime.shutdown().await.unwrap();
    }
}
