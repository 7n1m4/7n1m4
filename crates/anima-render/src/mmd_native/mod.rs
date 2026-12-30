// SPDX-License-Identifier: MIT
//! The first MMD (PMX 2.0 + VMD) renderer behind the frozen render contract.
//!
//! This module is the per-format driver the platform binds to. It drives the
//! CPU side of the pipeline: [`anima_mmd::RestPoseEngine`] assembles the
//! rest-pose mesh, the MToon-ish material table and the interleaved skin
//! buffer; [`Pose`] applies VMD bone and morph tracks on top of it;
//! [`MorphMixer`] resolves the logical morph slots the Vue stage drives
//! (`あ/い/う/え/お`, `まばたき`, `笑い`, …) onto the document's own morph names;
//! and [`raster`] shades the posed triangles into an RGBA8 output page in the
//! frozen frame shape.
//!
//! Texture registration is the platform's: every texture id the renderer
//! reports comes from the platform's `register_texture` callback, and every id
//! is handed back to `release_texture` on dispose. The renderer never invents
//! an id. A missing or corrupt document fails loudly with a typed
//! [`MmdNativeError`] — never an empty frame and never a fabricated texture.
//!
//! Lip-sync is the vowel set and is an independent additive channel: setting
//! the mouth-open weight never disturbs the blink loop, and switching emotion
//! never zeroes either (the mixer only fades the expression slots and vowel
//! accents the previous emotion owned).
//!
//! A model with **no** resolvable vowel morph cannot move its mouth. That is
//! [`MmdNativeError::NoVowelMorphs`]: a loud failure, never a silently mute
//! model.
//!
//! # Deferred, deliberately
//!
//! Physics, IK evaluation, SDEF, sphere/toon texture ramps and the
//! outline/edge passes are out of scope for this renderer (the parser stores
//! IK data and never runs it; SDEF falls back to linear blend inside the
//! parser). Names are decoded from CP932 by the parser before matching. This is
//! not a full Vue-parity claim — see `docs/plan-flutter-native-model-rendering.md`.

pub mod raster;

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::io::Read;
use std::path::{Path, PathBuf};

use anima_mmd::{
    MmdError, MmdModel, MmdMorph, MmdMorphOffset, RestPoseEngine, VmdMotion, VERTEX_STRIDE,
};

use crate::contract::backend::{BackendKind, CueStamp, RendererBackend};
use crate::contract::ffi::{
    airi_render_handle, airi_render_page, RenderBackend, TextureRegistry, TextureRollback,
};
use crate::contract::frame::{
    BlendMode, DrawCommand, FrameGeometry, RenderFrame, TextureFormat, TexturePayload, Vertex,
};
use crate::mmd_native::raster::{Camera, Image, RasterTarget};
use crate::motion_mixer::{MotionClip, MotionPose, MotionRegistry, NamedMotionMixer};

/// Edge length of the shaded output surface the platform presents.
pub const OUTPUT_SIZE: u32 = 512;

/// Clamp range for the `mmdRenderScale` load option.
const RENDER_SCALE_MIN: f64 = 0.1;
const RENDER_SCALE_MAX: f64 = 4.0;

// ---------------------------------------------------------------------------
// Load options
// ---------------------------------------------------------------------------

/// Parsed `mmdRenderScale` / `mmdIdleAnimationEnabled` options.
///
/// Parsing is fail-soft: a null/empty/invalid JSON value, or a field with the
/// wrong type, falls back to that field's default (scale `1.0`, idle enabled)
/// instead of failing the load.
#[derive(Debug, Clone, Copy)]
struct MmdModelOptions {
    /// Edge length of the model's shaded output surface.
    output_size: u32,
    /// Whether the companion idle VMD is sampled every frame.
    idle_animation_enabled: bool,
}

/// `output_size` for a render scale: `(512 * scale).round()` clamped to
/// `51..=2048` (the `0.1..=4.0` scale clamp already lands inside that range).
fn output_size_for_scale(scale: f64) -> u32 {
    let clamped = scale.clamp(RENDER_SCALE_MIN, RENDER_SCALE_MAX);
    (f64::from(OUTPUT_SIZE) * clamped)
        .round()
        .clamp(51.0, 2048.0) as u32
}

/// Clamp `v` into `[lo, hi]`, sanitizing non-finite wire values to `0.0`.
///
/// `f32::clamp` passes `NaN` through verbatim, which would poison the
/// lip-sync, emotion, and ambient sinks below (and through them the mixer's
/// morph weights). Untrusted weights go through here so `NaN` and
/// `±INFINITY` collapse to silence instead of spreading. All call sites use
/// `lo == 0.0`, so `0.0` is the correct fallback everywhere here.
fn clamp_finite(v: f32, lo: f32, hi: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        0.0
    }
}

/// Parse an optional options JSON into [`MmdModelOptions`]; every invalid
/// field falls back to its default independently.
fn parse_mmd_model_options(options_json: Option<&str>) -> MmdModelOptions {
    let defaults = MmdModelOptions {
        output_size: OUTPUT_SIZE,
        idle_animation_enabled: true,
    };
    let Some(text) = options_json.map(str::trim).filter(|text| !text.is_empty()) else {
        return defaults;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return defaults;
    };
    let output_size = value
        .get("mmdRenderScale")
        .and_then(serde_json::Value::as_f64)
        .filter(|scale| scale.is_finite())
        .map(output_size_for_scale)
        .unwrap_or(defaults.output_size);
    let idle_animation_enabled = value
        .get("mmdIdleAnimationEnabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(defaults.idle_animation_enabled);
    MmdModelOptions {
        output_size,
        idle_animation_enabled,
    }
}

/// Parse just the `mmdIdleAnimationEnabled` field for a dynamic
/// [`MmdNativeRenderer::set_options`] call; `None` when absent/invalid so the
/// live model's current value is kept.
fn parse_idle_animation_enabled(options_json: Option<&str>) -> Option<bool> {
    let text = options_json?.trim();
    if text.is_empty() {
        return None;
    }
    let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
    value.get("mmdIdleAnimationEnabled")?.as_bool()
}

// ---------------------------------------------------------------------------
// Companion VMD discovery + zip bundle extraction
// ---------------------------------------------------------------------------

/// True when `path` looks like a zip bundle: `.zip` extension (case-insensitive)
/// or the `PK\x03\x04` local-file magic.
fn looks_like_zip(path: &Path) -> bool {
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return true;
    }
    let mut magic = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok()
        && magic == [0x50, 0x4b, 0x03, 0x04]
}

/// Keep PMX textures and auto-discovered VMD motion beside the bundled model.
fn resolve_load_pmx_path(
    asset_path: &str,
    root: Option<&Path>,
) -> Result<(PathBuf, Option<PathBuf>), MmdNativeError> {
    let path = Path::new(asset_path);
    if !looks_like_zip(path) {
        return Ok((path.to_path_buf(), None));
    }
    let bytes = std::fs::read(path).map_err(|err| {
        MmdNativeError::UnsupportedDocument(format!(
            "failed to read mmd bundle {asset_path}: {err}"
        ))
    })?;
    let bundle = crate::bundle::load_cache_root(root)
        .and_then(|root| crate::bundle::ModelBundle::open_mmd(&bytes, &root))
        .map_err(|err| MmdNativeError::UnsupportedDocument(format!("mmd bundle: {err:#}")))?;
    let pmx = bundle
        .entries
        .into_iter()
        .map(|entry| entry.extracted_path)
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pmx"))
        })
        .min()
        .ok_or_else(|| {
            MmdNativeError::UnsupportedDocument(format!("mmd bundle {asset_path} contains no .pmx"))
        })?;
    Ok((pmx, root.map(|_| bundle.root)))
}

/// The desktop PMX reader accepts absolute paths. A scoped ZIP may refer to
/// sibling texture directories, but it grants no access outside its own tree.
fn bundled_texture_path_allowed(root: &Path, pmx: &Path, texture: &str) -> bool {
    if texture.starts_with(['/', '\\']) || texture.contains(':') {
        return false;
    }
    let mut path = pmx.to_path_buf();
    path.pop();
    for part in texture.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." if path == root => return false,
            ".." => {
                path.pop();
            }
            name => {
                path.push(name);
                if path.is_symlink() {
                    return false;
                }
            }
        }
    }
    true
}

/// Discover the companion `.vmd` for a `.pmx` in `pmx_path.parent()`, in
/// priority order: `<pmx_stem>.vmd` (exact stem match), `idle.vmd`
/// (case-insensitive filename match), then the first sorted `*.vmd`.
fn discover_companion_vmd(pmx_path: &Path) -> Option<PathBuf> {
    let dir = pmx_path.parent()?;
    if let Some(stem) = pmx_path.file_stem().and_then(|stem| stem.to_str()) {
        let candidate = dir.join(format!("{stem}.vmd"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let mut vmds: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("vmd"))
        {
            vmds.push(path);
        }
    }
    if let Some(idle) = vmds.iter().find(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("idle.vmd"))
    }) {
        return Some(idle.clone());
    }
    vmds.sort();
    vmds.into_iter().next()
}

/// Duration of a VMD in seconds: the max frame across all bone and morph
/// keys (30 fps) — the loop period for an auto-discovered idle motion.
fn motion_duration_seconds(motion: &VmdMotion) -> f32 {
    let max_frame = motion
        .bones
        .iter()
        .map(|key| key.frame)
        .chain(motion.morphs.iter().map(|key| key.frame))
        .max()
        .unwrap_or(0);
    max_frame as f32 / VMD_FPS
}

/// Frames per second a VMD is authored at.
const VMD_FPS: f32 = 30.0;

/// The Vue stage's default emotion cross-fade duration, in seconds.
const EMOTION_BLEND_SECONDS: f32 = 0.4;

/// The cap the Vue stage puts on the mouth-open morph weight.
const MOUTH_OPEN_CAP: f32 = 0.7;

// ---------------------------------------------------------------------------
// Logical morph slots
// ---------------------------------------------------------------------------

/// Logical morph slots AIRI drives, mirroring the deleted
/// `packages/stage-ui-mmd/src/constants/morphs.ts` (web-death C3,
/// `f40c2d277`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MorphSlot {
    /// Mouth vowel `あ`.
    VowelA,
    /// Mouth vowel `い`.
    VowelI,
    /// Mouth vowel `う`.
    VowelU,
    /// Mouth vowel `え`.
    VowelE,
    /// Mouth vowel `お`.
    VowelO,
    /// Both eyes closed.
    Blink,
    /// Left eye wink.
    BlinkLeft,
    /// Right eye wink.
    BlinkRight,
    /// Smile.
    Smile,
    /// Anger.
    Anger,
    /// Sadness.
    Sad,
    /// Surprise.
    Surprise,
    /// Troubled.
    Troubled,
    /// Serious.
    Serious,
}

impl MorphSlot {
    /// Every slot, in the order the Vue controller binds them.
    pub const ALL: [MorphSlot; 14] = [
        MorphSlot::VowelA,
        MorphSlot::VowelI,
        MorphSlot::VowelU,
        MorphSlot::VowelE,
        MorphSlot::VowelO,
        MorphSlot::Blink,
        MorphSlot::BlinkLeft,
        MorphSlot::BlinkRight,
        MorphSlot::Smile,
        MorphSlot::Anger,
        MorphSlot::Sad,
        MorphSlot::Surprise,
        MorphSlot::Troubled,
        MorphSlot::Serious,
    ];

    /// Ordered candidate morph names; the first candidate the document has
    /// wins. Japanese names come first because the overwhelming majority of
    /// MMD models ship them; the English fallbacks cover Western exports.
    pub fn candidates(self) -> &'static [&'static str] {
        match self {
            MorphSlot::VowelA => &["あ", "a", "A"],
            MorphSlot::VowelI => &["い", "i", "I"],
            MorphSlot::VowelU => &["う", "u", "U"],
            MorphSlot::VowelE => &["え", "e", "E"],
            MorphSlot::VowelO => &["お", "o", "O"],
            MorphSlot::Blink => &["まばたき", "blink", "Blink"],
            MorphSlot::BlinkLeft => &["ウィンク", "ウインク", "wink", "Wink"],
            MorphSlot::BlinkRight => &["ウィンク右", "ウインク右", "ウィンク2", "wink_r", "Wink_R"],
            MorphSlot::Smile => &["笑い", "にこり", "わらい", "smile", "Smile"],
            MorphSlot::Anger => &["怒り", "いかり", "anger", "Anger"],
            MorphSlot::Sad => &["悲しい", "悲しむ", "sad", "Sad"],
            MorphSlot::Surprise => &["驚き", "びっくり", "surprise", "Surprise"],
            MorphSlot::Troubled => &["困る", "こまる", "troubled", "Troubled"],
            MorphSlot::Serious => &["真面目", "じと目", "serious", "Serious"],
        }
    }
}

/// The five vowel slots in mixer order (`あいうえお`).
pub const VOWEL_SLOTS: [MorphSlot; 5] = [
    MorphSlot::VowelA,
    MorphSlot::VowelI,
    MorphSlot::VowelU,
    MorphSlot::VowelE,
    MorphSlot::VowelO,
];

/// The expression slots an emotion cue owns.
const EXPRESSION_SLOTS: [MorphSlot; 6] = [
    MorphSlot::Smile,
    MorphSlot::Anger,
    MorphSlot::Sad,
    MorphSlot::Surprise,
    MorphSlot::Troubled,
    MorphSlot::Serious,
];

/// The slot index of every slot, in [`MorphSlot::ALL`] order.
fn slot_index(slot: MorphSlot) -> usize {
    MorphSlot::ALL
        .iter()
        .position(|candidate| *candidate == slot)
        .expect("every slot is in ALL")
}

/// One emotion's target morph weights, mirroring `EMOTION_MORPHS` in the
/// deleted `packages/stage-ui-mmd/src/constants/morphs.ts` (web-death C3,
/// `f40c2d277`).
struct EmotionPreset {
    influences: &'static [(MorphSlot, f32)],
}

