// SPDX-License-Identifier: MIT

//! The profile's single speech/output owner, typed media and speech transforms.
//!
//! Synthesis never implies successful playback. Every accepted intent settles
//! once, cancellation invalidates its meter before returning, and device output
//! is reached only through this queue. Construction does not inspect hardware.

use anima_core::settings::{AudioDeviceSettings, HearingSettings, SettingsSection, SpeechSettings};
use async_trait::async_trait;
use regex::{Captures, Regex, RegexBuilder};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Instant;
use tokio::sync::{watch, Notify};

mod captions;
mod filler;
pub(crate) mod visemes;
use captions::SentenceCuts;
pub use captions::{
    caption_chunks, caption_sentences, caption_text, CaptionMode, CAPTION_CHUNK_CHARS,
};
pub(crate) use filler::{filler_phrase, FillerTicket};

/// Maximum interleaved samples accepted in one decoded clip (64 MiB).
pub const MAX_PCM_SAMPLES: usize = 16_777_216;
const MAX_PENDING: usize = 128;
const MAX_TEXT_CHARS: usize = 65_536;
// Allow a full utterance of four-byte scalars but never unbounded rule expansion.
const MAX_TRANSFORM_BYTES: usize = 4 * MAX_TEXT_CHARS;

/// A safe, actionable failure from speech preparation or audio output.
#[derive(Clone, Debug, thiserror::Error)]
pub enum VoiceError {
    /// The selected provider, model or audio route is not available.
    #[error("The selected voice, model or audio device is unavailable.")]
    Unavailable,
    /// Permission, lifecycle suspension, disabling or muting prevents playback.
    #[error("Audio is paused, muted, disabled or permission was denied.")]
    Denied,
    /// Audio is empty, malformed, too large or contains non-finite samples.
    #[error("The audio could not be played because its format is invalid.")]
    InvalidAudio,
    /// The caller, application lifecycle or a newer intent canceled the work.
    #[error("Audio was cancelled.")]
    Cancelled,
    /// A provider, preparation or device operation failed without exposing data.
    #[error("Audio could not be completed. Check the selected provider and device.")]
    Failed,
    /// The profile runtime no longer accepts operations.
    #[error(transparent)]
    Runtime(#[from] crate::RuntimeError),
}

/// Decoded, interleaved floating-point audio; no encoded media or internal IPC.
#[derive(Debug, PartialEq)]
pub struct Pcm {
    /// Interleaved samples, one complete frame per `channels` consecutive values.
    pub samples: Vec<f32>,
    /// Source frames per second, preserved through synthesis and output routing.
    pub rate: u32,
    /// Source channel count, preserved until actual device conversion.
    pub channels: u16,
}

impl Pcm {
    /// Validate bounded, finite, complete frames before opening an audio device.
    pub fn validate(&self) -> Result<(), VoiceError> {
        if self.samples.is_empty()
            || self.samples.len() > MAX_PCM_SAMPLES
            || !(1..=384_000).contains(&self.rate)
            || !(1..=32).contains(&self.channels)
            || !self
                .samples
                .len()
                .is_multiple_of(usize::from(self.channels))
            || self.samples.iter().any(|sample| !sample.is_finite())
        {
            return Err(VoiceError::InvalidAudio);
        }
        Ok(())
    }
}

/// One coherent measurement of played audio. Default means immediate rest.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MouthPose {
    /// RMS after output gain and hardware quantization.
    pub level: f32,
    /// Smoothed aa, ih, ou, ee, oh weights, or scalar-only output.
    pub vowels: Option<[f32; 5]>,
}

impl From<f32> for MouthPose {
    fn from(level: f32) -> Self {
        Self {
            level,
            vowels: None,
        }
    }
}

/// Invalidations for the current output only; `Stopped` also resets the mouth.
#[derive(Clone, Debug)]
pub enum VoiceEvent {
    /// The latest pose from samples actually consumed by the device.
    Level(MouthPose),
    /// Playback finished or was canceled; discard the previous RMS immediately.
    Stopped,
    /// A genuine preparation or output failure, never a stale canceled result.
    Error(VoiceError),
}

/// Typed priority; a numeric value is explicit rather than a dynamic wire type.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SpeechPriority {
    /// Background speech (weight 0).
    Low,
    /// Ordinary speech (weight 100).
    #[default]
    Normal,
    /// Important speech (weight 200).
    High,
    /// Critical speech (weight 300).
    Critical,
    /// An application-supplied weight; finite fractional values round to nearest.
    Weight(f64),
}

impl SpeechPriority {
    /// Resolve ordering without accepting unknown dynamic values as authority.
    pub fn weight(self) -> i64 {
        match self {
            Self::Low => 0,
            Self::Normal => 100,
            Self::High => 200,
            Self::Critical => 300,
            Self::Weight(value) if value.is_finite() => value.round() as i64,
            Self::Weight(_) => 100,
        }
    }

    /// Read an existing exact named preference; unknown names remain normal.
    pub fn named(value: &str) -> Self {
        match value {
            "low" => Self::Low,
            "normal" => Self::Normal,
            "high" => Self::High,
            "critical" => Self::Critical,
            _ => Self::Normal,
        }
    }
}

/// Policy applied atomically when an intent enters the sole output queue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IntentBehavior {
    /// Let current speech finish; order pending work by priority then FIFO.
    #[default]
    Queue,
    /// Preempt current speech only when this intent's priority is at least equal.
    Interrupt,
    /// Preempt current speech regardless of priority and run this intent next.
    Replace,
}

/// Submission metadata, separate from provider settings and presentation text.
#[derive(Clone, Debug, Default)]
pub struct IntentOptions {
    /// Optional identity; resubmission cancels the previous owner of this ID.
    pub id: Option<String>,
    /// Ordering weight, used only among pending ordinary submissions.
    pub priority: SpeechPriority,
    /// Explicit preemption policy; higher priority alone never interrupts.
    pub behavior: IntentBehavior,
}

/// Input to the same queue for synthesized utterances and decoded media clips.
#[derive(Debug)]
pub enum SpeechInput {
    /// Original display text; UST and chunking occur only on the spoken copy.
    Text(String),
    /// Real decoded media; explicit playback does not require automatic speech.
    Pcm(Pcm),
}

/// Playback outcome; preparation-only cancellations return `Cancelled` instead.
#[derive(Clone, Debug)]
pub struct SpeechReceipt {
    /// Stable submitted identity, independent of later duplicate-ID ownership.
    pub id: String,
    /// Unmodified utterance when this was synthesized speech.
    pub text: Option<Arc<str>>,
    /// Time the first device playback operation began, not synthesis start.
    pub started_at: Instant,
    /// Time this slot finished or was canceled.
    pub completed_at: Instant,
    /// Whether playback began and was then explicitly canceled.
    pub aborted: bool,
    /// Number of clips that actually completed playback in this utterance.
    pub chunks: usize,
}

/// Latest-only playback callback. Never called from preparation or the audio thread.
pub type Meter = Arc<dyn Fn(MouthPose) + Send + Sync + 'static>;

/// Saved output preferences and the selected voice profile's speech transform.
#[derive(Clone, Debug)]
pub struct VoiceSettings {
    /// Saved output device name; empty selects the current system default.
    pub output: String,
    /// Actual output gain, in the inclusive unit range; zero is explicitly muted.
    pub volume: f32,
    /// Automatic text speech opt-in; explicit PCM playback is independent.
    pub speech_enabled: bool,
    /// Selected profile's transform, never a competing persisted settings model.
    pub ust: UstOptions,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            output: String::new(),
            volume: 1.0,
            speech_enabled: true,
            ust: UstOptions::default(),
        }
    }
}

/// In-process preparation/device boundary used by the production output owner.
///
/// `play` must stop its native output on future drop or cancellation before a
/// fresh call may emit samples. It must not detach unowned audio. The native
/// adapter additionally serializes stream teardown across dropped futures.
#[async_trait]
pub trait VoiceBackend: Send + Sync + 'static {
    /// Read the selected profile's current device, gain and voice preferences.
    async fn settings(&self) -> Result<VoiceSettings, VoiceError>;
    /// Prepare actual audio without starting playback or manufacturing silence.
    async fn synthesize(&self, text: &str) -> Result<Pcm, VoiceError>;
    /// Consume real PCM using the selected output and this unique cancel flag.
    async fn play(
        &self,
        pcm: Pcm,
        settings: &VoiceSettings,
        cancel: Arc<AtomicBool>,
        meter: Meter,
    ) -> Result<(), VoiceError>;
    /// Publish an invalidation without blocking or reentering the output queue.
    fn event(&self, event: VoiceEvent);
}

#[derive(Default)]
struct Progress {
    started: Option<Instant>,
    chunks: usize,
    outcome: Option<Result<SpeechReceipt, VoiceError>>,
}

type CaptionMeter = dyn Fn(usize, usize, MouthPose) + Send + Sync + 'static;
type ReplyMeter = Option<(CaptionMode, Box<CaptionMeter>)>;
type ClipMeter<'a> = Option<(&'a CaptionMeter, usize, usize)>;

enum Input {
    Text(Arc<str>, ReplyMeter),
    Pcm(Pcm, ReplyMeter),
    Filler(filler::Filler),
}

struct Job {
    id: String,
    order: u64,
    priority: i64,
    text: Option<Arc<str>>,
    input: Mutex<Option<Input>>,
    backend: Mutex<Option<Arc<dyn VoiceBackend>>>,
    cancel: Arc<AtomicBool>,
    cancelled: Notify,
    finished: Notify,
    progress: Mutex<Progress>,
    playing: AtomicBool,
}

struct Revision(watch::Sender<()>);

impl Default for Revision {
    fn default() -> Self {
        Self(watch::channel(()).0)
    }
}

/// Secret-free authority for one deferred voice action, captured before any
/// asynchronous work. A changed route cancels the action, never redirects it.
#[derive(Clone)]
pub struct VoiceRoute {
    pub(crate) handle: crate::RuntimeHandle,
    input: watch::Receiver<()>,
    pub(crate) output: watch::Receiver<()>,
    #[cfg(test)]
    filler_backend: Option<Arc<dyn VoiceBackend>>,
}

impl VoiceRoute {
    /// Whether a saved microphone or transcription route has been superseded.
    pub fn input_changed(&self) -> bool {
        self.input.has_changed().unwrap_or(true)
    }

    /// Whether playback was stopped or its saved route changed.
    pub fn output_changed(&self) -> bool {
        self.output.has_changed().unwrap_or(true)
    }

