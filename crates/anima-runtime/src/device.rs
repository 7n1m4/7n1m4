// SPDX-License-Identifier: MIT

//! Explicit, lazy CPAL device sessions and their allocation-free PCM processing.
//!
//! Native streams live on blocking workers, never across an async suspension.
//! Dropping a session cancels it; a replacement output cannot acquire the native
//! device until the previous worker has dropped its stream. Audio callbacks use
//! only owned PCM, scalar processing and bounded single-producer atomic queues.

use crate::voice::{visemes::Analyzer, MouthPose, Pcm, VoiceError};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{
    AtomicBool, AtomicI16, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering,
};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Semaphore};

const INPUT_RATE: u32 = 16_000;
const INPUT_CHUNK: usize = 320;
const INPUT_CAPACITY: usize = 8_192;
const LEVEL_CAPACITY: usize = 256;
const POLL: Duration = Duration::from_millis(2);
const STALL: Duration = Duration::from_secs(2);
static OUTPUT: Semaphore = Semaphore::const_new(1);
static INPUT: Semaphore = Semaphore::const_new(1);

fn format_valid(rate: u32, channels: u16) -> bool {
    (1..=384_000).contains(&rate) && (1..=32).contains(&channels)
}

/// A CPAL hardware sample with explicit signed/unsigned normalization.
///
/// Integer output rounds to the nearest sample and saturates at its actual
/// endpoints. Unsigned silence is the midpoint, not integer zero.
pub trait DeviceSample: cpal::SizedSample + Copy {
    /// Read this hardware sample as signed, normalized audio.
    fn normalized(self) -> f64;
    /// Quantize normalized audio to this hardware format.
    fn from_normalized(value: f64) -> Self;
}

macro_rules! signed_samples {
    ($($sample:ty),+ $(,)?) => {$(
        impl DeviceSample for $sample {
            fn normalized(self) -> f64 {
                self as f64 / -(<$sample>::MIN as f64)
            }
            fn from_normalized(value: f64) -> Self {
                (value * -(<$sample>::MIN as f64)).round()
                    .clamp(<$sample>::MIN as f64, <$sample>::MAX as f64) as $sample
            }
        }
    )+};
}
signed_samples!(i8, i16, i32, i64);

macro_rules! unsigned_samples {
    ($($sample:ty),+ $(,)?) => {$(
        impl DeviceSample for $sample {
            fn normalized(self) -> f64 {
                let midpoint = (<$sample>::MAX as f64 / 2.0).floor() + 1.0;
                (self as f64 - midpoint) / midpoint
            }
            fn from_normalized(value: f64) -> Self {
                let midpoint = (<$sample>::MAX as f64 / 2.0).floor() + 1.0;
                (value * midpoint + midpoint).round().clamp(0.0, <$sample>::MAX as f64) as $sample
            }
        }
    )+};
}
unsigned_samples!(u8, u16, u32, u64);

impl DeviceSample for f32 {
    fn normalized(self) -> f64 {
        self as f64
    }
    fn from_normalized(value: f64) -> Self {
        value.clamp(-1.0, 1.0) as f32
    }
}

impl DeviceSample for f64 {
    fn normalized(self) -> f64 {
        self
    }
    fn from_normalized(value: f64) -> Self {
        value.clamp(-1.0, 1.0)
    }
}

impl DeviceSample for cpal::I24 {
    fn normalized(self) -> f64 {
        <f32 as cpal::Sample>::from_sample(self) as f64
    }
    fn from_normalized(value: f64) -> Self {
        let sample = (value * 8_388_608.0)
            .round()
            .clamp(-8_388_608.0, 8_388_607.0);
        <Self as cpal::Sample>::from_sample((sample / 8_388_608.0) as f32)
    }
}

/// Content actually written by one output callback, excluding trailing silence.
#[derive(Clone, Copy, Debug)]
pub struct PlaybackProgress {
    /// Number of interleaved frames containing this clip's audio.
    pub frames: usize,
    /// RMS of the quantized, volume-adjusted samples written to the hardware.
    pub level: f32,
    /// Whether the clip has ended or has been interrupted.
    pub finished: bool,
}

