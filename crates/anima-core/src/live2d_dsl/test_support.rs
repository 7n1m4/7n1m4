// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared test support for the Live2D DSL harness mirrors.
//!
//! The TS harness (`scripts/tests/live2d-dsl-harness/test-dsl-interpreter.ts`)
//! records every port call through a `makeHost` recorder and drives the VM
//! with seeded RNGs (`() => 0`). This module is the Rust twin of that
//! recorder plus the deterministic RNG seam and the inline fixture groups
//! the harness scenarios need. Nothing here is production code: it is
//! compiled only under `#[cfg(test)]` (wired by the module owner).
//!
//! Fixture provenance (wave49 spec `/tmp/wave49-spec-fixtures.md`):
//! - The on-disk model fixtures (`apps/stage-edge/.models/live2d_2262182171/`
//!   and `live2d_3626567931/`) are ABSENT at HEAD `8e47efa6a`, so H-S1/H-S2/
//!   H-S3/H-S5/H-S6 and the env-gated integration/headless suites cannot run
//!   against the real manifests here.
//! - [`flandre_groups`] / [`kasane_groups`] below are therefore SYNTHETIC
//!   groups rebuilt from the derivable assert properties in the fixtures
//!   spec (§"Minimal synthetic groups derivable"): group names, ladder
//!   bounds, bonuses, command strings and guard codes are exactly the
//!   strings the harness asserts pin; unasserted entry details are not
//!   claimed to reconstruct the originals.
//! - [`swap_groups`] (S7) and [`choice_groups`] (S4) are the harness's own
//!   inline `loadGroups` payloads quoted verbatim; they need no file.
//!
//! Determinism: [`RecorderHost::ports`] always injects a constant RNG and
//! [`seeded_random`] provides a SplitMix64 stream for statistical bands
//! (the TS selector proportionality rolls, V43). No `rand` dependency.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::ports::{IntimacyStore, Live2dPorts, SoundOptions};
use super::types::{DslChoice, DslEntry, DslMotionGroup, IntimacyBounds, MotionRef, VarFloat};

/// Convenience constructor for a Type 1 guard clause.
pub fn vf1(name: &str, code: &str) -> VarFloat {
    VarFloat::condition(name, code)
}

/// Convenience constructor for a Type 2 mutation clause.
pub fn vf2(name: &str, code: &str) -> VarFloat {
    VarFloat::mutation(name, code)
}

/// Convenience constructor for a named motion group.
pub fn grp(name: &str, entries: Vec<DslEntry>) -> DslMotionGroup {
    DslMotionGroup {
        name: name.to_string(),
        entries,
    }
}

/// Entry with a `Min`/`Max` ladder rung and a bonus (harness S1/S3 shape).
fn gated_entry(
    min: Option<f64>,
    max: Option<f64>,
    bonus: Option<f64>,
    mut entry: DslEntry,
) -> DslEntry {
    entry.intimacy = Some(IntimacyBounds { min, max, bonus });
    entry
}

/// Deterministic SplitMix64 RNG stream in `[0, 1)` (same finalizer as
/// [`super::ports::default_random`], but seeded so statistical bands are
/// reproducible). Two generators from the same seed yield identical
/// sequences; that is the point — bands assert stability, not sameness
/// across seeds.
pub fn seeded_random(seed: u64) -> Arc<dyn Fn() -> f64 + Send + Sync> {
    let state = Arc::new(Mutex::new(seed));
    Arc::new(move || {
        let mut z = {
            let mut guard = state.lock().expect("seeded rng state mutex");
            *guard = guard.wrapping_add(0x9E37_79B9_7F4A_7C15);
            *guard
        };
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z as f64) / (u64::MAX as f64 + 1.0)
    })
}

/// Constant RNG closure (harness scenarios inject `() => 0`).
pub fn const_random(value: f64) -> Arc<dyn Fn() -> f64 + Send + Sync> {
    Arc::new(move || value)
}

/// In-memory intimacy store backing [`RecorderHost`]. Raw by default
/// (mirrors the production `MemIntimacy` under test elsewhere); pass
/// `clamp: true` via [`RecorderHost::new_clamped`] to mirror the harness
/// S6 stand-in store (`test-dsl-interpreter.ts:411-422`), which clamps
/// to `[0, 100000]`. The clamp itself is harness code, not VM behavior.
struct HostIntimacy {
    value: Arc<Mutex<f64>>,
    clamp: bool,
}

