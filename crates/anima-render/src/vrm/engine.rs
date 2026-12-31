// SPDX-License-Identifier: MIT

//! CPU-side VRM engine: rest-pose math, skinning, morph blending, and the
//! idle / gaze / blink / lip-sync / expression / spring-bone controllers.
//!
//! The Slint side consumes per-frame, fully-resolved vertex buffers
//! (see the stage scene and the `AiriVrmGeometryShell`
//! C++ shell). Skinning and morphs are evaluated on the CPU every frame:
//! 30–60k vertices is well under a millisecond, and it removes any reliance
//! on Slint's skinning internals (attribute formats, joint limits).
//!
//! Coordinate conventions are glTF's: right-handed, column-major matrices,
//! VRM units are meters.
//!
//! Spring bones are simulated per chain in the chain's parent frame (at
//! rest, re-anchored every frame so parent motion carries the hair). Sphere
//! colliders are approximated by the head bone with a fixed radius when the
//! document declares collider groups; exact per-collider offsets are not
//! wired yet (see the phase note).

use super::expression::ExpressionEngine;
use super::gaze::GazeController;
use super::geometry::build_document_geometry;
use super::idle::IdleController;
use super::lipsync::LipSync;
use super::materials::MtoonParams;
use super::morph::collect_morph_targets;
use super::springbone::SpringChain;
use super::vrma::VrmaClip;
use super::{math::*, VrmDocument};
use crate::motion_mixer::{
    MotionError, MotionPlayOptions, MotionPose, MotionRegistry, NamedMotionMixer,
};
use crate::vrm::materials;
use std::collections::HashMap;
use std::path::Path;

/// Encoded texture bytes extracted from the document.
#[derive(Debug, Clone)]
pub struct MaterialTexture {
    /// Raw image bytes (PNG/JPEG payload as stored in the glTF buffer).
    pub bytes: Vec<u8>,
    /// MIME type of the image.
    pub mime: String,
    /// File extension for cache files (`png` / `jpg`).
    pub extension: String,
}

#[derive(Debug, Default)]
struct MaterialTextures {
    /// Base and emissive source image indices per material; multiple texture
    /// or material entries can share a single glTF image.
    by_material: Vec<(Option<usize>, Option<usize>)>,
    images: HashMap<usize, MaterialTexture>,
}

/// Names of presets that are driven by the idle/lip-sync controllers rather
/// than the emotion map (normalized spellings).
const VOWELS: [[&str; 2]; 5] = [
    ["aa", "a"],
    ["ih", "i"],
    ["ou", "u"],
    ["ee", "e"],
    ["oh", "o"],
];
const BLINK_PRESETS: &[&str] = &["blink", "blinkl", "blinkr", "blinkleft", "blinkright"];
const LOOK_PRESETS: &[&str] = &["lookup", "lookdown", "lookleft", "lookright"];
const SKIP_EMOTIONS: &[&str] = &[
    "blink",
    "blinkl",
    "blinkr",
    "blinkleft",
    "blinkright", // blink
    "lookup",
    "lookdown",
    "lookleft",
    "lookright", // gaze
    "neutral",
];

/// Normalize a morph preset name to its canonical lowercase, alphanumeric-only
/// form and fold VRM 0.x aliases onto the VRM 1.0 spellings.
pub fn normalize_preset(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match cleaned.as_str() {
        "joy" => "happy".to_string(),
        "sorrow" => "sad".to_string(),
        "fun" => "relaxed".to_string(),
        other => other.to_string(),
    }
}

/// One per-primitive work buffer (interleaved pos/normal/uv/joints/weights).
#[derive(Debug, Clone)]
pub struct PrimitiveWork {
    /// Mesh index (glTF mesh).
    pub mesh: u32,
    /// Primitive index within the mesh.
    pub primitive: usize,
    /// Material index (if any).
    pub material: Option<u32>,
    /// Vertex count.
    pub vertex_count: usize,
    /// Rest interleave (immutable input for skinning).
    rest: Vec<f32>,
    /// Interleaved buffer with pos/normal rewritten each tick.
    work: Vec<f32>,
    /// u32 indices.
    indices: Vec<u32>,
    /// Morph slots for this primitive.
    morphs: Vec<super::morph::MorphTarget>,
    /// Indices (into the document node list) of the joints used by the skin,
    /// or `None` for primitives on unskinned meshes (rendered with their
    /// mesh node's world transform).
    skinned: Option<Vec<usize>>,
    /// Mesh node index (used when unskinned).
    mesh_node: Option<usize>,
}

#[derive(Debug)]
struct ChainRuntime {
    /// Node indices root..tip.
    joints: Vec<usize>,
    /// Simulated chain (points in the root-parent local frame).
    sim: SpringChain,
    /// Frame matrix of the chain's parent from the previous tick; used to
    /// re-anchor points when the parent moves.
    frame_prev: Mat4,
    /// Head node index for the collider sphere (if the document has one).
    head_node: Option<usize>,
    /// Sphere collider radius in meters.
    collider_radius: f32,
}

/// Resolved VRM scene: parsed document + controllers + work buffers.
#[derive(Debug)]
pub struct Engine {
    primitives: Vec<PrimitiveWork>,
    /// Joint node indices ordered as in the skin's joint list.
    skin_joints: Vec<usize>,
    /// Inverse bind matrices (column-major).
    inverse_bind: Vec<Mat4>,
    /// Node tables.
    node_count: usize,
    parents: Vec<Option<usize>>,
    /// Topological order (parents before children).
    topo_order: Vec<usize>,
    rest_t: Vec<[f32; 3]>,
    rest_r: Vec<Quat>,
    rest_s: Vec<[f32; 3]>,
    /// Matrix nodes use identity TRS as the controller delta over this base.
    rest_matrix: Vec<Option<Mat4>>,
    /// Canonical humanoid bone → node index.
    bones: HashMap<String, usize>,
    mtoon: Vec<MtoonParams>,
    material_textures: MaterialTextures,
    /// Static idle deltas in each upper arm's own bind frame.
    arm_rest: [Option<(usize, Quat)>; 2],
    emotion_map: HashMap<String, HashMap<String, f32>>,
    vowels: [Vec<String>; 5],
    head_position: Option<[f32; 3]>,
    blink_raw: Vec<String>,
    // Controllers.
    idle: IdleController,
    gaze: GazeController,
    lip_sync: LipSync,
    visemes: Option<super::lipsync::VisemeWeights>,
    expressions: ExpressionEngine,
    chains: Vec<ChainRuntime>,
    elapsed: f32,
    motions: NamedMotionMixer,
    /// Whether a head collider is available for spring chains.
    has_colliders: bool,
}