/// The emotion table, keyed by the shared AIRI emotion vocabulary
/// (`packages/stage-ui-mmd/src/constants/emotions.ts`, deleted web-death C3,
/// `f40c2d277`).
fn emotion_preset(tag: &str) -> Option<EmotionPreset> {
    use MorphSlot::*;
    let preset = match tag {
        "happy" => EmotionPreset {
            influences: &[(Smile, 0.8)],
        },
        "sad" => EmotionPreset {
            influences: &[(Sad, 0.75), (Troubled, 0.3)],
        },
        "angry" => EmotionPreset {
            influences: &[(Anger, 0.8)],
        },
        "surprised" => EmotionPreset {
            influences: &[(Surprise, 0.8)],
        },
        "think" => EmotionPreset {
            influences: &[(Troubled, 0.5), (Serious, 0.4)],
        },
        "awkward" => EmotionPreset {
            influences: &[(Troubled, 0.6), (Smile, 0.2)],
        },
        "question" => EmotionPreset {
            influences: &[(Troubled, 0.4), (Surprise, 0.2)],
        },
        "curious" => EmotionPreset {
            influences: &[(Surprise, 0.35), (Smile, 0.25)],
        },
        "neutral" => EmotionPreset { influences: &[] },
        _ => return None,
    };
    Some(preset)
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Typed diagnostics for the MMD renderer.
///
/// Every variant is a loud failure: the renderer never returns an empty frame
/// or a fabricated texture id to paper over a missing document, an undecodable
/// one, or a model that physically cannot lip-sync.
#[derive(Debug)]
pub enum MmdNativeError {
    /// The file could not be read or parsed as PMX/VMD.
    Load(MmdError),
    /// The document is not a model this driver can drive (no geometry, no
    /// material data, an undecodable base colour, or an unknown emotion tag).
    UnsupportedDocument(String),
    /// The model has no morph matching any vowel candidate, so lip-sync cannot
    /// move its mouth. Reported instead of silently producing a mute model.
    NoVowelMorphs(String),
}

impl std::fmt::Display for MmdNativeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MmdNativeError::Load(err) => write!(f, "mmd load failed: {err}"),
            MmdNativeError::UnsupportedDocument(message) => {
                write!(f, "unsupported mmd document: {message}")
            }
            MmdNativeError::NoVowelMorphs(model) => write!(
                f,
                "mmd model {model} has no vowel mouth morphs (あ/い/う/え/お); lip-sync cannot move the mouth"
            ),
        }
    }
}

impl std::error::Error for MmdNativeError {}

impl From<MmdError> for MmdNativeError {
    fn from(err: MmdError) -> Self {
        MmdNativeError::Load(err)
    }
}

// ---------------------------------------------------------------------------
// VMD sampling
// ---------------------------------------------------------------------------

/// One bone's animated local transform.
#[derive(Debug, Clone, Copy, PartialEq)]
struct BonePose {
    /// Local translation (as stored; MMD bone keys are model-space deltas).
    position: [f32; 3],
    /// Local rotation (x, y, z, w).
    rotation: [f32; 4],
}

/// The VMD channels sampled at one instant, resolved against the model.
#[derive(Debug, Clone, Default)]
struct Pose {
    /// Bone index → animated local transform.
    bones: HashMap<usize, BonePose>,
    /// Morph index → weight.
    morphs: HashMap<usize, f32>,
}

impl Pose {
    /// Sample every channel of `motion` at `time_seconds`, resolving names
    /// against `bones` (VMD name → PMX bone index) and `morphs` (VMD name →
    /// PMX morph index).
    fn sample(
        motion: &VmdMotion,
        time_seconds: f32,
        bones: &HashMap<String, usize>,
        morphs: &HashMap<String, usize>,
    ) -> Self {
        let frame = (time_seconds.max(0.0) * VMD_FPS).max(0.0);
        let mut pose = Pose::default();
        // VMD bone keys are grouped per bone in file order; walk runs of equal
        // raw names so a bone's keys are sampled against each other only.
        let mut index = 0usize;
        while index < motion.bones.len() {
            let name = &motion.bones[index].name_raw;
            let mut end = index + 1;
            while end < motion.bones.len() && &motion.bones[end].name_raw == name {
                end += 1;
            }
            let run = &motion.bones[index..end];
            let key = run[0].name.as_str();
            let bone = bones.get(key).copied();
            if let (Some(bone), Some(transform)) = (bone, sample_bone_run(run, frame)) {
                pose.bones.insert(bone, transform);
            }
            index = end;
        }
        // Morph keys are grouped per morph the same way.
        let mut index = 0usize;
        while index < motion.morphs.len() {
            let name = &motion.morphs[index].name_raw;
            let mut end = index + 1;
            while end < motion.morphs.len() && &motion.morphs[end].name_raw == name {
                end += 1;
            }
            let run = &motion.morphs[index..end];
            let key = run[0].name.as_str();
            let morph = morphs.get(key).copied();
            if let (Some(morph), Some(weight)) = (morph, sample_morph_run(run, frame)) {
                pose.morphs.insert(morph, weight.clamp(0.0, 1.0));
            }
            index = end;
        }
        pose
    }
}

#[derive(Debug)]
struct NamedVmd {
    motion: VmdMotion,
    names: HashMap<String, String>,
}

impl MotionClip for NamedVmd {
    fn duration_secs(&self) -> f32 {
        motion_duration_seconds(&self.motion)
    }

    fn sample(&self, time_secs: f32, looping: bool) -> MotionPose {
        let duration = self.duration_secs();
        let seconds = if looping && duration > 0.0 {
            time_secs.rem_euclid(duration)
        } else {
            time_secs.min(duration).max(0.0)
        };
        let mut pose = MotionPose::default();
        let mut index = 0;
        while index < self.motion.bones.len() {
            let mut end = index + 1;
            while end < self.motion.bones.len()
                && self.motion.bones[end].name_raw == self.motion.bones[index].name_raw
            {
                end += 1;
            }
            if let Some(transform) =
                sample_bone_run(&self.motion.bones[index..end], seconds * VMD_FPS)
            {
                let source = &self.motion.bones[index].name;
                let name = self.names.get(source).unwrap_or(source).clone();
                pose.rotations.insert(name.clone(), transform.rotation);
                pose.translations.insert(name, transform.position);
            }
            index = end;
        }
        pose
    }
}

/// One VMD interpolation curve: control abscissae `(x1, y1, x2, y2)` in
/// `0..=127` as stored, mapping segment time `t` to the eased factor.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Bezier {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
}

impl Bezier {
    /// The curve stored at channel `channel` (0 = pos-x, 1 = pos-y,
    /// 2 = pos-z, 3 = rotation) of a key's 64-byte interpolation blob.
    ///
    /// On-wire layout (VMD spec; mmd_tools' importer): each channel is a
    /// 4-byte cubic `(x0, y0, x1, y1)` at offset `channel * 4`; the rest of
    /// the 64-byte blob is padding. (mmd_tools strides the blob by 16 when
    /// reordering channels into Blender space, which is the same 4-byte
    /// curve read through a permuted axis order — not a different layout.)
    fn for_channel(interpolation: &[u8; 64], channel: usize) -> Self {
        let at = |offset: usize| interpolation[offset] as f32;
        Bezier {
            x1: at(channel * 4),
            y1: at(channel * 4 + 1),
            x2: at(channel * 4 + 2),
            y2: at(channel * 4 + 3),
        }
    }

    /// Evaluate the curve: solve `x(u) = t` for `u` by bisection (the
    /// control abscissae are monotonic in well-formed files), then return
    /// `y(u)`. Curves are the cubic with endpoints `(0,0)` and `(127,127)`
    /// scaled back to `0..=1`.
    fn evaluate(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t == 0.0 || t == 1.0 {
            return t;
        }
        let cubic = |u: f32, p1: f32, p2: f32, p3: f32| -> f32 {
            let v = 1.0 - u;
            3.0 * v * v * u * p1 + 3.0 * v * u * u * p2 + u * u * u * p3
        };
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..32 {
            let mid = 0.5 * (lo + hi);
            if cubic(mid, self.x1 / 127.0, self.x2 / 127.0, 1.0) < t {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let u = 0.5 * (lo + hi);
        cubic(u, self.y1 / 127.0, self.y2 / 127.0, 1.0).clamp(0.0, 1.0)
    }
}

/// Sample one bone's key run at `frame`, clamped outside the keyed range.
///
/// Position channels ease through their per-channel bezier curves and the
/// rotation slerps through the rotation curve (channel 3), matching MMD.
/// The easing curve of a segment is the one stored on the segment's
/// *starting* key (the destination key's blob governs the next segment).
fn sample_bone_run(run: &[anima_mmd::VmdBoneKey], frame: f32) -> Option<BonePose> {
    let first = run.first()?;
    let mut at = first;
    for key in run {
        if key.frame as f32 > frame {
            break;
        }
        at = key;
    }
    let next = run.iter().find(|key| key.frame as f32 > frame);
    let Some(next) = next else {
        return Some(BonePose {
            position: at.position,
            rotation: at.rotation,
        });
    };
    let span = (next.frame as f32 - at.frame as f32).max(1.0);
    let t = ((frame - at.frame as f32) / span).clamp(0.0, 1.0);
    let mut position = at.position;
    for c in 0..3 {
        let eased = Bezier::for_channel(&at.interpolation, c).evaluate(t);
        position[c] += (next.position[c] - position[c]) * eased;
    }
    let eased = Bezier::for_channel(&at.interpolation, 3).evaluate(t);
    Some(BonePose {
        position,
        rotation: slerp(at.rotation, next.rotation, eased),
    })
}

/// Spherical interpolation between two quaternions (x, y, z, w), with the
/// shortest-arc fix and a linear fallback for near-identical inputs.
fn slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let (a, b, dot) = if dot < 0.0 {
        (a, [-b[0], -b[1], -b[2], -b[3]], -dot)
    } else {
        (a, b, dot)
    };
    let dot = dot.clamp(0.0, 1.0);
    let (wa, wb) = if dot > 0.9995 {
        (1.0 - t, t)
    } else {
        let theta = dot.acos();
        let s = theta.sin();
        (((1.0 - t) * theta).sin() / s, (t * theta).sin() / s)
    };
    let mut out = [
        a[0] * wa + b[0] * wb,
        a[1] * wa + b[1] * wb,
        a[2] * wa + b[2] * wb,
        a[3] * wa + b[3] * wb,
    ];
    let len = (out[0] * out[0] + out[1] * out[1] + out[2] * out[2] + out[3] * out[3]).sqrt();
    if len > 1e-8 {
        for c in &mut out {
            *c /= len;
        }
    }
    out
}

/// Sample one morph's key run at `frame`.
fn sample_morph_run(run: &[anima_mmd::VmdMorphKey], frame: f32) -> Option<f32> {
    let first = run.first()?;
    let mut at = first;
    for key in run {
        if key.frame as f32 > frame {
            break;
        }
        at = key;
    }
    let next = run.iter().find(|key| key.frame as f32 > frame);
    let Some(next) = next else {
        return Some(at.weight);
    };
    let span = (next.frame as f32 - at.frame as f32).max(1.0);
    let t = ((frame - at.frame as f32) / span).clamp(0.0, 1.0);
    Some(at.weight + (next.weight - at.weight) * t)
}

// ---------------------------------------------------------------------------
// Morph mixer
// ---------------------------------------------------------------------------

/// The logical-slot view over a document's morph table.
///
/// Resolution mirrors `createMorphController` in the deleted
/// `packages/stage-ui-mmd/src/composables/mmd/morph.ts` (web-death C3,
/// `f40c2d277`): a slot binds to the
/// first candidate name the document actually has, and a slot the document
/// cannot satisfy stays unbound (never a fabricated morph).
#[derive(Debug, Clone, Default)]
pub struct MorphMixer {
    /// Logical slot → morph index.
    bound: HashMap<MorphSlot, usize>,
    /// Every morph name the document exposes (local and global spellings).
    available: Vec<String>,
}

impl MorphMixer {
    /// Bind every slot the document can satisfy.
    pub fn resolve(document: &MmdModel) -> Self {
        let mut available = Vec::with_capacity(document.morphs.len() * 2);
        for morph in &document.morphs {
            available.push(morph.name.clone());
            if !morph.name_global.is_empty() && morph.name_global != morph.name {
                available.push(morph.name_global.clone());
            }
        }
        let lookup = |name: &str| {
            document
                .morphs
                .iter()
                .position(|morph| morph.name == name || morph.name_global == name)
        };
        let mut bound = HashMap::new();
        for slot in MorphSlot::ALL {
            if let Some(index) = slot.candidates().iter().find_map(|name| lookup(name)) {
                bound.insert(slot, index);
            }
        }
        MorphMixer { bound, available }
    }

    /// The morph index bound to `slot`, if any.
    pub fn slot(&self, slot: MorphSlot) -> Option<usize> {
        self.bound.get(&slot).copied()
    }

    /// The slots the document resolved, in [`MorphSlot::ALL`] order.
    pub fn resolved_slots(&self) -> Vec<MorphSlot> {
        MorphSlot::ALL
            .into_iter()
            .filter(|slot| self.bound.contains_key(slot))
            .collect()
    }

    /// The resolved vowel slots, in mixer order.
    pub fn resolved_vowels(&self) -> Vec<MorphSlot> {
        VOWEL_SLOTS
            .into_iter()
            .filter(|slot| self.bound.contains_key(slot))
            .collect()
    }

    /// Every morph name the document exposes.
    pub fn available(&self) -> &[String] {
        &self.available
    }