    /// Wait for input consent to be revoked, including while capture is blocked.
    pub async fn input_revoked(&self) {
        let _ = self.input.clone().changed().await;
    }

    pub(crate) fn check_input(&self) -> Result<(), VoiceError> {
        if self.input_changed() {
            Err(VoiceError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub(crate) fn check_output(&self) -> Result<(), VoiceError> {
        if self.output_changed() {
            Err(VoiceError::Cancelled)
        } else {
            Ok(())
        }
    }
}

#[derive(Default)]
struct Queue {
    input: Revision,
    output: Revision,
    active: Option<Arc<Job>>,
    pending: Vec<Arc<Job>>,
    next: u64,
    running: bool,
    paused: bool,
}

#[derive(Default)]
struct Inner {
    queue: Mutex<Queue>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The shared output queue. Clones refer to the same owner, never another sink.
#[derive(Clone, Default)]
pub struct Voice {
    inner: Arc<Inner>,
}

/// A cancellation-safe accepted intent; dropping it cancels only this instance.
///
/// Duplicate IDs cannot let an old ticket cancel or unregister a newer intent.
#[must_use = "retain and await the intent; dropping it cancels its audio"]
pub struct SpeechIntent {
    inner: Weak<Inner>,
    job: Arc<Job>,
}

impl SpeechIntent {
    /// Identity of this submission (not a lookup into a mutable ID registry).
    pub fn id(&self) -> &str {
        &self.job.id
    }

    /// Whether this exact intent was explicitly canceled.
    pub fn is_cancelled(&self) -> bool {
        self.job.cancel.load(Ordering::Acquire)
    }

    /// Cancel this exact submission without affecting a newer duplicate ID.
    pub fn cancel(&self) {
        Self::revoke(&self.inner, &self.job);
    }

    /// Keep exact cancellation authority while moving this ticket into `wait`.
    /// The revoker neither prolongs playback nor targets a reused intent ID.
    pub fn canceller(&self) -> impl Fn() + Send + Sync + 'static {
        let owner = self.inner.clone();
        let job = Arc::downgrade(&self.job);
        move || {
            if let Some(job) = job.upgrade() {
                Self::revoke(&owner, &job);
            }
        }
    }

    fn revoke(owner: &Weak<Inner>, job: &Arc<Job>) {
        if let Some(inner) = owner.upgrade() {
            cancel_identity(&mut lock(&inner.queue), job);
        }
    }

    /// Wait for actual playback completion, cancellation or a visible failure.
    pub async fn wait(self) -> Result<SpeechReceipt, VoiceError> {
        loop {
            let changed = self.job.finished.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if let Some(result) = lock(&self.job.progress).outcome.clone() {
                return result;
            }
            changed.await;
        }
    }
}

impl Drop for SpeechIntent {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn complete(job: &Job, result: Result<(), VoiceError>, aborted: bool) {
    let mut progress = lock(&job.progress);
    if progress.outcome.is_some() {
        return;
    }
    progress.outcome = Some(match result {
        Ok(()) => match progress.started {
            Some(started_at) => Ok(SpeechReceipt {
                id: job.id.clone(),
                text: job.text.clone(),
                started_at,
                completed_at: Instant::now(),
                aborted,
                chunks: progress.chunks,
            }),
            None => Err(VoiceError::Cancelled),
        },
        Err(error) => Err(error),
    });
    drop(progress);
    // Tickets retain receipts/cancellation only, never a runtime permit, a
    // provider client or a queued media allocation after the operation settles.
    lock(&job.backend).take();
    lock(&job.input).take();
    job.finished.notify_one();
}

struct PlaybackWindow<'a>(&'a Job);

impl Drop for PlaybackWindow<'_> {
    fn drop(&mut self) {
        self.0.playing.store(false, Ordering::Release);
    }
}

fn backend_event(job: &Job, event: VoiceEvent) {
    if let Some(backend) = lock(&job.backend).as_ref() {
        backend.event(event);
    }
}

fn cancel_job(job: &Job) {
    if lock(&job.progress).outcome.is_some() {
        return;
    }
    job.cancel.store(true, Ordering::Release);
    job.cancelled.notify_one();
    let started = lock(&job.progress).started.is_some();
    if started {
        complete(job, Ok(()), true);
    } else {
        complete(job, Err(VoiceError::Cancelled), false);
    }
}

fn cancel_identity(queue: &mut Queue, job: &Arc<Job>) -> bool {
    if queue
        .active
        .as_ref()
        .is_some_and(|active| Arc::ptr_eq(active, job))
    {
        queue.active = None;
        let backend = lock(&job.backend).clone();
        cancel_job(job);
        if let Some(backend) = backend {
            backend.event(VoiceEvent::Stopped);
        }
        true
    } else if let Some(index) = queue
        .pending
        .iter()
        .position(|pending| Arc::ptr_eq(pending, job))
    {
        let job = queue.pending.remove(index);
        cancel_job(&job);
        true
    } else {
        false
    }
}

impl Voice {
    /// Submit text or decoded media, without opening a device on this thread.
    ///
    /// A running Tokio executor is required. The sole pump owns preparation and
    /// playback; cancel drops an unresolved preparation/play future promptly.
    pub fn enqueue(
        &self,
        backend: Arc<dyn VoiceBackend>,
        input: SpeechInput,
        options: IntentOptions,
    ) -> Result<SpeechIntent, VoiceError> {
        self.enqueue_bound(backend, input, options, None, None)
    }

    /// Queue one complete reply with a private, playback-driven caption meter.
    /// See [`VoiceRoute::speak_captioned`] for the progress contract.
    pub fn enqueue_captioned(
        &self,
        backend: Arc<dyn VoiceBackend>,
        text: String,
        options: IntentOptions,
        mode: CaptionMode,
        on_progress: impl Fn(usize, usize, MouthPose) + Send + Sync + 'static,
    ) -> Result<SpeechIntent, VoiceError> {
        self.enqueue_bound(
            backend,
            SpeechInput::Text(text),
            options,
            None,
            Some((mode, Box::new(on_progress))),
        )
    }

    fn enqueue_bound(
        &self,
        backend: Arc<dyn VoiceBackend>,
        input: SpeechInput,
        options: IntentOptions,
        route: Option<&VoiceRoute>,
        on_progress: ReplyMeter,
    ) -> Result<SpeechIntent, VoiceError> {
        let input = match input {
            SpeechInput::Pcm(pcm) => {
                pcm.validate()?;
                Input::Pcm(pcm, on_progress)
            }
            SpeechInput::Text(text) => {
                if text.trim().is_empty() || text.chars().count() > MAX_TEXT_CHARS {
                    return Err(VoiceError::Failed);
                }
                Input::Text(Arc::from(text), on_progress)
            }
        };
        let job = self.admit(backend, input, options, route)?;
        Ok(SpeechIntent {
            inner: Arc::downgrade(&self.inner),
            job,
        })
    }

    fn admit(
        &self,
        backend: Arc<dyn VoiceBackend>,
        input: Input,
        options: IntentOptions,
        route: Option<&VoiceRoute>,
    ) -> Result<Arc<Job>, VoiceError> {
        let executor =
            tokio::runtime::Handle::try_current().map_err(|_| VoiceError::Unavailable)?;
        let mut queue = lock(&self.inner.queue);
        if let Some(route) = route {
            route.check_output()?;
        }
        if queue.paused
            || (matches!(input, Input::Filler(_))
                && (queue.active.is_some() || !queue.pending.is_empty()))
        {
            return Err(VoiceError::Denied);
        }
        let id = options
            .id
            .unwrap_or_else(|| format!("speech-{}", queue.next));
        let existing = queue
            .active
            .iter()
            .chain(queue.pending.iter())
            .find(|job| job.id == id)
            .cloned();
        if queue.pending.len() + usize::from(queue.active.is_some()) >= MAX_PENDING
            && existing.is_none()
        {
            return Err(VoiceError::Failed);
        }
        let order = queue.next;
        queue.next = order.checked_add(1).ok_or(VoiceError::Failed)?;
        if let Some(existing) = existing {
            cancel_identity(&mut queue, &existing);
        }
        let text = match &input {
            Input::Text(text, _) => Some(Arc::clone(text)),
            Input::Pcm(..) | Input::Filler(_) => None,
        };
        let job = Arc::new(Job {
            id,
            order,
            priority: options.priority.weight(),
            text,
            input: Mutex::new(Some(input)),
            backend: Mutex::new(Some(backend)),
            cancel: Arc::new(AtomicBool::new(false)),
            cancelled: Notify::new(),
            finished: Notify::new(),
            progress: Mutex::new(Progress::default()),
            playing: AtomicBool::new(false),
        });
        let preempt = queue.active.as_ref().is_some_and(|active| {
            options.behavior == IntentBehavior::Replace
                || (options.behavior == IntentBehavior::Interrupt
                    && job.priority >= active.priority)
        });
        if preempt {
            if let Some(active) = queue.active.clone() {
                cancel_identity(&mut queue, &active);
            }
        }
        if queue.active.is_none()
            && (queue.pending.is_empty() || preempt || options.behavior == IntentBehavior::Replace)
        {
            queue.active = Some(Arc::clone(&job));
        } else {
            queue.pending.push(Arc::clone(&job));
        }
        let start = !queue.running;
        queue.running = true;
        drop(queue);
        if start {
            let voice = self.clone();
            executor.spawn(async move {
                voice.run().await;
            });
        }
        Ok(job)
    }

    // Called by the committing worker while the profile writer gate is held.
    // The queue lock linearizes new tickets with revocation of old work.
    pub(crate) fn invalidate_settings(&self, key: &str) {
        match key {
            SpeechSettings::KEY => self.stop(),
            HearingSettings::KEY => lock(&self.inner.queue).input.0.send_replace(()),
            AudioDeviceSettings::KEY => self.invalidate_routes(),
            _ => {}
        }
    }

    pub(crate) fn invalidate_routes(&self) {
        let mut queue = lock(&self.inner.queue);
        queue.input.0.send_replace(());
        stop_locked(&mut queue);
    }

    pub(crate) fn invalidate_provider(&self, id: &str) {
        if id == "whisper-local" || crate::provider_tools::cloud_transcription(id).is_some() {
            self.invalidate_settings(HearingSettings::KEY);
        } else if crate::engines::speech_family(id) {
            self.stop();
        }
    }

    /// Cancel the currently registered owner of an ID; unknown IDs do nothing.
    pub fn cancel(&self, id: &str) -> bool {
        let mut queue = lock(&self.inner.queue);
        let job = queue
            .active
            .iter()
            .chain(queue.pending.iter())
            .find(|job| job.id == id)
            .cloned();
        job.is_some_and(|job| cancel_identity(&mut queue, &job))
    }

    /// Cancel current speech only; pending survivors retain priority and FIFO.
    pub fn interrupt(&self) {
        let mut queue = lock(&self.inner.queue);
        if let Some(active) = queue.active.clone() {
            cancel_identity(&mut queue, &active);
        }
    }

    /// Discard pending work while allowing the current clip to finish normally.
    pub fn clear_pending(&self) {
        for job in lock(&self.inner.queue).pending.drain(..) {
            cancel_job(&job);
        }
    }

    /// Abort all preparation/playback without waiting for a provider or device.
    /// A fresh explicit submission is allowed; stale results can never revive it.
    pub fn stop(&self) {
        let mut queue = lock(&self.inner.queue);
        stop_locked(&mut queue);
    }

    /// Lifecycle suspension cancels work and rejects submissions until resume.
    /// Nothing is retained for automatic playback on foreground/resume.
    pub fn pause(&self) {
        let mut queue = lock(&self.inner.queue);
        queue.paused = true;
        stop_locked(&mut queue);
    }

    /// Allow fresh explicit submissions, without rearming canceled speech.
    pub fn resume(&self) {
        lock(&self.inner.queue).paused = false;
    }

    /// Number of waiting intents, excluding the active preparation/playback.
    pub fn pending(&self) -> usize {
        lock(&self.inner.queue).pending.len()
    }

    /// Whether the active intent has reached actual device playback.
    pub fn is_playing(&self) -> bool {
        let queue = lock(&self.inner.queue);
        queue.active.as_ref().is_some_and(|job| {
            let progress = lock(&job.progress);
            job.playing.load(Ordering::Acquire) && progress.outcome.is_none()
        })
    }

    async fn run(self) {
        loop {
            let job = {
                let mut queue = lock(&self.inner.queue);
                if queue.active.is_none() && !queue.pending.is_empty() {
                    let next = queue
                        .pending
                        .iter()
                        .enumerate()
                        .max_by(|(_, a), (_, b)| {
                            a.priority
                                .cmp(&b.priority)
                                .then_with(|| b.order.cmp(&a.order))
                        })
                        .map(|(index, _)| index)
                        .expect("nonempty pending queue");
                    queue.active = Some(queue.pending.remove(next));
                }
                match queue.active.clone() {
                    Some(job) => job,
                    None => {
                        queue.running = false;
                        return;
                    }
                }
            };
            let result = self.process(&job).await;
            let mut queue = lock(&self.inner.queue);
            if queue
                .active
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, &job))
            {
                queue.active = None;
                if !job.cancel.load(Ordering::Acquire) {
                    if let Err(error) = &result {
                        if !matches!(error, VoiceError::Cancelled) {
                            backend_event(&job, VoiceEvent::Error(error.clone()));
                        }
                    }
                    if lock(&job.progress).started.is_some() {
                        backend_event(&job, VoiceEvent::Stopped);
                    }
                    complete(&job, result, false);
                }
            }
        }
    }