/// Owned PCM conversion used directly by the CPAL output callback.
///
/// Equal channel layouts are preserved, mono is duplicated, and a different
/// multichannel layout is mixed to mono before duplication. Downsampling uses
/// area averaging; upsampling uses linear interpolation with a held final frame.
pub struct OutputProcessor {
    pcm: Pcm,
    rate: u32,
    channels: u16,
    volume: f64,
    frame: u64,
    frames: u64,
    stopped: bool,
    analyzer: Analyzer,
}

impl OutputProcessor {
    /// Validate and take ownership of PCM without copying its sample buffer.
    pub fn new(pcm: Pcm, rate: u32, channels: u16, volume: f32) -> Result<Self, VoiceError> {
        pcm.validate()?;
        Self::validated(pcm, rate, channels, volume)
    }

    fn validated(pcm: Pcm, rate: u32, channels: u16, volume: f32) -> Result<Self, VoiceError> {
        if !format_valid(rate, channels) || !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
            return Err(VoiceError::InvalidAudio);
        }
        let source_frames = (pcm.samples.len() / usize::from(pcm.channels)) as u64;
        let frames = (source_frames * u64::from(rate)).div_ceil(u64::from(pcm.rate));
        Ok(Self {
            pcm,
            rate,
            channels,
            volume: f64::from(volume),
            frame: 0,
            frames,
            stopped: false,
            analyzer: Analyzer::new(rate),
        })
    }

    fn source(&self, frame: usize, channel: usize) -> f64 {
        let width = usize::from(self.pcm.channels);
        let start = frame * width;
        if self.pcm.channels == self.channels {
            f64::from(self.pcm.samples[start + channel])
        } else if width == 1 {
            f64::from(self.pcm.samples[start])
        } else {
            self.pcm.samples[start..start + width]
                .iter()
                .map(|sample| f64::from(*sample))
                .sum::<f64>()
                / width as f64
        }
    }

    fn sample(&self, channel: usize) -> f64 {
        let source_rate = u64::from(self.pcm.rate);
        let target_rate = u64::from(self.rate);
        let source_frames = self.pcm.samples.len() / usize::from(self.pcm.channels);
        let start = self.frame * source_rate;
        let first = (start / target_rate) as usize;
        if source_rate <= target_rate {
            let fraction = (start % target_rate) as f64 / target_rate as f64;
            let left = self.source(first, channel);
            if fraction == 0.0 {
                return left;
            }
            let right = self.source((first + 1).min(source_frames - 1), channel);
            return left + (right - left) * fraction;
        }
        let end = ((self.frame + 1) * source_rate).min(source_frames as u64 * target_rate);
        let mut cursor = start;
        let mut sum = 0.0;
        while cursor < end {
            let index = cursor / target_rate;
            let next = ((index + 1) * target_rate).min(end);
            sum += self.source(index as usize, channel) * (next - cursor) as f64;
            cursor = next;
        }
        sum / (end - start) as f64
    }

    /// Fill a hardware buffer, preserving position across callbacks.
    ///
    /// This method never allocates or blocks. Cancellation is checked before
    /// every frame and is latched, so a stopped processor can never replay tail
    /// samples even if a caller later supplies a different cancellation handle.
    pub fn render<T: DeviceSample>(
        &mut self,
        output: &mut [T],
        cancel: &AtomicBool,
    ) -> PlaybackProgress {
        let silence = T::from_normalized(0.0);
        let mut sum = 0.0;
        let mut frames = 0;
        let width = usize::from(self.channels);
        for frame in output.chunks_exact_mut(width) {
            if cancel.load(Ordering::Acquire) {
                self.stopped = true;
            }
            if self.stopped || self.frame == self.frames {
                break;
            }
            let mixed = if self.pcm.channels != self.channels {
                Some(self.sample(0) * self.volume)
            } else {
                None
            };
            let mut mono = 0.;
            for (channel, destination) in frame.iter_mut().enumerate() {
                let sample = mixed.unwrap_or_else(|| self.sample(channel) * self.volume);
                *destination = T::from_normalized(sample.clamp(-1.0, 1.0));
                let actual = destination.normalized();
                sum += actual * actual;
                mono += actual;
            }
            self.analyzer.sample((mono / width as f64) as f32);
            self.frame += 1;
            frames += 1;
        }
        output[frames * width..].fill(silence);
        PlaybackProgress {
            frames,
            level: if frames == 0 {
                0.0
            } else {
                (sum / (frames * width) as f64).sqrt() as f32
            },
            finished: self.stopped || self.frame == self.frames,
        }
    }
}

