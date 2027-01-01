// SPDX-License-Identifier: MIT
//! Direct C-ABI tests for `cpp/spine_shell.h` (vendored spine-cpp shell).
//!
//! Every expected value below is taken from the actual guards/defaults in
//! `cpp/spine_shell.cpp`:
//!   * `airi_spine_get_animation_speed(NULL)` -> 1.0f, fresh session -> 1.0f
//!     (struct init `animationSpeed = 1.0f`), clamped to [0, 16], non-finite
//!     input ignored on a live session.
//!   * `airi_spine_get_render_scale(NULL)` -> 1.0f, fresh -> 1.0f
//!     (`renderScale = 1.0f` init), clamped to [0.1, 4], non-finite ignored.
//!   * `airi_spine_get_lip_sync(NULL)` -> 0.0f, fresh -> 0.0f (`lipSync = 0.0f`
//!     init), clamped to [0, 1].
//!   * counts return 0 and name getters return "" for NULL sessions and for
//!     sessions with no skeleton loaded; `airi_spine_bounds(NULL, ...)`
//!     returns without writing.
//!   * `airi_spine_page_size` zeroes both out-params BEFORE its NULL guard,
//!     so even a NULL session yields (0, 0).

// Anchor: pulling in the rlib keeps cargo's native link directives
// (airi_render_backends / airi_spine_cpp staticlibs from build.rs) on the
// link line so the airi_spine_* symbols below resolve against the real
// C++ objects, exactly as spine_native_test.rs does via anima_render.
#[allow(unused_imports)]
use anima_render as _;

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_float, c_int};

/// Opaque session handle, mirroring `src/spine/session.rs`.
#[repr(C)]
struct airi_spine_session {
    _private: [u8; 0],
}

type Session = *mut airi_spine_session;
const NULL_SESSION: Session = std::ptr::null_mut();

extern "C" {
    fn airi_spine_create() -> Session;
    fn airi_spine_destroy(session: Session);
    fn airi_spine_bounds(
        session: Session,
        x: *mut c_float,
        y: *mut c_float,
        width: *mut c_float,
        height: *mut c_float,
    );
    fn airi_spine_skin_count(session: Session) -> usize;
    fn airi_spine_set_skin(session: Session, name: *const c_char) -> c_int;
    fn airi_spine_animation_count(session: Session) -> usize;
    fn airi_spine_has_animation(session: Session, name: *const c_char) -> c_int;
    fn airi_spine_set_animation_speed(session: Session, speed: c_float);
    fn airi_spine_get_animation_speed(session: Session) -> c_float;
    fn airi_spine_set_render_scale(session: Session, scale: c_float);
    fn airi_spine_get_render_scale(session: Session) -> c_float;
    fn airi_spine_set_animation(
        session: Session,
        track: usize,
        name: *const c_char,
        loop_: c_int,
    ) -> c_int;
    fn airi_spine_set_empty_animation(session: Session, track: usize, mix_duration: c_float);
    fn airi_spine_set_default_mix(session: Session, seconds: c_float);
    fn airi_spine_set_lip_sync(session: Session, weight: c_float);
    fn airi_spine_set_mouth_slot(session: Session, name: *const c_char);
    fn airi_spine_get_lip_sync(session: Session) -> c_float;
    fn airi_spine_update(session: Session, delta_seconds: c_float);
    fn airi_spine_page_count(session: Session) -> usize;
    fn airi_spine_page_pma(session: Session, index: usize) -> c_int;
    fn airi_spine_page_size(
        session: Session,
        index: usize,
        out_width: *mut u32,
        out_height: *mut u32,
    );
}

fn fresh_session() -> Session {
    let s = unsafe { airi_spine_create() };
    assert!(!s.is_null(), "airi_spine_create must never return NULL");
    s
}

fn cstr(s: &str) -> CString {
    CString::new(s).unwrap()
}

#[test]
fn null_session_getters_return_documented_defaults() {
    // C++ ternaries: animationSpeed/renderScale default 1.0f, lipSync 0.0f.
    assert_eq!(unsafe { airi_spine_get_animation_speed(NULL_SESSION) }, 1.0);
    assert_eq!(unsafe { airi_spine_get_render_scale(NULL_SESSION) }, 1.0);
    assert_eq!(unsafe { airi_spine_get_lip_sync(NULL_SESSION) }, 0.0);
}

