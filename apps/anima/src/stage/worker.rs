// SPDX-License-Identifier: MIT

use anima_render::contract::{
    BackendKind, CueStamp, RenderBackend, RendererBackend, TextureRegistry, airi_render_handle,
};
use anima_render::inochi2d_native::Inochi2dNativeRenderer;
use anima_runtime::voice::MouthPose;
use std::collections::HashSet;
use std::ffi::c_void;
use std::path::PathBuf;
#[cfg(all(test, feature = "ui-test"))]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const MISSING_MODEL: &str = "The model file does not exist on this device.";
const INVALID_MODEL: &str = "This model could not be loaded. Choose another file or try again.";
const INVALID_OPTIONS: &str = "The model settings could not be applied. Check them and try again.";
const RENDER_FAILED: &str = "The model could not be rendered. Try again or choose another model.";
const UNAVAILABLE: &str = "This model renderer is not available in this build.";
const THREAD_FAILED: &str = "The model renderer could not start. Try again.";

type Notify = Arc<dyn Fn(Notice) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Notice {
    Frame,
    Failed,
}

struct Model {
    kind: BackendKind,
    path: PathBuf,
    cache_root: PathBuf,
    options: String,
    max_fps: u32,
}

struct Load {
    model: Model,
    notify: Notify,
}

#[derive(Default)]
struct Cues {
    emotion: Option<(String, f32, CueStamp)>,
    lip_sync: Option<MouthPose>,
}

impl Cues {
    fn is_empty(&self) -> bool {
        self.emotion.is_none() && self.lip_sync.is_none()
    }
}

enum Delivery {
    Frame {
        generation: u64,
        visibility: u64,
        width: u32,
        height: u32,
        head_uv: Option<[f32; 2]>,
        rgba: Vec<u8>,
    },
    Failed {
        generation: u64,
        error: &'static str,
    },
}

#[derive(Default)]
struct Control {
    generation: u64,
    visibility: u64,
    pending: Option<Load>,
    output: Option<Delivery>,
    cues: Cues,
    spare: Vec<u8>,
    paused: bool,
    retire: bool,
    quit: bool,
}

impl Control {
    fn recycle(&mut self, mut rgba: Vec<u8>) {
        if rgba.capacity() > self.spare.capacity() {
            std::mem::swap(&mut self.spare, &mut rgba);
        }
    }

    fn discard_output(&mut self) {
        if let Some(Delivery::Frame { rgba, .. }) = self.output.take() {
            self.recycle(rgba);
        }
    }
}

#[derive(Default)]
struct Shared {
    control: Mutex<Control>,
    changed: Condvar,
}

impl Shared {
    /// Keep only the newest frame. The displaced frame and Rune's returned
    /// buffer rotate back to the producer instead of accumulating a queue.
    fn frame(
        &self,
        generation: u64,
        visibility: u64,
        width: u32,
        height: u32,
        head_uv: Option<[f32; 2]>,
        rgba: &mut Vec<u8>,
    ) -> bool {
        let mut control = self.control.lock().unwrap_or_else(|e| e.into_inner());
        if control.quit
            || control.paused
            || generation != control.generation
            || visibility != control.visibility
        {
            return false;
        }
        let wake = control.output.is_none();
        let previous = control.output.replace(Delivery::Frame {
            generation,
            visibility,
            width,
            height,
            head_uv,
            rgba: std::mem::take(rgba),
        });
        if let Some(Delivery::Frame { rgba: previous, .. }) = previous {
            *rgba = previous;
        }
        if control.spare.capacity() > rgba.capacity() {
            std::mem::swap(rgba, &mut control.spare);
        }
        wake
    }

    fn failed(&self, generation: u64, error: &'static str) -> bool {
        let mut control = self.control.lock().unwrap_or_else(|e| e.into_inner());
        if control.quit || control.generation != generation {
            return false;
        }
        control.discard_output();
        control.output = Some(Delivery::Failed { generation, error });
        true
    }

    fn recycle(&self, rgba: Vec<u8>) {
        self.control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recycle(rgba);
    }
}

// The UI may supersede a request before the worker sees it. Observe admission,
// native loading and native disposal separately, scoped to this player only.
#[cfg(all(test, feature = "ui-test"))]
#[derive(Default)]
struct Attempts {
    queued: AtomicUsize,
    loads: AtomicUsize,
    disposals: AtomicUsize,
}

/// UI ownership is only a mailbox and a persistent Rune image. Every native
/// object, callback and borrowed native page remains on the lazy worker.
pub(super) struct Player {
    #[cfg(all(test, feature = "ui-test"))]
    attempts: Arc<Attempts>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    image: rune::Pixels,
    head_uv: Option<[f32; 2]>,
    kind: Option<BackendKind>,
    visible: bool,
    loading: bool,
    error: Option<&'static str>,
    cue_seq: u64,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            #[cfg(all(test, feature = "ui-test"))]
            attempts: Arc::default(),
            shared: Arc::new(Shared::default()),
            thread: None,
            image: rune::Pixels::new(),
            head_uv: None,
            kind: None,
            visible: false,
            loading: false,
            error: None,
            cue_seq: 0,
        }
    }
}

impl Player {
    #[cfg(all(test, feature = "ui-test"))]
    pub(super) fn native_attempts(&self) -> (usize, usize, usize) {
        (
            self.attempts.queued.load(Ordering::Relaxed),
            self.attempts.loads.load(Ordering::Relaxed),
            self.attempts.disposals.load(Ordering::Relaxed),
        )
    }

    pub(super) fn load(
        &mut self,
        kind: BackendKind,
        path: PathBuf,
        cache_root: PathBuf,
        options: String,
        max_fps: u32,
        app: rune::AppHandle<crate::State>,
    ) {
        let notify: Notify = Arc::new(move |notice| match notice {
            Notice::Frame => app.wake(),
            Notice::Failed => app.wake(),
        });
        #[cfg(all(test, feature = "ui-test"))]
        let attempts = self.attempts.clone();
        self.enqueue(
            Model {
                kind,
                path,
                cache_root,
                options,
                max_fps,
            },
            notify,
            move || {
                let book = TextureBook::default();
                #[cfg(all(test, feature = "ui-test"))]
                let book = TextureBook {
                    attempts: Some(attempts.clone()),
                    ..book
                };
                Arc::new(book)
            },
        );
    }