    async fn settings(job: &Job, backend: &dyn VoiceBackend) -> Result<VoiceSettings, VoiceError> {
        let settings = tokio::select! {
            biased;
            _ = cancelled(job) => return Err(VoiceError::Cancelled),
            settings = backend.settings() => settings?,
        };
        if !settings.volume.is_finite() || !(0.0..=1.0).contains(&settings.volume) {
            return Err(VoiceError::Failed);
        }
        if settings.volume == 0.0 {
            return Err(VoiceError::Denied);
        }
        Ok(settings)
    }

    async fn synthesize(
        job: &Job,
        backend: &dyn VoiceBackend,
        text: &str,
    ) -> Result<Pcm, VoiceError> {
        let pcm = tokio::select! {
            biased;
            _ = cancelled(job) => return Err(VoiceError::Cancelled),
            pcm = backend.synthesize(text) => pcm?,
        };
        pcm.validate()?;
        Ok(pcm)
    }

    async fn process(&self, job: &Arc<Job>) -> Result<(), VoiceError> {
        let backend = lock(&job.backend).clone().ok_or(VoiceError::Cancelled)?;
        let input = lock(&job.input).take().ok_or(VoiceError::Cancelled)?;
        match input {
            Input::Filler(filler) => self.process_filler(job, &*backend, filler).await,
            Input::Pcm(pcm, on_progress) => {
                let settings = Self::settings(job, &*backend).await?;
                let progress = on_progress.as_ref().map(|(_, report)| (&**report, 0, 0));
                self.play(job, &*backend, pcm, &settings, progress, None)
                    .await
            }
            Input::Text(text, on_progress) => {
                let settings = Self::settings(job, &*backend).await?;
                if !settings.speech_enabled {
                    return Err(VoiceError::Denied);
                }
                let mode = on_progress.as_ref().map(|(mode, _)| *mode);
                let (spoken, cuts) = SentenceCuts::prepare(&text, &settings.ust, mode);
                let mut chunker = TtsChunker::default();
                let mut played = false;
                for (sentence, subchunk, part) in cuts.split(&spoken, chunker.min) {
                    if job.cancel.load(Ordering::Acquire) {
                        return Err(VoiceError::Cancelled);
                    }
                    let normalized = settings.ust.enabled.then(|| normalize_whitespace(part));
                    let part = normalized.as_deref().unwrap_or(part);
                    let progress = on_progress
                        .as_ref()
                        .map(|(_, report)| (&**report, sentence, subchunk));
                    for chunk in chunker.finish_part(part) {
                        let pcm = Self::synthesize(job, &*backend, &chunk).await?;
                        self.play(job, &*backend, pcm, &settings, progress, None)
                            .await?;
                        played = true;
                    }
                }
                if !played {
                    return Err(VoiceError::InvalidAudio);
                }
                Ok(())
            }
        }
    }

    fn emit_level(
        &self,
        job: &Arc<Job>,
        backend: &dyn VoiceBackend,
        pose: MouthPose,
        progress: ClipMeter<'_>,
    ) {
        let queue = lock(&self.inner.queue);
        if queue
            .active
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, job))
            && !job.cancel.load(Ordering::Acquire)
        {
            if let Some((report, sentence, subchunk)) = progress {
                // A private meter replaces the unowned Level event. Never call
                // application code under the queue lock or on the audio thread.
                drop(queue);
                if !job.cancel.load(Ordering::Acquire) {
                    report(sentence, subchunk, pose);
                }
            } else {
                backend.event(VoiceEvent::Level(pose));
            }
        }
    }

    async fn play(
        &self,
        job: &Arc<Job>,
        backend: &dyn VoiceBackend,
        pcm: Pcm,
        settings: &VoiceSettings,
        progress: ClipMeter<'_>,
        prepare_until: Option<tokio::time::Instant>,
    ) -> Result<(), VoiceError> {
        {
            let queue = lock(&self.inner.queue);
            if !queue
                .active
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, job))
                || job.cancel.load(Ordering::Acquire)
                || prepare_until.is_some_and(|deadline| tokio::time::Instant::now() >= deadline)
            {
                return Err(VoiceError::Cancelled);
            }
            lock(&job.progress).started.get_or_insert_with(Instant::now);
            job.playing.store(true, Ordering::Release);
        }
        let _window = PlaybackWindow(job);
        // A fresh mailbox per clip makes a retained callback incapable of
        // overwriting the next clip, even when both belong to the same job.
        let (sender, mut poses) = watch::channel(None);
        let meter: Meter = Arc::new(move |mut pose| {
            if !pose.level.is_finite() {
                return;
            }
            pose.level = pose.level.clamp(0., 1.);
            if pose.level == 0. {
                pose = MouthPose::default();
            }
            sender.send_if_modified(|last| {
                if *last == Some(pose) {
                    return false;
                }
                *last = Some(pose);
                true
            });
        });
        let playback = backend.play(pcm, settings, Arc::clone(&job.cancel), meter);
        tokio::pin!(playback);
        let mut last = None;
        let result = loop {
            let result = tokio::select! {
                biased;
                _ = cancelled(job) => return Err(VoiceError::Cancelled),
                result = &mut playback => Some(result),
                Ok(()) = poses.changed() => None,
            };
            let pose = *poses.borrow_and_update();
            if let Some(value) = pose.filter(|_| pose != last) {
                self.emit_level(job, backend, value, progress);
                last = pose;
            }
            if let Some(result) = result {
                break result;
            }
        };
        if result.is_ok() {
            let queue = lock(&self.inner.queue);
            if queue
                .active
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, job))
                && !job.cancel.load(Ordering::Acquire)
            {
                lock(&job.progress).chunks += 1;
            }
        }
        result
    }
}

fn stop_locked(queue: &mut Queue) {
    queue.output.0.send_replace(());
    if let Some(active) = queue.active.take() {
        let backend = lock(&active.backend).clone();
        cancel_job(&active);
        if let Some(backend) = backend {
            backend.event(VoiceEvent::Stopped);
        }
    }
    for job in queue.pending.drain(..) {
        cancel_job(&job);
    }
}

async fn cancelled(job: &Job) {
    if !job.cancel.load(Ordering::Acquire) {
        job.cancelled.notified().await;
    }
}

struct RuntimeBackend {
    route: VoiceRoute,
    permit: crate::Operation,
    // Only text jobs need a plan. The queue asks for settings once, before
    // transforming the complete reply and synthesizing its individual clips.
    plan: Option<OnceLock<crate::engines::Synthesis>>,
}

pub(crate) fn saved_speech(services: &crate::Services) -> Result<SpeechSettings, VoiceError> {
    crate::settings::saved_section::<SpeechSettings>(&services.core.settings())
        .map(Option::unwrap_or_default)
        .map_err(settings_error)
}

#[async_trait]
impl VoiceBackend for RuntimeBackend {
    async fn settings(&self) -> Result<VoiceSettings, VoiceError> {
        let route = self.route.clone();
        let text = self.plan.is_some();
        let (settings, plan) = self
            .route
            .handle
            .write(move |services| {
                route.check_output()?;
                let speech = saved_speech(services)?;
                let devices = crate::settings::saved_section::<AudioDeviceSettings>(
                    &services.core.settings(),
                )
                .map_err(settings_error)?
                .unwrap_or_default();
                let mut settings = VoiceSettings {
                    output: devices.selected_output_device,
                    volume: speech.output_volume as f32,
                    speech_enabled: speech.enabled,
                    ust: UstOptions::disabled(),
                };
                // Resolve the transform and account against the same committed row.
                // Explicit PCM, disabled speech and mute never need a speech engine.
                let plan =
                    if text && speech.enabled && settings.volume > 0.0 && settings.volume <= 1.0 {
                        let (plan, ust) = crate::engines::synthesis(services, speech)?;
                        settings.ust = ust;
                        Some(plan)
                    } else {
                        None
                    };
                Ok::<_, VoiceError>((settings, plan))
            })
            .await?;
        self.route.check_output()?;
        if let (Some(slot), Some(plan)) = (&self.plan, plan) {
            slot.set(plan).map_err(|_| VoiceError::Failed)?;
        }
        Ok(settings)
    }

