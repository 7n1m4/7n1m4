// SPDX-License-Identifier: MIT

//! glTF 2.0 GLB `VRMC_vrm_animation` 1.0 body clips and deterministic authoring.
//!
//! Humanoid node channels are retargeted to bone names. Hips positions anchor
//! the whole clip to the model's initial hips; expression/blend-shape channels
//! never enter a body pose, leaving live face owners untouched.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::motion_mixer::{
    lerp_position, normalized_quat, shortest_path_slerp, MotionClip, MotionPose,
};

/// Sampled humanoid body rotations and anchored positions.
pub type VrmaPoseSample = MotionPose;

#[derive(Debug, Clone, Copy)]
enum Interpolation {
    Linear,
    Step,
}

#[derive(Debug)]
struct Track<const N: usize> {
    bone: String,
    times: Arc<[f32]>,
    values: Vec<[f32; N]>,
    interpolation: Interpolation,
}

impl<const N: usize> Track<N> {
    fn interval(&self, time: f32) -> (usize, usize, f32) {
        let upper = self.times.partition_point(|key| *key <= time);
        if upper == 0 {
            return (0, 0, 0.0);
        }
        let lower = upper - 1;
        if upper == self.times.len() || matches!(self.interpolation, Interpolation::Step) {
            return (lower, lower, 0.0);
        }
        let weight =
            ((time - self.times[lower]) / (self.times[upper] - self.times[lower])).clamp(0.0, 1.0);
        (lower, upper, weight)
    }
}

/// Decoded first-animation body clip, independent of renderer node indices.
#[derive(Debug)]
pub struct VrmaClip {
    name: String,
    duration: f32,
    default_loop: bool,
    rotations: Vec<Track<4>>,
    translations: Vec<Track<3>>,
}