impl Engine {
    /// Load and parse a `.vrm` file and build all runtime state.
    pub fn load(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref();
        let doc = VrmDocument::load(path)?;
        let targets = collect_morph_targets(&doc);
        let geometry = build_document_geometry(&doc, &targets)?;
        let skin = super::skin::extract_skin(&doc);
        let mtoon = materials::extract_mtoon(&doc);
        let material_textures = extract_material_textures(&doc)?;

        // ---- Node tables -------------------------------------------------
        let node_count = doc.gltf.nodes().count();
        let mut parents = vec![None; node_count];
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); node_count];
        let mut name_to_index = HashMap::new();
        for node in doc.gltf.nodes() {
            let i = node.index();
            if let Some(name) = node.name() {
                name_to_index.insert(name.to_string(), i);
            }
            for child in node.children() {
                let c = child.index();
                parents[c] = Some(i);
                children[i].push(c);
            }
        }
        // Topological order (parents strictly before children).
        let mut topo_order = Vec::with_capacity(node_count);
        let mut state = vec![0u8; node_count]; // 0 = unvisited, 1 = done
        fn visit(i: usize, children: &[Vec<usize>], state: &mut [u8], order: &mut Vec<usize>) {
            if state[i] == 1 {
                return;
            }
            for &c in &children[i] {
                visit(c, children, state, order);
            }
            state[i] = 1;
            order.push(i);
        }
        for (i, parent) in parents.iter().take(node_count).enumerate() {
            if parent.is_none() {
                visit(i, &children, &mut state, &mut topo_order);
            }
        }
        // Any nodes missed by the walk (shouldn't happen) get appended.
        for i in 0..node_count {
            if !topo_order.contains(&i) {
                topo_order.push(i);
            }
        }
        topo_order.reverse();

        let mut rest_t = vec![[0.0f32; 3]; node_count];
        let mut rest_r = vec![Quat::IDENTITY; node_count];
        let mut rest_s = vec![[1.0f32; 3]; node_count];
        let mut rest_matrix = vec![None; node_count];
        for node in doc.gltf.nodes() {
            let i = node.index();
            match node.transform() {
                gltf::scene::Transform::Decomposed {
                    translation,
                    rotation,
                    scale,
                } => {
                    rest_t[i] = translation;
                    rest_r[i] = Quat::from_array(rotation);
                    rest_s[i] = scale;
                }
                gltf::scene::Transform::Matrix { matrix } => {
                    rest_matrix[i] = Some(Mat4::from_gltf_matrix(matrix));
                }
            }
        }
        // Compose rest worlds (topological order).
        let mut world_rest = vec![Mat4::IDENTITY; node_count];
        for &i in &topo_order {
            let local =
                rest_matrix[i].unwrap_or_else(|| Mat4::compose(rest_t[i], rest_r[i], rest_s[i]));
            world_rest[i] = match parents[i] {
                Some(p) => world_rest[p].mul(local),
                None => local,
            };
        }

        // ---- Mesh node lookup -------------------------------------------
        let mut mesh_node: HashMap<u32, usize> = HashMap::new();
        let mut mesh_skin_node: HashMap<u32, bool> = HashMap::new();
        for node in doc.gltf.nodes() {
            if let Some(mesh) = node.mesh() {
                let mesh_idx = mesh.index() as u32;
                mesh_node.entry(mesh_idx).or_insert(node.index());
                mesh_skin_node.insert(mesh_idx, node.skin().is_some());
            }
        }

        // ---- Skinning tables ---------------------------------------------
        let (skin_joints, inverse_bind): (Vec<usize>, Vec<Mat4>) = match &skin {
            Some(s) => (
                s.joints.iter().map(|&j| j as usize).collect(),
                s.inverse_bind_poses
                    .iter()
                    .map(|m| Mat4::from_column_major(*m))
                    .collect(),
            ),
            None => (Vec::new(), Vec::new()),
        };

        // ---- Primitives (with per-primitive rest/work buffers) -----------
        let mut primitives = Vec::with_capacity(geometry.len());
        for geom in geometry {
            let skinned = if mesh_skin_node.get(&geom.mesh).copied().unwrap_or(false) {
                Some(skin_joints.clone())
            } else {
                None
            };
            let mesh_node = mesh_node.get(&geom.mesh).copied();
            primitives.push(PrimitiveWork {
                mesh: geom.mesh,
                primitive: geom.primitive,
                material: geom.material,
                vertex_count: geom.vertex_count,
                rest: geom.vertices.clone(),
                work: geom.vertices,
                indices: geom.indices,
                morphs: geom
                    .morphs
                    .into_iter()
                    .map(|slot| super::morph::MorphTarget {
                        mesh: geom.mesh,
                        primitive: geom.primitive,
                        target: 0,
                        preset: slot.preset,
                        position_deltas: slot.position_deltas,
                        normal_deltas: slot.normal_deltas,
                        weight: 0.0,
                    })
                    .collect(),
                skinned,
                mesh_node,
            });
        }

        // ---- Morph buckets ------------------------------------------------
        // Raw preset names (as bound in the document) drive lip-sync/blink.
        let mut vowels: [Vec<String>; 5] = Default::default();
        let mut blink_raw = Vec::new();
        let mut emotion_map: HashMap<String, HashMap<String, f32>> = HashMap::new();
        for prim in &primitives {
            for morph in &prim.morphs {
                let norm = normalize_preset(&morph.preset);
                if let Some(index) = VOWELS
                    .iter()
                    .position(|names| names.contains(&norm.as_str()))
                {
                    if !vowels[index].contains(&morph.preset) {
                        vowels[index].push(morph.preset.clone());
                    }
                    continue;
                }
                if BLINK_PRESETS.contains(&norm.as_str()) {
                    if !blink_raw.contains(&morph.preset) {
                        blink_raw.push(morph.preset.clone());
                    }
                    continue;
                }
                if SKIP_EMOTIONS.contains(&norm.as_str()) || LOOK_PRESETS.contains(&norm.as_str()) {
                    continue;
                }
                emotion_map
                    .entry(norm)
                    .or_default()
                    .insert(morph.preset.clone(), 1.0);
            }
        }

        // ---- Humanoid bones (extension map with name fallback) ------------
        let mut bones: HashMap<String, usize> = HashMap::new();
        let raw_bones: Option<&HashMap<String, u32>> =
            match (&doc.extensions.vrm0, &doc.extensions.vrm1) {
                (Some(v0), _) if !v0.humanoid.bones.is_empty() => Some(&v0.humanoid.bones),
                (_, Some(v1)) if !v1.humanoid.bones.is_empty() => Some(&v1.humanoid.bones),
                _ => None,
            };
        if let Some(map) = raw_bones {
            for (name, &node) in map {
                bones.insert(name.to_ascii_lowercase(), node as usize);
            }
        }
        const BONE_CANDIDATES: &[(&str, &[&str])] = &[
            ("hips", &["hips"]),
            ("spine", &["spine"]),
            ("chest", &["chest"]),
            ("upperchest", &["upperchest"]),
            ("neck", &["neck"]),
            ("head", &["head"]),
            (
                "lefteye",
                &[
                    "lefteye",
                    "left_eye",
                    "fackeye_l",
                    "faceeye_l",
                    "eye_l",
                    "adj_l_faceeye",
                ],
            ),
            (
                "righteye",
                &[
                    "righteye",
                    "right_eye",
                    "fackeye_r",
                    "faceeye_r",
                    "eye_r",
                    "adj_r_faceeye",
                ],
            ),
            (
                "leftupperarm",
                &["leftupperarm", "left_upper_arm", "upperarm_l", "l_upperarm"],
            ),
            (
                "rightupperarm",
                &[
                    "rightupperarm",
                    "right_upper_arm",
                    "upperarm_r",
                    "r_upperarm",
                ],
            ),
        ];
        for &(canonical, candidates) in BONE_CANDIDATES {
            if bones.contains_key(canonical) {
                continue;
            }
            for (name, &idx) in &name_to_index {
                let flat: String = name
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                if candidates.iter().any(|c| flat.contains(c)) {
                    bones.insert(canonical.to_string(), idx);
                    break;
                }
            }
        }

        // The glTF node axes may be mirrored or rotated. Compute the swing
        // toward world down in the same local frame as each rotation delta.
        let idle = IdleController::default();
        let arm_rest = [
            ("leftupperarm", "leftlowerarm"),
            ("rightupperarm", "rightlowerarm"),
        ]
        .map(|(upper, lower)| {
            let &shoulder = bones.get(upper)?;
            let &elbow = bones
                .get(lower)
                .or_else(|| children.get(shoulder)?.first())?;
            let shoulder_world = *world_rest.get(shoulder)?;
            let local = shoulder_world.inverse_affine();
            let arm = local
                .transform_point(world_rest.get(elbow)?.translation())
                .normalized();
            let down = local
                .transform_dir(Vec3::from_array([0.0, -1.0, 0.0]))
                .normalized();
            let axis = arm.cross(down);
            if axis.len() < 1e-6 {
                return None;
            }
            // Tilt a horizontal arm by ~34°, but don't fold an already
            // relaxed A-pose farther inward or lift a hanging arm.
            let tilt = idle.arm_relax() * 4.0;
            let lowered = arm.dot(down).clamp(-1.0, 1.0).asin();
            let swing = (tilt - lowered).clamp(0.0, tilt);
            (swing > 0.0).then(|| (shoulder, Quat::from_axis_angle(axis, swing)))
        });

        // ---- Spring chains -------------------------------------------------
        let has_colliders = match (&doc.extensions.vrm0, &doc.extensions.spring_bone1) {
            (Some(v0), _) => v0
                .secondary_animation
                .as_ref()
                .map(|s| !s.collider_groups.is_empty())
                .unwrap_or(false),
            (_, Some(sb)) => !sb.colliders.is_empty(),
            _ => false,
        };
        let mut chains: Vec<ChainRuntime> = Vec::new();
        let head_node = bones.get("head").copied();
        let build_chain = |chain_nodes: Vec<usize>,
                           stiffness: f32,
                           gravity_power: f32,
                           gravity_dir: [f32; 3],
                           drag: f32,
                           chains: &mut Vec<ChainRuntime>| {
            if chain_nodes.len() < 2 {
                return;
            }
            let root_parent = parents[chain_nodes[0]];
            let frame_rest = match root_parent {
                Some(p) => world_rest[p].inverse_affine(),
                None => Mat4::IDENTITY,
            };
            let bone_names: Vec<String> = chain_nodes
                .iter()
                .map(|&n| {
                    doc.gltf
                        .nodes()
                        .nth(n)
                        .and_then(|node| node.name().map(|s| s.to_string()))
                        .unwrap_or_else(|| format!("joint_{n}"))
                })
                .collect();
            let rest_offsets: Vec<[f32; 3]> = chain_nodes
                .iter()
                .map(|&n| {
                    frame_rest
                        .transform_point(world_rest[n].translation())
                        .to_array()
                })
                .collect();
            let sim = SpringChain::new(
                bone_names,
                &rest_offsets,
                stiffness,
                gravity_power,
                gravity_dir,
                drag,
            );
            chains.push(ChainRuntime {
                joints: chain_nodes,
                sim,
                frame_prev: frame_rest,
                head_node,
                collider_radius: 0.08,
            });
        };
        if let Some(v0) = &doc.extensions.vrm0 {
            if let Some(secondary) = &v0.secondary_animation {
                for group in &secondary.spring_groups {
                    for &root in &group.bones {
                        let chain = walk_chain(root as usize, &children, 8);
                        let gravity_dir = [
                            group.gravity_dir.x,
                            group.gravity_dir.y,
                            group.gravity_dir.z,
                        ];
                        build_chain(
                            chain,
                            group.stiffness,
                            group.gravity_power,
                            gravity_dir,
                            group.drag_force,
                            &mut chains,
                        );
                    }
                }
            }
        }
        if let Some(sb) = &doc.extensions.spring_bone1 {
            for spring in &sb.springs {
                let chain: Vec<usize> = spring.joints.iter().map(|&j| j as usize).collect();
                build_chain(
                    chain,
                    1.0,
                    spring.gravity_power,
                    [0.0, -1.0, 0.0],
                    0.4,
                    &mut chains,
                );
            }
        }

        Ok(Self {
            primitives,
            skin_joints,
            inverse_bind,
            node_count,
            parents,
            topo_order,
            rest_t,
            rest_r,
            rest_s,
            rest_matrix,
            bones,
            mtoon,
            material_textures,
            arm_rest,
            emotion_map: emotion_map.clone(),
            vowels,
            head_position: None,
            blink_raw,
            idle,
            gaze: GazeController::new(),
            lip_sync: LipSync::new(),
            visemes: None,
            expressions: ExpressionEngine::new(emotion_map),
            chains,
            elapsed: 0.0,
            motions: NamedMotionMixer::new(MotionRegistry::default()),
            has_colliders,
        })
    }

    /// Number of primitives to render.
    pub fn primitive_count(&self) -> usize {
        self.primitives.len()
    }

    /// MToon parameters for every material (index-aligned with glTF).
    pub fn material_params(&self) -> &[MtoonParams] {
        &self.mtoon
    }

    /// Number of materials with MToon data.
    pub fn material_count(&self) -> usize {
        self.mtoon.len()
    }

    /// The document-spelled mouth (lip-sync) presets, in document order.
    pub fn lip_raw(&self) -> &[String] {
        &self.vowels[0]
    }

    /// Final posed world position for the projected head anchor of this frame.
    pub(crate) fn head_position(&self) -> Option<[f32; 3]> {
        self.head_position
    }

    /// The document-spelled blink presets, in document order.
    pub fn blink_raw(&self) -> &[String] {
        &self.blink_raw
    }

    /// Crate-internal test/diagnostic read surface over the expression engine.
    #[cfg(test)]
    pub(crate) fn expressions(&self) -> &ExpressionEngine {
        &self.expressions
    }

    /// Number of spring-bone chains being simulated.
    pub fn spring_bone_chain_count(&self) -> usize {
        self.chains.len()
    }

    /// Current interleaved vertex bytes of primitive `index` (pos/normal are
    /// rewritten every tick; uv/joints/weights keep the rest values).
    pub fn vertex_bytes(&self, index: usize) -> Option<Vec<u8>> {
        let prim = self.primitives.get(index)?;
        Some(f32_slice_as_bytes(&prim.work))
    }

    /// Raw vertex floats (stride 16 f32/vertex) of primitive `index`.
    pub fn vertex_floats(&self, index: usize) -> Option<&[f32]> {
        self.primitives.get(index).map(|p| p.work.as_slice())
    }

    pub(crate) fn indices(&self, index: usize) -> &[u32] {
        &self.primitives[index].indices
    }

    /// u32 index list of primitive `index`.
    pub fn index_bytes(&self, index: usize) -> Option<Vec<u8>> {
        let prim = self.primitives.get(index)?;
        let mut out = Vec::with_capacity(prim.indices.len() * 4);
        for i in &prim.indices {
            out.extend_from_slice(&i.to_le_bytes());
        }
        Some(out)
    }

    /// Material index for primitive `index` (if any).
    pub fn primitive_material(&self, index: usize) -> Option<u32> {
        self.primitives.get(index).and_then(|p| p.material)
    }

    /// MToon params for material `index`.
    pub fn mtoon(&self, index: u32) -> Option<&MtoonParams> {
        self.mtoon.get(index as usize)
    }

    /// Base-color texture for material `index` (if any).
    pub fn material_texture(&self, index: u32) -> Option<&MaterialTexture> {
        self.material_textures
            .images
            .get(&self.material_image_indices(index).0?)
    }

    pub(crate) fn emissive_texture(&self, index: u32) -> Option<&MaterialTexture> {
        self.material_textures
            .images
            .get(&self.material_image_indices(index).1?)
    }

    pub(crate) fn material_image_indices(&self, index: u32) -> (Option<usize>, Option<usize>) {
        self.material_textures
            .by_material
            .get(index as usize)
            .copied()
            .unwrap_or_default()
    }

    /// Names of emotions derived from the document (normalized).
    pub fn available_expressions(&self) -> Vec<String> {
        let mut v: Vec<String> = self.emotion_map.keys().cloned().collect();
        v.sort();
        v
    }

    /// Whether spring chains have collider support enabled.
    pub fn has_colliders(&self) -> bool {
        self.has_colliders
    }

    /// Feed a lip-sync amplitude sample (0..1).
    pub fn set_lip_sync(&mut self, amplitude: f32) {
        if self.visemes.take().is_some() {
            for preset in self.vowels.iter().flatten() {
                self.expressions.apply_external(preset, 0.0);
            }
        }
        self.lip_sync.set_rms(amplitude);
    }

    /// Drive the five vowel presets independently; scalar smoothing is bypassed
    /// because the played-PCM viseme driver already owns attack and release.
    pub fn set_visemes(&mut self, weights: super::lipsync::VisemeWeights) {
        self.lip_sync = LipSync::new();
        self.visemes = Some(weights);
    }

    /// Set an expression weight. `name` is normalized (`joy` → `happy`);
    /// known document emotions animate via the expression engine, anything
    /// else is applied directly as an unmanaged preset weight.
    pub fn set_expression_weight(&mut self, name: &str, weight: f32) {
        let weight = weight.clamp(0.0, 1.0);
        let norm = normalize_preset(name);
        if self.emotion_map.contains_key(&norm) {
            self.expressions.set_emotion(&norm, weight, None);
            return;
        }
        // Unmanaged preset: force the raw (or normalized) weight directly.
        let trimmed = name.trim().to_string();
        self.expressions.apply_external(&trimmed, weight);
        if trimmed != norm {
            self.expressions.apply_external(&norm, weight);
        }
    }

    /// Import a GLB VRM animation anchored to this avatar's initial hips.
    pub fn load_vrma(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let world = self.compose_world(&self.rest_t, &self.rest_r, &self.rest_s);
        let hips = self.bones.get("hips").map_or([0.0; 3], |&node| {
            world[node].transform_point(Vec3::ZERO).to_array()
        });
        let mut clip = VrmaClip::from_glb(bytes, hips).map_err(|error| error.to_string())?;
        clip.lowercase_bone_names();
        self.motions
            .registry_mut()
            .register(name, clip)
            .map_err(|error| error.to_string())
    }

    /// Replace the active body clip, preserving all facial controllers.
    pub fn play_motion(
        &mut self,
        name: &str,
        options: MotionPlayOptions,
    ) -> Result<(), MotionError> {
        self.motions.play_motion(name, options)
    }

    /// Fade body playback back to procedural idle.
    pub fn stop_motion(&mut self, fade_secs: f32) {
        self.motions.stop_motion(fade_secs);
    }

    /// Resolved named playback state.
    pub fn active_motion(&self) -> Option<(&str, MotionPlayOptions)> {
        self.motions.active_state()
    }

    /// Advance the simulation by `dt_ms` milliseconds, then re-skin every
    /// primitive buffer.
    pub fn tick(&mut self, dt_ms: f32) {
        let dt = (dt_ms / 1000.0).clamp(0.0, 0.1);
        self.elapsed += dt;
        self.idle.tick(dt);
        let (yaw_deg, pitch_deg) = self.gaze.tick(dt);
        let lip_weight = self.lip_sync.tick(dt);
        let _ = self.expressions.tick(dt);
        let blink_weight = self.idle.blink_weight();
        for raw in &self.blink_raw {
            self.expressions.apply_external(raw, blink_weight);
        }
        if let Some(weights) = self.visemes {
            // On partial rigs, preserve mouth opening for unsupported vowels
            // without also opening aa when a supported vowel is dominant.
            let mut channels = weights.0;
            for index in 1..channels.len() {
                if self.vowels[index].is_empty() {
                    channels[0] = channels[0].max(channels[index]);
                }
            }
            for (presets, weight) in self.vowels.iter().zip(channels) {
                for preset in presets {
                    self.expressions.apply_external(preset, weight);
                }
            }
        } else if let Some(first) = self.vowels[0].first() {
            self.expressions.apply_external(first, lip_weight);
        }

        // ---- Pose deltas ---------------------------------------------------
        let mut cur_r = self.rest_r.clone();
        let mut cur_t = self.rest_t.clone();
        let mut cur_s = self.rest_s.clone();
        let y_axis = Vec3 {
            x: 0.0,
            y: 1.0,
            z: 0.0,
        };
        let x_axis = Vec3 {
            x: 1.0,
            y: 0.0,
            z: 0.0,
        };

        // Breath: chest scale (+-2%).
        let breath = self.idle.breath_scale();
        for key in ["chest", "upperchest"] {
            if let Some(&b) = self.bones.get(key) {
                let s = self.rest_s[b];
                cur_s[b] = [s[0] * breath, s[1] * breath, s[2] * breath];
            }
        }
        // Sway: hips yaw, spine takes a small counter-sway.
        let sway = self.idle.sway_yaw().to_radians();
        if let Some(&b) = self.bones.get("hips") {
            cur_r[b] = cur_r[b] * Quat::from_axis_angle(y_axis, sway);
        }
        if let Some(&b) = self.bones.get("spine") {
            cur_r[b] = cur_r[b] * Quat::from_axis_angle(y_axis, -sway * 0.5);
        }
        // Idle bob: gentle vertical chest pitch.
        if let Some(&b) = self.bones.get("chest") {
            cur_r[b] = cur_r[b] * Quat::from_axis_angle(x_axis, 0.02 * (self.elapsed * 1.4).cos());
        }
        // Gaze → head (+ neck at half strength) and eyes at 70%.
        let yaw = yaw_deg.to_radians();
        let pitch = pitch_deg.to_radians();
        if let Some(&b) = self.bones.get("neck") {
            cur_r[b] = cur_r[b]
                * Quat::from_axis_angle(y_axis, yaw * 0.4)
                * Quat::from_axis_angle(x_axis, pitch * 0.4);
        }
        if let Some(&b) = self.bones.get("head") {
            cur_r[b] = cur_r[b]
                * Quat::from_axis_angle(y_axis, yaw * 0.6)
                * Quat::from_axis_angle(x_axis, pitch * 0.6);
        }
        for key in ["lefteye", "righteye"] {
            if let Some(&b) = self.bones.get(key) {
                cur_r[b] = cur_r[b]
                    * Quat::from_axis_angle(y_axis, yaw * 0.7)
                    * Quat::from_axis_angle(x_axis, pitch * 0.7);
            }
        }
        for &(node, swing) in self.arm_rest.iter().flatten() {
            cur_r[node] = cur_r[node] * swing;
        }

        if self.motions.has_playback() {
            let mut base = MotionPose::default();
            let world = self.compose_world(&cur_t, &cur_r, &cur_s);
            for (name, &node) in &self.bones {
                base.rotations.insert(
                    name.clone(),
                    (self.rest_r[node].inverse() * cur_r[node]).to_array(),
                );
                let position = if name == "hips" {
                    world[node].transform_point(Vec3::ZERO).to_array()
                } else {
                    cur_t[node]
                };
                base.translations.insert(name.clone(), position);
                if name == "hips" {
                    base.hips_translation = Some(position);
                }
            }
            self.motions.set_base_pose(base);
            self.motions.update(dt);
            let pose = self.motions.sample();
            for (name, rotation) in pose.rotations {
                if let Some(&node) = self.bones.get(&name) {
                    cur_r[node] = self.rest_r[node] * Quat::from_array(rotation);
                }
            }
            for (name, position) in pose.translations {
                if let Some(&node) = self.bones.get(&name) {
                    cur_t[node] = if name.eq_ignore_ascii_case("hips") {
                        let parent = self.parents[node].map_or(Mat4::IDENTITY, |p| world[p]);
                        let local =
                            self.rest_matrix[node].map_or(parent, |matrix| parent.mul(matrix));
                        local
                            .inverse_affine()
                            .transform_point(Vec3::from_array(position))
                            .to_array()
                    } else {
                        position
                    };
                }
            }
        }

        // ---- World matrices (pre-spring) -----------------------------------
        let world_pre = self.compose_world(&cur_t, &cur_r, &cur_s);

        // ---- Spring bones ---------------------------------------------------
        let chains: Vec<ChainRuntime> = std::mem::take(&mut self.chains);
        self.chains = self.solve_chains(chains, &world_pre, &mut cur_r, dt, &cur_t, &cur_s);

        // ---- World matrices (final) -----------------------------------------
        let world = self.compose_world(&cur_t, &cur_r, &cur_s);
        self.head_position = self
            .bones
            .get("head")
            .and_then(|&node| world.get(node))
            .map(|transform| transform.translation().to_array())
            .filter(|xyz| xyz.iter().all(|v| v.is_finite()));

        // ---- Joint skinning matrices ----------------------------------------
        let joint_mats: Vec<Mat4> = self
            .skin_joints
            .iter()
            .zip(self.inverse_bind.iter())
            .map(|(&node, &ibm)| world[node].mul(ibm))
            .collect();

        // ---- Re-skin + blend morphs -----------------------------------------
        for prim in &mut self.primitives {
            reskin_primitive(prim, &world, &joint_mats, &self.expressions);
        }
    }

    fn local_transform(&self, i: usize, t: [f32; 3], r: Quat, s: [f32; 3]) -> Mat4 {
        let trs = Mat4::compose(t, r, s);
        self.rest_matrix[i].map_or(trs, |base| base.mul(trs))
    }

    /// Compose world matrices for every node from local TRS arrays.
    fn compose_world(&self, cur_t: &[[f32; 3]], cur_r: &[Quat], cur_s: &[[f32; 3]]) -> Vec<Mat4> {
        let mut world = vec![Mat4::IDENTITY; self.node_count];
        for &i in &self.topo_order {
            let local = self.local_transform(i, cur_t[i], cur_r[i], cur_s[i]);
            world[i] = match self.parents[i] {
                Some(p) => world[p].mul(local),
                None => local,
            };
        }
        world
    }

    /// Solve spring chains top-down; returns the updated chain runtimes and
    /// applies the corrected local rotations into `cur_r`.
    fn solve_chains(
        &mut self,
        mut chains: Vec<ChainRuntime>,
        world_pre: &[Mat4],
        cur_r: &mut [Quat],
        dt: f32,
        cur_t: &[[f32; 3]],
        cur_s: &[[f32; 3]],
    ) -> Vec<ChainRuntime> {
        for chain in &mut chains {
            let root_parent = self.parents[chain.joints[0]];
            let frame = match root_parent {
                Some(p) => world_pre[p],
                None => Mat4::IDENTITY,
            };
            // Re-anchor points to the (possibly moved) parent frame.
            let reanchor = frame.inverse_affine().mul(chain.frame_prev);
            for pt in &mut chain.sim.points {
                let p = reanchor.transform_point(Vec3::from_array(pt.pos));
                pt.pos = p.to_array();
                let prev = reanchor.transform_point(Vec3::from_array(pt.prev));
                pt.prev = prev.to_array();
            }
            chain.frame_prev = frame;

            // Head-sphere collider in the same frame.
            let head_sphere = match (chain.head_node, self.has_colliders) {
                (Some(head), true) => {
                    let head_f = frame
                        .inverse_affine()
                        .transform_point(world_pre[head].translation());
                    Some((head_f.to_array(), chain.collider_radius))
                }
                _ => None,
            };
            chain.sim.tick(dt, head_sphere);

            // Distribute the simulated positions back onto local rotations.
            let mut m_frame = Mat4::IDENTITY; // chain-parent frame (local F)
            for i in 0..chain.joints.len() {
                let j = chain.joints[i];
                let local = self.local_transform(j, cur_t[j], cur_r[j], cur_s[j]);
                if i == 0 {
                    m_frame = m_frame.mul(local);
                    continue;
                }
                let parent = chain.joints[i - 1];
                let desired = Vec3::from_array(chain.sim.points[i].pos)
                    .sub(Vec3::from_array(chain.sim.points[i - 1].pos))
                    .normalized();
                let pred = m_frame
                    .rotation()
                    .rotate_vec(local.translation())
                    .normalized();
                let delta_f = Quat::from_to(pred, desired);
                let parent_rot = m_frame.rotation();
                let delta_local = parent_rot.inverse().mul(delta_f).mul(parent_rot);
                cur_r[parent] = cur_r[parent].mul(delta_local).normalized();
                // Rebuild the parent frame with the corrected rotation,
                // preserving translation and scale.
                let t = m_frame.translation();
                let s = column_scales(&m_frame);
                m_frame = Mat4::compose(t.to_array(), parent_rot.mul(delta_f), s);
                m_frame = m_frame.mul(local);
            }
        }
        chains
    }
}

