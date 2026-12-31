use super::common::*;

use super::super::*;

const ENC: u8 = ENC_UTF8;

fn w_vertex(buf: &mut Vec<u8>, x: f32, y: f32, z: f32) {
    w_f32(buf, x);
    w_f32(buf, y);
    w_f32(buf, z);
    w_f32(buf, 0.0);
    w_f32(buf, 1.0);
    w_f32(buf, 0.0);
    w_f32(buf, 0.0);
    w_f32(buf, 0.0);
    w_u8(buf, 0); // BDEF1
    w_index_signed(buf, 2, 0); // bone 0 (centre)
    w_f32(buf, 1.0);
}

fn w_bone(buf: &mut Vec<u8>, name: &str, parent: i32, pos: [f32; 3]) {
    w_str(buf, ENC, name);
    w_str(buf, ENC, name);
    for v in pos {
        w_f32(buf, v);
    }
    w_index_signed(buf, 2, parent);
    w_i32(buf, 0);
    w_u16(buf, 0x0002u16 | 0x0010u16);
    for v in [0.0_f32, -1.0, 0.0] {
        w_f32(buf, v);
    }
}

fn w_material(buf: &mut Vec<u8>) {
    w_str(buf, ENC, "body");
    w_str(buf, ENC, "body");
    for v in [0.8_f32, 0.8, 0.8, 1.0] {
        w_f32(buf, v);
    }
    for v in [0.0_f32, 0.0, 0.0] {
        w_f32(buf, v);
    }
    w_f32(buf, 0.0);
    for v in [0.2_f32, 0.2, 0.2] {
        w_f32(buf, v);
    }
    w_u8(buf, 0x10);
    for v in [0.0_f32, 0.0, 0.0, 1.0] {
        w_f32(buf, v);
    }
    w_f32(buf, 1.0);
    w_index_signed(buf, 1, -1);
    w_index_signed(buf, 1, -1);
    w_u8(buf, 0u8);
    w_u8(buf, 0);
    w_index_signed(buf, 1, -1);
    w_str(buf, ENC, "");
    w_u32(buf, 3);
}

fn w_str_raw(buf: &mut Vec<u8>, raw: &[u8]) {
    w_i32(buf, raw.len() as i32);
    buf.extend_from_slice(raw);
}

fn w_vertex_morph(buf: &mut Vec<u8>, name: &str, global: &str, delta: [f32; 3]) {
    w_str(buf, ENC, name);
    w_str(buf, ENC, global);
    w_u8(buf, 4);
    w_u8(buf, anima_mmd::morph_types::VERTEX);
    w_u32(buf, 1);
    w_index_unsigned(buf, 2, 0);
    for v in delta {
        w_f32(buf, v);
    }
}

/// A skinned triangle with independent motion, smile and vowel displacements.
fn build_pmx() -> Vec<u8> {
    let mut buf = base_header(ENC, 0);
    w_names(&mut buf, ENC);
    w_u32(&mut buf, 3);
    w_vertex(&mut buf, -1.0, 0.0, 0.0);
    w_vertex(&mut buf, 1.0, 0.0, 0.0);
    w_vertex(&mut buf, 0.0, 2.0, 0.0);
    w_u32(&mut buf, 3);
    for i in [0_u32, 1, 2] {
        w_index_unsigned(&mut buf, 2, i);
    }
    w_u32(&mut buf, 0); // no textures
    w_u32(&mut buf, 1);
    w_material(&mut buf);
    w_u32(&mut buf, 1);
    w_bone(&mut buf, "センター", -1, [0.0, 0.0, 0.0]);
    w_u32(&mut buf, 8);
    w_vertex_morph(&mut buf, "センター", "centre", [0.0, 0.0, 0.0]);
    w_vertex_morph(&mut buf, "頂点変形", "vertex-deform", [1.0, 0.0, 0.0]);
    w_vertex_morph(&mut buf, "あ", "a", [0.0, 1.0, 0.0]);
    w_vertex_morph(&mut buf, "い", "i", [0.0, 0.8, 0.0]);
    w_vertex_morph(&mut buf, "う", "u", [0.0, 0.6, 0.0]);
    w_vertex_morph(&mut buf, "え", "e", [0.0, 0.4, 0.0]);
    w_vertex_morph(&mut buf, "お", "o", [0.0, 0.2, 0.0]);
    w_vertex_morph(&mut buf, "笑い", "smile", [0.25, 0.0, 0.0]);
    w_u32(&mut buf, 0);
    w_u32(&mut buf, 0);
    w_u32(&mut buf, 0);
    buf
}

