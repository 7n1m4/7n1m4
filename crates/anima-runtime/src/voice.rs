// SPDX-License-Identifier: MIT

//! The profile's single speech/output owner, typed media and speech transforms.
//!
//! Synthesis never implies successful playback. Every accepted intent settles
//! once, cancellation invalidates its meter before returning, and device output
//! is reached only through this queue. Construction does not inspect hardware.

use anima_core::settings::{AudioDeviceSettings, HearingSettings, SettingsSection, SpeechSettings};
use async_trait::async_trait;
use regex::{Captures, Regex, RegexBuilder};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Instant;
use tokio::sync::{watch, Notify, OnceCell};

/// Maximum interleaved samples accepted in one decoded clip (64 MiB).
pub const MAX_PCM_SAMPLES: usize = 16_777_216;
const MAX_PENDING: usize = 128;
const MAX_TEXT_CHARS: usize = 65_536;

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

/// Invalidations for the current output only; `Stopped` also resets the mouth.
#[derive(Clone, Debug)]
pub enum VoiceEvent {
    /// The latest bounded RMS from samples actually consumed by the device.
    Level(f32),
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

/// Input to the same queue for synthesized utterances and Live/media clips.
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

/// Latest-only RMS callback. Implementations must not call it from preparation.
pub type Meter = Arc<dyn Fn(f32) + Send + Sync + 'static>;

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

enum Input {
    Text(Arc<str>),
    Pcm(Pcm),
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
    meter_state: AtomicU64,
    level_changed: Notify,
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
    pub(crate) input: watch::Receiver<()>,
    pub(crate) output: watch::Receiver<()>,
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
        if let Some(inner) = self.inner.upgrade() {
            let mut queue = lock(&inner.queue);
            cancel_identity(&mut queue, &self.job);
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
        self.0.meter_state.fetch_add(1u64 << 32, Ordering::AcqRel);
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
        self.enqueue_bound(backend, input, options, None)
    }