#[test]
fn null_session_counts_and_lookups_are_empty_not_crash() {
    let name = cstr("default");
    assert_eq!(unsafe { airi_spine_skin_count(NULL_SESSION) }, 0);
    assert_eq!(unsafe { airi_spine_animation_count(NULL_SESSION) }, 0);
    assert_eq!(unsafe { airi_spine_page_count(NULL_SESSION) }, 0);
    assert_eq!(unsafe { airi_spine_page_pma(NULL_SESSION, 0) }, 0);
    // !session / !skeletonData guards return 0.
    assert_eq!(
        unsafe { airi_spine_set_skin(NULL_SESSION, name.as_ptr()) },
        0
    );
    assert_eq!(
        unsafe { airi_spine_has_animation(NULL_SESSION, name.as_ptr()) },
        0
    );
    assert_eq!(
        unsafe { airi_spine_set_animation(NULL_SESSION, 0, name.as_ptr(), 1) },
        0
    );
}

#[test]
fn null_session_mutators_are_noops_and_do_not_change_defaults() {
    let live = fresh_session();
    let settings = || unsafe {
        (
            airi_spine_get_animation_speed(live),
            airi_spine_get_render_scale(live),
            airi_spine_get_lip_sync(live),
        )
    };
    unsafe {
        airi_spine_set_animation_speed(live, 2.5);
        airi_spine_set_render_scale(live, 1.5);
        airi_spine_set_lip_sync(live, 0.25);
    }
    let before = settings();
    unsafe {
        airi_spine_set_animation_speed(NULL_SESSION, 3.0);
        airi_spine_set_render_scale(NULL_SESSION, 2.0);
        airi_spine_set_lip_sync(NULL_SESSION, 0.9);
        airi_spine_set_mouth_slot(NULL_SESSION, c"mouth".as_ptr());
        airi_spine_set_mouth_slot(NULL_SESSION, std::ptr::null());
        airi_spine_set_empty_animation(NULL_SESSION, 0, 0.2);
        airi_spine_set_default_mix(NULL_SESSION, 0.5);
        airi_spine_update(NULL_SESSION, 1.0 / 60.0);
    }
    let after = settings();
    unsafe { airi_spine_destroy(live) };
    assert_eq!(before, (2.5, 1.5, 0.25));
    assert_eq!(after, before);

    // Getters on NULL still report the C++ ternary defaults.
    assert_eq!(unsafe { airi_spine_get_animation_speed(NULL_SESSION) }, 1.0);
    assert_eq!(unsafe { airi_spine_get_render_scale(NULL_SESSION) }, 1.0);
    assert_eq!(unsafe { airi_spine_get_lip_sync(NULL_SESSION) }, 0.0);
}

#[test]
fn destroy_null_is_safe() {
    unsafe { airi_spine_destroy(NULL_SESSION) };
}

