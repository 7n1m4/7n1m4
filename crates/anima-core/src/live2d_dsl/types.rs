// SPDX-License-Identifier: GPL-3.0-or-later

//! Live2D DSL manifest types, ported from
//! `packages/live2d-runtime/src/dsl/types.ts` (wave49 spec
//! `/tmp/wave49-live2d-spec.md` §§1-2, 6, 10).
//!
//! Only fields the VM reads are modeled; other manifest keys are dropped
//! during capture instead of riding a TS index signature. An empty
//! `var_floats` vec therefore means "absent" in Rust, whereas the TS
//! payload check treats `VarFloats: []` as present; the capture lane
//! flags that divergence in its payload check.

/// A Type 1 (guard) or Type 2 (mutation) `VarFloats` entry, manifest shape
/// `{ "Name": ..., "Type": 1 | 2, "Code": ... }`
/// (types.ts:11-24).
#[derive(Debug, Clone, PartialEq)]
pub struct VarFloat {
    /// Heap variable name.
    pub name: String,
    /// `1` = condition/guard, `2` = mutation. Other values are inert.
    pub ty: i64,
    /// Operation code, e.g. `"equal 1"`, `"assign rand(20,25)"`, `"add 15"`.
    pub code: String,
}

impl VarFloat {
    /// Build a Type 1 guard clause.
    pub fn condition(name: &str, code: &str) -> Self {
        Self {
            name: name.to_string(),
            ty: 1,
            code: code.to_string(),
        }
    }

    /// Build a Type 2 mutation clause.
    pub fn mutation(name: &str, code: &str) -> Self {
        Self {
            name: name.to_string(),
            ty: 2,
            code: code.to_string(),
        }
    }
}

/// Affinity/intimacy gate + reward (types.ts:27-31). `min`/`max` gate
/// eligibility; `bonus` is written back to the host intimacy store on
/// successful execution.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct IntimacyBounds {
    /// Minimum intimacy required (inclusive); absent = open.
    pub min: Option<f64>,
    /// Maximum intimacy allowed (inclusive); absent = open.
    pub max: Option<f64>,
    /// Intimacy delta applied on successful execution.
    pub bonus: Option<f64>,
}

/// Seasonal/time-of-day gate (types.ts:34-37). `month` marks the first
/// month of the active quarter `[Month, Month+2]`; `sustain` is an author
/// duration budget that never gates (carried for fidelity).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TimeLimitBounds {
    /// First month (1-12) of the active quarter.
    pub month: Option<i64>,
    /// Author duration budget; does not gate.
    pub sustain: Option<f64>,
}

/// A single selectable choice inside a `Choices` menu (types.ts:40-44).
/// Extra manifest keys on a choice are not modeled.
#[derive(Debug, Clone, PartialEq)]
pub struct DslChoice {
    /// Display text (may contain `{$...}` template tags).
    pub text: String,
    /// Group reference to dispatch on selection, e.g. `"Next:cos"`.
    pub next_mtn: Option<String>,
}

/// A candidate interaction entry inside a motion group (types.ts:50-73):
/// the manifest "special sauce" object pruned from `.model3.json`
/// manifests because it carries no renderable `File`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DslEntry {
    /// Optional entry name matched by `Next:<name>` / `:item` references.
    pub name: Option<String>,
    /// `;`-delimited command chain run before bound sound/expression.
    pub command: Option<String>,
    /// Command chain run after text/choices resolve, before `NextMtn`.
    pub post_command: Option<String>,
    /// Guard/mutation clauses applied atomically on execution. Empty =
    /// absent (see module docs).
    pub var_floats: Vec<VarFloat>,
    /// Intimacy gate + bonus.
    pub intimacy: Option<IntimacyBounds>,
    /// Seasonal gate.
    pub time_limit: Option<TimeLimitBounds>,
    /// Choice menu presented instead of plain text when non-empty.
    pub choices: Vec<DslChoice>,
    /// Subtitle/menu text (template-interpolated before emission).
    pub text: Option<String>,
    /// Text display duration forwarded to the host.
    pub text_duration: Option<f64>,
    /// Lottery weight; entries without a positive weight join only the
    /// uniform fallback when no entry in the pool is weighted.
    pub weight: Option<f64>,
    /// Chained group dispatched after this entry completes.
    pub next_mtn: Option<String>,
    /// Bound sound file played through the sound port.
    pub sound: Option<String>,
    /// Sound channel (0 = voice by convention).
    pub sound_channel: Option<i64>,
    /// Whether the bound sound loops.
    pub sound_loop: Option<bool>,
    /// Bound sound volume.
    pub sound_volume: Option<f64>,
    /// Bound expression file applied through the expression port.
    pub expression: Option<String>,
    /// Language variant tag matched by the VM's language preference.
    pub language: Option<String>,
}