impl VrmaClip {
    /// Decode a GLB `.vrma` and anchor its animated hips to the supplied model.
    ///
    /// Only embedded float32 SCALAR/VEC3/VEC4 accessors with LINEAR/STEP
    /// interpolation are accepted. Bounds, stride, key times, and the extension
    /// version are validated before data is sampled.
    pub fn from_glb(bytes: &[u8], model_initial_hip_pos: [f32; 3]) -> Result<Self> {
        ensure!(
            model_initial_hip_pos.iter().all(|value| value.is_finite()),
            "model hips must be finite"
        );
        let (document, binary) = decode_glb(bytes)?;
        ensure!(
            document["asset"]["version"].as_str() == Some("2.0"),
            "VRMA requires glTF 2.0"
        );
        let extension = &document["extensions"]["VRMC_vrm_animation"];
        ensure!(
            extension["specVersion"].as_str() == Some("1.0"),
            "VRMC_vrm_animation specVersion must be 1.0"
        );
        let nodes = array(&document["nodes"], "nodes")?;
        let human_bones = extension["humanoid"]["humanBones"]
            .as_object()
            .context("VRMA humanoid.humanBones is missing")?;
        let mut bones_by_node = BTreeMap::new();
        for (bone, mapping) in human_bones {
            let node = index(&mapping["node"], "humanoid bone node")?;
            ensure!(node < nodes.len(), "humanoid bone node is out of bounds");
            ensure!(!bone.is_empty(), "humanoid bone name is empty");
            ensure!(
                bones_by_node.insert(node, bone.clone()).is_none(),
                "multiple humanoid bones target the same node"
            );
        }
        let mut expression_nodes = BTreeSet::new();
        collect_expression_nodes(
            &extension["expressions"],
            nodes.len(),
            &mut expression_nodes,
        )?;
        for (index, node) in nodes.iter().enumerate() {
            if let Some(name) = node["name"].as_str() {
                let name = name.to_ascii_lowercase();
                if name.contains("blendshape") || name.contains("expressions") {
                    expression_nodes.insert(index);
                }
            }
        }
        let buffers = array(&document["buffers"], "buffers")?;
        ensure!(
            buffers.len() == 1 && buffers[0].get("uri").is_none(),
            "VRMA requires one embedded BIN buffer"
        );
        let buffer_length = index(&buffers[0]["byteLength"], "buffer byteLength")?;
        ensure!(
            buffer_length <= binary.len() && binary.len() - buffer_length <= 3,
            "BIN buffer length does not match its declaration"
        );
        let binary = &binary[..buffer_length];
        let animation = array(&document["animations"], "animations")?
            .first()
            .context("VRMA has no animation")?;
        let samplers = array(&animation["samplers"], "animation samplers")?;
        let channels = array(&animation["channels"], "animation channels")?;
        let mut clip = Self {
            name: animation["name"].as_str().unwrap_or_default().to_owned(),
            duration: 0.0,
            default_loop: animation["extras"]["loop"].as_bool().unwrap_or(false),
            rotations: Vec::new(),
            translations: Vec::new(),
        };
        let mut times_by_accessor: BTreeMap<usize, Arc<[f32]>> = BTreeMap::new();
        let mut seen_channels = BTreeSet::new();
        for channel in channels {
            let target = &channel["target"];
            let node = index(&target["node"], "animation target node")?;
            ensure!(node < nodes.len(), "animation target node is out of bounds");
            if expression_nodes.contains(&node) {
                continue;
            }
            let Some(bone) = bones_by_node.get(&node) else {
                continue;
            };
            let path = target["path"]
                .as_str()
                .context("animation target path is missing")?;
            match path {
                "rotation" | "translation" => {}
                // Morph weights have separate live owners. Scale is not part of
                // the humanoid rotation/position pose contract.
                "weights" | "scale" => continue,
                _ => bail!("invalid animation target path: {path}"),
            }
            ensure!(
                seen_channels.insert((node, path)),
                "duplicate humanoid animation channel"
            );
            let sampler_index = index(&channel["sampler"], "channel sampler")?;
            let sampler = samplers
                .get(sampler_index)
                .context("channel sampler is out of bounds")?;
            let interpolation = match sampler["interpolation"].as_str().unwrap_or("LINEAR") {
                "LINEAR" => Interpolation::Linear,
                "STEP" => Interpolation::Step,
                other => bail!("unsupported VRMA interpolation: {other}"),
            };
            let input = index(&sampler["input"], "sampler input")?;
            let times = if let Some(times) = times_by_accessor.get(&input) {
                Arc::clone(times)
            } else {
                let values = read_accessor::<1>(&document, binary, input, "SCALAR")?;
                let times: Arc<[f32]> = values.into_iter().map(|value| value[0]).collect();
                ensure!(
                    times[0] >= 0.0 && times.windows(2).all(|pair| pair[0] < pair[1]),
                    "animation times must be nonnegative and strictly increasing"
                );
                times_by_accessor.insert(input, Arc::clone(&times));
                times
            };
            clip.duration = clip.duration.max(times[times.len() - 1]);
            let output = index(&sampler["output"], "sampler output")?;
            if path == "rotation" {
                let mut values = read_accessor::<4>(&document, binary, output, "VEC4")?;
                ensure!(
                    values.len() == times.len(),
                    "rotation key count differs from input times"
                );
                for value in &mut values {
                    *value = normalized_quat(*value);
                }
                clip.rotations.push(Track {
                    bone: bone.clone(),
                    times,
                    values,
                    interpolation,
                });
            } else {
                let values = read_accessor::<3>(&document, binary, output, "VEC3")?;
                ensure!(
                    values.len() == times.len(),
                    "position key count differs from input times"
                );
                clip.translations.push(Track {
                    bone: bone.clone(),
                    times,
                    values,
                    interpolation,
                });
            }
        }
        if let Some(hips) = clip.translations.iter().find(|track| track.bone == "hips") {
            let delta: [f64; 3] = std::array::from_fn(|axis| {
                f64::from(hips.values[0][axis]) - f64::from(model_initial_hip_pos[axis])
            });
            for track in &mut clip.translations {
                for position in &mut track.values {
                    for axis in 0..3 {
                        position[axis] = (f64::from(position[axis]) - delta[axis]) as f32;
                    }
                    ensure!(
                        position.iter().all(|value| value.is_finite()),
                        "anchored position is outside float32 range"
                    );
                }
            }
        }
        Ok(clip)
    }

    /// Animation name declared in the first glTF animation.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Duration of the extracted body tracks (expression tracks do not extend it).
    pub fn duration_secs(&self) -> f32 {
        self.duration
    }

