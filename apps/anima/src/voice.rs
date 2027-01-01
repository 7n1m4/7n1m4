// SPDX-License-Identifier: MIT

//! Voice profiles, explicit playback, and consent-bound draft dictation.

mod audition;
mod mic_test;
mod presets;
mod profiles;

pub(crate) use profiles::{back, profile_failed, recover_profiles, speech_changed};
#[cfg(feature = "ui-test")]
pub(crate) use profiles::{open_profiles, profiles_ready};

use std::{
    collections::VecDeque,
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anima_core::{
    providers::is_retired_provider_id,
    settings::{AudioDeviceSettings, HearingDetectionMode, HearingSettings, SpeechSettings},
};
use anima_runtime::{
    engines::{TranscriptionDestination, is_safe_recording_label},
    settings::SettingsError,
    voice::{Pcm, VoiceError, VoiceRoute, is_virtual_provider},
};
use rune::{Cx, El, FileDialogOptions, FileHandle, ScrollSpec, TextEdit, Tx, col, el, row, text};
use tokio::{sync::mpsc, task::AbortHandle};

use crate::theme::Selected;
use crate::{State, theme};

pub(crate) const MIC_SECONDS: usize = 30;
const MIC_SAMPLES: usize = 16_000 * MIC_SECONDS;
const WAV_BYTES: usize = 8 * 1024 * 1024;
const INPUT_CHANGED: &str =
    "Listening settings changed or audio stopped. Reload saved settings and try again.";
const RETIRED_TRANSCRIPTION: &str = "This transcription provider is no longer available. Choose a local or OpenAI-compatible provider in Listening.";
const RETIRED_SPEECH: &str =
    "This speech provider is no longer available. Choose a local or OpenAI-compatible provider.";

// An account, its model and its voice are one route. A volume-only edit must
// never restore an older route (or an old Speak replies preference).
const ROUTE: u8 = 1;
const LANGUAGE: u8 = 1 << 1;
const RATE: u8 = 1 << 2;
const PITCH: u8 = 1 << 3;
const VOLUME: u8 = 1 << 4;
const ENABLED: u8 = 1 << 5;
const STUDIO: &str = "virtual-audio-studio";

const HEARING_PROVIDER: u8 = 1;
const HEARING_MODEL: u8 = 1 << 1;
const HEARING_ROUTE: u8 = HEARING_PROVIDER | HEARING_MODEL;
const THRESHOLD: u8 = 1 << 2;
const VAD: u8 = 1 << 3;
const TAP: u8 = 1 << 4;

const INPUT: u8 = 1;
const OUTPUT: u8 = 1 << 1;
const INPUT_ENABLED: u8 = 1 << 2;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Panel {
    #[default]
    Playground,
    Speech,
    Profiles,
    Listening,
}

#[derive(Clone)]
pub(crate) struct Ticket {
    serial: u64,
    cancel: Arc<AtomicBool>,
}

impl Ticket {
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.serial == other.serial && Arc::ptr_eq(&self.cancel, &other.cancel)
    }
}

pub(crate) struct Work {
    pub(crate) ticket: Ticket,
    pub(crate) abort: Option<AbortHandle>,
}

impl Work {
    pub(crate) fn new(serial: &mut u64) -> Self {
        *serial = serial.wrapping_add(1);
        Self {
            ticket: Ticket {
                serial: *serial,
                cancel: Arc::new(AtomicBool::new(false)),
            },
            abort: None,
        }
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        self.ticket.cancel.store(true, Ordering::Release);
        if let Some(abort) = &self.abort {
            abort.abort();
        }
    }
}

struct DraftTarget {
    session: String,
    card: String,
    draft: String,
}

impl DraftTarget {
    fn current(s: &State) -> Self {
        Self {
            session: s.session_id.clone(),
            card: s.card_id.clone(),
            draft: crate::chat::persist(s).map_or_else(String::new, |(_, draft)| draft),
        }
    }

    fn matches(&self, session: &str, card: &str, draft: &str) -> bool {
        self.session == session && self.card == card && self.draft == draft
    }
}

struct MicRequest {
    id: u64,
    target: DraftTarget,
    review: Option<RecordingReview>,
}

#[derive(PartialEq, Eq)]
struct RecordingReview {
    input: String,
    destination: TranscriptionDestination,
}

impl RecordingReview {
    fn disclosure(&self) -> String {
        let input = if self.input.is_empty() {
            "No microphone selected"
        } else {
            &self.input
        };
        let destination = match &self.destination {
            TranscriptionDestination::LocalWhisper => {
                "Whisper on this device. Audio stays on this device.".to_owned()
            }
            TranscriptionDestination::Remote { selector } => {
                format!("Audio goes to remote account {selector} for transcription.")
            }
        };
        format!("Saved input · {input}\n{destination}")
    }
}

struct Capture {
    work: Work,
    route: VoiceRoute,
    finish: Arc<AtomicBool>,
    target: DraftTarget,
    capturing: bool,
    finishing: bool,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.finish.store(true, Ordering::Release);
    }
}

struct PlaybackSummary {
    samples: usize,
    rate: u32,
    channels: u16,
}

struct Editor {
    provider: TextEdit,
    model: TextEdit,
    voice: TextEdit,
    language: TextEdit,
    rate: TextEdit,
    pitch: TextEdit,
    volume: TextEdit,
    enabled: bool,
    input: TextEdit,
    output: TextEdit,
    input_enabled: bool,
    hearing_provider: TextEdit,
    hearing_model: TextEdit,
    threshold: TextEdit,
    vad: bool,
    tap: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            provider: TextEdit::new(""),
            model: TextEdit::new(""),
            voice: TextEdit::new(""),
            language: TextEdit::new("en-US"),
            rate: TextEdit::new("1"),
            pitch: TextEdit::new("0"),
            volume: TextEdit::new("1"),
            enabled: false,
            input: TextEdit::new(""),
            output: TextEdit::new(""),
            input_enabled: false,
            hearing_provider: TextEdit::new(""),
            hearing_model: TextEdit::new(""),
            threshold: TextEdit::new("0.6"),
            vad: true,
            tap: true,
        }
    }
}

/// View-local edits and owned audio work. Construction never touches an audio host.
#[derive(Default)]
pub struct VoiceView {
    panel: Panel,
    reveal_hearing_provider: bool,
    editor: Editor,
    profiles: profiles::Profiles,
    speech_ready: bool,
    speech_loading: bool,
    speech_generation: u64,
    // Deleting a primary account can pin a bare family to that exact account.
    // While the route is dirty, keep the selector the user actually edited.
    original_route: (String, String, String),
    resetting_route: bool,
    hearing: Option<HearingSettings>,
    presets: presets::Draft,
    original_hearing_route: Option<(String, String, String)>,
    resetting_hearing: bool,
    audio: Option<AudioDeviceSettings>,
    device_failed: bool,
    device_saved: bool,
    device_visit: u64,
    input_route: Option<VoiceRoute>,
    destination: Option<TranscriptionDestination>,
    dirty: [u8; 3],
    edits: [u64; 3],
    saving: [bool; 3],
    load_errors: [bool; 3],
    loading: Option<Work>,
    serial: u64,
    test_text: TextEdit,
    audition: audition::Audition,
    playback: Option<Work>,
    picking: Option<Work>,
    mic_test: mic_test::MicTest,
    capture: Option<Capture>,
    listing: Option<Work>,
    pending_mic: Option<MicRequest>,
    input_devices: Vec<DeviceChoice>,
    output_devices: Vec<DeviceChoice>,
    device_list: Option<u64>,
    dictation_finals: Vec<String>,
    picked_name: Option<String>,
    picked_transcript: Option<String>,
    playback_status: Option<String>,
    error: Option<&'static str>,
    status: Option<String>,
}

impl VoiceView {
    pub(crate) fn open_provider(&mut self, panel: Panel) {
        self.select_panel(panel);
        self.reveal_hearing_provider = panel == Panel::Listening;
    }

    fn select_panel(&mut self, panel: Panel) {
        self.reveal_hearing_provider = false;
        if self.panel != panel {
            if self.panel == Panel::Playground && self.picking.is_some() {
                self.picking = None;
                // Opening the picker leaves the last completed transcript and
                // its name visible until a new recording is actually chosen.
                if self.picked_transcript.is_none() {
                    self.picked_name = None;
                }
            }
            self.cancel_preview();
            self.mic_test.cancel();
            self.device_visit = self.device_visit.wrapping_add(1);
            self.device_saved = false;
            self.panel = panel;
        }
    }

    fn install_audio(&mut self, saved: AudioDeviceSettings) {
        let dirty = self.dirty[2];
        if dirty & INPUT == 0 {
            self.editor.input.replace_text(&saved.selected_input_device);
        }
        if dirty & OUTPUT == 0 {
            self.editor
                .output
                .replace_text(&saved.selected_output_device);
        }
        if dirty & INPUT_ENABLED == 0 {
            self.editor.input_enabled = saved.input_enabled;
        }
        self.audio = Some(saved);
    }

    fn mark(&mut self, section: usize, fields: u8) {
        if section == 1 {
            self.presets.clear_validation();
        }
        self.dirty[section] |= fields;
        self.edits[section] = self.edits[section].wrapping_add(1);
        self.device_saved = false;
        self.error = None;
        self.status = None;
    }

    fn edit_hearing_route(&mut self, field: u8) {
        if self.dirty[1] & HEARING_ROUTE == 0 {
            // The UI shows only the effective model; the writer checks both
            // stored model fields, including the hidden catalog selection.
            self.original_hearing_route = self.hearing.as_ref().map(|h| {
                (
                    h.active_provider.clone(),
                    h.active_model.clone(),
                    h.active_custom_model.clone(),
                )
            });
        }
        self.mark(1, field);
    }

    fn install_hearing(&mut self, saved: HearingSettings) {
        let dirty = self.dirty[1];
        let e = &mut self.editor;
        if dirty & HEARING_ROUTE == 0 {
            self.original_hearing_route = None;
            e.hearing_provider.replace_text(&saved.active_provider);
            let model = saved.active_model.trim();
            e.hearing_model.replace_text(if model == "custom" {
                saved.active_custom_model.trim()
            } else {
                model
            });
        }
        if dirty & THRESHOLD == 0 {
            e.threshold.replace_text(saved.vad_threshold.to_string());
        }
        if dirty & VAD == 0 {
            e.vad = saved.detection_mode == HearingDetectionMode::Vad;
        }
        if dirty & TAP == 0 {
            e.tap = saved.tap_to_talk;
        }
        self.presets.install(&saved, dirty);
        self.hearing = Some(saved);
        // A request from Chat can precede the first saved settings read.
        if self.pending_mic.is_some() {
            self.reject_retired_input();
        }
    }

    fn install_route(&mut self, provider: String, model: String, voice: String) {
        self.editor.provider.replace_text(&provider);
        self.editor.model.replace_text(&model);
        self.editor.voice.replace_text(&voice);
        self.original_route = (provider, model, voice);
    }

    fn install_speech(&mut self, saved: SpeechSettings) {
        self.speech_ready = true;
        self.load_errors[0] = false;
        let dirty = self.dirty[0];
        if dirty & ROUTE == 0 {
            self.install_route(saved.active_provider, saved.active_model, saved.voice);
        }
        let e = &mut self.editor;
        if dirty & LANGUAGE == 0 {
            e.language.replace_text(&saved.language);
        }
        for (part, field, value) in [
            (RATE, &mut e.rate, saved.rate),
            (PITCH, &mut e.pitch, saved.pitch),
            (VOLUME, &mut e.volume, saved.output_volume),
        ] {
            if dirty & part == 0 {
                field.replace_text(value.to_string());
            }
        }
        if dirty & ENABLED == 0 {
            e.enabled = saved.enabled;
        }
    }

    fn begin_speech_write(&mut self) {
        // An invalidation can arrive before its own receipt. Fence earlier
        // reads and resnapshot once the writer has settled.
        self.speech_generation = self.speech_generation.wrapping_add(1);
        self.speech_loading = false;
        self.saving[0] = true;
        self.error = None;
        self.status = None;
    }