/// PMX variant whose `あ` morph name is CP932 bytes under a UTF-8 flag —
/// the mislabeled-Japanese-export case from airi-96gt.
fn build_cp932_pmx() -> Vec<u8> {
    let mut buf = base_header(ENC, 0);
    w_names(&mut buf, ENC);
    w_u32(&mut buf, 3);
    w_vertex(&mut buf, -1.0, 0.0, 0.0);
    w_vertex(&mut buf, 1.0, 0.0, 0.0);
    w_vertex(&mut buf, 0.0, 2.0, 0.0);
    w_u32(&mut buf, 3);
    for i in [0_u32, 1, 2] {
        w_index_unsigned(&mut buf, 2, i);
    }
    w_u32(&mut buf, 0);
    w_u32(&mut buf, 1);
    w_material(&mut buf);
    w_u32(&mut buf, 1);
    w_bone(&mut buf, "センター", -1, [0.0, 0.0, 0.0]);
    w_u32(&mut buf, 1);
    // `あ` in CP932; parser must decode before MorphMixer candidate matching.
    w_str_raw(&mut buf, &[0x82, 0xa0]);
    w_str(&mut buf, ENC, "a");
    w_u8(&mut buf, 4);
    w_u8(&mut buf, anima_mmd::morph_types::VERTEX);
    w_u32(&mut buf, 1);
    w_index_unsigned(&mut buf, 2, 0);
    for v in [0.0_f32, 1.0, 0.0] {
        w_f32(&mut buf, v);
    }
    w_u32(&mut buf, 0);
    w_u32(&mut buf, 0);
    w_u32(&mut buf, 0);
    buf
}

fn w_bone_key(buf: &mut Vec<u8>, name: &str, frame: u32, pos: [f32; 3], rot: [f32; 4]) {
    w_fixed(buf, name, 15);
    w_u32(buf, frame);
    for v in pos {
        w_f32(buf, v);
    }
    for v in rot {
        w_f32(buf, v);
    }
    for i in 0..64 {
        buf.push(i as u8);
    }
}

fn w_morph_key(buf: &mut Vec<u8>, name: &str, frame: u32, weight: f32) {
    w_fixed(buf, name, 15);
    w_u32(buf, frame);
    w_f32(buf, weight);
}

/// VMD: centre-bone translation keyed at frames 0/30/60, `頂点変形` weighted
/// at frames 0/30, and a decoy `あ` track AIRI must override.
fn build_vmd() -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"Vocaloid Motion Data 0002\0\0\0\0\0");
    w_fixed(&mut buf, "synthetic", 20);

    let mut bones = Vec::new();
    w_bone_key(
        &mut bones,
        "センター",
        0,
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    );
    w_bone_key(
        &mut bones,
        "センター",
        30,
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 0.0, 1.0],
    );
    w_bone_key(
        &mut bones,
        "センター",
        60,
        [0.0, 0.0, 2.0],
        [0.0, 0.0, 0.0, 1.0],
    );
    w_u32(&mut buf, 3);
    buf.extend_from_slice(&bones);

    let mut morphs = Vec::new();
    w_morph_key(&mut morphs, "頂点変形", 0, 0.0);
    w_morph_key(&mut morphs, "頂点変形", 30, 1.0);
    w_morph_key(&mut morphs, "あ", 0, 1.0);
    w_u32(&mut buf, 3);
    buf.extend_from_slice(&morphs);

    w_u32(&mut buf, 0); // cameras
    w_u32(&mut buf, 0); // lights
    w_u32(&mut buf, 0); // shadows
    buf
}

/// Minimal platform double: mints monotonic ids, counts releases.
struct Harness {
    next: &'static std::sync::atomic::AtomicU32,
    registry: Option<crate::contract::TextureRegistry>,
}

unsafe extern "C" fn register(ctx: *mut std::ffi::c_void, _w: u32, _h: u32) -> u32 {
    let state = unsafe { &*(ctx as *const Harness) };
    state.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
}

unsafe extern "C" fn release(_ctx: *mut std::ffi::c_void, _id: u32) {}

impl Harness {
    fn new() -> Self {
        let raw = Box::into_raw(Box::new(Self {
            next: Box::leak(Box::new(std::sync::atomic::AtomicU32::new(1))),
            registry: None,
        }));
        let registry =
            crate::contract::TextureRegistry::new(register, release, raw as *mut std::ffi::c_void);
        unsafe { (*raw).registry = Some(registry) };
        let next = unsafe { (*raw).next };
        let registry = unsafe { (*raw).registry.take() }.expect("registry present");
        Self {
            next,
            registry: Some(registry),
        }
    }

    fn take(&mut self) -> crate::contract::TextureRegistry {
        self.registry.take().expect("registry taken once")
    }
}