    fn enqueue_bound(
        &self,
        backend: Arc<dyn VoiceBackend>,
        input: SpeechInput,
        options: IntentOptions,
        route: Option<&VoiceRoute>,
    ) -> Result<SpeechIntent, VoiceError> {
        let input = match input {
            SpeechInput::Pcm(pcm) => {
                pcm.validate()?;
                Input::Pcm(pcm)
            }
            SpeechInput::Text(text) => {
                if text.trim().is_empty() || text.chars().count() > MAX_TEXT_CHARS {
                    return Err(VoiceError::Failed);
                }
                Input::Text(Arc::from(text))
            }
        };
        let executor =
            tokio::runtime::Handle::try_current().map_err(|_| VoiceError::Unavailable)?;
        let mut queue = lock(&self.inner.queue);
        if let Some(route) = route {
            route.check_output()?;
        }
        if queue.paused {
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
            Input::Text(text) => Some(Arc::clone(text)),
            Input::Pcm(_) => None,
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
            meter_state: AtomicU64::new(u32::MAX.into()),
            level_changed: Notify::new(),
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
        Ok(SpeechIntent {
            inner: Arc::downgrade(&self.inner),
            job,
        })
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
        if id == "google-generative-ai" {
            self.invalidate_routes();
        } else if id == "whisper-local" || id.ends_with("-transcription") {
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

    async fn process(&self, job: &Arc<Job>) -> Result<(), VoiceError> {
        let backend = lock(&job.backend).clone().ok_or(VoiceError::Cancelled)?;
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
        let input = lock(&job.input).take().ok_or(VoiceError::Failed)?;
        match input {
            Input::Pcm(pcm) => self.play(job, &*backend, pcm, &settings).await,
            Input::Text(text) => {
                if !settings.speech_enabled {
                    return Err(VoiceError::Denied);
                }
                let transformed = apply_ust(&text, Some(&settings.ust));
                let mut chunker = TtsChunker::default();
                let mut chunks = chunker.push(&transformed);
                chunks.extend(chunker.flush());
                if chunks.is_empty() {
                    return Err(VoiceError::InvalidAudio);
                }
                for text in chunks {
                    let pcm = tokio::select! {
                        biased;
                        _ = cancelled(job) => return Err(VoiceError::Cancelled),
                        pcm = backend.synthesize(&text) => pcm?,
                    };
                    pcm.validate()?;
                    self.play(job, &*backend, pcm, &settings).await?;
                }
                Ok(())
            }
        }
    }

    fn emit_level(
        &self,
        job: &Arc<Job>,
        backend: &dyn VoiceBackend,
        generation: u64,
        last: &mut u64,
    ) {
        let queue = lock(&self.inner.queue);
        let state = job.meter_state.load(Ordering::Acquire);
        if queue
            .active
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, job))
            && !job.cancel.load(Ordering::Acquire)
            && state >> 32 == generation
            && state as u32 != u32::MAX
            && state != *last
        {
            *last = state;
            backend.event(VoiceEvent::Level(f32::from_bits(state as u32)));
        }
    }

    async fn play(
        &self,
        job: &Arc<Job>,
        backend: &dyn VoiceBackend,
        pcm: Pcm,
        settings: &VoiceSettings,
    ) -> Result<(), VoiceError> {
        {
            let queue = lock(&self.inner.queue);
            if !queue
                .active
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, job))
                || job.cancel.load(Ordering::Acquire)
            {
                return Err(VoiceError::Cancelled);
            }
            lock(&job.progress).started.get_or_insert_with(Instant::now);
            job.playing.store(true, Ordering::Release);
        }
        let _window = PlaybackWindow(job);
        let generation = (job.meter_state.fetch_add(1u64 << 32, Ordering::AcqRel) >> 32) + 1;
        job.meter_state
            .store((generation << 32) | u64::from(u32::MAX), Ordering::Release);
        let mut last_level = job.meter_state.load(Ordering::Acquire);
        let weak = Arc::downgrade(job);
        let meter: Meter = Arc::new(move |level| {
            if let Some(job) = weak.upgrade() {
                if job.cancel.load(Ordering::Acquire) || !level.is_finite() {
                    return;
                }
                let mut previous = job.meter_state.load(Ordering::Acquire);
                loop {
                    if previous >> 32 != generation {
                        return;
                    }
                    let value = (generation << 32) | u64::from(level.clamp(0.0, 1.0).to_bits());
                    match job.meter_state.compare_exchange_weak(
                        previous,
                        value,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => break,
                        Err(current) => previous = current,
                    }
                }
                job.level_changed.notify_one();
            }
        });
        let playback = backend.play(pcm, settings, Arc::clone(&job.cancel), meter);
        tokio::pin!(playback);
        let result = loop {
            tokio::select! {
                biased;
                _ = cancelled(job) => return Err(VoiceError::Cancelled),
                result = &mut playback => break result,
                _ = job.level_changed.notified() => self.emit_level(job, backend, generation, &mut last_level),
            }
        };
        self.emit_level(job, backend, generation, &mut last_level);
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
    plan: OnceCell<crate::engines::Synthesis>,
}

#[async_trait]
impl VoiceBackend for RuntimeBackend {
    async fn settings(&self) -> Result<VoiceSettings, VoiceError> {
        let route = self.route.clone();
        self.route
            .handle
            .write(move |services| {
                route.check_output()?;
                let store = services.core.settings();
                let speech = crate::settings::saved_section::<SpeechSettings>(&store)
                    .map_err(settings_error)?
                    .unwrap_or_default();
                let devices = crate::settings::saved_section::<AudioDeviceSettings>(&store)
                    .map_err(settings_error)?
                    .unwrap_or_default();
                Ok(VoiceSettings {
                    output: devices.selected_output_device,
                    volume: speech.output_volume as f32,
                    speech_enabled: speech.enabled,
                    ust: UstOptions::from_settings(&speech),
                })
            })
            .await
    }

