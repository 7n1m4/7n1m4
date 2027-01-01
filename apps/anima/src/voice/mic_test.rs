// SPDX-License-Identifier: MIT

//! One explicitly approved microphone sample, never a chat dictation target.

use super::{
    Arc, AtomicBool, El, INPUT_CHANGED, MicStatus, Ordering, Panel, State, Ticket, VoiceError,
    RecordingReview, VoiceRoute, Work, col, record_utterance, text, theme,
};
use tokio::sync::oneshot;

#[derive(Default)]
pub(super) struct MicTest {
    attempt: Option<Attempt>,
    outcome: Option<Result<String, &'static str>>,
}

struct Attempt {
    work: Work,
    route: VoiceRoute,
    phase: Phase,
}

enum Phase {
    Consent(RecordingReview),
    Recording {
        status: Option<MicStatus>,
        finish: Arc<AtomicBool>,
        submit: oneshot::Sender<()>,
    },
    Transcribing,
}

impl MicTest {
    pub(super) fn busy(&self) -> bool {
        self.attempt.is_some()
    }

    pub(super) fn cancel(&mut self) {
        *self = Self::default();
    }

    // Provider notifications cover several modalities and can arrive after a
    // fresh attempt. Only its own input revision can revoke this permission.
    pub(super) fn cancel_if_revoked(&mut self) {
        if self.attempt.take_if(|a| a.route.input_changed()).is_some() {
            self.outcome = Some(Err(INPUT_CHANGED));
        }
    }

    fn current(&mut self, ticket: &Ticket) -> Option<&mut Attempt> {
        self.attempt.as_mut().filter(|a| a.work.ticket.same(ticket))
    }

    fn status(&mut self, ticket: &Ticket, update: MicStatus) {
        if let Some(attempt) = self.current(ticket)
            && !attempt.route.input_changed()
            && let Phase::Recording { status, .. } = &mut attempt.phase
            && !matches!(status, Some(MicStatus::Finishing))
        {
            *status = Some(update);
        }
    }

    fn complete(&mut self, ticket: &Ticket, result: Result<String, &'static str>) {
        let Some(attempt) = self.attempt.take_if(|a| a.work.ticket.same(ticket)) else {
            return;
        };
        self.outcome = Some(if attempt.route.input_changed() {
            Err(INPUT_CHANGED)
        } else {
            result.and_then(|words| {
                if words.trim().is_empty() {
                    Err("No words were recognized. Speak closer to the microphone and try again.")
                } else {
                    Ok(words)
                }
            })
        });
    }

    fn discard(&mut self, ticket: &Ticket) {
        if self.current(ticket).is_some() {
            self.cancel();
        }
    }

    fn finish(&mut self, ticket: &Ticket) {
        let Some(attempt) = self.current(ticket) else {
            return;
        };
        if !matches!(
            attempt.phase,
            Phase::Recording {
                status: Some(_),
                ..
            }
        ) {
            return;
        }
        if let Phase::Recording { finish, submit, .. } =
            std::mem::replace(&mut attempt.phase, Phase::Transcribing)
        {
            finish.store(true, Ordering::Release);
            let _ = submit.send(());
        }
    }
}

fn request(s: &mut State) {
    let v = &mut s.voice;
    if s.screen != crate::Screen::Voice
        || v.panel != Panel::Playground
        || v.playground_input_busy()
        || v.pending_mic.is_some()
        || v.capture.is_some()
    {
        return;
    }
    v.mic_test.outcome = None;
    let Some(route) = v.authorized_input() else {
        v.mic_test.outcome = v.error.take().map(Err);
        return;
    };
    let review = match v.recording_review() {
        Ok(review) => review,
        Err(message) => {
            v.mic_test.outcome = Some(Err(message));
            return;
        }
    };
    if review.input.is_empty() || !v.audio.as_ref().is_some_and(|a| a.input_enabled) {
        v.mic_test.outcome = Some(Err(
            "Choose and enable a uniquely named microphone in Listening, then save it.",
        ));
        return;
    }
    if v.hearing
        .as_ref()
        .is_none_or(|h| h.active_provider.trim().is_empty())
    {
        v.mic_test.outcome = Some(Err(
            "Choose and save a transcription provider in Listening first.",
        ));
        return;
    }
    v.error = None;
    v.mic_test.attempt = Some(Attempt {
        work: Work::new(&mut v.serial),
        route,
        phase: Phase::Consent(review),
    });
}