fn load(dir: &std::path::Path) -> (MmdNativeRenderer, crate::contract::airi_render_handle) {
    let pmx = dir.join("model.pmx");
    std::fs::write(&pmx, build_pmx()).expect("write pmx");
    let vmd = dir.join("motion.vmd");
    std::fs::write(&vmd, build_vmd()).expect("write vmd");

    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let (handle, _frame) = renderer
        .load(pmx.to_str().expect("utf-8"))
        .expect("synthetic PMX loads");
    let motion = anima_mmd::VmdMotion::from_path(&vmd).expect("synthetic VMD parses");
    {
        let m = renderer.model_mut(handle).unwrap();
        m.motion = Some(motion);
        // Direct assignment is the non-looping path: sampling past the last
        // key keeps the historical clamp these tests assert.
        m.loop_motion = false;
        m.time_seconds = 0.0;
        m.pose = Pose::default();
        m.tick(0.0);
    }
    (renderer, handle)
}

/// Vertex 0's position at `time_seconds`, reached by 1/30 s ticks from t=0.
/// The 0-dt read does not advance the clock.
fn vertex0_at(
    renderer: &mut MmdNativeRenderer,
    handle: crate::contract::airi_render_handle,
    time_seconds: f32,
) -> [f32; 3] {
    let target = (time_seconds * 30.0).round() as u32;
    let now = (renderer.model(handle).unwrap().time_seconds * 30.0).round() as u32;
    for _ in now..target {
        renderer.render(handle, 1.0 / 30.0).expect("render");
    }
    let frame = renderer.render(handle, 0.0).expect("frame");
    let v = frame.geometry.vertices[0];
    [v.x, v.y, v.z]
}

#[test]
fn vmd_bone_and_morph_keys_sample_at_known_timestamps() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut renderer, handle) = load(dir.path());

    // t=0 (frame 0): rest translation, zero morph weight.
    assert_eq!(renderer.model(handle).unwrap().time_seconds, 0.0);
    assert_eq!(vertex0_at(&mut renderer, handle, 0.0), [-1.0, 0.0, 0.0]);

    // t=1.0 (frame 30): translation +1 z, morph weight 1 (+1 x on vertex 0).
    let at30 = vertex0_at(&mut renderer, handle, 1.0);
    assert!(
        (at30[0] - 0.0).abs() < 1e-5,
        "x = rest -1 + morph +1, got {at30:?}"
    );
    assert!(
        (at30[2] - 1.0).abs() < 1e-5,
        "z = rest 0 + bone +1, got {at30:?}"
    );
    assert!((renderer.model(handle).unwrap().time_seconds - 1.0).abs() < 1e-5);

    // t=2.0 (frame 60): translation +2 z.
    let at60 = vertex0_at(&mut renderer, handle, 2.0);
    assert!((at60[2] - 2.0).abs() < 1e-5, "z = bone +2, got {at60:?}");
    assert!((renderer.model(handle).unwrap().time_seconds - 2.0).abs() < 1e-5);

    // Past the last key clamps (no extrapolation); the clock keeps running.
    let past = vertex0_at(&mut renderer, handle, 3.0);
    assert!((past[2] - 2.0).abs() < 1e-5, "clamped z, got {past:?}");
    assert!((renderer.model(handle).unwrap().time_seconds - 3.0).abs() < 1e-5);
}

#[test]
fn morph_weight_interpolates_and_clamps_past_last_morph_key() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut renderer, handle) = load(dir.path());
    // `頂点変形` is keyed 0 at frame 0 and 1 at frame 30 (delta +1 x on v0).
    let midpoint = vertex0_at(&mut renderer, handle, 0.5);
    assert!(
        midpoint[0] > -1.0 && midpoint[0] < 0.0,
        "x interpolates strictly between rest -1 and morph 1 at frame 15, got {midpoint:?}"
    );
    // Past frame 30 the morph has no later key: weight clamps at 1 even
    // though the bone track keeps advancing to frame 60.
    let past = vertex0_at(&mut renderer, handle, 3.0);
    assert!(
        (past[0] - 0.0).abs() < 1e-5,
        "x = rest -1 + clamped morph 1 past last morph key, got {past:?}"
    );
    assert!((past[2] - 2.0).abs() < 1e-5, "z = bone +2, got {past:?}");
}

#[test]
fn rewind_restores_interpolated_pose() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut renderer, handle) = load(dir.path());

    // Forward to the interpolated midpoint (frame 15, halfway between the
    // frame-0 and frame-30 keys) and capture its pose.
    let midpoint = vertex0_at(&mut renderer, handle, 0.5);
    let rest = [-1.0_f32, 0.0, 0.0];
    let at30 = [0.0_f32, 0.0, 1.0];
    assert_ne!(midpoint, rest, "midpoint must move from the rest pose");
    assert!(
        midpoint[2] > rest[2] && midpoint[2] < at30[2],
        "midpoint z must interpolate strictly between keys, got {midpoint:?}"
    );

    // Continue to the end key (frame 60).
    let end = vertex0_at(&mut renderer, handle, 2.0);
    assert!((end[2] - 2.0).abs() < 1e-5, "end z = bone +2, got {end:?}");
    assert_ne!(end, midpoint, "end pose must differ from midpoint");

    // Rewind: rebinding the motion resets the clock and pose to frame 0.
    let motion =
        anima_mmd::VmdMotion::from_path(dir.path().join("motion.vmd")).expect("VMD parses");
    {
        let m = renderer.model_mut(handle).unwrap();
        m.motion = Some(motion);
        m.loop_motion = false;
        m.time_seconds = 0.0;
        m.pose = Pose::default();
        m.tick(0.0);
    }
    assert_eq!(renderer.model(handle).unwrap().time_seconds, 0.0);

    // Sampling the midpoint again reproduces the identical interpolated pose.
    let rewound = vertex0_at(&mut renderer, handle, 0.5);
    assert_eq!(
        rewound, midpoint,
        "rewound midpoint must match first sample"
    );
}

