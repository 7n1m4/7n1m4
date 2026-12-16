// SPDX-License-Identifier: MIT

//! Renderer-neutral named skeletal clips, idle cycles, and replacement crossfades.
//!
//! Facial weights are deliberately absent from the pose contract: body playback
//! must not take ownership of emotion, blink, or played-audio lip-sync channels.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// Default VRM transient fade, in seconds.
pub const VRM_CROSSFADE_SECS: f32 = 0.5;
/// Default MMD transient fade, in seconds.
pub const MMD_CROSSFADE_SECS: f32 = 0.4;
/// Default idle/cycle fade, in seconds.
pub const IDLE_CROSSFADE_SECS: f32 = 0.8;
/// Default explicit stop fade, in seconds.
pub const STOP_CROSSFADE_SECS: f32 = 0.3;

const IDENTITY: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// A skeletal pose keyed by renderer-independent bone names.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MotionPose {
    /// Local rotations, as normalized `(x, y, z, w)` quaternions.
    pub rotations: BTreeMap<String, [f32; 4]>,
    /// Local positions, including any anchored hips position.
    pub translations: BTreeMap<String, [f32; 3]>,
    /// Anchored hips position, when the clip animates it.
    pub hips_translation: Option<[f32; 3]>,
}

impl MotionPose {
    fn overlay(mut self, pose: Self) -> Self {
        self.rotations.extend(pose.rotations);
        self.translations.extend(pose.translations);
        self.hips_translation = pose.hips_translation.or(self.hips_translation);
        self
    }

    fn blend(mut outgoing: Self, incoming: Self, weight: f32) -> Self {
        if weight <= 0.0 {
            return outgoing;
        }
        if weight >= 1.0 {
            return incoming;
        }
        for (bone, rotation) in &mut outgoing.rotations {
            *rotation = shortest_path_slerp(
                *rotation,
                incoming.rotations.get(bone).copied().unwrap_or(IDENTITY),
                weight,
            );
        }
        for (bone, rotation) in incoming.rotations {
            outgoing
                .rotations
                .entry(bone)
                .or_insert_with(|| shortest_path_slerp(IDENTITY, rotation, weight));
        }
        for (bone, position) in incoming.translations {
            outgoing
                .translations
                .entry(bone)
                .and_modify(|previous| *previous = lerp_position(*previous, position, weight))
                .or_insert(position);
        }
        outgoing.hips_translation = match (outgoing.hips_translation, incoming.hips_translation) {
            (Some(a), Some(b)) => Some(lerp_position(a, b, weight)),
            (a, b) => a.or(b),
        };
        outgoing
    }
}

/// A sampled skeletal animation independent of its source file format.
pub trait MotionClip: fmt::Debug + Send + Sync {
    /// Finite, nonnegative clip length in seconds.
    fn duration_secs(&self) -> f32;
    /// Sample a pose, clamping or wrapping at the clip boundary.
    fn sample(&self, time_secs: f32, looping: bool) -> MotionPose;
    /// Author-provided loop intent, overridable at playback time.
    fn default_loop(&self) -> bool {
        false
    }
}

/// Explicit ownership policy for named body playback.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MotionOwnership {
    /// Whether the caller has authorized facial overrides (false by default).
    ///
    /// The skeletal pose contract itself never contains facial weights.
    pub allow_facial_override: bool,
}

/// Options for one named-motion request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionPlayOptions {
    /// Explicit loop override; otherwise use the key suffix or catalog intent.
    pub loop_clip: Option<bool>,
    /// Fade duration in seconds, bounded to `0..=60`.
    pub crossfade_secs: f32,
    /// Playback speed, bounded to `0..=100`; zero pauses the clip.
    pub time_scale: f32,
}

impl Default for MotionPlayOptions {
    fn default() -> Self {
        Self {
            loop_clip: None,
            crossfade_secs: VRM_CROSSFADE_SECS,
            time_scale: 1.0,
        }
    }
}

impl MotionPlayOptions {
    /// MMD's equivalent defaults, with a 0.4-second transient fade.
    pub fn for_mmd() -> Self {
        Self {
            crossfade_secs: MMD_CROSSFADE_SECS,
            ..Self::default()
        }
    }