#[cfg(test)]
#[test]
fn played_formants_share_rms_but_drive_distinct_shapes_only_when_due() {
    use std::f32::consts::TAU;
    for (expected, (low, high)) in [
        (800., 1200.),
        (300., 2500.),
        (300., 700.),
        (500., 2000.),
        (500., 800.),
    ]
    .into_iter()
    .enumerate()
    {
        let samples = (0..1600)
            .map(|i| {
                let phase = TAU * i as f32 / 16_000.;
                0.25 * ((low * phase).sin() + (high * phase).sin())
            })
            .collect();
        let pcm = Pcm {
            samples,
            rate: 16_000,
            channels: 1,
        };
        let mut output = OutputProcessor::new(pcm, 48_000, 2, 0.5).unwrap();
        let (mut clock, mut levels) = playback_clock();
        for block in 0..10 {
            let progress = output.render(&mut [0_i16; 960], &AtomicBool::new(false));
            let pose = output.analyzer.pose(progress.level, progress.frames);
            let due = Duration::from_millis(50 + block * 10);
            clock
                .record_pose(Duration::ZERO, due, progress, 48_000, pose)
                .unwrap();
            assert!(levels.next_pose(due - Duration::from_micros(1)).is_none());
            let played = levels.next_pose(due).unwrap();
            // Linear interpolation slightly attenuates higher formants.
            assert!((played.level - 0.125).abs() < 0.006);
            if block == 9 {
                let weights = played.vowels.unwrap();
                assert!(weights[expected] > 0.4);
                assert!(weights
                    .iter()
                    .enumerate()
                    .all(|(i, &v)| i == expected || v < weights[expected] * 0.5));
            }
        }
        assert_eq!(
            levels.next_pose(Duration::from_millis(150)),
            Some(MouthPose::default())
        );
    }
}

/// Streaming channel mixdown and area resampling to mono 16 kHz signed PCM16.
///
/// Fractional phase and incomplete interleaved frames survive callback
/// boundaries. Integrating each source frame over its real duration avoids
/// dropping intervening frames when converting higher hardware sample rates.
pub struct InputProcessor {
    rate: u32,
    channels: u16,
    channel: u16,
    channel_sum: f64,
    weight: u32,
    sum: f64,
}

impl InputProcessor {
    /// Construct processing for the actual hardware sample rate and channels.
    pub fn new(rate: u32, channels: u16) -> Result<Self, VoiceError> {
        if !format_valid(rate, channels) {
            return Err(VoiceError::InvalidAudio);
        }
        Ok(Self {
            rate,
            channels,
            channel: 0,
            channel_sum: 0.0,
            weight: 0,
            sum: 0.0,
        })
    }

    /// Consume hardware samples without allocating or blocking.
    ///
    /// The sink must also be nonblocking. A full sink is an explicit terminal
    /// failure, never silent sample loss. Nonfinite hardware audio is rejected.
    pub fn process<T: DeviceSample>(
        &mut self,
        input: &[T],
        mut sink: impl FnMut(i16) -> bool,
    ) -> Result<usize, VoiceError> {
        let mut emitted = 0;
        for sample in input {
            let sample = sample.normalized();
            if !sample.is_finite() {
                return Err(VoiceError::InvalidAudio);
            }
            self.channel_sum += sample.clamp(-1.0, 1.0);
            self.channel += 1;
            if self.channel != self.channels {
                continue;
            }
            let mono = self.channel_sum / f64::from(self.channels);
            self.channel = 0;
            self.channel_sum = 0.0;
            let mut remaining = INPUT_RATE;
            while remaining != 0 {
                let weight = remaining.min(self.rate - self.weight);
                self.sum += mono * f64::from(weight);
                self.weight += weight;
                remaining -= weight;
                if self.weight == self.rate {
                    let sample = i16::from_normalized(self.sum / f64::from(self.rate));
                    self.sum = 0.0;
                    self.weight = 0;
                    if !sink(sample) {
                        return Err(VoiceError::Failed);
                    }
                    emitted += 1;
                }
            }
        }
        Ok(emitted)
    }
}

struct LevelSlot {
    at: AtomicU64,
    level: AtomicU32,
    vowels: [AtomicU32; 5],
}

struct LevelQueue {
    slots: Box<[LevelSlot]>,
    read: AtomicUsize,
    write: AtomicUsize,
    end: AtomicU64,
}