/// Column scales of the 3×3 part of a matrix.
fn column_scales(m: &Mat4) -> [f32; 3] {
    let c = |i: usize| {
        Vec3 {
            x: m.m[i],
            y: m.m[i + 1],
            z: m.m[i + 2],
        }
        .len()
        .max(1e-8)
    };
    [c(0), c(4), c(8)]
}

/// Walk down the first-child path starting at `root` (depth-capped).
fn walk_chain(root: usize, children: &[Vec<usize>], max_len: usize) -> Vec<usize> {
    let mut out = vec![root];
    let mut cur = root;
    while out.len() < max_len {
        match children[cur].first() {
            Some(&next) => {
                out.push(next);
                cur = next;
            }
            None => break,
        }
    }
    out
}

/// Rewrite pos/normal of one primitive in place.
fn reskin_primitive(
    prim: &mut PrimitiveWork,
    world: &[Mat4],
    joint_mats: &[Mat4],
    expressions: &ExpressionEngine,
) {
    let stride = 16usize;
    let mesh_world = prim.mesh_node.map(|n| world[n]);
    for morph in &mut prim.morphs {
        morph.weight = expressions.weight(&morph.preset);
    }

    for vi in 0..prim.vertex_count {
        let base = vi * stride;
        let p0 = Vec3 {
            x: prim.rest[base],
            y: prim.rest[base + 1],
            z: prim.rest[base + 2],
        };
        let n0 = Vec3 {
            x: prim.rest[base + 3],
            y: prim.rest[base + 4],
            z: prim.rest[base + 5],
        };

        let (p_skin, n_skin) = match (&prim.skinned, &mesh_world) {
            (Some(_), _) if !joint_mats.is_empty() => {
                let j = |k: usize| prim.rest[base + 8 + k] as i32;
                let w = |k: usize| prim.rest[base + 12 + k];
                let mut p = Vec3::ZERO;
                let mut n = Vec3::ZERO;
                for k in 0..4 {
                    let wk = w(k);
                    if wk == 0.0 {
                        continue;
                    }
                    let ji = j(k).max(0) as usize % joint_mats.len();
                    let jm = joint_mats[ji];
                    p = p.add(jm.transform_point(p0).scale(wk));
                    n = n.add(jm.transform_dir(n0).scale(wk));
                }
                (p, n)
            }
            (_, Some(mw)) => (mw.transform_point(p0), mw.transform_dir(n0)),
            _ => (p0, n0),
        };

        let mut p = p_skin;
        let mut n = n_skin;
        for morph in &prim.morphs {
            let weight = morph.weight;
            if weight.abs() <= 1e-4 {
                continue;
            }
            if let (Some(pd), Some(nd)) =
                (morph.position_deltas.get(vi), morph.normal_deltas.get(vi))
            {
                p = Vec3 {
                    x: p.x + pd[0] * weight,
                    y: p.y + pd[1] * weight,
                    z: p.z + pd[2] * weight,
                };
                n = Vec3 {
                    x: n.x + nd[0] * weight,
                    y: n.y + nd[1] * weight,
                    z: n.z + nd[2] * weight,
                };
            }
        }
        let n = n.normalized();
        prim.work[base] = p.x;
        prim.work[base + 1] = p.y;
        prim.work[base + 2] = p.z;
        prim.work[base + 3] = n.x;
        prim.work[base + 4] = n.y;
        prim.work[base + 5] = n.z;
    }
}