#[test]
fn cp932_japanese_morph_name_resolves_vowel_slot() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pmx = dir.path().join("model.pmx");
    std::fs::write(&pmx, build_cp932_pmx()).expect("write pmx");
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let (handle, _frame) = renderer
        .load(pmx.to_str().expect("utf-8"))
        .expect("CP932-model loads");
    assert_eq!(renderer.resolved_vowels(handle), vec![MorphSlot::VowelA]);
    renderer.set_lip_sync(handle, 1.0).expect("lip sync");
    assert!(
        (renderer.model(handle).unwrap().weights[slot_index(MorphSlot::VowelA)] - 0.7).abs() < 1e-6
    );
}

#[test]
fn lip_sync_overrides_the_vmd_vowel_track() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut renderer, handle) = load(dir.path());

    // The VMD `あ` track is 1.0 at frame 0, but AIRI owns the slot: with no
    // mouth-open weight the vowel sits at 0.
    assert_eq!(
        renderer.model(handle).unwrap().weights[slot_index(MorphSlot::VowelA)],
        0.0
    );

    renderer.set_lip_sync(handle, 1.0).expect("lip sync");
    assert!(
        (renderer.model(handle).unwrap().weights[slot_index(MorphSlot::VowelA)] - 0.7).abs() < 1e-6
    );
    let frame = renderer.render(handle, 0.0).expect("frame");
    let v = frame.geometry.vertices[0];
    // The `あ` morph offsets vertex 0 by +1 y at weight 0.7.
    assert!((v.y - 0.7).abs() < 1e-5, "y = vowel 0.7, got {v:?}");
}

#[test]
fn vowels_change_the_silhouette_without_displacing_vmd_or_a_smile() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut renderer, handle) = load(dir.path());
    let silhouette = |renderer: &MmdNativeRenderer| {
        renderer
            .model(handle)
            .unwrap()
            .output
            .pixels
            .chunks_exact(4)
            .filter(|pixel| pixel[3] != 0)
            .count()
    };
    renderer
        .set_visemes(handle, [0.0, 0.0, 0.0, 0.0, 0.5])
        .unwrap();
    renderer
        .set_emotion(handle, "happy", "emotion", 1.0, CueStamp::default())
        .unwrap();
    // Halfway through the smile fade, speech must not fade with it.
    let v = renderer.render(handle, 0.2).unwrap().geometry.vertices[0];
    assert!((v.y - 0.1).abs() < 1e-5);
    assert!((v.x - (-1.0 + 0.2 + 0.1)).abs() < 1e-5);

    renderer.set_visemes(handle, [0.0; 5]).unwrap();
    let base = renderer.render(handle, 0.3).unwrap().geometry.vertices[0];
    assert!((base.x - (-1.0 + 0.5 + 0.2)).abs() < 1e-5);
    assert!(base.z > 0.0 && base.z < 1.0);
    assert_eq!(base.y, 0.0);
    let resting = silhouette(&renderer);
    let mut previous = 0;
    for (channel, y) in [0.5, 0.4, 0.3, 0.2, 0.1].into_iter().enumerate() {
        let mut weights = [0.0; 5];
        weights[channel] = 0.5;
        renderer.set_visemes(handle, weights).unwrap();
        let v = renderer.render(handle, 0.0).unwrap().geometry.vertices[0];
        assert_eq!((v.x, v.z), (base.x, base.z));
        assert!((v.y - y).abs() < 1e-5, "channel {channel}: {v:?}");
        let area = silhouette(&renderer);
        assert!(area > previous && area < resting, "channel {channel}");
        previous = area;
    }
    renderer.set_visemes(handle, [0.0; 5]).unwrap();
    let v = renderer.render(handle, 0.0).unwrap().geometry.vertices[0];
    assert_eq!((v.x, v.y, v.z), (base.x, base.y, base.z));
    assert_eq!(silhouette(&renderer), resting);
}