    async fn synthesize(&self, text: &str) -> Result<Pcm, VoiceError> {
        self.route.check_output()?;
        let plan = self
            .plan
            .as_ref()
            .and_then(OnceLock::get)
            .ok_or(VoiceError::Failed)?;
        // `Voice::process` has already transformed the source, before chunking.
        plan.render(text).await
    }

    async fn play(
        &self,
        pcm: Pcm,
        settings: &VoiceSettings,
        cancel: Arc<AtomicBool>,
        meter: Meter,
    ) -> Result<(), VoiceError> {
        self.route.check_output()?;
        crate::device::play(
            pcm,
            &settings.output,
            settings.volume,
            cancel,
            move |level| meter(level),
        )
        .await
    }

    fn event(&self, event: VoiceEvent) {
        let _ = self.permit.events.send(crate::AppEvent::Voice(event));
    }
}

fn settings_error(error: crate::settings::SettingsError) -> VoiceError {
    match error {
        crate::settings::SettingsError::Runtime(error) => VoiceError::Runtime(error),
        _ => VoiceError::Failed,
    }
}

impl VoiceRoute {
    fn runtime_backend(&self, text: bool) -> Result<(Voice, RuntimeBackend), VoiceError> {
        let permit = self.handle.acquire()?;
        let voice = permit.voice.clone();
        let backend = RuntimeBackend {
            route: self.clone(),
            permit,
            plan: text.then(OnceLock::new),
        };
        Ok((voice, backend))
    }

    fn enqueue_voice(
        &self,
        input: SpeechInput,
        options: IntentOptions,
        on_progress: ReplyMeter,
    ) -> Result<SpeechIntent, VoiceError> {
        let (voice, backend) = self.runtime_backend(matches!(input, SpeechInput::Text(_)))?;
        voice.enqueue_bound(Arc::new(backend), input, options, Some(self), on_progress)
    }

    /// Admit an utterance only if the route captured at the start of the turn is current.
    pub fn speak_intent(
        &self,
        text: String,
        options: IntentOptions,
    ) -> Result<SpeechIntent, VoiceError> {
        self.enqueue_voice(SpeechInput::Text(text), options, None)
    }

    /// Admit one complete source reply on this route. Each consumed meter
    /// update carries the zero-based [`caption_sentences`] and [`caption_chunks`]
    /// indices (after [`caption_text`]) and pose instead of a global `Level`.
    /// Only [`CaptionMode::Plank`] uses subchunks; both indices stay zero when
    /// off. Muted spans can be skipped and successive clips can share an index.
    ///
    /// Keep the callback nonblocking, e.g. replace a per-turn watch value.
    /// Bind it to the turn at admission and recheck that identity at display:
    /// cancellation cannot retract a value already delivered to the caller.
    pub fn speak_captioned(
        &self,
        text: String,
        options: IntentOptions,
        mode: CaptionMode,
        on_progress: impl Fn(usize, usize, MouthPose) + Send + Sync + 'static,
    ) -> Result<SpeechIntent, VoiceError> {
        self.enqueue_voice(
            SpeechInput::Text(text),
            options,
            Some((mode, Box::new(on_progress))),
        )
    }

    /// Queue a nonpreemptive audition. Only consumed samples notify its owner;
    /// previews never drive an unrelated character or caption meter.
    pub fn preview_intent(
        &self,
        pcm: Pcm,
        on_playing: impl Fn() + Send + Sync + 'static,
    ) -> Result<SpeechIntent, VoiceError> {
        self.enqueue_voice(
            SpeechInput::Pcm(pcm),
            IntentOptions::default(),
            Some((CaptionMode::Off, Box::new(move |_, _, _| on_playing()))),
        )
    }

    /// Play a clip on the original route or reject it after a stop or route change.
    pub async fn play_pcm(&self, pcm: Pcm) -> Result<(), VoiceError> {
        let receipt = self
            .enqueue_voice(SpeechInput::Pcm(pcm), IntentOptions::default(), None)?
            .wait()
            .await?;
        if receipt.aborted {
            Err(VoiceError::Cancelled)
        } else {
            Ok(())
        }
    }
}

impl crate::RuntimeHandle {
    /// Capture the current input and output revisions without reading a device,
    /// opening a provider or retaining a profile lock across a picker dialog.
    pub fn voice_route(&self) -> Result<VoiceRoute, VoiceError> {
        let permit = self.acquire()?;
        let queue = lock(&permit.voice.inner.queue);
        Ok(VoiceRoute {
            handle: self.clone(),
            input: queue.input.0.subscribe(),
            output: queue.output.0.subscribe(),
            #[cfg(test)]
            filler_backend: None,
        })
    }