    fn prepare_playback(&mut self) -> Option<(Ticket, String)> {
        if self.playback.is_some() {
            return None;
        }
        self.status = None;
        self.cancel_preview();
        self.error = None;
        if self.test_text.text.trim().is_empty() {
            self.error = Some("Enter some text to try this voice.");
            return None;
        }
        let work = Work::new(&mut self.serial);
        let ticket = work.ticket.clone();
        self.playback = Some(work);
        Some((ticket, self.test_text.text.clone()))
    }

    fn finish_playback(
        &mut self,
        ticket: &Ticket,
        result: Result<PlaybackSummary, VoiceError>,
    ) -> bool {
        if !self.owns_preview(ticket) {
            return false;
        }
        let output = self.audition.output_pending();
        self.cancel_preview();
        match result {
            Ok(summary) => {
                self.playback_status = Some(format!(
                    "Completed · Played {:.1} seconds · {} Hz · {} channel(s).",
                    summary.samples as f64 / summary.channels as f64 / summary.rate as f64,
                    summary.rate,
                    summary.channels
                ))
            }
            Err(error) => self.audition.failure = Some(audition::failure(&error, output)),
        }
        true
    }

    fn reject_retired_input(&mut self) -> bool {
        if self
            .hearing
            .as_ref()
            .is_some_and(|h| is_retired_provider_id(&h.active_provider))
        {
            self.pending_mic = None;
            self.error = Some(RETIRED_TRANSCRIPTION);
            return true;
        }
        false
    }

    fn recording_review(&self) -> Result<RecordingReview, &'static str> {
        if self.load_errors[1] || self.load_errors[2] {
            return Err("Reload your listening and device settings before trying again.");
        }
        let audio = self
            .audio
            .as_ref()
            .ok_or("Load audio settings before listening.")?;
        let input = &audio.selected_input_device;
        if !input.is_empty()
            && (!is_safe_recording_label(input) || ambiguous(&self.input_devices, input))
        {
            return Err(
                "Choose a uniquely named microphone with a readable name in Listening and save it.",
            );
        }
        let destination = self.destination.clone().ok_or("Cannot verify the saved transcription account. Check the account and model in Listening before recording.")?;
        Ok(RecordingReview {
            input: input.clone(),
            destination,
        })
    }

    fn request_mic(&mut self, target: DraftTarget) {
        if self.loading.is_none() && self.reject_retired_input() {
            return;
        }
        self.error = None;
        let review = if self.loading.is_some() {
            None
        } else {
            match self.recording_review() {
                Ok(review) => Some(review),
                Err(message) => {
                    self.error = Some(message);
                    None
                }
            }
        };
        self.serial = self.serial.wrapping_add(1);
        self.pending_mic = Some(MicRequest {
            id: self.serial,
            target,
            review,
        });
    }

    // A queued Allow or Cancel belongs only to the prompt that rendered it.
    fn take_mic_request(&mut self, id: u64) -> Option<MicRequest> {
        self.pending_mic.take_if(|request| request.id == id)
    }

    fn playground_input_busy(&self) -> bool {
        self.picking.is_some() || self.mic_test.busy()
    }

    fn authorized_input(&mut self) -> Option<VoiceRoute> {
        if self.loading.is_some() || self.saving[1] || self.saving[2] {
            self.error = Some("Wait for your listening and device settings before trying again.");
            return None;
        }
        if self.load_errors[1] || self.load_errors[2] {
            self.error = Some("Reload your listening and device settings before trying again.");
            return None;
        }
        if self.reject_retired_input() {
            return None;
        }
        let Some(route) = self
            .input_route
            .as_ref()
            .filter(|route| !route.input_changed())
        else {
            self.error = Some(INPUT_CHANGED);
            return None;
        };
        Some(route.clone())
    }

    /// A sent or switched draft must not receive a late dictation result.
    pub(crate) fn cancel_dictation(&mut self) {
        self.pending_mic = None;
        self.capture = None;
    }

    fn cancel(&mut self) {
        self.reveal_hearing_provider = false;
        self.cancel_preview();
        self.picking = None;
        self.mic_test.cancel();
        self.cancel_dictation();
        self.listing = None;
        self.loading = None;
        self.speech_generation = self.speech_generation.wrapping_add(1);
        self.speech_loading = false;
        self.resetting_route = false;
        self.resetting_hearing = false;
        self.profiles.cancel_read();
        self.device_visit = self.device_visit.wrapping_add(1);
        self.device_saved = false;
        self.status = None;
    }
}

impl Drop for VoiceView {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub(crate) fn audio_error(error: &VoiceError) -> &'static str {
    match error {
        VoiceError::Unavailable => {
            "Voice is unavailable. Check the saved provider, model, and audio device. Missing local models are not downloaded automatically."
        }
        VoiceError::Denied => {
            "Audio access was denied or the output is muted. Check permissions, input enablement, and volume."
        }
        VoiceError::InvalidAudio => {
            "The audio is empty, unsupported, or longer than 30 seconds. Choose a shorter audio recording."
        }
        VoiceError::Cancelled => "Audio was cancelled.",
        VoiceError::Failed => {
            "Audio could not finish. Check the selected device or provider, then try again."
        }
        VoiceError::Runtime(_) => {
            "Your local profile is not available. Reopen it before trying voice again."
        }
    }
}

/// Accepted settings writes outlive their panel, Stop and navigation.
pub(crate) fn committing(s: &State) -> bool {
    s.voice.saving.iter().any(|saving| *saving)
}

/// A rejected submission remains recoverable across Stop, navigation and Quit.
pub(crate) fn device_failed(s: &State) -> bool {
    s.voice.device_failed || s.voice.presets.failed != 0
}

pub(crate) fn recover_devices(s: &mut State) {
    s.voice.select_panel(Panel::Listening);
}

#[cfg(feature = "ui-test")]
pub(crate) fn open_devices(s: &mut State) {
    s.voice.select_panel(Panel::Listening);
}

#[cfg(feature = "ui-test")]
pub(crate) fn devices_ready(s: &State) -> bool {
    let v = &s.voice;
    s.screen == crate::Screen::Voice
        && v.panel == Panel::Listening
        && v.loading.is_none()
        && !v.speech_loading
        && !committing(s)
        && !v.load_errors.contains(&true)
        && !device_failed(s)
        && v.error.is_none()
        && v.hearing.is_some()
        && v.listing.is_none()
        && v.device_list.is_none()
        && v.pending_mic.is_none()
        && v.capture.is_none()
        && v.playback.is_none()
        && v.audio.as_ref().is_some_and(|saved| {
            v.editor.input.text.as_str() == saved.selected_input_device
                && v.editor.output.text.as_str() == saved.selected_output_device
                && v.editor.input_enabled == saved.input_enabled
        })
}

fn reload(s: &mut State) {
    s.voice.pending_mic = None;
    s.voice.cancel_preview();
    s.voice.mic_test.cancel();
    refresh(s);
}

/// Provider events do not name the account. Ignore unrelated edits, but
/// retire revoked consent even when no capture worker has started yet.
pub(crate) fn providers_changed(s: &mut State) {
    s.voice.mic_test.cancel_if_revoked();
    s.voice.cancel_revoked_preview();
    if s.voice.loading.is_some()
        || s.voice
            .input_route
            .as_ref()
            .is_none_or(|route| route.input_changed() || route.output_changed())
    {
        refresh(s);
    }
}

/// Refresh saved settings independently. This does not enumerate or open devices.
pub(crate) fn refresh(s: &mut State) {
    if !s.ready() {
        return;
    }
    speech_changed(s);
    s.voice.cancel_revoked_preview();
    s.voice.mic_test.cancel_if_revoked();
    // A lag resnapshot may cover unrelated edits. Only revoke consent tied
    // to a superseded input; authorized_input covers the click-first case.
    if s.voice
        .input_route
        .as_ref()
        .is_none_or(VoiceRoute::input_changed)
        && s.voice.pending_mic.take().is_some()
    {
        s.voice.error = Some(INPUT_CHANGED);
    }
    let route = s.runtime_handle().and_then(|h| h.voice_route().ok());
    let review_route = route.clone();
    let work = Work::new(&mut s.voice.serial);
    let ticket = work.ticket.clone();
    s.voice.loading = Some(work);
    s.task(
        move |runtime| async move {
            // A closed panel can retire this work before its first poll.
            if ticket.cancelled() {
                return None;
            }
            let (hearing, audio, accounts, destination) = tokio::join!(
                runtime.settings::<HearingSettings>(),
                runtime.settings::<AudioDeviceSettings>(),
                runtime.audition_accounts(),
                async {
                    review_route
                        .as_ref()?
                        .transcription_destination()
                        .await
                        .ok()
                },
            );
            Some((ticket, hearing, audio, accounts, destination))
        },
        |s, result| {
            let Some((ticket, hearing, audio, accounts, destination)) = result else {
                return;
            };
            if ticket.cancelled() {
                return;
            }
            let v = &mut s.voice;
            v.loading = None;
            v.audition.install(accounts);
            v.input_route = route;
            v.destination = destination;
            v.load_errors[1] = hearing.is_err();
            v.load_errors[2] = audio.is_err();
            let reset = std::mem::take(&mut v.resetting_hearing);
            if let Ok(value) = hearing {
                if reset {
                    v.dirty[1] &= !HEARING_ROUTE;
                }
                v.install_hearing(value);
            }
            if let Ok(value) = audio {
                v.install_audio(value);
            }
            // Chat can ask before the first load. Give the resolved prompt a
            // fresh path so a press begun while loading cannot approve it.
            if let Some(request) = v.pending_mic.take() {
                v.request_mic(request.target);
            }
        },
    );
}

fn number(value: &str, min: f64, max: f64, message: &'static str) -> Result<f64, &'static str> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite() && (min..=max).contains(value))
        .ok_or(message)
}

fn save_speech(s: &mut State) {
    if !s.interactive() || s.voice.saving[0] || !s.voice.speech_ready || s.voice.resetting_route {
        return;
    }
    let e = &s.voice.editor;
    let dirty = s.voice.dirty[0];
    if (dirty & ROUTE != 0 || dirty & ENABLED != 0 && e.enabled)
        && is_retired_provider_id(&e.provider.text)
    {
        s.voice.error = Some(RETIRED_SPEECH);
        return;
    }
    if dirty & ROUTE != 0 && is_virtual_provider(&e.provider.text) {
        s.voice.error = Some(
            "Choose a saved voice in Voice profiles instead of entering a local profile ID here.",
        );
        return;
    }
    let parsed = (|| {
        Ok::<_, &'static str>((
            number(&e.rate.text, 0.25, 4.0, "Rate must be between 0.25 and 4.")?,
            number(
                &e.pitch.text,
                -20.0,
                20.0,
                "Pitch must be between -20 and 20.",
            )?,
            number(&e.volume.text, 0.0, 1.0, "Volume must be between 0 and 1.")?,
        ))
    })();
    let (rate, pitch, volume) = match parsed {
        Ok(values) => values,
        Err(error) => {
            s.voice.error = Some(error);
            return;
        }
    };
    let route = (dirty & ROUTE != 0).then(|| {
        (
            e.provider.text.trim().to_owned(),
            e.model.text.trim().to_owned(),
            e.voice.text.trim().to_owned(),
        )
    });
    let expected = route.as_ref().map(|_| s.voice.original_route.clone());
    let language = (dirty & LANGUAGE != 0).then(|| e.language.text.trim().to_owned());
    let enabled = e.enabled;
    s.cancel_pending_speech();
    s.voice.cancel_preview();
    let edit = s.voice.edits[0];
    s.voice.begin_speech_write();
    s.task(
        move |runtime| async move {
            runtime
                .update_speech(expected, move |value| {
                    if let Some((provider, model, voice)) = route {
                        value.active_provider = provider;
                        value.active_model = model;
                        value.voice = voice;
                    }
                    if let Some(language) = language {
                        value.language = language;
                    }
                    if dirty & RATE != 0 {
                        value.rate = rate;
                    }
                    if dirty & PITCH != 0 {
                        value.pitch = pitch;
                    }
                    if dirty & VOLUME != 0 {
                        value.output_volume = volume;
                    }
                    if dirty & ENABLED != 0 {
                        value.enabled = enabled;
                    }
                })
                .await
        },
        move |s, result| {
            s.voice.saving[0] = false;
            match result {
                Ok(value) => {
                    if s.voice.edits[0] == edit {
                        s.voice.dirty[0] = 0;
                    }
                    s.voice.install_speech(value);
                    s.voice.status = Some("Voice settings saved.".into());
                }
                Err(SettingsError::Invalid) if dirty & ROUTE != 0 => {
                    s.voice.error = Some("The saved voice choice changed. Your edits are still here. Discard voice choice edits to review the current account before saving.");
                }
                Err(_) => {
                    s.voice.error =
                        Some("Could not save voice settings. Your edits are still here.")
                }
            }
            speech_changed(s);
        },
    );
}

