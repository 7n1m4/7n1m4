// SPDX-License-Identifier: MIT
//! One-shot playground edits never enter the saved speech editor.

use super::*;
use anima_runtime::engines::AuditionAccount;

#[derive(Default)]
pub(super) struct Audition {
    accounts: Option<Vec<AuditionAccount>>,
    selected: Option<AuditionAccount>,
    voice: TextEdit,
    generation: u64,
    phase: Phase,
    route: Option<VoiceRoute>,
    cancel: Option<Box<dyn Fn() + Send + Sync>>,
    pub(super) failure: Option<&'static str>,
}

#[derive(Default, PartialEq)]
enum Phase {
    #[default]
    Synthesizing,
    Queued,
    Playing,
}

impl Audition {
    pub(super) fn install(&mut self, accounts: Result<Vec<AuditionAccount>, VoiceError>) {
        // Keep an obsolete choice visible but unusable until the user reselects.
        self.accounts = accounts.ok();
        self.generation = self.generation.wrapping_add(1);
    }

    fn stale(&self) -> bool {
        self.selected.as_ref().is_some_and(|selected| {
            !self
                .accounts
                .as_ref()
                .is_some_and(|rows| rows.contains(selected))
        })
    }

    pub(super) fn output_pending(&self) -> bool {
        self.phase != Phase::Synthesizing
    }
}

impl VoiceView {
    pub(super) fn cancel_preview(&mut self) {
        self.playback = None;
        self.playback_status = None;
        let a = &mut self.audition;
        if let Some(cancel) = a.cancel.take() {
            cancel();
        }
        a.phase = Phase::Synthesizing;
        a.route = None;
        a.failure = None;
        a.generation = a.generation.wrapping_add(1);
    }

    pub(super) fn cancel_revoked_preview(&mut self) {
        if self
            .audition
            .route
            .as_ref()
            .is_some_and(VoiceRoute::output_changed)
        {
            self.cancel_preview();
            self.audition.failure = Some(failure(&VoiceError::Cancelled, false));
        }
    }

    fn choose(&mut self, selected: Option<AuditionAccount>) {
        if self.audition.selected != selected {
            self.cancel_preview();
            self.audition.selected = selected;
            self.audition.voice.replace_text("");
        }
    }

    pub(super) fn owns_preview(&self, ticket: &Ticket) -> bool {
        self.playback
            .as_ref()
            .is_some_and(|work| work.ticket.same(ticket))
    }
}

pub(super) fn failure(error: &VoiceError, output: bool) -> &'static str {
    match error {
        VoiceError::Cancelled => {
            "Preview cancelled. Reload saved settings and choose the account again."
        }
        _ if output => "Playback failed. Check the output device and volume, then play again.",
        VoiceError::Runtime(_) => audio_error(error),
        VoiceError::Denied => "Output is muted. Check the volume before playing a preview.",
        VoiceError::InvalidAudio => {
            "Could not synthesize this text. Try shorter text or check the voice model."
        }
        _ => "Synthesis failed. Check the selected account, model and voice, then play again.",
    }
}

fn play(s: &mut State, generation: u64) {
    if !s.interactive()
        || s.screen != crate::Screen::Voice
        || s.voice.panel != Panel::Playground
        || s.voice.audition.generation != generation
        || s.voice.audition.stale()
        || s.voice.loading.is_some()
        || s.voice.saving[0]
        || s.voice.saving[2]
    {
        return;
    }
    let Some(route) = s.runtime_handle().and_then(|h| h.voice_route().ok()) else {
        s.voice.error = Some("Open your local profile before trying voice.");
        return;
    };
    let Some((ticket, text)) = s.voice.prepare_playback() else {
        return;
    };
    let a = &mut s.voice.audition;
    a.route = Some(route.clone());
    let choice = a
        .selected
        .clone()
        .map(|account| (account, a.voice.text.clone()));
    let app = s.app.clone();
    let job = s.executor.spawn(async move {
        if ticket.cancelled() {
            return;
        }
        let result = match choice {
            Some((account, voice)) => route.synthesize_audition(account, voice, &text).await,
            None => route.synthesize(&text).await,
        };
        if !ticket.cancelled() {
            app.update(move |s, _| prepared(s, ticket, route, result));
        }
    });
    if let Some(work) = &mut s.voice.playback {
        work.abort = Some(job.abort_handle());
    }
}