fn load_with_options_json(
    dir: &std::path::Path,
    options_json: &str,
) -> (MmdNativeRenderer, crate::contract::airi_render_handle) {
    let pmx = dir.join("model.pmx");
    std::fs::write(&pmx, build_pmx()).expect("write pmx");
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let (handle, _frame) = renderer
        .load_with_options(pmx.to_str().expect("utf-8"), Some(options_json))
        .expect("synthetic PMX loads with options");
    (renderer, handle)
}

#[test]
fn render_scale_mints_scaled_output_page() {
    for (scale, expected) in [(0.5, 256), (2.0, 1024), (8.0, 2048)] {
        let dir = tempfile::tempdir().expect("temp dir");
        let options = format!(r#"{{"mmdRenderScale": {scale}}}"#);
        let (mut renderer, handle) = load_with_options_json(dir.path(), &options);
        let model = renderer.model(handle).unwrap();
        assert_eq!(model.output_size, expected, "scale {scale}");
        let pages = renderer.pages(handle).expect("pages");
        let output = pages.last().expect("output page");
        assert_eq!((output.width, output.height), (expected, expected));
        assert_eq!(output.pixels.len(), (expected * expected * 4) as usize);
    }
}

#[test]
fn companion_stem_vmd_is_discovered_and_loops() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("model.pmx"), build_pmx()).expect("write pmx");
    std::fs::write(dir.path().join("model.vmd"), build_vmd()).expect("write vmd");
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let (handle, _frame) = renderer
        .load(dir.path().join("model.pmx").to_str().expect("utf-8"))
        .expect("loads");
    let model = renderer.model(handle).unwrap();
    assert!(model.motion.is_some(), "companion <stem>.vmd bound");
    assert!(model.loop_motion);
    assert!(model.idle_animation_enabled);

    // Continuous looping: past the 2 s duration (frame 60) the sample wraps
    // to frame 0 instead of clamping at the last key.
    let end = vertex0_at(&mut renderer, handle, 2.0);
    assert!((end[2] - 2.0).abs() < 1e-5, "end z = bone +2, got {end:?}");
    let wrapped = vertex0_at(&mut renderer, handle, 3.0);
    // t=3.0 wraps to t=1.0 (frame 30: +1 z, morph weight 1 -> +1 x).
    assert!(
        (wrapped[0] - 0.0).abs() < 1e-5 && (wrapped[2] - 1.0).abs() < 1e-5,
        "wrapped pose equals frame 30, got {wrapped:?}"
    );
}

#[test]
fn companion_idle_vmd_is_discovered_case_insensitively() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("model.pmx"), build_pmx()).expect("write pmx");
    std::fs::write(dir.path().join("AAA.vmd"), build_vmd_at_z(3.0)).expect("write fallback");
    std::fs::write(dir.path().join("IDLE.VMD"), build_vmd()).expect("write vmd");
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let (handle, _frame) = renderer
        .load(dir.path().join("model.pmx").to_str().expect("utf-8"))
        .expect("loads");
    let model = renderer.model(handle).unwrap();
    assert!(model.motion.is_some(), "idle.vmd bound");
    assert!(model.loop_motion);

    // IDLE.VMD moves the centre bone and morphs vertex 0; AAA.vmd stays at z=3.
    assert_eq!(vertex0_at(&mut renderer, handle, 0.0), [-1.0, 0.0, 0.0]);
    let keyed = vertex0_at(&mut renderer, handle, 1.0);
    assert!(
        keyed[0].abs() < 1e-5 && (keyed[2] - 1.0).abs() < 1e-5,
        "expected IDLE.VMD frame 30, got {keyed:?}"
    );
    let before_wrap = vertex0_at(&mut renderer, handle, 1.5);
    assert!(
        before_wrap[2] > 1.0 && before_wrap[2] < 2.0,
        "expected motion between frames 30 and 60, got {before_wrap:?}"
    );
    let wrapped = vertex0_at(&mut renderer, handle, 3.0);
    assert!(
        wrapped.iter().zip(keyed).all(|(a, b)| (a - b).abs() < 1e-5),
        "expected the 1s pose {keyed:?} after looping, got {wrapped:?}"
    );
}

#[test]
fn companion_vmd_inside_zip_is_discovered_and_loops() {
    let dir = tempfile::tempdir().expect("temp dir");
    let zip_path = dir.path().join("bundle.zip");
    {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer
            .start_file("model/model.pmx", options)
            .expect("zip pmx");
        writer.write_all(&build_pmx()).expect("zip pmx bytes");
        writer
            .start_file("model/model.vmd", options)
            .expect("zip vmd");
        writer.write_all(&build_vmd()).expect("zip vmd bytes");
        let bytes = writer.finish().expect("finish zip").into_inner();
        std::fs::write(&zip_path, bytes).expect("write zip");
    }
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let cache = dir.path().join("model-cache");
    let (handle, _frame) = renderer
        .load_scoped(zip_path.to_str().expect("utf-8"), None, Some(&cache))
        .expect("zip bundle loads");
    let extracted = cache.read_dir().unwrap().next().unwrap().unwrap().path();
    assert_eq!(
        std::fs::read(extracted.join("model/model.vmd")).unwrap(),
        build_vmd()
    );
    let model = renderer.model(handle).unwrap();
    assert!(model.motion.is_some(), "bundled companion bound");
    assert!(model.loop_motion);
    // Looping holds for the extracted motion too.
    let end = vertex0_at(&mut renderer, handle, 2.0);
    assert!((end[2] - 2.0).abs() < 1e-5, "end z = bone +2, got {end:?}");
    let wrapped = vertex0_at(&mut renderer, handle, 3.0);
    assert!(
        (wrapped[2] - 1.0).abs() < 1e-5,
        "wrapped z = frame 30, got {wrapped:?}"
    );
}