    /// Replace nonfinite options with defaults and clamp finite values.
    pub fn sanitized(self) -> Self {
        Self {
            loop_clip: self.loop_clip,
            crossfade_secs: finite_option(self.crossfade_secs, VRM_CROSSFADE_SECS, 60.0),
            time_scale: finite_option(self.time_scale, 1.0, 100.0),
        }
    }
}

/// A failed registry or playback request; existing playback is left unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MotionError {
    /// Empty/reserved registry key.
    InvalidName,
    /// A requested catalog key does not exist.
    UnknownMotion(String),
    /// An idle cycle needs at least one clip.
    EmptyIdleCycle,
    /// A clip reports a negative or nonfinite duration.
    InvalidDuration,
}

impl fmt::Display for MotionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName => f.write_str("motion name is empty or reserved for stop"),
            Self::UnknownMotion(name) => write!(f, "unknown motion: {name}"),
            Self::EmptyIdleCycle => f.write_str("idle cycle must contain at least one clip"),
            Self::InvalidDuration => f.write_str("motion duration must be finite and nonnegative"),
        }
    }
}

impl std::error::Error for MotionError {}

/// A catalog entry with canonical name and default loop intent.
#[derive(Debug, Clone)]
pub struct RegisteredMotion {
    /// Canonical registration key, without a `#loop` suffix.
    pub name: String,
    /// Shared decoded skeletal clip.
    pub clip: Arc<dyn MotionClip>,
    /// Registration suffix or authored default loop intent.
    pub default_loop: bool,
}

/// Named clip catalog, including `custom-vrma:<id>` keys.
#[derive(Debug, Default)]
pub struct MotionRegistry {
    clips: BTreeMap<String, RegisteredMotion>,
}

impl MotionRegistry {
    /// Register or replace a clip; strip a trailing `#loop` and retain its intent.
    pub fn register(
        &mut self,
        name: &str,
        clip: impl MotionClip + 'static,
    ) -> Result<(), MotionError> {
        let (name, loop_suffix) = split_loop_key(name);
        if is_stop(name) {
            return Err(MotionError::InvalidName);
        }
        if !clip.duration_secs().is_finite() || clip.duration_secs() < 0.0 {
            return Err(MotionError::InvalidDuration);
        }
        let default_loop = loop_suffix || clip.default_loop();
        self.clips.insert(
            name.to_owned(),
            RegisteredMotion {
                name: name.to_owned(),
                clip: Arc::new(clip),
                default_loop,
            },
        );
        Ok(())
    }

    /// Look up an exact key first, then a case-insensitive exact fallback.
    pub fn lookup(&self, name: &str) -> Option<&RegisteredMotion> {
        let (name, _) = split_loop_key(name);
        self.clips.get(name).or_else(|| {
            self.clips
                .values()
                .find(|entry| entry.name.eq_ignore_ascii_case(name))
        })
    }
}

#[derive(Debug, Clone)]
struct Playback {
    entry: RegisteredMotion,
    elapsed: f64,
    looping: bool,
    time_scale: f32,
    return_fade: f32,
}

impl Playback {
    fn new(entry: RegisteredMotion, looping: bool, options: MotionPlayOptions) -> Self {
        Self {
            entry,
            elapsed: 0.0,
            looping,
            time_scale: options.time_scale,
            return_fade: options.crossfade_secs,
        }
    }

    fn sample(&self) -> MotionPose {
        self.entry.clip.sample(self.elapsed as f32, self.looping)
    }

    fn advance(&mut self, seconds: f64) {
        let duration = f64::from(self.entry.clip.duration_secs());
        let elapsed = self.elapsed + seconds * f64::from(self.time_scale);
        self.elapsed = if self.looping && duration > 0.0 {
            elapsed.rem_euclid(duration)
        } else {
            elapsed.min(duration)
        };
    }

    fn time_to_finish(&self) -> f64 {
        if self.looping {
            return f64::INFINITY;
        }
        let remaining = (f64::from(self.entry.clip.duration_secs()) - self.elapsed).max(0.0);
        if remaining == 0.0 {
            0.0
        } else if self.time_scale == 0.0 {
            f64::INFINITY
        } else {
            remaining / f64::from(self.time_scale)
        }
    }
}

#[derive(Debug)]
enum Outgoing {
    Playback(Playback),
    // Interrupting an in-progress blend freezes its *blended* pose, not one
    // endpoint. Otherwise a rapid replacement/stop would jump discontinuously.
    Snapshot(MotionPose),
}