    async fn synthesize(&self, text: &str) -> Result<Pcm, VoiceError> {
        let plan = self
            .plan
            .get_or_try_init(|| self.route.synthesis_plan())
            .await?;
        self.route.check_output()?;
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
    fn enqueue_voice(
        &self,
        input: SpeechInput,
        options: IntentOptions,
    ) -> Result<SpeechIntent, VoiceError> {
        let permit = self.handle.acquire()?;
        let voice = permit.voice.clone();
        let backend = RuntimeBackend {
            route: self.clone(),
            permit,
            plan: OnceCell::new(),
        };
        voice.enqueue_bound(Arc::new(backend), input, options, Some(self))
    }

    /// Admit an utterance only if the route captured at the start of the turn is current.
    pub fn speak_intent(
        &self,
        text: String,
        options: IntentOptions,
    ) -> Result<SpeechIntent, VoiceError> {
        self.enqueue_voice(SpeechInput::Text(text), options)
    }

    /// Play a clip on the original route or reject it after a stop or route change.
    pub async fn play_pcm(&self, pcm: Pcm) -> Result<(), VoiceError> {
        let receipt = self
            .enqueue_voice(SpeechInput::Pcm(pcm), IntentOptions::default())?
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
    use tokio::sync::{mpsc, oneshot};

    struct HeldOutput {
        spoken: mpsc::UnboundedSender<(String, oneshot::Sender<()>)>,
        playing: mpsc::UnboundedSender<(Arc<AtomicBool>, oneshot::Sender<()>)>,
    }

    #[async_trait]
    impl VoiceBackend for HeldOutput {
        async fn settings(&self) -> Result<VoiceSettings, VoiceError> {
            Ok(VoiceSettings::default())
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
            _: Meter,
        ) -> Result<(), VoiceError> {
            let (release, held) = oneshot::channel();
            self.playing.send((cancel, release)).unwrap();
            held.await.map_err(|_| VoiceError::Failed)
        }
        fn event(&self, _: VoiceEvent) {}
    }

    async fn next<T>(calls: &mut mpsc::UnboundedReceiver<T>) -> T {
        tokio::time::timeout(std::time::Duration::from_secs(2), calls.recv())
            .await
            .unwrap()
            .unwrap()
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
        let backend = Arc::new(HeldOutput { spoken, playing });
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
            let (cancel, release) = next(&mut playback).await;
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
            let (_, complete) = next(&mut playback).await;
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
#[derive(Clone, Debug)]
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
#[derive(Clone, Debug)]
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

impl UstOptions {
    /// Resolve virtual identity or matching base provider/voice, never an arbitrary
    /// first profile. Missing/malformed/enabled-absent UST is exact passthrough.
    pub fn from_settings(settings: &SpeechSettings) -> Self {
        let disabled = || Self {
            enabled: false,
            ..Self::default()
        };
        if matches!(
            settings.active_provider.as_str(),
            "chatterbox" | "airi-audio-server"
        ) {
            return disabled();
        }
        let virtual_profile = (settings.active_provider == "virtual-audio-studio"
            && !settings.voice.is_empty())
        .then(|| {
            settings.voice_profiles.iter().find(|profile| {
                profile.get("id").and_then(serde_json::Value::as_str)
                    == Some(settings.voice.as_str())
                    || profile.get("name").and_then(serde_json::Value::as_str)
                        == Some(settings.voice.as_str())
            })
        })
        .flatten();
        let profile = virtual_profile.or_else(|| {
            settings.voice_profiles.iter().find(|profile| {
                profile.get("baseVoice").and_then(serde_json::Value::as_str)
                    == Some(settings.voice.as_str())
                    && profile
                        .get("baseProvider")
                        .and_then(serde_json::Value::as_str)
                        == Some(settings.active_provider.as_str())
            })
        });
        let Some(ust) = profile
            .and_then(|profile| profile.get("ust"))
            .and_then(serde_json::Value::as_object)
        else {
            return disabled();
        };
        if ust.get("enabled").and_then(serde_json::Value::as_bool) != Some(true) {
            return disabled();
        }
        let mut result = Self::default();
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
pub fn apply_ust(text: &str, options: Option<&UstOptions>) -> String {
    let Some(options) = options.filter(|options| options.enabled) else {
        return text.to_owned();
    };
    let mut transformed = regex!(r"!\[.*?\]\(.*?\)")
        .replace_all(text, "")
        .into_owned();
    if options.code_blocks == CodeBlockAction::Mute {
        transformed = regex!(r"(?s)```.*?```")
            .replace_all(&transformed, "")
            .into_owned();
    }
    if options.strip_html {
        transformed = regex!(r"(?i)</?[a-z][^>]*>")
            .replace_all(&transformed, "")
            .into_owned();
    }
    transformed = match options.links {
        LinkMode::ExtractText => regex!(r"\[([^\]]+)\]\([^)]+\)")
            .replace_all(&transformed, "$1")
            .into_owned(),
        LinkMode::Mute => regex!(r"\[[^\]]+\]\([^)]+\)")
            .replace_all(&transformed, "")
            .into_owned(),
        LinkMode::Raw => transformed,
    };
    if options.normalize_block_pauses {
        transformed = regex!(r"(?m)^(?:#{1,6}\s+|>\s+|[-*+]\s+|\d+\.\s+)")
            .replace_all(&transformed, "")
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
    transformed = regex!(r"<\|[^<>]*\|>")
        .replace_all(&transformed, |capture: &Captures<'_>| {
            protect(&mut protected, &prefix, &capture[0])
        })
        .into_owned();
    if options.preserve_math_operators {
        transformed = regex!(r"(?i)(\d+\s*\*{2}\s*\d+|\b\w+\s+\*{2}\s+\w+\b|\b[a-z]\*{2}\d+\b)")
            .replace_all(&transformed, |capture: &Captures<'_>| {
                protect(&mut protected, &prefix, &capture[0])
            })
            .into_owned();
        transformed = regex!(r"(\d+\s*\*\s*\d+|\b\w+\s+\*\s+\w+\b)")
            .replace_all(&transformed, |capture: &Captures<'_>| {
                protect(&mut protected, &prefix, &capture[0])
            })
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
        );
    }
    if options.legacy_mode == Some(LegacyMode::Custom) {
        transformed.retain(|ch| !options.legacy_custom_strip_chars.contains(ch));
    }
    if options.strip_emojis {
        transformed.retain(|ch| !emoji(ch));
    }
    if options.strip_symbols {
        transformed = regex!(r#"[^\p{L}\p{M}\p{N}\s.,!?;:"'-]"#)
            .replace_all(&transformed, "")
            .into_owned();
    }
    if !protected.is_empty() {
        let sentinel = Regex::new(&format!("{prefix}([0-9]+)End")).expect("alphanumeric sentinel");
        transformed = sentinel
            .replace_all(&transformed, |capture: &Captures<'_>| {
                capture[1]
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| protected.get(index))
                    .cloned()
                    .unwrap_or_else(|| capture[0].to_owned())
            })
            .into_owned();
    }
    if let Some(tilde) = &options.tilde_replacement {
        let tilde = tilde.trim();
        transformed = transformed.replace(
            '~',
            &if tilde.is_empty() {
                String::new()
            } else {
                format!(" {tilde} ")
            },
        );
    }
    transformed = replacements(transformed, &options.custom_replacements);
    normalize_whitespace(&transformed)
}

fn process_brackets(
    input: String,
    start: &str,
    end: &str,
    action: BracketAction,
    prefix: &str,
    protected: &mut Vec<String>,
) -> String {
    if start.is_empty()
        || end.is_empty()
        || matches!(action, BracketAction::PassThrough | BracketAction::Ignore)
    {
        return input;
    }
    match action {
        BracketAction::Flatten => input.replace(start, "").replace(end, ""),
        BracketAction::Mute | BracketAction::Token => {
            let Ok(pattern) = Regex::new(&format!(
                "{}(.*?){}",
                regex::escape(start),
                regex::escape(end)
            )) else {
                return input;
            };
            if action == BracketAction::Mute {
                pattern
                    .replace_all(&input, "")
                    .replace(start, "")
                    .replace(end, "")
            } else {
                pattern
                    .replace_all(&input, |capture: &Captures<'_>| {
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

fn replacements(mut text: String, rules: &[ReplacementRule]) -> String {
    let long_input = text.chars().count() > 4096;
    for rule in rules.iter().take(32) {
        if rule.pattern.is_empty()
            || rule.pattern.chars().count() > 128
            || (long_input && rule.kind == ReplacementKind::Regex)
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
        let replace =
            |capture: &Captures<'_>| expand_replacement(&rule.replacement, &text, capture);
        text = if global {
            regex.replace_all(&text, replace).into_owned()
        } else {
            regex.replace(&text, replace).into_owned()
        };
    }
    text
}

fn expand_replacement(replacement: &str, input: &str, captures: &Captures<'_>) -> String {
    let mut result = String::new();
    let mut chars = replacement.chars().peekable();
    let matched = captures.get(0).expect("whole match");
    while let Some(ch) = chars.next() {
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
                result.push_str(&input[..matched.start()]);
            }
            Some('\'') => {
                chars.next();
                result.push_str(&input[matched.end()..]);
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
    result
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
    marker: bool,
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
            marker: false,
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
        self.sanitize(true);
        let chunks = self.extract(true);
        self.reset();
        chunks
    }

    /// Start a new turn without carrying unspoken text or partial delimiters.
    pub fn reset(&mut self) {
        self.wire.clear();
        self.text.clear();
        self.fence = None;
        self.marker = false;
    }

    fn sanitize(&mut self, flushing: bool) {
        let mut index = 0;
        while index < self.wire.len() {
            let tail = &self.wire[index..];
            if self.marker {
                if let Some(end) = tail.find("|>") {
                    self.marker = false;
                    index += end + 2;
                    continue;
                }
                index = self.wire.len() - usize::from(!flushing && tail.ends_with('|'));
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
                self.marker = true;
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
            let mut end = None;
            for (count, (index, ch)) in self.text.char_indices().take(self.max).enumerate() {
                if !self.boundary(index, ch, flushing) {
                    continue;
                }
                let mut candidate = index + ch.len_utf8();
                let remaining = self.max - (count + 1);
                for next in self.text[candidate..].chars().take(remaining) {
                    if !".!?。！？…\"'”’)]".contains(next) {
                        break;
                    }
                    candidate += next.len_utf8();
                }
                if self.text[..candidate].trim().chars().count() >= self.min {
                    end = Some(candidate);
                    break;
                }
            }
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

    fn boundary(&self, index: usize, ch: char, flushing: bool) -> bool {
        let before = &self.text[..index];
        let after = &self.text[index + ch.len_utf8()..];
        if ch == '\n' {
            return before.ends_with('\n');
        }
        if !".!?。！？…".contains(ch) {
            return false;
        }
        if ch == '.' {
            if regex!(r"(?i)(?:\b(?:mr|mrs|ms|dr|prof|sr|jr|st|vs|etc|fig|no|inc)|\be\.g|\bi\.e|\b[a-z])\.$").is_match(&self.text[..index + 1]) { return false; }
            if before
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_ascii_digit())
                && after
                    .chars()
                    .next()
                    .map_or(!flushing, |ch| ch.is_ascii_digit())
            {
                return false;
            }
            if after
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphanumeric())
            {
                return false;
            }
        }
        let token = before
            .rsplit(char::is_whitespace)
            .next()
            .unwrap_or_default();
        if token.contains("://") || token.starts_with("www.") {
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