fn prepared(s: &mut State, ticket: Ticket, route: VoiceRoute, result: Result<Pcm, VoiceError>) {
    if !s.voice.owns_preview(&ticket) {
        return;
    }
    if route.output_changed() {
        s.voice.finish_playback(&ticket, Err(VoiceError::Cancelled));
        return;
    }
    let pcm = match result {
        Ok(pcm) => pcm,
        Err(error) => {
            s.voice.finish_playback(&ticket, Err(error));
            return;
        }
    };
    let summary = PlaybackSummary {
        samples: pcm.samples.len(),
        rate: pcm.rate,
        channels: pcm.channels,
    };
    // Admit on the view thread so Stop either prevents admission or already
    // owns the exact intent, even if a provider completed in the same frame.
    s.voice.audition.phase = Phase::Queued;
    let app = s.app.clone();
    let playing = ticket.clone();
    let started = AtomicBool::new(false);
    let intent = {
        let _entered = s.executor.enter();
        route.preview_intent(pcm, move || {
            if !started.swap(true, Ordering::Relaxed) {
                let playing = playing.clone();
                app.update(move |s, _| {
                    if s.voice.owns_preview(&playing) {
                        s.voice.audition.phase = Phase::Playing;
                    }
                });
            }
        })
    };
    let intent = match intent {
        Ok(intent) => intent,
        Err(error) => {
            s.voice.finish_playback(&ticket, Err(error));
            return;
        }
    };
    s.voice.audition.cancel = Some(Box::new(intent.canceller()));
    let app = s.app.clone();
    let job = s.executor.spawn(async move {
        let result = intent.wait().await;
        app.update(move |s, _| {
            let result = match result {
                _ if route.output_changed() => Err(VoiceError::Cancelled),
                Ok(receipt) if receipt.aborted => Err(VoiceError::Cancelled),
                Ok(_) => Ok(summary),
                Err(error) => Err(error),
            };
            s.voice.finish_playback(&ticket, result);
        });
    });
    if let Some(work) = &mut s.voice.playback {
        work.abort = Some(job.abort_handle());
    }
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let v = &s.voice;
    let a = &v.audition;
    let generation = a.generation;
    let mut body = section(t, "Speech Playground")
        .child(theme::hint(t, "Play sends only the test text to the chosen speech account. Preview choices never change chat settings."))
        .child(theme::button(t, "voice-open-settings", "Voice settings", |s| {
            s.voice.select_panel(Panel::Speech)
        }))
        .child(theme::area_changed(
            t,
            "voice-test-text",
            "Test text",
            &v.test_text,
            |s| &mut s.voice.test_text,
            3,
            |s, _| s.voice.cancel_preview(),
        ))
        .child(
            theme::button(t, "voice-preview-saved", "Saved chat voice", |s| {
                s.voice.choose(None)
            })
            .selected(a.selected.is_none()),
        );
    let mut choices = col()
        .w_full()
        .min_w(0.)
        .gap(8.)
        .key(format!("voice-options-{generation}"));
    match &a.accounts {
        Some(rows) if !rows.is_empty() => {
            for (index, account) in rows.iter().enumerate() {
                let label = if account.label().is_empty() {
                    account.selector().to_owned()
                } else {
                    format!("{} · {}", account.label(), account.selector())
                };
                choices = choices.child(
                    theme::button(
                        t,
                        &format!("voice-preview-account-{index}"),
                        &label,
                        move |s| {
                            if s.voice.audition.generation == generation
                                && let Some(account) = s
                                    .voice
                                    .audition
                                    .accounts
                                    .as_ref()
                                    .and_then(|rows| rows.get(index))
                                    .cloned()
                            {
                                s.voice.choose(Some(account));
                            }
                        },
                    )
                    .selected(a.selected.as_ref() == Some(account)),
                );
            }
        }
        _ if v.loading.is_some() => {}
        Some(_) => choices = choices.child(theme::hint(
            t,
            "Enable a local or OpenAI-compatible speech account in Providers to compare voices.",
        )),
        None => {
            choices = choices.child(
                theme::hint(
                    t,
                    "Speech accounts could not be loaded. Reload saved settings to retry.",
                )
                .role("alert"),
            )
        }
    }
    body = body.child(choices);
    if a.stale() {
        body = body.child(
            theme::hint(
                t,
                "The selected account changed or is unavailable. Choose a voice again.",
            )
            .role("alert"),
        );
    } else if a
        .selected
        .as_ref()
        .is_some_and(AuditionAccount::accepts_voice)
    {
        body = body.child(theme::id_field_changed(
            t,
            "voice-preview-voice",
            "Voice ID (optional, blank uses account default)",
            &a.voice,
            |s| &mut s.voice.audition.voice,
            |s, _| s.voice.cancel_preview(),
        ));
    }
    if let Some(work) = &v.playback {
        let ticket = work.ticket.clone();
        let message = match a.phase {
            Phase::Synthesizing => "Synthesizing…",
            Phase::Queued => "Synthesized · Waiting for playback…",
            Phase::Playing => "Playing…",
        };
        body = body
            .child(
                theme::hint(t, message)
                    .key("voice-playback-busy")
                    .role("status"),
            )
            .child(
                col()
                    .w_full()
                    .key(format!("voice-preview-{}", ticket.serial))
                    .child(theme::button(
                        t,
                        "voice-preview-stop",
                        "Stop preview",
                        move |s| {
                            if s.voice.owns_preview(&ticket) {
                                s.voice.cancel_preview();
                                s.voice.playback_status = Some("Preview stopped.".into());
                            }
                        },
                    )),
            );
    } else {
        body = body.child(
            col()
                .w_full()
                .key(format!("voice-play-{generation}"))
                .child(
                    theme::primary(t, "voice-synthesize", "Play preview", move |s| {
                        play(s, generation)
                    })
                    .disabled(a.stale() || v.loading.is_some() || v.saving[0] || v.saving[2]),
                ),
        );
    }
    if let Some(status) = &v.playback_status {
        body = body.child(
            theme::hint(t, status)
                .key("voice-playback-status")
                .role("status"),
        );
    }
    if let Some(error) = a.failure {
        body = body.child(
            text(error)
                .key("voice-preview-error")
                .role("alert")
                .color(t.danger)
                .wrap(),
        );
    }
    body
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;

    #[test]
    fn edited_account_requires_reselection_and_drops_the_previous_voice_override() {
        use anima_runtime::providers::ProviderEdit;
        use std::time::{Duration, Instant};

        let mut ui = super::super::tests::ready_voice();
        let handle = ui.state.runtime_handle().unwrap();
        let edit = |model: &str| ProviderEdit {
            id: "openai-compatible-audio-speech".into(),
            instance_id: "review".into(),
            enabled: true,
            model: model.into(),
            ..Default::default()
        };
        let selector = "openai-compatible-audio-speech:review";
        let wait_for = |ui: &mut rune::Runtime<State>, model_changed: bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                ui.frame(1. / 60.);
                let a = &ui.state.voice.audition;
                if let Some(index) = a
                    .accounts
                    .as_ref()
                    .and_then(|rows| rows.iter().position(|row| row.selector() == selector))
                    && a.stale() == model_changed
                {
                    return format!("voice-preview-account-{index}");
                }
                assert!(Instant::now() < deadline, "voice account did not refresh");
                std::thread::yield_now();
            }
        };
        let executor = ui.state.executor.clone();
        executor
            .block_on(handle.save_provider(edit("one")))
            .unwrap();
        let key = wait_for(&mut ui, false);
        ui.click(&key);
        ui.update(|s, _| {
            s.voice.audition.voice.replace_text("prior-voice");
        });
        executor
            .block_on(handle.save_provider(edit("two")))
            .unwrap();
        let key = wait_for(&mut ui, true);
        assert!(ui.find("voice-preview-voice").is_none());
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Choose a voice again")
        );
        ui.click(&key);
        assert!(ui.find("voice-preview-voice").is_some());
        assert!(ui.state.voice.audition.voice.text.is_empty());
    }

    #[test]
    fn stop_fences_late_synthesis_and_output_rejection_never_reports_completion() {
        let mut ui = super::super::tests::ready_voice();
        let parked = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // A parked executor keeps synthesis pending and cannot start a device.
        ui.update(|s, _| {
            s.executor = parked.handle().clone();
            s.voice.test_text.replace_text("Compare this sentence.");
        });
        ui.frame(0.);
        let route = ui.state.runtime_handle().unwrap().voice_route().unwrap();
        ui.click("voice-synthesize");
        let old = ui.state.voice.playback.as_ref().unwrap().ticket.clone();
        ui.click("voice-preview-stop");
        assert!(old.cancelled());
        assert!(!route.output_changed());
        ui.click("voice-synthesize");
        let new = ui.state.voice.playback.as_ref().unwrap().ticket.clone();
        ui.update(|s, _| {
            prepared(
                s,
                old,
                route.clone(),
                Ok(Pcm {
                    samples: vec![0.25; 160],
                    channels: 1,
                    rate: 16_000,
                }),
            );
        });
        ui.frame(0.);
        assert!(ui.state.voice.owns_preview(&new));
        assert!(ui.accessibility_json().to_string().contains("Synthesizing"));
        // The real queue rejects malformed PCM at admission, after synthesis.
        ui.update(|s, _| {
            prepared(
                s,
                new,
                route,
                Ok(Pcm {
                    samples: vec![f32::NAN],
                    channels: 1,
                    rate: 16_000,
                }),
            );
        });
        ui.frame(0.);
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("Playback failed")
        );
        assert!(ui.find("voice-playback-status").is_none());
        assert!(ui.find("voice-synthesize").is_some());
    }
}