    /// The logical slot a morph is bound to, if any.
    fn slot_of(&self, morph: usize) -> Option<MorphSlot> {
        self.bound
            .iter()
            .find(|(_, index)| **index == morph)
            .map(|(slot, _)| *slot)
    }
}

// ---------------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------------

/// One live MMD model.
pub(crate) struct Model {
    /// Rest-pose engine: interleaved vertices, primitives and materials.
    rest: RestPoseEngine,
    /// The parsed document (bones, morphs) the VMD tracks resolve against.
    document: MmdModel,
    /// Logical-slot view over the document's morphs.
    mixer: MorphMixer,
    /// Decoded base-colour pages, one per distinct resolved texture.
    pages: Vec<Image>,
    /// Material index → page index.
    page_by_material: HashMap<u32, u32>,
    /// One platform texture id per decoded page, then the output surface's.
    texture_ids: Vec<u32>,
    /// Shaded RGBA8 output page (rebuilt every frame).
    output: Image,
    camera: Camera,
    /// VMD bone name → PMX bone index.
    bone_by_name: HashMap<String, usize>,
    /// VMD morph name → PMX morph index.
    morph_by_name: HashMap<String, usize>,
    /// The motion bound to this model, if any.
    motion: Option<VmdMotion>,
    named_motions: NamedMotionMixer,
    base_bones: HashMap<usize, BonePose>,
    /// Looping is on only for an auto-discovered companion idle VMD; a
    /// motion assigned directly (tests/tools) defaults to false so sampling
    /// past the last key keeps the historical clamp instead of wrapping.
    loop_motion: bool,
    /// Whether the bound motion is sampled. When false the VMD pose is
    /// frozen and only emotion/lip-sync channels animate.
    idle_animation_enabled: bool,
    /// Edge length of this model's shaded output surface (`mmdRenderScale`).
    output_size: u32,
    /// VMD channels sampled at `time_seconds`.
    pose: Pose,
    /// Current VMD time in seconds.
    time_seconds: f32,
    /// Smoothed logical-slot weights (the mixer's output).
    weights: [f32; 14],
    /// Mouth-open weight the platform last applied (the lip-sync sink).
    lip_sync_sink: f32,
    viseme_sink: Option<[f32; 5]>,
    /// Last applied emotion cue.
    emotion: (String, String, f32),
    /// Sequencing stamp of the last emotion cue (`seq`/`tsMs`).
    emotion_stamp: CueStamp,
    /// Slot weights the current emotion cross-fade started from.
    emotion_from: [f32; 14],
    /// Slot weights the current emotion cross-fades to.
    emotion_to: [f32; 14],
    /// Cross-fade progress in `0..=1` (1 = settled).
    emotion_progress: f32,
    /// Continuous idle/ambient phase.
    ambient_phase: f32,
    /// Resolved vertex positions for the current pose (reused every frame).
    positions: Vec<[f32; 3]>,
    /// The interleaved rest buffer's uv0, indexed by vertex.
    uv0: Vec<[f32; 2]>,
    /// Rest uv0 (never morphed); `uv0` is rebuilt from it every tick.
    uv0_rest: Vec<[f32; 2]>,
    /// Sparse (additional channel, vertex) offsets. The rasteriser samples UV0 only.
    uv_offsets: HashMap<(u8, u32), [f32; 4]>,
    /// Morph-resolved material colours: per material, the diffuse factor
    /// after MATERIAL morphs. `None` until a material morph applies.
    material_diffuse: Vec<[f32; 4]>,
    /// Live bone offsets accumulated from BONE morphs, applied on top of
    /// the VMD pose in `apply_bone_transforms`.
    bone_morph_offsets: HashMap<usize, BonePose>,
}

impl Model {
    /// Advance the clock, the VMD tracks, the emotion cross-fade and the
    /// mouth-open channel, then re-shade.
    fn tick(&mut self, delta_seconds: f32) {
        let dt = delta_seconds.max(0.0);
        self.time_seconds += dt;
        if self.named_motions.has_playback() {
            self.pose.bones.clone_from(&self.base_bones);
        }
        if self.idle_animation_enabled {
            if let Some(motion) = &self.motion {
                let sample_time = if self.loop_motion {
                    let duration = motion_duration_seconds(motion);
                    if duration > 0.0 {
                        self.time_seconds % duration
                    } else {
                        self.time_seconds
                    }
                } else {
                    self.time_seconds
                };
                self.pose =
                    Pose::sample(motion, sample_time, &self.bone_by_name, &self.morph_by_name);
            }
        }
        if self.named_motions.has_playback() {
            self.base_bones.clone_from(&self.pose.bones);
            let mut base = MotionPose::default();
            for (index, bone) in self.document.bones.iter().enumerate() {
                let name = &bone.name;
                let transform = self.pose.bones.get(&index).copied().unwrap_or(BonePose {
                    position: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                });
                base.rotations.insert(name.clone(), transform.rotation);
                base.translations.insert(name.clone(), transform.position);
            }
            self.named_motions.set_base_pose(base);
            self.named_motions.update(dt);
            let pose = self.named_motions.sample();
            for (name, rotation) in pose.rotations {
                if let Some(&bone) = self.bone_by_name.get(&name) {
                    self.pose.bones.insert(
                        bone,
                        BonePose {
                            position: pose.translations.get(&name).copied().unwrap_or([0.0; 3]),
                            rotation,
                        },
                    );
                }
            }
        }
        self.advance_emotion(dt);
        self.reassert_lip_sync();
        self.resolve_positions();
        self.shade();
    }

    /// Cross-fade the emotion-owned slots toward their targets.
    fn advance_emotion(&mut self, dt: f32) {
        if self.emotion_progress >= 1.0 {
            return;
        }
        self.emotion_progress = (self.emotion_progress + dt / EMOTION_BLEND_SECONDS).min(1.0);
        let t = ease_in_out_cubic(self.emotion_progress);
        for slot in EXPRESSION_SLOTS {
            let index = slot_index(slot);
            self.weights[index] =
                self.emotion_from[index] + (self.emotion_to[index] - self.emotion_from[index]) * t;
        }
        for slot in VOWEL_SLOTS {
            let index = slot_index(slot);
            self.weights[index] =
                self.emotion_from[index] + (self.emotion_to[index] - self.emotion_from[index]) * t;
        }
    }

    /// Re-assert the mouth-open weight after the emotion cross-fade.
    ///
    /// Lip-sync is an independent additive channel: an emotion cross-fade must
    /// never fade it out, so the `あ` slot is restored to the live sink value
    /// (capped) every tick.
    fn reassert_lip_sync(&mut self) {
        if let Some(weights) = self.viseme_sink {
            for (slot, weight) in VOWEL_SLOTS.into_iter().zip(weights) {
                self.weights[slot_index(slot)] = weight;
            }
        } else {
            let index = slot_index(MorphSlot::VowelA);
            self.weights[index] = self.weights[index].max(self.lip_sync_sink * MOUTH_OPEN_CAP);
        }
    }

    /// The effective weight of a morph: the logical-slot weight when AIRI owns
    /// the morph, otherwise the VMD track weight.
    fn morph_weight(&self, index: usize) -> f32 {
        if let Some(slot) = self.mixer.slot_of(index) {
            return self.weights[slot_index(slot)];
        }
        self.pose
            .morphs
            .get(&index)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, 1.0)
    }

    /// Recompute the posed vertex positions: rest → bone skinning → vertex
    /// morphs (group morphs are expanded recursively).
    fn resolve_positions(&mut self) {
        self.positions.clear();
        self.positions
            .extend(self.document.vertices.iter().map(|vertex| vertex.position));
        self.uv0.copy_from_slice(&self.uv0_rest);
        self.uv_offsets.clear();
        self.material_diffuse.clear();
        self.material_diffuse
            .extend(self.rest.materials().iter().map(|m| m.base_color));
        self.bone_morph_offsets.clear();
        for index in 0..self.document.morphs.len() {
            let weight = self.morph_weight(index);
            if weight != 0.0 {
                MorphOutput {
                    positions: &mut self.positions,
                    uv0: &mut self.uv0,
                    uv_offsets: &mut self.uv_offsets,
                    material_diffuse: &mut self.material_diffuse,
                    bone_morph_offsets: &mut self.bone_morph_offsets,
                }
                .apply(&self.document.morphs, index, weight, 0);
            }
        }
        self.apply_bone_transforms();
    }

    /// Apply the VMD bone transforms to every vertex whose skin references an
    /// animated bone (linear blend skinning over the rest pose).
    fn apply_bone_transforms(&mut self) {
        if self.pose.bones.is_empty() && self.bone_morph_offsets.is_empty() {
            return;
        }
        let bones = &self.document.bones;
        let source = self.rest.vertex_bytes();
        for vertex_index in 0..self.positions.len() {
            let rest = self.positions[vertex_index];
            let (joints, weights) = skin(source, vertex_index);
            let mut position = [0.0f32; 3];
            for slot in 0..4 {
                let weight = weights[slot];
                if weight == 0.0 {
                    continue;
                }
                let joint = joints[slot] as usize;
                let posed = match (bones.get(joint), self.pose.bones.get(&joint)) {
                    (Some(bone), Some(pose)) => {
                        let mut p = transform_point(rest, bone.position, pose);
                        // BONE morphs compose on top of the VMD pose: the
                        // morph's rotation splines the posed point about the
                        // same rest pivot, then its translation offsets.
                        if let Some(mo) = self.bone_morph_offsets.get(&joint) {
                            p = transform_point(p, bone.position, mo);
                        }
                        p
                    }
                    (Some(bone), None) => match self.bone_morph_offsets.get(&joint) {
                        Some(mo) => transform_point(rest, bone.position, mo),
                        None => rest,
                    },
                    _ => rest,
                };
                position[0] += posed[0] * weight;
                position[1] += posed[1] * weight;
                position[2] += posed[2] * weight;
            }
            self.positions[vertex_index] = position;
        }
    }
}

/// Mutable pose channels, kept separate from the borrowed PMX morph table.
struct MorphOutput<'a> {
    positions: &'a mut [[f32; 3]],
    uv0: &'a mut [[f32; 2]],
    uv_offsets: &'a mut HashMap<(u8, u32), [f32; 4]>,
    material_diffuse: &'a mut [[f32; 4]],
    bone_morph_offsets: &'a mut HashMap<usize, BonePose>,
}

impl MorphOutput<'_> {
    fn apply(&mut self, morphs: &[MmdMorph], index: usize, weight: f32, depth: usize) {
        let Some(morph) = morphs.get(index) else {
            return;
        };
        for offset in &morph.offsets {
            match offset {
                MmdMorphOffset::Group {
                    morph_index,
                    weight: member,
                } => {
                    // Members are driven through the group independently of their own slots.
                    if depth < 9 && *morph_index >= 0 && *member != 0.0 {
                        self.apply(morphs, *morph_index as usize, weight * member, depth + 1);
                    }
                }
                MmdMorphOffset::Vertex {
                    vertex_index,
                    offset,
                } => {
                    if let Some(p) = self.positions.get_mut(*vertex_index as usize) {
                        for c in 0..3 {
                            p[c] += offset[c] * weight;
                        }
                    }
                }
                MmdMorphOffset::Bone {
                    bone_index,
                    position,
                    rotation,
                } => {
                    if *bone_index < 0 {
                        continue;
                    }
                    let pose = self
                        .bone_morph_offsets
                        .entry(*bone_index as usize)
                        .or_insert(BonePose {
                            position: [0.0; 3],
                            rotation: [0.0, 0.0, 0.0, 1.0],
                        });
                    for c in 0..3 {
                        pose.position[c] += position[c] * weight;
                    }
                    pose.rotation = slerp(pose.rotation, *rotation, weight);
                }
                MmdMorphOffset::Uv {
                    vertex_index,
                    offset,
                } => {
                    if let Some(uv) = self.uv0.get_mut(*vertex_index as usize) {
                        uv[0] += offset[0] * weight;
                        uv[1] += offset[1] * weight;
                    }
                }
                MmdMorphOffset::AdditionalUv {
                    uv_index,
                    vertex_index,
                    offset,
                } => {
                    let uv = self
                        .uv_offsets
                        .entry((*uv_index, *vertex_index))
                        .or_default();
                    for c in 0..4 {
                        uv[c] += offset[c] * weight;
                    }
                }
                MmdMorphOffset::Material {
                    material_index,
                    mode,
                    diffuse,
                    ..
                } => {
                    let targets = if *material_index < 0 {
                        &mut *self.material_diffuse
                    } else if let Some(material) =
                        self.material_diffuse.get_mut(*material_index as usize)
                    {
                        std::slice::from_mut(material)
                    } else {
                        continue;
                    };
                    for current in targets {
                        for c in 0..4 {
                            let modelled = if *mode == 1 {
                                current[c] * diffuse[c]
                            } else {
                                current[c] + diffuse[c]
                            };
                            current[c] += (modelled - current[c]) * weight;
                        }
                    }
                }
            }
        }
    }
}

impl Model {
    /// Shade the posed triangles with the document's material table.
    fn shade(&mut self) {
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for position in &self.positions {
            min_x = min_x.min(position[0]);
            max_x = max_x.max(position[0]);
            min_y = min_y.min(position[1]);
            max_y = max_y.max(position[1]);
        }
        if min_x == f32::MAX {
            return;
        }
        let height = (max_y - min_y).max(0.001);
        self.camera = Camera {
            center: [(min_x + max_x) * 0.5, (min_y + max_y) * 0.5],
            scale: self.output_size as f32 / height,
        };
        let mut target = RasterTarget::new(self.output_size, self.output_size);
        raster::rasterize(self, &mut target, &self.camera);
        self.output = target.into_image();
    }

    /// The frozen-contract frame for the current output page.
    fn frame(&self) -> RenderFrame {
        let mut vertices = Vec::with_capacity(self.positions.len());
        let mut indices = Vec::new();
        let mut draws = Vec::new();
        // The shaded output page is the last page; every primitive draws into
        // it, splitting the shared vertex buffer by its own index range.
        let page = self.pages.len() as u32;
        for (position, uv) in self.positions.iter().zip(self.uv0.iter()) {
            vertices.push(Vertex {
                x: position[0],
                y: position[1],
                z: position[2],
                u: uv[0],
                v: uv[1],
            });
        }
        // Every primitive indexes the one shared vertex buffer, so every
        // draw starts at offset 0. (Previously the offset advanced by the
        // full vertex count per primitive, walking past the end of the
        // buffer for every primitive after the first.)
        for index in 0..self.rest.primitive_count() {
            let Some(index_bytes) = self.rest.index_bytes(index) else {
                continue;
            };
            let index_offset = indices.len() as u32;
            for chunk in index_bytes.as_chunks::<4>().0 {
                indices.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
            }
            if indices.len() as u32 > index_offset {
                draws.push(DrawCommand {
                    page,
                    blend: BlendMode::Normal,
                    alpha: 1.0,
                    vertex_offset: 0,
                    vertex_count: vertices.len() as u32,
                    index_offset,
                    index_count: indices.len() as u32 - index_offset,
                });
            }
        }
        RenderFrame {
            pages: Vec::new(),
            geometry: FrameGeometry {
                vertices,
                indices,
                draws,
            },
        }
    }
}

/// The four skin joints/weights of a vertex, read from the rest engine's
/// interleaved buffer.
fn skin(source: &[u8], vertex_index: usize) -> ([u32; 4], [f32; 4]) {
    let offset = vertex_index * VERTEX_STRIDE + 32;
    let mut joints = [0u32; 4];
    let mut weights = [0.0f32; 4];
    for slot in 0..4 {
        let at = offset + slot * 4;
        joints[slot] =
            u32::from_le_bytes([source[at], source[at + 1], source[at + 2], source[at + 3]]);
        let at = offset + 16 + slot * 4;
        weights[slot] =
            f32::from_le_bytes([source[at], source[at + 1], source[at + 2], source[at + 3]]);
    }
    (joints, weights)
}

/// Rotate `point` about `bone_position` by `pose.rotation`, then offset by the
/// bone's rest position and animated translation.
fn transform_point(point: [f32; 3], bone_position: [f32; 3], pose: &BonePose) -> [f32; 3] {
    let local = [
        point[0] - bone_position[0],
        point[1] - bone_position[1],
        point[2] - bone_position[2],
    ];
    let [x, y, z, w] = pose.rotation;
    let (px, py, pz) = (local[0], local[1], local[2]);
    let tx = 2.0 * (y * pz - z * py);
    let ty = 2.0 * (z * px - x * pz);
    let tz = 2.0 * (x * py - y * px);
    let rotated = [
        px + w * tx + (y * tz - z * ty),
        py + w * ty + (z * tx - x * tz),
        pz + w * tz + (x * ty - y * tx),
    ];
    [
        rotated[0] + bone_position[0] + pose.position[0],
        rotated[1] + bone_position[1] + pose.position[1],
        rotated[2] + bone_position[2] + pose.position[2],
    ]
}