    /// Optional authoring loop intent stored in animation extras.
    pub fn default_loop(&self) -> bool {
        self.default_loop
    }

    pub(crate) fn lowercase_bone_names(&mut self) {
        for track in &mut self.rotations {
            track.bone.make_ascii_lowercase();
        }
        for track in &mut self.translations {
            track.bone.make_ascii_lowercase();
        }
    }

    /// Sample normalized shortest-path rotations and anchored positions.
    ///
    /// Negative/NaN time samples the start; positive infinity clamps to the end.
    /// Finite looping time wraps only when duration is nonzero.
    pub fn sample(&self, time_secs: f32, looping: bool) -> VrmaPoseSample {
        let time = if time_secs.is_nan() || time_secs <= 0.0 || self.duration == 0.0 {
            0.0
        } else if time_secs.is_infinite() {
            self.duration
        } else if looping {
            time_secs.rem_euclid(self.duration)
        } else {
            time_secs.min(self.duration)
        };
        let mut pose = MotionPose::default();
        for track in &self.rotations {
            let (a, b, weight) = track.interval(time);
            let rotation = if a == b {
                track.values[a]
            } else {
                shortest_path_slerp(track.values[a], track.values[b], weight)
            };
            pose.rotations.insert(track.bone.clone(), rotation);
        }
        for track in &self.translations {
            let (a, b, weight) = track.interval(time);
            let position = if a == b {
                track.values[a]
            } else {
                lerp_position(track.values[a], track.values[b], weight)
            };
            if track.bone == "hips" {
                pose.hips_translation = Some(position);
            }
            pose.translations.insert(track.bone.clone(), position);
        }
        pose
    }
}

impl MotionClip for VrmaClip {
    fn duration_secs(&self) -> f32 {
        self.duration_secs()
    }

    fn sample(&self, time_secs: f32, looping: bool) -> MotionPose {
        self.sample(time_secs, looping)
    }

    fn default_loop(&self) -> bool {
        self.default_loop()
    }
}

fn array<'a>(value: &'a Value, name: &str) -> Result<&'a [Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .with_context(|| format!("{name} must be an array"))
}

fn index(value: &Value, name: &str) -> Result<usize> {
    value
        .as_u64()
        .and_then(|value| usize::try_from(value).ok())
        .with_context(|| format!("{name} must be a nonnegative integer"))
}

fn optional_offset(value: &Value, name: &str) -> Result<usize> {
    if value.is_null() {
        Ok(0)
    } else {
        index(value, name)
    }
}

fn decode_glb(bytes: &[u8]) -> Result<(Value, &[u8])> {
    ensure!(
        bytes.len() >= 12 && &bytes[..4] == b"glTF",
        "invalid GLB magic/header"
    );
    let word = |offset: usize| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    ensure!(word(4) == 2, "GLB version must be 2");
    ensure!(
        usize::try_from(word(8)).ok() == Some(bytes.len()),
        "GLB declared length does not match input"
    );
    let mut offset = 12;
    let mut json_chunk = None;
    let mut binary_chunk = None;
    while offset < bytes.len() {
        ensure!(bytes.len() - offset >= 8, "truncated GLB chunk header");
        let length = word(offset) as usize;
        ensure!(
            length.is_multiple_of(4),
            "GLB chunk length is not four-byte aligned"
        );
        let kind = &bytes[offset + 4..offset + 8];
        let start = offset + 8;
        let end = start
            .checked_add(length)
            .context("GLB chunk length overflow")?;
        let chunk = bytes.get(start..end).context("truncated GLB chunk")?;
        if offset == 12 {
            ensure!(kind == b"JSON", "first GLB chunk must be JSON");
        }
        match kind {
            b"JSON" => {
                ensure!(
                    json_chunk.replace(chunk).is_none(),
                    "duplicate GLB JSON chunk"
                );
            }
            b"BIN\0" => {
                ensure!(
                    binary_chunk.replace(chunk).is_none(),
                    "duplicate GLB BIN chunk"
                );
            }
            _ => {}
        }
        offset = end;
    }
    let document = serde_json::from_slice(json_chunk.context("GLB JSON chunk is missing")?)
        .context("invalid GLB JSON")?;
    Ok((document, binary_chunk.context("GLB BIN chunk is missing")?))
}