impl Outgoing {
    fn sample(&self) -> MotionPose {
        match self {
            Self::Playback(playback) => playback.sample(),
            Self::Snapshot(pose) => pose.clone(),
        }
    }

    fn advance(&mut self, seconds: f64) {
        if let Self::Playback(playback) = self {
            playback.advance(seconds);
        }
    }
}

#[derive(Debug)]
struct Fade {
    outgoing: Outgoing,
    elapsed: f64,
    duration: f64,
}

impl Fade {
    fn new(outgoing: Outgoing, duration: f32) -> Option<Self> {
        (duration > 0.0).then_some(Self {
            outgoing,
            elapsed: 0.0,
            duration: f64::from(duration),
        })
    }

    fn sample(&self, incoming: MotionPose) -> MotionPose {
        MotionPose::blend(
            self.outgoing.sample(),
            incoming,
            (self.elapsed / self.duration).clamp(0.0, 1.0) as f32,
        )
    }
}

fn advance_fade(fade: &mut Option<Fade>, seconds: f64) {
    if let Some(current) = fade {
        current.outgoing.advance(seconds);
        current.elapsed += seconds;
        if current.elapsed >= current.duration {
            *fade = None;
        }
    }
}

#[derive(Debug)]
struct IdleCycle {
    clips: Vec<RegisteredMotion>,
    duration: f64,
    index: usize,
    current: Playback,
    fade: Option<Fade>,
}

impl IdleCycle {
    fn new(clips: Vec<RegisteredMotion>) -> Self {
        let current = Playback::new(
            clips[0].clone(),
            clips.len() == 1,
            MotionPlayOptions::default(),
        );
        let duration = clips
            .iter()
            .map(|entry| f64::from(entry.clip.duration_secs()))
            .sum();
        Self {
            clips,
            duration,
            index: 0,
            current,
            fade: None,
        }
    }

    fn sample(&self) -> MotionPose {
        let incoming = self.current.sample();
        match &self.fade {
            Some(fade) => fade.sample(incoming),
            None => incoming,
        }
    }

    fn outgoing(&self) -> Outgoing {
        if self.fade.is_some() {
            Outgoing::Snapshot(self.sample())
        } else {
            Outgoing::Playback(self.current.clone())
        }
    }

    fn advance(&mut self, seconds: f64) {
        if self.clips.len() == 1 {
            self.current.advance(seconds);
            advance_fade(&mut self.fade, seconds);
            return;
        }
        // An all-static cycle has no timeline boundary at which to advance.
        if self.duration == 0.0 {
            advance_fade(&mut self.fade, seconds);
            return;
        }
        let mut remaining = seconds;
        let mut crossed_boundary = false;
        loop {
            let to_end = self.current.time_to_finish();
            if remaining < to_end {
                self.current.advance(remaining);
                advance_fade(&mut self.fade, remaining);
                break;
            }
            self.current.advance(to_end);
            advance_fade(&mut self.fade, to_end);
            remaining -= to_end;
            let previous = self.current.clone();
            self.index = (self.index + 1) % self.clips.len();
            self.current = Playback::new(
                self.clips[self.index].clone(),
                false,
                MotionPlayOptions::default(),
            );
            self.fade = Fade::new(Outgoing::Playback(previous), IDLE_CROSSFADE_SECS);
            if !crossed_boundary && remaining >= self.duration {
                // Whole cycles are periodic; retain the boundary fade while
                // avoiding unbounded work after a long suspended render frame.
                remaining = remaining.rem_euclid(self.duration);
            }
            crossed_boundary = true;
            if remaining == 0.0 && self.current.entry.clip.duration_secs() > 0.0 {
                break;
            }
        }
    }
}

/// Replacement mixer with independent base-idle and transient ownership.
#[derive(Debug)]
pub struct NamedMotionMixer {
    registry: MotionRegistry,
    idle: Option<IdleCycle>,
    active: Option<Playback>,
    fade: Option<Fade>,
    ownership: MotionOwnership,
    base_pose: MotionPose,
}

impl NamedMotionMixer {
    /// Create an empty player around an existing catalog.
    pub fn new(registry: MotionRegistry) -> Self {
        Self {
            registry,
            idle: None,
            active: None,
            fade: None,
            ownership: MotionOwnership::default(),
            base_pose: MotionPose::default(),
        }
    }