#[test]
fn idle_animation_disabled_suppresses_vmd_but_not_lipsync_or_emotion() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("model.pmx"), build_pmx()).expect("write pmx");
    std::fs::write(dir.path().join("model.vmd"), build_vmd()).expect("write vmd");
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let (handle, _frame) = renderer
        .load_with_options(
            dir.path().join("model.pmx").to_str().expect("utf-8"),
            Some(r#"{"mmdIdleAnimationEnabled": false}"#),
        )
        .expect("loads with idle disabled");
    assert!(
        !renderer.model(handle).unwrap().idle_animation_enabled,
        "idle flag off at load"
    );

    // The VMD pose froze at frame 0: vertex 0 stays at rest x=-1, z=0 even
    // after ticks that would otherwise reach frame 60.
    let frozen = vertex0_at(&mut renderer, handle, 2.0);
    assert_eq!(frozen, [-1.0, 0.0, 0.0], "VMD sampling suppressed");

    // Lip-sync still animates the vowel channel.
    renderer.set_lip_sync(handle, 1.0).expect("lip sync");
    let frame = renderer.render(handle, 0.0).expect("frame");
    let v = frame.geometry.vertices[0];
    assert!((v.y - 0.7).abs() < 1e-5, "lip-sync y = 0.7, got {v:?}");

    // Emotion still cross-fades its slots.
    renderer
        .set_emotion(
            handle,
            "happy",
            "emotion",
            1.0,
            crate::contract::backend::CueStamp::default(),
        )
        .expect("emotion");
    let _ = renderer.render(handle, 1.0).expect("frame");
    assert!(
        renderer.model(handle).unwrap().weights[slot_index(MorphSlot::Smile)] > 0.5,
        "emotion slot faded in"
    );

    // Re-enabling resumes sampling: one tick lands near frame 2 s+ (motion
    // was bound all along, only sampling was gated).
    renderer
        .set_options(handle, Some(r#"{"mmdIdleAnimationEnabled": true}"#))
        .expect("set_options re-enable");
    assert!(renderer.model(handle).unwrap().idle_animation_enabled);
    let resumed = vertex0_at(&mut renderer, handle, 3.0);
    assert!(
        (resumed[2] - 1.0).abs() < 1e-5,
        "resumed sampling wraps past duration to frame 30, got {resumed:?}"
    );
}

/// VMD whose centre bone sits at a constant z offset at every key, so the
/// sampled pose identifies the file regardless of interpolation easing.
fn build_vmd_at_z(z: f32) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"Vocaloid Motion Data 0002\0\0\0\0\0");
    w_fixed(&mut buf, "synthetic", 20);
    w_u32(&mut buf, 2);
    w_bone_key(&mut buf, "センター", 0, [0.0, 0.0, z], [0.0, 0.0, 0.0, 1.0]);
    w_bone_key(
        &mut buf,
        "センター",
        30,
        [0.0, 0.0, z],
        [0.0, 0.0, 0.0, 1.0],
    );
    w_u32(&mut buf, 0); // morphs
    w_u32(&mut buf, 0); // cameras
    w_u32(&mut buf, 0); // lights
    w_u32(&mut buf, 0); // shadows
    buf
}

/// Write only `model.pmx` into `dir` and load it (no companion written yet).
fn load_pmx_only(
    dir: &std::path::Path,
) -> (MmdNativeRenderer, crate::contract::airi_render_handle) {
    std::fs::write(dir.join("model.pmx"), build_pmx()).expect("write pmx");
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let (handle, _frame) = renderer
        .load(dir.join("model.pmx").to_str().expect("utf-8"))
        .expect("synthetic PMX loads");
    (renderer, handle)
}

fn assert_companion_z(
    renderer: &mut MmdNativeRenderer,
    handle: crate::contract::airi_render_handle,
    expected_z: f32,
) {
    let model = renderer.model(handle).unwrap();
    assert!(model.motion.is_some(), "companion bound");
    assert!(model.loop_motion, "companion loops");
    let pos = vertex0_at(renderer, handle, 0.0);
    assert!(
        (pos[2] - expected_z).abs() < 1e-5,
        "winning companion z = {expected_z}, got {pos:?}"
    );
}