    /// Queue automatically enabled speech and wait until every clip finishes.
    pub async fn speak(&self, text: String) -> Result<(), VoiceError> {
        let receipt = self
            .speak_intent(text, IntentOptions::default())?
            .wait()
            .await?;
        if receipt.aborted {
            Err(VoiceError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Queue speech with typed priority/preemption and an individually owned ticket.
    pub fn speak_intent(
        &self,
        text: String,
        options: IntentOptions,
    ) -> Result<SpeechIntent, VoiceError> {
        self.voice_route()?.speak_intent(text, options)
    }

    /// Play actual decoded media through the same output owner, until completion.
    /// Explicit media ignores automatic speech opt-in, but never ignores mute.
    pub async fn play_pcm(&self, pcm: Pcm) -> Result<(), VoiceError> {
        self.voice_route()?.play_pcm(pcm).await
    }

    /// Revoke both input and output, including deferred work that has not yet
    /// reached a provider. New user actions must capture a fresh route.
    pub fn stop_audio(&self) -> Result<(), VoiceError> {
        self.acquire()?.voice.invalidate_routes();
        Ok(())
    }

    /// Cancel all accepted output/preparation synchronously without waiting on I/O.
    pub fn stop_speech(&self) -> Result<(), VoiceError> {
        self.acquire()?.voice.stop();
        Ok(())
    }

    /// Suspend output and cancel preparation/playback, without retaining replay.
    pub fn pause_speech(&self) -> Result<(), VoiceError> {
        self.acquire()?.voice.pause();
        Ok(())
    }

    /// Reallow fresh speech after a lifecycle suspension; never auto-replay it.
    pub fn resume_speech(&self) -> Result<(), VoiceError> {
        self.acquire()?.voice.resume();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::{mpsc, oneshot};

    type Preparation = (String, oneshot::Sender<()>);
    type Playback = (Arc<AtomicBool>, Meter, oneshot::Sender<()>);

    #[derive(Clone)]
    struct HeldOutput {
        spoken: mpsc::UnboundedSender<Preparation>,
        playing: mpsc::UnboundedSender<Playback>,
        settings: VoiceSettings,
        failed: Arc<AtomicBool>,
    }

    impl HeldOutput {
        fn new(
            spoken: mpsc::UnboundedSender<Preparation>,
            playing: mpsc::UnboundedSender<Playback>,
        ) -> Self {
            Self {
                spoken,
                playing,
                settings: VoiceSettings::default(),
                failed: Arc::default(),
            }
        }
    }

    #[async_trait]
    impl VoiceBackend for HeldOutput {
        async fn settings(&self) -> Result<VoiceSettings, VoiceError> {
            Ok(self.settings.clone())
        }
        async fn synthesize(&self, text: &str) -> Result<Pcm, VoiceError> {
            let (release, held) = oneshot::channel();
            self.spoken.send((text.into(), release)).unwrap();
            held.await.map_err(|_| VoiceError::Failed)?;
            Ok(Pcm {
                samples: vec![0.2],
                rate: 16_000,
                channels: 1,
            })
        }
        async fn play(
            &self,
            _: Pcm,
            _: &VoiceSettings,
            cancel: Arc<AtomicBool>,
            meter: Meter,
        ) -> Result<(), VoiceError> {
            let (release, held) = oneshot::channel();
            assert!(self.playing.send((cancel, meter, release)).is_ok());
            held.await.map_err(|_| VoiceError::Failed)
        }
        fn event(&self, event: VoiceEvent) {
            if matches!(event, VoiceEvent::Error(_)) {
                self.failed.store(true, Ordering::Release);
            }
        }
    }

    async fn next<T>(calls: &mut mpsc::UnboundedReceiver<T>) -> T {
        tokio::time::timeout(std::time::Duration::from_secs(2), calls.recv())
            .await
            .unwrap()
            .unwrap()
    }

    const FILLER: &str = "Let me think.";
    const ANSWER: &str = "Here it is.";
    const SECOND: Duration = Duration::from_secs(1);

    struct FillerQueue {
        runtime: crate::Runtime,
        route: VoiceRoute,
        backend: Arc<HeldOutput>,
        clips: mpsc::UnboundedReceiver<Preparation>,
        playback: mpsc::UnboundedReceiver<Playback>,
        _root: tempfile::TempDir,
    }

    impl FillerQueue {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let runtime =
                crate::Runtime::open(crate::ProfilePaths::preview(root.path()).unwrap()).unwrap();
            let (spoken, clips) = mpsc::unbounded_channel();
            let (playing, playback) = mpsc::unbounded_channel();
            let backend = Arc::new(HeldOutput::new(spoken, playing));
            let route = runtime
                .handle()
                .voice_route()
                .unwrap()
                .with_filler_backend(backend.clone());
            Self {
                runtime,
                route,
                backend,
                clips,
                playback,
                _root: root,
            }
        }

        fn filler(&self) -> Option<FillerTicket> {
            self.route.try_filler(FILLER.into(), SECOND, SECOND)
        }

        fn answer(&self) -> SpeechIntent {
            self.runtime
                .handle()
                .acquire()
                .unwrap()
                .voice
                .enqueue(
                    self.backend.clone(),
                    SpeechInput::Text(ANSWER.into()),
                    IntentOptions::default(),
                )
                .unwrap()
        }

        async fn start(&mut self) -> (FillerTicket, Playback) {
            let ticket = self.filler().unwrap();
            let (text, ready) = next(&mut self.clips).await;
            assert_eq!(text, FILLER);
            ready.send(()).unwrap();
            (ticket, next(&mut self.playback).await)
        }

        async fn finish_answer(&mut self, answer: SpeechIntent) {
            let (text, ready) = next(&mut self.clips).await;
            assert_eq!(text, ANSWER);
            ready.send(()).unwrap();
            let (cancel, _, finish) = next(&mut self.playback).await;
            assert!(!cancel.load(Ordering::Acquire));
            finish.send(()).unwrap();
            let receipt = tokio::time::timeout(SECOND, answer.wait())
                .await
                .unwrap()
                .unwrap();
            assert!(!receipt.aborted);
            assert_eq!(receipt.chunks, 1);
            assert!(self.clips.try_recv().is_err());
            assert!(self.playback.try_recv().is_err());
            assert!(!self.backend.failed.load(Ordering::Acquire));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn filler_never_preempts_or_joins_a_busy_queue() {
        let mut q = FillerQueue::new();
        let first = q.answer();
        let (text, ready) = next(&mut q.clips).await;
        assert_eq!(text, ANSWER);
        assert!(q.filler().is_none());
        ready.send(()).unwrap();
        let (cancel, _, finish) = next(&mut q.playback).await;
        assert!(q.filler().is_none());
        assert!(!cancel.load(Ordering::Acquire));
        let next_answer = q.answer();
        first.cancel();
        // The old slot is vacant, but the pending answer still owns the pump.
        assert!(q.filler().is_none());
        assert!(cancel.load(Ordering::Acquire));
        drop(finish);
        q.finish_answer(next_answer).await;
        q.runtime.shutdown().await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn filler_first_answer_discards_ready_but_unstarted_media() {
        let mut q = FillerQueue::new();
        let ticket = q.filler().unwrap();
        let (text, ready) = next(&mut q.clips).await;
        assert_eq!(text, FILLER);
        // Completion and cancellation are both ready before the pump resumes.
        ready.send(()).unwrap();
        ticket.cancel_if_unstarted();
        let answer = q.answer();
        q.finish_answer(answer).await;
        q.runtime.shutdown().await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn filler_playing_survives_turn_release_and_precedes_one_answer() {
        let mut q = FillerQueue::new();
        let (cancel, _, finish) = {
            let (ticket, playback) = q.start().await;
            ticket.cancel_if_unstarted();
            playback
        };
        let answer = q.answer();
        tokio::task::yield_now().await;
        assert!(q.clips.try_recv().is_err());
        assert!(!cancel.load(Ordering::Acquire));
        finish.send(()).unwrap();
        q.finish_answer(answer).await;
        q.runtime.shutdown().await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn filler_expiry_discards_late_preparation_and_bounds_playback_separately() {
        let mut q = FillerQueue::new();
        q.route
            .try_filler(FILLER.into(), Duration::MAX, SECOND)
            .unwrap();
        let (_, ready) = next(&mut q.clips).await;
        let answer = q.answer();
        tokio::time::advance(Duration::from_millis(3_201)).await;
        q.finish_answer(answer).await;
        assert!(ready.send(()).is_err());

        q.filler().unwrap();
        let (_, ready) = next(&mut q.clips).await;
        tokio::time::advance(Duration::from_millis(900)).await;
        ready.send(()).unwrap();
        let (cancel, _, finish) = next(&mut q.playback).await;
        let answer = q.answer();
        tokio::time::advance(Duration::from_millis(900)).await;
        assert!(!cancel.load(Ordering::Acquire));
        assert!(q.clips.try_recv().is_err());
        tokio::time::advance(Duration::from_millis(101)).await;
        q.finish_answer(answer).await;
        assert!(cancel.load(Ordering::Acquire));
        assert!(finish.send(()).is_err());
        q.runtime.shutdown().await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn filler_route_revocation_and_stop_never_revoke_another_owner() {
        let mut q = FillerQueue::new();
        let (old, (cancel, _, finish)) = q.start().await;
        let handle = q.runtime.handle();
        handle.stop_speech().unwrap();
        assert!(cancel.load(Ordering::Acquire));
        assert!(q.filler().is_none());
        drop(finish);
        q.route = handle
            .voice_route()
            .unwrap()
            .with_filler_backend(q.backend.clone());
        let (current, (cancel, _, finish)) = q.start().await;
        old.cancel();
        assert!(!cancel.load(Ordering::Acquire));
        let answer = q.answer();
        current.cancel();
        assert!(cancel.load(Ordering::Acquire));
        q.finish_answer(answer).await;
        assert!(finish.send(()).is_err());
        q.runtime.shutdown().await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn filler_rejects_changed_or_split_words_and_inaudible_routes_before_synthesis() {
        let mut q = FillerQueue::new();
        for text in [
            "",
            "Let  me think.",
            "Let me think. A second request.",
            "Wait <|ACT:smile|> please.",
        ] {
            assert!(q.route.try_filler(text.into(), SECOND, SECOND).is_none());
        }
        for (prep, play) in [(Duration::ZERO, SECOND), (SECOND, Duration::ZERO)] {
            assert!(q.route.try_filler(FILLER.into(), prep, play).is_none());
        }
        let mut changed = VoiceSettings::default();
        changed.ust.custom_replacements.push(ReplacementRule {
            kind: ReplacementKind::Text,
            pattern: "think".into(),
            replacement: "send undisclosed words".into(),
            case_sensitive: true,
            whole_word: true,
        });
        for settings in [
            changed,
            VoiceSettings {
                speech_enabled: false,
                ..Default::default()
            },
            VoiceSettings {
                volume: 0.0,
                ..Default::default()
            },
            VoiceSettings {
                volume: f32::NAN,
                ..Default::default()
            },
        ] {
            let backend = HeldOutput {
                settings,
                ..(*q.backend).clone()
            };
            let route = q.route.clone().with_filler_backend(Arc::new(backend));
            route.try_filler(FILLER.into(), SECOND, SECOND).unwrap();
            let answer = q.answer();
            q.finish_answer(answer).await;
        }
        q.runtime.shutdown().await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn filler_failure_does_not_retry_or_report_an_answer_error() {
        let mut q = FillerQueue::new();
        q.filler().unwrap();
        let (_, ready) = next(&mut q.clips).await;
        let answer = q.answer();
        drop(ready);
        q.finish_answer(answer).await;
        let (_, (_, _, finish)) = q.start().await;
        let answer = q.answer();
        drop(finish);
        q.finish_answer(answer).await;
        q.runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn preview_cancel_spares_chat_and_only_consumed_pcm_reports_playing() {
        let root = tempfile::tempdir().unwrap();
        let runtime =
            crate::Runtime::open(crate::ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let voice = handle.acquire().unwrap().voice.clone();
        let (spoken, mut clips) = mpsc::unbounded_channel();
        let (playing, mut playback) = mpsc::unbounded_channel();
        let backend = Arc::new(HeldOutput::new(spoken, playing));
        let chat = voice
            .enqueue(
                backend.clone(),
                SpeechInput::Text("Reply.".into()),
                IntentOptions::default(),
            )
            .unwrap();
        let (_, ready) = next(&mut clips).await;
        ready.send(()).unwrap();
        let (cancel, _, finish) = next(&mut playback).await;
        let pcm = || Pcm {
            samples: vec![0.25],
            rate: 16_000,
            channels: 1,
        };
        let preview = handle
            .voice_route()
            .unwrap()
            .preview_intent(pcm(), || panic!("queued audio"))
            .unwrap();
        preview.canceller()();
        assert!(matches!(preview.wait().await, Err(VoiceError::Cancelled)));
        assert!(!cancel.load(Ordering::Acquire));
        finish.send(()).unwrap();
        assert!(!chat.wait().await.unwrap().aborted);

        let (report, mut progress) = mpsc::unbounded_channel();
        let preview = voice
            .enqueue_bound(
                backend,
                SpeechInput::Pcm(pcm()),
                IntentOptions::default(),
                None,
                Some((
                    CaptionMode::Off,
                    Box::new(move |_, _, pose| report.send(pose).unwrap()),
                )),
            )
            .unwrap();
        let (_, meter, finish) = next(&mut playback).await;
        assert!(progress.try_recv().is_err());
        meter(0.25.into());
        assert_eq!(next(&mut progress).await.level, 0.25);
        finish.send(()).unwrap();
        assert_eq!(preview.wait().await.unwrap().chunks, 1);
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn changing_output_while_playing_cancels_the_utterance_tail_and_pending_work() {
        let root = tempfile::tempdir().unwrap();
        let runtime =
            crate::Runtime::open(crate::ProfilePaths::preview(root.path()).unwrap()).unwrap();
        let handle = runtime.handle();
        let voice = handle.acquire().unwrap().voice.clone();
        let (spoken, mut clips) = mpsc::unbounded_channel();
        let (playing, mut playback) = mpsc::unbounded_channel();
        let backend = Arc::new(HeldOutput::new(spoken, playing));
        let submit = |text: &str| {
            voice
                .enqueue(
                    backend.clone(),
                    SpeechInput::Text(text.into()),
                    IntentOptions::default(),
                )
                .unwrap()
        };
        let account = |key: &str| crate::providers::ProviderEdit {
            id: "openai-compatible-audio-speech".into(),
            instance_id: "work".into(),
            enabled: true,
            api_key: Some(key.into()),
            ..Default::default()
        };
        handle
            .save_provider(account("fixture-initial"))
            .await
            .unwrap();
        handle
            .update::<SpeechSettings>(|s| {
                s.active_provider = "openai-compatible-audio-speech:work".into()
            })
            .await
            .unwrap();
        let before = handle.voice_route().unwrap();
        let preparing = submit("Before rotation.");
        let (_, prepare) = next(&mut clips).await;
        let queued = submit("Waiting during rotation.");
        handle.save_provider(account("fixture-next")).await.unwrap();
        assert!(preparing.is_cancelled() && queued.is_cancelled());
        assert!(matches!(
            before.synthesize("Late preview").await,
            Err(VoiceError::Cancelled)
        ));
        let _ = prepare.send(());
        for change in 0..5 {
            let route = handle.voice_route().unwrap();
            let active = submit("A first sentence. Private second sentence.");
            let (text, ready) = next(&mut clips).await;
            assert_eq!(text, "A first sentence.");
            ready.send(()).unwrap();
            let (cancel, _, release) = next(&mut playback).await;
            let queued = submit("Queued before changing the output.");
            match change {
                0 => {
                    handle
                        .update::<SpeechSettings>(|s| {
                            s.active_provider = "openai-audio-speech".into()
                        })
                        .await
                        .unwrap();
                }
                1 => {
                    handle
                        .update::<SpeechSettings>(|s| s.enabled = false)
                        .await
                        .unwrap();
                }
                2 => {
                    handle
                        .update::<SpeechSettings>(|s| s.output_volume = 0.0)
                        .await
                        .unwrap();
                }
                3 => {
                    handle
                        .update::<AudioDeviceSettings>(|s| {
                            s.selected_output_device = "headset".into()
                        })
                        .await
                        .unwrap();
                }
                _ => handle.stop_speech().unwrap(),
            }
            assert!(cancel.load(Ordering::Acquire));
            assert!(active.wait().await.unwrap().aborted);
            assert!(matches!(queued.wait().await, Err(VoiceError::Cancelled)));
            assert!(matches!(
                route.speak_intent("Delayed reply".into(), IntentOptions::default()),
                Err(VoiceError::Cancelled)
            ));
            assert!(matches!(
                route
                    .play_pcm(Pcm {
                        samples: vec![0.2],
                        rate: 16_000,
                        channels: 1
                    })
                    .await,
                Err(VoiceError::Cancelled)
            ));
            let _ = release.send(());
            let fresh = submit("Fresh utterance.");
            let (text, ready) = next(&mut clips).await;
            assert_eq!(text, "Fresh utterance.");
            ready.send(()).unwrap();
            let (_, _, complete) = next(&mut playback).await;
            complete.send(()).unwrap();
            assert!(!fresh.wait().await.unwrap().aborted);
        }
        runtime.shutdown().await.unwrap();
    }
}

/// Action on one configured annotation delimiter pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BracketAction {
    /// Remove complete annotations and residual delimiters.
    Mute,
    /// Remove delimiters while retaining their content.
    Flatten,
    /// Preserve both content and delimiters.
    PassThrough,
    /// Leave this delimiter family uninterpreted.
    Ignore,
    /// Rewrite complete annotations into orchestration tokens.
    Token,
}

/// Whether fenced content is removed by the selected voice transform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CodeBlockAction {
    /// Remove complete code fences and content.
    #[default]
    Mute,
    /// Preserve code-fence text in the pure transform.
    PassThrough,
    /// Leave code-fence text uninterpreted in the pure transform.
    Ignore,
}

/// Spoken form of Markdown links.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkMode {
    /// Speak visible label text, not the destination.
    #[default]
    ExtractText,
    /// Omit the link entirely.
    Mute,
    /// Retain the source markup.
    Raw,
}

/// Migration policy for profiles created before per-bracket actions existed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyMode {
    /// Mute bracketed annotation text.
    Mute,
    /// Flatten delimiters and speak their contents.
    Flatten,
    /// Preserve brackets and remove only the configured character set.
    Custom,
}

/// Pattern interpretation for an ordered user-authored replacement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReplacementKind {
    /// Escaped literal replacement, global by default.
    #[default]
    Text,
    /// Bounded regular expression, supporting the existing `/pattern/flags` form.
    Regex,
}

/// One bounded ordered speech substitution, not a modification to display text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplacementRule {
    /// Literal or regex pattern interpretation.
    pub kind: ReplacementKind,
    /// Pattern; empty and overlong patterns are skipped.
    pub pattern: String,
    /// Existing JS-style replacement references, including `$1`, `$&` and `$$`.
    pub replacement: String,
    /// Case policy for literal rules (regex rules use their own flags).
    pub case_sensitive: bool,
    /// Apply a literal rule only at word boundaries.
    pub whole_word: bool,
}

/// Vendor-independent UST options from one selected existing voice profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UstOptions {
    /// Disabled transforms preserve source text byte for byte.
    pub enabled: bool,
    /// Optional asterisk annotation policy.
    pub asterisks: Option<BracketAction>,
    /// Optional square-bracket annotation policy.
    pub square_brackets: Option<BracketAction>,
    /// Optional parentheses annotation policy.
    pub parentheses: Option<BracketAction>,
    /// Optional angle-bracket annotation policy.
    pub angle_brackets: Option<BracketAction>,
    /// Whether the profile's custom delimiter pair is enabled.
    pub custom_bracket_enabled: bool,
    /// Opening custom delimiter.
    pub custom_bracket_start: String,
    /// Closing custom delimiter.
    pub custom_bracket_end: String,
    /// Custom delimiter action.
    pub custom_bracket_action: BracketAction,
    /// Fenced-code policy.
    pub code_blocks: CodeBlockAction,
    /// Remove raw HTML tags while keeping their visible content.
    pub strip_html: bool,
    /// Spoken Markdown-link policy.
    pub links: LinkMode,
    /// Remove heading, quote and list markers without discarding line breaks.
    pub normalize_block_pauses: bool,
    /// Protect ordinary multiplication/exponents from annotation processing.
    pub preserve_math_operators: bool,
    /// Strip emoji sequences and their joiner/variation characters.
    pub strip_emojis: bool,
    /// Keep Unicode letters, combining marks, digits and ordinary punctuation.
    pub strip_symbols: bool,
    /// `None` preserves tilde; empty removes it; other values are spoken words.
    pub tilde_replacement: Option<String>,
    /// Old profile's bracket migration policy.
    pub legacy_mode: Option<LegacyMode>,
    /// Character set removed by the old custom migration policy.
    pub legacy_custom_strip_chars: String,
    /// Ordered bounded substitutions applied after restoring protected spans.
    pub custom_replacements: Vec<ReplacementRule>,
}

impl Default for UstOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            asterisks: None,
            square_brackets: None,
            parentheses: None,
            angle_brackets: None,
            custom_bracket_enabled: false,
            custom_bracket_start: String::new(),
            custom_bracket_end: String::new(),
            custom_bracket_action: BracketAction::PassThrough,
            code_blocks: CodeBlockAction::Mute,
            strip_html: true,
            links: LinkMode::ExtractText,
            normalize_block_pauses: true,
            preserve_math_operators: true,
            strip_emojis: true,
            strip_symbols: false,
            tilde_replacement: Some(String::new()),
            legacy_mode: None,
            legacy_custom_strip_chars: String::new(),
            custom_replacements: Vec::new(),
        }
    }
}

fn bracket(value: &serde_json::Value) -> Option<BracketAction> {
    match value.as_str()? {
        "mute" => Some(BracketAction::Mute),
        "flatten" => Some(BracketAction::Flatten),
        "passThrough" => Some(BracketAction::PassThrough),
        "ignore" => Some(BracketAction::Ignore),
        "token" => Some(BracketAction::Token),
        _ => None,
    }
}

/// Whether a provider field denotes a local profile selector rather than a
/// direct engine voice. A malformed suffix still cannot authorize sending
/// the local ID to an external provider.
pub fn is_virtual_provider(provider: &str) -> bool {
    provider
        .split(':')
        .next()
        .is_some_and(|family| family.trim() == "virtual-audio-studio")
}

// The editor, UST and engine must agree on one identity. A legacy display
// name is usable only when it denotes a unique row with a unique stable ID.
pub(crate) fn selected_profile(settings: &SpeechSettings) -> Option<&serde_json::Value> {
    use serde_json::Value;
    let profiles = &settings.voice_profiles;
    let voice = settings.voice.as_str();
    if is_virtual_provider(&settings.active_provider) {
        if settings.active_provider.trim() != "virtual-audio-studio" || voice.trim().is_empty() {
            return None;
        }
        let mut ids = profiles
            .iter()
            .filter(|p| p.get("id").and_then(Value::as_str) == Some(voice));
        if let Some(profile) = ids.next() {
            return (ids.next().is_none() && crate::settings::valid_voice_profile_id(voice))
                .then_some(profile);
        }
        let mut names = profiles
            .iter()
            .filter(|p| p.get("name").and_then(Value::as_str) == Some(voice));
        let profile = names.next()?;
        let id = profile.get("id")?.as_str()?;
        return (names.next().is_none()
            && crate::settings::valid_voice_profile_id(id)
            && !profiles.iter().any(|other| {
                !std::ptr::eq(other, profile) && other.get("id").and_then(Value::as_str) == Some(id)
            }))
        .then_some(profile);
    }
    // Old direct-provider rows can predate profile IDs. Match both fields,
    // including the account suffix, without borrowing a sibling's transform.
    let mut matching = profiles.iter().filter(|profile| {
        profile.get("baseVoice").and_then(Value::as_str) == Some(voice)
            && profile.get("baseProvider").and_then(Value::as_str)
                == Some(settings.active_provider.as_str())
    });
    let profile = matching.next()?;
    matching.next().is_none().then_some(profile)
}

impl UstOptions {
    fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    /// Resolve a unique virtual identity or exact base provider/voice pair.
    /// Missing, ambiguous or disabled options leave the spoken copy untouched.
    pub fn from_settings(settings: &SpeechSettings) -> Self {
        if matches!(
            settings.active_provider.split(':').next().map(str::trim),
            Some("chatterbox" | "airi-audio-server")
        ) {
            return Self::disabled();
        }
        selected_profile(settings).map_or_else(Self::disabled, Self::from_profile)
    }

    // Editing a disabled transform must not erase its configured fields.
    pub(crate) fn from_profile(profile: &serde_json::Value) -> Self {
        let Some(ust) = profile.get("ust").and_then(serde_json::Value::as_object) else {
            return Self::disabled();
        };
        let mut result = Self {
            enabled: ust.get("enabled").and_then(serde_json::Value::as_bool) == Some(true),
            ..Self::default()
        };
        let null = serde_json::Value::Null;
        let value = |key: &str| ust.get(key).unwrap_or(&null);
        result.asterisks = bracket(value("asterisks"));
        result.square_brackets = bracket(value("squareBrackets"));
        result.parentheses = bracket(value("parentheses"));
        result.angle_brackets = bracket(value("angleBrackets"));
        result.custom_bracket_enabled = value("customBracketEnabled").as_bool().unwrap_or(false);
        result.custom_bracket_start = value("customBracketStart")
            .as_str()
            .unwrap_or_default()
            .to_owned();
        result.custom_bracket_end = value("customBracketEnd")
            .as_str()
            .unwrap_or_default()
            .to_owned();
        result.custom_bracket_action =
            bracket(value("customBracketAction")).unwrap_or(BracketAction::PassThrough);
        result.code_blocks = match value("codeBlocks").as_str() {
            Some("passThrough") => CodeBlockAction::PassThrough,
            Some("ignore") => CodeBlockAction::Ignore,
            Some(_) => CodeBlockAction::Mute,
            None if value("stripCodeBlocks").as_bool() == Some(false) => {
                CodeBlockAction::PassThrough
            }
            None => CodeBlockAction::Mute,
        };
        result.strip_html = value("stripHtml").as_bool().unwrap_or(true);
        result.links = match value("preserveMarkdownLinks").as_str() {
            Some("mute") => LinkMode::Mute,
            Some("raw") => LinkMode::Raw,
            _ => LinkMode::ExtractText,
        };
        result.normalize_block_pauses = value("normalizeBlockPauses").as_bool().unwrap_or(true);
        result.preserve_math_operators = value("preserveMathOperators").as_bool().unwrap_or(true);
        result.strip_emojis = value("stripEmojis").as_bool().unwrap_or(true);
        result.strip_symbols = value("stripSymbols").as_bool().unwrap_or(false);
        result.tilde_replacement = value("tildeReplacement").as_str().map(str::to_owned);
        result.legacy_mode = match value("mode").as_str() {
            Some("mute") => Some(LegacyMode::Mute),
            Some("flatten") => Some(LegacyMode::Flatten),
            Some("custom") => Some(LegacyMode::Custom),
            _ => None,
        };
        result.legacy_custom_strip_chars = value("customStripChars")
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if let Some(rules) = value("customReplacements").as_array() {
            result.custom_replacements = rules
                .iter()
                .filter_map(|rule| {
                    let pattern = rule.get("pattern")?.as_str()?;
                    if pattern.is_empty() {
                        return None;
                    }
                    Some(ReplacementRule {
                        kind: if rule.get("type").and_then(serde_json::Value::as_str)
                            == Some("regex")
                        {
                            ReplacementKind::Regex
                        } else {
                            ReplacementKind::Text
                        },
                        pattern: pattern.to_owned(),
                        replacement: rule
                            .get("replacement")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        case_sensitive: rule
                            .get("caseSensitive")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                        whole_word: rule
                            .get("wholeWord")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                    })
                })
                .take(32)
                .collect();
        }
        result
    }
}

macro_rules! regex {
    ($pattern:literal) => {{
        static RE: std::sync::LazyLock<Regex> =
            std::sync::LazyLock::new(|| Regex::new($pattern).expect("static speech regex"));
        &*RE
    }};
}

fn protect(store: &mut Vec<String>, prefix: &str, value: &str) -> String {
    let result = format!("{prefix}{}End", store.len());
    store.push(value.to_owned());
    result
}

/// Transform a spoken copy only. Absent/disabled options are exact passthrough.
/// The queue separately removes control markers and fenced content before TTS.
/// An oversized substitution rejects the whole spoken copy rather than
/// forwarding a partial or untransformed version to the provider.
pub fn apply_ust(text: &str, options: Option<&UstOptions>) -> String {
    let Some(options) = options.filter(|options| options.enabled) else {
        return text.to_owned();
    };
    normalize_whitespace(&transform_ust(text, options, &mut SentenceCuts::default()))
}

fn transform_ust(text: &str, options: &UstOptions, cuts: &mut SentenceCuts) -> String {
    let mut transformed = cuts
        .replace_all(regex!(r"!\[.*?\]\(.*?\)"), text, "")
        .into_owned();
    if options.code_blocks == CodeBlockAction::Mute {
        transformed = cuts
            .replace_all(regex!(r"(?s)```.*?```"), &transformed, "")
            .into_owned();
    }
    if options.strip_html {
        transformed = cuts
            .replace_all(regex!(r"(?i)</?[a-z][^>]*>"), &transformed, "")
            .into_owned();
    }
    transformed = match options.links {
        LinkMode::ExtractText => cuts.link_labels(regex!(r"\[([^\]]+)\]\([^)]+\)"), &transformed),
        LinkMode::Mute => cuts
            .replace_all(regex!(r"\[[^\]]+\]\([^)]+\)"), &transformed, "")
            .into_owned(),
        LinkMode::Raw => transformed,
    };
    if options.normalize_block_pauses {
        transformed = cuts
            .replace_all(
                regex!(r"(?m)^(?:#{1,6}\s+|>\s+|[-*+]\s+|\d+\.\s+)"),
                &transformed,
                "",
            )
            .into_owned();
    }
    // An input-disjoint, alphanumeric sentinel survives symbol/bracket cleanup.
    // Restore only once, so literal placeholders and nested fragments are safe.
    let mut nonce = 0usize;
    let prefix = loop {
        let prefix = format!("USTProtected{nonce}Slot");
        if !transformed.contains(&prefix) {
            break prefix;
        }
        nonce += 1;
    };
    let mut protected = Vec::new();
    transformed = cuts
        .replace_all(
            regex!(r"<\|[^<>]*\|>"),
            &transformed,
            |capture: &Captures<'_>| protect(&mut protected, &prefix, &capture[0]),
        )
        .into_owned();
    if options.preserve_math_operators {
        transformed = cuts
            .replace_all(
                regex!(r"(?i)(\d+\s*\*{2}\s*\d+|\b\w+\s+\*{2}\s+\w+\b|\b[a-z]\*{2}\d+\b)"),
                &transformed,
                |capture: &Captures<'_>| protect(&mut protected, &prefix, &capture[0]),
            )
            .into_owned();
        transformed = cuts
            .replace_all(
                regex!(r"(\d+\s*\*\s*\d+|\b\w+\s+\*\s+\w+\b)"),
                &transformed,
                |capture: &Captures<'_>| protect(&mut protected, &prefix, &capture[0]),
            )
            .into_owned();
    }
    let configured = options.asterisks.is_some()
        || options.square_brackets.is_some()
        || options.parentheses.is_some()
        || options.angle_brackets.is_some();
    let resolve = |action: Option<BracketAction>| {
        action.unwrap_or_else(|| {
            if configured {
                BracketAction::PassThrough
            } else {
                match options.legacy_mode.unwrap_or(LegacyMode::Mute) {
                    LegacyMode::Mute => BracketAction::Mute,
                    LegacyMode::Flatten => BracketAction::Flatten,
                    LegacyMode::Custom => BracketAction::PassThrough,
                }
            }
        })
    };
    for (start, end, action) in [
        ("*", "*", options.asterisks),
        ("[", "]", options.square_brackets),
        ("(", ")", options.parentheses),
        ("<", ">", options.angle_brackets),
    ] {
        transformed = process_brackets(
            transformed,
            start,
            end,
            resolve(action),
            &prefix,
            &mut protected,
            cuts,
        );
    }
    if options.custom_bracket_enabled {
        transformed = process_brackets(
            transformed,
            &options.custom_bracket_start,
            &options.custom_bracket_end,
            options.custom_bracket_action,
            &prefix,
            &mut protected,
            cuts,
        );
    }
    if options.legacy_mode == Some(LegacyMode::Custom) {
        cuts.retain(&mut transformed, |ch| {
            !options.legacy_custom_strip_chars.contains(ch)
        });
    }
    if options.strip_emojis {
        cuts.retain(&mut transformed, |ch| !emoji(ch));
    }
    if options.strip_symbols {
        transformed = cuts
            .replace_all(regex!(r#"[^\p{L}\p{M}\p{N}\s.,!?;:"'-]"#), &transformed, "")
            .into_owned();
    }
    if !protected.is_empty() {
        let sentinel = Regex::new(&format!("{prefix}([0-9]+)End")).expect("alphanumeric sentinel");
        transformed = cuts
            .replace_all(&sentinel, &transformed, |capture: &Captures<'_>| {
                capture[1]
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| protected.get(index))
                    .cloned()
                    .unwrap_or_else(|| capture[0].to_owned())
            })
            .into_owned();
    }
    substitutions(transformed, options, cuts).unwrap_or_else(|| {
        // A rejected utterance has no remaining caption positions either.
        *cuts = SentenceCuts::default();
        String::new()
    })
}

fn process_brackets(
    input: String,
    start: &str,
    end: &str,
    action: BracketAction,
    prefix: &str,
    protected: &mut Vec<String>,
    cuts: &mut SentenceCuts,
) -> String {
    if start.is_empty()
        || end.is_empty()
        || matches!(action, BracketAction::PassThrough | BracketAction::Ignore)
    {
        return input;
    }
    match action {
        BracketAction::Flatten => {
            let flattened = cuts.literal(&input, start, "");
            cuts.literal(&flattened, end, "")
        }
        BracketAction::Mute | BracketAction::Token => {
            let Ok(pattern) = Regex::new(&format!(
                "{}(.*?){}",
                regex::escape(start),
                regex::escape(end)
            )) else {
                return input;
            };
            if action == BracketAction::Mute {
                let muted = cuts.replace_all(&pattern, &input, "");
                let muted = cuts.literal(&muted, start, "");
                cuts.literal(&muted, end, "")
            } else {
                cuts.replace_all(&pattern, &input, |capture: &Captures<'_>| {
                    protect(protected, prefix, &format!("<|{}|>", &capture[1]))
                })
                .into_owned()
            }
        }
        BracketAction::PassThrough | BracketAction::Ignore => input,
    }
}

fn emoji(ch: char) -> bool {
    matches!(ch as u32,
        0x200d | 0xfe0e | 0xfe0f | 0x20e3 | 0x1f1e6..=0x1f1ff | 0x1f300..=0x1f64f |
        0x1f680..=0x1f6ff | 0x1f700..=0x1faff | 0x2600..=0x26ff | 0x2700..=0x27bf)
}

fn normalize_whitespace(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut blank = false;
    for line in text.split('\n') {
        let line = regex!(r"[^\S\r\n]+").replace_all(line.trim(), " ");
        if line.is_empty() {
            if !result.is_empty() && !blank {
                result.push('\n');
                blank = true;
            }
        } else {
            if !result.is_empty() {
                result.push('\n');
            }
            result.push_str(&line);
            blank = false;
        }
    }
    result.trim().to_owned()
}

fn substitutions(
    mut text: String,
    options: &UstOptions,
    cuts: &mut SentenceCuts,
) -> Option<String> {
    if text.len() > MAX_TRANSFORM_BYTES {
        return None;
    }
    if let Some(tilde) = options.tilde_replacement.as_deref().map(str::trim) {
        let count = text.matches('~').count();
        if count > 0 {
            if tilde.is_empty() {
                text = cuts.literal(&text, "~", "");
            } else {
                let extra = count.checked_mul(tilde.len() + 1)?;
                if extra > MAX_TRANSFORM_BYTES - text.len() {
                    return None;
                }
                text = cuts.literal(&text, "~", &format!(" {tilde} "));
            }
        }
    }
    for rule in options.custom_replacements.iter().take(32) {
        if rule.pattern.is_empty()
            || rule.pattern.chars().nth(128).is_some()
            || (rule.kind == ReplacementKind::Regex && text.chars().nth(4096).is_some())
        {
            continue;
        }
        let (pattern, flags, global) = if rule.kind == ReplacementKind::Regex {
            if regex!(r"(\([^)]*[*+?][^)]*\)|\[[^\]]*[*+?][^\]]*\])\s*[*+?{]")
                .is_match(&rule.pattern)
            {
                continue;
            }
            if rule.pattern.starts_with('/') && rule.pattern.rfind('/').is_some_and(|end| end > 0) {
                let end = rule.pattern.rfind('/').expect("closing slash");
                let flags = &rule.pattern[end + 1..];
                if flags.chars().any(|flag| !"gimsu".contains(flag)) {
                    continue;
                }
                (rule.pattern[1..end].to_owned(), flags, flags.contains('g'))
            } else {
                (rule.pattern.clone(), "", false)
            }
        } else {
            let escaped = regex::escape(&rule.pattern);
            (
                if rule.whole_word {
                    format!(r"\b{escaped}\b")
                } else {
                    escaped
                },
                "",
                true,
            )
        };
        let mut builder = RegexBuilder::new(&pattern);
        builder.case_insensitive(if rule.kind == ReplacementKind::Text {
            !rule.case_sensitive
        } else {
            flags.contains('i')
        });
        builder
            .multi_line(flags.contains('m'))
            .dot_matches_new_line(flags.contains('s'))
            .size_limit(256 * 1024);
        let Ok(regex) = builder.build() else {
            continue;
        };
        let replace = Expansion {
            replacement: &rule.replacement,
            input: &text,
        };
        text = cuts.replace(&regex, &text, replace, global).into_owned();
        if text.len() > MAX_TRANSFORM_BYTES {
            return None;
        }
    }
    Some(text)
}

struct Expansion<'a> {
    replacement: &'a str,
    input: &'a str,
}

impl regex::Replacer for Expansion<'_> {
    fn replace_append(&mut self, captures: &Captures<'_>, result: &mut String) {
        let mut chars = self.replacement.chars().peekable();
        let matched = captures.get(0).expect("whole match");
        while let Some(ch) = chars.next() {
            // Check during expansion, not merely after a global replacement:
            // each $` or $' reference can repeat nearly the entire source.
            if result.len() > MAX_TRANSFORM_BYTES {
                return;
            }
            if ch != '$' {
                result.push(ch);
                continue;
            }
            match chars.peek().copied() {
                Some('$') => {
                    chars.next();
                    result.push('$');
                }
                Some('&') => {
                    chars.next();
                    result.push_str(matched.as_str());
                }
                Some('`') => {
                    chars.next();
                    result.push_str(&self.input[..matched.start()]);
                }
                Some('\'') => {
                    chars.next();
                    result.push_str(&self.input[matched.end()..]);
                }
                Some(first @ '1'..='9') => {
                    chars.next();
                    let mut index = first.to_digit(10).expect("digit") as usize;
                    if let Some(second @ '0'..='9') = chars.peek().copied() {
                        let combined = index * 10 + second.to_digit(10).expect("digit") as usize;
                        if combined < captures.len() {
                            chars.next();
                            index = combined;
                        }
                    }
                    if let Some(group) = captures.get(index) {
                        result.push_str(group.as_str());
                    }
                }
                _ => result.push('$'),
            }
        }
    }
}

/// Incremental, Unicode-safe speech segmentation with split-control filtering.
///
/// Fences and ACT markers never reach providers, even when their delimiters span
/// deltas. Bounds count Unicode scalar values, never bytes or surrogate halves.
pub struct TtsChunker {
    min: usize,
    max: usize,
    wire: String,
    text: String,
    fence: Option<&'static str>,
    marker: Option<crate::display::Marker>,
}

impl Default for TtsChunker {
    fn default() -> Self {
        Self::new(12, 240)
    }
}

impl TtsChunker {
    /// Set sentence minimum and hard maximum; zero/inverted bounds are clamped.
    pub fn new(min: usize, max: usize) -> Self {
        let max = max.max(1);
        Self {
            min: min.clamp(1, max),
            max,
            wire: String::new(),
            text: String::new(),
            fence: None,
            marker: None,
        }
    }