impl IntimacyStore for HostIntimacy {
    fn get_intimacy(&self) -> f64 {
        *self.value.lock().expect("intimacy mutex")
    }

    fn add_intimacy(&self, delta: f64) {
        let mut guard = self.value.lock().expect("intimacy mutex");
        *guard += delta;
        if self.clamp {
            *guard = guard.clamp(0.0, 100_000.0);
        }
    }
}

/// Recording host mirroring the TS harness `makeHost()` recorder
/// (`test-dsl-interpreter.ts:94-141`): every port call lands in a lockable
/// vec/map the tests assert against after dispatch.
#[derive(Default)]
pub struct RecorderHost {
    /// Current intimacy score held by the store.
    pub intimacy_value: Arc<Mutex<f64>>,
    /// Clamp the store to `[0, 100000]` on write (harness S6 stand-in).
    clamp: bool,
    /// Every `start_mtn` target, in call order.
    pub motions: Arc<Mutex<Vec<MotionRef>>>,
    /// Render-side motion-pool gate mirror set by `motions` commands.
    pub gates: Arc<Mutex<HashMap<String, bool>>>,
    /// Groups the recorder stopped when the gate disabled them.
    pub stopped_groups: Arc<Mutex<Vec<String>>>,
    /// `(file, SoundOptions)` for every bound-sound play.
    pub sounds: Arc<Mutex<Vec<(String, SoundOptions)>>>,
    /// Channels stopped via `stop_sound`.
    pub stopped_sounds: Arc<Mutex<Vec<i64>>>,
    /// Expression files applied via bound `Expression`.
    pub applied_expressions: Arc<Mutex<Vec<String>>>,
    /// `clear_exp` call count.
    pub cleared_expressions: Arc<Mutex<i64>>,
    /// `(modelFile, index)` for every `change_costume` call.
    pub costume_swaps: Arc<Mutex<Vec<crate::live2d_dsl::ports::CostumeSwap>>>,
    /// `(modelFile, index)` for every `on_costume_will_swap` firing.
    pub costume_will_swap: Arc<Mutex<Vec<crate::live2d_dsl::ports::CostumeSwap>>>,
    /// `mouse_tracking` enable values, in call order.
    pub mouse_tracking: Arc<Mutex<Vec<bool>>>,
    /// `eye_blink` enable values, in call order.
    pub eye_blink: Arc<Mutex<Vec<bool>>>,
    /// `(textureIndex, file)` for every `replace_tex`.
    pub textures: Arc<Mutex<Vec<(i64, String)>>>,
    /// Every text emitted through `showText`.
    pub texts: Arc<Mutex<Vec<String>>>,
    /// Number of `showChoices` presentations.
    pub choices_presented: Arc<Mutex<i64>>,
    /// `(next, delta)` for every `onIntimacyChanged` firing.
    pub intimacy_changes: Arc<Mutex<Vec<(f64, f64)>>>,
}

impl RecorderHost {
    /// Recorder with a raw (unclamped) intimacy store seeded at `intimacy`.
    pub fn new(intimacy: f64) -> Self {
        let host = Self::default();
        *host.intimacy_value.lock().expect("intimacy mutex") = intimacy;
        host
    }

    /// Recorder whose store clamps writes to `[0, 100000]` (harness S6
    /// stand-in; the clamp is test code, not VM code).
    pub fn new_clamped(intimacy: f64) -> Self {
        let host = Self {
            clamp: true,
            ..Self::default()
        };
        *host.intimacy_value.lock().expect("intimacy mutex") = intimacy;
        host
    }

    /// Current intimacy score.
    pub fn intimacy(&self) -> f64 {
        *self.intimacy_value.lock().expect("intimacy mutex")
    }

    /// Seed the store directly (used between dispatch phases).
    pub fn set_intimacy(&self, value: f64) {
        *self.intimacy_value.lock().expect("intimacy mutex") = value;
    }