    fn enqueue(
        &mut self,
        model: Model,
        notify: Notify,
        make_textures: impl FnMut() -> Arc<TextureBook> + Send + 'static,
    ) {
        #[cfg(all(test, feature = "ui-test"))]
        self.attempts.queued.fetch_add(1, Ordering::Relaxed);
        self.head_uv = None;
        self.kind = Some(model.kind);
        {
            let mut control = self
                .shared
                .control
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            control.generation = control.generation.wrapping_add(1);
            control.visibility = control.visibility.wrapping_add(1);
            control.discard_output();
            control.cues = Cues::default();
            control.pending = Some(Load { model, notify });
        }
        self.visible = false;
        self.loading = true;
        self.error = None;
        if self.thread.is_none() {
            let shared = self.shared.clone();
            match std::thread::Builder::new()
                .name("anima-render".into())
                .spawn(move || run(shared, make_textures))
            {
                Ok(thread) => self.thread = Some(thread),
                Err(_) => {
                    self.shared
                        .control
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .pending = None;
                    self.loading = false;
                    self.error = Some(THREAD_FAILED);
                    self.kind = None;
                    self.shared.recycle(self.image.replace(0, 0, Vec::new()));
                }
            }
        }
        self.shared.changed.notify_one();
    }

    pub(super) fn pause(&mut self, paused: bool) {
        let mut control = self
            .shared
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if control.paused == paused {
            return;
        }
        control.paused = paused;
        self.head_uv = None;
        if paused {
            control.cues.lip_sync = Some(MouthPose::default());
        }
        control.visibility = control.visibility.wrapping_add(1);
        if matches!(control.output, Some(Delivery::Frame { .. })) {
            control.discard_output();
        }
        drop(control);
        self.shared.changed.notify_one();
    }

    pub(super) fn clear(&mut self) {
        self.head_uv = None;
        self.kind = None;
        {
            let mut control = self
                .shared
                .control
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            control.generation = control.generation.wrapping_add(1);
            control.visibility = control.visibility.wrapping_add(1);
            control.pending = None;
            control.retire = true;
            control.cues = Cues::default();
            control.discard_output();
        }
        self.visible = false;
        self.loading = false;
        self.error = None;
        self.shared.recycle(self.image.replace(0, 0, Vec::new()));
        self.shared.changed.notify_one();
    }

    pub(super) fn emotion(&mut self, tag: &str, weight: f32) {
        if tag.is_empty() || tag.contains('\0') || !weight.is_finite() {
            return;
        }
        self.cue_seq = self.cue_seq.wrapping_add(1);
        let stamp = CueStamp {
            seq: self.cue_seq,
            ts_ms: wall_ms(),
        };
        self.shared
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cues
            .emotion = Some((tag.into(), weight.clamp(0.0, 1.0), stamp));
        self.shared.changed.notify_one();
    }

    pub(super) fn lip_sync(&self, pose: MouthPose) {
        if !pose.level.is_finite() {
            return;
        }
        let mut control = self
            .shared
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if control.paused {
            return;
        }
        if pose.level <= 0. {
            // Reject even an in-flight frame that still contains the old vowel.
            control.visibility = control.visibility.wrapping_add(1);
            if matches!(control.output, Some(Delivery::Frame { .. })) {
                control.discard_output();
            }
        }
        control.cues.lip_sync = Some(pose);
        drop(control);
        self.shared.changed.notify_one();
    }

    pub(super) fn head_uv(&self) -> Option<[f32; 2]> {
        self.head_uv
    }

    pub(super) fn poll(&mut self) -> bool {
        let (delivery, generation, visibility, paused) = {
            let mut control = self
                .shared
                .control
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            (
                control.output.take(),
                control.generation,
                control.visibility,
                control.paused,
            )
        };
        match delivery {
            Some(Delivery::Frame {
                generation: frame_generation,
                visibility: frame_visibility,
                width,
                height,
                head_uv,
                rgba,
            }) => {
                if frame_generation != generation || frame_visibility != visibility || paused {
                    self.shared.recycle(rgba);
                    return false;
                }
                self.shared.recycle(self.image.replace(width, height, rgba));
                self.head_uv = head_uv;
                self.visible = true;
                self.loading = false;
                self.error = None;
                true
            }
            Some(Delivery::Failed {
                generation: failed_generation,
                error,
            }) if failed_generation == generation => {
                self.shared.recycle(self.image.replace(0, 0, Vec::new()));
                self.visible = false;
                self.loading = false;
                self.error = Some(error);
                self.head_uv = None;
                self.kind = None;
                true
            }
            _ => false,
        }
    }

    pub(super) fn pixels(&self) -> Option<&rune::Pixels> {
        self.visible.then_some(&self.image)
    }

    pub(super) fn error(&self) -> Option<&'static str> {
        self.error
    }

    pub(super) fn loading(&self) -> bool {
        self.loading
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let mut control = self
            .shared
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        control.quit = true;
        control.generation = control.generation.wrapping_add(1);
        control.pending = None;
        control.discard_output();
        drop(control);
        self.shared.changed.notify_one();
        // Do not block the UI on an in-flight native load. Its thread retains
        // the registry context, rejects the late result and disposes it before
        // exiting. Dropping JoinHandle detaches, not cancels, that cleanup.
    }
}

struct Cadence {
    interval: Duration,
    last: Option<Instant>,
}

impl Cadence {
    fn new(max_fps: u32) -> Self {
        let fps = if max_fps == 0 { 30 } else { max_fps.min(120) };
        Self {
            interval: Duration::from_micros(1_000_000 / u64::from(fps)),
            last: None,
        }
    }

    fn reset(&mut self) {
        self.last = None;
    }

    fn wait(&self, now: Instant) -> Duration {
        self.last.map_or(Duration::ZERO, |last| {
            self.interval
                .saturating_sub(now.saturating_duration_since(last))
        })
    }

    fn tick(&mut self, now: Instant) -> f32 {
        let dt = self.last.map_or(1.0 / 30.0, |last| {
            now.saturating_duration_since(last)
                .as_secs_f32()
                .clamp(0.001, 0.1)
        });
        self.last = Some(now);
        dt
    }
}

struct Active {
    generation: u64,
    visibility: u64,
    model: Model,
    notify: Notify,
    native: Native,
    cadence: Cadence,
    phase: f32,
}