/// Ease-in-out cubic, matching the Vue emote cross-fade.
fn ease_in_out_cubic(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Decode one texture blob into RGBA8 pixels.
fn decode_texture(bytes: &[u8]) -> Option<Image> {
    let decoded = image::load_from_memory(bytes).ok()?.to_rgba8();
    Some(Image::new(decoded.width(), decoded.height()).with_pixels(decoded.into_raw()))
}

// ---------------------------------------------------------------------------
// Renderer
// ---------------------------------------------------------------------------

/// The MMD renderer: the frozen backend plus the models it drives.
///
/// It is `Send` (the backend is confined to one render thread) and not `Sync`;
/// the platform drives it from a single thread.
pub struct MmdNativeRenderer {
    backend: RenderBackend,
    models: Vec<Option<Model>>,
}

// The backend is Send; the renderer owns it and adds no shared state.
unsafe impl Send for MmdNativeRenderer {}

impl Drop for MmdNativeRenderer {
    fn drop(&mut self) {
        // Idempotent with dispose(): disposed models have been taken out of
        // their slots already, so no id is released twice.
        for model in self.models.iter_mut().flatten() {
            for id in model.texture_ids.drain(..) {
                let _ = self.backend.release_texture(id);
            }
        }
    }
}

impl MmdNativeRenderer {
    /// Create a renderer bound to the platform's texture registry.
    ///
    /// `registry` carries the platform's `register_texture` /
    /// `release_texture` closures and opaque ctx; the renderer never
    /// fabricates a texture id.
    pub fn create(registry: TextureRegistry) -> Self {
        MmdNativeRenderer {
            backend: RenderBackend::create(crate::contract::kind::MMD, registry),
            models: Vec::new(),
        }
    }

    /// The model kind this renderer serves.
    pub fn kind(&self) -> BackendKind {
        BackendKind::Mmd
    }

    /// Resolve a handle to its slot.
    fn slot(&self, handle: airi_render_handle) -> anyhow::Result<usize> {
        (handle.id as usize)
            .checked_sub(1)
            .filter(|index| *index < self.models.len())
            .ok_or_else(|| anyhow::anyhow!("mmd: unknown handle {}", handle.id))
    }

    fn model(&self, handle: airi_render_handle) -> anyhow::Result<&Model> {
        let index = self.slot(handle)?;
        self.models[index]
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("mmd: handle {} is disposed", handle.id))
    }

    fn model_mut(&mut self, handle: airi_render_handle) -> anyhow::Result<&mut Model> {
        let index = self.slot(handle)?;
        self.models[index]
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("mmd: handle {} is disposed", handle.id))
    }

    /// Load a `.pmx` and return its handle.
    ///
    /// Fails loudly with [`MmdNativeError::NoVowelMorphs`] when the model has
    /// no vowel morph (lip-sync would be a lie), and with
    /// [`MmdNativeError::UnsupportedDocument`] when it has no renderable
    /// geometry or no material data — never an empty render and never a
    /// fabricated texture.
    pub fn load(
        &mut self,
        asset_path: &str,
    ) -> Result<(airi_render_handle, RenderFrame), MmdNativeError> {
        self.load_with_options(asset_path, None)
    }

    /// Load a `.pmx` (or a `.zip` bundle containing one) with
    /// `mmdRenderScale` / `mmdIdleAnimationEnabled` options.
    ///
    /// A companion `.vmd` next to the resolved `.pmx` (see
    /// [`discover_companion_vmd`]) is bound as a looping idle motion; one
    /// that fails to parse is ignored rather than failing the load.
    pub fn load_with_options(
        &mut self,
        asset_path: &str,
        options_json: Option<&str>,
    ) -> Result<(airi_render_handle, RenderFrame), MmdNativeError> {
        self.load_scoped(asset_path, options_json, None)
    }

    fn load_scoped(
        &mut self,
        asset_path: &str,
        options_json: Option<&str>,
        root: Option<&Path>,
    ) -> Result<(airi_render_handle, RenderFrame), MmdNativeError> {
        let options = parse_mmd_model_options(options_json);
        let (pmx_path, bundle_root) = resolve_load_pmx_path(asset_path, root)?;
        // Parse the PMX once: the rest engine assembles from the parsed
        // document and resolves textures relative to the model (the same
        // resolution `RestPoseEngine::from_path` performs).
        let document = anima_mmd::MmdModel::from_path(&pmx_path)?;
        if let Some(root) = &bundle_root {
            if document
                .textures
                .iter()
                .any(|path| !bundled_texture_path_allowed(root, &pmx_path, path))
            {
                return Err(MmdNativeError::UnsupportedDocument(
                    "MMD texture leaves model bundle".into(),
                ));
            }
        }
        let mut rest = RestPoseEngine::build(&document);
        rest.resolve_textures(pmx_path.parent());
        if document.vertices.is_empty() || document.faces.is_empty() {
            return Err(MmdNativeError::UnsupportedDocument(format!(
                "{asset_path} has no renderable geometry"
            )));
        }
        if rest.materials().is_empty() {
            return Err(MmdNativeError::UnsupportedDocument(format!(
                "{asset_path} has no material data"
            )));
        }
        // Every morph type this driver cannot resolve fails the load
        // loudly; supported types (vertex/group/bone/UV/additional-UV/
        // material) are all applied in `apply_typed_member`.
        for morph in &document.morphs {
            match morph.morph_type {
                anima_mmd::morph_types::GROUP
                | anima_mmd::morph_types::VERTEX
                | anima_mmd::morph_types::BONE
                | anima_mmd::morph_types::UV
                | anima_mmd::morph_types::ADDITIONAL_UV_1
                | anima_mmd::morph_types::ADDITIONAL_UV_2
                | anima_mmd::morph_types::ADDITIONAL_UV_3
                | anima_mmd::morph_types::ADDITIONAL_UV_4
                | anima_mmd::morph_types::MATERIAL => {}
                other => {
                    return Err(MmdNativeError::UnsupportedDocument(format!(
                        "{asset_path} morph {:?} has unsupported morph type {other}",
                        morph.name
                    )));
                }
            }
        }
        let mixer = MorphMixer::resolve(&document);
        if mixer.resolved_vowels().is_empty() {
            return Err(MmdNativeError::NoVowelMorphs(document.name.clone()));
        }

        // Decode each material's base colour once and let the platform mint a
        // texture id for it. Materials that resolve to the same file share a
        // page; a material whose texture is missing is untextured, not fatal
        // (the parser counts the failure and the shading falls back to the
        // flat base colour).
        let mut rollback = TextureRollback::new(self.backend.registry());
        let mut pages: Vec<Image> = Vec::new();
        let mut page_by_material: HashMap<u32, u32> = HashMap::new();
        let mut page_by_source: HashMap<&[u8], u32> = HashMap::new();
        for (index, material) in rest.materials().iter().enumerate() {
            let Some(texture) = &material.texture else {
                continue;
            };
            let source = texture.bytes.as_slice();
            let page = match page_by_source.get(source) {
                Some(page) => *page,
                None => {
                    let image = decode_texture(&texture.bytes).ok_or_else(|| {
                        MmdNativeError::UnsupportedDocument(format!(
                            "{asset_path} material {index} base colour is not decodable"
                        ))
                    })?;
                    let texture_id = self
                        .backend
                        .register_texture(image.width, image.height)
                        .map_err(|err| {
                            MmdNativeError::UnsupportedDocument(format!(
                                "{asset_path}: platform refused a texture: {err}"
                            ))
                        })?;
                    rollback.track(texture_id);
                    page_by_source.insert(source, pages.len() as u32);
                    pages.push(image);
                    (pages.len() - 1) as u32
                }
            };
            page_by_material.insert(index as u32, page);
        }

        // The output surface is the model's own texture, minted by the
        // platform, never an id this driver invents.
        let output_texture_id = self
            .backend
            .register_texture(options.output_size, options.output_size)
            .map_err(|err| {
                MmdNativeError::UnsupportedDocument(format!(
                    "{asset_path}: platform refused the output surface: {err}"
                ))
            })?;
        rollback.track(output_texture_id);

        // VMD tracks name bones and morphs in the authoring language, but a
        // motion authored against the global spellings must still bind:
        // register both names (local first, global as fallback).
        let mut bone_by_name: HashMap<String, usize> = HashMap::new();
        for (index, bone) in document.bones.iter().enumerate() {
            bone_by_name.entry(bone.name.clone()).or_insert(index);
            if !bone.name_global.is_empty() {
                bone_by_name
                    .entry(bone.name_global.clone())
                    .or_insert(index);
            }
        }
        let mut morph_by_name: HashMap<String, usize> = HashMap::new();
        for (index, morph) in document.morphs.iter().enumerate() {
            morph_by_name.entry(morph.name.clone()).or_insert(index);
            if !morph.name_global.is_empty() {
                morph_by_name
                    .entry(morph.name_global.clone())
                    .or_insert(index);
            }
        }
        let uv0: Vec<[f32; 2]> = document.vertices.iter().map(|vertex| vertex.uv).collect();
        let material_diffuse_rest: Vec<[f32; 4]> =
            rest.materials().iter().map(|m| m.base_color).collect();

        // Companion idle motion: discovered next to the resolved `.pmx`
        // (extracted tree for bundles). An unparsable candidate is ignored
        // cleanly — the model still loads at rest.
        let (motion, loop_motion) = match discover_companion_vmd(&pmx_path)
            .filter(|path| bundle_root.is_none() || !path.is_symlink())
            .and_then(|vmd_path| VmdMotion::from_path(&vmd_path).ok())
        {
            Some(motion) => (Some(motion), true),
            None => (None, false),
        };

        let mut model = Model {
            rest,
            document,
            mixer,
            pages,
            page_by_material,
            texture_ids: rollback.commit(),
            output: Image::new(options.output_size, options.output_size),
            camera: Camera::default(),
            bone_by_name,
            morph_by_name,
            motion,
            named_motions: NamedMotionMixer::new(MotionRegistry::default()),
            base_bones: HashMap::new(),
            loop_motion,
            idle_animation_enabled: options.idle_animation_enabled,
            output_size: options.output_size,
            pose: Pose::default(),
            time_seconds: 0.0,
            weights: [0.0; 14],
            lip_sync_sink: 0.0,
            viseme_sink: None,
            emotion: (String::new(), String::new(), 0.0),
            emotion_stamp: CueStamp::default(),
            emotion_from: [0.0; 14],
            emotion_to: [0.0; 14],
            emotion_progress: 1.0,
            ambient_phase: 0.0,
            positions: Vec::new(),
            uv0_rest: uv0.clone(),
            uv0,
            uv_offsets: HashMap::new(),
            material_diffuse: material_diffuse_rest,
            bone_morph_offsets: HashMap::new(),
        };
        model.tick(0.0);
        let frame = model.frame();
        let handle = airi_render_handle {
            id: self.models.len() as u64 + 1,
            texture_id: output_texture_id,
        };
        self.models.push(Some(model));
        Ok((handle, frame))
    }

    /// Texture pages for a loaded model: the decoded base colours, then the
    /// shaded output surface the platform presents.
    pub fn pages(&mut self, handle: airi_render_handle) -> anyhow::Result<Vec<TexturePayload>> {
        let model = self.model(handle)?;
        let mut pages = Vec::with_capacity(model.pages.len() + 1);
        for (index, image) in model.pages.iter().enumerate() {
            pages.push(TexturePayload {
                name: format!("mmd-page-{index}"),
                width: image.width,
                height: image.height,
                format: TextureFormat::Rgba8,
                premultiplied_alpha: false,
                pixels: image.pixels.clone(),
            });
        }
        pages.push(TexturePayload {
            name: "mmd-output".to_string(),
            width: model.output.width,
            height: model.output.height,
            format: TextureFormat::Rgba8,
            premultiplied_alpha: false,
            pixels: model.output.pixels.clone(),
        });
        Ok(pages)
    }

    /// Geometry for the next frame without advancing time or re-shading.
    ///
    /// The frozen ABI's frame-count call uses this so sizing a frame does not
    /// silently render it a second time.
    pub fn frame_geometry(&self, handle: airi_render_handle) -> anyhow::Result<FrameGeometry> {
        Ok(self.model(handle)?.frame().geometry)
    }

    /// Advance by `delta_seconds` and return the resolved frame.
    pub fn render(
        &mut self,
        handle: airi_render_handle,
        delta_seconds: f32,
    ) -> anyhow::Result<RenderFrame> {
        let model = self.model_mut(handle)?;
        model.tick(delta_seconds);
        Ok(model.frame())
    }

    /// Set the continuous mouth-open weight in `[0, 1]` (the `あ` channel).
    ///
    /// Records the clamped level unconditionally; when the model has no vowel
    /// morphs the morph write is a no-op rather than error-spamming every frame.
    pub fn set_lip_sync(&mut self, handle: airi_render_handle, weight: f32) -> anyhow::Result<()> {
        let model = self.model_mut(handle)?;
        model.lip_sync_sink = clamp_finite(weight, 0.0, 1.0);
        if model.viseme_sink.take().is_some() {
            for slot in VOWEL_SLOTS {
                model.weights[slot_index(slot)] = 0.0;
            }
        }
        if !model.mixer.resolved_vowels().is_empty() {
            let index = slot_index(MorphSlot::VowelA);
            model.weights[index] = model.lip_sync_sink * MOUTH_OPEN_CAP;
        }
        Ok(())
    }

    /// Apply five already-smoothed vowel weights after VMD and emotion mixing.
    pub fn set_visemes(
        &mut self,
        handle: airi_render_handle,
        weights: [f32; 5],
    ) -> anyhow::Result<()> {
        let model = self.model_mut(handle)?;
        model.viseme_sink = Some(weights.map(|v| clamp_finite(v, 0.0, 1.0)));
        model.reassert_lip_sync();
        Ok(())
    }

    /// Read the last explicit five-vowel frame in aa, ih, ou, ee, oh order.
    pub fn visemes(&self, handle: airi_render_handle) -> anyhow::Result<[f32; 5]> {
        Ok(self.model(handle)?.viseme_sink.unwrap_or([0.0; 5]))
    }

    /// Apply one expression/motion/vfx cue by semantic tag.
    ///
    /// Only `"emotion"` (and legacy `""`) cues drive facial expression morph
    /// weights (additively, so blink and lip-sync keep running). `"motion"`
    /// and `"vfx"` cues record the cue metadata cleanly without mutating
    /// facial morph weights or rejecting non-expression tags.
    pub fn set_emotion(
        &mut self,
        handle: airi_render_handle,
        tag: &str,
        kind: &str,
        intensity: f32,
        stamp: CueStamp,
    ) -> anyhow::Result<()> {
        let model = self.model_mut(handle)?;
        let normalized = clamp_finite(intensity, 0.0, 1.0);
        if kind.eq_ignore_ascii_case("motion") || kind.eq_ignore_ascii_case("vfx") {
            model.emotion = (tag.to_string(), kind.to_string(), normalized);
            model.emotion_stamp = stamp;
            return Ok(());
        }
        let preset = emotion_preset(tag).ok_or_else(|| {
            anyhow::anyhow!("mmd: unknown emotion tag {tag:?} (the model has no such morph set)")
        })?;
        if kind.is_empty() || kind.eq_ignore_ascii_case("emotion") {
            model.emotion_from = model.weights;
            model.emotion_to = model.weights;
            for slot in EXPRESSION_SLOTS {
                model.emotion_to[slot_index(slot)] = 0.0;
            }
            for slot in VOWEL_SLOTS {
                model.emotion_to[slot_index(slot)] = 0.0;
            }
            for (slot, value) in preset.influences {
                model.emotion_to[slot_index(*slot)] = value * normalized;
            }
            model.emotion_progress = 0.0;
        }
        model.emotion = (tag.to_string(), kind.to_string(), normalized);
        model.emotion_stamp = stamp;
        Ok(())
    }

    /// Apply `mmdIdleAnimationEnabled` from an options JSON to a live model.
    ///
    /// Only the idle flag is dynamic: `mmdRenderScale` is an output-surface
    /// size fixed at load. A missing/invalid field keeps the current value;
    /// when idle is disabled the VMD pose freezes while emotion/lip-sync
    /// keep animating.
    pub fn set_options(
        &mut self,
        handle: airi_render_handle,
        options_json: Option<&str>,
    ) -> anyhow::Result<()> {
        if let Some(enabled) = parse_idle_animation_enabled(options_json) {
            self.model_mut(handle)?.idle_animation_enabled = enabled;
        }
        Ok(())
    }

    /// Set a continuous idle/ambient motion phase in `[0, 1]`.
    pub fn set_ambient_phase(
        &mut self,
        handle: airi_render_handle,
        phase: f32,
    ) -> anyhow::Result<()> {
        self.model_mut(handle)?.ambient_phase = clamp_finite(phase, 0.0, 1.0);
        Ok(())
    }

    /// Read back the current mouth-open weight (observable lip-sync sink).
    pub fn lip_sync(&mut self, handle: airi_render_handle) -> anyhow::Result<f32> {
        Ok(self.model(handle)?.lip_sync_sink)
    }

    /// Read back the current emotion cue (observable emotion sink).
    pub fn emotion(
        &mut self,
        handle: airi_render_handle,
    ) -> anyhow::Result<(String, String, f32, CueStamp)> {
        let model = self.model(handle)?;
        Ok((
            model.emotion.0.clone(),
            model.emotion.1.clone(),
            model.emotion.2,
            model.emotion_stamp,
        ))
    }

    /// Read back the current ambient phase (observable ambient sink).
    pub fn ambient_phase(&mut self, handle: airi_render_handle) -> anyhow::Result<f32> {
        Ok(self.model(handle)?.ambient_phase)
    }

    /// The logical slots the document resolved (diagnostics / settings UI).
    pub fn resolved_slots(&self, handle: airi_render_handle) -> Vec<MorphSlot> {
        self.model(handle)
            .map(|model| model.mixer.resolved_slots())
            .unwrap_or_default()
    }

    /// The resolved vowel slots, in mixer order.
    pub fn resolved_vowels(&self, handle: airi_render_handle) -> Vec<MorphSlot> {
        self.model(handle)
            .map(|model| model.mixer.resolved_vowels())
            .unwrap_or_default()
    }

    /// How many models are live (diagnostics).
    pub fn model_count(&self) -> usize {
        self.models.iter().filter(|model| model.is_some()).count()
    }

    /// Release all native resources for `handle` (and its textures). Idempotent.
    pub fn dispose(&mut self, handle: airi_render_handle) -> anyhow::Result<()> {
        let Some(index) = (handle.id as usize)
            .checked_sub(1)
            .filter(|index| *index < self.models.len())
        else {
            return Ok(()); // idempotent
        };
        if let Some(model) = self.models[index].take() {
            for id in model.texture_ids {
                self.backend.release_texture(id)?;
            }
        }
        Ok(())
    }
}