#[test]
fn fresh_session_defaults_match_struct_initializers() {
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Vertex {
        x: f32,
        y: f32,
        u: f32,
        v: f32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Draw {
        page_index: i32,
        blend_mode: i32,
        alpha: f32,
        vertex_offset: u32,
        vertex_count: u32,
        index_offset: u32,
        index_count: u32,
    }

    extern "C" {
        fn airi_spine_load(
            session: Session,
            skel: *const u8,
            skel_len: usize,
            skel_is_binary: i32,
            atlas_text: *const c_char,
            atlas_len: usize,
        ) -> i32;
        fn airi_spine_draw_counts(
            session: Session,
            vertices: *mut usize,
            indices: *mut usize,
            draws: *mut usize,
        );
        fn airi_spine_collect_draws(
            session: Session,
            vertices: *mut Vertex,
            vertex_cap: usize,
            indices: *mut u16,
            index_cap: usize,
            draws: *mut Draw,
            draw_cap: usize,
        ) -> i32;
    }

    struct Guard(Session);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe { airi_spine_destroy(self.0) };
        }
    }

    let s = fresh_session();
    let _guard = Guard(s);
    // Struct init: animationSpeed=1, renderScale=1, lipSync=0, bounds=0.
    assert_eq!(unsafe { airi_spine_get_animation_speed(s) }, 1.0);
    assert_eq!(unsafe { airi_spine_get_render_scale(s) }, 1.0);
    assert_eq!(unsafe { airi_spine_get_lip_sync(s) }, 0.0);
    assert_eq!(unsafe { airi_spine_skin_count(s) }, 0);
    assert_eq!(unsafe { airi_spine_animation_count(s) }, 0);
    assert_eq!(unsafe { airi_spine_page_count(s) }, 0);
    let (mut x, mut y, mut w, mut h) = (-1.0f32, -2.0f32, -3.0f32, -4.0f32);
    unsafe { airi_spine_bounds(s, &mut x, &mut y, &mut w, &mut h) };
    assert_eq!((x, y, w, h), (0.0, 0.0, 0.0, 0.0));

    let skeleton = br#"{
        "skeleton":{"spine":"4.2.18","x":-16,"y":-16,"width":32,"height":32},
        "bones":[{"name":"root"}],
        "slots":[{"name":"body","bone":"root","attachment":"body"}],
        "skins":[{"name":"default","attachments":{"body":{"body":{"width":32,"height":32}}}}],
        "animations":{"slide":{"bones":{"root":{"translate":[
            {"time":0,"x":0,"y":0}, {"time":1,"x":8,"y":-4}
        ]}}}}
    }"#;
    let atlas =
        b"page.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,32,32\n";
    let loaded = unsafe {
        airi_spine_load(
            s,
            skeleton.as_ptr(),
            skeleton.len(),
            0,
            atlas.as_ptr().cast(),
            atlas.len(),
        )
    };
    assert_eq!(loaded, 1);
    unsafe { airi_spine_bounds(s, &mut x, &mut y, &mut w, &mut h) };
    assert_eq!((x, y, w, h), (-16.0, -16.0, 32.0, 32.0));
    assert_eq!(
        unsafe { airi_spine_set_animation(s, 0, c"slide".as_ptr(), 0) },
        1
    );

    let pose = |dt| {
        let (mut nv, mut ni, mut nd) = (0, 0, 0);
        unsafe {
            airi_spine_update(s, dt);
            airi_spine_draw_counts(s, &mut nv, &mut ni, &mut nd);
        }
        assert_eq!((nv, ni, nd), (4, 6, 1));
        let mut vertices = [Vertex::default(); 4];
        let mut indices = [0u16; 6];
        let mut draws = [Draw::default()];
        let collected = unsafe {
            airi_spine_collect_draws(
                s,
                vertices.as_mut_ptr(),
                vertices.len(),
                indices.as_mut_ptr(),
                indices.len(),
                draws.as_mut_ptr(),
                draws.len(),
            )
        };
        assert_eq!(collected, 1);
        vertices
    };
    let start = pose(0.0);
    let quarter = pose(0.25);
    for (i, (a, b)) in start.iter().zip(quarter).enumerate() {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        assert!(
            (dx - 2.0).abs() <= 1e-4 && (dy + 1.0).abs() <= 1e-4,
            "vertex {i} moved by ({dx}, {dy}), expected (2, -1)"
        );
    }
}

#[test]
fn bounds_with_null_session_leaves_out_params_untouched() {
    // C++: `if (!session) return;` precedes every out-param write.
    let (mut x, mut y, mut w, mut h) = (1.5f32, 2.5f32, 3.5f32, 4.5f32);
    unsafe { airi_spine_bounds(NULL_SESSION, &mut x, &mut y, &mut w, &mut h) };
    assert_eq!((x, y, w, h), (1.5, 2.5, 3.5, 4.5));
    // Null out-param pointers on a live session are skipped per-param.
    let s = fresh_session();
    unsafe {
        airi_spine_bounds(
            s,
            std::ptr::null_mut(),
            &mut y,
            std::ptr::null_mut(),
            &mut h,
        )
    };
    assert_eq!((y, h), (0.0, 0.0));
    unsafe { airi_spine_destroy(s) };
}

#[test]
fn animation_speed_and_render_scale_clamp_and_ignore_non_finite() {
    let s = fresh_session();
    unsafe {
        airi_spine_set_animation_speed(s, -5.0);
        assert_eq!(airi_spine_get_animation_speed(s), 0.0);
        airi_spine_set_animation_speed(s, 99.0);
        assert_eq!(airi_spine_get_animation_speed(s), 16.0);
        airi_spine_set_animation_speed(s, 2.5);
        assert_eq!(airi_spine_get_animation_speed(s), 2.5);
        // !isfinite guard: previous value preserved.
        airi_spine_set_animation_speed(s, f32::NAN);
        assert_eq!(airi_spine_get_animation_speed(s), 2.5);
        airi_spine_set_animation_speed(s, f32::INFINITY);
        assert_eq!(airi_spine_get_animation_speed(s), 2.5);

        airi_spine_set_render_scale(s, 0.0);
        assert_eq!(airi_spine_get_render_scale(s), 0.1);
        airi_spine_set_render_scale(s, 100.0);
        assert_eq!(airi_spine_get_render_scale(s), 4.0);
        airi_spine_set_render_scale(s, f32::NEG_INFINITY);
        assert_eq!(airi_spine_get_render_scale(s), 4.0);
    }
    unsafe { airi_spine_destroy(s) };
}

#[test]
fn lip_sync_clamps_to_unit_interval() {
    let s = fresh_session();
    unsafe {
        airi_spine_set_lip_sync(s, -1.0);
        assert_eq!(airi_spine_get_lip_sync(s), 0.0);
        airi_spine_set_lip_sync(s, 2.0);
        assert_eq!(airi_spine_get_lip_sync(s), 1.0);
        airi_spine_set_lip_sync(s, 0.25);
        assert_eq!(airi_spine_get_lip_sync(s), 0.25);
    }
    unsafe { airi_spine_destroy(s) };
}