impl LevelQueue {
    fn push(&self, at: u64, pose: MouthPose) -> Result<(), VoiceError> {
        let write = self.write.load(Ordering::Relaxed);
        if write.wrapping_sub(self.read.load(Ordering::Acquire)) == LEVEL_CAPACITY {
            return Err(VoiceError::Failed);
        }
        let slot = &self.slots[write % LEVEL_CAPACITY];
        slot.at.store(at, Ordering::Relaxed);
        slot.level.store(pose.level.to_bits(), Ordering::Relaxed);
        // Negative weights are outside the native range and mark scalar audio.
        for (dst, value) in slot.vowels.iter().zip(pose.vowels.unwrap_or([-1.; 5])) {
            dst.store(value.to_bits(), Ordering::Relaxed);
        }
        self.write.store(write.wrapping_add(1), Ordering::Release);
        Ok(())
    }
}

/// Single-producer schedule populated by the real output callback clock.
pub struct PlaybackClock {
    queue: Arc<LevelQueue>,
    last: u64,
    ended: bool,
}

/// Single-consumer playback levels delivered off the audio callback thread.
pub struct PlaybackLevels {
    queue: Arc<LevelQueue>,
}

/// Allocate a bounded playback-clock producer and its independent consumer.
///
/// Allocation happens before starting a stream. Recording and consuming levels
/// require no allocations or locks; a stalled consumer fails instead of growing.
pub fn playback_clock() -> (PlaybackClock, PlaybackLevels) {
    let queue = Arc::new(LevelQueue {
        slots: (0..LEVEL_CAPACITY)
            .map(|_| LevelSlot {
                at: AtomicU64::new(0),
                level: AtomicU32::new(0),
                vowels: std::array::from_fn(|_| AtomicU32::new(0)),
            })
            .collect(),
        read: AtomicUsize::new(0),
        write: AtomicUsize::new(0),
        end: AtomicU64::new(u64::MAX),
    });
    (
        PlaybackClock {
            queue: Arc::clone(&queue),
            last: 0,
            ended: false,
        },
        PlaybackLevels { queue },
    )
}

fn nanos(duration: Duration) -> Result<u64, VoiceError> {
    duration
        .as_nanos()
        .try_into()
        .map_err(|_| VoiceError::Failed)
}

impl PlaybackClock {
    /// Schedule RMS at the predicted DAC time, not at synthesis/enqueue time.
    ///
    /// `callback_at` is elapsed monotonic session time and `playback_delay` is
    /// CPAL's playback timestamp minus its callback timestamp. A backwards clock
    /// or full bounded schedule is a stream failure. Completion silence is due
    /// after the last real frame, including a partial final callback buffer.
    pub fn record(
        &mut self,
        callback_at: Duration,
        playback_delay: Duration,
        progress: PlaybackProgress,
        rate: u32,
    ) -> Result<(), VoiceError> {
        self.record_pose(
            callback_at,
            playback_delay,
            progress,
            rate,
            progress.level.into(),
        )
    }

    fn record_pose(
        &mut self,
        callback_at: Duration,
        playback_delay: Duration,
        progress: PlaybackProgress,
        rate: u32,
        pose: MouthPose,
    ) -> Result<(), VoiceError> {
        if progress.frames == 0 || self.ended {
            return Ok(());
        }
        if rate == 0 {
            return Err(VoiceError::InvalidAudio);
        }
        let at = nanos(callback_at)?
            .checked_add(nanos(playback_delay)?)
            .ok_or(VoiceError::Failed)?;
        if at < self.last {
            return Err(VoiceError::Failed);
        }
        self.queue.push(at, pose)?;
        self.last = at;
        if progress.finished {
            let length = (progress.frames as u64)
                .checked_mul(1_000_000_000)
                .ok_or(VoiceError::Failed)?
                .div_ceil(u64::from(rate));
            let end = at.checked_add(length).ok_or(VoiceError::Failed)?;
            if progress.level != 0.0 {
                self.queue.push(end, MouthPose::default())?;
            }
            self.queue.end.store(end, Ordering::Release);
            self.ended = true;
        }
        Ok(())
    }
}

impl PlaybackLevels {
    /// Take the next due level; future audio never animates the model early.
    pub fn next_level(&mut self, elapsed: Duration) -> Option<f32> {
        self.next_pose(elapsed).map(|pose| pose.level)
    }