fn save_hearing(s: &mut State) {
    if !s.interactive()
        || s.voice.saving[1]
        || s.voice.saving[2]
        || s.voice.load_errors[1]
        || s.voice.hearing.is_none()
        || s.voice.resetting_hearing
    {
        return;
    }
    let dirty = s.voice.dirty[1];
    s.voice.presets.clear_validation();
    if dirty & HEARING_ROUTE != 0 && is_retired_provider_id(&s.voice.editor.hearing_provider.text) {
        s.voice.error = Some(RETIRED_TRANSCRIPTION);
        return;
    }
    let threshold = if dirty & THRESHOLD != 0 {
        match number(
            &s.voice.editor.threshold.text,
            0.0,
            1.0,
            "VAD sensitivity must be between 0 and 1.",
        ) {
            Ok(value) => Some(value),
            Err(error) => {
                s.voice.error = Some(error);
                return;
            }
        }
    } else {
        None
    };
    let Ok(presets) = s.voice.presets.changes(dirty) else {
        // The invalid row reveals its own alert, not the top of the page.
        s.voice.error = None;
        return;
    };
    // A pending picker or utterance was authorized for the previous provider.
    s.voice.picking = None;
    s.voice.cancel_dictation();
    let e = &s.voice.editor;
    let expected = s.voice.original_hearing_route.clone();
    let provider =
        (dirty & HEARING_PROVIDER != 0).then(|| e.hearing_provider.text.trim().to_owned());
    let model = (dirty & HEARING_MODEL != 0).then(|| e.hearing_model.text.trim().to_owned());
    let (vad, tap) = (e.vad, e.tap);
    let edit = s.voice.edits[1];
    let submitted = presets.as_ref().map(|(_, edited)| edited.clone());
    s.voice.saving[1] = true;
    s.voice.error = None;
    s.voice.status = None;
    s.task(
        move |runtime| async move {
            let change = move |value: &mut HearingSettings| {
                if let Some(provider) = provider {
                    value.active_provider = provider;
                }
                if let Some(model) = model {
                    value.active_model = model;
                    value.active_custom_model.clear();
                }
                if let Some(threshold) = threshold {
                    value.vad_threshold = threshold;
                }
                if dirty & VAD != 0 {
                    value.detection_mode = if vad {
                        HearingDetectionMode::Vad
                    } else {
                        HearingDetectionMode::Manual
                    };
                }
                if dirty & TAP != 0 {
                    value.tap_to_talk = tap;
                }
            };
            match presets {
                Some((original, edited)) => runtime
                    .update_hearing_with_presets(expected, original, edited, change)
                    .await,
                None => runtime.update_hearing(expected, change).await,
            }
        },
        move |s, result| {
            s.voice.saving[1] = false;
            match result {
                Ok(value) => {
                    s.voice.presets.failed = 0;
                    if s.voice.edits[1] == edit {
                        s.voice.dirty[1] = 0;
                        s.voice.status = Some("Listening settings saved.".into());
                    } else {
                        if let Some(submitted) = submitted {
                            s.voice.presets.rebase(dirty, submitted);
                        }
                        if dirty & HEARING_ROUTE != 0 {
                            s.voice.original_hearing_route = Some((
                                value.active_provider.clone(),
                                value.active_model.clone(),
                                value.active_custom_model.clone(),
                            ));
                        }
                    }
                    s.voice.install_hearing(value);
                    refresh(s);
                }
                Err(_) if dirty & presets::BOTH != 0 => s.voice.presets.reject(dirty),
                Err(SettingsError::Invalid) if dirty & HEARING_ROUTE != 0 => {
                    s.voice.error = Some("The saved listening account changed. Your edits are still here. Discard account edits to review the current choice before saving.");
                }
                Err(_) => {
                    s.voice.error =
                        Some("Could not save listening settings. Your edits are still here.")
                }
            }
        },
    );
}

fn discard_devices(s: &mut State) {
    let v = &mut s.voice;
    if v.saving[2] {
        return;
    }
    v.device_failed = false;
    v.dirty[2] = 0;
    v.error = None;
    if let Some(saved) = v.audio.take() {
        v.install_audio(saved);
    }
    reload(s);
}

fn save_devices(s: &mut State) {
    if !s.interactive()
        || s.voice.saving[1]
        || s.voice.saving[2]
        || s.voice.listing.is_some()
        || s.voice.loading.is_some()
    {
        return;
    }
    if s.voice.load_errors[2] || s.voice.audio.is_none() {
        s.voice.error = Some("Audio devices haven’t loaded. Retry before saving.");
        return;
    }
    let e = &s.voice.editor;
    let dirty = s.voice.dirty[2];
    if e.input
        .text
        .chars()
        .chain(e.output.text.chars())
        .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
    {
        s.voice.error =
            Some("Enter one device name per field, without line breaks or control characters.");
        return;
    }
    if ambiguous(&s.voice.input_devices, &e.input.text)
        || ambiguous(&s.voice.output_devices, &e.output.text)
    {
        s.voice.error =
            Some("More than one device has this name. Rename one or choose another device.");
        return;
    }
    let input = (dirty & INPUT != 0).then(|| e.input.text.trim().to_owned());
    let output = (dirty & OUTPUT != 0).then(|| e.output.text.trim().to_owned());
    let enabled = e.input_enabled;
    s.cancel_pending_speech();
    s.voice.cancel_preview();
    s.voice.picking = None;
    s.voice.cancel_dictation();
    let edit = s.voice.edits[2];
    let visit = s.voice.device_visit;
    s.voice.saving[2] = true;
    s.voice.device_failed = false;
    s.voice.device_saved = false;
    s.voice.error = None;
    s.voice.status = None;
    s.task(
        move |runtime| async move {
            runtime
                .update::<AudioDeviceSettings>(move |value| {
                    if let Some(input) = input {
                        value.selected_input_device = input;
                    }
                    if let Some(output) = output {
                        value.selected_output_device = output;
                    }
                    if dirty & INPUT_ENABLED != 0 {
                        value.input_enabled = enabled;
                    }
                })
                .await
        },
        move |s, result| {
            let v = &mut s.voice;
            v.saving[2] = false;
            match result {
                Ok(value) => {
                    if v.edits[2] == edit {
                        v.dirty[2] = 0;
                        v.device_saved = v.device_visit == visit;
                    }
                    v.install_audio(value);
                    // Retire any pre-commit read even if the invalidation and
                    // the write receipt arrived in the opposite order.
                    if s.screen == crate::Screen::Voice && s.interactive() && !s.window_hidden() {
                        refresh(s);
                    }
                }
                Err(_) => v.device_failed = true,
            }
        },
    );
}

pub(crate) struct DeviceChoice {
    pub(crate) name: String,
    pub(crate) ambiguous: bool,
}

pub(crate) fn device_choices(mut names: Vec<String>) -> Vec<DeviceChoice> {
    names.sort_unstable_by(|a, b| a.trim().cmp(b.trim()));
    let mut choices = Vec::<DeviceChoice>::new();
    for name in names {
        if name.trim().is_empty() {
            continue;
        }
        if let Some(previous) = choices.last_mut().filter(|c| c.name.trim() == name.trim()) {
            previous.ambiguous = true;
        } else {
            choices.push(DeviceChoice {
                name,
                ambiguous: false,
            });
        }
    }
    choices
}

fn ambiguous(devices: &[DeviceChoice], selected: &str) -> bool {
    devices
        .iter()
        .any(|device| device.ambiguous && device.name.trim() == selected.trim())
}

fn list_devices(s: &mut State) {
    if !s.interactive() || s.voice.listing.is_some() || s.voice.saving[2] || s.voice.load_errors[2]
    {
        return;
    }
    let work = Work::new(&mut s.voice.serial);
    let ticket = work.ticket.clone();
    s.voice.listing = Some(work);
    let worker_ticket = ticket.clone();
    s.task(
        move |_| async move {
            if worker_ticket.cancelled() {
                return Err(VoiceError::Cancelled);
            }
            anima_runtime::device::devices().await
        },
        move |s, result| {
            if !s
                .voice
                .listing
                .as_ref()
                .is_some_and(|work| work.ticket.same(&ticket))
            {
                return;
            }
            s.voice.listing = None;
            match result {
                Ok((inputs, outputs)) => {
                    s.voice.input_devices = device_choices(inputs);
                    s.voice.output_devices = device_choices(outputs);
                    s.voice.device_list = Some(ticket.serial);
                }
                Err(error) => s.voice.error = Some(audio_error(&error)),
            }
        },
    );
}

/// Leaving Voice retires only this view's work, never unrelated reply speech.
pub(crate) fn leave(s: &mut State) {
    s.voice.cancel();
}

/// Explicit Stop all audio, backgrounding, and shutdown also revoke chat audio.
pub(crate) fn stop(s: &mut State) {
    if let Some(runtime) = s.runtime_handle() {
        let _ = runtime.stop_audio();
    }
    s.cancel_pending_speech();
    s.voice.cancel();
}

fn finish_capture(s: &mut State, ticket: &Ticket) {
    if let Some(capture) = &mut s.voice.capture
        && capture.work.ticket.same(ticket)
    {
        capture.finishing = true;
        capture.capturing = false;
        capture.finish.store(true, Ordering::Release);
    }
}

fn discard_capture(s: &mut State, ticket: &Ticket) {
    if s.voice
        .capture
        .as_ref()
        .is_some_and(|c| c.work.ticket.same(ticket))
    {
        s.voice.cancel_dictation();
    }
}

/// Ask for microphone consent for this draft; a final never sends a chat turn.
pub(crate) fn listen(s: &mut State) {
    if s.voice.capture.is_some() || s.voice.mic_test.busy() {
        return;
    }
    let target = DraftTarget::current(s);
    if s.screen != crate::Screen::Voice {
        s.navigate(crate::Screen::Voice);
    }
    s.voice.request_mic(target);
}

fn allow_mic(s: &mut State, id: u64) {
    let Some(request) = s.voice.take_mic_request(id) else {
        return;
    };
    let Some(route) = s.voice.authorized_input() else {
        return;
    };
    if request.review.is_none() || request.review != s.voice.recording_review().ok() {
        s.voice.error = Some(INPUT_CHANGED);
        return;
    }
    let target = request.target;
    let Some(audio) = s.voice.audio.as_ref() else {
        s.voice.error = Some("Load audio settings before listening.");
        return;
    };
    if audio.selected_input_device.trim().is_empty() {
        s.voice.error = Some("Choose an input device and save it before listening.");
        return;
    }
    if !audio.input_enabled {
        s.voice.error = Some("Enable microphone input and save audio devices before listening.");
        return;
    }
    let Some(hearing) = s.voice.hearing.clone() else {
        s.voice.error = Some("Load listening settings before listening.");
        return;
    };
    if hearing.active_provider.trim().is_empty() {
        s.voice.error = Some("Choose a transcription provider in Listening settings first.");
        return;
    }
    let input = audio.selected_input_device.clone();
    let work = Work::new(&mut s.voice.serial);
    let ticket = work.ticket.clone();
    let finish = Arc::new(AtomicBool::new(false));
    s.voice.capture = Some(Capture {
        work,
        route: route.clone(),
        finish: finish.clone(),
        target,
        capturing: false,
        finishing: false,
    });
    s.voice.error = None;
    s.voice.status = None;
    let app = s.app.clone();
    let worker_ticket = ticket.clone();
    let job = s.executor.spawn(async move {
        let result = tokio::select! {
            biased;
            _ = route.input_revoked() => Err(VoiceError::Cancelled),
            result = async {
                let samples = record_utterance(input, hearing, finish, worker_ticket.clone(), |ticket, status| {
                    microphone_status(&app, ticket, status);
                }).await?;
                route.transcribe(samples).await
            } => result,
        };
        app.update(move |s, _| finish_dictation(s, &worker_ticket, result));
    });
    if let Some(capture) = &mut s.voice.capture
        && capture.work.ticket.same(&ticket)
    {
        capture.work.abort = Some(job.abort_handle());
    }
}