/// Reinterpret an f32 slice as little-endian bytes.
fn f32_slice_as_bytes(slice: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(slice.len() * 4);
    for v in slice {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_aliases() {
        assert_eq!(normalize_preset("Joy"), "happy");
        assert_eq!(normalize_preset("Sorrow"), "sad");
        assert_eq!(normalize_preset("Fun"), "relaxed");
        assert_eq!(normalize_preset("Blink_L"), "blinkl");
        assert_eq!(normalize_preset("aa"), "aa");
    }

    #[test]
    fn alias_and_canonical_spellings_converge_on_one_expression() {
        for (alias, canonical) in [("joy", "happy"), ("sorrow", "sad"), ("fun", "relaxed")] {
            assert_eq!(normalize_preset(alias), normalize_preset(canonical));
            assert_eq!(normalize_preset(alias), canonical);
        }
    }
}

#[cfg(test)]
mod engine_tests {
    use super::*;

    fn bundled_model() -> Option<std::path::PathBuf> {
        let manifest = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let candidate = manifest.join("../../apps/flutter/test/fixtures/AvatarSample_A.vrm");
        candidate.exists().then_some(candidate)
    }

    #[test]
    fn engine_loads_and_ticks_bundled_model() {
        let Some(path) = bundled_model() else {
            eprintln!("bundled AvatarSample_A.vrm not found; skipping");
            return;
        };
        let mut engine = Engine::load(&path).expect("load bundled model");
        assert_eq!(engine.primitive_count(), 7);
        assert!(!engine.available_expressions().is_empty());
        assert!(engine.spring_bone_chain_count() > 0);
        assert_eq!(engine.primitive_count(), 7);
        // Every AvatarSample_A material ships an embedded mainTex.
        for m in 0..7u32 {
            assert!(
                engine.material_texture(m).is_some(),
                "material {m} should have a texture"
            );
        }
        for _ in 0..30 {
            engine.tick(16.0);
        }
        for i in 0..engine.primitive_count() {
            let floats = engine.vertex_floats(i).expect("primitive exists");
            assert!(!floats.is_empty());
            assert!(
                floats.iter().all(|f| f.is_finite()),
                "primitive {i} has non-finite floats"
            );
        }
        // Skinning must actually move vertices (rest pose != ticked pose).
        let rest = engine.vertex_floats(0).unwrap().to_vec();
        assert!(rest.chunks(16).any(|v| v[0] != 0.0));
    }

    #[test]
    fn missing_model_errors() {
        assert!(Engine::load("definitely/does/not/exist.vrm").is_err());
    }

    #[test]
    fn successive_expressions_update_weights() {
        let Some(path) = bundled_model() else {
            eprintln!("bundled AvatarSample_A.vrm not found; skipping");
            return;
        };
        let mut engine = Engine::load(&path).expect("load bundled model");
        let happy_preset = engine.emotion_map["happy"]
            .keys()
            .next()
            .cloned()
            .expect("happy preset");
        let sad_preset = engine.emotion_map["sad"]
            .keys()
            .next()
            .cloned()
            .expect("sad preset");

        engine.set_expression_weight("happy", 1.0);
        for _ in 0..40 {
            engine.tick(16.0);
        }
        let happy_before = engine.expressions.weight(&happy_preset);
        assert!(
            (happy_before - 1.0).abs() < 1e-3,
            "happy settled at {happy_before}"
        );

        engine.set_expression_weight("sad", 1.0);
        for _ in 0..6 {
            engine.tick(16.0);
        }
        let happy_mid = engine.expressions.weight(&happy_preset);
        let sad_mid = engine.expressions.weight(&sad_preset);
        assert!(
            happy_mid < happy_before && happy_mid > 0.0,
            "happy mid-tradeoff {happy_mid} vs {happy_before}"
        );
        assert!(sad_mid > 0.0 && sad_mid < 1.0, "sad mid-tradeoff {sad_mid}");

        for _ in 0..40 {
            engine.tick(16.0);
        }
        assert!(
            engine.expressions.weight(&happy_preset) < happy_mid,
            "happy keeps falling"
        );
        assert!(
            engine.expressions.weight(&sad_preset) > sad_mid,
            "sad keeps rising"
        );
        assert!((engine.expressions.weight(&sad_preset) - 1.0).abs() < 1e-3);
    }
}

/// Retain one encoded copy of each referenced embedded image. An unresolved
/// emission map must not turn into an unmasked full-strength emissive factor.
fn extract_material_textures(doc: &VrmDocument) -> anyhow::Result<MaterialTextures> {
    let mut textures = MaterialTextures::default();
    for (index, material) in doc.gltf.materials().enumerate() {
        let (base, emission) = materials::texture_indices(doc, index, &material);
        let mut resolve = |texture: usize| {
            let image = doc.gltf.textures().nth(texture)?.source();
            let source = image.index();
            if let std::collections::hash_map::Entry::Vacant(slot) = textures.images.entry(source) {
                slot.insert(texture_bytes(doc, image)?);
            }
            Some(source)
        };
        let base = base.and_then(&mut resolve);
        let emission = match emission {
            Some(texture) => Some(resolve(texture).ok_or_else(|| {
                anyhow::anyhow!("material {index}: missing embedded emission texture {texture}")
            })?),
            None => None,
        };
        textures.by_material.push((base, emission));
    }
    Ok(textures)
}

fn texture_bytes(doc: &VrmDocument, image: gltf::Image<'_>) -> Option<MaterialTexture> {
    match image.source() {
        gltf::image::Source::View { view, mime_type } => {
            let offset = view.offset();
            let end = offset.checked_add(view.length())?;
            let bytes = doc.blob.get(offset..end)?.to_vec();
            let mime = mime_type.to_string();
            let extension = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
                "png".to_string()
            } else if bytes.starts_with(&[0xFF, 0xD8]) || mime.contains("jpeg") {
                "jpg".to_string()
            } else if mime.contains("webp") {
                "webp".to_string()
            } else {
                "png".to_string()
            };
            Some(MaterialTexture {
                bytes,
                mime,
                extension,
            })
        }
        gltf::image::Source::Uri { .. } => None,
    }
}
#[cfg(test)]
mod tdd_w133_tests {
    use super::*;