    fn next_pose(&mut self, elapsed: Duration) -> Option<MouthPose> {
        let read = self.queue.read.load(Ordering::Relaxed);
        if read == self.queue.write.load(Ordering::Acquire) {
            return None;
        }
        let slot = &self.queue.slots[read % LEVEL_CAPACITY];
        if u128::from(slot.at.load(Ordering::Relaxed)) > elapsed.as_nanos() {
            return None;
        }
        let level = f32::from_bits(slot.level.load(Ordering::Relaxed));
        let weights =
            std::array::from_fn(|i| f32::from_bits(slot.vowels[i].load(Ordering::Relaxed)));
        self.queue
            .read
            .store(read.wrapping_add(1), Ordering::Release);
        Some(MouthPose {
            level,
            vowels: (weights[0] >= 0.).then_some(weights),
        })
    }

    /// Whether the last hardware frame has played and all levels were consumed.
    pub fn finished(&self, elapsed: Duration) -> bool {
        let end = self.queue.end.load(Ordering::Acquire);
        end != u64::MAX
            && u128::from(end) <= elapsed.as_nanos()
            && self.queue.read.load(Ordering::Acquire) == self.queue.write.load(Ordering::Acquire)
    }
}

struct Samples {
    slots: Box<[AtomicI16]>,
    read: AtomicUsize,
    write: AtomicUsize,
}

impl Samples {
    fn new() -> Self {
        Self {
            slots: (0..INPUT_CAPACITY).map(|_| AtomicI16::new(0)).collect(),
            read: AtomicUsize::new(0),
            write: AtomicUsize::new(0),
        }
    }

    fn push(&self, sample: i16) -> bool {
        let write = self.write.load(Ordering::Relaxed);
        if write.wrapping_sub(self.read.load(Ordering::Acquire)) == INPUT_CAPACITY {
            return false;
        }
        self.slots[write % INPUT_CAPACITY].store(sample, Ordering::Relaxed);
        self.write.store(write.wrapping_add(1), Ordering::Release);
        true
    }

    fn pop(&self) -> Option<i16> {
        let read = self.read.load(Ordering::Relaxed);
        if read == self.write.load(Ordering::Acquire) {
            return None;
        }
        let sample = self.slots[read % INPUT_CAPACITY].load(Ordering::Relaxed);
        self.read.store(read.wrapping_add(1), Ordering::Release);
        Some(sample)
    }
}

#[derive(Default)]
struct Status {
    failure: AtomicU8,
    callback: AtomicU64,
}

impl Status {
    fn fail(&self, failure: VoiceError) {
        let code = match failure {
            VoiceError::Unavailable => 1,
            VoiceError::Denied => 2,
            VoiceError::InvalidAudio => 3,
            _ => 4,
        };
        let _ = self
            .failure
            .compare_exchange(0, code, Ordering::Release, Ordering::Relaxed);
    }

    fn check(&self, origin: Instant) -> Result<(), VoiceError> {
        match self.failure.load(Ordering::Acquire) {
            1 => return Err(VoiceError::Unavailable),
            2 => return Err(VoiceError::Denied),
            3 => return Err(VoiceError::InvalidAudio),
            4 => return Err(VoiceError::Failed),
            _ => {}
        }
        let elapsed = nanos(origin.elapsed())?;
        if elapsed.saturating_sub(self.callback.load(Ordering::Acquire)) > STALL.as_nanos() as u64 {
            return Err(VoiceError::Unavailable);
        }
        Ok(())
    }

    fn tick(&self, origin: Instant) {
        self.callback
            .store(origin.elapsed().as_nanos() as u64, Ordering::Release);
    }
}

fn backend_error(description: &str) -> VoiceError {
    let denied = [
        "permission",
        "denied",
        "not permitted",
        "unauthorized",
        "eacces",
        "eperm",
        "561145187",
    ];
    if denied.iter().any(|word| {
        description
            .as_bytes()
            .windows(word.len())
            .any(|part| part.eq_ignore_ascii_case(word.as_bytes()))
    }) {
        VoiceError::Denied
    } else {
        VoiceError::Failed
    }
}

fn build_error(error: cpal::BuildStreamError) -> VoiceError {
    match error {
        cpal::BuildStreamError::DeviceNotAvailable
        | cpal::BuildStreamError::StreamConfigNotSupported => VoiceError::Unavailable,
        cpal::BuildStreamError::BackendSpecific { err } => backend_error(&err.description),
        _ => VoiceError::Failed,
    }
}