#[derive(Clone, Copy)]
pub(crate) enum MicStatus {
    Listening,
    Heard,
    Finishing,
}

fn microphone_status(app: &rune::AppHandle<State>, ticket: Ticket, status: MicStatus) {
    app.update(move |s, _| {
        if let Some(capture) = &mut s.voice.capture
            && capture.work.ticket.same(&ticket)
            && !capture.route.input_changed()
            && !capture.finishing
        {
            capture.finishing = matches!(status, MicStatus::Finishing);
            capture.capturing = !capture.finishing;
        }
    });
}

fn finish_dictation(s: &mut State, ticket: &Ticket, result: Result<String, VoiceError>) {
    let Some(capture) = s.voice.capture.take_if(|c| c.work.ticket.same(ticket)) else {
        return;
    };
    if capture.route.input_changed() {
        s.voice.error = Some(INPUT_CHANGED);
        return;
    }
    let value = match result {
        Ok(value) if value.trim().is_empty() => {
            s.voice.error =
                Some("No words were recognized. Speak closer to the microphone and try again.");
            return;
        }
        Ok(value) => value,
        Err(error) => {
            s.voice.error = Some(audio_error(&error));
            return;
        }
    };
    let draft = crate::chat::persist(s).map_or_else(String::new, |(_, draft)| draft);
    if capture.target.matches(&s.session_id, &s.card_id, &draft) {
        crate::chat::dictated(s, value.clone());
    } else {
        s.voice.error = Some(
            "Your draft or conversation changed while listening. Recognized words are kept here, not inserted into another draft.",
        );
    }
    s.voice.dictation_finals.push(value);
}

fn pcm_rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples
        .iter()
        .map(|sample| {
            let normalized = f64::from(*sample) / 32_768.0;
            normalized * normalized
        })
        .sum::<f64>()
        / samples.len() as f64)
        .sqrt() as f32
}

struct VadGate {
    enabled: bool,
    entry: f32,
    exit: f32,
    speaking: bool,
    tail: usize,
    buffered: VecDeque<Vec<i16>>,
    buffered_samples: usize,
}

impl VadGate {
    fn new(enabled: bool, threshold: f64) -> Self {
        let enabled = enabled && threshold.is_finite() && threshold > 0.0 && threshold <= 1.0;
        Self {
            enabled,
            entry: (threshold * 0.1) as f32,
            exit: (threshold / 30.0) as f32,
            speaking: false,
            tail: 0,
            buffered: VecDeque::new(),
            buffered_samples: 0,
        }
    }
    fn reset(&mut self) {
        self.speaking = false;
        self.tail = 0;
        self.buffered.clear();
        self.buffered_samples = 0;
    }
    fn filter(&mut self, chunk: Vec<i16>, mut emit: impl FnMut(Vec<i16>)) {
        if chunk.is_empty() {
            return;
        }
        if !self.enabled {
            emit(chunk);
            return;
        }
        let level = pcm_rms(&chunk);
        if self.speaking {
            if level >= self.exit {
                self.tail = 0;
            } else {
                self.tail = self.tail.saturating_add(chunk.len());
            }
            if self.tail <= 6_400 {
                emit(chunk);
                return;
            }
            self.speaking = false;
            self.tail = 0;
        } else if level >= self.entry {
            self.speaking = true;
            while let Some(before) = self.buffered.pop_front() {
                emit(before);
            }
            self.buffered_samples = 0;
            emit(chunk);
            return;
        }
        self.buffered_samples += chunk.len();
        self.buffered.push_back(chunk);
        while self.buffered_samples > 1_280 && self.buffered.len() > 1 {
            self.buffered_samples -= self.buffered.pop_front().unwrap().len();
        }
    }
}

/// Collect one bounded utterance without sending it to a provider or a draft.
pub(crate) async fn record_utterance(
    input: String,
    hearing: HearingSettings,
    finish: Arc<AtomicBool>,
    ticket: Ticket,
    report: impl Fn(Ticket, MicStatus),
) -> Result<Vec<i16>, VoiceError> {
    if ticket.cancelled() {
        return Err(VoiceError::Cancelled);
    }
    if finish.load(Ordering::Acquire) {
        return Err(VoiceError::InvalidAudio);
    }
    let (raw_tx, mut raw_rx) = mpsc::channel(8);
    // Poll the session here. Dropping the worker drops the device's cancellation
    // guard too, without leaving a queued task that could still open the input.
    let capture = anima_runtime::device::capture(&input, Arc::new(AtomicBool::new(false)), raw_tx);
    tokio::pin!(capture);
    let mut gate = VadGate::new(
        hearing.detection_mode == HearingDetectionMode::Vad,
        hearing.vad_threshold,
    );
    let mut samples = Vec::new();
    let mut count = 0usize;
    let mut started = false;
    let mut heard = false;
    let deadline = tokio::time::sleep(Duration::from_secs(MIC_SECONDS as u64));
    tokio::pin!(deadline);
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    loop {
        tokio::select! {
            biased;
            _ = tick.tick() => {
                if ticket.cancelled() { return Err(VoiceError::Cancelled); }
                if finish.load(Ordering::Acquire) { break; }
            }
            _ = &mut deadline => break,
            chunk = raw_rx.recv() => {
                let Some(mut chunk) = chunk else {
                    capture.await?;
                    break;
                };
                if chunk.is_empty() { continue; }
                if !started { report(ticket.clone(), MicStatus::Listening); started = true; }
                chunk.truncate(MIC_SAMPLES.saturating_sub(count));
                count += chunk.len();
                let was_speaking = gate.speaking;
                // The raw sample limit also bounds the gate's pre-roll and tail.
                gate.filter(chunk, |chunk| {
                    if samples.is_empty() {
                        samples = chunk;
                    } else {
                        samples.extend_from_slice(&chunk);
                    }
                });
                if !heard && gate.speaking {
                    report(ticket.clone(), MicStatus::Heard);
                    heard = true;
                }
                if count >= MIC_SAMPLES || (hearing.tap_to_talk && was_speaking && !gate.speaking) { break; }
            }
            result = &mut capture => {
                result?;
                break;
            }
        }
    }
    gate.reset();
    if ticket.cancelled() {
        return Err(VoiceError::Cancelled);
    }
    report(ticket, MicStatus::Finishing);
    if samples.is_empty() {
        return Err(VoiceError::InvalidAudio);
    }
    Ok(samples)
}

fn transcription_pcm(pcm: Pcm) -> Result<Vec<i16>, VoiceError> {
    if pcm.rate == 0
        || pcm.channels == 0
        || pcm.samples.is_empty()
        || !pcm.samples.len().is_multiple_of(pcm.channels as usize)
        || pcm.samples.iter().any(|value| !value.is_finite())
    {
        return Err(VoiceError::InvalidAudio);
    }
    let frames = pcm.samples.len() / pcm.channels as usize;
    if frames as u64 > u64::from(pcm.rate) * MIC_SECONDS as u64 {
        return Err(VoiceError::InvalidAudio);
    }
    let count = (frames as u64 * 16_000 / u64::from(pcm.rate)) as usize;
    if count == 0 || count > MIC_SAMPLES {
        return Err(VoiceError::InvalidAudio);
    }
    let channels = pcm.channels as usize;
    let mono = |frame: usize| {
        pcm.samples[frame * channels..(frame + 1) * channels]
            .iter()
            .copied()
            .sum::<f32>()
            / channels as f32
    };
    let mut samples = Vec::with_capacity(count);
    for index in 0..count {
        let at = index as f64 * f64::from(pcm.rate) / 16_000.0;
        let first = at as usize;
        let fraction = (at - first as f64) as f32;
        let a = mono(first);
        let value = if fraction == 0.0 {
            a
        } else {
            a + (mono((first + 1).min(frames - 1)) - a) * fraction
        };
        samples.push(
            (value.clamp(-1.0, 1.0) * 32_768.0)
                .round()
                .clamp(-32_768.0, 32_767.0) as i16,
        );
    }
    Ok(samples)
}

async fn picked_audio(
    document: FileHandle,
    ticket: Ticket,
) -> Result<(String, Vec<i16>), VoiceError> {
    tokio::task::spawn_blocking(move || {
        if ticket.cancelled() {
            return Err(VoiceError::Cancelled);
        }
        if !document
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("wav"))
            || document.size().is_some_and(|size| size > WAV_BYTES as u64)
        {
            return Err(VoiceError::InvalidAudio);
        }
        let name = document.name().to_owned();
        let advertised = document.size();
        let mut bytes =
            Vec::with_capacity(advertised.unwrap_or(8_192).min(WAV_BYTES as u64) as usize);
        document
            .reader()
            .map_err(|_| VoiceError::Failed)?
            .take(WAV_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| VoiceError::Failed)?;
        if ticket.cancelled() {
            return Err(VoiceError::Cancelled);
        }
        if bytes.is_empty()
            || bytes.len() > WAV_BYTES
            || advertised.is_some_and(|size| size != bytes.len() as u64)
        {
            return Err(VoiceError::InvalidAudio);
        }
        let pcm = anima_runtime::engines::decode_audio(&bytes)?;
        Ok((name, transcription_pcm(pcm)?))
    })
    .await
    .map_err(|_| VoiceError::Failed)?
}

fn pick_wav(s: &mut State, tx: &mut Tx) {
    if !s.ready()
        || s.screen != crate::Screen::Voice
        || s.voice.panel != Panel::Playground
        || s.voice.playground_input_busy()
    {
        return;
    }
    let Some(route) = s.voice.authorized_input() else {
        return;
    };
    let work = Work::new(&mut s.voice.serial);
    let ticket = work.ticket.clone();
    s.voice.picking = Some(work);
    s.voice.error = None;
    s.voice.status = None;
    let options = FileDialogOptions {
        title: "Transcribe a WAV recording".into(),
        add_to_recent: false,
        ..Default::default()
    }
    .filter("WAV audio · up to 30 seconds", &["wav"]);
    tx.pick_file(options, move |s: &mut State, result, _| {
        if !s
            .voice
            .picking
            .as_ref()
            .is_some_and(|work| work.ticket.same(&ticket))
        {
            return;
        }
        let document = match result {
            Ok(Some(document)) => document,
            Ok(None) => {
                s.voice.picking = None;
                return;
            }
            Err(_) => {
                s.voice.picking = None;
                s.voice.error = Some("Could not open the recording. Choose it again.");
                return;
            }
        };
        if route.input_changed() {
            s.voice.picking = None;
            s.voice.error = Some(
                "Listening settings changed or audio stopped. Reload saved settings and try again.",
            );
            return;
        }
        s.voice.picked_name = Some(document.name().to_owned());
        s.voice.picked_transcript = None;
        let worker_ticket = ticket.clone();
        let app = s.app.clone();
        let job = s.executor.spawn(async move {
            let result = tokio::select! {
                biased;
                _ = route.input_revoked() => Err(VoiceError::Cancelled),
                result = async {
                    let (name, samples) = picked_audio(document, worker_ticket.clone()).await?;
                    if worker_ticket.cancelled() {
                        return Err(VoiceError::Cancelled);
                    }
                    let transcript = route.transcribe(samples).await?;
                    Ok((name, transcript))
                } => result,
            };
            app.update(move |s, _| {
                if !s
                    .voice
                    .picking
                    .as_ref()
                    .is_some_and(|work| work.ticket.same(&worker_ticket))
                {
                    return;
                }
                s.voice.picking = None;
                if route.input_changed() {
                    s.voice.error = Some(audio_error(&VoiceError::Cancelled));
                    return;
                }
                match result {
                    Ok((_, transcript)) if transcript.trim().is_empty() => {
                        s.voice.error = Some("No words were recognized. Choose a recording with clear speech and try again.");
                    }
                    Ok((name, transcript)) => {
                        s.voice.picked_name = Some(name);
                        s.voice.picked_transcript = Some(transcript);
                    }
                    Err(error) => s.voice.error = Some(audio_error(&error)),
                }
            });
        });
        if let Some(work) = &mut s.voice.picking {
            work.abort = Some(job.abort_handle());
        }
    });
}