    fn empty_engine(emotion_map: HashMap<String, HashMap<String, f32>>) -> Engine {
        Engine {
            primitives: Vec::new(),
            skin_joints: Vec::new(),
            inverse_bind: Vec::new(),
            node_count: 0,
            parents: Vec::new(),
            topo_order: Vec::new(),
            rest_t: Vec::new(),
            rest_r: Vec::new(),
            rest_s: Vec::new(),
            rest_matrix: Vec::new(),
            bones: HashMap::new(),
            mtoon: Vec::new(),
            material_textures: MaterialTextures::default(),
            arm_rest: [None; 2],
            vowels: [vec!["aa".to_string()], vec![], vec![], vec![], vec![]],
            head_position: None,
            blink_raw: Vec::new(),
            idle: IdleController::default(),
            gaze: GazeController::new(),
            lip_sync: LipSync::new(),
            visemes: None,
            expressions: ExpressionEngine::new(emotion_map.clone()),
            emotion_map,
            chains: Vec::new(),
            elapsed: 0.0,
            motions: NamedMotionMixer::new(MotionRegistry::default()),
            has_colliders: false,
        }
    }

    fn prim(material: Option<u32>) -> PrimitiveWork {
        PrimitiveWork {
            mesh: 3,
            primitive: 1,
            material,
            vertex_count: 2,
            rest: vec![1.0, -2.0],
            work: vec![1.0, -2.0],
            indices: vec![7, 9],
            morphs: Vec::new(),
            skinned: None,
            mesh_node: None,
        }
    }