    /// Supply the independently animated procedural/companion idle pose.
    pub fn set_base_pose(&mut self, pose: MotionPose) {
        self.base_pose = pose;
    }

    /// Whether a transient, fade, or registered idle still needs evaluation.
    pub fn has_playback(&self) -> bool {
        self.active.is_some() || self.fade.is_some() || self.idle.is_some()
    }

    /// Actual resolved loop and sanitized playback options for diagnostics.
    pub fn active_state(&self) -> Option<(&str, MotionPlayOptions)> {
        self.active.as_ref().map(|active| {
            (
                active.entry.name.as_str(),
                MotionPlayOptions {
                    loop_clip: Some(active.looping),
                    crossfade_secs: active.return_fade,
                    time_scale: active.time_scale,
                },
            )
        })
    }

    /// The current named-clip catalog.
    pub fn registry(&self) -> &MotionRegistry {
        &self.registry
    }

    /// Register imported clips without replacing the mixer or its playback.
    pub fn registry_mut(&mut self) -> &mut MotionRegistry {
        &mut self.registry
    }

    /// The body/facial ownership policy used by this player.
    pub fn ownership(&self) -> MotionOwnership {
        self.ownership
    }

    /// Replace the base idle with a single repeating clip.
    pub fn set_idle(&mut self, name: &str) -> Result<(), MotionError> {
        self.set_idle_cycle(&[name])
    }