#[test]
fn companion_priority_stem_beats_idle_and_sorted() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("model.pmx"), build_pmx()).expect("write pmx");
    std::fs::write(dir.path().join("model.vmd"), build_vmd_at_z(5.0)).expect("write stem vmd");
    std::fs::write(dir.path().join("idle.vmd"), build_vmd_at_z(9.0)).expect("write idle vmd");
    std::fs::write(dir.path().join("aaa.vmd"), build_vmd_at_z(3.0)).expect("write aaa vmd");
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let (handle, _frame) = renderer
        .load(dir.path().join("model.pmx").to_str().expect("utf-8"))
        .expect("loads");
    assert_companion_z(&mut renderer, handle, 5.0);
}

#[test]
fn companion_priority_idle_beats_sorted() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("model.pmx"), build_pmx()).expect("write pmx");
    std::fs::write(dir.path().join("idle.vmd"), build_vmd_at_z(9.0)).expect("write idle vmd");
    std::fs::write(dir.path().join("aaa.vmd"), build_vmd_at_z(3.0)).expect("write aaa vmd");
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let (handle, _frame) = renderer
        .load(dir.path().join("model.pmx").to_str().expect("utf-8"))
        .expect("loads");
    assert_companion_z(&mut renderer, handle, 9.0);
}

#[test]
fn companion_priority_first_sorted_wins() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("model.pmx"), build_pmx()).expect("write pmx");
    std::fs::write(dir.path().join("bbb.vmd"), build_vmd_at_z(7.0)).expect("write bbb vmd");
    std::fs::write(dir.path().join("aaa.vmd"), build_vmd_at_z(3.0)).expect("write aaa vmd");
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let (handle, _frame) = renderer
        .load(dir.path().join("model.pmx").to_str().expect("utf-8"))
        .expect("loads");
    assert_companion_z(&mut renderer, handle, 3.0);
}

#[test]
fn corrupt_companion_vmd_fails_soft_and_renders() {
    // Truncated mid bone-key, and a garbage signature: both must leave the
    // PMX loading cleanly at rest with a shaded output page.
    let truncated = build_vmd()[..100].to_vec();
    let garbage = b"not a vmd file, just bytes padding out to thirty!!".to_vec();
    for companion in [truncated, garbage] {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("model.pmx"), build_pmx()).expect("write pmx");
        std::fs::write(dir.path().join("model.vmd"), &companion).expect("write corrupt vmd");
        let mut harness = Harness::new();
        let mut renderer = MmdNativeRenderer::create(harness.take());
        let (handle, _frame) = renderer
            .load(dir.path().join("model.pmx").to_str().expect("utf-8"))
            .expect("PMX loads despite corrupt companion");
        let model = renderer.model(handle).unwrap();
        assert!(model.motion.is_none(), "corrupt companion ignored");
        assert!(!model.loop_motion);
        assert_eq!(model.output.width, 512);
        assert_eq!(model.output.height, 512);
        assert_eq!(model.output.pixels.len(), 512 * 512 * 4);
        assert!(
            model.output.pixels.iter().any(|byte| *byte != 0),
            "shaded output has non-transparent pixels"
        );
        renderer
            .render(handle, 1.0 / 30.0)
            .expect("renders at rest");
        assert_eq!(
            vertex0_at(&mut renderer, handle, 1.0 / 30.0),
            [-1.0, 0.0, 0.0]
        );
    }
}

fn write_zip(dir: &std::path::Path, entries: &[(&str, &[u8])]) -> std::path::PathBuf {
    use std::io::Write;
    let zip_path = dir.join("bundle.zip");
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        writer.start_file(*name, options).expect("zip member");
        writer.write_all(bytes).expect("zip member bytes");
    }
    let bytes = writer.finish().expect("finish zip").into_inner();
    std::fs::write(&zip_path, bytes).expect("write zip");
    zip_path
}

#[test]
fn zip_with_only_traversal_member_is_rejected_without_escape() {
    let dir = tempfile::tempdir().expect("temp dir");
    let inner = dir.path().join("inner");
    std::fs::create_dir(&inner).expect("inner dir");
    let zip_path = write_zip(&inner, &[("../escape.pmx", &build_pmx())]);
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let err = match renderer.load(zip_path.to_str().expect("utf-8")) {
        Ok(_) => panic!("traversal-only zip must fail loudly"),
        Err(err) => err,
    };
    assert!(err.to_string().contains("no .pmx"), "error: {err}");
    assert!(
        !inner.join("escape.pmx").exists(),
        "no escape beside the zip"
    );
    assert!(
        !dir.path().join("escape.pmx").exists(),
        "no escape above the zip"
    );
}