fn section(t: &theme::Theme, title: &str) -> El {
    col().w_full().gap(16.0).child(theme::title(t, title))
}

fn speech_view(s: &State) -> El {
    let t = &s.theme;
    let v = &s.voice;
    let e = &v.editor;
    let profile = is_virtual_provider(&e.provider.text) && v.dirty[0] & ROUTE == 0;
    let mut body = section(t, "Choose a voice")
        .child(theme::hint(t, "Use a saved provider account. API keys stay in Providers; missing engines and models are reported, never downloaded here."))
        .child(theme::button(t, "voice-providers", "Manage provider accounts", |s| s.navigate(crate::Screen::Providers)));
    if profile {
        body = body.child(theme::hint(t, "A saved voice profile controls playback. Choose another in Voice profiles or set up a direct voice here."))
            .child(theme::button(t, "voice-direct", "Set up a direct voice", |s| {
                // Never forward a local profile ID as a provider's voice name.
                s.voice.editor.provider.replace_text("");
                s.voice.editor.model.replace_text("");
                s.voice.editor.voice.replace_text("");
                s.voice.mark(0, ROUTE);
            }));
    }
    if v.dirty[0] & ROUTE != 0 {
        body = body.child(theme::button(
            t,
            "voice-reset-route",
            "Discard voice choice edits",
            profiles::restore_route,
        ));
    }
    body.child(
        theme::field_changed(
            t,
            "voice-provider",
            "Speech provider / account ID",
            &e.provider,
            |s| &mut s.voice.editor.provider,
            |s, _| s.voice.mark(0, ROUTE),
        )
        .disabled(profile),
    )
    .child(
        theme::field_changed(
            t,
            "voice-model",
            "Speech model",
            &e.model,
            |s| &mut s.voice.editor.model,
            |s, _| s.voice.mark(0, ROUTE),
        )
        .disabled(profile),
    )
    .child(
        theme::field_changed(
            t,
            "voice-voice",
            if profile {
                "Local voice profile ID"
            } else {
                "Voice"
            },
            &e.voice,
            |s| &mut s.voice.editor.voice,
            |s, _| s.voice.mark(0, ROUTE),
        )
        .disabled(profile),
    )
    .child(theme::field_changed(
        t,
        "voice-language",
        "Language",
        &e.language,
        |s| &mut s.voice.editor.language,
        |s, _| s.voice.mark(0, LANGUAGE),
    ))
    .child(theme::field_changed(
        t,
        "voice-rate",
        "Rate · 0.25–4",
        &e.rate,
        |s| &mut s.voice.editor.rate,
        |s, _| s.voice.mark(0, RATE),
    ))
    .child(theme::field_changed(
        t,
        "voice-pitch",
        "Pitch · -20–20",
        &e.pitch,
        |s| &mut s.voice.editor.pitch,
        |s, _| s.voice.mark(0, PITCH),
    ))
    .child(theme::field_changed(
        t,
        "voice-volume",
        "Output volume · 0–1",
        &e.volume,
        |s| &mut s.voice.editor.volume,
        |s, _| s.voice.mark(0, VOLUME),
    ))
    .child(
        theme::button(
            t,
            "voice-enabled",
            if e.enabled {
                "Speak replies · On"
            } else {
                "Speak replies · Off"
            },
            |s| {
                s.voice.editor.enabled = !s.voice.editor.enabled;
                s.voice.mark(0, ENABLED);
            },
        )
        .role("switch")
        .checked(e.enabled),
    )
    .child(theme::primary(
        t,
        "voice-save-speech",
        if v.saving[0] {
            "Saving…"
        } else {
            "Save voice settings"
        },
        save_speech,
    ))
    .disabled(v.saving[0] || !v.speech_ready || v.resetting_route)
}

// Rune resolves held presses against the current element path. Key every
// Finish surface by capture as well as checking the queued callback's ticket.
fn mic_button(s: &State) -> El {
    let key = "voice-listen";
    let Some(capture) = &s.voice.capture else {
        return theme::button(&s.theme, key, "Dictate to current draft", listen);
    };
    let ticket = capture.work.ticket.clone();
    col()
        .key(format!("{key}-capture-{}", ticket.serial))
        .w_full()
        .child(
            theme::button(&s.theme, key, "Finish listening", move |s| {
                finish_capture(s, &ticket)
            })
            .disabled(capture.finishing),
        )
}

fn listening_view(s: &State) -> El {
    let t = &s.theme;
    let v = &s.voice;
    let e = &v.editor;
    if v.loading.is_some() && v.audio.is_none() && v.hearing.is_none() {
        return col();
    }
    let busy = v.saving[1] || v.saving[2];
    let unloaded = v.audio.is_none() || v.load_errors[2];
    let mut body = section(t, "Microphone and output")
        .child(theme::hint(t, "No microphone is opened for you. Choose a unique device name. If names repeat, rename one in system settings and list devices again. A blank output uses the system default."))
        .child(theme::button(t, "voice-list-devices", if v.listing.is_some() { "Listing devices…" } else { "List audio devices" }, list_devices).disabled(v.listing.is_some()))
        .child(theme::id_field_changed(t, "voice-input", "Input device name", &e.input, |s| &mut s.voice.editor.input, |s, _| s.voice.mark(2, INPUT)))
        .child(theme::id_field_changed(t, "voice-output", "Output device name", &e.output, |s| &mut s.voice.editor.output, |s, _| s.voice.mark(2, OUTPUT)))
        .child(theme::button(t, "voice-input-enabled", if e.input_enabled { "Microphone input · Enabled" } else { "Microphone input · Disabled" }, |s| { s.voice.editor.input_enabled = !s.voice.editor.input_enabled; s.voice.mark(2, INPUT_ENABLED); }).role("switch").checked(e.input_enabled));
    if let Some(list) = v.device_list {
        let mut choices = col().key(format!("voice-devices-{list}")).w_full().gap(8.0);
        if v.input_devices.is_empty() {
            choices = choices.child(theme::hint(t, "No input devices were reported. Check the operating system's audio permissions and connection."));
        }
        for (index, device) in v.input_devices.iter().enumerate() {
            let name = &device.name;
            if device.ambiguous {
                choices = choices.child(theme::hint(
                    t,
                    &format!("Input unavailable · more than one device named {name}"),
                ));
                continue;
            }
            let selected = e.input.text.trim() == name.trim();
            let value = name.clone();
            choices = choices.child(
                theme::button(t, &format!("voice-input-choice-{index}"), name, move |s| {
                    if s.voice.device_list == Some(list) && !s.voice.saving[2] {
                        s.voice.editor.input.replace_text(&value);
                        s.voice.mark(2, INPUT);
                    }
                })
                .selected(selected)
                .label(format!("Use input {name}")),
            );
        }
        for (index, device) in v.output_devices.iter().enumerate() {
            let name = &device.name;
            if device.ambiguous {
                choices = choices.child(theme::hint(
                    t,
                    &format!("Output unavailable · more than one device named {name}"),
                ));
                continue;
            }
            let selected = e.output.text.trim() == name.trim();
            let value = name.clone();
            choices = choices.child(
                theme::button(t, &format!("voice-output-choice-{index}"), name, move |s| {
                    if s.voice.device_list == Some(list) && !s.voice.saving[2] {
                        s.voice.editor.output.replace_text(&value);
                        s.voice.mark(2, OUTPUT);
                    }
                })
                .selected(selected)
                .label(format!("Use output {name}")),
            );
        }
        body = body.child(choices.disabled(v.listing.is_some()));
    }
    body = body.disabled(busy || unloaded);
    if v.device_failed {
        body = col().w_full().gap(8.).child(body)
            .child(text("Could not save audio devices. Your edits are still here. Save again or discard the edits.")
                .key("voice-device-save-error")
                .on_mount(|_: &mut State, tx| tx.scroll_into_view("voice-device-save-error"))
                .role("alert").color(t.danger).wrap())
            .child(theme::button(t, "voice-discard-devices", "Discard device edits", discard_devices).disabled(busy));
    }
    let mut listening = section(t, "Listening")
        .child(theme::hint(t, "Final words go to your draft, never send automatically. Each microphone capture is limited to 30 seconds; it never rearms itself."));
    if v.dirty[1] & HEARING_ROUTE != 0 {
        listening = listening.child(theme::button(
            t,
            "voice-reset-hearing",
            "Discard account edits",
            |s| {
                s.voice.resetting_hearing = true;
                s.voice.error = None;
                reload(s);
            },
        ));
    }
    listening = listening
        .child(
            theme::field_changed(
                t,
                "voice-hearing-provider",
                "Transcription provider / account ID",
                &e.hearing_provider,
                |s| &mut s.voice.editor.hearing_provider,
                |s, _| s.voice.edit_hearing_route(HEARING_PROVIDER),
            )
            .on_mount(|s: &mut State, tx| {
                // Listening first mounts after the asynchronous settings read.
                if std::mem::take(&mut s.voice.reveal_hearing_provider) {
                    tx.scroll_into_view("voice-hearing-provider");
                }
            }),
        )
        .child(theme::field_changed(
            t,
            "voice-hearing-model",
            "Transcription model",
            &e.hearing_model,
            |s| &mut s.voice.editor.hearing_model,
            |s, _| s.voice.edit_hearing_route(HEARING_MODEL),
        ))
        .child(
            theme::button(
                t,
                "voice-vad",
                if e.vad {
                    "Voice activity detection · On"
                } else {
                    "Voice activity detection · Off"
                },
                |s| {
                    s.voice.editor.vad = !s.voice.editor.vad;
                    s.voice.mark(1, VAD);
                },
            )
            .role("switch")
            .checked(e.vad),
        )
        .child(theme::field_changed(
            t,
            "voice-vad-threshold",
            "VAD sensitivity · 0–1",
            &e.threshold,
            |s| &mut s.voice.editor.threshold,
            |s, _| s.voice.mark(1, THRESHOLD),
        ))
        .child(
            theme::button(
                t,
                "voice-tap",
                if e.tap {
                    "Finish after a spoken phrase · On"
                } else {
                    "Finish after a spoken phrase · Off"
                },
                |s| {
                    s.voice.editor.tap = !s.voice.editor.tap;
                    s.voice.mark(1, TAP);
                },
            )
            .role("switch")
            .checked(e.tap),
        )
        .child(presets::view(s))
        .child(
            col()
                .key(format!("voice-hearing-submit-{}", v.edits[1]))
                .w_full()
                .child(theme::primary(
                    t,
                    "voice-save-hearing",
                    if v.saving[1] {
                        "Saving…"
                    } else {
                        "Save listening settings"
                    },
                    save_hearing,
                )),
        )
        .disabled(busy || v.load_errors[1] || v.hearing.is_none() || v.resetting_hearing);
    if v.load_errors[1] && v.presets.failed != 0 {
        listening = col().w_full().gap(8.).child(listening).child(
            theme::button(
                t,
                "voice-discard-failed-presets",
                "Discard failed preset edits",
                presets::discard_failed,
            )
            .disabled(busy),
        );
    }
    let mut page = col().w_full().min_w(0.).gap(16.).child(body).child(
        theme::primary(
            t,
            "voice-save-devices",
            if v.saving[2] {
                "Saving…"
            } else {
                "Save audio devices"
            },
            save_devices,
        )
        .disabled(busy || v.listing.is_some() || v.loading.is_some()),
    );
    if v.device_saved {
        page = page.child(
            theme::hint(t, "Audio devices saved.")
                .key("voice-devices-saved")
                .role("status"),
        );
    }
    page.child(listening)
        .child(mic_button(s).disabled(busy || unloaded))
}