    /// Build the VM ports. `random` is the injected RNG (the harness uses
    /// `() => 0`; statistical tests pass [`seeded_random`]).
    pub fn ports(&self, random: Arc<dyn Fn() -> f64 + Send + Sync>) -> Live2dPorts {
        let motions = self.motions.clone();
        let gates = self.gates.clone();
        let stopped_groups = self.stopped_groups.clone();
        let sounds = self.sounds.clone();
        let stopped_sounds = self.stopped_sounds.clone();
        let applied = self.applied_expressions.clone();
        let cleared = self.cleared_expressions.clone();
        let costume_swaps = self.costume_swaps.clone();
        let will_swap = self.costume_will_swap.clone();
        let mouse_tracking = self.mouse_tracking.clone();
        let eye_blink = self.eye_blink.clone();
        let textures = self.textures.clone();
        let texts = self.texts.clone();
        let choices_presented = self.choices_presented.clone();
        let intimacy_changes = self.intimacy_changes.clone();
        Live2dPorts {
            start_motion: Some(Arc::new(move |motion_ref| {
                motions.lock().expect("motions mutex").push(motion_ref);
            })),
            set_motion_group_enabled: Some(Arc::new(move |motion_ref, enabled| {
                gates
                    .lock()
                    .expect("gates mutex")
                    .insert(motion_ref.group.clone(), enabled);
                if !enabled {
                    stopped_groups
                        .lock()
                        .expect("stopped groups mutex")
                        .push(motion_ref.group.clone());
                }
            })),
            play_sound: Some(Arc::new(move |file, options| {
                sounds.lock().expect("sounds mutex").push((file, options));
            })),
            stop_sound: Some(Arc::new(move |channel| {
                stopped_sounds
                    .lock()
                    .expect("stopped sounds mutex")
                    .push(channel);
            })),
            apply_expression: Some(Arc::new(move |file| {
                applied
                    .lock()
                    .expect("applied expressions mutex")
                    .push(file);
            })),
            clear_expressions: Some(Arc::new(move || {
                *cleared.lock().expect("cleared mutex") += 1;
            })),
            change_costume: Some(Arc::new(move |model_file, index| {
                costume_swaps
                    .lock()
                    .expect("costume swaps mutex")
                    .push((model_file, index));
            })),
            set_mouse_tracking: Some(Arc::new(move |enabled| {
                mouse_tracking
                    .lock()
                    .expect("mouse tracking mutex")
                    .push(enabled);
            })),
            set_eye_blink: Some(Arc::new(move |enabled| {
                eye_blink.lock().expect("eye blink mutex").push(enabled);
            })),
            replace_texture: Some(Arc::new(move |index, file| {
                textures.lock().expect("textures mutex").push((index, file));
            })),
            show_text: Some(Arc::new(move |event| {
                texts.lock().expect("texts mutex").push(event.text);
            })),
            show_choices: Some(Arc::new(move |_| {
                *choices_presented.lock().expect("choices presented mutex") += 1;
            })),
            on_costume_will_swap: Some(Arc::new(move |model_file, index| {
                will_swap
                    .lock()
                    .expect("will swap mutex")
                    .push((model_file, index));
            })),
            on_intimacy_changed: Some(Arc::new(move |next, delta| {
                intimacy_changes
                    .lock()
                    .expect("intimacy changes mutex")
                    .push((next, delta));
            })),
            intimacy: Some(Arc::new(HostIntimacy {
                value: self.intimacy_value.clone(),
                clamp: self.clamp,
            })),
            random: Some(random),
            ..Default::default()
        }
    }

    /// Ports with a constant RNG sample (harness default `() => 0`).
    pub fn ports_const(&self, value: f64) -> Live2dPorts {
        self.ports(const_random(value))
    }
}

// ---------------------------------------------------------------------
// Inline fixture groups. S7/S4 are verbatim harness payloads; the
// FLANDRE/KASANE groups are synthetic rebuilds from the derivable
// assert properties (fixtures spec §"Minimal synthetic groups").
// ---------------------------------------------------------------------

