// SPDX-License-Identifier: MIT
//! One-shot setup checks. Only the engine and model belong to the setup draft.

use super::*;
use crate::onboarding::downloads;
use crate::voice::{self, DeviceChoice, MicStatus, Ticket, Work};
use anima_core::settings::{HearingDetectionMode, HearingSettings};
use anima_runtime::{
    downloads::ModelId,
    engines::MANAGED_WHISPER_MODEL,
    onboarding::{SetupHearing, hearing_engine},
    voice::{VoiceError, VoiceRoute},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const CHANGED: &str = "Listening settings changed. Check the engine again before testing.";
const NO_MIC: &str =
    "Microphone unavailable. Check your connection and system permissions, then rescan.";
const CHECK_FAILED: &str =
    "Listening check failed. Check the selected engine and model, then try again.";
const NO_WHISPER: &str = "Local Whisper is not included in this build. Choose another engine or use a build with Whisper support. Downloading a model won’t install the engine.";

#[derive(Clone, Copy)]
enum Engine {
    Local,
    Cloud(&'static str),
    Unsupported(&'static str),
}

impl Engine {
    fn selected(s: &State) -> Self {
        // Display only the family. Checks use the full selection, never a
        // replacement for an unavailable account from a restored draft.
        let provider = s.setup.draft["sttProvider"].as_str().unwrap_or_default();
        match hearing_engine(provider) {
            "whisper-local" => Self::Local,
            "openai-audio-transcription" => Self::Cloud("OpenAI"),
            "openai-compatible-audio-transcription" => Self::Cloud("OpenAI-compatible"),
            "openrouter-audio-transcription" => Self::Cloud("OpenRouter"),
            "xai-audio-transcription" => Self::Cloud("xAI"),
            "comet-api-transcription" => Self::Cloud("Comet API"),
            "deepgram-transcription" => Self::Unsupported(
                "Deepgram streams audio to the cloud. This one-phrase test can’t test streaming. Try dictation in Voice after setup.",
            ),
            "browser" | "browser-web-speech-api" => Self::Unsupported(
                "Web Speech API needs a browser and is unavailable here. Choose a native transcription engine.",
            ),
            "" => Self::Unsupported("No engine selected. Choose a transcription engine to test."),
            _ => Self::Unsupported(
                "The selected engine is unavailable for a listening check. Choose another engine to test.",
            ),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Local => "Local Whisper",
            Self::Cloud(name) => name,
            Self::Unsupported(_) => "Transcription",
        }
    }
}

fn request(s: &State) -> SetupHearing {
    SetupHearing {
        provider: s.setup.draft["sttProvider"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        model: (s.setup.edits.contains(&Edit::Field(9)) || s.setup.draft["sttModel"].is_string())
            .then(|| s.setup.fields[9].text.clone()),
    }
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Selecting,
    SelectionFailed,
    Listing,
    Checking,
    Checked,
    Consent,
    Recording {
        progress: Option<MicStatus>,
        finish: Arc<AtomicBool>,
    },
    Stopped,
    Failed(&'static str),
    Empty,
    Verified(String),
}

#[derive(Default)]
pub(in crate::onboarding) struct Preview {
    inputs: Option<Vec<DeviceChoice>>,
    selected: Option<usize>,
    sensitivity: Option<f64>,
    serial: u64,
    work: Option<Work>,
    route: Option<VoiceRoute>,
    stage: Stage,
}

impl Preview {
    pub(in crate::onboarding) fn invalidate(&mut self, leaving: bool) {
        self.work = None;
        self.route = None;
        self.stage = Stage::Idle;
        if leaving {
            self.inputs = None;
            self.selected = None;
            self.sensitivity = None;
        }
    }

    fn begin(&mut self, stage: Stage, route: Option<VoiceRoute>) -> Ticket {
        let work = Work::new(&mut self.serial);
        let ticket = work.ticket.clone();
        self.work = Some(work);
        self.route = route;
        self.stage = stage;
        ticket
    }

    fn input(&self) -> Option<&str> {
        let device = self.inputs.as_ref()?.get(self.selected?)?;
        (!device.ambiguous).then_some(device.name.as_str())
    }

    fn changed(&self) -> bool {
        self.route.as_ref().is_some_and(VoiceRoute::input_changed)
    }

    fn checked(&mut self, engine: Engine, test: bool, result: Result<(), VoiceError>) {
        if test && result.is_ok() && !self.changed() {
            // Keep this exact ticket and route for one grant only.
            self.stage = Stage::Consent;
            return;
        }
        self.work = None;
        self.stage = match result {
            _ if self.changed() => Stage::Failed(CHANGED),
            Ok(()) => Stage::Checked,
            Err(VoiceError::Unavailable) if matches!(engine, Engine::Local) => {
                if cfg!(feature = "whisper-local") {
                    Stage::Failed(
                        "Whisper model unavailable. Check your GGML file path and local account, or download and select a verified model.",
                    )
                } else {
                    Stage::Failed(NO_WHISPER)
                }
            }
            Err(VoiceError::Unavailable) => Stage::Failed(
                "Cloud transcription unavailable. Check the selected account, API key and model ID in Provider settings.",
            ),
            Err(_) => Stage::Failed(CHECK_FAILED),
        };
    }
}

fn owns(s: &State, generation: u64, ticket: &Ticket) -> bool {
    active(s, Step::Hearing)
        && s.setup.preview_generation == generation
        && s.setup
            .hearing
            .work
            .as_ref()
            .is_some_and(|work| work.ticket.same(ticket))
}

// A cache receipt is not permission to change the setup draft. Bind the
// separate Use action to both the offered file and the current draft edit.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Offer {
    generation: u64,
    identity: u64,
    revision: u64,
}

impl Offer {
    fn current(s: &State) -> Option<Self> {
        if !active(s, Step::Hearing)
            || !matches!(Engine::selected(s), Engine::Local)
            || s.setup.fields[9].text.trim() == MANAGED_WHISPER_MODEL
            || !downloads::ready(s, ModelId::Whisper)
        {
            return None;
        }
        Some(Self {
            generation: s.setup.preview_generation,
            identity: downloads::identity(s, ModelId::Whisper),
            revision: downloads::revision(s, ModelId::Whisper)?,
        })
    }

    fn select(self, s: &mut State, serial: u64) {
        if s.setup.hearing.serial != serial || Self::current(s) != Some(self) {
            return;
        }
        // Retire any one-shot microphone grant before rechecking the file.
        let ticket = s.setup.hearing.begin(Stage::Selecting, None);
        let worker = ticket.clone();
        s.task(
            move |runtime| async move {
                !worker.cancelled()
                    && runtime
                        .verify_model(ModelId::Whisper, self.revision)
                        .await
                        .is_ok()
            },
            move |s, verified| self.finish(s, &ticket, verified),
        );
    }

    fn finish(self, s: &mut State, ticket: &Ticket, verified: bool) {
        if !owns(s, self.generation, ticket) {
            return;
        }
        if verified && Self::current(s) == Some(self) {
            s.setup.set_text(9, MANAGED_WHISPER_MODEL);
        } else {
            s.setup.hearing.invalidate(false);
            s.setup.hearing.stage = Stage::SelectionFailed;
        }
    }
}

fn list(s: &mut State) {
    if !active(s, Step::Hearing) {
        return;
    }
    let generation = s.setup.preview_generation;
    let preview = &mut s.setup.hearing;
    preview.inputs = None;
    preview.selected = None;
    let ticket = preview.begin(Stage::Listing, None);
    let worker = ticket.clone();
    s.task(
        move |_| async move {
            if worker.cancelled() {
                return Err(VoiceError::Cancelled);
            }
            anima_runtime::device::devices()
                .await
                .map(|(inputs, _)| voice::device_choices(inputs))
        },
        move |s, result| {
            if !owns(s, generation, &ticket) {
                return;
            }
            let preview = &mut s.setup.hearing;
            preview.work = None;
            preview.stage = match result {
                Ok(inputs) => {
                    let empty = inputs.is_empty();
                    preview.inputs = Some(inputs);
                    if empty {
                        Stage::Failed(NO_MIC)
                    } else {
                        Stage::Idle
                    }
                }
                Err(_) => Stage::Failed(NO_MIC),
            };
        },
    );
}

fn check(s: &mut State, test: bool) {
    if !active(s, Step::Hearing) || (test && s.setup.hearing.input().is_none()) {
        return;
    }
    let engine = Engine::selected(s);
    if matches!(engine, Engine::Unsupported(_)) {
        return;
    }
    let Some(route) = s
        .runtime_handle()
        .and_then(|runtime| runtime.voice_route().ok())
    else {
        s.setup.hearing.invalidate(false);
        s.setup.hearing.stage = Stage::Failed(CHECK_FAILED);
        return;
    };
    let generation = s.setup.preview_generation;
    let target = request(s);
    let ticket = s.setup.hearing.begin(Stage::Checking, Some(route.clone()));
    let worker = ticket.clone();
    s.task(
        move |_| async move {
            if worker.cancelled() {
                return Err(VoiceError::Cancelled);
            }
            route.check_setup_hearing(target).await
        },
        move |s, result| {
            if !owns(s, generation, &ticket) {
                return;
            }
            s.setup.hearing.checked(engine, test, result);
        },
    );
}

fn progress(s: &mut State, generation: u64, ticket: &Ticket, status: MicStatus) {
    if !owns(s, generation, ticket) || s.setup.hearing.changed() {
        return;
    }
    if let Stage::Recording { progress, finish } = &mut s.setup.hearing.stage
        && !finish.load(Ordering::Acquire)
    {
        *progress = Some(status);
    }
}

enum SampleError {
    Capture(VoiceError),
    Transcription,
    Changed,
}

fn complete(s: &mut State, generation: u64, ticket: &Ticket, result: Result<String, SampleError>) {
    if !owns(s, generation, ticket) {
        return;
    }
    let preview = &mut s.setup.hearing;
    preview.work = None;
    preview.stage = match result {
        _ if preview.changed() => Stage::Failed(CHANGED),
        Ok(text) if text.trim().is_empty() => Stage::Empty,
        Ok(text) => Stage::Verified(text),
        Err(SampleError::Capture(error)) => Stage::Failed(capture_error(error)),
        Err(SampleError::Transcription) => Stage::Failed(CHECK_FAILED),
        Err(SampleError::Changed) => Stage::Failed(CHANGED),
    };
}

fn capture_error(error: VoiceError) -> &'static str {
    match error {
        VoiceError::Unavailable => NO_MIC,
        VoiceError::Denied => {
            "Microphone access denied. Check system permissions before trying again."
        }
        VoiceError::InvalidAudio => {
            "No speech detected. Check the input volume or increase voice detection sensitivity."
        }
        VoiceError::Cancelled => CHANGED,
        _ => "Microphone check failed. Check your audio device and try again.",
    }
}

fn allow(s: &mut State, generation: u64, consent: &Ticket) {
    if !owns(s, generation, consent) || !matches!(s.setup.hearing.stage, Stage::Consent) {
        return;
    }
    let target = request(s);
    let preview = &mut s.setup.hearing;
    let Some(route) = preview.route.take().filter(|route| !route.input_changed()) else {
        preview.invalidate(false);
        preview.stage = Stage::Failed(CHANGED);
        return;
    };
    let Some(input) = preview.input().map(str::to_owned) else {
        preview.invalidate(false);
        preview.stage = Stage::Failed(NO_MIC);
        return;
    };
    let hearing = HearingSettings {
        detection_mode: HearingDetectionMode::Vad,
        vad_threshold: preview.sensitivity.unwrap_or(0.5),
        tap_to_talk: true,
        ..Default::default()
    };
    let finish = Arc::new(AtomicBool::new(false));
    let ticket = preview.begin(
        Stage::Recording {
            progress: None,
            finish: finish.clone(),
        },
        Some(route.clone()),
    );
    let app = s.app.clone();
    let job = s.executor.spawn(async move {
        let result = tokio::select! {
            biased;
            _ = route.input_revoked() => Err(SampleError::Changed),
            result = async {
                let pcm = voice::record_utterance(input, hearing, finish, ticket.clone(), |ticket, status| {
                    app.update(move |s, _| progress(s, generation, &ticket, status));
                }).await.map_err(SampleError::Capture)?;
                if ticket.cancelled() || route.input_changed() {
                    return Err(SampleError::Changed);
                }
                route.transcribe_setup_sample(target, pcm).await.map_err(|_| SampleError::Transcription)
            } => result,
        };
        app.update(move |s, _| complete(s, generation, &ticket, result));
    });
    if let Some(work) = &mut preview.work {
        work.abort = Some(job.abort_handle());
    }
}

fn devices(s: &State) -> El {
    let t = &s.theme;
    let preview = &s.setup.hearing;
    let mut body = col().w_full().min_w(0.0).gap(8.0)
        .child(theme::title(t, "Microphone"))
        .child(theme::hint(t, "Select an audio input device for this test only. Listing devices doesn’t record audio. Your saved microphone settings won’t change."))
        .child(theme::button(t, "setup-mic-list", if preview.inputs.is_some() { "Rescan audio devices" } else { "List audio devices" }, list)
            .disabled(matches!(preview.stage, Stage::Listing)));
    for (index, device) in preview.inputs.iter().flatten().enumerate() {
        if device.ambiguous {
            body = body.child(
                theme::hint(
                    t,
                    &format!(
                        "More than one input named {}. Rename one in system settings, then rescan.",
                        device.name
                    ),
                )
                .wrap_anywhere(),
            );
            continue;
        }
        let serial = preview.serial;
        let key = format!("setup-mic-input-{index}");
        let select = move |s: &mut State| {
            if active(s, Step::Hearing)
                && s.setup.hearing.serial == serial
                && s.setup.hearing.selected != Some(index)
            {
                s.setup.hearing.invalidate(false);
                s.setup.hearing.selected = Some(index);
            }
        };
        let selected = preview.selected == Some(index);
        let pick = if selected {
            theme::primary(t, &key, "Selected input", select)
        } else {
            theme::button(t, &key, &format!("Input {}", index + 1), select)
        };
        body = body
            .child(
                pick.role("radio")
                    .checked(selected)
                    .label(format!("Use input {}", device.name)),
            )
            .child(theme::hint(t, &device.name).wrap_anywhere());
    }
    let mut sensitivity = row().w_full().flex_wrap().gap(8.0);
    for (key, label, threshold) in [
        ("low", "Low", 0.8),
        ("normal", "Normal", 0.5),
        ("high", "High", 0.2),
    ] {
        let selected = preview.sensitivity.unwrap_or(0.5) == threshold;
        let action = move |s: &mut State| {
            if active(s, Step::Hearing) && s.setup.hearing.sensitivity.unwrap_or(0.5) != threshold {
                s.setup.hearing.invalidate(false);
                s.setup.hearing.sensitivity = Some(threshold);
            }
        };
        let key = format!("setup-mic-sensitivity-{key}");
        let button = if selected {
            theme::primary(t, &key, label, action)
        } else {
            theme::button(t, &key, label, action)
        };
        sensitivity = sensitivity.child(
            button
                .role("radio")
                .checked(selected)
                .label(format!("Voice detection sensitivity: {label}")),
        );
    }
    body.child(theme::title(t, "Voice detection sensitivity"))
        .child(theme::hint(
            t,
            "Higher sensitivity picks up quieter sounds. This applies only to the test.",
        ))
        .child(sensitivity)
}

fn listening_check(s: &State, engine: Engine) -> El {
    let t = &s.theme;
    let preview = &s.setup.hearing;
    let mut body = col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(theme::title(t, "Listening check"));
    let status = |text: &str, key: &'static str| {
        theme::hint(t, text).key(key).role("status").wrap_anywhere()
    };
    let generation = s.setup.preview_generation;
    if preview.changed() {
        return body
            .child(status(CHANGED, "setup-mic-changed"))
            .child(theme::button(
                t,
                "setup-stt-check",
                "Check engine again",
                |s| check(s, false),
            ));
    }
    if let Some(work) = &preview.work {
        // A held press must not resolve to a new consent or recording after
        // the previous controls unmount, even on the same engine and device.
        body = body.key(format!("setup-mic-request-{generation}-{}", preview.serial));
        let ticket = work.ticket.clone();
        let recording = matches!(preview.stage, Stage::Recording { .. });
        let cancel = theme::button(
            t,
            "setup-mic-stop",
            if recording { "Stop test" } else { "Cancel" },
            move |s| {
                if owns(s, generation, &ticket) {
                    s.setup.hearing.invalidate(false);
                    s.setup.hearing.stage = Stage::Stopped;
                }
            },
        );
        body = match &preview.stage {
            Stage::Listing => body.child(status("Listing audio devices…", "setup-mic-listing")),
            Stage::Checking => body.child(status(
                "Checking configuration… Microphone off.",
                "setup-mic-checking",
            )),
            Stage::Consent => {
                let ticket = work.ticket.clone();
                let cloud = matches!(engine, Engine::Cloud(_));
                let disclosure = if cloud {
                    format!(
                        "Cloud transcription: your audio will be sent to the configured {} account endpoint. Charges may apply. Stop can’t recall audio already sent.",
                        engine.name()
                    )
                } else {
                    "Local Whisper processes this recording on your device.".into()
                };
                body = body.child(theme::title(t, "Microphone access required"));
                if let Some(input) = preview.input() {
                    body = body
                        .child(theme::hint(t, &format!("Selected input: {input}")).wrap_anywhere());
                }
                body.child(status(&format!("Allow the selected microphone for one phrase, up to {} seconds? This enables the input for this test even if saved dictation is off. Speak naturally, then pause to finish. Your system may also ask for permission.", voice::MIC_SECONDS), "setup-mic-consent"))
                    .child(theme::hint(t, &disclosure).key("setup-mic-disclosure"))
                    .child(theme::primary(t, "setup-mic-allow", if cloud { "Allow and send once" } else { "Allow once" }, move |s| allow(s, generation, &ticket))
                        .description(disclosure).on_mount(|_: &mut State, tx| tx.scroll_into_view("setup-mic-allow")))
            }
            Stage::Recording { progress, finish } => {
                let (message, key) = match progress {
                    None => ("Opening microphone…", "setup-mic-opening"),
                    Some(MicStatus::Listening) => ("Listening… Speak now.", "setup-mic-listening"),
                    Some(MicStatus::Heard) => ("Hearing you… Pause to finish.", "setup-mic-heard"),
                    Some(MicStatus::Finishing) => (
                        "Finishing… Waiting for a transcription.",
                        "setup-mic-finishing",
                    ),
                };
                body = body.child(status(message, key));
                if matches!(progress, Some(MicStatus::Heard)) {
                    let ticket = work.ticket.clone();
                    let finish = finish.clone();
                    body = body.child(theme::button(
                        t,
                        "setup-mic-finish",
                        "Finish and transcribe",
                        move |s| {
                            if owns(s, generation, &ticket) && !s.setup.hearing.changed() {
                                finish.store(true, Ordering::Release);
                                if let Stage::Recording { progress, .. } =
                                    &mut s.setup.hearing.stage
                                {
                                    *progress = Some(MicStatus::Finishing);
                                }
                            }
                        },
                    ));
                }
                body
            }
            _ => body,
        };
        return body
            .child(cancel.on_mount(|_: &mut State, tx| tx.scroll_into_view("setup-mic-stop")));
    }
    body = match &preview.stage {
        Stage::Checked => {
            let message = if matches!(engine, Engine::Local) {
                "Whisper model file found. It hasn’t been loaded or tested by this check."
                    .to_owned()
            } else {
                format!(
                    "{} configuration found. This check didn’t contact the provider or verify the key.",
                    engine.name()
                )
            };
            body.child(status(&message, "setup-mic-checked"))
        }
        Stage::Failed(message) => {
            body.child(theme::hint(t, message).key("setup-mic-error").role("alert"))
        }
        Stage::Stopped => body.child(status(
            "Check stopped. Start a new test to try again.",
            "setup-mic-stopped",
        )),
        Stage::Empty => body.child(status(
            &format!(
                "{} returned no transcription. Check the input volume and try again.",
                engine.name()
            ),
            "setup-mic-empty",
        )),
        Stage::Verified(text) => body
            .child(status(
                &format!(
                    "{} returned a transcription. Listening verified.",
                    engine.name()
                ),
                "setup-mic-verified",
            ))
            .child(theme::title(t, "Final transcription"))
            .child(
                theme::hint(t, text.trim())
                    .key("setup-mic-transcript")
                    .wrap_anywhere(),
            ),
        _ if matches!(engine, Engine::Unsupported(_)) => body,
        _ => body.child(status(
            "No transcription yet. Start the test and speak into your microphone.",
            "setup-mic-idle",
        )),
    };
    if let Engine::Unsupported(reason) = engine {
        return body.child(theme::hint(t, reason).key("setup-stt-unavailable"));
    }
    body.child(theme::button(t, "setup-stt-check", "Check engine", |s| check(s, false))
        .description("Check the local model file or account configuration without recording or contacting a provider."))
        .child(theme::primary(t, "setup-mic-test", "Test microphone", |s| check(s, true))
            .disabled(preview.input().is_none())
            .description("Choose an input first. The test checks the engine and asks for permission before recording."))
}

fn model_choice(s: &State, engine: Engine) -> El {
    let t = &s.theme;
    let local = matches!(engine, Engine::Local);
    let model = s.setup.fields[9].text.trim();
    let generation = s.setup.preview_generation;
    let mut body = col().w_full().min_w(0.0).gap(8.0);
    if local && model == MANAGED_WHISPER_MODEL {
        body = body.child(theme::hint(t, "Downloaded Whisper selected. If the file is missing, download it again or enter your own GGML file path.")
            .key("setup-stt-managed").role("status"));
        if !s.setup_completed {
            body = body.child(col().key(format!("setup-stt-clear-{generation}")).child(
                theme::button(
                    t,
                    "setup-stt-manual",
                    "Use a local path instead",
                    move |s| {
                        if active(s, Step::Hearing) && s.setup.preview_generation == generation {
                            s.setup.set_text(9, "");
                        }
                    },
                ),
            ));
        }
    } else {
        let hint = if !local {
            "Leave blank for the configured model. Changing provider clears this field."
        } else if model.is_empty() {
            "No model selected here. Leave blank for the configured model or paste a local GGML file path."
        } else {
            "Your GGML file path takes priority. Changing provider clears this field."
        };
        body = body
            .child(field(
                s,
                9,
                "setup-stt-model",
                "Transcription model (optional)",
            ))
            .child(theme::hint(t, hint).key("setup-stt-model-guide"));
    }
    if !local || s.setup_completed {
        return body;
    }
    if !cfg!(feature = "whisper-local") {
        body = body.child(theme::hint(t, NO_WHISPER).key("setup-stt-no-whisper"));
    }
    body = body
        .child(theme::hint(t, "Optional download for offline use. Saving a file in this profile’s cache doesn’t load Whisper or verify listening.").key("setup-stt-cache-guide"))
        .child(downloads::view(s, ModelId::Whisper));
    let preview = &s.setup.hearing;
    if matches!(preview.stage, Stage::Selecting) {
        let serial = preview.serial;
        return body.child(
            col()
                .key(format!("setup-stt-selecting-{generation}-{serial}"))
                .child(
                    theme::hint(t, "Checking the downloaded file before selecting it…")
                        .role("status"),
                )
                .child(theme::button(
                    t,
                    "setup-stt-cancel-use",
                    "Cancel selection",
                    move |s| {
                        if active(s, Step::Hearing)
                            && s.setup.preview_generation == generation
                            && s.setup.hearing.serial == serial
                            && matches!(s.setup.hearing.stage, Stage::Selecting)
                        {
                            s.setup.hearing.invalidate(false);
                        }
                    },
                )),
        );
    }
    if matches!(preview.stage, Stage::SelectionFailed) {
        body = body.child(theme::hint(t, "Couldn’t verify this download. Your model choice hasn’t changed. Check the file status and try again.")
            .key("setup-stt-use-error").role("alert"));
    }
    if let Some(offer) = Offer::current(s) {
        let serial = preview.serial;
        let label = if model.is_empty() {
            "Use downloaded model"
        } else {
            "Replace with download"
        };
        body = body.child(col().key(format!("setup-stt-use-{generation}-{serial}-{}-{}", offer.identity, offer.revision))
            .w_full().min_w(0.0).gap(4.0)
            .child(guided(s, "model-whisper-use", theme::button(t, "model-whisper-use", label, move |s| offer.select(s, serial)),
                "This replaces your model choice at launch. It won’t delete your file or give microphone access.")));
    }
    body
}

pub(super) fn view(s: &State) -> El {
    let t = &s.theme;
    let engine = Engine::selected(s);
    let mut body = page(s, "Let your companion hear you")
        .child(theme::hint(t, "Dictation turns your voice into a draft. Your microphone stays off until you choose to use it."))
        .child(theme::hint(t, "After setup, open Voice → Listening to list audio devices, enable and save an input, and adjust voice activity detection."))
        .child(theme::hint(t, "Dictation uses in-app controls only. Choose Dictate in Chat, then Allow and listen for one recording or Not now to cancel.").key("setup-dictation-guide"))
        .child(guided(s, "setup-stt-local", choice(s, "setup-stt-local", "Local Whisper", "sttProvider", "whisper-local"), "Transcribe on this device with an installed Whisper engine and a local GGML file. No API key is needed. Choosing this does not check or download a model."))
        .child(guided(s, "setup-stt-openai", choice(s, "setup-stt-openai", "OpenAI transcription", "sttProvider", "openai-audio-transcription"), "Cloud transcription sends the audio you submit to OpenAI or its configured endpoint. OpenAI requires an API key in Provider settings. Charges may apply. Use a model ID, not a file path."))
        .child(guided(s, "setup-stt-deepgram", choice(s, "setup-stt-deepgram", "Deepgram Nova", "sttProvider", "deepgram-transcription"), "Streaming dictation sends audio to the cloud. A Deepgram account and API key are required."))
        .child(model_choice(s, engine));
    if !matches!(engine, Engine::Unsupported(_)) {
        let selection = if s.setup.draft["sttProvider"]
            .as_str()
            .is_some_and(|id| id.contains(':'))
        {
            "saved account"
        } else if matches!(engine, Engine::Local) {
            "local configuration"
        } else {
            "configured account"
        };
        body = body.child(
            theme::hint(
                t,
                &format!("Selected engine: {} ({selection})", engine.name()),
            )
            .key("setup-stt-selected"),
        );
    }
    if s.setup_completed || matches!(s.setup.hearing.stage, Stage::Selecting) {
        return body;
    }
    body.child(devices(s))
        .child(theme::hint(t, "The test is optional. Its audio and transcript aren’t saved to this profile or inserted into chat. Leaving this step ends the test and clears the result."))
        .child(listening_check(s, engine))
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use anima_runtime::downloads::{DownloadState, ModelSnapshot};
    use rune::{Env, Runtime as Ui, rune_json::Value as Node};
    use std::time::{Duration, Instant};

    const FRAME: f64 = 1.0 / 60.0;

    fn wait(ui: &mut Ui<State>, key: &str) {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(FRAME);
            if ui.find(key).is_some() {
                return;
            }
            assert!(Instant::now() < until, "setup missing {key}");
            std::thread::yield_now();
        }
    }

    fn press(ui: &mut Ui<State>, key: &str) {
        ui.update(|_, tx| tx.scroll_into_view(key));
        ui.frame(FRAME);
        ui.click(key);
        ui.frame(FRAME);
    }

    fn hearing(provider: &str) -> Ui<State> {
        let size = (800., 760.);
        let mut ui = crate::test_app("onboarding", size)
            .headless_runtime_with_on_ready(size, Env::new(true, 1.0));
        wait(&mut ui, "setup-next");
        ui.update(|s, _| {
            let mut draft = s.setup.draft.clone();
            draft["currentStep"] = json!("hearing");
            draft["sttProvider"] = json!(provider);
            draft["sttModel"] = json!("");
            restore(s, draft);
        });
        wait(&mut ui, "setup-step-hearing");
        ui
    }

    fn node<'a>(tree: &'a Node, key: &str) -> Option<&'a Node> {
        if tree.get("key").and_then(Node::as_str) == Some(key) {
            return Some(tree);
        }
        tree.get("children")?
            .as_array()?
            .iter()
            .find_map(|child| node(child, key))
    }

    fn shows(ui: &Ui<State>, key: &str, text: &str) {
        let tree = ui.accessibility_json();
        let item = node(&tree, key).unwrap_or_else(|| panic!("missing {key}"));
        assert!(
            item.to_string().contains(text),
            "{key} should show {text}: {item}"
        );
    }

    // Enter at the worker receipt boundary. Use the real profile's revocable
    // route and work token, never enumerate devices or authorize a stream.
    fn begin(ui: &mut Ui<State>, stage: Stage) -> (u64, Ticket) {
        ui.update(|s, _| {
            let route = s.runtime_handle().unwrap().voice_route().unwrap();
            s.setup.hearing.begin(stage, Some(route));
        });
        let setup = &ui.state.setup;
        (
            setup.preview_generation,
            setup.hearing.work.as_ref().unwrap().ticket.clone(),
        )
    }

    fn recording(ui: &mut Ui<State>) -> (u64, Ticket) {
        begin(
            ui,
            Stage::Recording {
                progress: None,
                finish: Arc::new(AtomicBool::new(false)),
            },
        )
    }

    fn checked(ui: &mut Ui<State>, test: bool) -> (u64, Ticket) {
        let token = begin(ui, Stage::Checking);
        ui.update(|s, _| {
            let engine = Engine::selected(s);
            s.setup.hearing.checked(engine, test, Ok(()));
        });
        ui.frame(FRAME);
        token
    }

    #[test]
    fn restored_browser_and_streaming_choices_explain_native_limits_without_auto_listening() {
        let mut ui = hearing("browser-web-speech-api");
        shows(
            &ui,
            "setup-stt-unavailable",
            "Web Speech API needs a browser",
        );
        assert!(ui.find("setup-mic-test").is_none());
        shows(&ui, "setup-mic-list", "List audio devices");
        shows(&ui, "setup-stt-local-guide", "Transcribe on this device");
        shows(
            &ui,
            "setup-stt-openai-guide",
            "sends the audio you submit to OpenAI",
        );
        shows(
            &ui,
            "setup-stt-deepgram-guide",
            "Deepgram account and API key",
        );
        press(&mut ui, "setup-stt-deepgram");
        shows(
            &ui,
            "setup-stt-unavailable",
            "Deepgram streams audio to the cloud",
        );
        assert!(ui.find("setup-stt-check").is_none());
        press(&mut ui, "setup-stt-local");
        press(&mut ui, "setup-mic-sensitivity-high");
        shows(
            &ui,
            "setup-mic-sensitivity-high",
            "Voice detection sensitivity: High",
        );
        shows(&ui, "setup-mic-sensitivity-high", "\"checked\"");
        shows(&ui, "setup-mic-test", "disabled");
        assert!(ui.find("setup-mic-listing").is_none());
        assert!(ui.find("setup-mic-allow").is_none());
    }

    #[test]
    fn whisper_file_receipt_is_not_verification_and_missing_model_never_requests_access() {
        let mut ui = hearing("whisper-local");
        shows(
            &ui,
            "setup-step-hearing",
            "Select an audio input device for this test only",
        );
        checked(&mut ui, false);
        shows(&ui, "setup-mic-checked", "Whisper model file found");
        shows(
            &ui,
            "setup-mic-checked",
            "been loaded or tested by this check",
        );
        assert!(ui.find("setup-mic-verified").is_none());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.ggml");
        ui.update(|s, _| s.setup.set_text(9, path.to_str().unwrap()));
        ui.frame(FRAME);
        assert!(ui.find("setup-mic-checked").is_none());
        press(&mut ui, "setup-stt-check");
        wait(&mut ui, "setup-mic-error");
        shows(
            &ui,
            "setup-mic-error",
            if cfg!(feature = "whisper-local") {
                "Whisper model unavailable"
            } else {
                "Local Whisper is not included"
            },
        );
        assert!(ui.find("setup-mic-consent").is_none());
        assert!(ui.find("setup-mic-verified").is_none());
    }

    #[test]
    fn speech_then_finish_requires_a_nonblank_final_and_never_edits_the_chat_or_setup_draft() {
        let mut ui = hearing("whisper-local");
        let chat = crate::chat::persist(&ui.state);
        let draft = ui.state.setup.snapshot(Step::Hearing);
        let (generation, ticket) = recording(&mut ui);
        ui.update(|s, _| progress(s, generation, &ticket, MicStatus::Listening));
        ui.frame(FRAME);
        shows(&ui, "setup-mic-listening", "Speak now");
        assert!(ui.find("setup-mic-finish").is_none());
        ui.update(|s, _| progress(s, generation, &ticket, MicStatus::Heard));
        ui.frame(FRAME);
        shows(&ui, "setup-mic-heard", "Hearing you");
        press(&mut ui, "setup-mic-finish");
        ui.update(|s, _| progress(s, generation, &ticket, MicStatus::Listening));
        ui.frame(FRAME);
        shows(&ui, "setup-mic-finishing", "Waiting for a transcription");
        assert!(ui.find("setup-mic-verified").is_none());
        ui.update(|s, _| complete(s, generation, &ticket, Ok(" \n ".into())));
        ui.frame(FRAME);
        shows(
            &ui,
            "setup-mic-empty",
            "Local Whisper returned no transcription",
        );
        assert!(ui.find("setup-mic-verified").is_none());
        let (generation, ticket) = recording(&mut ui);
        ui.update(|s, _| complete(s, generation, &ticket, Ok("quiet violet".into())));
        ui.frame(FRAME);
        shows(&ui, "setup-mic-verified", "Listening verified");
        shows(&ui, "setup-mic-transcript", "quiet violet");
        assert!(ui.find("setup-mic-empty").is_none());
        assert_eq!(crate::chat::persist(&ui.state), chat);
        assert_eq!(ui.state.setup.snapshot(Step::Hearing), draft);
    }

    fn hold_and_stop(ui: &mut Ui<State>, key: &str) -> (f32, f32) {
        ui.update(|_, tx| tx.scroll_into_view(key));
        ui.frame(FRAME);
        let (x, y) = ui.find(key).unwrap();
        ui.pointer_down(x, y);
        ui.frame(FRAME);
        assert!(ui.pressing());
        ui.update(|_, tx| tx.focus("setup-mic-stop", true));
        ui.frame(FRAME);
        ui.key(rune::KeyEvent::from(rune::Key::Enter));
        ui.frame(FRAME);
        assert!(ui.find(key).is_none());
        (x, y)
    }

    fn downloaded(ui: &mut Ui<State>, revision: u64) {
        ui.update(|s, _| {
            s.preview_model_snapshot(ModelSnapshot {
                id: ModelId::Whisper,
                revision,
                verified: true,
                state: DownloadState::Idle,
            });
        });
        ui.frame(FRAME);
    }

    #[test]
    fn held_use_cannot_replace_a_new_file_or_revoke_consent_until_a_fresh_click() {
        let mut ui = hearing("whisper-local");
        let (_, consent) = checked(&mut ui, true);
        downloaded(&mut ui, 10_000);
        ui.update(|_, tx| tx.scroll_into_view("model-whisper-use"));
        ui.frame(FRAME);
        let (x, y) = ui.find("model-whisper-use").unwrap();
        ui.pointer_down(x, y);
        ui.frame(FRAME);
        assert!(ui.pressing());
        downloaded(&mut ui, 10_001);
        assert_eq!(ui.find("model-whisper-use"), Some((x, y)));
        ui.pointer_up(x, y);
        ui.frame(FRAME);
        shows(&ui, "setup-mic-allow", "Allow once");
        assert!(!consent.cancelled());
        // The real, empty profile cannot validate the displayed revision.
        press(&mut ui, "model-whisper-use");
        wait(&mut ui, "setup-stt-use-error");
        assert!(consent.cancelled());
        assert!(ui.find("setup-mic-allow").is_none());
        assert!(ui.find("setup-stt-managed").is_none());
    }

    #[test]
    fn verification_receipts_respect_later_edits_and_explicit_resets_after_navigation() {
        let mut ui = hearing("whisper-local:private-instance");
        ui.update(|s, _| {
            s.setup.draft.as_object_mut().unwrap().remove("sttModel");
        });
        downloaded(&mut ui, 10_000);
        shows(&ui, "setup-stt-selected", "Local Whisper (saved account)");
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("private-instance")
        );
        assert_eq!(request(&ui.state).model, None);
        let old = Offer::current(&ui.state).unwrap();
        // As for the listening check, deliver at the worker boundary rather
        // than installing a real model or changing runtime verification.
        ui.update(|s, _| {
            let ticket = s.setup.hearing.begin(Stage::Selecting, None);
            s.setup.set_text(9, "mine.ggml");
            old.finish(s, &ticket, true);
        });
        ui.frame(FRAME);
        assert_eq!(request(&ui.state).model.as_deref(), Some("mine.ggml"));
        shows(&ui, "model-whisper-use", "Replace with download");
        let current = Offer::current(&ui.state).unwrap();
        ui.update(|s, _| {
            let ticket = s.setup.hearing.begin(Stage::Selecting, None);
            current.finish(s, &ticket, true);
        });
        ui.frame(FRAME);
        shows(&ui, "setup-stt-managed", "Downloaded Whisper selected");
        let target = request(&ui.state);
        assert_eq!(target.provider, "whisper-local:private-instance");
        assert_eq!(target.model.as_deref(), Some(MANAGED_WHISPER_MODEL));
        assert_eq!(
            ui.state.setup.snapshot(Step::Hearing)["sttModel"],
            MANAGED_WHISPER_MODEL
        );
        assert!(ui.find("setup-mic-verified").is_none());
        assert!(ui.find("setup-mic-consent").is_none());
        press(&mut ui, "setup-stt-manual");
        assert_eq!(request(&ui.state).model.as_deref(), Some(""));
        press(&mut ui, "setup-next");
        wait(&mut ui, "setup-step-speech");
        press(&mut ui, "setup-back");
        wait(&mut ui, "setup-step-hearing");
        assert_eq!(request(&ui.state).model.as_deref(), Some(""));
        shows(&ui, "setup-stt-model-guide", "No model selected here");
    }

    #[test]
    fn held_allow_cannot_grant_a_remounted_prompt_for_the_same_engine() {
        let mut ui = hearing("whisper-local");
        assert!(ui.state.setup.hearing.input().is_none());
        let (_, first) = checked(&mut ui, true);
        let (x, y) = hold_and_stop(&mut ui, "setup-mic-allow");
        assert!(first.cancelled());
        let (_, next) = checked(&mut ui, true);
        ui.update(|_, tx| tx.scroll_into_view("setup-mic-allow"));
        ui.frame(FRAME);
        ui.pointer_up(x, y);
        ui.frame(FRAME);
        shows(&ui, "setup-mic-allow", "Allow once");
        assert!(!next.cancelled());
        assert!(ui.find("setup-mic-opening").is_none());
        assert!(ui.find("setup-mic-error").is_none());
        press(&mut ui, "setup-mic-allow");
        shows(&ui, "setup-mic-error", NO_MIC);
    }

    #[test]
    fn held_finish_cannot_transcribe_a_later_recording() {
        let mut ui = hearing("whisper-local");
        let (generation, first) = recording(&mut ui);
        ui.update(|s, _| progress(s, generation, &first, MicStatus::Heard));
        ui.frame(FRAME);
        let (x, y) = hold_and_stop(&mut ui, "setup-mic-finish");
        assert!(first.cancelled());
        let (generation, next) = recording(&mut ui);
        ui.update(|s, _| progress(s, generation, &next, MicStatus::Heard));
        ui.frame(FRAME);
        ui.pointer_up(x, y);
        ui.frame(FRAME);
        shows(&ui, "setup-mic-heard", "Hearing you");
        assert!(ui.find("setup-mic-finishing").is_none());
        press(&mut ui, "setup-mic-finish");
        shows(&ui, "setup-mic-finishing", "Waiting for a transcription");
    }

    #[test]
    fn permission_is_one_shot_and_cloud_disclosure_cancel_and_stop_are_target_bound() {
        let mut ui = hearing("openai-audio-transcription:private-account");
        let (generation, consent) = checked(&mut ui, true);
        shows(&ui, "setup-stt-selected", "OpenAI (saved account)");
        shows(&ui, "setup-mic-consent", "up to 30 seconds");
        shows(&ui, "setup-mic-consent", "even if saved dictation is off");
        shows(
            &ui,
            "setup-mic-disclosure",
            "your audio will be sent to the configured OpenAI",
        );
        shows(&ui, "setup-mic-allow", "Allow and send once");
        assert!(
            !ui.accessibility_json()
                .to_string()
                .contains("private-account")
        );
        press(&mut ui, "setup-mic-stop");
        assert!(consent.cancelled());
        assert!(ui.find("setup-mic-allow").is_none());
        press(&mut ui, "setup-stt-local");
        let (_, local) = checked(&mut ui, true);
        ui.update(|s, _| allow(s, generation, &consent));
        ui.frame(FRAME);
        shows(&ui, "setup-mic-allow", "Allow once");
        shows(&ui, "setup-mic-disclosure", "on your device");
        assert!(!local.cancelled());
        press(&mut ui, "setup-stt-openai");
        assert!(local.cancelled());
        assert!(ui.find("setup-mic-allow").is_none());
        let (generation, ticket) = recording(&mut ui);
        ui.frame(FRAME);
        shows(&ui, "setup-mic-stop", "Stop test");
        press(&mut ui, "setup-mic-stop");
        assert!(ticket.cancelled());
        ui.update(|s, _| complete(s, generation, &ticket, Ok("discarded".into())));
        ui.frame(FRAME);
        shows(&ui, "setup-mic-stopped", "Check stopped");
        assert!(ui.find("setup-mic-transcript").is_none());
    }

    #[test]
    fn empty_named_provider_and_device_and_transcription_errors_stay_distinct() {
        let mut ui = hearing("openai-audio-transcription");
        for (result, key, message) in [
            (
                Ok(String::new()),
                "setup-mic-empty",
                "OpenAI returned no transcription",
            ),
            (
                Err(SampleError::Capture(VoiceError::Unavailable)),
                "setup-mic-error",
                "Microphone unavailable",
            ),
            (
                Err(SampleError::Transcription),
                "setup-mic-error",
                "Listening check failed",
            ),
        ] {
            let (generation, ticket) = recording(&mut ui);
            ui.update(|s, _| complete(s, generation, &ticket, result));
            ui.frame(FRAME);
            shows(&ui, key, message);
            assert!(ui.find("setup-mic-verified").is_none());
            assert!(ui.find("setup-mic-transcript").is_none());
        }
    }

    #[test]
    fn leaving_then_reopening_the_same_engine_rejects_old_capture_and_final() {
        let mut ui = hearing("whisper-local");
        let (generation, old) = recording(&mut ui);
        ui.frame(FRAME);
        press(&mut ui, "setup-next");
        wait(&mut ui, "setup-step-speech");
        assert!(old.cancelled());
        press(&mut ui, "setup-back");
        wait(&mut ui, "setup-step-hearing");
        let (current, ticket) = recording(&mut ui);
        ui.update(|s, _| {
            progress(s, current, &ticket, MicStatus::Listening);
            progress(s, generation, &old, MicStatus::Heard);
            complete(s, generation, &old, Ok("previous test".into()));
        });
        ui.frame(FRAME);
        shows(&ui, "setup-mic-listening", "Speak now");
        assert!(ui.find("setup-mic-transcript").is_none());
        assert!(!ticket.cancelled());
    }

    #[test]
    fn external_listening_change_revokes_prompt_but_allows_a_new_failed_account_check() {
        let mut ui = hearing("openai-audio-transcription:deleted");
        checked(&mut ui, true);
        let handle = ui.state.runtime_handle().unwrap();
        ui.state
            .executor
            .block_on(handle.update::<HearingSettings>(|s| {
                s.tap_to_talk = !s.tap_to_talk;
            }))
            .unwrap();
        wait(&mut ui, "setup-mic-changed");
        assert!(ui.find("setup-mic-allow").is_none());
        press(&mut ui, "setup-stt-check");
        wait(&mut ui, "setup-mic-error");
        shows(&ui, "setup-mic-error", "Cloud transcription unavailable");
        assert!(ui.find("setup-mic-changed").is_none());
        assert!(ui.find("setup-mic-listing").is_none());
        assert!(ui.find("setup-mic-allow").is_none());
    }
}