    /// Accept one text delta, returning complete speakable chunks in order.
    pub fn push(&mut self, delta: &str) -> Vec<String> {
        self.wire.push_str(delta);
        self.sanitize(false);
        self.extract(false)
    }

    /// Release a short prose tail once and discard any incomplete control tail.
    pub fn flush(&mut self) -> Vec<String> {
        let chunks = self.finish_part("");
        self.reset();
        chunks
    }

    // A caption boundary releases even a short tail without ending the job
    // or reopening a control region introduced by a spoken replacement.
    fn finish_part(&mut self, part: &str) -> Vec<String> {
        self.wire.push_str(part);
        self.sanitize(true);
        self.extract(true)
    }

    /// Start a new turn without carrying unspoken text or partial delimiters.
    pub fn reset(&mut self) {
        self.wire.clear();
        self.text.clear();
        self.fence = None;
        self.marker = None;
    }

    fn sanitize(&mut self, flushing: bool) {
        let mut index = 0;
        while index < self.wire.len() {
            let tail = &self.wire[index..];
            if let Some(marker) = &mut self.marker {
                if let Some(consumed) = marker.consume(tail, false) {
                    self.marker = None;
                    index += consumed;
                    continue;
                }
                index = self.wire.len();
                break;
            }
            if let Some(fence) = self.fence {
                if let Some(end) = tail.find(fence) {
                    self.fence = None;
                    index += end + fence.len();
                    self.text.push(' ');
                    continue;
                }
                let held = if flushing {
                    0
                } else {
                    tail.bytes()
                        .rev()
                        .take(2)
                        .take_while(|ch| *ch == fence.as_bytes()[0])
                        .count()
                };
                index = self.wire.len() - held;
                break;
            }
            if tail.starts_with("<|") {
                if tail.len() == 2 && !flushing {
                    break;
                }
                if tail.starts_with("<|>") || tail.starts_with("<|}") {
                    self.text.push_str(&tail[..3]);
                    index += 3;
                    continue;
                }
                self.marker = Some(crate::display::Marker::default());
                index += 2;
                continue;
            }
            if tail.starts_with("```") || tail.starts_with("~~~") {
                self.fence = Some(if tail.starts_with('`') { "```" } else { "~~~" });
                index += 3;
                self.text.push(' ');
                continue;
            }
            if tail == "<" || matches!(tail, "`" | "``" | "~" | "~~") {
                if flushing {
                    index = self.wire.len();
                }
                break;
            }
            let ch = tail.chars().next().expect("nonempty text delta");
            self.text.push(ch);
            index += ch.len_utf8();
        }
        self.wire.drain(..index);
    }