impl RendererBackend for MmdNativeRenderer {
    fn kind(&self) -> BackendKind {
        BackendKind::Mmd
    }

    fn load(&mut self, asset_path: &str) -> anyhow::Result<(airi_render_handle, RenderFrame)> {
        let (handle, frame) = self.load(asset_path)?;
        Ok((handle, frame))
    }

    fn pages(&mut self, handle: airi_render_handle) -> anyhow::Result<Vec<TexturePayload>> {
        self.pages(handle)
    }

    fn render(
        &mut self,
        handle: airi_render_handle,
        delta_seconds: f32,
    ) -> anyhow::Result<RenderFrame> {
        self.render(handle, delta_seconds)
    }

    fn set_lip_sync(&mut self, handle: airi_render_handle, weight: f32) -> anyhow::Result<()> {
        self.set_lip_sync(handle, weight)
    }

    fn set_emotion(
        &mut self,
        handle: airi_render_handle,
        tag: &str,
        kind: &str,
        intensity: f32,
        stamp: CueStamp,
    ) -> anyhow::Result<()> {
        self.set_emotion(handle, tag, kind, intensity, stamp)
    }

    fn get_emotion(
        &mut self,
        handle: airi_render_handle,
    ) -> anyhow::Result<(String, String, f32, CueStamp)> {
        self.emotion(handle)
    }

    fn set_ambient_phase(&mut self, handle: airi_render_handle, phase: f32) -> anyhow::Result<()> {
        self.set_ambient_phase(handle, phase)
    }

    fn dispose(&mut self, handle: airi_render_handle) -> anyhow::Result<()> {
        self.dispose(handle)
    }
}

// ---------------------------------------------------------------------------
// C ABI for the MMD backend in `cpp/mmd_backend.cpp`.
//
// The frozen `render_contract.h` dispatch reaches the MMD driver through these
// `anima_mmd_*` entry points; the C++ side owns the `airi_render_backend`
// table and mints no texture id of its own. Each function maps 1:1 onto an
// `MmdNativeRenderer` method, so the C ABI stays a thin, checked shell.
// ---------------------------------------------------------------------------

/// The renderer instance the C ABI drives (one per backend).
///
/// The C++ side holds it as an opaque `void *`; every entry point takes it back
/// as the first argument.
pub struct MmdCInstance {
    renderer: MmdNativeRenderer,
    /// Last error message, NUL-terminated.
    error: Vec<u8>,
    /// Storage for the emotion tag handed back through the C ABI.
    emotion_tag: CString,
    /// Storage for the emotion kind handed back through the C ABI.
    emotion_kind: CString,
    motion_name: CString,
}

/// The frozen error codes the C ABI reports.
const MMD_OK: i32 = 0;
const MMD_ERR: i32 = 1;

/// Build a renderer from the platform's texture registry.
///
/// # Safety
///
/// `register` must be `Some` and a valid `extern "C"` callback; `release`, if `Some`, must likewise be valid. `ctx` is handed verbatim to both callbacks and must stay valid for the instance's lifetime. `out_renderer` must be non-null and writable; on success it receives the sole owning pointer, reclaimable only via the matching destroy.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_create(
    register: Option<unsafe extern "C" fn(*mut c_void, u32, u32) -> u32>,
    release: Option<unsafe extern "C" fn(*mut c_void, u32)>,
    ctx: *mut c_void,
    out_renderer: *mut *mut MmdCInstance,
) -> i32 {
    if out_renderer.is_null() {
        return MMD_ERR;
    }
    let Some(register) = register else {
        return MMD_ERR;
    };
    unsafe extern "C" fn noop_release(_: *mut c_void, _: u32) {}
    let release: unsafe extern "C" fn(*mut c_void, u32) = release.unwrap_or(noop_release);
    let registry = TextureRegistry::new(register, release, ctx);
    let instance = Box::new(MmdCInstance {
        renderer: MmdNativeRenderer::create(registry),
        error: b"\0".to_vec(),
        emotion_tag: CString::new("").expect("empty"),
        emotion_kind: CString::new("").expect("empty"),
        motion_name: CString::new("").expect("empty"),
    });
    *out_renderer = Box::into_raw(instance);
    MMD_OK
}

/// Destroy a renderer created by [`anima_mmd_create`].
///
/// # Safety
///
/// `renderer` must be null or the exact pointer returned by the matching create, not yet destroyed. Destroying twice, or calling any other entry point on it afterwards, is UB.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_destroy(renderer: *mut MmdCInstance) {
    if !renderer.is_null() {
        drop(Box::from_raw(renderer));
    }
}

/// Load a `.pmx`, returning its handle and output texture id.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create; `asset_path` must be non-null and point to a valid NUL-terminated string for the call. `out_id` must be non-null and writable; `out_texture_id` may be null, otherwise writable. The returned `id` must be passed back verbatim to later calls.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_load(
    renderer: *mut MmdCInstance,
    asset_path: *const c_char,
    out_id: *mut u64,
    out_texture_id: *mut u32,
) -> i32 {
    anima_mmd_load_with_options(
        renderer,
        asset_path,
        std::ptr::null(),
        out_id,
        out_texture_id,
    )
}

/// Load a `.pmx`, returning its handle and output texture id, with the
/// `mmdRenderScale` / `mmdIdleAnimationEnabled` options from `options_json`.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create; `asset_path` must be non-null and point to a valid NUL-terminated string for the call; `options_json` may be null (defaults), otherwise likewise valid. `out_id` must be non-null and writable; `out_texture_id` may be null, otherwise writable. The returned `id` must be passed back verbatim to later calls.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_load_with_options(
    renderer: *mut MmdCInstance,
    asset_path: *const c_char,
    options_json: *const c_char,
    out_id: *mut u64,
    out_texture_id: *mut u32,
) -> i32 {
    anima_mmd_load_in_cache(
        renderer,
        asset_path,
        options_json,
        std::ptr::null(),
        out_id,
        out_texture_id,
    )
}