fn collect_expression_nodes(
    value: &Value,
    node_count: usize,
    nodes: &mut BTreeSet<usize>,
) -> Result<()> {
    if let Some(object) = value.as_object() {
        if let Some(node) = object.get("node") {
            let node = index(node, "expression node")?;
            ensure!(node < node_count, "expression node is out of bounds");
            nodes.insert(node);
        }
        for child in object.values() {
            collect_expression_nodes(child, node_count, nodes)?;
        }
    }
    Ok(())
}

fn read_accessor<const N: usize>(
    document: &Value,
    binary: &[u8],
    accessor_index: usize,
    kind: &str,
) -> Result<Vec<[f32; N]>> {
    let accessors = array(&document["accessors"], "accessors")?;
    let accessor = accessors
        .get(accessor_index)
        .context("animation accessor is out of bounds")?;
    ensure!(
        accessor["componentType"].as_u64() == Some(5126),
        "animation accessor must use float32"
    );
    ensure!(
        accessor["type"].as_str() == Some(kind),
        "animation accessor must be {kind}"
    );
    ensure!(
        accessor.get("sparse").is_none() && !accessor["normalized"].as_bool().unwrap_or(false),
        "sparse/normalized animation accessors are unsupported"
    );
    let count = index(&accessor["count"], "accessor count")?;
    ensure!(count > 0, "animation accessor is empty");
    let view_index = index(&accessor["bufferView"], "accessor bufferView")?;
    let views = array(&document["bufferViews"], "bufferViews")?;
    let view = views
        .get(view_index)
        .context("accessor bufferView is out of bounds")?;
    ensure!(
        view["buffer"].as_u64() == Some(0),
        "animation bufferView must use the embedded BIN buffer"
    );
    let view_offset = optional_offset(&view["byteOffset"], "bufferView byteOffset")?;
    let view_length = index(&view["byteLength"], "bufferView byteLength")?;
    let view_end = view_offset
        .checked_add(view_length)
        .context("bufferView length overflow")?;
    let view_bytes = binary
        .get(view_offset..view_end)
        .context("bufferView exceeds BIN buffer")?;
    let offset = optional_offset(&accessor["byteOffset"], "accessor byteOffset")?;
    let width = N * 4;
    let stride = match view.get("byteStride") {
        Some(stride) => {
            let stride = index(stride, "bufferView byteStride")?;
            ensure!((4..=252).contains(&stride), "invalid accessor stride");
            stride
        }
        None => width,
    };
    ensure!(
        view_offset.is_multiple_of(4)
            && offset.is_multiple_of(4)
            && stride.is_multiple_of(4)
            && stride >= width,
        "misaligned/undersized float accessor stride"
    );
    let required = (count - 1)
        .checked_mul(stride)
        .and_then(|length| length.checked_add(width))
        .and_then(|length| length.checked_add(offset))
        .context("accessor length overflow")?;
    ensure!(required <= view_bytes.len(), "accessor exceeds bufferView");
    let mut result = Vec::with_capacity(count);
    for item in 0..count {
        let start = offset + item * stride;
        let value = std::array::from_fn(|component| {
            let start = start + component * 4;
            f32::from_le_bytes(view_bytes[start..start + 4].try_into().unwrap())
        });
        ensure!(
            value.iter().all(|value| value.is_finite()),
            "animation accessor contains nonfinite floats"
        );
        result.push(value);
    }
    Ok(result)
}

/// Fork-compatible VRMA authoring document; Euler rotations are in degrees.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VrmaAnimation {
    /// Animation display name.
    pub name: String,
    /// Finite, nonnegative duration; shorter tracks hold their final key.
    pub duration: f32,
    /// Default loop intent retained in glTF animation extras.
    #[serde(rename = "loop", default)]
    pub loop_clip: bool,
    /// Humanoid bone name to Euler keyframes.
    #[serde(default)]
    pub tracks: BTreeMap<String, Vec<VrmaRotationKey>>,
    /// Optional hips position keyframes.
    #[serde(default)]
    pub hips: Vec<VrmaPositionKey>,
    /// Optional VRM expression keys, emitted but excluded from body playback.
    #[serde(default)]
    pub expressions: BTreeMap<String, Vec<VrmaExpressionKey>>,
}