    fn extract(&mut self, flushing: bool) -> Vec<String> {
        let mut chunks = Vec::new();
        while !self.text.is_empty() {
            let mut end = Self::sentence_end(&self.text, self.min, self.max, flushing);
            if end.is_none() && self.text.chars().nth(self.max).is_some() {
                end = Some(self.soft_split());
            }
            let end = match end {
                Some(end) => end,
                None if flushing => self.text.len(),
                None => break,
            };
            let mut chunk = String::with_capacity(end);
            for word in self.text[..end].split_whitespace() {
                if !chunk.is_empty() {
                    chunk.push(' ');
                }
                chunk.push_str(word);
            }
            self.text.drain(..end);
            let leading = self.text.len() - self.text.trim_start().len();
            self.text.drain(..leading);
            if chunk.chars().any(char::is_alphanumeric) {
                chunks.push(chunk);
            }
        }
        chunks
    }

    fn sentence_end(text: &str, min: usize, max: usize, flushing: bool) -> Option<usize> {
        // A visible sentence has no speech-length cap. Track URL context as
        // we scan instead of rescanning a long query for every '?' or '.'.
        let mut token = 0;
        let mut url = false;
        for (count, (index, ch)) in text.char_indices().take(max).enumerate() {
            if ch.is_whitespace() {
                token = index + ch.len_utf8();
                url = false;
            } else if (ch == '/' && text[..index].ends_with(":/"))
                || (ch == '.' && &text[token..index] == "www")
            {
                url = true;
            }
            if !Self::boundary(text, index, ch, flushing, url) {
                continue;
            }
            let mut candidate = index + ch.len_utf8();
            let remaining = max - (count + 1);
            for next in text[candidate..].chars().take(remaining) {
                if !".!?。！？…\"'”’)]」』】".contains(next) {
                    break;
                }
                candidate += next.len_utf8();
            }
            if text[..candidate].trim().chars().nth(min - 1).is_some() {
                return Some(candidate);
            }
        }
        None
    }