fn run(shared: Arc<Shared>, mut make_textures: impl FnMut() -> Arc<TextureBook>) {
    let mut active: Option<Active> = None;
    let mut rgba = Vec::new();
    loop {
        let mut control = shared.control.lock().unwrap_or_else(|e| e.into_inner());
        if control.quit {
            break;
        }
        if let Some(load) = control.pending.take() {
            let (generation, visibility) = (control.generation, control.visibility);
            let reuse = !std::mem::take(&mut control.retire);
            drop(control);
            let result = match active.take() {
                Some(mut previous)
                    if reuse
                        && previous.model.kind == load.model.kind
                        && previous.model.path == load.model.path
                        && previous.model.cache_root == load.model.cache_root
                        && !(load.model.options.is_empty()
                            && !previous.model.options.is_empty()) =>
                {
                    let result = if previous.model.options == load.model.options {
                        Ok(())
                    } else {
                        previous.native.options(&load.model.options)
                    };
                    result.and_then(|()| {
                        previous.native.mouth(MouthPose::default())?;
                        previous.generation = generation;
                        previous.visibility = visibility;
                        previous.cadence = Cadence::new(load.model.max_fps);
                        previous.model = load.model;
                        previous.notify = load.notify.clone();
                        Ok(previous)
                    })
                }
                previous => {
                    if let Some(previous) = previous {
                        // Destruction calls into the native renderer without the
                        // mailbox lock. A clear or newer choice can win meanwhile.
                        drop(previous);
                        let control = shared.control.lock().unwrap_or_else(|e| e.into_inner());
                        if control.quit || control.generation != generation {
                            continue;
                        }
                    }
                    Native::load(&load.model, make_textures()).map(|native| Active {
                        generation,
                        visibility,
                        cadence: Cadence::new(load.model.max_fps),
                        model: load.model,
                        notify: load.notify.clone(),
                        native,
                        phase: 0.0,
                    })
                }
            };
            match result {
                Ok(loaded) => active = Some(loaded),
                Err(error) => {
                    if shared.failed(generation, error) {
                        (load.notify)(Notice::Failed);
                    }
                }
            }
            continue;
        }
        if active
            .as_ref()
            .is_some_and(|active| active.generation != control.generation)
        {
            drop(control);
            active = None;
            continue;
        }
        if control.paused || active.is_none() {
            if let Some(active) = active.as_mut() {
                active.cadence.reset();
            }
            drop(
                shared
                    .changed
                    .wait(control)
                    .unwrap_or_else(|e| e.into_inner()),
            );
            continue;
        }
        let current = active.as_mut().expect("visible render model");
        if current.visibility != control.visibility {
            current.visibility = control.visibility;
            current.cadence.reset();
        }
        let wait = current.cadence.wait(Instant::now());
        if wait != Duration::ZERO && control.cues.is_empty() {
            drop(
                shared
                    .changed
                    .wait_timeout(control, wait)
                    .unwrap_or_else(|e| e.into_inner()),
            );
            continue;
        }
        let cues = std::mem::take(&mut control.cues);
        if control.spare.capacity() > rgba.capacity() {
            std::mem::swap(&mut rgba, &mut control.spare);
        }
        drop(control);
        let result = current.native.controls(cues).and_then(|()| {
            if wait != Duration::ZERO {
                return Ok(None);
            }
            let dt = current.cadence.tick(Instant::now());
            current.native.ambient(current.phase)?;
            current.phase = (current.phase + dt * 0.1).fract();
            current.native.frame(dt, &mut rgba).map(Some)
        });
        match result {
            Ok(Some((width, height))) => {
                if shared.frame(
                    current.generation,
                    current.visibility,
                    width,
                    height,
                    current
                        .native
                        .handle
                        .and_then(|handle| current.native.driver.head_uv(handle)),
                    &mut rgba,
                ) {
                    (current.notify)(Notice::Frame);
                }
            }
            Ok(None) => {}
            Err(error) => {
                let failed = active.take().expect("failed render model");
                let generation = failed.generation;
                let notify = failed.notify.clone();
                drop(failed);
                if shared.failed(generation, error) {
                    notify(Notice::Failed);
                }
            }
        }
    }
}

struct TextureState {
    next: u32,
    live: HashSet<u32>,
    valid: bool,
    #[cfg(all(test, feature = "ui-test"))]
    registered: Vec<u32>,
    #[cfg(all(test, feature = "ui-test"))]
    released: Vec<u32>,
}

impl Default for TextureState {
    fn default() -> Self {
        Self {
            next: 1,
            live: HashSet::new(),
            valid: true,
            #[cfg(all(test, feature = "ui-test"))]
            registered: Vec::new(),
            #[cfg(all(test, feature = "ui-test"))]
            released: Vec::new(),
        }
    }
}

#[derive(Default)]
struct TextureBook {
    state: Mutex<TextureState>,
    #[cfg(all(test, feature = "ui-test"))]
    attempts: Option<Arc<Attempts>>,
    #[cfg(all(test, feature = "ui-test"))]
    before_register: Option<Arc<tests::LoadGate>>,
    #[cfg(all(test, feature = "ui-test"))]
    before_release: Option<Arc<tests::LoadGate>>,
}

impl TextureBook {
    fn contains(&self, handle: airi_render_handle) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.valid
            && handle.id != 0
            && handle.texture_id != u32::MAX
            && state.live.contains(&handle.texture_id)
    }
}

unsafe extern "C" fn register_texture(ctx: *mut c_void, width: u32, height: u32) -> u32 {
    // Native owns an Arc to this stable allocation until after backend.destroy.
    let book = unsafe { &*ctx.cast::<TextureBook>() };
    #[cfg(all(test, feature = "ui-test"))]
    if let Some(gate) = &book.before_register {
        gate.block();
    }
    let Some(bytes) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
    else {
        return u32::MAX;
    };
    if bytes == 0 || bytes > isize::MAX as usize {
        return u32::MAX;
    }
    let mut state = book.state.lock().unwrap_or_else(|e| e.into_inner());
    if !state.valid || state.next == u32::MAX {
        return u32::MAX;
    }
    let id = state.next;
    state.next += 1;
    state.live.insert(id);
    #[cfg(all(test, feature = "ui-test"))]
    state.registered.push(id);
    id
}

unsafe extern "C" fn release_texture(ctx: *mut c_void, id: u32) {
    let book = unsafe { &*ctx.cast::<TextureBook>() };
    #[cfg(all(test, feature = "ui-test"))]
    if let Some(gate) = &book.before_release {
        gate.block();
    }
    let mut state = book.state.lock().unwrap_or_else(|e| e.into_inner());
    if !state.live.remove(&id) {
        state.valid = false;
    }
    #[cfg(all(test, feature = "ui-test"))]
    state.released.push(id);
}

/// Which native renderer owns the loaded model.
enum Driver {
    Ffi(RenderBackend),
    Inochi2d(Inochi2dNativeRenderer),
}

impl Driver {
    fn is_available(&self) -> bool {
        match self {
            Self::Ffi(backend) => backend.is_available(),
            Self::Inochi2d(renderer) => RendererBackend::is_available(renderer),
        }
    }