/// Harness S7 inline groups, verbatim (`test-dsl-interpreter.ts:298-304`).
/// Pins H32–H46 (change_cos path/index/lane/alias forms).
pub fn swap_groups() -> Vec<DslMotionGroup> {
    vec![
        grp(
            "SwapPath",
            vec![DslEntry {
                command: Some("change_cos model1.json".to_string()),
                ..Default::default()
            }],
        ),
        grp(
            "SwapIndex",
            vec![DslEntry {
                command: Some("change_cos 2".to_string()),
                ..Default::default()
            }],
        ),
        grp(
            "SwapIndexLane",
            vec![DslEntry {
                command: Some("change_cos #3".to_string()),
                ..Default::default()
            }],
        ),
        grp(
            "SwapAlias",
            vec![DslEntry {
                command: Some("ChangeCos 1".to_string()),
                ..Default::default()
            }],
        ),
        grp(
            "BumpIntimacy",
            vec![gated_entry(None, None, Some(50.0), DslEntry::default())],
        ),
    ]
}

/// Harness S4 inline groups, verbatim (`test-dsl-interpreter.ts:458-475`).
/// Pins H57–H65 (double-click guard, menu open, choice 送礼).
pub fn choice_groups() -> Vec<DslMotionGroup> {
    vec![
        grp(
            "DoubliClick",
            vec![DslEntry {
                text: Some("菜单{$br}好感度: {$vi_IntimacyVI}".to_string()),
                choices: vec![
                    DslChoice {
                        text: "送礼".to_string(),
                        next_mtn: Some("送礼菜单#99".to_string()),
                    },
                    DslChoice {
                        text: "动作菜单".to_string(),
                        next_mtn: Some("动作菜单#99".to_string()),
                    },
                ],
                var_floats: vec![
                    vf1("DoubleClickTimer", "greater 0"),
                    vf2("DoubleClickTimer", "assign 0"),
                ],
                ..Default::default()
            }],
        ),
        grp(
            "DoubliClickAdd",
            vec![DslEntry {
                var_floats: vec![vf2("DoubleClickTimer", "add 1")],
                ..Default::default()
            }],
        ),
        grp(
            "送礼菜单#99",
            vec![DslEntry {
                command: Some("start_mtn GiftMotion".to_string()),
                ..Default::default()
            }],
        ),
    ]
}

/// Synthetic FLANDRE (2262182171) groups rebuilt from the derivable
/// assert properties (fixtures spec): Taphead (5 ungated `Bonus +1`
/// entries; one chain emits `start_mtn Face#2` then `clear_exp`),
/// Tapbody (Min 20/40/60/80/100 ladder + Max 19 fallback text
/// `好感度大于20解锁`, Min:20 command references `B40`), plus the
/// `Next:*` chains S2 needs. Pins H01–H22, H47–H53.
pub fn flandre_groups() -> Vec<DslMotionGroup> {
    // Taphead: five ungated entries, each Bonus +1. The first entry's
    // chain is the derived `start_mtn Face#2:01;clear_exp` (fixtures
    // spec §9 inline-derivable strings; lane `2` comes from the H06
    // assert label "Face lane 2").
    let taphead_chain = "start_mtn Face#2:01;clear_exp";
    let mut taphead_entries: Vec<DslEntry> = Vec::with_capacity(5);
    for i in 0..5 {
        let command = if i == 0 {
            Some(taphead_chain.to_string())
        } else {
            Some(format!("start_mtn B1{i}"))
        };
        taphead_entries.push(gated_entry(
            None,
            None,
            Some(1.0),
            DslEntry {
                command,
                ..Default::default()
            },
        ));
    }

    // Tapbody ladder: Min 20/40/60/80/100 command entries (Bonus +1)
    // plus a Max 19 fallback carrying the locked text and no Bonus.
    // The Min:20 entry's command references group B40 (H12 pins that
    // below-gate dispatches never emit it).
    let mut tapbody_entries: Vec<DslEntry> = vec![gated_entry(
        None,
        Some(19.0),
        None,
        DslEntry {
            text: Some("好感度大于20解锁".to_string()),
            ..Default::default()
        },
    )];
    for min in [20.0, 40.0, 60.0, 80.0, 100.0] {
        let command = if min == 20.0 {
            "start_mtn B40".to_string()
        } else {
            format!("start_mtn B{min}")
        };
        tapbody_entries.push(gated_entry(
            Some(min),
            None,
            Some(1.0),
            DslEntry {
                command: Some(command),
                ..Default::default()
            },
        ));
    }

    vec![
        grp("Taphead", taphead_entries),
        grp("TapHandL", vec![DslEntry::default()]),
        grp("TapHandR", vec![DslEntry::default()]),
        grp("Tapbody", tapbody_entries),
        // S1 ladder: the B40 target group is present so the start_mtn
        // chain terminates in an empty entry (the VM re-dispatches
        // held groups; the port recorder still sees the B40 motion).
        grp("B40", vec![DslEntry::default()]),
        // S2 sequencing chains.
        grp(
            "Next",
            vec![
                DslEntry {
                    name: Some("cos".to_string()),
                    command: Some("change_cos model1.json".to_string()),
                    ..Default::default()
                },
                DslEntry {
                    name: Some("Leaveoff".to_string()),
                    command: Some("motions disable Leave60_70_80".to_string()),
                    ..Default::default()
                },
                DslEntry {
                    name: Some("Leaveon".to_string()),
                    command: Some("motions enable Leave60_70_80".to_string()),
                    ..Default::default()
                },
                DslEntry {
                    name: Some("011501_002_05_02".to_string()),
                    command: Some("start_mtn Sound#1:011501_002_05_02".to_string()),
                    ..Default::default()
                },
            ],
        ),
        // S5 pool-gate dispatch target.
        grp(
            "Leave60_70_80",
            vec![DslEntry {
                command: Some("start_mtn Sound#1:011501_017".to_string()),
                ..Default::default()
            }],
        ),
    ]
}