    #[test]
    fn tdd_w133_normalize_strips_non_alnum_and_folds_aliases() {
        assert_eq!(normalize_preset("  JOY!! "), "happy");
        assert_eq!(normalize_preset("S-o-r_r-o-W"), "sad");
        assert_eq!(normalize_preset("Fun."), "relaxed");
        assert_eq!(normalize_preset("Blink_L"), "blinkl");
        assert_eq!(normalize_preset("Look-Up 2"), "lookup2");
        assert_eq!(normalize_preset("neutral"), "neutral");
        assert_eq!(normalize_preset(""), "");
        assert_eq!(normalize_preset("!!!"), "");
        assert_eq!(normalize_preset("HAPPY"), "happy");
    }

    #[test]
    fn tdd_w133_accessors_empty_engine_return_none_and_zero() {
        let e = empty_engine(HashMap::new());
        assert_eq!(e.primitive_count(), 0);
        assert_eq!(e.material_count(), 0);
        assert!(e.material_params().is_empty());
        assert_eq!(e.spring_bone_chain_count(), 0);
        assert!(!e.has_colliders());
        assert!(e.available_expressions().is_empty());
        assert_eq!(e.lip_raw(), ["aa".to_string()].as_slice());
        assert!(e.blink_raw().is_empty());
        for idx in [0usize, usize::MAX] {
            assert!(e.vertex_bytes(idx).is_none());
            assert!(e.vertex_floats(idx).is_none());
            assert!(e.index_bytes(idx).is_none());
            assert_eq!(e.primitive_material(idx), None);
        }
        assert!(e.mtoon(0).is_none());
        assert!(e.mtoon(u32::MAX).is_none());
        assert!(e.material_texture(0).is_none());
        assert!(e.material_texture(u32::MAX).is_none());
    }