    fn load_with_options_in_cache(
        &mut self,
        path: &str,
        options: Option<&str>,
        cache_root: &std::path::Path,
    ) -> anyhow::Result<airi_render_handle> {
        match self {
            Self::Ffi(backend) => backend.load_with_options_in_cache(path, options, cache_root),
            Self::Inochi2d(renderer) => {
                renderer.load_with_options_in_cache(path, options, cache_root)
            }
        }
    }

    fn set_options(
        &mut self,
        handle: airi_render_handle,
        options: &str,
    ) -> anyhow::Result<()> {
        match self {
            Self::Ffi(backend) => backend.set_options(handle, options),
            Self::Inochi2d(renderer) => {
                RendererBackend::set_options(renderer, handle, options)
            }
        }
    }

    fn set_visemes(
        &mut self,
        handle: airi_render_handle,
        weights: [f32; 5],
    ) -> anyhow::Result<()> {
        match self {
            Self::Ffi(backend) => backend.set_visemes(handle, weights),
            Self::Inochi2d(renderer) => renderer.set_visemes(handle, weights),
        }
    }

    fn set_lip_sync(
        &mut self,
        handle: airi_render_handle,
        weight: f32,
    ) -> anyhow::Result<()> {
        match self {
            Self::Ffi(backend) => backend.set_lip_sync(handle, weight),
            Self::Inochi2d(renderer) => {
                RendererBackend::set_lip_sync(renderer, handle, weight)
            }
        }
    }

    fn set_emotion(
        &mut self,
        handle: airi_render_handle,
        tag: &str,
        kind: &str,
        intensity: f32,
        stamp: CueStamp,
    ) -> anyhow::Result<()> {
        match self {
            Self::Ffi(backend) => backend.set_emotion(handle, tag, kind, intensity, stamp),
            Self::Inochi2d(renderer) => RendererBackend::set_emotion(
                renderer, handle, tag, kind, intensity, stamp,
            ),
        }
    }

    #[cfg(all(test, feature = "ui-test"))]
    fn get_emotion(
        &mut self,
        handle: airi_render_handle,
    ) -> anyhow::Result<(String, String, f32, CueStamp)> {
        match self {
            Self::Ffi(backend) => backend.get_emotion(handle),
            Self::Inochi2d(renderer) => {
                RendererBackend::get_emotion(renderer, handle)
            }
        }
    }

    #[cfg(all(test, feature = "ui-test"))]
    fn get_lip_sync(&mut self, handle: airi_render_handle) -> anyhow::Result<f32> {
        match self {
            Self::Ffi(backend) => backend.get_lip_sync(handle),
            Self::Inochi2d(_) => Ok(0.0),
        }
    }

    fn set_ambient_phase(
        &mut self,
        handle: airi_render_handle,
        phase: f32,
    ) -> anyhow::Result<()> {
        match self {
            Self::Ffi(backend) => backend.set_ambient_phase(handle, phase),
            Self::Inochi2d(renderer) => {
                RendererBackend::set_ambient_phase(renderer, handle, phase)
            }
        }
    }

    fn render_rgba_into(
        &mut self,
        handle: airi_render_handle,
        dt: f32,
        rgba: &mut Vec<u8>,
    ) -> anyhow::Result<(u32, u32)> {
        match self {
            Self::Ffi(backend) => backend.render_rgba_into(handle, dt, rgba),
            Self::Inochi2d(renderer) => renderer.render_rgba_into(handle, dt, rgba),
        }
    }

    fn head_uv(&self, handle: airi_render_handle) -> Option<[f32; 2]> {
        match self {
            Self::Ffi(backend) => backend.head_uv(handle),
            Self::Inochi2d(_) => None,
        }
    }

    fn dispose(&mut self, handle: airi_render_handle) -> anyhow::Result<()> {
        match self {
            Self::Ffi(backend) => backend.dispose(handle),
            Self::Inochi2d(renderer) => {
                RendererBackend::dispose(renderer, handle)
            }
        }
    }
}

/// Field order is intentional: the backend (including any load rollback)
/// must finish calling release_texture before its callback context is freed.
struct Native {
    kind: BackendKind,
    driver: Driver,
    handle: Option<airi_render_handle>,
    textures: Arc<TextureBook>,
}

/// Wall-clock milliseconds for the cue stamp; a pre-epoch clock reports zero.
fn wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Flutter's `SetVisemes` clamps each weight to `[0, 1]` and maps a non-finite
/// or negative weight to zero, so the native backend never sees one.
fn clamp_viseme(value: f32) -> f32 {
    if !value.is_finite() || value < 0.0 {
        0.0
    } else if value > 1.0 {
        1.0
    } else {
        value
    }
}

fn validate_options(options: &str) -> Result<(), &'static str> {
    if options.is_empty() {
        return Ok(());
    }
    if options.contains('\0')
        || !serde_json::from_str::<serde_json::Value>(options).is_ok_and(|value| value.is_object())
    {
        return Err(INVALID_OPTIONS);
    }
    Ok(())
}