fn config_error(error: cpal::DefaultStreamConfigError) -> VoiceError {
    match error {
        cpal::DefaultStreamConfigError::DeviceNotAvailable
        | cpal::DefaultStreamConfigError::StreamTypeNotSupported => VoiceError::Unavailable,
        cpal::DefaultStreamConfigError::BackendSpecific { err } => backend_error(&err.description),
    }
}

fn play_error(error: cpal::PlayStreamError) -> VoiceError {
    match error {
        cpal::PlayStreamError::DeviceNotAvailable => VoiceError::Unavailable,
        cpal::PlayStreamError::BackendSpecific { err } => backend_error(&err.description),
    }
}

fn stream_error(error: cpal::StreamError) -> VoiceError {
    match error {
        cpal::StreamError::DeviceNotAvailable => VoiceError::Unavailable,
        cpal::StreamError::BackendSpecific { err } => backend_error(&err.description),
    }
}

fn selected_device(host: &cpal::Host, name: &str, input: bool) -> Result<cpal::Device, VoiceError> {
    if name.trim().is_empty() {
        if input {
            return Err(VoiceError::Denied);
        }
        return host.default_output_device().ok_or(VoiceError::Unavailable);
    }
    let devices = if input {
        host.input_devices()
    } else {
        host.output_devices()
    }
    .map_err(|error| backend_error(&error.to_string()))?;
    named_device(
        name,
        devices.map(|device| {
            let label = device
                .name()
                .map_err(|error| backend_error(&error.to_string()))?;
            Ok((label, device))
        }),
    )
}

// CPAL exposes names, not stable IDs. Always verify uniqueness again at open:
// the user may have connected another device since listing or saving a route.
fn named_device<T>(
    name: &str,
    devices: impl IntoIterator<Item = Result<(String, T), VoiceError>>,
) -> Result<T, VoiceError> {
    let mut selected = None;
    for entry in devices {
        let (label, device) = entry?;
        if label.trim() == name.trim() && selected.replace(device).is_some() {
            return Err(VoiceError::Unavailable);
        }
    }
    selected.ok_or(VoiceError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_device_names_never_resolve_to_the_first_physical_device() {
        let routes = [("USB Mic", 1), ("Line In", 2), ("USB Mic", 3)];
        for reversed in [false, true] {
            let mut devices = routes;
            if reversed {
                devices.reverse();
            }
            let by_name = |name| {
                named_device(
                    name,
                    devices
                        .into_iter()
                        .map(|(label, id)| Ok((label.to_owned(), id))),
                )
            };
            assert!(matches!(by_name("USB Mic"), Err(VoiceError::Unavailable)));
            assert!(matches!(
                by_name("Disconnected"),
                Err(VoiceError::Unavailable)
            ));
            assert_eq!(by_name("Line In").unwrap(), 2);
        }
    }
}

struct CancelOnDrop(Option<Arc<AtomicBool>>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(cancel) = &self.0 {
            cancel.store(true, Ordering::Release);
        }
    }
}

async fn output_permit(
    cancel: &AtomicBool,
) -> Result<tokio::sync::SemaphorePermit<'static>, VoiceError> {
    let acquire = OUTPUT.acquire();
    tokio::pin!(acquire);
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(VoiceError::Cancelled);
        }
        tokio::select! {
            permit = &mut acquire => return permit.map_err(|_| VoiceError::Unavailable),
            _ = tokio::time::sleep(POLL) => {}
        }
    }
}

fn output_stream<T: DeviceSample>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut processor: OutputProcessor,
    mut clock: PlaybackClock,
    cancel: Arc<AtomicBool>,
    status: Arc<Status>,
    origin: Instant,
) -> Result<cpal::Stream, VoiceError> {
    let errors = Arc::clone(&status);
    let rate = config.sample_rate.0;
    device
        .build_output_stream(
            config,
            move |output: &mut [T], info| {
                status.tick(origin);
                if status.failure.load(Ordering::Acquire) != 0 || cancel.load(Ordering::Acquire) {
                    output.fill(T::from_normalized(0.0));
                    return;
                }
                let timestamp = info.timestamp();
                let Some(delay) = timestamp.playback.duration_since(&timestamp.callback) else {
                    status.fail(VoiceError::Failed);
                    output.fill(T::from_normalized(0.0));
                    return;
                };
                let at = origin.elapsed();
                let progress = processor.render(output, &cancel);
                if cancel.load(Ordering::Acquire) {
                    output.fill(T::from_normalized(0.0));
                    return;
                }
                let pose = processor.analyzer.pose(progress.level, progress.frames);
                if let Err(error) = clock.record_pose(at, delay, progress, rate, pose) {
                    status.fail(error);
                    output.fill(T::from_normalized(0.0));
                }
            },
            move |error| errors.fail(stream_error(error)),
            None,
        )
        .map_err(build_error)
}