fn capture_error(error: VoiceError) -> &'static str {
    match error {
        VoiceError::Denied => {
            "Microphone access was denied. Check system permissions and try again."
        }
        VoiceError::InvalidAudio => {
            "No speech was captured. Check the microphone level and try again."
        }
        VoiceError::Cancelled => INPUT_CHANGED,
        _ => {
            "The selected microphone is unavailable or disconnected. Reconnect it or choose another in Listening."
        }
    }
}

fn allow(s: &mut State, ticket: &Ticket) {
    let v = &mut s.voice;
    let current = v.recording_review().ok();
    let Some(attempt) = v.mic_test.current(ticket) else {
        return;
    };
    let Phase::Consent(review) = &mut attempt.phase else {
        return;
    };
    if attempt.route.input_changed() || current.as_ref() != Some(&*review) {
        v.mic_test.complete(ticket, Err(INPUT_CHANGED));
        return;
    }
    // A refresh retires the prompt before replacing the hearing snapshot.
    let Some(hearing) = &v.hearing else {
        v.mic_test.complete(ticket, Err(INPUT_CHANGED));
        return;
    };
    let input = std::mem::take(&mut review.input);
    let hearing = hearing.clone();
    let route = attempt.route.clone();
    let finish = Arc::new(AtomicBool::new(false));
    let (submit, submitted) = oneshot::channel();
    attempt.phase = Phase::Recording {
        status: None,
        finish: finish.clone(),
        submit,
    };
    let app = s.app.clone();
    let ticket = ticket.clone();
    let job = s.executor.spawn(async move {
        let result = tokio::select! {
            biased;
            _ = route.input_revoked() => Err(INPUT_CHANGED),
            result = async {
                let samples = record_utterance(input, hearing, finish, ticket.clone(), |id, status| {
                    app.update(move |s, _| s.voice.mic_test.status(&id, status));
                }).await.map_err(capture_error)?;
                if samples.iter().all(|&sample| sample == 0) {
                    return Err(capture_error(VoiceError::InvalidAudio));
                }
                // VAD and the time limit can stop the device before the user
                // chooses Finish. Discard must still drop the audio locally.
                submitted.await.map_err(|_| INPUT_CHANGED)?;
                if ticket.cancelled() {
                    return Err(INPUT_CHANGED);
                }
                route.transcribe(samples).await.map_err(|_| {
                    "Could not transcribe this sample. Check the saved provider and model in Listening."
                })
            } => result,
        };
        app.update(move |s, _| s.voice.mic_test.complete(&ticket, result));
    });
    attempt.work.abort = Some(job.abort_handle());
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let v = &s.voice;
    let test = &v.mic_test;
    let mut body = col()
        .w_full()
        .min_w(0.)
        .gap(8.)
        .child(theme::title(t, "Test your microphone"))
        .child(theme::hint(
            t,
            "Your transcript stays here. It won’t change your draft or send a message.",
        ));
    let Some(attempt) = &test.attempt else {
        if let Some(result) = &test.outcome {
            body = body.child(match result {
                Ok(words) => col()
                    .key("voice-test-transcript")
                    .role("region")
                    .label("Microphone test transcript")
                    .w_full()
                    .min_w(0.)
                    .child(text(words).color(t.text).wrap()),
                Err(message) => text(*message)
                    .key("voice-test-error")
                    .role("alert")
                    .color(t.danger)
                    .wrap(),
            });
        }
        return body.child(
            theme::button(
                t,
                "voice-test-mic",
                if test.outcome.is_some() {
                    "Retry"
                } else {
                    "Test microphone"
                },
                request,
            )
            .disabled(
                v.playground_input_busy()
                    || v.pending_mic.is_some()
                    || v.capture.is_some()
                    || v.loading.is_some()
                    || v.saving[1]
                    || v.saving[2],
            ),
        );
    };
    let ticket = attempt.work.ticket.clone();
    // A held press resolves against the current Rune path at release.
    let actions = col()
        .key(format!("voice-test-attempt-{}", ticket.serial))
        .w_full()
        .gap(8.);
    let discard = ticket.clone();
    let actions = match &attempt.phase {
        Phase::Consent(review) => {
            actions.child(theme::hint(t, &review.disclosure()).key("voice-test-consent"))
                .child(theme::hint(t, "Allow one recording for up to 30 seconds? Finish submits the sample for transcription. Discard deletes it without transcription."))
                .child(theme::primary(t, "voice-test-allow", "Allow once", move |s| allow(s, &ticket)))
                .child(theme::button(t, "voice-test-cancel", "Not now", move |s| s.voice.mic_test.discard(&discard)))
        }
        Phase::Recording { status, .. } => {
            let message = match status {
                None => "Opening microphone…",
                Some(MicStatus::Listening | MicStatus::Heard) => "Recording · up to 30 seconds",
                Some(MicStatus::Finishing) => "Recording stopped. Finish to transcribe or discard the sample.",
            };
            actions.child(theme::hint(t, message).key("voice-test-status").role("status"))
                .child(theme::primary(t, "voice-test-finish", "Finish", move |s| s.voice.mic_test.finish(&ticket)).disabled(status.is_none()))
                .child(theme::button(t, "voice-test-discard", "Discard", move |s| s.voice.mic_test.discard(&discard)))
        }
        Phase::Transcribing => actions.child(theme::hint(t, "Finishing transcription…").key("voice-test-transcribing").role("status")),
    };
    body.child(actions)
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use crate::voice::tests::ready_voice;

    // Park real capture jobs on an undriven executor. Inject only the external
    // microphone and transcription callbacks, never an actual device or model.
    fn fixture() -> (
        rune::Runtime<State>,
        tokio::runtime::Runtime,
        tokio::runtime::Handle,
    ) {
        let mut ui = ready_voice();
        let normal = ui.state.executor.clone();
        let parked = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        ui.update(|s, _| {
            s.executor = parked.handle().clone();
            let audio = s.voice.audio.as_mut().unwrap();
            audio.selected_input_device = "Studio mic".into();
            audio.input_enabled = true;
            s.voice.hearing.as_mut().unwrap().active_provider = "whisper-local".into();
        });
        ui.frame(0.);
        (ui, parked, normal)
    }

    fn ticket(s: &State) -> Ticket {
        s.voice
            .mic_test
            .attempt
            .as_ref()
            .unwrap()
            .work
            .ticket
            .clone()
    }

    fn recording(s: &mut State) -> Ticket {
        request(s);
        let id = ticket(s);
        allow(s, &id);
        s.voice.mic_test.status(&id, MicStatus::Listening);
        id
    }

    #[test]
    fn recording_and_finishing_keep_wav_closed_until_the_sample_completes() {
        let (mut ui, _parked, _) = fixture();
        ui.click("voice-test-mic");
        ui.click("voice-test-allow");
        let id = ticket(&ui.state);
        ui.update(|s, _| s.voice.mic_test.status(&id, MicStatus::Listening));
        ui.frame(0.);
        for phase in ["voice-test-status", "voice-test-transcribing"] {
            assert!(ui.find(phase).is_some());
            assert!(ui.elements().iter().any(|e| {
                !e.exiting && e.key.as_deref() == Some("voice-pick-wav") && e.disabled
            }));
            // A queued action must also be rejected independent of the button.
            ui.update(super::super::pick_wav);
            ui.frame(0.);
            assert!(ui.file_dialog().is_none());
            if phase == "voice-test-status" {
                ui.click("voice-test-finish");
            }
        }
        ui.update(|s, _| s.voice.mic_test.complete(&id, Ok("Sample words".into())));
        ui.frame(0.);
        ui.click("voice-pick-wav");
        assert!(ui.file_dialog().is_some());
        ui.update(|s, _| request(s));
        ui.frame(0.);
        assert!(ui.find("voice-test-allow").is_none());
        assert!(ui.find("voice-test-transcript").is_some());
        ui.resolve_file_dialog_handle(None).unwrap();
        ui.frame(0.);
        ui.click("voice-test-mic");
        assert!(ui.find("voice-test-allow").is_some());
    }

    #[test]
    fn held_controls_cannot_authorize_finish_or_discard_a_replacement_test() {
        let (mut ui, _parked, _) = fixture();
        for key in [
            "voice-test-allow",
            "voice-test-finish",
            "voice-test-discard",
        ] {
            let replace = |s: &mut State| {
                s.voice.select_panel(Panel::Listening);
                s.voice.select_panel(Panel::Playground);
                if key == "voice-test-allow" {
                    request(s);
                } else {
                    recording(s);
                }
            };
            ui.update(|s, _| replace(s));
            ui.frame(0.);
            let old = ticket(&ui.state);
            let (x, y) = ui.find(key).unwrap();
            ui.pointer_down(x, y);
            ui.frame(0.);
            assert!(ui.pressing());
            ui.update(|s, _| replace(s));
            ui.frame(0.);
            assert!(old.cancelled());
            assert_eq!(ui.find(key), Some((x, y)));
            let new = ticket(&ui.state);
            ui.pointer_up(x, y);
            ui.frame(0.);
            assert!(ticket(&ui.state).same(&new));
            assert!(ui.find(key).is_some());
            ui.click(key);
            match key {
                "voice-test-allow" => assert!(ui.find("voice-test-status").is_some()),
                "voice-test-finish" => assert!(ui.find("voice-test-transcribing").is_some()),
                _ => assert!(new.cancelled() && !ui.state.voice.mic_test.busy()),
            }
        }
    }

    #[test]
    fn denial_disconnect_and_revocation_never_rearm_or_reuse_consent() {
        let (mut ui, _parked, _) = fixture();
        for (error, reason) in [
            (VoiceError::Denied, "denied"),
            (VoiceError::Unavailable, "disconnected"),
        ] {
            ui.click("voice-test-mic");
            assert!(ui.find("voice-test-allow").is_some());
            let id = ticket(&ui.state);
            ui.click("voice-test-allow");
            assert!(
                ui.accessibility_json()
                    .to_string()
                    .contains("Opening microphone")
            );
            ui.update(|s, _| s.voice.mic_test.complete(&id, Err(capture_error(error))));
            ui.frame(0.);
            assert!(id.cancelled());
            assert!(ui.accessibility_json().to_string().contains(reason));
            assert!(ui.find("voice-test-transcript").is_none());
        }
        ui.click("voice-test-mic");
        let pending = ticket(&ui.state);
        ui.state.runtime_handle().unwrap().stop_audio().unwrap();
        ui.click("voice-test-allow");
        assert!(pending.cancelled());
        assert!(ui.find("voice-test-status").is_none());
        assert!(ui.find("voice-test-error").is_some());
    }

    #[test]
    fn provider_event_retires_consent_before_allow_and_unblocks_dictation() {
        use std::time::{Duration, Instant};

        let (mut ui, _parked, normal) = fixture();
        let h = ui.state.runtime_handle().unwrap();
        ui.click("voice-test-mic");
        assert!(ui.find("voice-test-allow").is_some());
        let pending = ticket(&ui.state);
        normal
            .block_on(h.save_provider(anima_runtime::providers::ProviderEdit {
                id: "whisper-local".into(),
                enabled: true,
                label: "Updated microphone account".into(),
                ..Default::default()
            }))
            .unwrap();
        // Deliver the actual provider event without pressing Allow or reloading.
        let deadline = Instant::now() + Duration::from_secs(5);
        while ui.find("voice-test-allow").is_some() {
            assert!(
                Instant::now() < deadline,
                "obsolete microphone consent stayed visible"
            );
            ui.frame(1. / 60.);
            std::thread::yield_now();
        }
        assert!(pending.cancelled());
        ui.update(|s, tx| {
            allow(s, &pending);
            tx.scroll_into_view("voice-listen");
        });
        ui.frame(0.);
        assert!(ui.find("voice-test-status").is_none());
        ui.click("voice-listen");
        assert!(ui.find("voice-mic-allow").is_some());
    }

    #[test]
    fn provider_notification_does_not_interrupt_a_current_recording() {
        let (mut ui, _parked, _) = fixture();
        ui.update(|s, _| {
            let current = recording(s);
            super::super::providers_changed(s);
            assert!(ticket(s).same(&current));
            s.voice.mic_test.finish(&current);
        });
        ui.frame(0.);
        assert!(ui.find("voice-test-transcribing").is_some());
    }

    #[test]
    fn changing_the_saved_account_rejects_a_transcript_already_in_flight() {
        let (mut ui, _parked, normal) = fixture();
        let h = ui.state.runtime_handle().unwrap();
        ui.update(|s, _| {
            let id = recording(s);
            s.voice.mic_test.finish(&id);
        });
        let old = ticket(&ui.state);
        normal
            .block_on(h.update::<super::super::HearingSettings>(|hearing| {
                hearing.active_provider = "openai-compatible-audio-transcription:work".into();
            }))
            .unwrap();
        ui.update(|s, _| s.voice.mic_test.complete(&old, Ok("Wrong account".into())));
        ui.frame(0.);
        assert!(old.cancelled());
        assert!(ui.find("voice-test-transcript").is_none());
        assert!(!ui.state.voice.mic_test.busy());
    }

    #[test]
    fn discarded_late_and_current_transcripts_never_edit_or_send_a_populated_draft() {
        let (mut ui, _parked, normal) = fixture();
        let h = ui.state.runtime_handle().unwrap();
        let session = normal
            .block_on(h.create_session_with_metadata("Microphone test", serde_json::json!({})))
            .unwrap();
        ui.update(|s, _| {
            crate::chat::switch_session(s, session.id.clone());
            crate::chat::dictated(s, "Keep my draft".into());
            let first = recording(s);
            s.voice.mic_test.status(&first, MicStatus::Finishing);
            s.voice.mic_test.discard(&first);
            assert!(first.cancelled());
            let second = recording(s);
            s.executor = normal.clone();
            s.voice
                .mic_test
                .complete(&first, Ok("Discarded words".into()));
            assert!(ticket(s).same(&second));
            s.voice.mic_test.finish(&second);
            s.voice
                .mic_test
                .complete(&second, Ok("Current words".into()));
            s.voice.mic_test.complete(&first, Ok("Late words".into()));
        });
        ui.frame(0.);
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains("Current words"));
        assert!(!tree.contains("Discarded words") && !tree.contains("Late words"));
        assert_eq!(crate::chat::persist(&ui.state).unwrap().1, "Keep my draft");
        assert!(ui.state.voice.dictation_finals.is_empty());
        assert!(normal.block_on(h.history(&session.id)).unwrap().is_empty());
        ui.update(|_, tx| tx.scroll_into_view("voice-listen"));
        ui.frame(0.);
        ui.click("voice-listen");
        assert!(ui.find("voice-mic-allow").is_some());
        assert!(ui.find("voice-test-allow").is_none());
    }
}
