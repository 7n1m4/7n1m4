// SPDX-License-Identifier: MIT
//! Direct C-ABI tests for cpp/spine_shell.cpp (airi_spine_*), no GPU/assets.
//! Expected values are the constants/guards read from spine_shell.cpp:
//! defaults speed=1 scale=1 lip=0, speed clamp [0,16], scale [0.1,4],
//! lip [0,1], load guard error "airi_spine_load: null argument".

// Anchor: pulling in the rlib keeps cargo's native link directives
// (airi_render_backends / airi_spine_cpp staticlibs from build.rs) on the
// link line so the airi_spine_* symbols below resolve against the real
// C++ objects, exactly as spine_native_test.rs does via anima_render.
#[allow(unused_imports)]
use anima_render as _;

use std::ffi::{c_char, c_int, CStr, CString};

#[repr(C)]
struct Session {
    _p: [u8; 0],
}
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct Vertex {
    x: f32,
    y: f32,
    u: f32,
    v: f32,
}
#[repr(C)]
#[derive(Debug, Default)]
struct Draw {
    page_index: i32,
    blend_mode: i32,
    alpha: f32,
    vertex_offset: u32,
    vertex_count: u32,
    index_offset: u32,
    index_count: u32,
}

unsafe extern "C" {
    fn airi_spine_create() -> *mut Session;
    fn airi_spine_destroy(s: *mut Session);
    fn airi_spine_load(
        s: *mut Session,
        skel: *const u8,
        len: usize,
        bin: c_int,
        atlas: *const c_char,
        alen: usize,
    ) -> i32;
    fn airi_spine_last_error(s: *mut Session) -> *const c_char;
    fn airi_spine_version(s: *mut Session) -> *const c_char;
    fn airi_spine_bounds(s: *mut Session, x: *mut f32, y: *mut f32, w: *mut f32, h: *mut f32);
    fn airi_spine_skin_count(s: *mut Session) -> usize;
    fn airi_spine_skin_name(s: *mut Session, i: usize) -> *const c_char;
    fn airi_spine_set_skin(s: *mut Session, n: *const c_char) -> i32;
    fn airi_spine_animation_count(s: *const Session) -> usize;
    fn airi_spine_animation_name(s: *const Session, i: usize) -> *const c_char;
    fn airi_spine_has_animation(s: *const Session, n: *const c_char) -> c_int;
    fn airi_spine_set_animation_speed(s: *mut Session, v: f32);
    fn airi_spine_get_animation_speed(s: *const Session) -> f32;
    fn airi_spine_set_render_scale(s: *mut Session, v: f32);
    fn airi_spine_get_render_scale(s: *const Session) -> f32;
    fn airi_spine_set_animation(s: *mut Session, t: usize, n: *const c_char, loop_: i32) -> i32;
    fn airi_spine_set_empty_animation(s: *mut Session, t: usize, d: f32);
    fn airi_spine_set_default_mix(s: *mut Session, v: f32);
    fn airi_spine_set_lip_sync(s: *mut Session, v: f32);
    fn airi_spine_set_mouth_slot(s: *mut Session, n: *const c_char);
    fn airi_spine_get_lip_sync(s: *mut Session) -> f32;
    fn airi_spine_update(s: *mut Session, d: f32);
    fn airi_spine_page_count(s: *mut Session) -> usize;
    fn airi_spine_page_image(s: *mut Session, i: usize) -> *const c_char;
    fn airi_spine_page_pma(s: *mut Session, i: usize) -> i32;
    fn airi_spine_page_size(s: *mut Session, i: usize, w: *mut u32, h: *mut u32);
    fn airi_spine_draw_counts(s: *mut Session, v: *mut usize, i: *mut usize, d: *mut usize);
    fn airi_spine_collect_draws(
        s: *mut Session,
        v: *mut Vertex,
        vc: usize,
        idx: *mut u16,
        ic: usize,
        d: *mut Draw,
        dc: usize,
    ) -> i32;
}