fn playground(s: &State) -> El {
    let t = &s.theme;
    let v = &s.voice;
    let mut body = audition::view(s).child(theme::title(t, "Transcribe a recording"))
        .child(theme::hint(t, "Choose a WAV file, up to 8 MiB and 30 seconds. It uses your saved transcription provider; the transcript stays here."))
        .child(theme::tx_button(t, "voice-pick-wav", if v.picking.is_some() { "Reading or transcribing…" } else { "Choose WAV and transcribe" }, pick_wav).disabled(v.playground_input_busy()));
    if let Some(name) = &v.picked_name {
        body = body.child(theme::hint(t, name).key("voice-picked-name"));
    }
    if let Some(transcript) = &v.picked_transcript {
        body = body.child(
            text(transcript)
                .key("voice-picked-transcript")
                .role("region")
                .label("Recording transcript")
                .color(t.text)
                .wrap(),
        );
    }
    body.child(mic_test::view(s))
        .child(theme::title(t, "Dictation"))
        .child(theme::hint(t, "Final words go to your draft, never send automatically. Review the selected input and listening settings first."))
        .child(theme::button(t, "voice-open-listening", "Microphone settings", |s| s.voice.select_panel(Panel::Listening)))
        .child(mic_button(s).disabled(v.mic_test.busy()))
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = &s.theme;
    let v = &s.voice;
    let header = row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .gap(8.0)
        .center_y()
        .child(theme::button(t, "voice-back", "Back", |s| s.back()))
        .child(theme::title(t, "Voice"))
        .child(theme::button(t, "voice-stop", "Stop all audio", stop));
    let mut body = col().w_full().min_w(0.).max_w(720.0).gap(16.0);
    if v.panel != Panel::Profiles || !v.profiles.editing() {
        let mut tabs = row().w_full().min_w(0.0).flex_wrap().gap(8.0);
        for (key, label, panel) in [
            ("playground", "Try a voice", Panel::Playground),
            ("speech", "Voice settings", Panel::Speech),
            ("profiles", "Voice profiles", Panel::Profiles),
            ("listening", "Listening", Panel::Listening),
        ] {
            tabs = tabs.child(
                theme::button(t, &format!("voice-tab-{key}"), label, move |s| {
                    s.voice.select_panel(panel)
                })
                .selected(v.panel == panel),
            );
        }
        body = body.child(tabs).child(
            theme::button(t, "voice-refresh", "Reload saved settings", reload)
                .disabled(v.loading.is_some() || v.speech_loading || committing(s)),
        );
    }
    if v.loading.is_some() || v.speech_loading {
        body = body.child(
            theme::hint(t, "Reading saved voice settings…")
                .key("voice-loading")
                .role("status"),
        );
    }
    if !s.ready() {
        body = body.child(theme::hint(t, "Open your local profile to use voice."));
    } else {
        if v.load_errors.iter().any(|failed| *failed) {
            body = body.child(theme::hint(t, "Some voice settings could not be loaded. Other sections are still available.").key("voice-load-error").role("alert"))
                .child(theme::button(t, "voice-retry", "Retry loading voice settings", reload)
                    .disabled(v.loading.is_some() || v.speech_loading || committing(s)));
        }
        if let Some(error) = v.error {
            body = body.child(
                text(error)
                    .key("voice-error")
                    .on_mount(|_: &mut State, tx| tx.scroll_into_view("voice-error"))
                    .role("alert")
                    .color(t.danger)
                    .wrap(),
            );
        }
        if let Some(status) = &v.status {
            body = body.child(theme::hint(t, status).key("voice-status").role("status"));
        }
        if let Some(request) = &v.pending_mic {
            let id = request.id;
            // Rune resolves a held press by path at release, before the handler
            // can check its request ID. A new prompt must have a new path.
            let mut actions = col()
                .key(format!("voice-mic-request-{id}"))
                .w_full()
                .gap(16.0);
            if request.review.is_some() || v.loading.is_some() {
                actions = actions.child(
                    theme::primary(t, "voice-mic-allow", "Allow and listen", move |s| {
                        allow_mic(s, id)
                    })
                    .disabled(v.loading.is_some() || request.review.is_none()),
                );
            }
            actions = actions.child(theme::button(t, "voice-mic-cancel", "Not now", move |s| {
                s.voice.take_mic_request(id);
            }));
            let disclosure = if v.loading.is_some() {
                "Checking your saved microphone and transcription account…".to_owned()
            } else if let Some(review) = &request.review {
                review.disclosure()
            } else {
                "Check your saved microphone and transcription settings in Listening.".to_owned()
            };
            body = body.child(col().key("voice-mic-consent").w_full().gap(16.0).padding(16.0).fill(t.surface).radius(16.0)
                .child(theme::title(t, "Allow dictation for one recording?"))
                .child(theme::hint(t, &disclosure))
                .child(theme::hint(t, "Record for up to 30 seconds. Leaving this page, pausing, or Stop ends capture. Nothing starts again automatically."))
                .child(actions));
        }
        if let Some(capture) = &v.capture {
            let finish = capture.work.ticket.clone();
            let discard = finish.clone();
            let actions = col()
                .key(format!("voice-capture-{}", finish.serial))
                .w_full()
                .gap(8.)
                .child(
                    theme::button(t, "voice-mic-finish", "Finish microphone", move |s| {
                        finish_capture(s, &finish)
                    })
                    .disabled(capture.finishing),
                )
                .child(theme::button(
                    t,
                    "voice-mic-discard",
                    "Discard dictation",
                    move |s| discard_capture(s, &discard),
                ));
            body = body
                .child(
                    theme::hint(
                        t,
                        if capture.finishing {
                            "Microphone off · finishing transcription…"
                        } else if capture.capturing {
                            "Microphone capturing · up to 30 seconds"
                        } else {
                            "Opening microphone…"
                        },
                    )
                    .key(if capture.capturing {
                        "voice-mic-capturing"
                    } else {
                        "voice-mic-opening"
                    })
                    .role("status"),
                )
                .child(actions);
        }
        for (index, value) in v.dictation_finals.iter().enumerate() {
            body = body.child(
                text(value)
                    .key(format!("voice-dictation-final-{index}"))
                    .color(t.text)
                    .wrap(),
            );
        }
        body = body.child(match v.panel {
            Panel::Playground => playground(s),
            Panel::Speech => speech_view(s),
            Panel::Profiles => profiles::view(s),
            Panel::Listening => listening_view(s),
        });
    }
    let page = col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(t.bg)
        .child(header)
        .child(
            col()
                .key("voice-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .padding(16.0)
                .scroll(ScrollSpec::default())
                .child(body),
        );
    if !s.mobile {
        return page;
    }
    let [top, right, bottom, left] = cx.safe_area();
    el().w_full().h_full().fill(t.bg).child(
        el().pin(
            Some(left),
            Some(top),
            Some(right),
            Some(bottom.max(cx.keyboard_inset())),
        )
        .child(page),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(value: i16) -> Vec<i16> {
        vec![value; 320]
    }

    fn filtered(gate: &mut VadGate, chunk: Vec<i16>) -> Vec<Vec<i16>> {
        let mut sent = Vec::new();
        gate.filter(chunk, |chunk| sent.push(chunk));
        sent
    }

    #[test]
    fn blank_synthesis_does_not_start_work_or_consume_the_edit() {
        for text in ["", " \n "] {
            let mut voice = VoiceView::default();
            voice.test_text.replace_text(text);
            assert!(voice.prepare_playback().is_none());
            assert!(voice.playback.is_none());
            assert_eq!(voice.test_text.text, text);
            assert_eq!(voice.error, Some("Enter some text to try this voice."));
        }
    }

    #[test]
    fn repeated_synthesis_is_rejected_and_stop_fences_late_audio_results() {
        let mut voice = VoiceView::default();
        voice.test_text.replace_text("Keep this text");
        let (old, text) = voice.prepare_playback().unwrap();
        assert_eq!(text, "Keep this text");
        assert!(voice.prepare_playback().is_none());
        voice.cancel();
        assert!(old.cancelled());
        assert!(!voice.finish_playback(
            &old,
            Ok(PlaybackSummary {
                samples: 24_000,
                rate: 24_000,
                channels: 1
            })
        ));
        let (new, _) = voice.prepare_playback().unwrap();
        assert!(!voice.finish_playback(&old, Err(VoiceError::Failed)));
        assert!(voice.playback.as_ref().unwrap().ticket.same(&new));
        assert!(voice.finish_playback(&new, Err(VoiceError::Unavailable)));
        assert!(voice.playback.is_none());
        assert_eq!(voice.test_text.text, "Keep this text");
        assert!(voice.status.is_none());
    }

    #[test]
    fn final_dictation_requires_the_original_session_character_and_unedited_draft() {
        let mut target = DraftTarget {
            session: "one".into(),
            card: "ada".into(),
            draft: "my edit".into(),
        };
        assert!(!target.matches("two", "ada", "my edit"));
        assert!(!target.matches("one", "other", "my edit"));
        assert!(!target.matches("one", "ada", "my edit typed while listening"));
        assert!(target.matches("one", "ada", "my edit"));
        target.draft = "my edit recognized words".into();
        assert!(target.matches("one", "ada", "my edit recognized words"));
        assert!(!target.matches("one", "ada", "my edit"));
    }

    #[test]
    fn ambiguous_names_cannot_be_selected_by_typing_the_label_instead_of_using_the_list() {
        let choices = device_choices(vec!["USB Mic".into(), "Line In".into(), " USB Mic ".into()]);
        assert!(ambiguous(&choices, "USB Mic"));
        assert!(!ambiguous(&choices, "Line In"));
        assert!(!ambiguous(&choices, ""));
    }

    #[cfg(feature = "ui-test")]
    pub(super) fn ready_voice() -> rune::Runtime<State> {
        use std::time::{Duration, Instant};

        let size = (960., 1800.);
        let mut ui = crate::test_app("voice", size)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.));
        let deadline = Instant::now() + Duration::from_secs(5);
        let until = |ui: &mut rune::Runtime<State>, ready: fn(&State) -> bool| {
            loop {
                ui.frame(1. / 60.);
                if ready(&ui.state) {
                    break;
                }
                assert!(Instant::now() < deadline, "Voice did not become ready");
                std::thread::yield_now();
            }
        };
        until(&mut ui, |s| s.runtime_handle().is_some());
        ui.click("voice-refresh");
        until(&mut ui, |s| {
            s.voice.loading.is_none() && !s.voice.speech_loading && s.voice.input_route.is_some()
        });
        ui
    }

    // Queue the real worker on a current-thread executor. It cannot run until
    // driven here, so these races don't depend on the speed of local storage.
    #[cfg(feature = "ui-test")]
    fn queued() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[cfg(feature = "ui-test")]
    fn deliver(worker: &tokio::runtime::Runtime, ui: &mut rune::Runtime<State>) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while worker.metrics().num_alive_tasks() != 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "queued Voice task did not finish"
            );
            worker.block_on(async { tokio::task::yield_now().await });
            std::thread::yield_now();
        }
        ui.frame(1. / 60.);
    }

    #[cfg(feature = "ui-test")]
    fn initial_device_read(leave: bool) {
        use anima_core::settings::SettingsSection;
        use anima_runtime::{ProfilePaths, Runtime as Profile};
        let dir = tempfile::tempdir().unwrap();
        let paths = ProfilePaths::preview(dir.path()).unwrap();
        let profile = Profile::open(paths.clone()).unwrap();
        let handle = profile.handle();
        queued().block_on(async {
            handle.skip_onboarding().await.unwrap();
            handle
                .update::<AudioDeviceSettings>(|a| a.selected_input_device = "mic-1".into())
                .await
                .unwrap();
        });
        let db = rusqlite::Connection::open(paths.data.join("airi.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE changes(section TEXT);
             CREATE TRIGGER record_insert AFTER INSERT ON settings BEGIN INSERT INTO changes VALUES(NEW.key); END;
             CREATE TRIGGER record_update AFTER UPDATE ON settings BEGIN INSERT INTO changes VALUES(NEW.key); END;"
        ).unwrap();
        let size = (960., 1800.);
        let mut ui = crate::test_app_with_runtime("settings", size, profile)
            .headless_runtime_with_on_ready(size, rune::Env::new(true, 1.));
        ui.frame(0.);
        let worker = queued();
        ui.update(|s, _| {
            let normal = std::mem::replace(&mut s.executor, worker.handle().clone());
            s.navigate(crate::Screen::Voice);
            s.voice.select_panel(Panel::Listening);
            s.executor = normal;
        });
        ui.frame(0.);
        assert!(ui.find("voice-loading").is_some());
        assert!(ui.find("voice-input").is_none());
        assert!(ui.find("voice-save-devices").is_none());
        let ticket = ui.state.voice.loading.as_ref().unwrap().ticket.clone();
        if leave {
            ui.click("voice-back");
            assert!(ticket.cancelled());
        }
        deliver(&worker, &mut ui);
        assert!(ui.find("voice-loading").is_none());
        if leave {
            assert_eq!(ui.state.screen, crate::Screen::Settings);
            assert!(ui.find("settings-areas").is_some());
            assert!(ui.find("voice-input").is_none());
            assert!(ui.state.voice.audio.is_none() && ui.state.voice.hearing.is_none());
        } else {
            assert!(ui.find("voice-input").is_some());
            assert_eq!(ui.state.voice.editor.input.text.as_str(), "mic-1");
            assert!(ui.accessibility_json().to_string().contains("mic-1"));
        }
        let writes: i64 = db
            .query_row(
                "SELECT count(*) FROM changes WHERE section IN (?1,?2,?3)",
                [
                    AudioDeviceSettings::KEY,
                    HearingSettings::KEY,
                    SpeechSettings::KEY,
                ],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(writes, 0);
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn initial_loading_hides_device_controls_until_the_saved_input_arrives() {
        initial_device_read(false);
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn back_retires_queued_listening_reads_without_writing_or_repopulating_voice() {
        initial_device_read(true);
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn late_device_receipt_never_overwrites_a_reopened_settings_draft() {
        let mut ui = ready_voice();
        ui.click("voice-tab-listening");
        ui.update(|_, tx| tx.focus("voice-input", true));
        ui.frame(0.);
        ui.paste("mic-9");
        ui.frame(0.);
        let worker = queued();
        let normal = ui.state.executor.clone();
        ui.update(|s, _| s.executor = worker.handle().clone());
        ui.click("voice-save-devices");
        ui.update(move |s, _| {
            s.executor = normal;
            s.navigate(crate::Screen::Settings);
        });
        ui.frame(0.);
        ui.update(|_, tx| tx.scroll_into_view("settings-route-local-inference"));
        ui.frame(1. / 60.);
        ui.click("settings-route-local-inference");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while ui.find("local-llm-path").is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "model editor did not open"
            );
            ui.frame(1. / 60.);
            std::thread::yield_now();
        }
        ui.update(|_, tx| tx.focus("local-llm-path", true));
        ui.frame(0.);
        let draft = if cfg!(windows) {
            "C:/models/draft.gguf"
        } else {
            "/models/draft.gguf"
        };
        ui.paste(draft);
        ui.frame(0.);
        assert!(ui.accessibility_json().to_string().contains(draft));
        assert!(ui.state.voice.saving[2]);
        deliver(&worker, &mut ui);
        assert!(!ui.state.voice.saving[2], "receipt was not consumed");
        assert_eq!(
            ui.state.voice.audio.as_ref().unwrap().selected_input_device,
            "mic-9"
        );
        assert_eq!(ui.state.screen, crate::Screen::Settings);
        assert!(ui.find("local-llm-path").is_some());
        let tree = ui.accessibility_json().to_string();
        assert!(tree.contains(draft));
        assert!(!tree.contains("Audio devices saved."));
        assert!(!ui.state.voice.device_saved);
    }

    #[cfg(feature = "ui-test")]
    fn recording(s: &mut State) {
        // Use the actual route and cancellation tokens without opening a device.
        let route = s.runtime_handle().unwrap().voice_route().unwrap();
        s.voice.capture = Some(Capture {
            work: Work::new(&mut s.voice.serial),
            route,
            finish: Arc::new(AtomicBool::new(false)),
            target: DraftTarget::current(s),
            capturing: true,
            finishing: false,
        });
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn empty_dictation_offers_recovery_and_preserves_the_draft() {
        // Let the real consent and Finish buttons own each capture, but never
        // drive a hardware task. Deliver only the external recognition result.
        let parked = queued();
        let mut ui = ready_voice();
        ui.update(|s, _| {
            s.executor = parked.handle().clone();
            let audio = s.voice.audio.as_mut().unwrap();
            audio.selected_input_device = "Studio mic".into();
            audio.input_enabled = true;
            s.voice.hearing.as_mut().unwrap().active_provider = "whisper-local".into();
            crate::chat::dictated(s, "Unsent draft".into());
        });
        ui.frame(0.);
        let before = crate::chat::persist(&ui.state).unwrap();
        assert_eq!(before.1, "Unsent draft");
        for words in [" \n\t", "on retry"] {
            ui.click("voice-listen");
            assert!(ui.find("voice-mic-consent").is_some());
            ui.click("voice-mic-allow");
            ui.click("voice-mic-finish");
            ui.update(|s, _| {
                let capture = s.voice.capture.as_ref().unwrap();
                assert!(capture.finishing);
                let ticket = capture.work.ticket.clone();
                finish_dictation(s, &ticket, Ok(words.into()));
            });
            ui.frame(0.);
            assert!(ui.find("voice-mic-finish").is_none());
            if words.trim().is_empty() {
                assert_eq!(crate::chat::persist(&ui.state).as_ref(), Some(&before));
                assert!(ui.find("voice-dictation-final-0").is_none());
                let tree = ui.accessibility_json().to_string();
                assert!(
                    ui.find("voice-error").is_some()
                        && tree.contains("No words were recognized")
                        && tree.contains("try again")
                );
            }
        }
        assert!(ui.find("voice-error").is_none());
        assert!(ui.find("voice-dictation-final-0").is_some());
        assert!(ui.find("voice-dictation-final-1").is_none());
        assert_eq!(
            crate::chat::persist(&ui.state),
            Some((before.0, "Unsent draft on retry".into()))
        );
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn late_transcripts_cannot_replace_a_recording_redirect_audio_or_overwrite_an_edit() {
        let mut ui = ready_voice();
        ui.update(|s, _| {
            let ticket = |s: &State| s.voice.capture.as_ref().unwrap().work.ticket.clone();
            let before = crate::chat::persist(s);
            recording(s);
            let old = ticket(s);
            recording(s);
            let current = ticket(s);
            finish_dictation(s, &old, Ok("superseded".into()));
            assert!(ticket(s).same(&current));
            s.runtime_handle().unwrap().stop_audio().unwrap();
            finish_dictation(s, &current, Ok("revoked".into()));
            assert!(s.voice.capture.is_none());
            assert!(s.voice.dictation_finals.is_empty());
            assert_eq!(crate::chat::persist(s), before);

            recording(s);
            let edited = ticket(s);
            crate::chat::dictated(s, "my edit".into());
            let draft = crate::chat::persist(s);
            finish_dictation(s, &edited, Ok("review here".into()));
            assert_eq!(crate::chat::persist(s), draft);
            assert_eq!(s.voice.dictation_finals, ["review here"]);
            assert!(
                s.voice
                    .error
                    .unwrap()
                    .contains("draft or conversation changed")
            );

            recording(s);
            let fresh = ticket(s);
            finish_dictation(s, &fresh, Ok("accepted".into()));
            assert_eq!(crate::chat::persist(s).unwrap().1, "my edit accepted");
            assert_eq!(s.voice.dictation_finals, ["review here", "accepted"]);
        });
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn held_finish_and_discard_cannot_act_on_replacement_dictation() {
        let mut ui = ready_voice();
        for key in ["voice-mic-finish", "voice-listen", "voice-mic-discard"] {
            ui.update(|s, _| recording(s));
            ui.frame(0.);
            let first = ui.state.voice.capture.as_ref().unwrap().work.ticket.clone();
            let (x, y) = ui.find(key).unwrap();
            ui.pointer_down(x, y);
            ui.frame(0.);
            assert!(ui.pressing());
            ui.update(|s, _| recording(s));
            ui.frame(0.);
            assert!(first.cancelled());
            let next = ui.state.voice.capture.as_ref().unwrap();
            let ticket = next.work.ticket.clone();
            let finish = next.finish.clone();
            assert_ne!(first.serial, ticket.serial);
            assert_eq!(ui.find(key), Some((x, y)));
            ui.pointer_up(x, y);
            ui.frame(0.);
            assert!(!finish.load(Ordering::Acquire));
            assert!(!ticket.cancelled());
            assert!(ui.find("voice-mic-capturing").is_some());
            ui.click(key);
            assert!(finish.load(Ordering::Acquire));
            if key == "voice-mic-discard" {
                assert!(ticket.cancelled());
                assert!(ui.state.voice.capture.is_none());
            } else {
                let active = ui.state.voice.capture.as_ref().unwrap();
                assert!(active.work.ticket.same(&ticket));
                assert!(active.finishing && !active.capturing);
                assert!(
                    !ticket.cancelled(),
                    "Finish must allow the final transcript"
                );
            }
        }
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn late_listening_receipt_keeps_a_newer_draft_and_allows_its_next_save() {
        let mut ui = ready_voice();
        ui.click("voice-tab-listening");
        ui.click("voice-speech-presets");
        ui.click("voice-speech-preset-add");
        for (key, value) in [
            ("voice-speech-preset-provider", "piper-local"),
            ("voice-speech-preset-device", "out"),
        ] {
            ui.update(|_, tx| {
                tx.scroll_into_view(key);
                tx.focus(key, true);
            });
            ui.frame(0.);
            ui.paste(value);
            ui.frame(0.);
        }
        let worker = queued();
        let normal = ui.state.executor.clone();
        for first in [true, false] {
            ui.update(|s, tx| {
                s.executor = worker.handle().clone();
                tx.scroll_into_view("voice-save-hearing");
            });
            ui.frame(0.);
            ui.click("voice-save-hearing");
            assert!(ui.state.voice.saving[1]);
            ui.update(|s, _| {
                s.executor = normal.clone();
                if first {
                    // Deliver a newer edit after admission, before the receipt.
                    s.voice.editor.threshold.replace_text("0.72");
                    s.voice.mark(1, THRESHOLD);
                }
            });
            deliver(&worker, &mut ui);
            let v = &ui.state.voice;
            assert_eq!(v.editor.threshold.text, "0.72");
            assert_eq!(v.presets.failed, 0);
            assert_eq!(v.dirty[1] == 0, !first);
            let hearing = v.hearing.as_ref().unwrap();
            assert_eq!(
                hearing.speech_provider_settings["piper-local"]["deviceId"],
                "out"
            );
            if first {
                assert!(v.status.is_none());
            } else {
                assert_eq!(hearing.vad_threshold, 0.72);
            }
        }
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn held_remove_cannot_delete_a_replacement_listening_preset() {
        let mut ui = ready_voice();
        ui.click("voice-tab-listening");
        let install = |ui: &mut rune::Runtime<State>, device: &'static str| {
            ui.update(move |s, _| {
                s.voice.install_hearing(HearingSettings {
                    speech_provider_settings: serde_json::json!({
                        "same-provider": {"deviceId": device, "sampleRate":16000}
                    }),
                    ..HearingSettings::default()
                });
            });
            ui.frame(0.);
        };
        install(&mut ui, "first");
        ui.click("voice-speech-presets");
        let remove = "voice-speech-preset-remove";
        ui.update(|_, tx| tx.scroll_into_view(remove));
        ui.frame(0.);
        let (x, y) = ui.find(remove).unwrap();
        ui.pointer_down(x, y);
        ui.frame(0.);
        assert!(ui.pressing());
        install(&mut ui, "replacement");
        assert_eq!(ui.find(remove), Some((x, y)));
        ui.pointer_up(x, y);
        ui.frame(0.);
        assert!(ui.accessibility_json().to_string().contains("replacement"));
        assert_eq!(ui.state.voice.dirty[1], 0);
        ui.click(remove);
        assert!(ui.find("voice-speech-preset-provider").is_none());
        assert!(ui.find("voice-speech-preset-discard").is_some());
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn a_held_device_choice_never_selects_another_name_at_the_same_index() {
        let mut ui = ready_voice();
        ui.click("voice-tab-listening");
        for (generation, name) in [(1, "Headset"), (2, "Desk mic")] {
            ui.update(move |s, _| {
                s.voice.device_list = Some(generation);
                s.voice.input_devices = device_choices(vec![name.to_owned()]);
            });
            ui.frame(0.);
            let (x, y) = ui.find("voice-input-choice-0").unwrap();
            if generation == 1 {
                ui.pointer_down(x, y);
                ui.frame(0.);
                assert!(ui.pressing());
            } else {
                ui.pointer_up(x, y);
                ui.frame(0.);
            }
        }
        assert!(ui.state.voice.editor.input.text.is_empty());
        ui.click("voice-input-choice-0");
        assert_eq!(ui.state.voice.editor.input.text.as_str(), "Desk mic");
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn held_allow_and_cancel_cannot_act_on_a_replacement_dictation_request() {
        let mut ui = ready_voice();
        assert!(
            ui.state
                .voice
                .audio
                .as_ref()
                .unwrap()
                .selected_input_device
                .is_empty()
        );
        ui.click("voice-listen");
        for key in ["voice-mic-allow", "voice-mic-cancel"] {
            let first = ui.state.voice.pending_mic.as_ref().unwrap().id;
            let (x, y) = ui.find(key).unwrap();
            ui.pointer_down(x, y);
            ui.frame(0.);
            assert!(ui.pressing());
            ui.update(|_, tx| tx.focus("voice-listen", true));
            ui.frame(0.);
            ui.key(rune::KeyEvent::from(rune::Key::Enter));
            ui.frame(0.);
            let next = ui.state.voice.pending_mic.as_ref().unwrap().id;
            assert_ne!(first, next);
            ui.pointer_up(x, y);
            ui.frame(0.);
            assert_eq!(
                ui.state.voice.pending_mic.as_ref().map(|r| r.id),
                Some(next)
            );
            assert!(ui.find("voice-mic-allow").is_some());
            assert!(ui.state.voice.capture.is_none());
            assert!(ui.state.voice.error.is_none());
        }
        ui.click("voice-mic-allow");
        assert!(ui.state.voice.pending_mic.is_none());
        assert!(
            ui.state
                .voice
                .error
                .unwrap()
                .contains("Choose an input device")
        );
    }

    #[cfg(feature = "ui-test")]
    #[test]
    fn late_allow_cannot_consume_a_new_prompt_or_use_a_route_revoked_before_event_delivery() {
        let mut ui = ready_voice();
        ui.click("voice-listen");
        let first = ui.state.voice.pending_mic.as_ref().unwrap().id;
        ui.click("voice-mic-cancel");
        ui.click("voice-listen");
        let next = ui.state.voice.pending_mic.as_ref().unwrap().id;
        ui.update(move |s, _| {
            allow_mic(s, first);
            assert_eq!(s.voice.pending_mic.as_ref().map(|r| r.id), Some(next));
            assert!(s.voice.capture.is_none());

            // Commit on the real profile, then deliver the already rendered
            // Allow before Rune can drain the settings invalidation.
            let handle = s.runtime_handle().unwrap();
            s.executor
                .block_on(handle.update::<HearingSettings>(|h| {
                    h.active_provider = "whisper-local".into();
                }))
                .unwrap();
            allow_mic(s, next);
            assert!(s.voice.pending_mic.is_none());
            assert!(s.voice.capture.is_none());
            assert!(
                s.voice
                    .error
                    .unwrap()
                    .contains("Listening settings changed")
            );
        });
    }

    #[test]
    fn leaving_a_draft_revokes_only_its_capture_and_pending_consent() {
        let root = tempfile::tempdir().unwrap();
        let runtime = anima_runtime::Runtime::open(
            anima_runtime::ProfilePaths::preview(root.path()).unwrap(),
        )
        .unwrap();
        let mut voice = VoiceView::default();
        let draft = || DraftTarget {
            session: "one".into(),
            card: "ada".into(),
            draft: "edit".into(),
        };
        voice.test_text.replace_text("Unrelated playback");
        let (playback, _) = voice.prepare_playback().unwrap();
        voice.request_mic(draft());
        voice.cancel_dictation();
        assert!(voice.pending_mic.is_none());
        let work = Work::new(&mut voice.serial);
        let ticket = work.ticket.clone();
        let finish = Arc::new(AtomicBool::new(false));
        voice.capture = Some(Capture {
            work,
            route: runtime.handle().voice_route().unwrap(),
            finish: finish.clone(),
            target: draft(),
            capturing: true,
            finishing: false,
        });
        voice.cancel_dictation();
        assert!(ticket.cancelled());
        assert!(finish.load(Ordering::Acquire));
        assert!(voice.capture.is_none());
        assert!(!playback.cancelled());
        assert!(voice.playback.as_ref().unwrap().ticket.same(&playback));
    }

    #[test]
    fn vad_silence_never_leaves_the_gate_and_onset_flushes_only_recent_original_chunks() {
        let mut gate = VadGate::new(true, 0.6);
        for _ in 0..30 {
            assert!(filtered(&mut gate, frame(0)).is_empty());
        }
        gate.reset();
        let mut pointers = Vec::new();
        for n in 0..30 {
            let chunk = frame(n);
            if n >= 26 {
                pointers.push(chunk.as_ptr());
            }
            assert!(filtered(&mut gate, chunk).is_empty());
        }
        let onset = frame(8_000);
        pointers.push(onset.as_ptr());
        let out = filtered(&mut gate, onset);
        assert_eq!(
            out.iter().map(|chunk| chunk.as_ptr()).collect::<Vec<_>>(),
            pointers
        );
        assert_eq!(
            out.iter().map(|chunk| chunk[0]).collect::<Vec<_>>(),
            [26, 27, 28, 29, 8_000]
        );
        assert_eq!(filtered(&mut gate, frame(8_001)), [frame(8_001)]);
        for count in [2, 3, 6] {
            gate.reset();
            for _ in 0..count {
                assert!(filtered(&mut gate, frame(0)).is_empty());
            }
            let out = filtered(&mut gate, frame(10_000));
            let mut expected = vec![frame(0); count.min(4)];
            expected.push(frame(10_000));
            assert_eq!(out, expected);
            assert_eq!(filtered(&mut gate, frame(10_001)), [frame(10_001)]);
        }
    }

    #[test]
    fn vad_hysteresis_keeps_quiet_speech_and_exactly_four_hundred_ms_tail_without_replay() {
        let mut gate = VadGate::new(true, 0.6);
        assert_eq!(filtered(&mut gate, frame(8_000)), [frame(8_000)]);
        for _ in 0..20 {
            assert_eq!(filtered(&mut gate, frame(0)), [frame(0)]);
        }
        for _ in 0..5 {
            assert_eq!(filtered(&mut gate, frame(1_000)), [frame(1_000)]);
        }
        for _ in 0..20 {
            assert_eq!(filtered(&mut gate, frame(0)), [frame(0)]);
        }
        for tag in [31, 32, 33] {
            assert!(filtered(&mut gate, frame(tag)).is_empty());
        }
        let out = filtered(&mut gate, frame(8_034));
        assert_eq!(
            out.iter().map(|chunk| chunk[0]).collect::<Vec<_>>(),
            [31, 32, 33, 8_034]
        );
    }

    #[test]
    fn vad_reset_drops_open_speech_and_buffered_audio_and_empty_input_never_advances_time() {
        let mut gate = VadGate::new(true, 0.6);
        filtered(&mut gate, frame(0));
        filtered(&mut gate, frame(8_000));
        gate.reset();
        assert!(filtered(&mut gate, frame(1_000)).is_empty());
        let out = filtered(&mut gate, frame(8_000));
        assert_eq!(out, [frame(1_000), frame(8_000)]);
        for _ in 0..100 {
            assert!(filtered(&mut gate, Vec::new()).is_empty());
        }
        for _ in 0..20 {
            assert_eq!(filtered(&mut gate, frame(0)), [frame(0)]);
        }
        assert!(filtered(&mut gate, frame(0)).is_empty());
        gate.reset();
        assert_eq!(filtered(&mut gate, frame(8_000)), [frame(8_000)]);
    }

    #[test]
    fn manual_and_invalid_vad_settings_bypass_filtering_without_copying() {
        for (enabled, threshold) in [(false, 0.6), (true, 0.0), (true, 1.5), (true, f64::NAN)] {
            let mut gate = VadGate::new(enabled, threshold);
            let chunk = frame(0);
            let pointer = chunk.as_ptr();
            let out = filtered(&mut gate, chunk);
            assert_eq!(out[0].as_ptr(), pointer);
            assert_eq!(out[0], frame(0));
            assert_eq!(filtered(&mut gate, frame(17)), [frame(17)]);
        }
        assert_eq!(
            filtered(&mut VadGate::new(true, 0.3), frame(1_000)),
            [frame(1_000)]
        );
        assert!(filtered(&mut VadGate::new(true, 0.9), frame(1_000)).is_empty());
    }

    #[test]
    fn microphone_rms_handles_signed_full_scale_and_uses_all_samples() {
        assert_eq!(pcm_rms(&[]), 0.0);
        assert_eq!(pcm_rms(&[0]), 0.0);
        assert_eq!(pcm_rms(&[-32_768]), 1.0);
        assert_eq!(pcm_rms(&[-1]), 1.0 / 32_768.0);
        assert_eq!(pcm_rms(&[16_384]), 0.5);
        assert_eq!(pcm_rms(&[32_767]), 32_767.0 / 32_768.0);
        assert!((pcm_rms(&[16_384, -16_384, 0, 0]) - 0.125_f32.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn picked_stereo_audio_is_downmixed_and_resampled_to_mono_sixteen_khz() {
        let pcm = Pcm {
            samples: vec![0.5, 0.0, 1.0, -0.5, -1.0, 0.5, 0.0, -0.5],
            rate: 32_000,
            channels: 2,
        };
        assert_eq!(transcription_pcm(pcm).unwrap(), [8_192, -8_192]);
        assert!(matches!(
            transcription_pcm(Pcm {
                samples: vec![f32::NAN],
                rate: 16_000,
                channels: 1
            }),
            Err(VoiceError::InvalidAudio)
        ));
        assert!(matches!(
            transcription_pcm(Pcm {
                samples: vec![0.0; 32],
                rate: 0,
                channels: 1
            }),
            Err(VoiceError::InvalidAudio)
        ));
        assert!(matches!(
            transcription_pcm(Pcm {
                samples: vec![0.0; 16_000 * 31],
                rate: 16_000,
                channels: 1
            }),
            Err(VoiceError::InvalidAudio)
        ));
    }

    #[tokio::test]
    async fn wav_selection_decodes_actual_samples_and_rejects_cancelled_or_mistyped_documents() {
        let samples = [-32_768i16, 0, 16_384, 32_767];
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36u32 + samples.len() as u32 * 2).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&16_000u32.to_le_bytes());
        bytes.extend_from_slice(&32_000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(samples.len() as u32 * 2).to_le_bytes());
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let ticket = Ticket {
            serial: 1,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let (name, decoded) = picked_audio(
            FileHandle::from_bytes("sample.wav", bytes.clone()),
            ticket.clone(),
        )
        .await
        .unwrap();
        assert_eq!(name, "sample.wav");
        assert_eq!(decoded, samples);
        assert!(matches!(
            picked_audio(
                FileHandle::from_bytes("sample.mp3", bytes.clone()),
                ticket.clone()
            )
            .await,
            Err(VoiceError::InvalidAudio)
        ));
        ticket.cancel.store(true, Ordering::Release);
        assert!(matches!(
            picked_audio(FileHandle::from_bytes("sample.wav", bytes), ticket).await,
            Err(VoiceError::Cancelled)
        ));
    }
}