/// A named motion group: an ordered list of candidate entries
/// (types.ts:79-82). Selection is guard-filtered, intimacy/time-gated,
/// then weight-random. Entry order is positional for `Next:<index>`.
#[derive(Debug, Clone, PartialEq)]
pub struct DslMotionGroup {
    /// Group name as declared in the manifest.
    pub name: String,
    /// Candidate entries in manifest order.
    pub entries: Vec<DslEntry>,
}

/// A normalized, language-matched choice ready for the UI bridge
/// (types.ts:85-89).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedChoice {
    /// Interpolated display text.
    pub text: String,
    /// Raw `NextMtn` reference from the manifest choice.
    pub next_mtn: Option<String>,
}

/// A target reference like `Sound#1:011501_051_01_01` or `Leave60_70_80`
/// (types.ts:104-114). Grammar: `Group[#lane][:item]`.
#[derive(Debug, Clone, PartialEq)]
pub struct MotionRef {
    /// Group/track name with the `#lane` hint stripped (e.g. `Sound`).
    pub group: String,
    /// Numeric lane parsed from `#N`; `None` when absent or non-numeric.
    pub lane: Option<i64>,
    /// Item/sub-selection after the first `:` separator.
    pub item: Option<String>,
    /// Original unparsed target string.
    pub raw: String,
}

/// A single parsed instruction from a `;`-delimited command chain
/// (types.ts:91-127): the nine cue kinds plus `noop`. Every variant
/// carries the trimmed source statement as `raw`.
#[derive(Debug, Clone, PartialEq)]
pub enum DslCommand {
    /// `start_mtn <target>` — also dispatches the target group when held.
    StartMtn {
        /// Parsed motion target.
        target: MotionRef,
        /// Trimmed source statement.
        raw: String,
    },
    /// `clear_exp`.
    ClearExp {
        /// Trimmed source statement.
        raw: String,
    },
    /// `change_cos <path>` or `change_cos <index>` (heap preserved).
    ChangeCos {
        /// Sibling manifest path; empty for the index form.
        model_file: String,
        /// Numeric costume slot for `change_cos 2` / `change_cos #2`.
        index: Option<i64>,
        /// Trimmed source statement.
        raw: String,
    },
    /// `motions enable|disable <target>`.
    Motions {
        /// Whether the pool is enabled.
        enabled: bool,
        /// Parsed motion target.
        target: MotionRef,
        /// Trimmed source statement.
        raw: String,
    },
    /// `mouse_tracking enable|disable`.
    MouseTracking {
        /// Whether gaze tracking is enabled.
        enabled: bool,
        /// Trimmed source statement.
        raw: String,
    },
    /// `eye_blink enable|disable`.
    EyeBlink {
        /// Whether eye blink is enabled.
        enabled: bool,
        /// Trimmed source statement.
        raw: String,
    },
    /// `stop_sound <channel>`.
    StopSound {
        /// Audio channel to stop (0 when unparsable).
        channel: i64,
        /// Trimmed source statement.
        raw: String,
    },
    /// `replace_tex <index> <file>`.
    ReplaceTex {
        /// Texture slot index (0 when unparsable).
        texture_index: i64,
        /// Replacement texture file (space-joined remainder).
        file: String,
        /// Trimmed source statement.
        raw: String,
    },
    /// `hit_areas enable|disable <a,b,...>`.
    HitAreas {
        /// Whether the areas are enabled.
        enabled: bool,
        /// Area names split on `,` / `，`, trimmed, empties dropped.
        targets: Vec<String>,
        /// Trimmed source statement.
        raw: String,
    },
    /// Unrecognized verb, preserved so sequencer ordering stays intact.
    Noop {
        /// Trimmed source statement.
        raw: String,
    },
}

impl DslCommand {
    /// The TS `kind` discriminant string for this command.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::StartMtn { .. } => "start_mtn",
            Self::ClearExp { .. } => "clear_exp",
            Self::ChangeCos { .. } => "change_cos",
            Self::Motions { .. } => "motions",
            Self::MouseTracking { .. } => "mouse_tracking",
            Self::EyeBlink { .. } => "eye_blink",
            Self::StopSound { .. } => "stop_sound",
            Self::ReplaceTex { .. } => "replace_tex",
            Self::HitAreas { .. } => "hit_areas",
            Self::Noop { .. } => "noop",
        }
    }

    /// The trimmed source statement this command was parsed from.
    pub fn raw(&self) -> &str {
        match self {
            Self::StartMtn { raw, .. }
            | Self::ClearExp { raw }
            | Self::ChangeCos { raw, .. }
            | Self::Motions { raw, .. }
            | Self::MouseTracking { raw, .. }
            | Self::EyeBlink { raw, .. }
            | Self::StopSound { raw, .. }
            | Self::ReplaceTex { raw, .. }
            | Self::HitAreas { raw, .. }
            | Self::Noop { raw } => raw,
        }
    }
}