struct Guard(*mut Session);
impl Guard {
    fn new() -> Self {
        let p = unsafe { airi_spine_create() };
        assert!(!p.is_null());
        Self(p)
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        unsafe { airi_spine_destroy(self.0) }
    }
}
fn txt(p: *const c_char) -> String {
    assert!(!p.is_null());
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}
fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}

const ATLAS: &str =
    "synthetic.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\nbody\nbounds:0,0,32,32\n";
const SKEL: &str = r#"{
 "skeleton":{"hash":"synthetic","spine":"4.2.18","x":-16,"y":-16,"width":32,"height":32,"fps":30,"images":"./"},
 "bones":[{ "name":"root"}],
 "slots":[{ "name":"body","bone":"root","attachment":"body"}],
 "skins":[{ "name":"default","attachments":{"body":{"body":{"width":32,"height":32,"x":0,"y":0}}}}],
 "animations":{"idle":{"bones":{"root":{"rotate":[{"time":0,"value":0},{"time":1,"value":10}]}}},
               "happy":{"bones":{"root":{"rotate":[{"time":0,"value":0},{"time":0.5,"value":20}]}}}}
}"#;

fn loaded() -> Guard {
    let g = Guard::new();
    let rc = unsafe {
        airi_spine_load(
            g.0,
            SKEL.as_ptr(),
            SKEL.len(),
            0,
            ATLAS.as_ptr().cast(),
            ATLAS.len(),
        )
    };
    assert_eq!(
        rc,
        1,
        "load failed: {}",
        txt(unsafe { airi_spine_last_error(g.0) })
    );
    g
}

#[test]
fn null_session_getters_return_documented_defaults() {
    unsafe {
        assert_eq!(airi_spine_get_animation_speed(std::ptr::null()), 1.0);
        assert_eq!(airi_spine_get_render_scale(std::ptr::null()), 1.0);
        assert_eq!(airi_spine_get_lip_sync(std::ptr::null_mut()), 0.0);
        assert_eq!(txt(airi_spine_last_error(std::ptr::null_mut())), "");
        assert_eq!(txt(airi_spine_version(std::ptr::null_mut())), "");
        assert_eq!(airi_spine_skin_count(std::ptr::null_mut()), 0);
        assert_eq!(airi_spine_animation_count(std::ptr::null()), 0);
        assert_eq!(airi_spine_page_count(std::ptr::null_mut()), 0);
        assert_eq!(txt(airi_spine_skin_name(std::ptr::null_mut(), 0)), "");
        assert_eq!(txt(airi_spine_animation_name(std::ptr::null(), 0)), "");
        assert_eq!(txt(airi_spine_page_image(std::ptr::null_mut(), 0)), "");
        assert_eq!(airi_spine_page_pma(std::ptr::null_mut(), 0), 0);
        assert_eq!(
            airi_spine_has_animation(std::ptr::null(), c("idle").as_ptr()),
            0
        );
        assert_eq!(
            airi_spine_set_skin(std::ptr::null_mut(), c("default").as_ptr()),
            0
        );
        assert_eq!(
            airi_spine_set_animation(std::ptr::null_mut(), 0, c("idle").as_ptr(), 1),
            0
        );
        assert_eq!(
            airi_spine_load(
                std::ptr::null_mut(),
                SKEL.as_ptr(),
                SKEL.len(),
                0,
                ATLAS.as_ptr().cast(),
                ATLAS.len()
            ),
            0
        );
    }
}