/// Euler rotation key in the authoring schema.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct VrmaRotationKey {
    /// Key time in seconds.
    pub t: f32,
    /// XYZ Euler angles in degrees (glTF/Three XYZ order).
    pub r: [f32; 3],
}

/// Hips translation key in the authoring schema.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct VrmaPositionKey {
    /// Key time in seconds.
    pub t: f32,
    /// Hips position.
    pub p: [f32; 3],
}

/// Expression preset/custom key in the authoring schema.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct VrmaExpressionKey {
    /// Key time in seconds.
    pub t: f32,
    /// Expression weight, clamped to `0..=1` when emitted.
    pub w: f32,
}

#[derive(Default)]
struct GlbBuilder {
    binary: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    samplers: Vec<Value>,
    channels: Vec<Value>,
}

impl GlbBuilder {
    fn accessor<const N: usize>(&mut self, values: &[[f32; N]], kind: &str) -> usize {
        let offset = self.binary.len();
        for value in values {
            for component in value {
                self.binary.extend_from_slice(&component.to_le_bytes());
            }
        }
        let view = self.views.len();
        self.views.push(
            json!({"buffer": 0, "byteOffset": offset, "byteLength": self.binary.len() - offset}),
        );
        let mut accessor =
            json!({"bufferView": view, "componentType": 5126, "count": values.len(), "type": kind});
        if N == 1 {
            accessor["min"] = json!([values[0][0]]);
            accessor["max"] = json!([values[values.len() - 1][0]]);
        }
        let index = self.accessors.len();
        self.accessors.push(accessor);
        index
    }

    fn channel<const N: usize>(
        &mut self,
        node: usize,
        path: &str,
        times: &[f32],
        values: &[[f32; N]],
        kind: &str,
    ) {
        let input = self.accessor(
            &times.iter().map(|time| [*time]).collect::<Vec<_>>(),
            "SCALAR",
        );
        let output = self.accessor(values, kind);
        let sampler = self.samplers.len();
        self.samplers
            .push(json!({"input": input, "output": output, "interpolation": "LINEAR"}));
        self.channels
            .push(json!({"sampler": sampler, "target": {"node": node, "path": path}}));
    }
}

fn authoring_track<const N: usize>(
    keys: impl Iterator<Item = (f32, [f32; N])>,
    duration: f32,
) -> Result<(Vec<f32>, Vec<[f32; N]>)> {
    let mut times = Vec::new();
    let mut values = Vec::new();
    for (time, value) in keys {
        ensure!(
            time.is_finite() && time >= 0.0 && time <= duration,
            "authoring key time is outside the clip"
        );
        ensure!(
            times.last().is_none_or(|previous| *previous < time),
            "authoring key times must increase strictly"
        );
        ensure!(
            value.iter().all(|component| component.is_finite()),
            "authoring key contains nonfinite values"
        );
        times.push(time);
        values.push(value);
    }
    ensure!(!times.is_empty(), "authoring track has no keys");
    if times[0] > 0.0 {
        times.insert(0, 0.0);
        values.insert(0, values[0]);
    }
    if times[times.len() - 1] < duration {
        times.push(duration);
        values.push(values[values.len() - 1]);
    }
    Ok((times, values))
}

fn euler_degrees_quat(angles: [f32; 3]) -> [f32; 4] {
    let [x, y, z] = angles.map(|angle| f64::from(angle).to_radians() * 0.5);
    let (sx, cx) = x.sin_cos();
    let (sy, cy) = y.sin_cos();
    let (sz, cz) = z.sin_cos();
    normalized_quat([
        (sx * cy * cz + cx * sy * sz) as f32,
        (cx * sy * cz - sx * cy * sz) as f32,
        (cx * cy * sz + sx * sy * cz) as f32,
        (cx * cy * cz - sx * sy * sz) as f32,
    ])
}