    /// Set a repeating single idle or a rotating, one-shot multi-clip cycle.
    pub fn set_idle_cycle(&mut self, names: &[&str]) -> Result<(), MotionError> {
        if names.is_empty() {
            return Err(MotionError::EmptyIdleCycle);
        }
        let clips = names
            .iter()
            .map(|name| {
                self.registry
                    .lookup(name)
                    .cloned()
                    .ok_or_else(|| MotionError::UnknownMotion((*name).to_owned()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let outgoing = self.idle.as_ref().map(IdleCycle::outgoing);
        let mut idle = IdleCycle::new(clips);
        idle.fade = outgoing.and_then(|pose| Fade::new(pose, IDLE_CROSSFADE_SECS));
        self.idle = Some(idle);
        Ok(())
    }

    /// Canonical name of the current cycle/idle clip.
    pub fn current_idle(&self) -> Option<&str> {
        self.idle
            .as_ref()
            .map(|idle| idle.current.entry.name.as_str())
    }

    /// Canonical transient name, or `None` while idle/returning to idle.
    pub fn active_motion(&self) -> Option<&str> {
        self.active
            .as_ref()
            .map(|active| active.entry.name.as_str())
    }

    /// Play a named body motion; stop aliases use the fixed 0.3-second stop fade.
    pub fn play_motion(
        &mut self,
        name: &str,
        options: MotionPlayOptions,
    ) -> Result<(), MotionError> {
        let (key, loop_suffix) = split_loop_key(name);
        if is_stop(key) {
            self.stop_motion(STOP_CROSSFADE_SECS);
            return Ok(());
        }
        let entry = self
            .registry
            .lookup(key)
            .cloned()
            .ok_or_else(|| MotionError::UnknownMotion(key.to_owned()))?;
        let options = options.sanitized();
        let looping = options
            .loop_clip
            .unwrap_or(loop_suffix || entry.default_loop);
        let fade = if options.crossfade_secs > 0.0 {
            Fade::new(self.outgoing(), options.crossfade_secs)
        } else {
            None
        };
        self.active = Some(Playback::new(entry, looping, options));
        self.fade = fade;
        Ok(())
    }

    /// Fade a transient out and restore the independently advancing idle cycle.
    pub fn stop_motion(&mut self, fade_secs: f32) {
        if self.active.is_none() && self.fade.is_none() {
            return;
        }
        let fade_secs = finite_option(fade_secs, STOP_CROSSFADE_SECS, 60.0);
        let fade = if fade_secs > 0.0 {
            Fade::new(self.outgoing(), fade_secs)
        } else {
            None
        };
        self.active = None;
        self.fade = fade;
    }

    /// Advance by finite, nonnegative elapsed seconds; invalid deltas are ignored.
    ///
    /// Finishes split the elapsed interval so a large frame also advances the
    /// return fade, rather than losing the time after a one-shot's endpoint.
    pub fn update(&mut self, delta_secs: f32) {
        let seconds = if delta_secs.is_finite() {
            f64::from(delta_secs.max(0.0))
        } else {
            0.0
        };
        if let Some(active) = &self.active {
            let to_end = active.time_to_finish();
            if to_end <= seconds {
                let return_fade = active.return_fade;
                self.advance(to_end);
                let fade = if return_fade > 0.0 {
                    Fade::new(self.outgoing(), return_fade)
                } else {
                    None
                };
                self.active = None;
                self.fade = fade;
                self.advance(seconds - to_end);
                return;
            }
        }
        self.advance(seconds);
    }

    /// Sample the current blend without advancing time or changing ownership.
    pub fn sample(&self) -> MotionPose {
        let incoming = if let Some(active) = &self.active {
            self.base_pose.clone().overlay(active.sample())
        } else if let Some(idle) = &self.idle {
            self.base_pose.clone().overlay(idle.sample())
        } else {
            self.base_pose.clone()
        };
        match &self.fade {
            Some(fade) => MotionPose::blend(
                self.base_pose.clone().overlay(fade.outgoing.sample()),
                incoming,
                (fade.elapsed / fade.duration).clamp(0.0, 1.0) as f32,
            ),
            None => incoming,
        }
    }

    fn outgoing(&self) -> Outgoing {
        if self.fade.is_some() {
            Outgoing::Snapshot(self.sample())
        } else if let Some(active) = &self.active {
            Outgoing::Playback(active.clone())
        } else if let Some(idle) = &self.idle {
            idle.outgoing()
        } else {
            Outgoing::Snapshot(self.base_pose.clone())
        }
    }

    fn advance(&mut self, seconds: f64) {
        if let Some(idle) = &mut self.idle {
            idle.advance(seconds);
        }
        if let Some(active) = &mut self.active {
            active.advance(seconds);
        }
        advance_fade(&mut self.fade, seconds);
    }
}

fn finite_option(value: f32, fallback: f32, maximum: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, maximum)
    } else {
        fallback
    }
}

fn split_loop_key(name: &str) -> (&str, bool) {
    let name = name.trim();
    if name
        .get(name.len().saturating_sub(5)..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case("#loop"))
    {
        (name[..name.len() - 5].trim_end(), true)
    } else {
        (name, false)
    }
}

fn is_stop(name: &str) -> bool {
    name.is_empty() || name.eq_ignore_ascii_case("stop") || name.eq_ignore_ascii_case("__STOP__")
}

pub(crate) fn normalized_quat(quaternion: [f32; 4]) -> [f32; 4] {
    let norm = quaternion
        .iter()
        .map(|value| f64::from(*value).powi(2))
        .sum::<f64>()
        .sqrt();
    if !norm.is_finite() || norm == 0.0 {
        return IDENTITY;
    }
    quaternion.map(|value| (f64::from(value) / norm) as f32)
}

/// Normalize and slerp unit quaternions along the shortest rotation path.
///
/// Antipodal inputs are sign-flipped before interpolation. Invalid weight uses
/// the first endpoint; invalid/zero quaternions become the identity rotation.
pub fn shortest_path_slerp(from: [f32; 4], to: [f32; 4], weight: f32) -> [f32; 4] {
    let from = normalized_quat(from);
    let mut to = normalized_quat(to);
    let weight = f64::from(finite_option(weight, 0.0, 1.0));
    let mut dot = from
        .iter()
        .zip(to)
        .map(|(a, b)| f64::from(*a) * f64::from(b))
        .sum::<f64>();
    if dot < 0.0 {
        to = to.map(|value| -value);
        dot = -dot;
    }
    let dot = dot.clamp(0.0, 1.0);
    let (a, b) = if dot > 0.9995 {
        (1.0 - weight, weight)
    } else {
        let angle = dot.acos();
        let denominator = angle.sin();
        (
            ((1.0 - weight) * angle).sin() / denominator,
            (weight * angle).sin() / denominator,
        )
    };
    normalized_quat(std::array::from_fn(|index| {
        (f64::from(from[index]) * a + f64::from(to[index]) * b) as f32
    }))
}

pub(crate) fn lerp_position(from: [f32; 3], to: [f32; 3], weight: f32) -> [f32; 3] {
    let weight = f64::from(weight);
    std::array::from_fn(|index| {
        (f64::from(from[index]) * (1.0 - weight) + f64::from(to[index]) * weight) as f32
    })
}