fn input_stream<T: DeviceSample>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut processor: InputProcessor,
    samples: Arc<Samples>,
    cancel: Arc<AtomicBool>,
    status: Arc<Status>,
    origin: Instant,
) -> Result<cpal::Stream, VoiceError> {
    let errors = Arc::clone(&status);
    device
        .build_input_stream(
            config,
            move |input: &[T], _| {
                status.tick(origin);
                if cancel.load(Ordering::Acquire) || status.failure.load(Ordering::Acquire) != 0 {
                    return;
                }
                if let Err(error) = processor.process(input, |sample| samples.push(sample)) {
                    status.fail(error);
                }
            },
            move |error| errors.fail(stream_error(error)),
            None,
        )
        .map_err(build_error)
}

macro_rules! with_format {
    ($format:expr, $function:ident, $($argument:expr),+ $(,)?) => {
        match $format {
            cpal::SampleFormat::I8 => $function::<i8>($($argument),+),
            cpal::SampleFormat::I16 => $function::<i16>($($argument),+),
            cpal::SampleFormat::I24 => $function::<cpal::I24>($($argument),+),
            cpal::SampleFormat::I32 => $function::<i32>($($argument),+),
            cpal::SampleFormat::I64 => $function::<i64>($($argument),+),
            cpal::SampleFormat::U8 => $function::<u8>($($argument),+),
            cpal::SampleFormat::U16 => $function::<u16>($($argument),+),
            cpal::SampleFormat::U32 => $function::<u32>($($argument),+),
            cpal::SampleFormat::U64 => $function::<u64>($($argument),+),
            cpal::SampleFormat::F32 => $function::<f32>($($argument),+),
            cpal::SampleFormat::F64 => $function::<f64>($($argument),+),
            _ => Err(VoiceError::Unavailable),
        }
    };
}

/// Play typed PCM on the explicitly selected output (empty means the default).
///
/// Completion follows the last frame's hardware playback clock. The meter runs
/// on the owning worker, never on an audio callback. Cancellation, stream errors
/// and future drop silence callbacks and release the stream without auto-restart.
pub async fn play(
    pcm: Pcm,
    output: &str,
    volume: f32,
    cancel: Arc<AtomicBool>,
    meter: impl Fn(MouthPose) + Send + Sync + 'static,
) -> Result<(), VoiceError> {
    pcm.validate()?;
    if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
        return Err(VoiceError::InvalidAudio);
    }
    let mut cancel_on_drop = CancelOnDrop(Some(Arc::clone(&cancel)));
    let permit = output_permit(&cancel).await?;
    let output = output.to_owned();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if cancel.load(Ordering::Acquire) {
            return Err(VoiceError::Cancelled);
        }
        let host = cpal::default_host();
        let device = selected_device(&host, &output, false)?;
        let supported = device.default_output_config().map_err(config_error)?;
        let config = supported.config();
        let processor =
            OutputProcessor::validated(pcm, config.sample_rate.0, config.channels, volume)?;
        let (clock, mut levels) = playback_clock();
        let status = Arc::new(Status::default());
        let origin = Instant::now();
        let stream = with_format!(
            supported.sample_format(),
            output_stream,
            &device,
            &config,
            processor,
            clock,
            Arc::clone(&cancel),
            Arc::clone(&status),
            origin
        )?;
        if cancel.load(Ordering::Acquire) {
            return Err(VoiceError::Cancelled);
        }
        stream.play().map_err(play_error)?;
        status.tick(origin);
        let mut last_level = 0.0;
        let result = loop {
            if cancel.load(Ordering::Acquire) {
                break Err(VoiceError::Cancelled);
            }
            if let Err(error) = status.check(origin) {
                break Err(error);
            }
            while let Some(pose) = levels.next_pose(origin.elapsed()) {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                meter(pose);
                last_level = pose.level;
            }
            if levels.finished(origin.elapsed()) {
                break Ok(());
            }
            std::thread::sleep(POLL);
        };
        drop(stream);
        if last_level != 0.0 {
            meter(MouthPose::default());
        }
        result
    })
    .await
    .map_err(|_| VoiceError::Failed)?;
    cancel_on_drop.0 = None;
    result
}