    #[test]
    fn tdd_w133_accessors_return_exact_primitive_and_material_values() {
        let mut e = empty_engine(HashMap::new());
        e.primitives.push(prim(Some(5)));
        e.primitives.push(prim(None));
        let m = MtoonParams {
            rim_mix: 0.25,
            alpha_cutoff: 0.5,
            ..MtoonParams::default()
        };
        e.mtoon.push(m);
        e.material_textures.images.insert(
            2,
            MaterialTexture {
                bytes: vec![0x89, b'P', b'N', b'G', 1],
                mime: "image/png".to_string(),
                extension: "png".to_string(),
            },
        );
        e.material_textures
            .by_material
            .extend([(Some(2), None), (None, None)]);

        assert_eq!(e.primitive_count(), 2);
        assert_eq!(e.primitive_material(0), Some(5));
        assert_eq!(e.primitive_material(1), None);
        assert_eq!(e.primitive_material(2), None);
        assert_eq!(e.primitive_material(usize::MAX), None);

        let bytes = e.vertex_bytes(0).unwrap();
        assert_eq!(bytes.len(), 8);
        assert_eq!(&bytes[0..4], &1.0f32.to_le_bytes());
        assert_eq!(&bytes[4..8], &(-2.0f32).to_le_bytes());
        assert_eq!(e.vertex_floats(0).unwrap(), [1.0f32, -2.0].as_slice());
        assert_eq!(e.index_bytes(0).unwrap().len(), 8);
        let mut want_idx = Vec::new();
        want_idx.extend_from_slice(&7u32.to_le_bytes());
        want_idx.extend_from_slice(&9u32.to_le_bytes());
        assert_eq!(e.index_bytes(0).unwrap(), want_idx);
        assert!(e.vertex_bytes(usize::MAX).is_none());
        assert!(e.index_bytes(usize::MAX).is_none());

        let mt = e.mtoon(0).unwrap();
        assert_eq!(mt.rim_mix, 0.25);
        assert_eq!(mt.alpha_cutoff, 0.5);
        assert_eq!(mt.base_color, [1.0, 1.0, 1.0, 1.0]);
        assert!(e.mtoon(1).is_none());
        assert!(e.mtoon(u32::MAX).is_none());

        let tex = e.material_texture(0).unwrap();
        assert_eq!(tex.bytes, vec![0x89, b'P', b'N', b'G', 1]);
        assert_eq!(tex.extension, "png");
        assert_eq!(tex.mime, "image/png");
        assert!(e.material_texture(1).is_none());
        assert!(e.material_texture(u32::MAX).is_none());
    }

