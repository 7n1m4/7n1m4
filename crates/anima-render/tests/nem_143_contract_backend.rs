//! Deterministic integration tests for `crates/anima-render/src/contract/backend.rs`.
//!
//! Only the exact public exports of the `backend` module are exercised:
//! `BackendKind`, `CueStamp`, `RendererBackend`, plus `airi_render_handle`
//! and `RenderFrame` from sibling contract modules. No private internals or
//! per-OS modules are referenced.

use std::marker::PhantomData;

use anima_render::contract::backend::{BackendKind, CueStamp, RendererBackend};
use anima_render::contract::ffi::airi_render_handle;
use anima_render::contract::frame::RenderFrame;

fn handle(id: u64) -> airi_render_handle {
    airi_render_handle {
        id,
        texture_id: 42,
    }
}

/// A minimal stub that deliberately overrides none of the trait's default
/// methods (`is_available`, `get_emotion`, `load_with_options`, `set_options`)
/// so those defaults are exercised from outside the crate.
struct StubBackend {
    kind_value: BackendKind,
    next_id: u64,
    loaded_paths: Vec<String>,
}

impl StubBackend {
    fn new(kind_value: BackendKind) -> Self {
        Self {
            kind_value,
            next_id: 1,
            loaded_paths: Vec::new(),
        }
    }
}

impl RendererBackend for StubBackend {
    fn kind(&self) -> BackendKind {
        self.kind_value
    }

    fn load(
        &mut self,
        asset_path: &str,
    ) -> anyhow::Result<(airi_render_handle, RenderFrame)> {
        self.loaded_paths.push(asset_path.to_owned());
        let id = self.next_id;
        self.next_id += 1;
        Ok((handle(id), RenderFrame::default()))
    }

    fn pages(
        &mut self,
        _handle: airi_render_handle,
    ) -> anyhow::Result<Vec<anima_render::contract::frame::TexturePayload>> {
        Ok(Vec::new())
    }

    fn render(
        &mut self,
        _handle: airi_render_handle,
        _delta_seconds: f32,
    ) -> anyhow::Result<RenderFrame> {
        Ok(RenderFrame::default())
    }

    fn set_lip_sync(
        &mut self,
        _handle: airi_render_handle,
        _weight: f32,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn set_emotion(
        &mut self,
        _handle: airi_render_handle,
        _tag: &str,
        _kind: &str,
        _intensity: f32,
        _stamp: CueStamp,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn set_ambient_phase(
        &mut self,
        _handle: airi_render_handle,
        _phase: f32,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    fn dispose(&mut self, _handle: airi_render_handle) -> anyhow::Result<()> {
        Ok(())
    }
}

/// RenderKind enum/round-trip: every variant decodes to its frozen wire index
/// and back, with distinct contiguous values.
#[test]
fn backend_kind_wire_round_trip_for_every_variant() {
    let cases = [
        (BackendKind::Vrm, 0),
        (BackendKind::Spine, 1),
        (BackendKind::Mmd, 2),
        (BackendKind::Live2d, 3),
    ];
    for (kind, wire) in cases {
        assert_eq!(kind.to_wire(), wire, "to_wire mismatch for {kind:?}");
        assert_eq!(BackendKind::from_wire(wire), Some(kind), "from_wire mismatch for wire {wire}");
        assert_eq!(BackendKind::from_wire(kind.to_wire()), Some(kind));
    }

    let wires: Vec<i32> = [
        BackendKind::Vrm.to_wire(),
        BackendKind::Spine.to_wire(),
        BackendKind::Mmd.to_wire(),
        BackendKind::Live2d.to_wire(),
    ]
    .into();
    assert_eq!(wires, vec![0, 1, 2, 3]);
}

/// Unknown/unsupported backend errors: `from_wire` rejects every value outside
/// the frozen wire range, including negatives and i32 extremes.
#[test]
fn backend_kind_from_wire_rejects_unknown_indices() {
    for invalid in [-1, -2, -100, i32::MIN, 4, 5, 100, i32::MAX] {
        assert_eq!(
            BackendKind::from_wire(invalid),
            None,
            "from_wire({invalid}) must be None"
        );
    }

    // Boundary: 0 and 3 decode; -1 and 4 do not.
    assert_eq!(BackendKind::from_wire(0), Some(BackendKind::Vrm));
    assert_eq!(BackendKind::from_wire(3), Some(BackendKind::Live2d));
    assert_eq!(BackendKind::from_wire(-1), None);
    assert_eq!(BackendKind::from_wire(4), None);
}

/// Default/fallback capabilities: `is_available` defaults to `true` and
/// `kind()` reports the backend's model kind.
#[test]
fn default_is_available_is_true_and_kind_is_reported() {
    let backend = StubBackend::new(BackendKind::Mmd);
    assert_eq!(backend.kind(), BackendKind::Mmd);
    assert!(backend.is_available());
}

/// Default/fallback capabilities: the default `get_emotion` bails loudly with
/// the not-implemented message instead of fabricating a cue.
#[test]
fn default_get_emotion_bails_with_not_implemented_message() {
    let mut backend = StubBackend::new(BackendKind::Vrm);
    let err = backend
        .get_emotion(handle(7))
        .expect_err("default get_emotion must bail");
    assert!(
        err.to_string()
            .contains("get_emotion is not implemented for this backend"),
        "unexpected error: {err}"
    );
}

/// Default/fallback capabilities: the default `load_with_options` delegates to
/// `load` for both `Some` and `None` options, ignoring the options payload.
#[test]
fn default_load_with_options_delegates_to_load() {
    let mut backend = StubBackend::new(BackendKind::Spine);
    let (loaded, frame) = backend
        .load_with_options("models/hero.spine", Some("{\"scale\":2}"))
        .expect("default load_with_options must delegate to load");
    assert_eq!(loaded, handle(1));
    assert_eq!(backend.loaded_paths, ["models/hero.spine"]);
    assert_eq!(frame, RenderFrame::default());

    // None options must also delegate (backend defaults).
    let (second, _) = backend
        .load_with_options("models/other.spine", None)
        .expect("load_with_options(None) must delegate to load");
    assert_eq!(second, handle(2));
    assert_eq!(backend.loaded_paths.len(), 2);
}

/// Default/fallback capabilities: the default `set_options` is a no-op that
/// returns `Ok(())` without touching state.
#[test]
fn default_set_options_is_noop_ok() {
    let mut backend = StubBackend::new(BackendKind::Live2d);
    backend
        .set_options(handle(3), "{\"anything\":true}")
        .expect("default set_options must be Ok(())");
    assert!(backend.loaded_paths.is_empty());
    assert_eq!(backend.kind(), BackendKind::Live2d);
}

/// Trait invariants: `CueStamp` carries seq/ts_ms verbatim, defaults to zero,
/// and `airi_render_handle` constructs and copies.
#[test]
fn cue_stamp_and_handle_invariants() {
    assert_eq!(CueStamp::default(), CueStamp { seq: 0, ts_ms: 0 });
    let stamp = CueStamp {
        seq: 99,
        ts_ms: -1234,
    };
    assert_eq!(stamp.seq, 99);
    assert_eq!(stamp.ts_ms, -1234);

    let h = handle(11);
    let copy = h;
    assert_eq!(copy.id, 11);
    assert_eq!(copy.texture_id, 42);
}

/// Trait invariant: `RendererBackend` is `Send` (one render thread, movable).
#[test]
fn renderer_backend_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<StubBackend>();

    // PhantomData marker proves the trait object surface is Send-compatible.
    let _marker: PhantomData<dyn RendererBackend + Send> = PhantomData;
}