/// Capture only after this explicit call, delivering mono 16 kHz PCM16 chunks.
///
/// Device processing and the bounded sample queue run without allocation or
/// locks in the callback. Chunk allocation and bounded-channel delivery happen
/// on the worker. Overrun, disconnect and permission loss fail the session;
/// cancellation or a dropped future stop it, without automatic rearming.
pub async fn capture(
    input: &str,
    cancel: Arc<AtomicBool>,
    sink: mpsc::Sender<Vec<i16>>,
) -> Result<(), VoiceError> {
    let mut cancel_on_drop = CancelOnDrop(Some(Arc::clone(&cancel)));
    if cancel.load(Ordering::Acquire) || sink.is_closed() {
        return Err(VoiceError::Cancelled);
    }
    if input.trim().is_empty() {
        return Err(VoiceError::Denied);
    }
    let permit = INPUT.try_acquire().map_err(|_| VoiceError::Unavailable)?;
    let input = input.to_owned();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if cancel.load(Ordering::Acquire) || sink.is_closed() {
            return Err(VoiceError::Cancelled);
        }
        let host = cpal::default_host();
        let device = selected_device(&host, &input, true)?;
        let supported = device.default_input_config().map_err(config_error)?;
        let config = supported.config();
        let processor = InputProcessor::new(config.sample_rate.0, config.channels)?;
        let samples = Arc::new(Samples::new());
        let status = Arc::new(Status::default());
        let origin = Instant::now();
        let stream = with_format!(
            supported.sample_format(),
            input_stream,
            &device,
            &config,
            processor,
            Arc::clone(&samples),
            Arc::clone(&cancel),
            Arc::clone(&status),
            origin
        )?;
        if cancel.load(Ordering::Acquire) || sink.is_closed() {
            return Err(VoiceError::Cancelled);
        }
        stream.play().map_err(play_error)?;
        status.tick(origin);
        let mut chunk = Vec::with_capacity(INPUT_CHUNK);
        let result = loop {
            if cancel.load(Ordering::Acquire) || sink.is_closed() {
                break Err(VoiceError::Cancelled);
            }
            if let Err(error) = status.check(origin) {
                break Err(error);
            }
            while chunk.len() < INPUT_CHUNK {
                let Some(sample) = samples.pop() else {
                    break;
                };
                chunk.push(sample);
            }
            if chunk.len() == INPUT_CHUNK {
                if cancel.load(Ordering::Acquire) {
                    break Err(VoiceError::Cancelled);
                }
                match sink.try_send(chunk) {
                    Ok(()) => chunk = Vec::with_capacity(INPUT_CHUNK),
                    Err(mpsc::error::TrySendError::Full(returned)) => chunk = returned,
                    Err(mpsc::error::TrySendError::Closed(_)) => break Err(VoiceError::Cancelled),
                }
            }
            std::thread::sleep(POLL);
        };
        drop(stream);
        result
    })
    .await
    .map_err(|_| VoiceError::Failed)?;
    cancel_on_drop.0 = None;
    result
}

/// Enumerate input names followed by output names, without opening a stream.
///
/// This is deliberately explicit and lazy: constructing the runtime never
/// queries devices, requests microphone permission or starts audio playback.
pub async fn devices() -> Result<(Vec<String>, Vec<String>), VoiceError> {
    tokio::task::spawn_blocking(|| {
        let host = cpal::default_host();
        let inputs = host
            .input_devices()
            .map_err(|error| backend_error(&error.to_string()))?
            .map(|device| {
                device
                    .name()
                    .map_err(|error| backend_error(&error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let outputs = host
            .output_devices()
            .map_err(|error| backend_error(&error.to_string()))?
            .map(|device| {
                device
                    .name()
                    .map_err(|error| backend_error(&error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((inputs, outputs))
    })
    .await
    .map_err(|_| VoiceError::Failed)?
}