/// Same requirements as `anima_mmd_load_with_options`; `cache_root` is null
/// or points to the `&Path` borrowed by RenderBackend for this call only.
#[no_mangle]
unsafe extern "C" fn anima_mmd_load_in_cache(
    renderer: *mut MmdCInstance,
    asset_path: *const c_char,
    options_json: *const c_char,
    cache_root: *const c_void,
    out_id: *mut u64,
    out_texture_id: *mut u32,
) -> i32 {
    if renderer.is_null() || asset_path.is_null() || out_id.is_null() {
        return MMD_ERR;
    }
    let path = CStr::from_ptr(asset_path).to_string_lossy();
    let options = if options_json.is_null() {
        None
    } else {
        Some(CStr::from_ptr(options_json).to_string_lossy().into_owned())
    };
    let root = cache_root.cast::<&Path>().as_ref().copied();
    match (*renderer)
        .renderer
        .load_scoped(&path, options.as_deref(), root)
    {
        Ok((handle, _frame)) => {
            *out_id = handle.id;
            if !out_texture_id.is_null() {
                *out_texture_id = handle.texture_id;
            }
            MMD_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Update a live model's `mmdIdleAnimationEnabled` flag from `options_json`.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned; `options_json` may be null (no-op), otherwise must point to a valid NUL-terminated string for the call.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_set_options(
    renderer: *mut MmdCInstance,
    id: u64,
    options_json: *const c_char,
) -> i32 {
    if renderer.is_null() {
        return MMD_ERR;
    }
    let options = if options_json.is_null() {
        None
    } else {
        Some(CStr::from_ptr(options_json).to_string_lossy().into_owned())
    };
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.set_options(handle, options.as_deref()) {
        Ok(()) => MMD_OK,
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Number of texture pages the platform must upload for a model.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned; `out_count` must be non-null and writable.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_page_count(
    renderer: *mut MmdCInstance,
    id: u64,
    out_count: *mut usize,
) -> i32 {
    if renderer.is_null() || out_count.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.model(handle) {
        Ok(model) => {
            *out_count = model.pages.len() + 1;
            MMD_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Copy one page's pixels into the caller's buffer.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned; `index` must be within the page count. Non-null out pointers must be writable; `out_pixels`, if non-null, must have room for `pixel_cap` bytes (a zero cap is a size query and skips the fit check).
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_page(
    renderer: *mut MmdCInstance,
    id: u64,
    index: usize,
    out_width: *mut u32,
    out_height: *mut u32,
    out_pixels: *mut u8,
    pixel_cap: usize,
) -> i32 {
    if renderer.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    let model = match (*renderer).renderer.model(handle) {
        Ok(model) => model,
        Err(err) => {
            store_error(renderer, &err.to_string());
            return MMD_ERR;
        }
    };
    let page = if index == model.pages.len() {
        &model.output
    } else if let Some(page) = model.pages.get(index) {
        page
    } else {
        return MMD_ERR;
    };
    if page.pixels.len() > pixel_cap && pixel_cap != 0 {
        // A zero cap is the caller's size query (it wants width/height); only a
        // real, too-small buffer is an error.
        return MMD_ERR;
    }
    if !out_width.is_null() {
        *out_width = page.width;
    }
    if !out_height.is_null() {
        *out_height = page.height;
    }
    if pixel_cap != 0 && !out_pixels.is_null() {
        std::ptr::copy_nonoverlapping(page.pixels.as_ptr(), out_pixels, page.pixels.len());
    }
    MMD_OK
}

/// Advance once, borrowing only the shaded surface until the next mutation.
///
/// # Safety
/// `renderer` must be a live instance and `out_page` writable. The caller
/// must finish reading the returned pixels before mutating the instance.
#[no_mangle]
unsafe extern "C" fn anima_mmd_output(
    renderer: *mut MmdCInstance,
    id: u64,
    delta_seconds: f32,
    out_page: *mut airi_render_page,
) -> i32 {
    if renderer.is_null() || out_page.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.model_mut(handle) {
        Ok(model) => {
            model.tick(delta_seconds);
            let output = &model.output;
            out_page.write(airi_render_page::output(
                c"mmd-output",
                output.width,
                output.height,
                &output.pixels,
            ));
            MMD_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Write the resolved frame into the frozen vertex/index/draw buffers.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned. Each non-null out buffer must be writable for at least its cap elements; the caps must be at least the resolved counts (query via the frame-counts entry point first).
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn anima_mmd_render(
    renderer: *mut MmdCInstance,
    id: u64,
    delta_seconds: f32,
    out_vertices: *mut Vertex,
    vertex_cap: usize,
    out_indices: *mut u32,
    index_cap: usize,
    out_draws: *mut DrawCommand,
    draw_cap: usize,
) -> i32 {
    if renderer.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    let frame = match (*renderer).renderer.render(handle, delta_seconds) {
        Ok(frame) => frame,
        Err(err) => {
            store_error(renderer, &err.to_string());
            return MMD_ERR;
        }
    };
    let geometry = &frame.geometry;
    if geometry.vertices.len() > vertex_cap
        || geometry.indices.len() > index_cap
        || geometry.draws.len() > draw_cap
    {
        return MMD_ERR;
    }
    if !out_vertices.is_null() {
        std::ptr::copy_nonoverlapping(
            geometry.vertices.as_ptr(),
            out_vertices,
            geometry.vertices.len(),
        );
    }
    if !out_indices.is_null() {
        std::ptr::copy_nonoverlapping(
            geometry.indices.as_ptr(),
            out_indices,
            geometry.indices.len(),
        );
    }
    if !out_draws.is_null() {
        std::ptr::copy_nonoverlapping(geometry.draws.as_ptr(), out_draws, geometry.draws.len());
    }
    MMD_OK
}

/// Resolved counts for the next frame.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned. Each non-null out pointer must be writable.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_frame_counts(
    renderer: *mut MmdCInstance,
    id: u64,
    out_vertices: *mut usize,
    out_indices: *mut usize,
    out_draws: *mut usize,
) -> i32 {
    if renderer.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    let geometry = match (*renderer).renderer.frame_geometry(handle) {
        Ok(geometry) => geometry,
        Err(err) => {
            store_error(renderer, &err.to_string());
            return MMD_ERR;
        }
    };
    if !out_vertices.is_null() {
        *out_vertices = geometry.vertices.len();
    }
    if !out_indices.is_null() {
        *out_indices = geometry.indices.len();
    }
    if !out_draws.is_null() {
        *out_draws = geometry.draws.len();
    }
    MMD_OK
}

/// Continuous mouth-open weight (the `あ` channel).
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_set_lip_sync(
    renderer: *mut MmdCInstance,
    id: u64,
    weight: f32,
) -> i32 {
    if renderer.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.set_lip_sync(handle, weight) {
        Ok(()) => MMD_OK,
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Apply five independent vowel weights.
///
/// # Safety
/// `renderer` must be a live instance and `id` a handle it returned.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_set_visemes(
    renderer: *mut MmdCInstance,
    id: u64,
    aa: f32,
    ih: f32,
    ou: f32,
    ee: f32,
    oh: f32,
) -> i32 {
    if renderer.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer)
        .renderer
        .set_visemes(handle, [aa, ih, ou, ee, oh])
    {
        Ok(()) => MMD_OK,
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Read the last five-vowel frame; individual output pointers may be null.
///
/// # Safety
/// `renderer` must be live; non-null outputs must be writable floats.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_get_visemes(
    renderer: *mut MmdCInstance,
    id: u64,
    aa: *mut f32,
    ih: *mut f32,
    ou: *mut f32,
    ee: *mut f32,
    oh: *mut f32,
) -> i32 {
    if renderer.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.visemes(handle) {
        Ok(weights) => {
            for (output, value) in [aa, ih, ou, ee, oh].into_iter().zip(weights) {
                if !output.is_null() {
                    *output = value;
                }
            }
            MMD_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Additive emotion cue by semantic tag.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned. `tag` must be non-null and point to a valid NUL-terminated string for the call; `kind` may be null (defaults to `"motion"`), otherwise likewise valid.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_set_emotion(
    renderer: *mut MmdCInstance,
    id: u64,
    tag: *const c_char,
    kind: *const c_char,
    intensity: f32,
    seq: u64,
    ts_ms: i64,
) -> i32 {
    if renderer.is_null() || tag.is_null() {
        return MMD_ERR;
    }
    let tag = CStr::from_ptr(tag).to_string_lossy();
    let kind = if kind.is_null() {
        std::borrow::Cow::Borrowed("motion")
    } else {
        CStr::from_ptr(kind).to_string_lossy()
    };
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer)
        .renderer
        .set_emotion(handle, &tag, &kind, intensity, CueStamp { seq, ts_ms })
    {
        Ok(()) => MMD_OK,
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Continuous idle/ambient phase.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_set_ambient_phase(
    renderer: *mut MmdCInstance,
    id: u64,
    phase: f32,
) -> i32 {
    if renderer.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.set_ambient_phase(handle, phase) {
        Ok(()) => MMD_OK,
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Release a model and its platform textures. Idempotent.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned and not yet disposed. Any later call with that `id` (except a repeat dispose, which is idempotent) is UB.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_dispose(renderer: *mut MmdCInstance, id: u64) -> i32 {
    if renderer.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.dispose(handle) {
        Ok(()) => MMD_OK,
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Read back the mouth-open weight the model last applied.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned; `out_weight`/`out_phase` must be non-null and writable.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_get_lip_sync(
    renderer: *mut MmdCInstance,
    id: u64,
    out_weight: *mut f32,
) -> i32 {
    if renderer.is_null() || out_weight.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.lip_sync(handle) {
        Ok(weight) => {
            *out_weight = weight;
            MMD_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Read back the current emotion cue (tag, kind, intensity, seq, tsMs).
///
/// The kind and stamp are the ones the caller applied (recorded verbatim
/// by `set_emotion`); nothing is synthesised here.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned; `out_tag` must be non-null and writable. The other out pointers may be null, otherwise writable. The returned `c_char` pointers are owned by the instance and valid only until the next mutating call on it.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_get_emotion(
    renderer: *mut MmdCInstance,
    id: u64,
    out_tag: *mut *const c_char,
    out_kind: *mut *const c_char,
    out_intensity: *mut f32,
    out_seq: *mut u64,
    out_ts_ms: *mut i64,
) -> i32 {
    if renderer.is_null() || out_tag.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.emotion(handle) {
        Ok((tag, kind, intensity, stamp)) => {
            (*renderer).emotion_tag = CString::new(tag).unwrap_or_default();
            (*renderer).emotion_kind = CString::new(kind).unwrap_or_default();
            *out_tag = (*renderer).emotion_tag.as_ptr();
            if !out_kind.is_null() {
                *out_kind = (*renderer).emotion_kind.as_ptr();
            }
            if !out_intensity.is_null() {
                *out_intensity = intensity;
            }
            if !out_seq.is_null() {
                *out_seq = stamp.seq;
            }
            if !out_ts_ms.is_null() {
                *out_ts_ms = stamp.ts_ms;
            }
            MMD_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Read back the current ambient phase.
///
/// # Safety
///
/// `renderer` must be a live instance from the matching create and `id` a handle it returned; `out_weight`/`out_phase` must be non-null and writable.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_get_ambient_phase(
    renderer: *mut MmdCInstance,
    id: u64,
    out_phase: *mut f32,
) -> i32 {
    if renderer.is_null() || out_phase.is_null() {
        return MMD_ERR;
    }
    let handle = airi_render_handle { id, texture_id: 0 };
    match (*renderer).renderer.ambient_phase(handle) {
        Ok(phase) => {
            *out_phase = phase;
            MMD_OK
        }
        Err(err) => {
            store_error(renderer, &err.to_string());
            MMD_ERR
        }
    }
}

/// Last error message (NUL-terminated, owned by the instance).
///
/// # Safety
///
/// `renderer` must be null or a live instance from the matching create. The returned NUL-terminated string is owned by the instance (or static, for null) and valid only until the next call on the instance; the caller must copy it before then.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_last_error(renderer: *mut MmdCInstance) -> *const c_char {
    if renderer.is_null() {
        return b"mmd: null instance".as_ptr() as *const c_char;
    }
    let error = &mut (*renderer).error;
    if error.is_empty() {
        error.push(b'0');
    }
    error.as_ptr() as *const c_char
}

/// Register a local skeletal clip without changing facial state.
///
/// # Safety
/// The instance and strings must be valid for this call; id must be live.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_load_motion(
    renderer: *mut MmdCInstance,
    id: u64,
    name: *const c_char,
    path: *const c_char,
) -> i32 {
    if renderer.is_null() || name.is_null() || path.is_null() {
        return MMD_ERR;
    }
    let result = (|| -> Result<(), String> {
        let name = CStr::from_ptr(name)
            .to_str()
            .map_err(|error| error.to_string())?;
        let path = CStr::from_ptr(path)
            .to_str()
            .map_err(|error| error.to_string())?;
        let model = (*renderer)
            .renderer
            .model_mut(airi_render_handle { id, texture_id: 0 })
            .map_err(|error| error.to_string())?;
        let motion = VmdMotion::from_path(path).map_err(|error| error.to_string())?;
        let names = model
            .bone_by_name
            .iter()
            .map(|(name, &index)| (name.clone(), model.document.bones[index].name.clone()))
            .collect();
        model
            .named_motions
            .registry_mut()
            .register(name, NamedVmd { motion, names })
            .map_err(|error| error.to_string())?;
        Ok(())
    })();
    match result {
        Ok(()) => MMD_OK,
        Err(error) => {
            store_error(renderer, &error);
            MMD_ERR
        }
    }
}

/// Play a registered skeletal clip; -1 selects authored/suffix loop intent.
///
/// # Safety
/// The instance and name must be valid for this call; id must be live.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_play_motion(
    renderer: *mut MmdCInstance,
    id: u64,
    name: *const c_char,
    loop_mode: i32,
    crossfade_secs: f32,
    time_scale: f32,
) -> i32 {
    if renderer.is_null() || name.is_null() {
        return MMD_ERR;
    }
    let result = (|| -> Result<(), String> {
        let loop_clip = match loop_mode {
            -1 => None,
            0 => Some(false),
            1 => Some(true),
            _ => return Err("loop mode must be -1, 0, or 1".into()),
        };
        let name = CStr::from_ptr(name)
            .to_str()
            .map_err(|error| error.to_string())?;
        let options = crate::motion_mixer::MotionPlayOptions {
            loop_clip,
            crossfade_secs: if crossfade_secs.is_finite() && crossfade_secs >= 0.0 {
                crossfade_secs
            } else {
                0.4
            },
            time_scale,
        }
        .sanitized();
        let model = (*renderer)
            .renderer
            .model_mut(airi_render_handle { id, texture_id: 0 })
            .map_err(|error| error.to_string())?;
        if !model.named_motions.has_playback() {
            model.base_bones.clone_from(&model.pose.bones);
        }
        model
            .named_motions
            .play_motion(name, options)
            .map_err(|error| error.to_string())?;
        Ok(())
    })();
    match result {
        Ok(()) => MMD_OK,
        Err(error) => {
            store_error(renderer, &error);
            MMD_ERR
        }
    }
}

/// Fade the active skeletal clip back to idle.
///
/// # Safety
/// The instance must be valid and id must be live.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_stop_motion(
    renderer: *mut MmdCInstance,
    id: u64,
    fade_secs: f32,
) -> i32 {
    if renderer.is_null() {
        return MMD_ERR;
    }
    match (*renderer)
        .renderer
        .model_mut(airi_render_handle { id, texture_id: 0 })
    {
        Ok(model) => {
            model.named_motions.stop_motion(fade_secs);
            if !model.named_motions.has_playback() {
                model.pose.bones.clone_from(&model.base_bones);
            }
            MMD_OK
        }
        Err(error) => {
            store_error(renderer, &error.to_string());
            MMD_ERR
        }
    }
}

/// Read resolved playback, not a stale copy of the last request.
///
/// # Safety
/// The instance must be valid; outputs may be null or writable. The returned
/// name remains owned by the instance until the next diagnostic read.
#[no_mangle]
pub unsafe extern "C" fn anima_mmd_get_active_motion(
    renderer: *mut MmdCInstance,
    id: u64,
    name: *mut *const c_char,
    looping: *mut i32,
    crossfade: *mut f32,
    time_scale: *mut f32,
) -> i32 {
    if renderer.is_null() {
        return MMD_ERR;
    }
    let model = match (*renderer)
        .renderer
        .model(airi_render_handle { id, texture_id: 0 })
    {
        Ok(model) => model,
        Err(error) => {
            store_error(renderer, &error.to_string());
            return MMD_ERR;
        }
    };
    let (key, options) = model
        .named_motions
        .active_state()
        .unwrap_or(("", crate::motion_mixer::MotionPlayOptions::default()));
    let key = CString::new(key).expect("registered C string name");
    let options = options.sanitized();
    (*renderer).motion_name = key;
    if !name.is_null() {
        *name = (*renderer).motion_name.as_ptr();
    }
    if !looping.is_null() {
        *looping = i32::from(options.loop_clip.unwrap_or(false));
    }
    if !crossfade.is_null() {
        *crossfade = options.crossfade_secs;
    }
    if !time_scale.is_null() {
        *time_scale = options.time_scale;
    }
    MMD_OK
}

/// Record `message` as the instance's last error.
unsafe fn store_error(renderer: *mut MmdCInstance, message: &str) {
    if renderer.is_null() {
        return;
    }
    let error = &mut (*renderer).error;
    error.clear();
    error.extend_from_slice(message.as_bytes());
    error.push(b'\0');
}

#[cfg(test)]
mod tests {
    #[path = "../../../../anima-mmd/tests/common/mod.rs"]
    pub(super) mod common;
    #[path = "mmd_lipsync_conformance.rs"]
    mod mmd_lipsync_conformance;
    #[path = "mmd_native_test.rs"]
    mod mmd_native_test;
    #[path = "mmd_vmd_playback.rs"]
    mod mmd_vmd_playback;
}

#[cfg(test)]
mod tdd_w159_tests {
    use super::*;
    use anima_mmd::{MmdError, VmdBoneKey, VmdMorphKey};
    use std::path::Path;

    fn assert_quat_near(actual: [f32; 4], expected: [f32; 4]) {
        for (a, e) in actual.iter().zip(expected.iter()) {
            assert!((a - e).abs() < 1e-6, "quat {actual:?} != {expected:?}");
        }
    }

    fn motion_with(bone_frames: &[u32], morph_frames: &[u32]) -> VmdMotion {
        VmdMotion {
            signature: "Vocaloid Motion Data 0002".to_string(),
            legacy_signature: false,
            model_name: String::new(),
            model_name_raw: [0; 20],
            bones: bone_frames
                .iter()
                .map(|&frame| VmdBoneKey {
                    name: String::new(),
                    name_raw: [0; 15],
                    frame,
                    position: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    interpolation: [0; 64],
                })
                .collect(),
            morphs: morph_frames
                .iter()
                .map(|&frame| VmdMorphKey {
                    name: String::new(),
                    name_raw: [0; 15],
                    frame,
                    weight: 0.0,
                })
                .collect(),
            camera_count: 0,
            light_count: 0,
            shadow_count: 0,
            trailing_bytes: 0,
        }
    }

    // ---- output_size_for_scale -------------------------------------------

    #[test]
    fn output_size_scale_zero_and_negative_clamp_to_min() {
        assert_eq!(output_size_for_scale(0.0), 51);
        assert_eq!(output_size_for_scale(-1.0), 51);
        assert_eq!(output_size_for_scale(-100.0), 51);
        assert_eq!(output_size_for_scale(f64::NEG_INFINITY), 51);
    }

    #[test]
    fn output_size_scale_at_min_is_51() {
        // 512 * 0.1 = 51.2 rounds to 51.
        assert_eq!(output_size_for_scale(0.1), 51);
    }

    #[test]
    fn output_size_scale_one_is_default_512() {
        assert_eq!(output_size_for_scale(1.0), OUTPUT_SIZE);
    }

    #[test]
    fn output_size_scale_half_and_double() {
        assert_eq!(output_size_for_scale(0.5), 256);
        assert_eq!(output_size_for_scale(2.0), 1024);
        assert_eq!(output_size_for_scale(0.25), 128);
    }

    #[test]
    fn output_size_scale_max_and_huge_clamp_to_2048() {
        assert_eq!(output_size_for_scale(4.0), 2048);
        assert_eq!(output_size_for_scale(100.0), 2048);
        assert_eq!(output_size_for_scale(f64::INFINITY), 2048);
    }

    #[test]
    fn output_size_scale_monotonic_non_decreasing() {
        let scales = [0.1_f64, 0.25, 0.5, 1.0, 2.0, 3.0, 4.0];
        let sizes: Vec<u32> = scales.iter().map(|&s| output_size_for_scale(s)).collect();
        for pair in sizes.windows(2) {
            assert!(pair[0] <= pair[1], "sizes not monotonic: {sizes:?}");
        }
        assert_eq!(sizes.first(), Some(&51));
        assert_eq!(sizes.last(), Some(&2048));
    }

    #[test]
    fn output_size_scale_nan_is_zero() {
        // NaN survives both clamps and saturates to 0 as u32.
        assert_eq!(output_size_for_scale(f64::NAN), 0);
    }

    // ---- parse_mmd_model_options ------------------------------------------

    #[test]
    fn parse_options_none_and_empty_are_defaults() {
        for input in [None, Some(""), Some("   "), Some("\n\t ")] {
            let opts = parse_mmd_model_options(input);
            assert_eq!(opts.output_size, OUTPUT_SIZE, "input {input:?}");
            assert!(opts.idle_animation_enabled, "input {input:?}");
        }
    }

    #[test]
    fn parse_options_garbage_and_non_object_are_defaults() {
        for input in ["not json", "{", "[]", "42", "\"hi\"", "null", "true"] {
            let opts = parse_mmd_model_options(Some(input));
            assert_eq!(opts.output_size, OUTPUT_SIZE, "input {input:?}");
            assert!(opts.idle_animation_enabled, "input {input:?}");
        }
    }

    #[test]
    fn parse_options_scale_only_valid() {
        let opts = parse_mmd_model_options(Some("{\"mmdRenderScale\": 2.0}"));
        assert_eq!(opts.output_size, 1024);
        assert!(opts.idle_animation_enabled);

        let opts = parse_mmd_model_options(Some("{\"mmdRenderScale\": 0.5}"));
        assert_eq!(opts.output_size, 256);
    }

    #[test]
    fn parse_options_scale_zero_clamps_to_min() {
        let opts = parse_mmd_model_options(Some("{\"mmdRenderScale\": 0}"));
        assert_eq!(opts.output_size, 51);
    }

    #[test]
    fn parse_options_scale_wrong_type_falls_back_to_default() {
        for input in [
            "{\"mmdRenderScale\": \"2\"}",
            "{\"mmdRenderScale\": null}",
            "{\"mmdRenderScale\": true}",
            "{\"mmdRenderScale\": [2]}",
        ] {
            let opts = parse_mmd_model_options(Some(input));
            assert_eq!(opts.output_size, OUTPUT_SIZE, "input {input}");
        }
    }

    #[test]
    fn parse_options_huge_scale_clamps_to_max() {
        let opts = parse_mmd_model_options(Some("{\"mmdRenderScale\": 1000}"));
        assert_eq!(opts.output_size, 2048);
    }

    #[test]
    fn parse_options_idle_false_and_combined() {
        let opts = parse_mmd_model_options(Some("{\"mmdIdleAnimationEnabled\": false}"));
        assert_eq!(opts.output_size, OUTPUT_SIZE);
        assert!(!opts.idle_animation_enabled);

        let opts = parse_mmd_model_options(Some(
            "{\"mmdRenderScale\": 2.0, \"mmdIdleAnimationEnabled\": false}",
        ));
        assert_eq!(opts.output_size, 1024);
        assert!(!opts.idle_animation_enabled);

        let opts = parse_mmd_model_options(Some("{\"mmdIdleAnimationEnabled\": true}"));
        assert!(opts.idle_animation_enabled);
    }

    #[test]
    fn parse_options_idle_wrong_type_keeps_default_true() {
        for input in [
            "{\"mmdIdleAnimationEnabled\": \"false\"}",
            "{\"mmdIdleAnimationEnabled\": 0}",
            "{\"mmdIdleAnimationEnabled\": null}",
        ] {
            let opts = parse_mmd_model_options(Some(input));
            assert!(opts.idle_animation_enabled, "input {input}");
        }
    }

    // ---- parse_idle_animation_enabled -------------------------------------

    #[test]
    fn parse_idle_enabled_true_and_false() {
        assert_eq!(
            parse_idle_animation_enabled(Some("{\"mmdIdleAnimationEnabled\": true}")),
            Some(true)
        );
        assert_eq!(
            parse_idle_animation_enabled(Some("{\"mmdIdleAnimationEnabled\": false}")),
            Some(false)
        );
        // Surrounding whitespace is trimmed.
        assert_eq!(
            parse_idle_animation_enabled(Some("  {\"mmdIdleAnimationEnabled\": true}  ")),
            Some(true)
        );
    }

    #[test]
    fn parse_idle_enabled_absent_or_invalid_is_none() {
        assert_eq!(parse_idle_animation_enabled(None), None);
        assert_eq!(parse_idle_animation_enabled(Some("")), None);
        assert_eq!(parse_idle_animation_enabled(Some("   ")), None);
        assert_eq!(parse_idle_animation_enabled(Some("garbage")), None);
        assert_eq!(parse_idle_animation_enabled(Some("{}")), None);
        assert_eq!(parse_idle_animation_enabled(Some("[]")), None);
        assert_eq!(
            parse_idle_animation_enabled(Some("{\"other\": true}")),
            None
        );
        assert_eq!(
            parse_idle_animation_enabled(Some("{\"mmdIdleAnimationEnabled\": 1}")),
            None
        );
        assert_eq!(
            parse_idle_animation_enabled(Some("{\"mmdIdleAnimationEnabled\": \"true\"}")),
            None
        );
    }

    // ---- looks_like_zip ----------------------------------------------------

    #[test]
    fn looks_like_zip_by_extension_case_insensitive() {
        assert!(looks_like_zip(Path::new("/nonexistent-w159/model.zip")));
        assert!(looks_like_zip(Path::new("/nonexistent-w159/model.ZIP")));
        assert!(looks_like_zip(Path::new("/nonexistent-w159/model.Zip")));
        assert!(looks_like_zip(Path::new("relative/bundle.zip")));
    }

    #[test]
    fn looks_like_zip_nonexistent_non_zip_is_false() {
        assert!(!looks_like_zip(Path::new("/nonexistent-w159/model.pmx")));
        assert!(!looks_like_zip(Path::new("/nonexistent-w159/model.vmd")));
        assert!(!looks_like_zip(Path::new("/nonexistent-w159/model")));
        assert!(!looks_like_zip(Path::new(
            "/nonexistent-w159/model.zip.pmx"
        )));
    }

    // ---- MorphSlot candidates / slot_index --------------------------------

    #[test]
    fn morph_slot_candidates_vowels() {
        assert_eq!(MorphSlot::VowelA.candidates(), &["あ", "a", "A"]);
        assert_eq!(MorphSlot::VowelI.candidates(), &["い", "i", "I"]);
        assert_eq!(MorphSlot::VowelU.candidates(), &["う", "u", "U"]);
        assert_eq!(MorphSlot::VowelE.candidates(), &["え", "e", "E"]);
        assert_eq!(MorphSlot::VowelO.candidates(), &["お", "o", "O"]);
    }

    #[test]
    fn morph_slot_candidates_blink_family() {
        assert_eq!(
            MorphSlot::Blink.candidates(),
            &["まばたき", "blink", "Blink"]
        );
        assert_eq!(
            MorphSlot::BlinkLeft.candidates(),
            &["ウィンク", "ウインク", "wink", "Wink"]
        );
        assert_eq!(
            MorphSlot::BlinkRight.candidates(),
            &["ウィンク右", "ウインク右", "ウィンク2", "wink_r", "Wink_R"]
        );
    }

    #[test]
    fn morph_slot_candidates_expressions() {
        assert_eq!(
            MorphSlot::Smile.candidates(),
            &["笑い", "にこり", "わらい", "smile", "Smile"]
        );
        assert_eq!(
            MorphSlot::Anger.candidates(),
            &["怒り", "いかり", "anger", "Anger"]
        );
        assert_eq!(
            MorphSlot::Sad.candidates(),
            &["悲しい", "悲しむ", "sad", "Sad"]
        );
        assert_eq!(
            MorphSlot::Surprise.candidates(),
            &["驚き", "びっくり", "surprise", "Surprise"]
        );
        assert_eq!(
            MorphSlot::Troubled.candidates(),
            &["困る", "こまる", "troubled", "Troubled"]
        );
        assert_eq!(
            MorphSlot::Serious.candidates(),
            &["真面目", "じと目", "serious", "Serious"]
        );
    }

    #[test]
    fn morph_slot_all_slot_index_and_candidates_invariants() {
        assert_eq!(MorphSlot::ALL.len(), 14);
        assert_eq!(VOWEL_SLOTS.len(), 5);
        for (idx, slot) in MorphSlot::ALL.iter().enumerate() {
            assert_eq!(slot_index(*slot), idx);
            let candidates = slot.candidates();
            assert!(!candidates.is_empty(), "slot {slot:?} has no candidates");
            for candidate in candidates {
                assert!(!candidate.is_empty(), "slot {slot:?} blank candidate");
            }
            // No duplicate name within one slot.
            for pair in candidates.windows(2) {
                assert_ne!(pair[0], pair[1], "slot {slot:?} duplicate candidate");
            }
        }
        assert_eq!(slot_index(MorphSlot::VowelA), 0);
        assert_eq!(slot_index(MorphSlot::VowelO), 4);
        assert_eq!(slot_index(MorphSlot::Blink), 5);
        assert_eq!(slot_index(MorphSlot::Smile), 8);
        assert_eq!(slot_index(MorphSlot::Serious), 13);
        assert_eq!(&VOWEL_SLOTS[..], &MorphSlot::ALL[..5]);
    }

    // ---- emotion_preset ----------------------------------------------------

    #[test]
    fn emotion_preset_happy_angry_surprised() {
        let happy = emotion_preset("happy").expect("happy preset");
        assert_eq!(happy.influences, [(MorphSlot::Smile, 0.8f32)].as_slice());

        let angry = emotion_preset("angry").expect("angry preset");
        assert_eq!(angry.influences, [(MorphSlot::Anger, 0.8f32)].as_slice());

        let surprised = emotion_preset("surprised").expect("surprised preset");
        assert_eq!(
            surprised.influences,
            [(MorphSlot::Surprise, 0.8f32)].as_slice()
        );
    }

    #[test]
    fn emotion_preset_sad_think_awkward() {
        let sad = emotion_preset("sad").expect("sad preset");
        assert_eq!(
            sad.influences,
            [(MorphSlot::Sad, 0.75f32), (MorphSlot::Troubled, 0.3f32)].as_slice()
        );

        let think = emotion_preset("think").expect("think preset");
        assert_eq!(
            think.influences,
            [(MorphSlot::Troubled, 0.5f32), (MorphSlot::Serious, 0.4f32)].as_slice()
        );

        let awkward = emotion_preset("awkward").expect("awkward preset");
        assert_eq!(
            awkward.influences,
            [(MorphSlot::Troubled, 0.6f32), (MorphSlot::Smile, 0.2f32)].as_slice()
        );
    }

    #[test]
    fn emotion_preset_question_curious_neutral() {
        let question = emotion_preset("question").expect("question preset");
        assert_eq!(
            question.influences,
            [(MorphSlot::Troubled, 0.4f32), (MorphSlot::Surprise, 0.2f32)].as_slice()
        );

        let curious = emotion_preset("curious").expect("curious preset");
        assert_eq!(
            curious.influences,
            [(MorphSlot::Surprise, 0.35f32), (MorphSlot::Smile, 0.25f32)].as_slice()
        );

        let neutral = emotion_preset("neutral").expect("neutral preset");
        assert!(neutral.influences.is_empty());
    }

    #[test]
    fn emotion_preset_unknown_and_case_mismatch_is_none() {
        for tag in ["", "joy", "Happy", "HAPPY", " happy", "happy ", "unknown"] {
            assert!(emotion_preset(tag).is_none(), "tag {tag:?} should be None");
        }
    }

    // ---- MmdNativeError Display / From ------------------------------------

    #[test]
    fn mmd_native_error_display_load() {
        let err = MmdNativeError::Load(MmdError::BadMagic);
        assert_eq!(
            err.to_string(),
            "mmd load failed: bad PMX magic (expected \"PMX \")"
        );

        let err = MmdNativeError::Load(MmdError::Truncated { at: "vertices" });
        let text = err.to_string();
        assert!(text.starts_with("mmd load failed: "), "{text}");
        assert!(
            text.contains("truncated PMX data while reading vertices"),
            "{text}"
        );
    }

    #[test]
    fn mmd_native_error_display_unsupported_document() {
        let err = MmdNativeError::UnsupportedDocument("no geometry".to_string());
        assert_eq!(err.to_string(), "unsupported mmd document: no geometry");
    }

    #[test]
    fn mmd_native_error_display_no_vowel_morphs() {
        let err = MmdNativeError::NoVowelMorphs("model.pmx".to_string());
        let text = err.to_string();
        assert!(
            text.contains("model.pmx has no vowel mouth morphs"),
            "{text}"
        );
        assert!(text.contains("lip-sync cannot move the mouth"), "{text}");
    }

    #[test]
    fn mmd_native_error_from_mmd_error_is_load() {
        use std::sync::atomic::{AtomicU32, Ordering};

        static REGISTRATIONS: AtomicU32 = AtomicU32::new(0);
        static RELEASES: AtomicU32 = AtomicU32::new(0);
        extern "C" fn register(_: *mut c_void, _: u32, _: u32) -> u32 {
            REGISTRATIONS.fetch_add(1, Ordering::Relaxed) + 1
        }
        extern "C" fn release(_: *mut c_void, _: u32) {
            RELEASES.fetch_add(1, Ordering::Relaxed);
        }

        let err: MmdNativeError = MmdError::BadMagic.into();
        assert!(matches!(err, MmdNativeError::Load(MmdError::BadMagic)));
        assert!(err.to_string().contains("mmd load failed"));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("invalid.pmx");
        std::fs::write(&path, b"BAD!").unwrap();
        let registry = TextureRegistry::new(register, release, std::ptr::null_mut());
        let mut renderer = MmdNativeRenderer::create(registry);
        let err = match renderer.load(path.to_str().unwrap()) {
            Err(err) => err,
            Ok(_) => panic!("invalid PMX magic must fail the load"),
        };
        assert!(matches!(err, MmdNativeError::Load(MmdError::BadMagic)));
        assert!(err.to_string().contains("mmd load failed: bad PMX magic"));
        assert_eq!(renderer.model_count(), 0);
        drop(renderer);
        assert_eq!(REGISTRATIONS.load(Ordering::Relaxed), 0);
        assert_eq!(RELEASES.load(Ordering::Relaxed), 0);
    }

    // ---- slerp --------------------------------------------------------------

    #[test]
    fn slerp_endpoints_are_identity() {
        let a = [0.0, 0.0, 0.0, 1.0];
        let b = [1.0, 0.0, 0.0, 0.0];
        assert_quat_near(slerp(a, b, 0.0), a);
        assert_quat_near(slerp(a, b, 1.0), b);
        // Same quaternion at both ends stays put for any t.
        assert_quat_near(slerp(a, a, 0.37), a);
    }

    #[test]
    fn slerp_midpoint_between_identity_and_x_flip() {
        let mid = slerp([0.0, 0.0, 0.0, 1.0], [1.0, 0.0, 0.0, 0.0], 0.5);
        let half = std::f32::consts::FRAC_1_SQRT_2;
        assert_quat_near(mid, [half, 0.0, 0.0, half]);
    }

    #[test]
    fn slerp_shortest_arc_negated_quaternion_is_identity() {
        // -identity is the same rotation; the shortest arc must not spin.
        assert_quat_near(
            slerp([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, -1.0], 0.3),
            [0.0, 0.0, 0.0, 1.0],
        );
        assert_quat_near(
            slerp([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, -1.0], 1.0),
            [0.0, 0.0, 0.0, 1.0],
        );
    }

    // ---- Bezier -------------------------------------------------------------

    #[test]
    fn bezier_evaluate_endpoints_and_out_of_range_clamping() {
        let curve = Bezier {
            x1: 20.0,
            y1: 80.0,
            x2: 100.0,
            y2: 40.0,
        };
        assert_eq!(curve.evaluate(0.0), 0.0);
        assert_eq!(curve.evaluate(1.0), 1.0);
        assert_eq!(curve.evaluate(-0.5), 0.0);
        assert_eq!(curve.evaluate(1.5), 1.0);
    }

    #[test]
    fn bezier_evaluate_identity_curve_tracks_t() {
        // Control abscissae equal ordinates, so x(u) == y(u) and the
        // solved curve must return its input.
        let curve = Bezier {
            x1: 20.0,
            y1: 20.0,
            x2: 100.0,
            y2: 100.0,
        };
        for t in [0.1f32, 0.25, 0.5, 0.75, 0.9] {
            let got = curve.evaluate(t);
            assert!((got - t).abs() < 1e-3, "t={t} got {got}");
            assert!((0.0..=1.0).contains(&got), "t={t} got {got}");
        }
    }

    #[test]
    fn bezier_evaluate_monotonic_for_identity_curve() {
        let curve = Bezier {
            x1: 20.0,
            y1: 20.0,
            x2: 100.0,
            y2: 100.0,
        };
        let values: Vec<f32> = [0.1f32, 0.3, 0.5, 0.7, 0.9]
            .iter()
            .map(|&t| curve.evaluate(t))
            .collect();
        for pair in values.windows(2) {
            assert!(pair[0] < pair[1], "values not increasing: {values:?}");
        }
    }

    #[test]
    fn bezier_for_channel_reads_4_byte_curve_at_channel_offset() {
        let mut blob = [0u8; 64];
        blob[0] = 10;
        blob[1] = 20;
        blob[2] = 30;
        blob[3] = 40;
        blob[12] = 50;
        blob[13] = 60;
        blob[14] = 70;
        blob[15] = 80;
        assert_eq!(
            Bezier::for_channel(&blob, 0),
            Bezier {
                x1: 10.0,
                y1: 20.0,
                x2: 30.0,
                y2: 40.0
            }
        );
        assert_eq!(
            Bezier::for_channel(&blob, 3),
            Bezier {
                x1: 50.0,
                y1: 60.0,
                x2: 70.0,
                y2: 80.0
            }
        );
    }

    // ---- motion_duration_seconds -------------------------------------------

    #[test]
    fn motion_duration_seconds_empty_is_zero() {
        assert_eq!(motion_duration_seconds(&motion_with(&[], &[])), 0.0);
    }

    #[test]
    fn motion_duration_seconds_uses_max_bone_or_morph_frame() {
        // 30 fps: bone frame 30 alone is one second.
        assert_eq!(motion_duration_seconds(&motion_with(&[30], &[])), 1.0);
        // Morph-only motion counts too.
        assert_eq!(motion_duration_seconds(&motion_with(&[], &[90])), 3.0);
        // Max across both channels, not last-in-file and not the sum.
        assert_eq!(
            motion_duration_seconds(&motion_with(&[30, 90], &[300])),
            10.0
        );
        assert_eq!(motion_duration_seconds(&motion_with(&[90, 30], &[])), 3.0);
        assert_eq!(motion_duration_seconds(&motion_with(&[0], &[])), 0.0);
    }
}
#[cfg(test)]
mod tdd_b2_clamp_tests {
    use super::clamp_finite;

    #[test]
    fn nan_and_infinite_weights_sanitize_to_zero() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let got = clamp_finite(bad, 0.0, 1.0);
            assert_eq!(got, 0.0, "wire weight {bad} must sanitize to 0.0");
            assert!(
                got.is_finite(),
                "sanitized weight must be finite, got {got}"
            );
        }
    }

    #[test]
    fn finite_weights_clamp_normally() {
        assert_eq!(clamp_finite(0.5, 0.0, 1.0), 0.5);
        assert_eq!(clamp_finite(0.0, 0.0, 1.0), 0.0);
        assert_eq!(clamp_finite(1.0, 0.0, 1.0), 1.0);
        assert_eq!(clamp_finite(2.5, 0.0, 1.0), 1.0);
        assert_eq!(clamp_finite(-2.5, 0.0, 1.0), 0.0);
    }
}

#[cfg(test)]
mod tdd_tracka_a19b_tests {
    use super::tests::common::*;
    use super::*;

    unsafe extern "C" fn reg(_ctx: *mut c_void, _w: u32, _h: u32) -> u32 {
        1
    }

    unsafe extern "C" fn rel(_ctx: *mut c_void, _id: u32) {}

    fn build_minimal_pmx(morphs: &[(&str, &str)]) -> Vec<u8> {
        let enc = ENC_UTF8;
        let mut buf = base_header(enc, 0);
        w_names(&mut buf, enc);
        w_u32(&mut buf, 3);
        for [x, y, z] in [[-1.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 2.0, 0.0]] {
            w_f32(&mut buf, x);
            w_f32(&mut buf, y);
            w_f32(&mut buf, z);
            w_f32(&mut buf, 0.0);
            w_f32(&mut buf, 1.0);
            w_f32(&mut buf, 0.0);
            w_f32(&mut buf, 0.0);
            w_f32(&mut buf, 0.0);
            w_u8(&mut buf, 0);
            w_index_signed(&mut buf, 2, 0);
            w_f32(&mut buf, 1.0);
        }
        w_u32(&mut buf, 3);
        for i in [0_u32, 1, 2] {
            w_index_unsigned(&mut buf, 2, i);
        }
        w_u32(&mut buf, 0);
        w_u32(&mut buf, 1);
        w_str(&mut buf, enc, "body");
        w_str(&mut buf, enc, "body");
        for v in [0.8_f32, 0.8, 0.8, 1.0, 0.0, 0.0, 0.0, 0.0, 0.2, 0.2, 0.2] {
            w_f32(&mut buf, v);
        }
        w_u8(&mut buf, 0x10);
        for v in [0.0_f32, 0.0, 0.0, 1.0, 1.0] {
            w_f32(&mut buf, v);
        }
        w_index_signed(&mut buf, 1, -1);
        w_index_signed(&mut buf, 1, -1);
        w_u8(&mut buf, 0);
        w_u8(&mut buf, 0);
        w_index_signed(&mut buf, 1, -1);
        w_str(&mut buf, enc, "");
        w_u32(&mut buf, 3);
        w_u32(&mut buf, 1);
        w_str(&mut buf, enc, "センター");
        w_str(&mut buf, enc, "center");
        for v in [0.0_f32, 0.0, 0.0] {
            w_f32(&mut buf, v);
        }
        w_index_signed(&mut buf, 2, -1);
        w_i32(&mut buf, 0);
        w_u16(&mut buf, 0x0002u16 | 0x0010u16);
        for v in [0.0_f32, -1.0, 0.0] {
            w_f32(&mut buf, v);
        }
        w_u32(&mut buf, morphs.len() as u32);
        for (name, global) in morphs {
            w_str(&mut buf, enc, name);
            w_str(&mut buf, enc, global);
            w_u8(&mut buf, 4);
            w_u8(&mut buf, anima_mmd::morph_types::VERTEX);
            w_u32(&mut buf, 1);
            w_index_unsigned(&mut buf, 2, 0);
            for v in [0.5_f32, 0.0, 0.0] {
                w_f32(&mut buf, v);
            }
        }
        w_u32(&mut buf, 0);
        w_u32(&mut buf, 0);
        w_u32(&mut buf, 0);
        buf
    }

    fn load_model(
        dir: &std::path::Path,
        morphs: &[(&str, &str)],
    ) -> (MmdNativeRenderer, airi_render_handle) {
        let path = dir.join("a19b.pmx");
        std::fs::write(&path, build_minimal_pmx(morphs)).expect("write pmx");
        let mut renderer =
            MmdNativeRenderer::create(TextureRegistry::new(reg, rel, std::ptr::null_mut()));
        let (handle, _) = renderer
            .load(path.to_str().expect("utf8"))
            .expect("load pmx");
        (renderer, handle)
    }

    #[test]
    fn a19b_mmd_motion_and_vfx_cues_record_metadata_without_mutating_facial_morphs() {
        let dir = tempfile::tempdir().expect("dir");
        let (mut renderer, handle) = load_model(
            dir.path(),
            &[("あ", "a"), ("笑い", "smile"), ("困る", "sad")],
        );

        // Start with an active happy facial emotion.
        let s1 = CueStamp { seq: 1, ts_ms: 100 };
        renderer
            .set_emotion(handle, "happy", "emotion", 1.0, s1)
            .expect("happy emotion");
        for _ in 0..60 {
            renderer.render(handle, 1.0 / 60.0).expect("render");
        }
        let smile_before = renderer.model(handle).unwrap().weights[slot_index(MorphSlot::Smile)];
        assert!(
            smile_before > 0.7,
            "expected active smile, got {smile_before}"
        );

        // Non-expression motion cue must succeed without bailing AND leave facial morphs intact.
        let s2 = CueStamp { seq: 2, ts_ms: 200 };
        renderer
            .set_emotion(handle, "wave_hand", "motion", 0.75, s2)
            .expect("motion cue with non-expression tag must succeed");
        for _ in 0..30 {
            renderer.render(handle, 1.0 / 60.0).expect("render");
        }
        assert_eq!(
            renderer.emotion(handle).expect("readback"),
            ("wave_hand".into(), "motion".into(), 0.75, s2)
        );
        assert!(
            (renderer.model(handle).unwrap().weights[slot_index(MorphSlot::Smile)] - smile_before)
                .abs()
                < 1e-4,
            "motion cue must not alter facial expression morph weights"
        );

        // VFX cue even with an expression-matching tag ("sad") must NOT switch facial morphs.
        let s3 = CueStamp { seq: 3, ts_ms: 300 };
        renderer
            .set_emotion(handle, "sad", "vfx", 1.5, s3)
            .expect("vfx cue must succeed");
        for _ in 0..30 {
            renderer.render(handle, 1.0 / 60.0).expect("render");
        }
        assert_eq!(
            renderer.emotion(handle).expect("readback"),
            ("sad".into(), "vfx".into(), 1.0, s3)
        );
        assert!(
            (renderer.model(handle).unwrap().weights[slot_index(MorphSlot::Smile)] - smile_before)
                .abs()
                < 1e-4,
            "vfx cue must not clear smile morph"
        );
        assert_eq!(
            renderer.model(handle).unwrap().weights[slot_index(MorphSlot::Sad)],
            0.0,
            "vfx cue must not drive sad morph"
        );

        // Legacy empty kind still drives facial expression morphs.
        let s4 = CueStamp { seq: 4, ts_ms: 400 };
        renderer
            .set_emotion(handle, "sad", "", 1.0, s4)
            .expect("legacy empty kind");
        for _ in 0..60 {
            renderer.render(handle, 1.0 / 60.0).expect("render");
        }
        assert!(
            renderer.model(handle).unwrap().weights[slot_index(MorphSlot::Sad)] > 0.7,
            "legacy empty kind should drive sad morph"
        );
    }

    #[test]
    fn a19b_mmd_vowelless_set_lip_sync_records_clamped_level_without_error() {
        let dir = tempfile::tempdir().expect("dir");
        let (mut renderer, handle) = load_model(dir.path(), &[("あ", "a"), ("笑い", "smile")]);

        // Replace the model's mixer with a vowel-less document mixer (no あ/い/う/え/お).
        let vowelless_path = dir.path().join("vowelless.pmx");
        std::fs::write(&vowelless_path, build_minimal_pmx(&[("笑い", "smile")]))
            .expect("write vowelless pmx");
        let vowelless_doc =
            anima_mmd::MmdModel::from_path(&vowelless_path).expect("parse vowelless pmx");
        renderer.model_mut(handle).unwrap().mixer = MorphMixer::resolve(&vowelless_doc);
        assert!(renderer.resolved_vowels(handle).is_empty());

        // Must record clamped lip-sync sink and return Ok(()) without mutating VowelA morph.
        renderer
            .set_lip_sync(handle, 0.6)
            .expect("vowelless set_lip_sync must not error-spam");
        assert!((renderer.lip_sync(handle).expect("readback") - 0.6).abs() < 1e-6);
        assert_eq!(
            renderer.model(handle).unwrap().weights[slot_index(MorphSlot::VowelA)],
            0.0
        );

        renderer
            .set_lip_sync(handle, 3.0)
            .expect("clamped high weight");
        assert!((renderer.lip_sync(handle).expect("readback") - 1.0).abs() < 1e-6);

        renderer
            .set_lip_sync(handle, f32::NAN)
            .expect("non-finite weight sanitizes to 0");
        assert_eq!(renderer.lip_sync(handle).expect("readback"), 0.0);
    }
}