#[test]
fn null_session_setters_and_destroy_are_safe_noops() {
    unsafe {
        // Every void setter + bounds with null out-pointers: must not crash,
        // and null getters afterwards still report the cpp defaults.
        airi_spine_destroy(std::ptr::null_mut());
        airi_spine_set_animation_speed(std::ptr::null_mut(), 3.0);
        airi_spine_set_render_scale(std::ptr::null_mut(), 2.0);
        airi_spine_set_lip_sync(std::ptr::null_mut(), 0.5);
        airi_spine_set_mouth_slot(std::ptr::null_mut(), c("mouth").as_ptr());
        airi_spine_set_mouth_slot(std::ptr::null_mut(), std::ptr::null());
        airi_spine_set_empty_animation(std::ptr::null_mut(), 0, 0.2);
        airi_spine_set_default_mix(std::ptr::null_mut(), 0.2);
        airi_spine_update(std::ptr::null_mut(), 0.016);
        airi_spine_bounds(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        let (mut v, mut i, mut d) = (9usize, 9usize, 9usize);
        airi_spine_draw_counts(std::ptr::null_mut(), &mut v, &mut i, &mut d);
        assert_eq!((v, i, d), (0, 0, 0));
        assert_eq!(airi_spine_get_animation_speed(std::ptr::null()), 1.0);
        assert_eq!(airi_spine_get_render_scale(std::ptr::null()), 1.0);
        assert_eq!(airi_spine_get_lip_sync(std::ptr::null_mut()), 0.0);
    }
}

#[test]
fn fresh_session_defaults_counts_and_bounds() {
    let g = Guard::new();
    unsafe {
        assert_eq!(airi_spine_get_animation_speed(g.0), 1.0);
        assert_eq!(airi_spine_get_render_scale(g.0), 1.0);
        assert_eq!(airi_spine_get_lip_sync(g.0), 0.0);
        assert_eq!(txt(airi_spine_version(g.0)), "");
        assert_eq!(txt(airi_spine_last_error(g.0)), "");
        assert_eq!(airi_spine_skin_count(g.0), 0);
        assert_eq!(airi_spine_animation_count(g.0), 0);
        assert_eq!(airi_spine_page_count(g.0), 0);
        let (mut x, mut y, mut w, mut h) = (7.0f32, 7.0f32, 7.0f32, 7.0f32);
        airi_spine_bounds(g.0, &mut x, &mut y, &mut w, &mut h);
        assert_eq!((x, y, w, h), (0.0, 0.0, 0.0, 0.0));
        // page_size always zeroes outs first, even with no atlas/OOR or null outs.
        let (mut pw, mut ph) = (99u32, 99u32);
        airi_spine_page_size(g.0, 0, &mut pw, &mut ph);
        assert_eq!((pw, ph), (0, 0));
        airi_spine_page_size(g.0, 0, std::ptr::null_mut(), std::ptr::null_mut());
        airi_spine_page_size(std::ptr::null_mut(), 3, &mut pw, &mut ph);
        assert_eq!((pw, ph), (0, 0));
        // Empty draws collect successfully (0 <= caps) on a fresh session.
        assert_eq!(
            airi_spine_collect_draws(
                g.0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0
            ),
            1
        );
    }
}

#[test]
fn load_null_arguments_fail_with_exact_error() {
    let g = Guard::new();
    unsafe {
        let cases: [*mut Session; 1] = [g.0];
        let _ = cases;
        // null skel
        assert_eq!(
            airi_spine_load(
                g.0,
                std::ptr::null(),
                10,
                0,
                ATLAS.as_ptr().cast(),
                ATLAS.len()
            ),
            0
        );
        assert_eq!(
            txt(airi_spine_last_error(g.0)),
            "airi_spine_load: null argument"
        );
        // zero skel_len
        assert_eq!(
            airi_spine_load(g.0, SKEL.as_ptr(), 0, 0, ATLAS.as_ptr().cast(), ATLAS.len()),
            0
        );
        assert_eq!(
            txt(airi_spine_last_error(g.0)),
            "airi_spine_load: null argument"
        );
        // null atlas
        assert_eq!(
            airi_spine_load(
                g.0,
                SKEL.as_ptr(),
                SKEL.len(),
                0,
                std::ptr::null(),
                ATLAS.len()
            ),
            0
        );
        assert_eq!(
            txt(airi_spine_last_error(g.0)),
            "airi_spine_load: null argument"
        );
        assert_eq!(airi_spine_skin_count(g.0), 0);
    }
}

#[test]
fn load_empty_atlas_fails_no_regions() {
    let g = Guard::new();
    unsafe {
        assert_eq!(
            airi_spine_load(g.0, SKEL.as_ptr(), SKEL.len(), 0, ATLAS.as_ptr().cast(), 0),
            0
        );
        assert_eq!(
            txt(airi_spine_last_error(g.0)),
            "atlas parsed but contains no regions"
        );
        assert_eq!(airi_spine_page_count(g.0), 0);
    }
}

#[test]
fn speed_scale_lip_roundtrips_and_clamps() {
    let g = Guard::new();
    unsafe {
        airi_spine_set_animation_speed(g.0, 2.5);
        assert_eq!(airi_spine_get_animation_speed(g.0), 2.5);
        airi_spine_set_animation_speed(g.0, -1.0);
        assert_eq!(airi_spine_get_animation_speed(g.0), 0.0);
        airi_spine_set_animation_speed(g.0, 100.0);
        assert_eq!(airi_spine_get_animation_speed(g.0), 16.0);
        airi_spine_set_animation_speed(g.0, f32::NAN);
        assert_eq!(airi_spine_get_animation_speed(g.0), 16.0);
        airi_spine_set_animation_speed(g.0, f32::INFINITY);
        assert_eq!(airi_spine_get_animation_speed(g.0), 16.0);

        airi_spine_set_render_scale(g.0, 0.5);
        assert_eq!(airi_spine_get_render_scale(g.0), 0.5);
        airi_spine_set_render_scale(g.0, 0.0);
        assert_eq!(airi_spine_get_render_scale(g.0), 0.1);
        airi_spine_set_render_scale(g.0, 99.0);
        assert_eq!(airi_spine_get_render_scale(g.0), 4.0);
        airi_spine_set_render_scale(g.0, f32::NAN);
        assert_eq!(airi_spine_get_render_scale(g.0), 4.0);

        airi_spine_set_lip_sync(g.0, 0.75);
        assert_eq!(airi_spine_get_lip_sync(g.0), 0.75);
        airi_spine_set_lip_sync(g.0, -0.5);
        assert_eq!(airi_spine_get_lip_sync(g.0), 0.0);
        airi_spine_set_lip_sync(g.0, 2.0);
        assert_eq!(airi_spine_get_lip_sync(g.0), 1.0);
    }
}

#[test]
fn loaded_session_metadata_bounds_skins_animations() {
    let g = loaded();
    unsafe {
        assert_eq!(txt(airi_spine_version(g.0)), "4.2.18");
        assert_eq!(txt(airi_spine_last_error(g.0)), "");
        let (mut x, mut y, mut w, mut h) = (0f32, 0f32, 0f32, 0f32);
        airi_spine_bounds(g.0, &mut x, &mut y, &mut w, &mut h);
        assert_eq!((x, y, w, h), (-16.0, -16.0, 32.0, 32.0));
        assert_eq!(airi_spine_skin_count(g.0), 1);
        assert_eq!(txt(airi_spine_skin_name(g.0, 0)), "default");
        assert_eq!(txt(airi_spine_skin_name(g.0, 1)), "");
        assert_eq!(txt(airi_spine_skin_name(g.0, usize::MAX)), "");
        assert_eq!(airi_spine_animation_count(g.0), 2);
        let names: Vec<String> = (0..2)
            .map(|i| txt(airi_spine_animation_name(g.0, i)))
            .collect();
        assert!(
            names.contains(&"idle".to_string()) && names.contains(&"happy".to_string()),
            "{names:?}"
        );
        assert_eq!(txt(airi_spine_animation_name(g.0, 2)), "");
    }
}

#[test]
fn has_animation_exact_case_insensitive_and_guards() {
    let g = loaded();
    unsafe {
        assert_eq!(airi_spine_has_animation(g.0, c("idle").as_ptr()), 1);
        assert_eq!(airi_spine_has_animation(g.0, c("HAPPY").as_ptr()), 1);
        assert_eq!(airi_spine_has_animation(g.0, c("HaPpY").as_ptr()), 1);
        assert_eq!(airi_spine_has_animation(g.0, c("nope").as_ptr()), 0);
        assert_eq!(airi_spine_has_animation(g.0, c("").as_ptr()), 0);
        assert_eq!(airi_spine_has_animation(g.0, std::ptr::null()), 0);
    }
}

#[test]
fn set_skin_and_set_animation_success_unknown_and_null() {
    let g = loaded();
    unsafe {
        assert_eq!(airi_spine_set_skin(g.0, c("default").as_ptr()), 1);
        assert_eq!(airi_spine_set_skin(g.0, c("missing").as_ptr()), 0);
        assert_eq!(airi_spine_set_skin(g.0, std::ptr::null()), 0);
        assert_eq!(airi_spine_set_animation(g.0, 0, c("idle").as_ptr(), 1), 1);
        assert_eq!(airi_spine_set_animation(g.0, 1, c("happy").as_ptr(), 0), 1);
        assert_eq!(
            airi_spine_set_animation(g.0, 0, c("missing").as_ptr(), 1),
            0
        );
        // set_animation is exact-name only (unlike has_animation's fallback).
        assert_eq!(airi_spine_set_animation(g.0, 0, c("IDLE").as_ptr(), 1), 0);
        assert_eq!(airi_spine_set_animation(g.0, 0, std::ptr::null(), 1), 0);
        // Void state setters on loaded session must not crash / disturb getters.
        airi_spine_set_empty_animation(g.0, 0, 0.1);
        airi_spine_set_default_mix(g.0, 0.3);
        airi_spine_set_mouth_slot(g.0, std::ptr::null());
        airi_spine_update(g.0, 0.05);
        assert_eq!(airi_spine_get_animation_speed(g.0), 1.0);
    }
}

#[test]
fn loaded_pages_image_pma_size_and_out_of_range() {
    let g = loaded();
    unsafe {
        assert_eq!(airi_spine_page_count(g.0), 1);
        assert_eq!(txt(airi_spine_page_image(g.0, 0)), "synthetic.png");
        assert_eq!(txt(airi_spine_page_image(g.0, 1)), "");
        assert_eq!(airi_spine_page_pma(g.0, 0), 0); // RGBA8888 atlas has no pma block
        assert_eq!(airi_spine_page_pma(g.0, 1), 0);
        assert_eq!(airi_spine_page_pma(g.0, usize::MAX), 0);
        let (mut w, mut h) = (9u32, 9u32);
        airi_spine_page_size(g.0, 0, &mut w, &mut h);
        assert_eq!((w, h), (32, 32));
        airi_spine_page_size(g.0, 1, &mut w, &mut h);
        assert_eq!((w, h), (0, 0));
        airi_spine_page_size(g.0, 0, std::ptr::null_mut(), std::ptr::null_mut());
    }
}

#[test]
fn loaded_draw_counts_and_collect_caps() {
    let g = loaded();
    unsafe {
        // Region attachment "body": one quad [BR,BL,UL,UR], tris [0,1,2,2,3,0].
        let (mut v, mut i, mut d) = (0usize, 0usize, 0usize);
        airi_spine_draw_counts(g.0, &mut v, &mut i, &mut d);
        assert_eq!((v, i, d), (4, 6, 1));
        airi_spine_draw_counts(
            g.0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        let mut verts = [Vertex::default(); 4];
        let mut idx = [0u16; 6];
        let mut draws = [Draw::default(); 1];
        // Undersized caps fail (0) without reporting success.
        assert_eq!(
            airi_spine_collect_draws(
                g.0,
                verts.as_mut_ptr(),
                3,
                idx.as_mut_ptr(),
                6,
                draws.as_mut_ptr(),
                1
            ),
            0
        );
        assert_eq!(
            airi_spine_collect_draws(
                g.0,
                verts.as_mut_ptr(),
                4,
                idx.as_mut_ptr(),
                6,
                draws.as_mut_ptr(),
                1
            ),
            1
        );
        assert_eq!(draws[0].page_index, 0);
        assert_eq!(draws[0].vertex_count, 4);
        assert_eq!(draws[0].index_count, 6);
        assert_eq!(draws[0].vertex_offset, 0);
        assert_eq!(draws[0].index_offset, 0);
        assert!(
            (draws[0].alpha - 1.0).abs() < 1e-6,
            "alpha={}",
            draws[0].alpha
        );
        assert_eq!(idx, [0, 1, 2, 2, 3, 0]);
    }
}