/// Synthetic KASANE (3626567931) groups rebuilt from the derivable
/// assert properties (fixtures spec): head 普通 (ChatTimer
/// `assign rand(20,25)`, Bonus +50), head 触摸-头 (Min 0, Bonus +50),
/// Hip 腿 (Min 0 / Max 1899, Bonus -50), head 节日 (InValentine guard,
/// ChatTimer re-roll). Pins H23–H31, H54–H56.
pub fn kasane_groups() -> Vec<DslMotionGroup> {
    vec![
        grp(
            "DREFTouchBoxHead-互动-抚摸-普通",
            vec![gated_entry(
                None,
                None,
                Some(50.0),
                DslEntry {
                    var_floats: vec![vf2("ChatTimer", "assign rand(20,25)")],
                    ..Default::default()
                },
            )],
        ),
        grp(
            "DREFTouchBoxHead-互动-触摸-头",
            vec![gated_entry(
                Some(0.0),
                None,
                Some(50.0),
                DslEntry::default(),
            )],
        ),
        grp(
            "DREFTouchBoxHip-互动-抚摸-腿",
            vec![gated_entry(
                Some(0.0),
                Some(1899.0),
                Some(-50.0),
                DslEntry::default(),
            )],
        ),
        grp(
            "DREFTouchBoxHead-互动-抚摸-节日",
            vec![DslEntry {
                var_floats: vec![
                    vf1("InValentine", "equal 1"),
                    vf2("ChatTimer", "assign rand(20,25)"),
                ],
                ..Default::default()
            }],
        ),
    ]
}

/// Inline manifest JSON for the synthetic FLANDRE groups, in the raw
/// `FileReferences.Motions` shape the TS harness feeds `capture`
/// (`test-dsl-interpreter.ts:143-148`). Pins H01 (capture presence of
/// Taphead/Tapbody/TapHandL/TapHandR) and the capture leg of V22/V23.
pub fn flandre_manifest_json() -> serde_json::Value {
    serde_json::json!({
        "Taphead": [
            { "Command": "start_mtn Face#2:01;clear_exp", "Intimacy": { "Bonus": 1 } }
        ],
        "Tapbody": [
            { "Text": "好感度大于20解锁", "Intimacy": { "Max": 19 } },
            { "Command": "start_mtn B40", "Intimacy": { "Min": 20, "Bonus": 1 } }
        ],
        "TapHandL": [{}],
        "TapHandR": [{}]
    })
}

/// Inline manifest JSON for the synthetic KASANE head-stroke group
/// (H23 capture presence pin).
pub fn kasane_manifest_json() -> serde_json::Value {
    serde_json::json!({
        "DREFTouchBoxHead-互动-抚摸-普通": [
            {
                "VarFloats": [
                    { "Name": "ChatTimer", "Type": 2, "Code": "assign rand(20,25)" }
                ],
                "Intimacy": { "Bonus": 50 }
            }
        ]
    })
}