impl Native {
    fn load(model: &Model, textures: Arc<TextureBook>) -> Result<Self, &'static str> {
        #[cfg(all(test, feature = "ui-test"))]
        if let Some(attempts) = &textures.attempts {
            attempts.loads.fetch_add(1, Ordering::Relaxed);
        }
        if !model.path.is_file() {
            return Err(MISSING_MODEL);
        }
        let path = model.path.to_str().ok_or(INVALID_MODEL)?;
        validate_options(&model.options)?;
        let registry = TextureRegistry::new(
            register_texture,
            release_texture,
            Arc::as_ptr(&textures).cast_mut().cast(),
        );
        let mut driver = match model.kind {
            BackendKind::Vrm => Driver::Ffi(
                RenderBackend::try_create(model.kind.to_wire(), registry)
                    .map_err(|_| UNAVAILABLE)?,
            ),
            BackendKind::Inochi2D => Driver::Inochi2d(Inochi2dNativeRenderer::new(registry)),
        };
        if !driver.is_available() {
            return Err(UNAVAILABLE);
        }
        let handle = driver
            .load_with_options_in_cache(
                path,
                (!model.options.is_empty()).then_some(model.options.as_str()),
                &model.cache_root,
            )
            .map_err(|_| INVALID_MODEL)?;
        let native = Self {
            kind: model.kind,
            driver,
            handle: Some(handle),
            textures,
        };
        if !native.textures.contains(handle) {
            return Err(RENDER_FAILED);
        }
        Ok(native)
    }

    fn options(&mut self, options: &str) -> Result<(), &'static str> {
        validate_options(options)?;
        self.driver
            .set_options(
                self.handle.ok_or(RENDER_FAILED)?,
                if options.is_empty() { "{}" } else { options },
            )
            .map_err(|_| INVALID_OPTIONS)
    }

    fn controls(&mut self, cues: Cues) -> Result<(), &'static str> {
        let handle = self.handle.ok_or(RENDER_FAILED)?;
        if let Some((tag, weight, stamp)) = cues.emotion {
            self.driver
                .set_emotion(handle, &tag, "emotion", weight, stamp)
                .map_err(|_| RENDER_FAILED)?;
        }
        if let Some(pose) = cues.lip_sync {
            self.mouth(pose)?;
        }
        Ok(())
    }

    fn mouth(&mut self, pose: MouthPose) -> Result<(), &'static str> {
        let handle = self.handle.ok_or(RENDER_FAILED)?;
        if matches!(self.kind, BackendKind::Vrm) && pose.level <= 0. {
            return self
                .driver
                .set_visemes(handle, [0.; 5])
                .map_err(|_| RENDER_FAILED);
        }
        if let Some(weights) = pose.vowels {
            return self
                .driver
                .set_visemes(handle, weights.map(clamp_viseme))
                .map_err(|_| RENDER_FAILED);
        }
        self.driver
            .set_lip_sync(handle, pose.level.clamp(0., 1.))
            .map_err(|_| RENDER_FAILED)
    }

    fn ambient(&mut self, phase: f32) -> Result<(), &'static str> {
        self.driver
            .set_ambient_phase(self.handle.ok_or(RENDER_FAILED)?, phase)
            .map_err(|_| RENDER_FAILED)
    }

    fn frame(&mut self, dt: f32, rgba: &mut Vec<u8>) -> Result<(u32, u32), &'static str> {
        let handle = self.handle.ok_or(RENDER_FAILED)?;
        if !self.textures.contains(handle) {
            rgba.clear();
            return Err(RENDER_FAILED);
        }
        self.driver
            .render_rgba_into(handle, dt, rgba)
            .map_err(|_| RENDER_FAILED)
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            #[cfg(all(test, feature = "ui-test"))]
            if let Some(attempts) = &self.textures.attempts {
                attempts.disposals.fetch_add(1, Ordering::Relaxed);
            }
            let _ = self.driver.dispose(handle);
        }
    }
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::mpsc::{self, Receiver, Sender};

    // A real, self-contained VRM/glTF triangle with a morph target. The native
    // parser, C ABI, rasterizer and texture callbacks all run in these tests.
    fn sample(color: [f32; 4]) -> tempfile::NamedTempFile {
        let mut bin = Vec::new();
        for value in [
            -0.8_f32, 0.0, 0.0, 0.8, 0.0, 0.0, 0.0, 1.6, 0.0, 0.4, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
            0.0, 0.0,
        ] {
            bin.extend_from_slice(&value.to_le_bytes());
        }
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255; 4]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let png_len = png.get_ref().len();
        bin.extend_from_slice(png.get_ref());
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let document = serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteLength": 36},
                {"buffer": 0, "byteOffset": 36, "byteLength": 36},
                {"buffer": 0, "byteOffset": 72, "byteLength": png_len}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [-0.8, 0, 0], "max": [0.8, 1.6, 0]},
                {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [0.4, 0, 0]}
            ],
            "images": [{"bufferView": 2, "mimeType": "image/png"}],
            "textures": [{"source": 0}],
            "materials": [{"doubleSided": true, "pbrMetallicRoughness": {"baseColorFactor": color, "baseColorTexture": {"index": 0}}}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "material": 0, "targets": [{"POSITION": 1}]}]}],
            "nodes": [{"mesh": 0}],
            "scenes": [{"nodes": [0]}], "scene": 0,
            "extensionsUsed": ["VRMC_vrm"],
            "extensions": {"VRMC_vrm": {"expressions": {"preset": {"happy": {"morphTargetBinds": [{"node": 0, "index": 0, "weight": 1}]}}}}}
        });
        let mut json = serde_json::to_vec(&document).unwrap();
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let mut file = tempfile::Builder::new().suffix(".vrm").tempfile().unwrap();
        file.write_all(b"glTF").unwrap();
        file.write_all(&2_u32.to_le_bytes()).unwrap();
        file.write_all(&((12 + 8 + json.len() + 8 + bin.len()) as u32).to_le_bytes())
            .unwrap();
        file.write_all(&(json.len() as u32).to_le_bytes()).unwrap();
        file.write_all(b"JSON").unwrap();
        file.write_all(&json).unwrap();
        file.write_all(&(bin.len() as u32).to_le_bytes()).unwrap();
        file.write_all(b"BIN\0").unwrap();
        file.write_all(&bin).unwrap();
        file.flush().unwrap();
        file
    }

    fn model(path: &std::path::Path) -> Model {
        Model {
            kind: BackendKind::Vrm,
            path: path.to_path_buf(),
            cache_root: path.with_extension("model-cache"),
            options: "{}".into(),
            max_fps: 30,
        }
    }

    fn notices() -> (Notify, Receiver<Notice>) {
        let (send, receive) = mpsc::channel();
        (
            Arc::new(move |notice| {
                let _ = send.send(notice);
            }),
            receive,
        )
    }

    fn finish(mut player: Player) {
        let thread = player.thread.take();
        drop(player);
        if let Some(thread) = thread {
            thread.join().unwrap();
        }
    }

    fn assert_released(book: &TextureBook) {
        let state = book.state.lock().unwrap();
        assert!(state.valid, "native callbacks released an unknown texture");
        assert!(state.live.is_empty(), "native textures survived disposal");
        let mut registered = state.registered.clone();
        let mut released = state.released.clone();
        registered.sort_unstable();
        released.sort_unstable();
        assert!(
            !registered.is_empty(),
            "the native model must have registered its real output"
        );
        assert_eq!(
            registered, released,
            "every texture must be released exactly once"
        );
    }

    pub(super) struct LoadGate {
        entered: Sender<()>,
        resume: Mutex<Option<Receiver<()>>>,
    }

    impl LoadGate {
        fn new() -> (Arc<Self>, Receiver<()>, Sender<()>) {
            let (entered, receive) = mpsc::channel();
            let (resume, resumed) = mpsc::channel();
            (
                Arc::new(Self {
                    entered,
                    resume: Mutex::new(Some(resumed)),
                }),
                receive,
                resume,
            )
        }

        pub(super) fn block(&self) {
            let receive = self.resume.lock().unwrap().take();
            if let Some(receive) = receive {
                let _ = self.entered.send(());
                let _ = receive.recv_timeout(Duration::from_secs(3));
            }
        }
    }

    fn mounted_sample(path: &std::path::Path) -> rune::Runtime<crate::State> {
        let size = (450.0, 600.0);
        let mut runtime =
            crate::test_app("stage", size).headless_runtime(size, rune::Env::new(true, 1.0));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            runtime.frame(0.0);
            if crate::stage::capture_ready(&runtime.state, "stage") {
                break;
            }
            assert!(Instant::now() < deadline, "stage never settled");
            std::thread::yield_now();
        }
        runtime.click("stage-choose-model");
        runtime
            .resolve_file_dialog(Some(path.to_path_buf()))
            .unwrap();
        loop {
            runtime.frame(0.0);
            if crate::stage::capture_ready(&runtime.state, "model-ready") {
                return runtime;
            }
            assert!(Instant::now() < deadline, "native sample never mounted");
            std::thread::yield_now();
        }
    }

    #[test]
    fn same_model_refresh_retains_a_worker_failure_arriving_during_resolution() {
        let file = sample([0.9, 0.2, 0.1, 1.0]);
        let mut runtime = mounted_sample(file.path());
        let selected = model(file.path());
        file.close().unwrap();
        // Queue a real native load failure but hold delivery until the stage
        // has snapshotted a still-loading, otherwise unchanged selection.
        let (notify, events) = notices();
        let mut loading = Player::default();
        loading.enqueue(selected, notify, || Arc::new(TextureBook::default()));
        assert_eq!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Notice::Failed
        );
        runtime.update(move |s, _| {
            s.stage.player = loading;
            crate::stage::refresh(s);
            assert!(s.stage.player.poll());
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            runtime.frame(0.0);
            if !runtime.state.stage.resolving {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "retained refresh never completed"
            );
            std::thread::yield_now();
        }
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains(MISSING_MODEL));
        assert!(tree.contains("stage-retry-model"));
        assert!(!tree.contains("stage-no-model"));
    }

    #[test]
    fn motion_replacing_emotion_before_pause_restores_the_actual_vrm_morph() {
        use anima_runtime::events::ActCue;
        use anima_types::CueKind;

        let file = sample([0.2, 0.8, 0.3, 1.0]);
        let mut runtime = mounted_sample(file.path());
        let neutral = runtime.state.stage.player.pixels().unwrap().rgba();
        let cue = |kind, tag: &str| ActCue {
            actor_id: "default".into(),
            kind,
            tag: tag.into(),
            intensity: 1.0,
            duration_ms: Some(60_000),
        };
        runtime.update(|s, _| crate::stage::cue(s, cue(CueKind::Emotion, "happy")));
        for expect_neutral in [false, true] {
            if expect_neutral {
                runtime.update(|s, _| {
                    crate::stage::cue(s, cue(CueKind::Motion, "wave"));
                    crate::stage::pause(s, true);
                    crate::stage::pause(s, false);
                });
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                runtime.frame(0.0);
                let pixels = runtime.state.stage.player.pixels().unwrap();
                if pixels
                    .with_rgba(|_, _, image| image == neutral.as_slice())
                    .unwrap()
                    == expect_neutral
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "VRM did not reach neutral={expect_neutral}"
                );
                std::thread::yield_now();
            }
        }
    }

    #[test]
    fn native_frame_and_cues_use_the_registered_model_and_release_once() {
        let file = sample([0.9, 0.2, 0.1, 1.0]);
        let book = Arc::new(TextureBook::default());
        let mut native = Native::load(&model(file.path()), book.clone()).unwrap();
        let mut rgba = Vec::new();
        let (width, height) = native.frame(1.0 / 30.0, &mut rgba).unwrap();
        assert_eq!(rgba.len(), width as usize * height as usize * 4);
        assert!(rgba.chunks_exact(4).filter(|pixel| pixel[3] != 0).count() > 16);
        assert!(rgba.chunks_exact(4).any(|pixel| pixel[3] == 0));
        native
            .controls(Cues {
                emotion: Some(("happy".into(), 0.8, CueStamp::default())),
                lip_sync: Some(0.6.into()),
                ..Cues::default()
            })
            .unwrap();
        let handle = native.handle.unwrap();
        assert_eq!(native.driver.get_lip_sync(handle).unwrap(), 0.6);
        let (tag, kind, weight, _) = native.driver.get_emotion(handle).unwrap();
        assert_eq!(
            (tag.as_str(), kind.as_str(), weight),
            ("happy", "emotion", 0.8)
        );
        native.driver.dispose(handle).unwrap();
        native.driver.dispose(handle).unwrap();
        assert_eq!(
            native.frame(1.0 / 30.0, &mut rgba).err(),
            Some(RENDER_FAILED)
        );
        assert!(
            rgba.is_empty(),
            "a released native texture must not expose the preceding frame"
        );
        drop(native);
        assert_released(&book);
    }

    #[test]
    fn clear_during_native_registration_disposes_the_late_handle_without_ready() {
        let file = sample([0.2, 0.8, 0.3, 1.0]);
        let (gate, entered, resume) = LoadGate::new();
        let book = Arc::new(TextureBook {
            before_register: Some(gate),
            ..TextureBook::default()
        });
        let factory_book = book.clone();
        let (notify, events) = notices();
        let mut player = Player::default();
        player.enqueue(model(file.path()), notify, move || factory_book.clone());
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        player.clear();
        assert!(!player.loading());
        assert!(player.pixels().is_none());
        resume.send(()).unwrap();
        finish(player);
        assert_released(&book);
        assert!(
            events.try_recv().is_err(),
            "a superseded native load must not announce readiness"
        );
    }

    #[test]
    fn drop_during_native_registration_keeps_the_callback_context_until_release() {
        let file = sample([0.6, 0.2, 0.9, 1.0]);
        let (gate, entered, resume) = LoadGate::new();
        let book = Arc::new(TextureBook {
            before_register: Some(gate),
            ..TextureBook::default()
        });
        let factory = book.clone();
        let (notify, events) = notices();
        let mut player = Player::default();
        player.enqueue(model(file.path()), notify, move || factory.clone());
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        let thread = player.thread.take().unwrap();
        drop(player);
        resume.send(()).unwrap();
        thread.join().unwrap();
        assert_released(&book);
        assert!(
            events.try_recv().is_err(),
            "dropping a view must not announce a late ready frame"
        );
    }

    #[test]
    fn selection_change_during_load_only_publishes_the_new_native_frame() {
        let first = sample([1.0, 0.1, 0.1, 1.0]);
        let second = sample([0.1, 0.2, 1.0, 1.0]);
        let (gate, entered, resume) = LoadGate::new();
        let old_book = Arc::new(TextureBook {
            before_register: Some(gate),
            ..TextureBook::default()
        });
        let new_book = Arc::new(TextureBook::default());
        let (old_factory, new_factory) = (old_book.clone(), new_book.clone());
        let mut first_book = true;
        let (notify, events) = notices();
        let mut player = Player::default();
        player.enqueue(model(first.path()), notify.clone(), move || {
            if std::mem::take(&mut first_book) {
                old_factory.clone()
            } else {
                new_factory.clone()
            }
        });
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        player.enqueue(model(second.path()), notify, || {
            Arc::new(TextureBook::default())
        });
        resume.send(()).unwrap();
        assert_ready_model(&mut player, &events, second.path());
        finish(player);
        assert_released(&old_book);
        assert_released(&new_book);
    }

    fn assert_ready_model(player: &mut Player, events: &Receiver<Notice>, path: &std::path::Path) {
        assert_eq!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Notice::Frame
        );
        assert!(player.poll());
        assert!(!player.loading());
        assert!(player.error().is_none());
        player.pause(true);
        let expected_book = Arc::new(TextureBook::default());
        let mut expected = Native::load(&model(path), expected_book).unwrap();
        let mut expected_rgba = Vec::new();
        let expected_size = expected.frame(1.0 / 30.0, &mut expected_rgba).unwrap();
        player
            .pixels()
            .unwrap()
            .with_rgba(|width, height, rgba| {
                assert_eq!((width, height), expected_size);
                assert_eq!(rgba, expected_rgba);
            })
            .unwrap();
    }

    // The first release callback stalls teardown of an already displayed VRM.
    // Use a separate notice channel per request: a stale success *or* error
    // must be detectable even if the next frame displaces it in the mailbox.
    fn displayed_with_release_gate(
        path: &std::path::Path,
    ) -> (Player, Arc<TextureBook>, Receiver<()>, Sender<()>) {
        let mut player = Player::default();
        let (gate, entered, resume) = LoadGate::new();
        let book = Arc::new(TextureBook {
            attempts: Some(player.attempts.clone()),
            before_release: Some(gate),
            ..TextureBook::default()
        });
        let factory = book.clone();
        let (notify, events) = notices();
        player.enqueue(model(path), notify, move || factory.clone());
        assert_eq!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Notice::Frame
        );
        assert!(player.poll() && player.pixels().is_some());
        (player, book, entered, resume)
    }

    #[test]
    fn loading_during_clear_keeps_the_new_frame_after_the_old_texture_is_released() {
        let a = sample([1., 0., 0., 1.]);
        let b = sample([0., 0., 1., 1.]);
        let (mut player, book, entered, resume) = displayed_with_release_gate(a.path());
        player.clear();
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(player.pixels().is_none() && !player.loading());
        player.clear();
        let (notify, events) = notices();
        player.enqueue(model(b.path()), notify, Arc::default);
        resume.send(()).unwrap();
        assert_ready_model(&mut player, &events, b.path());
        assert_eq!(player.native_attempts(), (2, 2, 1));
        assert!(!player.poll() && player.pixels().is_some());
        finish(player);
        assert_released(&book);
    }

    #[test]
    fn clearing_during_disposal_skips_the_pending_native_load_and_publishes_nothing() {
        let a = sample([1., 0., 0., 1.]);
        let b = sample([0., 1., 0., 1.]);
        let (mut player, book, entered, resume) = displayed_with_release_gate(a.path());
        let (notify, stale) = notices();
        player.enqueue(model(b.path()), notify, Arc::default);
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        player.clear();
        assert!(!player.loading() && player.pixels().is_none());
        resume.send(()).unwrap();
        // Wait for B's request to retire *before* dropping the player so that
        // shutdown cannot accidentally be what prevents the superseded load.
        assert_eq!(
            stale.recv_timeout(Duration::from_secs(3)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert_eq!(player.native_attempts(), (2, 1, 1));
        assert!(!player.poll() && player.pixels().is_none() && player.error().is_none());
        finish(player);
        assert_released(&book);
    }

    #[test]
    fn replacing_during_disposal_loads_only_the_latest_choice_and_never_notifies_the_loser() {
        let a = sample([1., 0., 0., 1.]);
        let b = sample([0., 1., 0., 1.]);
        let c = sample([0., 0., 1., 1.]);
        let (mut player, book, entered, resume) = displayed_with_release_gate(a.path());
        let (notify, stale) = notices();
        player.enqueue(model(b.path()), notify, Arc::default);
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        let (notify, events) = notices();
        player.enqueue(model(c.path()), notify, Arc::default);
        resume.send(()).unwrap();
        assert_ready_model(&mut player, &events, c.path());
        assert_eq!(stale.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(player.native_attempts(), (3, 2, 1));
        finish(player);
        assert_released(&book);
    }

    #[test]
    fn paused_load_waits_for_resume_and_clear_removes_the_visible_frame() {
        let file = sample([0.2, 0.5, 0.9, 1.0]);
        let (gate, entered, resume) = LoadGate::new();
        let book = Arc::new(TextureBook {
            before_register: Some(gate),
            ..TextureBook::default()
        });
        let factory = book.clone();
        let (notify, events) = notices();
        let mut player = Player::default();
        player.pause(true);
        player.enqueue(model(file.path()), notify, move || factory.clone());
        entered.recv_timeout(Duration::from_secs(3)).unwrap();
        resume.send(()).unwrap();
        assert!(!player.poll());
        assert!(player.loading());
        assert!(player.pixels().is_none());
        player.pause(false);
        assert_eq!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Notice::Frame
        );
        assert!(player.poll());
        assert!(player.pixels().is_some());
        player.clear();
        assert!(player.pixels().is_none());
        assert!(!player.poll(), "clear must invalidate any queued frame");
        finish(player);
        assert_released(&book);
    }

    #[test]
    fn invalid_new_options_remove_the_old_model_instead_of_leaving_stale_pixels() {
        let file = sample([0.3, 0.8, 0.4, 1.0]);
        let book = Arc::new(TextureBook::default());
        let factory = book.clone();
        let (notify, events) = notices();
        let mut player = Player::default();
        player.enqueue(model(file.path()), notify.clone(), move || factory.clone());
        assert_eq!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Notice::Frame
        );
        assert!(player.poll());
        let mut bad = model(file.path());
        bad.options = "{not valid JSON".into();
        player.enqueue(bad, notify, || Arc::new(TextureBook::default()));
        loop {
            if events.recv_timeout(Duration::from_secs(3)).unwrap() == Notice::Failed {
                break;
            }
        }
        assert!(player.poll());
        assert!(!player.loading());
        assert_eq!(player.error(), Some(INVALID_OPTIONS));
        assert!(player.pixels().is_none());
        finish(player);
        assert_released(&book);
    }

    #[test]
    fn last_value_delivery_reuses_pixels_and_returns_native_buffers() {
        let file = sample([0.8, 0.5, 0.1, 1.0]);
        let mut native =
            Native::load(&model(file.path()), Arc::new(TextureBook::default())).unwrap();
        let mut player = Player::default();
        let mut rgba = Vec::new();
        let (width, height) = native.frame(1.0 / 30.0, &mut rgba).unwrap();
        let first_buffer = rgba.as_ptr();
        assert!(player.shared.frame(0, 0, width, height, None, &mut rgba));
        assert!(player.poll());
        let retained = player.pixels().unwrap().clone();
        native
            .controls(Cues {
                emotion: Some(("happy".into(), 1.0, CueStamp::default())),
                ..Cues::default()
            })
            .unwrap();
        let (width, height) = native.frame(1.0 / 30.0, &mut rgba).unwrap();
        let expected = rgba.clone();
        assert!(player.shared.frame(0, 0, width, height, None, &mut rgba));
        assert!(player.poll());
        retained
            .with_rgba(|_, _, actual| assert_eq!(actual, expected))
            .unwrap();
        let mut control = player.shared.control.lock().unwrap();
        assert_eq!(
            control.spare.as_ptr(),
            first_buffer,
            "Pixels::replace must return storage to the producer"
        );
        rgba = std::mem::take(&mut control.spare);
        drop(control);
        let (width, height) = native.frame(1.0 / 30.0, &mut rgba).unwrap();
        assert!(player.shared.frame(0, 0, width, height, None, &mut rgba));
        native
            .controls(Cues {
                emotion: Some(("happy".into(), 0.0, CueStamp::default())),
                ..Cues::default()
            })
            .unwrap();
        let (width, height) = native.frame(1.0 / 30.0, &mut rgba).unwrap();
        let latest = rgba.clone();
        assert_ne!(
            expected, latest,
            "the real morph must visibly change the rendered sample"
        );
        assert!(
            !player.shared.frame(0, 0, width, height, None, &mut rgba),
            "an already pending frame needs no second wake"
        );
        drop(native);
        assert!(player.poll());
        retained
            .with_rgba(|_, _, actual| assert_eq!(actual, latest))
            .unwrap();
    }

    #[test]
    fn stop_and_replacement_reject_queued_and_in_flight_speaking_frames() {
        let mut player = Player::default();
        let mut rgba = vec![255; 4];
        let head = Some([0.25, 0.3]);
        player.lip_sync(MouthPose {
            level: 0.5,
            vowels: Some([0., 0.6, 0., 0., 0.]),
        });
        assert!(player.shared.frame(0, 0, 1, 1, head, &mut rgba));
        player.lip_sync(MouthPose::default());
        assert!(!player.poll());
        assert!(!player.shared.frame(0, 0, 1, 1, head, &mut rgba));
        assert!(player.pixels().is_none());
        rgba.resize(4, 255);
        assert!(player.shared.frame(0, 1, 1, 1, head, &mut rgba));
        assert!(player.poll());
        assert_eq!(player.head_uv(), head);
        player.clear();
        assert!(!player.shared.frame(0, 1, 1, 1, head, &mut rgba));
        assert!(!player.poll());
        assert!(player.pixels().is_none());
        assert_eq!(player.head_uv(), None);
    }

    #[test]
    fn emotion_cue_stamp_is_forwarded_not_default() {
        let file = sample([0.2, 0.8, 0.3, 1.0]);
        let book = Arc::new(TextureBook::default());
        let mut native = Native::load(&model(file.path()), book.clone()).unwrap();
        let stamp = CueStamp {
            seq: 1_234,
            ts_ms: 456_789,
        };
        native
            .controls(Cues {
                emotion: Some(("happy".into(), 0.8, stamp)),
                ..Cues::default()
            })
            .unwrap();
        let handle = native.handle.unwrap();
        let (tag, kind, weight, reported) = native.driver.get_emotion(handle).unwrap();
        assert_eq!(
            (tag.as_str(), kind.as_str(), weight, reported),
            ("happy", "emotion", 0.8, stamp)
        );
        assert_ne!(
            reported,
            CueStamp::default(),
            "the worker must forward the cue stamp instead of the zero stamp"
        );
        native.driver.dispose(handle).unwrap();
        drop(native);
        assert_released(&book);
    }

    #[test]
    fn viseme_weights_clamp_non_finite_and_negative() {
        for (value, expect) in [
            (f32::NAN, 0.0),
            (f32::INFINITY, 1.0),
            (f32::NEG_INFINITY, 0.0),
            (-0.0, 0.0),
            (-0.4, 0.0),
            (-1.5, 0.0),
            (0.0, 0.0),
            (0.37, 0.37),
            (1.0, 1.0),
            (1.4, 1.0),
        ] {
            let clamped = clamp_viseme(value);
            assert_eq!(
                clamped, expect,
                "{value:?} must clamp to {expect}, not reach the backend"
            );
            assert!(clamped.is_finite() && (0.0..=1.0).contains(&clamped));
        }
    }

    #[test]
    fn missing_model_fails_before_native_texture_registration() {
        let temp = tempfile::tempdir().unwrap();
        let book = Arc::new(TextureBook::default());
        let result = Native::load(&model(&temp.path().join("missing.vrm")), book.clone());
        assert_eq!(result.err(), Some(MISSING_MODEL));
        assert!(book.state.lock().unwrap().registered.is_empty());
    }

    #[test]
    fn cadence_never_renders_early_and_clamps_resume_delta() {
        let start = Instant::now();
        let mut cadence = Cadence::new(0);
        assert_eq!(cadence.tick(start), 1.0 / 30.0);
        assert_eq!(
            cadence.wait(start + Duration::from_millis(10)),
            Duration::from_micros(23_333)
        );
        assert_eq!(
            cadence.wait(start + Duration::from_millis(34)),
            Duration::ZERO
        );
        assert_eq!(cadence.tick(start + Duration::from_secs(5)), 0.1);
        assert_eq!(
            cadence.tick(start + Duration::from_secs(5) + Duration::from_micros(1)),
            0.001
        );
        cadence.reset();
        assert_eq!(cadence.tick(start + Duration::from_secs(10)), 1.0 / 30.0);
        let mut capped = Cadence::new(900);
        capped.tick(start);
        assert_eq!(capped.wait(start), Duration::from_micros(8_333));
    }
}