#[test]
fn zip_without_pmx_is_rejected_loudly() {
    let dir = tempfile::tempdir().expect("temp dir");
    let zip_path = write_zip(dir.path(), &[("readme.txt", b"no model here")]);
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let err = match renderer.load(zip_path.to_str().expect("utf-8")) {
        Ok(_) => panic!("zip without .pmx must fail loudly"),
        Err(err) => err,
    };
    assert!(err.to_string().contains("no .pmx"), "error: {err}");
}

#[test]
fn non_zip_bytes_named_zip_are_rejected_loudly() {
    let dir = tempfile::tempdir().expect("temp dir");
    let zip_path = dir.path().join("bundle.zip");
    std::fs::write(&zip_path, b"this is not a zip archive at all, just text")
        .expect("write corrupt zip");
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let err = match renderer.load(zip_path.to_str().expect("utf-8")) {
        Ok(_) => panic!("non-zip bytes must fail loudly"),
        Err(err) => err,
    };
    assert!(
        err.to_string().contains("not a readable zip"),
        "error: {err}"
    );
}

#[test]
fn render_scale_clamps_and_malformed_falls_back_to_default() {
    for (options, expected) in [
        (r#"{"mmdRenderScale": 0.0}"#, 51),
        (r#"{"mmdRenderScale": -2.0}"#, 51),
        (r#"{"mmdRenderScale": "not-a-number"}"#, 512),
        (r#"{"mmdRenderScale": null}"#, 512),
        ("not json", 512),
    ] {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut renderer, handle) = load_with_options_json(dir.path(), options);
        let model = renderer.model(handle).unwrap();
        assert_eq!(model.output_size, expected, "options {options}");
        assert!(model.idle_animation_enabled, "idle default for {options}");
        let pages = renderer.pages(handle).expect("pages");
        let output = pages.last().expect("output page");
        assert_eq!((output.width, output.height), (expected, expected));
    }
}

#[test]
fn set_options_malformed_and_unrelated_keys_keep_idle_flag() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut renderer, handle) =
        load_with_options_json(dir.path(), r#"{"mmdIdleAnimationEnabled": false}"#);
    assert!(!renderer.model(handle).unwrap().idle_animation_enabled);
    for options in [
        Some("not json"),
        Some(r#"{"unrelated": true}"#),
        Some(r#"{"mmdRenderScale": 2.0}"#),
        Some(r#"{"mmdIdleAnimationEnabled": "yes"}"#),
        None,
    ] {
        renderer
            .set_options(handle, options)
            .expect("set_options ok");
        assert!(
            !renderer.model(handle).unwrap().idle_animation_enabled,
            "flag kept false for {options:?}"
        );
        assert_eq!(
            renderer.model(handle).unwrap().output_size,
            512,
            "render scale is load-time only for {options:?}"
        );
    }
}

#[test]
fn set_options_disabling_idle_mid_run_freezes_then_reenabling_resumes() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("model.pmx"), build_pmx()).expect("write pmx");
    std::fs::write(dir.path().join("model.vmd"), build_vmd()).expect("write vmd");
    let mut harness = Harness::new();
    let mut renderer = MmdNativeRenderer::create(harness.take());
    let (handle, _frame) = renderer
        .load(dir.path().join("model.pmx").to_str().expect("utf-8"))
        .expect("loads");
    // Frame 30 exactly: bone +1 z.
    let at30 = vertex0_at(&mut renderer, handle, 1.0);
    assert!((at30[2] - 1.0).abs() < 1e-5, "at frame 30, got {at30:?}");

    // Disable mid-run: the clock runs on but the sampled pose stays frozen.
    renderer
        .set_options(handle, Some(r#"{"mmdIdleAnimationEnabled": false}"#))
        .expect("disable idle");
    let frozen = vertex0_at(&mut renderer, handle, 2.0);
    assert!(
        (frozen[2] - 1.0).abs() < 1e-5,
        "pose frozen at frame 30, got {frozen:?}"
    );

    // Re-enable: sampling resumes and wraps (duration 2 s) to the midpoint.
    renderer
        .set_options(handle, Some(r#"{"mmdIdleAnimationEnabled": true}"#))
        .expect("re-enable idle");
    let resumed = vertex0_at(&mut renderer, handle, 2.5);
    assert!(
        resumed[2] > 0.1 && resumed[2] < 0.9,
        "resumed pose is the wrapped midpoint, got {resumed:?}"
    );
}

#[test]
fn set_options_on_unknown_or_disposed_handle_errors() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (mut renderer, handle) = load_pmx_only(dir.path());
    let valid = Some(r#"{"mmdIdleAnimationEnabled": false}"#);
    let unknown = crate::contract::airi_render_handle {
        id: 9999,
        texture_id: 0,
    };
    assert!(
        renderer.set_options(unknown, valid).is_err(),
        "never-issued handle must error"
    );
    renderer.dispose(handle).expect("dispose");
    assert!(
        renderer.set_options(handle, valid).is_err(),
        "disposed handle must error"
    );
}