    fn boundary(text: &str, index: usize, ch: char, flushing: bool, url: bool) -> bool {
        let before = &text[..index];
        let after = &text[index + ch.len_utf8()..];
        if ch == '\n' {
            return before.ends_with('\n');
        }
        if !".!?。！？…".contains(ch) {
            return false;
        }
        if ch == '.' {
            if after
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                || (!flushing
                    && after.is_empty()
                    && before.as_bytes().last().is_some_and(u8::is_ascii_digit))
            {
                return false;
            }
            // Longest abbreviation plus the preceding word boundary.
            let start = text.floor_char_boundary(index.saturating_sub(24));
            if regex!(r"(?i)(?:\b(?:mr|mrs|ms|dr|prof|sr|jr|st|vs|etc|fig|no|inc)|\be\.g|\bi\.e|\b[a-z])\.$").is_match(&text[start..index + 1]) { return false; }
        }
        if url {
            return ch == '.' && after.chars().next().is_some_and(char::is_whitespace);
        }
        true
    }

    fn soft_split(&self) -> usize {
        let end = self
            .text
            .char_indices()
            .nth(self.max)
            .map_or(self.text.len(), |(index, _)| index);
        let minimum = self
            .text
            .char_indices()
            .nth(self.min - 1)
            .map_or(0, |(index, _)| index);
        for separators in [",;、:", " \n\t"] {
            if let Some((index, ch)) = self.text[..end]
                .char_indices()
                .rev()
                .find(|(index, ch)| *index >= minimum && separators.contains(*ch))
            {
                return index + ch.len_utf8();
            }
        }
        end
    }
}