#[test]
fn empty_and_null_names_fail_lookups_on_fresh_session() {
    let s = fresh_session();
    let empty = cstr("");
    let walk = cstr("walk");
    unsafe {
        // has_animation: !name || !*name -> 0; no skeletonData -> 0.
        assert_eq!(airi_spine_has_animation(s, empty.as_ptr()), 0);
        assert_eq!(airi_spine_has_animation(s, std::ptr::null()), 0);
        assert_eq!(airi_spine_has_animation(s, walk.as_ptr()), 0);
        // set_skin: !skeleton/!skeletonData/!name -> 0.
        assert_eq!(airi_spine_set_skin(s, walk.as_ptr()), 0);
        assert_eq!(airi_spine_set_skin(s, std::ptr::null()), 0);
        // set_animation: !state/!skeletonData/!name -> 0.
        assert_eq!(airi_spine_set_animation(s, 0, walk.as_ptr(), 0), 0);
        assert_eq!(airi_spine_set_animation(s, 0, std::ptr::null(), 1), 0);
        // State-less mutators must be no-ops, not crash, on a fresh session.
        airi_spine_set_empty_animation(s, 0, 0.2);
        airi_spine_set_default_mix(s, 0.5);
        airi_spine_update(s, 1.0 / 60.0);
        airi_spine_update(s, f32::NAN); // isfinite guard inside update
        airi_spine_set_mouth_slot(s, std::ptr::null());
    }
    unsafe { airi_spine_destroy(s) };
}

#[test]
fn page_size_zeroes_out_params_before_null_guard() {
    // C++ writes 0 to both out-params first, then returns on NULL/no atlas.
    let (mut w, mut h) = (777u32, 888u32);
    unsafe { airi_spine_page_size(NULL_SESSION, 0, &mut w, &mut h) };
    assert_eq!((w, h), (0, 0));

    let s = fresh_session();
    let (mut w2, mut h2) = (111u32, 222u32);
    unsafe { airi_spine_page_size(s, 99, &mut w2, &mut h2) };
    assert_eq!((w2, h2), (0, 0));
    assert_eq!(unsafe { airi_spine_page_pma(s, 99) }, 0);
    // Null out-pointers are tolerated.
    unsafe { airi_spine_page_size(s, 0, std::ptr::null_mut(), std::ptr::null_mut()) };
    unsafe { airi_spine_destroy(s) };
}

#[test]
fn last_error_and_version_strings_are_empty_on_null_and_fresh() {
    extern "C" {
        fn airi_spine_load(
            session: Session,
            skel: *const u8,
            skel_len: usize,
            skel_is_binary: i32,
            atlas_text: *const c_char,
            atlas_len: usize,
        ) -> i32;
        fn airi_spine_last_error(session: Session) -> *const c_char;
        fn airi_spine_version(session: Session) -> *const c_char;
    }
    let read = |p: *const c_char| -> String {
        assert!(!p.is_null(), "string getters must return non-null");
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    };
    assert_eq!(read(unsafe { airi_spine_last_error(NULL_SESSION) }), "");
    assert_eq!(read(unsafe { airi_spine_version(NULL_SESSION) }), "");
    let s = fresh_session();
    assert_eq!(read(unsafe { airi_spine_last_error(s) }), "");
    assert_eq!(read(unsafe { airi_spine_version(s) }), "");

    let skeleton = br#"{
        "skeleton":{"hash":"synthetic","spine":"4.2.18","width":32,"height":32},
        "bones":[{"name":"root"}],
        "slots":[{"name":"body","bone":"root","attachment":"body"}],
        "skins":[{"name":"default","attachments":{"body":{"body":{"width":32,"height":32}}}}]
    }"#;
    let atlas =
        b"page.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,32,32\n";
    for (atlas_len, expected_rc, error, version) in [
        (0, 0, "atlas parsed but contains no regions", ""),
        (atlas.len(), 1, "", "4.2.18"),
    ] {
        let rc = unsafe {
            airi_spine_load(
                s,
                skeleton.as_ptr(),
                skeleton.len(),
                0,
                atlas.as_ptr().cast(),
                atlas_len,
            )
        };
        assert_eq!(rc, expected_rc);
        assert_eq!(read(unsafe { airi_spine_last_error(s) }), error);
        assert_eq!(read(unsafe { airi_spine_version(s) }), version);
    }
    unsafe { airi_spine_destroy(s) };
}
