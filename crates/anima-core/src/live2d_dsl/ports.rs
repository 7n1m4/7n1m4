// SPDX-License-Identifier: GPL-3.0-or-later

//! VM output ports, ported from `packages/live2d-runtime/src/ports.ts`.
//!
//! The runtime's only surface to the host: every field is an optional
//! callback and every absence is a no-op, so hosts implement progressively
//! (TS `Live2DRuntimePorts`, all fields optional). Per spec S0 §10 the
//! nested TS sink interfaces flatten into `Arc<dyn Fn>` fields on one
//! struct. `stopAllMotions` has no port field: the TS VM never calls it
//! (spec §5 note), and `hit_areas` has no port either (VM-internal flags).

use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::live2d_dsl::types::{DslEntry, MotionRef, ResolvedChoice};

/// Persistent affinity store supplied by the host (TS `IIntimacyStore`).
pub trait IntimacyStore: Send + Sync {
    /// Current persistent intimacy score.
    fn get_intimacy(&self) -> f64;
    /// Apply a bonus/penalty delta.
    fn add_intimacy(&self, delta: f64);
}

/// Options forwarded with a bound-sound play (TS `playSound` options bag).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SoundOptions {
    /// Target channel (0 = voice, 1 = BGM, 2 = ENV by convention).
    pub channel: i64,
    /// Loop flag from the entry, when declared.
    pub is_loop: Option<bool>,
    /// Volume from the entry, when declared.
    pub volume: Option<f64>,
}

/// A text line emitted through the text port (TS `showText` payload).
#[derive(Debug, Clone, PartialEq)]
pub struct TextEvent {
    /// Interpolated text.
    pub text: String,
    /// Display duration from the entry, when present.
    pub duration: Option<f64>,
    /// The entry that produced the text (the TS `rawEntry`).
    pub entry: DslEntry,
}

/// A `Choices` menu suspended pending
/// [`super::interpreter::DslVirtualMachine::select_choice`]
/// (TS `showChoices` payload / VM pending state).
#[derive(Debug, Clone, PartialEq)]
pub struct PendingChoices {
    /// Interpolated entry text, when the entry carried any.
    pub text: Option<String>,
    /// Entry text duration, forwarded verbatim.
    pub text_duration: Option<f64>,
    /// Interpolated choices in manifest order.
    pub choices: Vec<ResolvedChoice>,
    /// The entry that presented the menu (the TS `rawEntry`).
    pub entry: DslEntry,
}

/// Costume-swap callback (`change_cos` and its pre-swap hook): model file
/// plus optional texture index.
pub type CostumeFn = Arc<dyn Fn(String, Option<i64>) + Send + Sync>;

/// One recorded costume swap in the test recorders.
pub type CostumeSwap = (String, Option<i64>);

/// The VM's only output surface: optional host callbacks mirroring the TS
/// ports (`motion`, `sound`, `expression`, `costume`, `tracking`,
/// `texture`, `events`, `intimacy`, `clock`). All callbacks must be
/// `Send + Sync`.
#[derive(Default)]
pub struct Live2dPorts {
    /// Play a motion (`start_mtn`).
    pub start_motion: Option<Arc<dyn Fn(MotionRef) + Send + Sync>>,
    /// Gate a motion pool (`motions enable|disable`).
    pub set_motion_group_enabled: Option<Arc<dyn Fn(MotionRef, bool) + Send + Sync>>,
    /// Play a bound sound file.
    pub play_sound: Option<Arc<dyn Fn(String, SoundOptions) + Send + Sync>>,
    /// Stop a sound channel (`stop_sound`).
    pub stop_sound: Option<Arc<dyn Fn(i64) + Send + Sync>>,
    /// Apply an expression file.
    pub apply_expression: Option<Arc<dyn Fn(String) + Send + Sync>>,
    /// Clear persistent expressions (`clear_exp`).
    pub clear_expressions: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Swap the costume/model (`change_cos`); the VM preserves heap and
    /// intimacy across the swap.
    pub change_costume: Option<CostumeFn>,
    /// Toggle gaze tracking (`mouse_tracking`).
    pub set_mouse_tracking: Option<Arc<dyn Fn(bool) + Send + Sync>>,
    /// Toggle eye blink (`eye_blink`).
    pub set_eye_blink: Option<Arc<dyn Fn(bool) + Send + Sync>>,
    /// Replace a texture (`replace_tex`).
    pub replace_texture: Option<Arc<dyn Fn(i64, String) + Send + Sync>>,
    /// Emit a text line.
    pub show_text: Option<Arc<dyn Fn(TextEvent) + Send + Sync>>,
    /// Present a pending `Choices` menu.
    pub show_choices: Option<Arc<dyn Fn(PendingChoices) + Send + Sync>>,
    /// Fired before a costume swap (crossfade hook).
    pub on_costume_will_swap: Option<CostumeFn>,
    /// Fired after intimacy bonus write-back.
    pub on_intimacy_changed: Option<Arc<dyn Fn(f64, f64) + Send + Sync>>,
    /// Persistent intimacy store; absent reads as 0 and skips write-back.
    pub intimacy: Option<Arc<dyn IntimacyStore>>,
    /// Epoch-millisecond clock (drives `{$timenow}` and `TimeLimit`).
    pub clock: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
    /// RNG producing values in `[0, 1)`; `None` selects [`default_random`].
    pub random: Option<Arc<dyn Fn() -> f64 + Send + Sync>>,
}

/// Default RNG: SplitMix64 seeded from system-time nanos (no `rand`
/// dependency in anima-core, spec S0 §10). Returns values in `[0, 1)`.
pub fn default_random() -> Arc<dyn Fn() -> f64 + Send + Sync> {
    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let state = Arc::new(Mutex::new(seed ^ 0xA076_1D64_78BD_642F));
    Arc::new(move || {
        let mut z = {
            let mut guard = state.lock().expect("rng state mutex");
            *guard = guard.wrapping_add(0x9E37_79B9_7F4A_7C15);
            *guard
        };
        // SplitMix64 finalizer.
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z as f64) / (u64::MAX as f64 + 1.0)
    })
}