/// Build a deterministic, embedded-buffer glTF 2.0 `.vrma` GLB in memory.
///
/// Uses the fork's `{name,duration,loop,tracks,hips,expressions}` schema. Body
/// rotations are emitted as quaternions; expression weights use dedicated node
/// translations `[clamp(w,0,1),0,0]` and the VRMA expression node extension.
/// No runtime assets or external dependencies are needed.
pub fn build_test_vrma_glb(animation: &VrmaAnimation) -> Result<Vec<u8>> {
    ensure!(
        animation.duration.is_finite() && animation.duration >= 0.0,
        "authoring duration must be finite and nonnegative"
    );
    let mut bone_names: BTreeSet<&str> = animation.tracks.keys().map(String::as_str).collect();
    bone_names.insert("hips");
    let mut nodes = Vec::new();
    let mut human_bones = Map::new();
    let mut bone_nodes = BTreeMap::new();
    for bone in bone_names {
        ensure!(!bone.is_empty(), "authoring bone name is empty");
        let node = nodes.len();
        nodes.push(json!({"name": bone}));
        human_bones.insert(bone.to_owned(), json!({"node": node}));
        bone_nodes.insert(bone, node);
    }
    let mut builder = GlbBuilder::default();
    for (bone, keys) in &animation.tracks {
        ensure!(
            keys.iter().flat_map(|key| key.r).all(f32::is_finite),
            "authoring Euler angles must be finite"
        );
        let (times, values) = authoring_track(
            keys.iter().map(|key| (key.t, euler_degrees_quat(key.r))),
            animation.duration,
        )?;
        builder.channel(
            bone_nodes[bone.as_str()],
            "rotation",
            &times,
            &values,
            "VEC4",
        );
    }
    if !animation.hips.is_empty() {
        let (times, values) = authoring_track(
            animation.hips.iter().map(|key| (key.t, key.p)),
            animation.duration,
        )?;
        builder.channel(bone_nodes["hips"], "translation", &times, &values, "VEC3");
    }
    let mut presets = Map::new();
    let mut custom = Map::new();
    for (expression, keys) in &animation.expressions {
        ensure!(
            !expression.is_empty() && keys.iter().all(|key| key.w.is_finite()),
            "authoring expression name/weight is invalid"
        );
        let node = nodes.len();
        nodes.push(json!({"name": format!("expressions.{expression}")}));
        let (times, values) = authoring_track(
            keys.iter()
                .map(|key| (key.t, [key.w.clamp(0.0, 1.0), 0.0, 0.0])),
            animation.duration,
        )?;
        builder.channel(node, "translation", &times, &values, "VEC3");
        let target = if matches!(
            expression.as_str(),
            "happy"
                | "angry"
                | "sad"
                | "relaxed"
                | "surprised"
                | "aa"
                | "ih"
                | "ou"
                | "ee"
                | "oh"
                | "blink"
                | "blinkLeft"
                | "blinkRight"
                | "lookUp"
                | "lookDown"
                | "lookLeft"
                | "lookRight"
                | "neutral"
        ) {
            &mut presets
        } else {
            &mut custom
        };
        target.insert(expression.clone(), json!({"node": node}));
    }
    ensure!(
        !builder.channels.is_empty(),
        "authoring animation has no tracks"
    );
    let document = json!({
        "asset": {"version": "2.0"},
        "extensionsUsed": ["VRMC_vrm_animation"],
        "extensions": {"VRMC_vrm_animation": {
            "specVersion": "1.0",
            "humanoid": {"humanBones": human_bones},
            "expressions": {"preset": presets, "custom": custom}
        }},
        "nodes": nodes,
        "scenes": [{"nodes": (0..nodes.len()).collect::<Vec<_>>()}],
        "scene": 0,
        "buffers": [{"byteLength": builder.binary.len()}],
        "bufferViews": builder.views,
        "accessors": builder.accessors,
        "animations": [{"name": animation.name, "extras": {"loop": animation.loop_clip}, "samplers": builder.samplers, "channels": builder.channels}]
    });
    let mut json_bytes = serde_json::to_vec(&document)?;
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let length = 28_usize
        .checked_add(json_bytes.len())
        .and_then(|size| size.checked_add(builder.binary.len()))
        .context("authored GLB length overflow")?;
    let length = u32::try_from(length).map_err(|_| anyhow!("authored GLB exceeds 4 GiB"))?;
    let mut glb = Vec::with_capacity(length as usize);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2_u32.to_le_bytes());
    glb.extend_from_slice(&length.to_le_bytes());
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json_bytes);
    glb.extend_from_slice(&(builder.binary.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&builder.binary);
    Ok(glb)
}