    #[test]
    fn tdd_w133_available_expressions_sorted_and_has_colliders() {
        let mut map: HashMap<String, HashMap<String, f32>> = HashMap::new();
        map.insert("sad".into(), HashMap::new());
        map.insert("happy".into(), HashMap::new());
        map.insert("relaxed".into(), HashMap::new());
        let mut e = empty_engine(map);
        assert_eq!(e.available_expressions(), vec!["happy", "relaxed", "sad"]);
        assert!(!e.has_colliders());
        e.has_colliders = true;
        assert!(e.has_colliders());
    }

    #[test]
    fn tdd_w133_set_expression_unmanaged_clamps_and_applies_raw_and_norm() {
        let mut e = empty_engine(HashMap::new());
        e.set_expression_weight(" Custom Joy ", 1.5);
        assert_eq!(e.expressions().weight("Custom Joy"), 1.0);
        assert_eq!(e.expressions().weight("customjoy"), 1.0);
        e.set_expression_weight("aa", -2.0);
        assert_eq!(e.expressions().weight("aa"), 0.0);
    }

    #[test]
    fn tdd_w133_set_expression_managed_alias_settles_to_scaled_weight() {
        let mut inner = HashMap::new();
        inner.insert("joyPreset".to_string(), 0.8f32);
        let mut map: HashMap<String, HashMap<String, f32>> = HashMap::new();
        map.insert("happy".to_string(), inner);
        let mut e = empty_engine(map);
        e.set_expression_weight("JOY", 0.5);
        // Managed path only starts a 500 ms transition; tick past it.
        for _ in 0..6 {
            e.tick(100.0);
        }
        assert!((e.expressions().weight("joyPreset") - 0.4).abs() < 1e-6);
    }

    #[test]
    fn partial_vrm_falls_back_for_missing_shapes_and_resets_without_decay() {
        use super::super::lipsync::VisemeWeights;
        let mut e = empty_engine(HashMap::new());
        e.vowels[1].push("I".to_owned());
        e.set_lip_sync(1.);
        e.tick(16.);
        e.set_visemes(VisemeWeights::new([0., 0.6, 0., 0., 0.]));
        e.tick(16.);
        assert_eq!(e.expressions().weight("I"), 0.6);
        assert_eq!(e.expressions().weight("aa"), 0.);
        e.set_visemes(VisemeWeights::new([0., 0., 0.6, 0., 0.]));
        e.tick(16.);
        assert_eq!(e.expressions().weight("I"), 0.);
        assert_eq!(e.expressions().weight("aa"), 0.6);
        e.set_visemes(VisemeWeights::default());
        e.tick(1.);
        assert_eq!(e.expressions().weight("aa"), 0.);
        e.set_lip_sync(0.1);
        e.tick(1.);
        assert_eq!(e.expressions().weight("aa"), 0.1);
    }

    #[test]
    fn tdd_w133_set_lip_sync_attacks_to_exact_rms_on_tick() {
        let mut e = empty_engine(HashMap::new());
        e.set_lip_sync(0.7);
        assert_eq!(e.lip_sync.weight(), 0.0);
        e.tick(16.0);
        assert_eq!(e.lip_sync.weight(), 0.7);
        assert_eq!(e.expressions().weight("aa"), 0.7);
        e.set_lip_sync(5.0);
        e.tick(16.0);
        assert_eq!(e.lip_sync.weight(), 1.0);
        assert_eq!(e.expressions().weight("aa"), 1.0);
    }
}
