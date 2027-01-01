// SPDX-License-Identifier: MIT

pub(crate) mod caption_settings;
pub(crate) mod captions;
pub(crate) mod customizer;
mod spine_motion;
pub(crate) mod stickers;
pub(crate) mod strip;
mod worker;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anima_core::settings::{
    CaptionsSettings, ControlStripDockedEdge, ControlStripSettings, Live2dSettings, MmdSettings,
    PositionScale, PositioningSettings, SpineSettings, StageModelSettings, StageWindowSettings,
};
use anima_render::contract::BackendKind;
use anima_runtime::events::ActCue;
use anima_runtime::models::{
    Aura, MODEL_ASSET_PREFIX, ModelImport, local_path, resolve_asset, valid_remote,
};
use anima_runtime::scenes::SceneLibrary;
use anima_runtime::voice::MouthPose;
use anima_types::{CatalogDescriptor, CatalogFormat, CueKind};
use rune::{
    Beat, Cx, El, FileDialogOptions, FileHandle, Pixels, ScrollSpec, Sequence, SurfaceFit,
    TextEdit, Tx, WakeKey, col, el, row, text,
};
use serde_json::Value;

use crate::settings::{self, StagePage, discover};
use crate::theme::Selected;
use crate::{Screen, State, theme};

const MISSING_FILE: &str = "The model file does not exist on this device.";
const INVALID_MODEL: &str =
    "The selected model is not valid. Choose a VRM, Live2D, Spine, MMD or portrait file.";
const UNKNOWN_MODEL: &str = "The selected model is no longer in your library. Choose it again.";
const DEFAULT_CUE_MS: u64 = 3_000;
const DEFAULT_AURA_MS: u64 = 4_000;
const CUE_WAKE: WakeKey = WakeKey::new(u64::from_be_bytes(*b"stagecue"));
const AURA_FRAMES: &[Beat] = &[
    Beat::new(0.0).opacity(0.0),
    Beat::new(0.09).opacity(1.0),
    Beat::new(0.18).opacity(0.0),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModelKind {
    Vrm,
    Live2d,
    Spine,
    Mmd,
    Tachie,
}

impl ModelKind {
    fn native(self) -> Option<BackendKind> {
        match self {
            Self::Vrm => Some(BackendKind::Vrm),
            Self::Live2d => Some(BackendKind::Live2d),
            Self::Spine => Some(BackendKind::Spine),
            Self::Mmd => Some(BackendKind::Mmd),
            Self::Tachie => None,
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Vrm => "vrm",
            Self::Live2d => "live2d",
            Self::Spine => "spine",
            Self::Mmd => "mmd",
            Self::Tachie => "tachie",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Descriptor {
    kind: ModelKind,
    source: String,
    value: String,
    id: String,
    sprite: Option<Value>,
    outfits: Option<HashSet<String>>,
}

#[derive(Clone, Default)]
struct Background {
    id: Option<String>,
    path: Option<String>,
    label: String,
    tint: Option<u32>,
    pixels: Option<Pixels>,
    error: Option<&'static str>,
}

struct Cue {
    value: ActCue,
    expires: f64,
    duration_ms: u64,
    aura: Option<String>,
    emotion: bool,
    fresh: bool,
}

struct OutfitLayer {
    id: String,
    z: i64,
    visible: bool,
    pixels: Pixels,
}

#[derive(Default)]
struct Portrait {
    base: Option<Pixels>,
    expressions: BTreeMap<String, Pixels>,
    mouths: BTreeMap<String, Pixels>,
    blink: Option<Pixels>,
    layers: Vec<OutfitLayer>,
    scale: f32,
    offset: [f32; 2],
}

#[derive(Clone, Copy)]
enum StageMessage {
    General(&'static str),
    Scene(&'static str),
}

/// The one companion surface. Default never reads files or starts a renderer.
#[derive(Default)]
pub(crate) struct Stage {
    player: worker::Player,
    portrait: Option<Portrait>,
    descriptor: Option<Descriptor>,
    card_override: bool,
    actor: String,
    generation: u64,
    actor_epoch: u64,
    resolving: bool,
    paused: bool,
    hidden: bool,
    error: Option<&'static str>,
    background: Background,
    scenes: Option<SceneLibrary>,
    strip: ControlStripSettings,
    strip_revision: u64,
    strip_saving: bool,
    strip_pending: bool,
    strip_error: Option<&'static str>,
    pub(crate) captions: captions::Captions,
    pub(crate) caption_settings: CaptionsSettings,
    pub(crate) caption_editor: caption_settings::CaptionEditor,
    pub(crate) strip_editor: strip::StripEditor,
    pub(crate) model_editor: customizer::ModelEditor,
    pub(crate) stickers: stickers::Stickers,
    options: String,
    max_fps: u32,
    placement: PositionScale,
    catalogue: Vec<CatalogDescriptor>,
    cue: Option<Cue>,
    aura_generation: u64,
    clock_ms: u64,
    load_timer: Option<tokio::task::JoinHandle<()>>,
    blink_timer: Option<tokio::task::JoinHandle<()>>,
    blinking: bool,
    picked_model: Option<(String, FileHandle)>,
    picker_revision: u64,
    model_import: Option<ModelImport>,
    loading_since: Option<Instant>,
    loading_detail: u8,
    panel: bool,
    tint: TextEdit,
    saving: bool,
    message: Option<StageMessage>,
    mouth: MouthPose,
    spoken_sequence: Option<u64>,
    visibility_revision: u64,
    visibility_saving: bool,
    visibility_reread: bool,
}

impl Drop for Stage {
    fn drop(&mut self) {
        if let Some(operation) = self.model_import.take() {
            operation.cancel();
        }
        if let Some(timer) = self.load_timer.take() {
            timer.abort();
        }
        if let Some(timer) = self.blink_timer.take() {
            timer.abort();
        }
    }
}

impl Stage {
    fn cue_clock(&self) -> f64 {
        self.clock_ms as f64 / 1000.0
    }

    fn dock_collapsed(&self) -> bool {
        self.strip_error.is_none() && self.strip.collapsed
    }

    fn accept_cue(&mut self, actor: &str, mut value: ActCue) -> bool {
        if self.paused
            || self.hidden
            || !targets_actor(actor, &value)
            || !value.intensity.is_finite()
            || value.tag.is_empty()
        {
            return false;
        }
        let model = self.descriptor.as_ref().and_then(|descriptor| {
            self.catalogue
                .iter()
                .find(|model| model.id == descriptor.id)
        });
        let semantic_tag = value.tag.clone();
        let aura = matches!(value.kind, CueKind::Emotion | CueKind::Vfx)
            .then(|| resolve_aura(model, &semantic_tag))
            .flatten();
        let resolved = playable_tag(model, value.kind, &semantic_tag);
        if resolved.is_none() && !(value.kind == CueKind::Emotion && aura.is_some()) {
            return false;
        }
        let emotion = resolved.is_some();
        let tag_for_cue = resolved.unwrap_or(&semantic_tag).to_owned();
        let old_active = self
            .cue
            .as_ref()
            .is_some_and(|cue| cue.value.kind == CueKind::Emotion && cue.emotion);
        if old_active {
            self.release_emotion();
        }
        value.tag = tag_for_cue;
        value.intensity = value.intensity.clamp(0.0, 1.0);
        let duration = value
            .duration_ms
            .map(|ms| ms.min(60_000))
            .unwrap_or(if aura.is_some() {
                DEFAULT_AURA_MS
            } else {
                DEFAULT_CUE_MS
            });
        let expires = self.clock_ms.saturating_add(duration) as f64 / 1000.0;
        if aura.is_some() {
            self.aura_generation = self.aura_generation.wrapping_add(1);
        }
        self.cue = Some(Cue {
            value,
            expires,
            duration_ms: duration,
            aura,
            emotion,
            fresh: true,
        });
        true
    }

    fn release_emotion(&mut self) {
        if let Some(cue) = &self.cue
            && cue.value.kind == CueKind::Emotion
            && cue.emotion
            && (self.player.pixels().is_some() || self.player.loading())
        {
            // VRM treats "neutral" as an unmanaged preset. Fade the actual
            // active morph; the other backends use a neutral command.
            let tag = if self
                .descriptor
                .as_ref()
                .is_some_and(|m| m.kind == ModelKind::Vrm)
            {
                cue.value.tag.as_str()
            } else {
                "neutral"
            };
            self.player.emotion(tag, 0.0);
        }
    }

    fn clear_cue(&mut self) {
        self.release_emotion();
        self.cue = None;
    }

    fn advance_cue(&mut self) -> bool {
        if self
            .cue
            .as_ref()
            .is_some_and(|cue| self.cue_clock() >= cue.expires)
        {
            self.clear_cue();
            true
        } else {
            false
        }
    }

    fn supersede_picker(&mut self) {
        self.picker_revision = self.picker_revision.wrapping_add(1);
        if matches!(self.message, Some(StageMessage::Scene(_))) {
            self.message = None;
        }
    }

    pub(crate) fn close_panel(&mut self) {
        self.supersede_picker();
        self.panel = false;
        self.picked_model = None;
    }

    /// Consumed samples of the shell's current reply ticket only. A quiet
    /// frame advances the sequence even when the mouth is already closed.
    pub(crate) fn spoken_sample(&mut self, actor: &str, seq: u64, pose: MouthPose) {
        if self.paused
            || self.hidden
            || actor.is_empty()
            || self.actor != actor
            || !pose.level.is_finite()
            || self.spoken_sequence.is_some_and(|last| seq <= last)
        {
            return;
        }
        self.spoken_sequence = Some(seq);
        self.set_mouth(pose);
    }

    fn set_mouth(&mut self, mut pose: MouthPose) {
        pose.level = pose.level.clamp(0., 1.);
        if self.mouth == pose {
            return;
        }
        self.mouth = pose;
        if self.player.pixels().is_some() || self.player.loading() {
            self.player.lip_sync(pose);
        }
    }

    #[cfg(all(test, feature = "ui-test"))]
    pub(crate) fn mouth_pose(&self) -> MouthPose {
        self.mouth
    }

    /// Chat owns the turn fence. A stop for that turn must not reach a new actor.
    pub(crate) fn stop_motion(&mut self, actor: &str) {
        if !actor.is_empty() && self.actor == actor {
            self.player.stop_motion();
        }
    }

    #[cfg(all(test, feature = "ui-test"))]
    pub(crate) fn prepare_spine_test(&mut self) {
        // Keep the native worker asleep so the shell test can inspect the
        // actual commands before a frame drains them.
        assert!(self.descriptor.is_none());
        let document = serde_json::json!({"extensions":{"airi":{"spine":{
            "file":concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/test-models/synthetic/synthetic.zip")
        }}}});
        self.descriptor = descriptor(card_model(&document), &[], None).unwrap();
        self.player.prepare_spine_test();
    }

    #[cfg(all(test, feature = "ui-test"))]
    pub(crate) fn pending_motion(&self) -> (bool, usize) {
        self.player.pending_motion()
    }

    fn clear_actor(&mut self) {
        self.actor_epoch = self.actor_epoch.wrapping_add(1);
        self.stickers.cancel_gesture();
        if let Some(timer) = self.blink_timer.take() {
            timer.abort();
        }
        self.blinking = false;
        self.player.clear();
        self.portrait = None;
        self.descriptor = None;
        self.card_override = false;
        self.cue = None;
        self.mouth = MouthPose::default();
        self.spoken_sequence = None;
        self.error = None;
    }
}

/// The stage's resolved choice, not a claim that a renderer produced a frame.
pub(crate) enum DisplaySelection<'a> {
    Resolving,
    NoCharacter,
    NoBody,
    Unavailable,
    Inline,
    Override(Option<&'a str>),
    Profile(Option<&'a str>),
}

pub(crate) fn display_selection(s: &State) -> DisplaySelection<'_> {
    let stage = &s.stage;
    if s.card_id.is_empty() {
        return DisplaySelection::NoCharacter;
    }
    if stage.resolving || stage.actor != s.card_id {
        return DisplaySelection::Resolving;
    }
    let id = stage.descriptor.as_ref().map(|model| model.id.as_str());
    if stage.card_override {
        return match id {
            Some("") => DisplaySelection::Inline,
            None if stage.error.is_none() => DisplaySelection::NoBody,
            _ => DisplaySelection::Override(id),
        };
    }
    if id.is_none() && stage.error.is_some() {
        return DisplaySelection::Unavailable;
    }
    DisplaySelection::Profile(id)
}

/// Controls are usable even when a card, model or background cannot be opened.
pub(crate) fn refresh_strip(s: &mut State) {
    if !s.ready() {
        return;
    }
    s.stage.strip_revision = s.stage.strip_revision.wrapping_add(1);
    let revision = s.stage.strip_revision;
    s.stage.strip_pending = true;
    if s.stage.strip_saving {
        return;
    }
    s.task(
        |runtime| async move { runtime.strip_for_display().await },
        move |s, result| {
            if s.stage.strip_revision != revision {
                return;
            }
            s.stage.strip_pending = false;
            match result {
                Ok(strip) => {
                    s.stage.strip = strip;
                    s.stage.strip_error = None;
                }
                Err(_) => {
                    s.stage.strip_error = Some("Could not read stage controls. Retry from More.")
                }
            }
        },
    );
}

/// Read authoritative selections off the event loop; reject superseded results.
pub(crate) fn refresh(s: &mut State) {
    if !s.ready() {
        return;
    }
    s.stage.generation = s.stage.generation.wrapping_add(1);
    let generation = s.stage.generation;
    let visibility_revision = s.stage.visibility_revision;
    if s.stage.visibility_saving {
        s.stage.visibility_reread = true;
    }
    let card_id = s.card_id.clone();
    if s.stage.actor != card_id {
        s.stage.captions.stop();
        s.stage.clear_actor();
        cancel_picker(s);
        crate::adaptive::close_model(s);
        s.stage.message = None;
        s.stage.actor = card_id.clone();
    }
    refresh_strip(s);
    caption_settings::refresh(s);
    stickers::refresh(s);
    s.stage.resolving = true;
    s.stage.loading_since = Some(Instant::now());
    s.stage.loading_detail = 0;
    if let Some(timer) = s.stage.load_timer.take() {
        timer.abort();
    }
    let app = s.app.clone();
    s.stage.load_timer = Some(s.executor.spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        app.update(move |s, _| {
            if s.stage.generation == generation && (s.stage.resolving || s.stage.player.loading()) {
                s.stage.loading_detail = 1;
            }
        });
        tokio::time::sleep(Duration::from_secs(5)).await;
        app.update(move |s, _| {
            if s.stage.generation == generation && (s.stage.resolving || s.stage.player.loading()) {
                s.stage.loading_detail = 2;
            }
        });
    }));
    let previous = s.stage.descriptor.clone();
    let previous_background = s.stage.background.clone();
    let previous_options = s.stage.options.clone();
    let previous_fps = s.stage.max_fps;
    let retry = s.stage.error.is_some() || s.stage.player.error().is_some();
    s.task(move |runtime| async move {
        let card = if card_id.is_empty() { None } else {
            runtime.card(&card_id).await.map_err(|_| "Your character could not be opened. Please try again.")?
        };
        let models = runtime.settings::<StageModelSettings>().await.map_err(|_| "Your model settings could not be opened.")?;
        let window = runtime.settings::<StageWindowSettings>().await.map_err(|_| "Your stage visibility could not be opened.")?;
        let positioning = runtime.settings::<PositioningSettings>().await.map_err(|_| "Your model placement could not be opened.")?;
        let (card_override, selection) = if let Some(card) = &card {
            let document: Value = serde_json::from_str(&card.document).map_err(|_| "Your character document could not be opened.")?;
            let selected = airi(&document).find_map(|extension|
                nonempty(extension.pointer("/active_state/activeBackgroundId"))
                    .or_else(|| nonempty(extension.pointer("/modules/activeBackgroundId")))).map(str::to_owned);
            runtime.seed_scene_for_card(card_id.clone(), selected).await.map_err(|_| "Your character background could not be opened.")?;
            let choice = card_model(&document);
            (!matches!(choice, CardModel::Profile), descriptor(choice, &models.catalog, Some(&models.model_id)))
        } else if card_id.is_empty() {
            (false, Ok(None))
        } else {
            (false, Err("The active character could not be found. Choose another character."))
        };
        let scenes = runtime.scenes().await.map_err(|_| "Your backgrounds could not be opened. Please try again.")?;
        let (selected, selection_error) = match selection {
            Ok(selected) => (selected, None),
            Err(error) => (None, Some(error)),
        };
        let mut placement = PositionScale::default();
        let (options, max_fps) = match selected.as_ref().map(|model| model.kind) {
            Some(ModelKind::Spine) => {
                let options = runtime.renderer_for_stage::<SpineSettings>().await.map_err(|_| "Your Spine settings could not be opened.")?;
                placement = options.scale_pos;
                (serde_json::to_string(&options).map_err(|_| INVALID_MODEL)?, options.max_fps)
            }
            Some(ModelKind::Mmd) => {
                let options = runtime.renderer_for_stage::<MmdSettings>().await.map_err(|_| "Your MMD settings could not be opened.")?;
                (serde_json::to_string(&options).map_err(|_| INVALID_MODEL)?, 0)
            }
            Some(ModelKind::Live2d) => {
                let options = runtime.renderer_for_stage::<Live2dSettings>().await.map_err(|_| "Your Live2D settings could not be opened.")?;
                (serde_json::to_string(&options).map_err(|_| INVALID_MODEL)?, options.live2d_max_fps)
            }
            _ => ("{}".to_owned(), 0),
        };
        if let Some(model) = &selected {
            let key = if model.id.is_empty() { &model.value } else { &model.id };
            if let Some(saved) = positioning.models.get(key) { placement = *saved; }
        }
        let active = scenes.active_for((!card_id.is_empty()).then_some(card_id.as_str())).cloned();
        let cache = runtime.cache_directory().map_err(|_| "Your model cache could not be opened.")?;
        let retained = !retry && selected == previous && options == previous_options && max_fps == previous_fps;
        let imported = match &selected {
            Some(model) if !retained && model.source == "file" && model.value.starts_with(MODEL_ASSET_PREFIX) => {
                Some(runtime.model_asset_path(model.kind.key(), &model.value).await.map_err(|_| MISSING_FILE))
            }
            _ => None,
        };
        let decoded = tokio::task::spawn_blocking(move || {
            let background = match active {
                None => Background::default(),
                Some(scene) if previous_background.id.as_deref() == Some(scene.id.as_str())
                    && previous_background.path == scene.image_path && previous_background.tint == scene.tint
                    && previous_background.error.is_none() => previous_background,
                Some(scene) => {
                    let decoded = scene.image_path.as_ref().map(|path| decode_image(Path::new(path)));
                    Background {
                        id: Some(scene.id), path: scene.image_path, label: scene.label, tint: scene.tint,
                        pixels: decoded.as_ref().and_then(|value| value.as_ref().ok()).cloned(),
                        error: decoded.and_then(Result::err).map(|_| "The background image could not be opened. Choose another image or try again."),
                    }
                }
            };
            // No replacement means the live player owns *all* of its state,
            // including any failure delivered while this refresh was decoding.
            let replacement = if let Some(error) = selection_error { Some(Err(error)) }
            else if retained { None }
            else { Some(selected.as_ref().map(|model| {
                if let Some(path) = imported {
                    let path = path?;
                    if model.kind == ModelKind::Tachie {
                        return Ok(Prepared::Portrait(Box::new(Portrait {
                            base: Some(decode_image(&path)?), scale: 1.0, ..Default::default()
                        })));
                    }
                    return Ok(Prepared::Native(path, cache.join("model-cache")));
                }
                if model.kind == ModelKind::Tachie {
                    load_portrait(model, &cache).map(Box::new).map(Prepared::Portrait)
                } else {
                    resolve_asset(&model.value, &model.source, &cache)
                        .map(|path| Prepared::Native(path, cache.join("model-cache")))
                }
            }).transpose()) };
            (background, selected, replacement)
        }).await.map_err(|_| "Your model could not be opened. Please try again.")?;
        Ok::<_, &'static str>((card_id, card_override, models.catalog, window, scenes, placement, options, max_fps, decoded))
    }, move |s, result| {
        if generation != s.stage.generation { return; }
        s.stage.resolving = false;
        match result {
            Err(message) => { clear_replaced_model(s); s.stage.error = Some(message); }
            Ok((card, card_override, catalogue, window, scenes, placement, options, max_fps, (background, selected, replacement))) => {
                if s.card_id != card { return; }
                s.stage.actor = card;
                s.stage.background = background;
                s.stage.scenes = Some(scenes);
                if !s.stage.visibility_saving
                    && s.stage.visibility_revision == visibility_revision
                {
                    apply_hidden(s, !window.visible);
                }
                s.stage.catalogue = catalogue;
                s.stage.placement = placement;
                if let Some(prepared) = replacement {
                    clear_replaced_model(s);
                    s.stage.descriptor = selected;
                    s.stage.options = options;
                    s.stage.max_fps = max_fps;
                    match prepared {
                        Err(error) => s.stage.error = Some(error),
                        Ok(Some(Prepared::Native(path, cache_root))) => {
                            if let Some(kind) = s.stage.descriptor.as_ref().and_then(|model| model.kind.native()) {
                                s.stage.player.load(kind, path, cache_root, s.stage.options.clone(), max_fps, s.app.clone());
                                s.stage.player.pause(s.stage.paused || s.stage.hidden);
                            }
                        }
                        Ok(Some(Prepared::Portrait(portrait))) => s.stage.portrait = Some(*portrait),
                        Ok(None) => {}
                    }
                }
                s.stage.card_override = card_override;
            }
        }
        if !s.stage.player.loading() { finish_loading(&mut s.stage); }
        arm_blink(s);
    });
}

fn clear_replaced_model(s: &mut State) {
    // A new model for the same card keeps the actor ID. Retire the old ticket
    // before resetting its sample sequence, but not on the first model load.
    if s.stage.descriptor.is_some() {
        s.cancel_pending_speech();
    }
    s.stage.clear_actor();
}

fn finish_loading(stage: &mut Stage) {
    stage.loading_since = None;
    stage.loading_detail = 0;
    if let Some(timer) = stage.load_timer.take() {
        timer.abort();
    }
}

enum Prepared {
    Native(PathBuf, PathBuf),
    Portrait(Box<Portrait>),
}

fn arm_blink(s: &mut State) {
    let enabled = !s.stage.paused
        && !s.stage.hidden
        && !s.theme.reduced_motion
        && s.stage
            .portrait
            .as_ref()
            .is_some_and(|portrait| portrait.blink.is_some());
    if !enabled {
        if let Some(timer) = s.stage.blink_timer.take() {
            timer.abort();
        }
        s.stage.blinking = false;
        return;
    }
    if s.stage.blink_timer.is_some() {
        return;
    }
    let epoch = s.stage.actor_epoch;
    let app = s.app.clone();
    s.stage.blink_timer = Some(s.executor.spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(4)).await;
            app.update_if(move |s, _| {
                if s.stage.actor_epoch != epoch
                    || s.stage.paused
                    || s.stage.hidden
                    || s.theme.reduced_motion
                {
                    return false;
                }
                s.stage.blinking = true;
                true
            });
            tokio::time::sleep(Duration::from_millis(140)).await;
            app.update_if(move |s, _| {
                if s.stage.actor_epoch != epoch || !s.stage.blinking {
                    return false;
                }
                s.stage.blinking = false;
                true
            });
        }
    }));
}

pub(crate) fn accepts_reply(s: &State) -> bool {
    !s.stage.paused && !s.stage.hidden
}

pub(crate) fn interrupt(s: &mut State) {
    s.cancel_pending_speech();
    s.stage.stickers.cancel_gesture();
    s.stage.captions.stop();
    s.stage.clear_cue();
    s.stage.player.stop_motion();
    spoken_level(s, MouthPose::default());
}

/// Pause native cadence without losing the selected character or scene.
pub(crate) fn pause(s: &mut State, paused: bool) {
    if s.stage.paused == paused {
        return;
    }
    s.stage.paused = paused;
    s.stage.player.pause(paused || s.stage.hidden);
    if paused {
        interrupt(s);
    } else {
        // Invalidate admissions queued while the stage could not consume them.
        s.cancel_pending_speech();
    }
    arm_blink(s);
}

/// Actor routing precedes both turn ordering and model-specific playability.
pub(crate) fn targets_actor(actor: &str, value: &ActCue) -> bool {
    !actor.is_empty() && (value.actor_id == actor || value.actor_id == "default")
}

/// Apply only cues belonging to the visible stage actor. Motion and VFX never become morphs.
pub(crate) fn cue(s: &mut State, value: ActCue) {
    if s.stage.spine_motion(&s.card_id, &value) || !s.stage.accept_cue(&s.card_id, value) {
        return;
    }
    let active = s.stage.cue.as_ref().unwrap();
    if active.value.kind == CueKind::Emotion
        && active.emotion
        && (s.stage.player.pixels().is_some() || s.stage.player.loading())
    {
        s.stage
            .player
            .emotion(&active.value.tag, active.value.intensity);
    }
}

/// Applying a new scene needs a second write to select it, and a visibility
/// receipt can schedule a reversal. Keep admission open through the final receipt.
pub(crate) fn committing(s: &State) -> bool {
    s.stage.saving || s.stage.strip_saving || s.stage.visibility_saving
}

// Coalesce fast reversals behind one write. The view already reflects the latest intent.
fn save_visibility(s: &mut State, previous_hidden: bool) {
    let hidden = s.stage.hidden;
    s.stage.visibility_saving = true;
    s.task(
        move |runtime| async move {
            runtime
                .update::<StageWindowSettings>(move |settings| settings.visible = !hidden)
                .await
        },
        move |s, result| {
            // A refresh started during this write may still be decoding a model.
            s.stage.visibility_revision = s.stage.visibility_revision.wrapping_add(1);
            s.stage.visibility_saving = false;
            match result {
                Ok(saved) if s.stage.hidden != !saved.visible => {
                    save_visibility(s, !saved.visible);
                    return;
                }
                Err(_) if s.stage.hidden == hidden => {
                    apply_hidden(s, previous_hidden);
                    let message = "Your stage visibility could not be saved. Please try again.";
                    if s.mobile {
                        s.notice = Some(message.into());
                    } else {
                        s.stage.message = Some(StageMessage::General(message));
                    }
                }
                _ => {}
            }
            if std::mem::take(&mut s.stage.visibility_reread) {
                refresh(s);
            }
        },
    );
}

fn apply_hidden(s: &mut State, hidden: bool) {
    let changed = s.stage.hidden != hidden;
    s.stage.hidden = hidden;
    s.stage.player.pause(s.stage.paused || hidden);
    if changed {
        if hidden {
            interrupt(s);
        } else {
            s.cancel_pending_speech();
        }
    }
    arm_blink(s);
}

/// Stop or unscoped PCM. Neither is a sample from the current reply.
pub(crate) fn spoken_level(s: &mut State, pose: MouthPose) {
    let pose = if pose.level.is_finite() && accepts_reply(s) {
        pose
    } else {
        MouthPose::default()
    };
    s.stage.spoken_sequence = None;
    s.stage.set_mouth(pose);
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = s.stage.player.poll();
    let now = tx.clock();
    s.stage.clock_ms = (now.max(0.0) * 1_000.0).round() as u64;
    if let Some(cue) = &mut s.stage.cue
        && cue.fresh
    {
        cue.expires = s.stage.clock_ms.saturating_add(cue.duration_ms) as f64 / 1000.0;
        cue.fresh = false;
    }
    changed |= s.stage.advance_cue();
    if let Some(cue) = &s.stage.cue {
        tx.wake_at_key(CUE_WAKE, cue.expires);
    } else {
        tx.cancel_wake(CUE_WAKE);
    }
    if s.stage.loading_since.is_some() && !s.stage.resolving && !s.stage.player.loading() {
        finish_loading(&mut s.stage);
        return true;
    }
    changed
}

/// True only when real model pixels are mounted, never for loading or fallback art.
pub(crate) fn character_visible(s: &State) -> bool {
    matches!(s.screen, Screen::Stage | Screen::Chat)
        && !s.stage.paused
        && !s.stage.hidden
        && s.stage.error.is_none()
        && s.stage.player.error().is_none()
        && (s.stage.player.pixels().is_some()
            || s.stage.portrait.as_ref().is_some_and(|p| p.base.is_some()))
}

fn airi(document: &Value) -> impl Iterator<Item = &Value> {
    [
        document.pointer("/extensions/airi"),
        document.pointer("/data/extensions/airi"),
    ]
    .into_iter()
    .flatten()
    .filter(|value| value.is_object())
}

enum CardModel<'a> {
    Inline(ModelKind, &'a Value, &'a Value),
    Catalog(&'a str),
    Invalid,
    NoBody,
    Profile,
}

// Inline assets take priority across both root and wrapped documents. A blank
// mirror is cleared; a malformed explicit choice must not select another model.
fn card_model(document: &Value) -> CardModel<'_> {
    for extension in airi(document) {
        for kind in [
            ModelKind::Vrm,
            ModelKind::Live2d,
            ModelKind::Mmd,
            ModelKind::Spine,
            ModelKind::Tachie,
        ] {
            if let Some(value) = extension.get(kind.key()).filter(|value| !value.is_null()) {
                return CardModel::Inline(kind, value, document);
            }
        }
    }
    for extension in airi(document) {
        for selection in [
            extension.get("active_state"),
            extension.get("modules"),
            Some(extension),
        ]
        .into_iter()
        .flatten()
        {
            if selection.is_null() {
                continue;
            }
            let Some(selection) = selection.as_object() else {
                return CardModel::Invalid;
            };
            match selection.get("displayModelId") {
                None | Some(Value::Null) => {}
                Some(Value::String(id)) if id.trim().is_empty() => {}
                Some(Value::String(id)) => return CardModel::Catalog(id.trim()),
                _ => return CardModel::Invalid,
            }
        }
    }
    // Only a completed starter's explicit no-body choice opts out of the
    // profile default. Legacy clears still inherit it; a later pick wins above.
    if anima_runtime::onboarding::starter_without_body(document) {
        CardModel::NoBody
    } else {
        CardModel::Profile
    }
}

fn nonempty(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn descriptor(
    choice: CardModel<'_>,
    catalogue: &[CatalogDescriptor],
    fallback_model_id: Option<&str>,
) -> Result<Option<Descriptor>, &'static str> {
    let id = match choice {
        CardModel::Invalid => return Err(INVALID_MODEL),
        CardModel::NoBody => return Ok(None),
        CardModel::Catalog(id) => id,
        CardModel::Profile => {
            let Some(id) = fallback_model_id.filter(|id| !id.trim().is_empty()) else {
                return Ok(None);
            };
            id
        }
        CardModel::Inline(kind, value, document) => {
            if kind != ModelKind::Tachie && !value.is_object() {
                return Err(INVALID_MODEL);
            }
            let file = nonempty(value.get("file"))
                .or_else(|| nonempty(value.get("url")))
                .or_else(|| {
                    (kind == ModelKind::Tachie)
                        .then(|| value.as_str())
                        .flatten()
                })
                .unwrap_or("");
            let source = nonempty(value.get("source")).unwrap_or(
                if file.starts_with("http://") || file.starts_with("https://") {
                    "url"
                } else {
                    "file"
                },
            );
            if source != "file" && source != "url" {
                return Err(INVALID_MODEL);
            }
            if source == "url" && !valid_remote(file) {
                return Err(INVALID_MODEL);
            }
            let sprite = (kind == ModelKind::Tachie).then(|| value.clone());
            if file.is_empty() && kind != ModelKind::Tachie {
                return Err(
                    "The character names a model but has no model file. Choose a model file.",
                );
            }
            let outfits = sprite.as_ref().and_then(|_| portrait_defaults(document));
            return Ok(Some(Descriptor {
                kind,
                source: source.to_owned(),
                value: file.to_owned(),
                id: String::new(),
                sprite,
                outfits,
            }));
        }
    };
    let mut matching = catalogue.iter().filter(|model| model.id == id);
    let model = matching.next().ok_or(UNKNOWN_MODEL)?;
    if matching.next().is_some() {
        return Err(INVALID_MODEL);
    }
    let kind = match model.format {
        CatalogFormat::Vrm => ModelKind::Vrm,
        CatalogFormat::Live2dZip | CatalogFormat::Live2dDirectory => ModelKind::Live2d,
        CatalogFormat::SpineZip => ModelKind::Spine,
        CatalogFormat::PmxZip | CatalogFormat::PmxDirectory | CatalogFormat::Pmd => ModelKind::Mmd,
    };
    let (source, value) = if !model.file.trim().is_empty() {
        ("file", model.file.trim())
    } else {
        ("url", model.url.trim())
    };
    if value.is_empty() || source == "url" && !valid_remote(value) {
        return Err(INVALID_MODEL);
    }
    Ok(Some(Descriptor {
        kind,
        source: source.to_owned(),
        value: value.to_owned(),
        id: id.to_owned(),
        sprite: None,
        outfits: None,
    }))
}

/// Colour accents for the four saved aura groups, with a neutral fallback.
fn aura_colour(aura: &str) -> rune::Color {
    let hex = match aura {
        "fire" => "#f97316",
        "electric" => "#facc15",
        "magic" => "#a855f7",
        "verdant" => "#22c55e",
        _ => "#9ca3af",
    };
    rune::color::hex(hex).unwrap_or(rune::Color::WHITE)
}

/// Saved bindings take precedence over canonical defaults; keys and keywords
/// are compared exactly, case-insensitively, without substring matching.
fn resolve_aura(model: Option<&CatalogDescriptor>, tag: &str) -> Option<String> {
    let tag = tag.trim();
    if tag.is_empty() {
        return None;
    }
    let bindings = model
        .and_then(|model| model.vfx_mappings.as_ref())
        .and_then(Value::as_object);
    if let Some(bindings) = bindings
        && let Some((key, _)) = bindings.iter().find(|(key, words)| {
            key.trim().eq_ignore_ascii_case(tag)
                && words
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string))
        })
    {
        return Some(key.trim().to_ascii_lowercase());
    }
    if let Some(aura) = Aura::ALL
        .into_iter()
        .find(|aura| aura.key().eq_ignore_ascii_case(tag))
    {
        return Some(aura.key().to_owned());
    }
    if let Some(bindings) = bindings {
        for (key, words) in bindings {
            let key = key.trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            let Some(words) = words.as_array() else {
                continue;
            };
            if !words.iter().all(Value::is_string) {
                continue;
            }
            if words
                .iter()
                .filter_map(|word| word.as_str())
                .map(str::trim)
                .any(|word| word.eq_ignore_ascii_case(tag))
            {
                return Some(key);
            }
        }
    }
    Aura::ALL
        .into_iter()
        .find(|aura| {
            aura.defaults()
                .iter()
                .any(|word| word.eq_ignore_ascii_case(tag))
        })
        .map(|aura| aura.key().to_owned())
}

fn cue_label(cue: &Cue) -> String {
    let bounded = |value: &str| {
        value
            .chars()
            .filter(|ch| !ch.is_control())
            .take(32)
            .collect()
    };
    if let Some(aura) = cue.aura.as_deref() {
        if let Some(known) = Aura::ALL
            .into_iter()
            .find(|group| group.key().eq_ignore_ascii_case(aura))
        {
            return known.key().to_owned();
        }
        return bounded(aura);
    }
    bounded(&cue.value.tag)
}

fn playable_tag<'a>(
    model: Option<&'a CatalogDescriptor>,
    kind: CueKind,
    tag: &'a str,
) -> Option<&'a str> {
    if kind == CueKind::Vfx {
        return Some(tag);
    }
    let rows = model.and_then(|model| match kind {
        CueKind::Emotion => model.expression_capabilities.as_ref(),
        CueKind::Motion => model.motion_capabilities.as_ref(),
        CueKind::Vfx => None,
    });
    let Some(rows) = rows.filter(|rows| !rows.is_empty()) else {
        return Some(tag);
    };
    let (key, usable) = matching_capability(rows, tag)?;
    usable.then_some(key)
}

fn matching_capability<'a>(rows: &'a [Value], tag: &str) -> Option<(&'a str, bool)> {
    for row in rows {
        let Some(key) = nonempty(row.get("rawKey")) else {
            continue;
        };
        if key.eq_ignore_ascii_case(tag)
            || nonempty(row.get("label")).is_some_and(|label| label.eq_ignore_ascii_case(tag))
        {
            // Older catalogs can contain colliding aliases. The first matching
            // row owns the cue even when disabled; never play a later alias.
            let usable = row.get("usable").and_then(Value::as_bool).unwrap_or(true);
            return Some((key, usable));
        }
    }
    None
}

fn decode_image(path: &Path) -> Result<Pixels, &'static str> {
    let file = std::fs::File::open(path).map_err(|_| "The image file could not be opened.")?;
    if file
        .metadata()
        .map_err(|_| "The image file could not be opened.")?
        .len()
        > 64 * 1024 * 1024
    {
        return Err("This image is too large. Choose a smaller image.");
    }
    let mut reader = image::ImageReader::new(std::io::BufReader::new(file))
        .with_guessed_format()
        .map_err(|_| "This image format could not be opened.")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| "The image could not be decoded. Choose another image.")?
        .into_rgba8();
    Ok(Pixels::from_rgba(
        image.width(),
        image.height(),
        image.into_raw(),
    ))
}

fn portrait_defaults(document: &Value) -> Option<HashSet<String>> {
    // The card editor prefers the wrapped AIRI object, even when the sprite
    // itself came from the flat extension. A null list inherits root outfits.
    let rows = airi(document)
        .last()
        .and_then(|extension| extension.get("outfits"))
        .filter(|value| !value.is_null())
        .or_else(|| document.get("outfits"))?
        .as_array()?;
    Some(
        rows.iter()
            .filter(|row| row.get("defaultEnabled").and_then(Value::as_bool) == Some(true))
            .filter_map(|row| row.get("id")?.as_str())
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

fn load_portrait(model: &Descriptor, cache: &Path) -> Result<Portrait, &'static str> {
    let mut raw = model.sprite.clone().ok_or(INVALID_MODEL)?;
    let mut origin = None;
    if let Some(json) = raw
        .as_str()
        .filter(|value| value.trim_start().starts_with('{'))
    {
        raw = serde_json::from_str(json).map_err(|_| "The portrait manifest is not valid JSON.")?;
    }
    let is_manifest =
        raw.get("baseSprite").is_none() && model.value.to_ascii_lowercase().ends_with(".json");
    if is_manifest {
        let path = resolve_asset(&model.value, &model.source, cache)?;
        if std::fs::metadata(&path).map_err(|_| MISSING_FILE)?.len() > 1024 * 1024 {
            return Err("The portrait manifest is too large.");
        }
        let bytes = std::fs::read(&path).map_err(|_| MISSING_FILE)?;
        raw = serde_json::from_slice(&bytes)
            .map_err(|_| "The portrait manifest is not valid JSON.")?;
        origin = path.parent().map(Path::to_path_buf);
    }
    let decoded = std::cell::RefCell::new(BTreeMap::<PathBuf, Pixels>::new());
    let sprite = |value: &Value| -> Result<Pixels, &'static str> {
        let value = value
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .ok_or("A portrait sprite is missing or invalid.")?;
        let path = if valid_remote(value) {
            resolve_asset(value, "url", cache)?
        } else {
            let path = local_path(value)?;
            if path.is_absolute() {
                path
            } else if let Some(origin) = &origin {
                origin.join(path)
            } else {
                path
            }
        };
        if let Some(pixels) = decoded.borrow().get(&path) {
            return Ok(pixels.clone());
        }
        let pixels = decode_image(&path)?;
        decoded.borrow_mut().insert(path, pixels.clone());
        Ok(pixels)
    };
    let base = raw
        .get("baseSprite")
        .or_else(|| raw.get("file"))
        .or_else(|| raw.get("url"))
        .or_else(|| raw.is_string().then_some(&raw))
        .ok_or("Choose a base portrait image for this character.")?;
    let maps = |name: &str| -> Result<BTreeMap<String, Pixels>, &'static str> {
        let Some(value) = raw.get(name) else {
            return Ok(BTreeMap::new());
        };
        let map = value
            .as_object()
            .ok_or("A portrait sprite map is invalid.")?;
        map.iter()
            .map(|(tag, value)| {
                if tag.trim().is_empty() {
                    return Err("A portrait sprite tag is invalid.");
                }
                Ok((tag.trim().to_owned(), sprite(value)?))
            })
            .collect()
    };
    let number = |name: &str, default: f32| -> Result<f32, &'static str> {
        raw.get(name)
            .map(|value| {
                value
                    .as_f64()
                    .filter(|value| value.is_finite())
                    .map(|value| value as f32)
                    .filter(|value| value.is_finite())
                    .ok_or("The portrait placement is invalid.")
            })
            .unwrap_or(Ok(default))
    };
    let mut layers = Vec::new();
    let mut ids = HashSet::new();
    let mut layer = |id: Option<&str>, value: &Value| -> Result<(), &'static str> {
        let id = value
            .get("id")
            .map_or(id, Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or("A portrait outfit is missing its name.")?;
        let z = value
            .get("zIndex")
            .map(|value| value.as_i64().ok_or("A portrait layer order is invalid."))
            .transpose()?
            .unwrap_or(0);
        let enabled = value
            .get("defaultEnabled")
            .map(|value| {
                value
                    .as_bool()
                    .ok_or("A portrait outfit selection is invalid.")
            })
            .transpose()?
            .unwrap_or(false);
        if !ids.insert(id.to_owned()) {
            return Err("The portrait has duplicate outfit names.");
        }
        layers.push(OutfitLayer {
            id: id.to_owned(),
            z,
            visible: model
                .outfits
                .as_ref()
                .map_or(enabled, |ids| ids.contains(id)),
            pixels: sprite(
                value
                    .get("path")
                    .ok_or("A portrait outfit image is missing.")?,
            )?,
        });
        Ok(())
    };
    match raw.get("outfitLayers") {
        Some(Value::Array(values)) => {
            for value in values {
                layer(None, value)?;
            }
        }
        Some(Value::Object(values)) => {
            for (id, value) in values {
                layer(Some(id), value)?;
            }
        }
        Some(_) => return Err("The portrait outfit layers are invalid."),
        None => {}
    }
    layers.sort_by_key(|layer| layer.z);
    let scale = number("scale", 1.0)?;
    if scale <= 0.0 {
        return Err("The portrait scale must be greater than zero.");
    }
    Ok(Portrait {
        base: Some(sprite(base)?),
        expressions: maps("expressions")?,
        mouths: maps("mouthSprites")?,
        blink: raw.get("blinkSprite").map(sprite).transpose()?,
        layers,
        scale,
        offset: [number("offsetX", 0.0)?, number("offsetY", 0.0)?],
    })
}

/// A platform picker can temporarily obscure its window. Cancel only on real
/// navigation, actor replacement or shutdown, not a visibility notification.
pub(crate) fn leave(s: &mut State) {
    s.more = false;
    // Folding Chat keeps the same stage and speech ticket. A real pause interrupts it.
    s.stage.stickers.cancel_gesture();
    cancel_picker(s);
    if s.mobile {
        crate::adaptive::back(s);
    }
}

fn cancel_picker(s: &mut State) {
    if let Some(operation) = s.stage.model_import.take() {
        operation.cancel();
    }
    s.stage.close_panel();
}

pub(crate) fn choose_model(s: &mut State, tx: &mut Tx) {
    request_model(s, tx, None);
}

pub(crate) fn menu_key(s: &State) -> &'static str {
    if s.mobile {
        "mobile-menu"
    } else if s.stage.dock_collapsed() {
        "stage-expand"
    } else {
        "stage-more"
    }
}

pub(crate) fn back(s: &mut State) -> bool {
    if s.mobile || !(s.more || s.stage.panel) {
        return false;
    }
    s.more = false;
    s.stage.close_panel();
    true
}

fn request_model(s: &mut State, tx: &mut Tx, kind: Option<ModelKind>) {
    if !s.interactive() || s.stage.saving {
        return;
    }
    if s.card_id.is_empty() {
        s.more = false;
        if s.mobile {
            crate::adaptive::back(s);
        }
        s.navigate(Screen::Cards);
        return;
    }
    s.stage.supersede_picker();
    if let Some(kind) = kind
        && let Some((card, file)) = s.stage.picked_model.take()
    {
        crate::adaptive::close_model(s);
        if s.card_id == card && model_kinds(&file).contains(&kind) {
            save_model(s, card, kind, file);
        }
        return;
    }
    let card = s.card_id.clone();
    let screen = s.screen;
    let revision = s.stage.picker_revision;
    let options = FileDialogOptions {
        title: "Choose a display model".to_owned(),
        ..Default::default()
    }
    .add_to_recent(false)
    .filter(
        "Character models and portraits",
        &[
            "vrm", "pmx", "pmd", "zip", "json", "png", "jpg", "jpeg", "webp",
        ],
    );
    tx.pick_file(options, move |s: &mut State, result, tx| {
        if !s.interactive()
            || s.screen != screen
            || s.card_id != card
            || s.stage.picker_revision != revision
            || s.stage.saving
        {
            return;
        }
        let file = match result {
            Ok(Some(file)) => file,
            Ok(None) => return,
            Err(_) => {
                s.notice = Some("The file picker could not be opened. Please try again.".into());
                return;
            }
        };
        s.more = false;
        // Picker filters are advisory. A returned document must be compatible even
        // when the user started from an explicit format button on desktop.
        let kind = match (model_kinds(&file), kind) {
            ([], _) => {
                let reason =
                    discover::unsupported_file_reason(file.extension().unwrap_or_default());
                s.notice = Some(format!(
                    "{reason} Choose a VRM, Live2D, Spine, MMD or portrait file."
                ));
                return;
            }
            (allowed, Some(kind)) if allowed.contains(&kind) => kind,
            (_, Some(_)) => {
                s.notice = Some(
                    "This file does not match the selected format. Choose another file or format."
                        .into(),
                );
                return;
            }
            ([kind], None) => *kind,
            (_, None) => {
                s.stage.picked_model = Some((card, file));
                if s.mobile {
                    let replace = s.stage.error.is_some() || s.stage.player.error().is_some();
                    crate::adaptive::open_model(s, tx, replace);
                } else {
                    s.stage.panel = true;
                }
                return;
            }
        };
        if s.mobile {
            crate::adaptive::back(s);
        }
        save_model(s, card, kind, file);
    });
}

fn save_model(s: &mut State, card: String, kind: ModelKind, file: FileHandle) {
    s.stage.saving = true;
    s.stage.message = None;
    let revision = s.stage.picker_revision;
    let operation = file.path().is_none().then(ModelImport::default);
    s.stage.model_import = operation.clone();
    let target = card.clone();
    s.task(
        move |runtime| async move {
            if let Some(operation) = operation {
                let extension = file.extension().unwrap_or_default().to_owned();
                runtime
                    .import_card_model(target, kind.key(), &extension, operation, move || {
                        Ok((file.size(), file.reader()?))
                    })
                    .await
                    .map_err(|error| error.to_string())
            } else {
                let path = file
                    .path()
                    .and_then(Path::to_str)
                    .ok_or_else(|| INVALID_MODEL.to_owned())?;
                runtime
                    .set_card_model(&target, kind.key(), path)
                    .await
                    .map(|_| ())
                    .map_err(|_| {
                        "The model selection could not be saved. Please try again.".to_owned()
                    })
            }
        },
        move |s, result| {
            s.stage.saving = false;
            s.stage.model_import = None;
            if s.card_id == card && s.stage.picker_revision == revision {
                match result {
                    Ok(()) => {
                        s.stage.close_panel();
                        s.refresh();
                    }
                    Err(error) => s.notice = Some(error),
                }
            }
        },
    );
}

pub(crate) fn model_formats(s: &State) -> El {
    let mut body = col().w_full().gap(12.0);
    let mut allowed = None;
    if let Some((_, file)) = &s.stage.picked_model {
        allowed = Some(model_kinds(file));
        let name = Path::new(file.name())
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("selected file");
        body = body.child(theme::hint(
            &s.theme,
            &format!("Choose the format for {name}."),
        ));
    }
    for (kind, label) in [
        (ModelKind::Vrm, "VRM"),
        (ModelKind::Live2d, "Live2D"),
        (ModelKind::Spine, "Spine"),
        (ModelKind::Mmd, "MMD"),
        (ModelKind::Tachie, "Portrait (Tachie)"),
    ] {
        if allowed.is_some_and(|kinds| !kinds.contains(&kind)) {
            continue;
        }
        body = body.child(
            theme::tx_button(
                &s.theme,
                &format!("stage-pick-{}", kind.key()),
                label,
                move |s, tx| request_model(s, tx, Some(kind)),
            )
            .disabled(s.stage.saving)
            .w_full(),
        );
    }
    body
}

fn model_kinds(file: &FileHandle) -> &'static [ModelKind] {
    use ModelKind::*;
    let extension = file.extension().unwrap_or_default();
    let is = |kind: &str| extension.eq_ignore_ascii_case(kind);
    if is("vrm") {
        &[Vrm]
    } else if is("pmx") || is("pmd") {
        &[Mmd]
    } else if is("zip") {
        &[Live2d, Spine, Mmd]
    } else if is("json") {
        if file
            .name()
            .rsplit('.')
            .nth(1)
            .is_some_and(|tag| tag.eq_ignore_ascii_case("model3"))
        {
            &[Live2d]
        } else {
            &[Live2d, Tachie]
        }
    } else if is("png") || is("jpg") || is("jpeg") || is("webp") {
        &[Tachie]
    } else {
        &[]
    }
}

#[derive(Clone, Copy)]
enum SceneIntent {
    LibraryOnly,
    ApplyNow,
}

enum SceneSource {
    Image(PathBuf),
    Tint(String),
}

enum SceneAction {
    Add(SceneSource, SceneIntent),
    Select(Option<String>),
    Remove(String),
}

impl SceneAction {
    async fn save(
        self,
        runtime: anima_runtime::RuntimeHandle,
        card: &str,
    ) -> Result<(), &'static str> {
        let (id, failure) = match self {
            Self::Remove(id) => {
                return runtime
                    .remove_scene(id)
                    .await
                    .map(|_| ())
                    .map_err(|_| "This background could not be removed. Please try again.");
            }
            Self::Select(id) => (
                id,
                "The background selection could not be saved. Please try again.",
            ),
            Self::Add(source, intent) => {
                let (tint, path, failure) = match source {
                    SceneSource::Image(path) => (
                        None,
                        Some(path),
                        "The background image could not be saved. Please try again.",
                    ),
                    SceneSource::Tint(tint) => (
                        Some(tint),
                        None,
                        "The background colour could not be saved. Please try again.",
                    ),
                };
                let scene = runtime.add_scene(tint, path).await.map_err(|_| failure)?;
                if matches!(intent, SceneIntent::LibraryOnly) {
                    return Ok(());
                }
                (
                    Some(scene.id),
                    "Background saved but not applied. Select it in the library to try again.",
                )
            }
        };
        if card.is_empty() {
            runtime.select_scene(None, id).await.map_err(|_| failure)
        } else {
            runtime
                .set_card_background(card, id.as_deref().unwrap_or("none"))
                .await
                .map(|_| ())
                .map_err(|_| failure)
        }
    }
}

struct SceneRequest {
    card: String,
    screen: Screen,
    revision: u64,
}

impl SceneRequest {
    fn available(s: &State) -> bool {
        s.interactive() && !s.stage.saving && (s.stage.panel || crate::adaptive::background_open(s))
    }

    fn begin(s: &mut State) -> Option<Self> {
        if !Self::available(s) {
            return None;
        }
        // Supersede an unanswered picker even within the same editor visit.
        s.stage.supersede_picker();
        Some(Self {
            card: s.card_id.clone(),
            screen: s.screen,
            revision: s.stage.picker_revision,
        })
    }

    fn current(&self, s: &State) -> bool {
        Self::available(s)
            && self.screen == s.screen
            && self.card == s.card_id
            && self.revision == s.stage.picker_revision
    }

    fn submit(self, s: &mut State, action: SceneAction) {
        s.stage.saving = true;
        // Library-only writes publish ScenesChanged; no profile or card reload is needed.
        let library_only = matches!(action, SceneAction::Add(_, SceneIntent::LibraryOnly));
        s.task_with_tx(
            move |runtime| async move {
                let result = action.save(runtime, &self.card).await;
                (self, result)
            },
            move |s, (request, result), tx| {
                s.stage.saving = false;
                if !request.current(s) {
                    return;
                }
                match result {
                    Ok(()) if !library_only => s.refresh(),
                    Ok(()) => {}
                    Err(error) => scene_error(s, tx, error),
                }
            },
        );
    }
}

fn scene_error(s: &mut State, tx: &mut Tx, error: &'static str) {
    s.stage.message = Some(StageMessage::Scene(error));
    tx.scroll_into_view("stage-scene-error");
}

fn select_scene(s: &mut State, id: Option<String>) {
    if let Some(request) = SceneRequest::begin(s) {
        request.submit(s, SceneAction::Select(id));
    }
}

fn add_tint(s: &mut State, tx: &mut Tx, intent: SceneIntent) {
    let Some(request) = SceneRequest::begin(s) else {
        return;
    };
    let value = s.stage.tint.text.trim();
    let hex = value.strip_prefix('#').unwrap_or(value);
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        scene_error(
            s,
            tx,
            "Enter a colour such as #586A73 or #FF586A73, then try again.",
        );
        return;
    }
    let source = SceneSource::Tint(value.to_owned());
    request.submit(s, SceneAction::Add(source, intent));
}

fn add_image(s: &mut State, tx: &mut Tx, intent: SceneIntent) {
    let Some(request) = SceneRequest::begin(s) else {
        return;
    };
    tx.open_file(
        FileDialogOptions {
            title: "Choose a background image".to_owned(),
            ..Default::default()
        }
        .add_to_recent(false)
        .filter("Images", &["png", "jpg", "jpeg", "webp"]),
        move |s: &mut State, result, tx| {
            if !request.current(s) {
                return;
            }
            match result {
                Ok(Some(path)) => {
                    request.submit(s, SceneAction::Add(SceneSource::Image(path), intent))
                }
                Ok(None) => {}
                Err(_) => scene_error(
                    s,
                    tx,
                    "The file picker could not be opened. Please try again.",
                ),
            }
        },
    );
}

/// Reusable phone/desktop background editor; mutations use the same runtime selection.
pub(crate) fn scene_controls(s: &State) -> El {
    let t = &s.theme;
    let busy = !SceneRequest::available(s);
    let has_selection = s.stage.scenes.as_ref().is_some_and(|scenes| {
        if s.card_id.is_empty() {
            scenes.active_id().is_some()
        } else {
            scenes.active_for_card(&s.card_id).is_some()
        }
    });
    let mut body = col()
        .key("stage-scene-controls")
        .w_full()
        .gap(16.0)
        .child(theme::hint(
            t,
            if s.card_id.is_empty() {
                "Choose a background for the stage."
            } else {
                "Choose a background for this character."
            },
        ));
    if let Some(scenes) = &s.stage.scenes {
        for scene in scenes.entries() {
            let id = scene.id.clone();
            let selected = s.stage.background.id.as_deref() == Some(scene.id.as_str());
            let mut entry = row().w_full().gap(8.0).center_y().child(
                theme::wrapping_button(
                    t,
                    &format!("stage-scene-{}", scene.id),
                    &scene.label,
                    false,
                    move |s| select_scene(s, Some(id.clone())),
                )
                .selected(selected)
                .disabled(busy)
                .grow(1.0),
            );
            if selected {
                entry = entry.child(
                    text("Selected")
                        .color(t.accent)
                        .font(rune::tok::TextStyle::new(12.0, 500.0)),
                );
            }
            let id = scene.id.clone();
            entry = entry.child(
                theme::button(
                    t,
                    &format!("stage-remove-scene-{}", scene.id),
                    "Remove",
                    move |s| {
                        if let Some(request) = SceneRequest::begin(s) {
                            request.submit(s, SceneAction::Remove(id.clone()));
                        }
                    },
                )
                .disabled(busy),
            );
            body = body.child(entry);
        }
    }
    body = body
        .child(
            theme::tx_button(t, "stage-add-image", "Choose an image", |s, tx| {
                add_image(s, tx, SceneIntent::ApplyNow);
            })
            .disabled(busy),
        )
        .child(
            theme::tx_button(t, "stage-save-image", "Save image for later", |s, tx| {
                add_image(s, tx, SceneIntent::LibraryOnly);
            })
            .disabled(busy),
        )
        .child(theme::field(
            t,
            "stage-tint",
            "Colour (#RRGGBB or #AARRGGBB)",
            &s.stage.tint,
            |s| &mut s.stage.tint,
        ))
        .child(
            theme::tx_button(t, "stage-add-tint", "Use colour", |s, tx| {
                add_tint(s, tx, SceneIntent::ApplyNow);
            })
            .disabled(busy),
        )
        .child(
            theme::tx_button(t, "stage-save-tint", "Save colour for later", |s, tx| {
                add_tint(s, tx, SceneIntent::LibraryOnly);
            })
            .disabled(busy),
        )
        .child(
            theme::button(
                t,
                "stage-clear-background",
                if s.card_id.is_empty() {
                    "Clear background"
                } else {
                    "Use library default"
                },
                |s| select_scene(s, None),
            )
            .disabled(busy || !has_selection),
        );
    if let Some(message) = s.stage.message {
        let alert = match message {
            StageMessage::Scene(error) => text(error).key("stage-scene-error"),
            StageMessage::General(error) => text(error),
        };
        body = body.child(alert.role("alert").color(t.danger).wrap());
    }
    body
}

fn circle(
    t: &theme::Theme,
    key: &str,
    label: &str,
    icon: El,
    press: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .focus_on_press()
        .press_on_return()
        .size(48.0, 48.0)
        .min_w(48.0)
        .min_h(48.0)
        .radius(24.0)
        .center()
        .fill(t.surface)
        .hover_fill(t.subtle)
        .focus_border(t.accent)
        .border(1.0, t.border)
        .on_press(press)
        .child(icon)
}

fn glyph(t: &theme::Theme, name: &str) -> El {
    let line = || el().fill(t.text).radius(1.0);
    match name {
        "more" => row()
            .gap(3.0)
            .child(line().size(3.0, 3.0))
            .child(line().size(3.0, 3.0))
            .child(line().size(3.0, 3.0)),
        "grip" => col()
            .gap(4.0)
            .child(line().size(12.0, 2.0))
            .child(line().size(12.0, 2.0)),
        "chat" => el()
            .size(19.0, 15.0)
            .radius(5.0)
            .border(1.5, t.text)
            .child(line().size(5.0, 3.0).absolute(3.0, 13.0)),
        "mic" => col()
            .items_center()
            .gap(2.0)
            .child(el().size(7.0, 12.0).radius(4.0).border(1.5, t.text))
            .child(line().size(12.0, 2.0))
            .child(line().size(2.0, 3.0)),
        "caption" => text("CC").font(t.kit.ty.ui_medium).color(t.text),
        "edit" => col()
            .gap(4.0)
            .child(
                line()
                    .size(18.0, 2.0)
                    .child(el().absolute(4.0, -2.0).size(4.0, 6.0).fill(t.text)),
            )
            .child(
                line()
                    .size(18.0, 2.0)
                    .child(el().absolute(11.0, -2.0).size(4.0, 6.0).fill(t.text)),
            ),
        "collapse" => line().size(16.0, 2.0),
        "expand" => text("+").font(t.kit.ty.ui_medium).color(t.text),
        // Keep Settings distinct from the More ellipsis without relying on a
        // platform font glyph: a compact target/cog mark is stable everywhere.
        "settings" => el()
            .size(18.0, 18.0)
            .radius(9.0)
            .border(2.0, t.text)
            .center()
            .child(el().size(6.0, 6.0).radius(3.0).fill(t.text)),
        "actor" => col()
            .items_center()
            .gap(3.0)
            .child(el().size(7.0, 7.0).radius(4.0).border(1.5, t.text))
            .child(el().size(14.0, 7.0).radius(4.0).border(1.5, t.text)),
        _ => el().size(18.0, 14.0).radius(4.0).border(1.5, t.text),
    }
}

fn control_ids(settings: &ControlStripSettings) -> Vec<&str> {
    if strip::compact(settings) {
        return strip::DEFAULT
            .into_iter()
            .filter(|id| settings.enabled_buttons.get(*id) != Some(&false))
            .collect();
    }
    let mut seen = HashSet::new();
    settings
        .buttons
        .iter()
        .filter_map(|button| {
            let id = strip::action(&button.id)?;
            // A disabled first occurrence must not reappear via a legacy alias.
            (seen.insert(id)
                && button.enabled
                && settings.enabled_buttons.get(&button.id) != Some(&false)
                && settings.enabled_buttons.get(id) != Some(&false))
            .then_some(id)
        })
        .collect()
}

pub(crate) fn visibility_label(s: &State) -> &'static str {
    if s.stage.hidden {
        "Show character"
    } else {
        "Hide character"
    }
}

pub(crate) fn caption_label(s: &State) -> &'static str {
    if caption_settings::visible(s) {
        "Hide captions"
    } else {
        "Show captions"
    }
}

pub(crate) fn toggle_visibility(s: &mut State) {
    let hidden = !s.stage.hidden;
    set_hidden(s, hidden);
}

fn set_hidden(s: &mut State, hidden: bool) {
    if !s.ready() || s.stage.hidden == hidden {
        return;
    }
    let previous_hidden = s.stage.hidden;
    s.stage.visibility_revision = s.stage.visibility_revision.wrapping_add(1);
    apply_hidden(s, hidden);
    if !s.stage.visibility_saving {
        save_visibility(s, previous_hidden);
    }
}

fn set_collapsed(s: &mut State, collapsed: bool) {
    if !s.ready()
        || s.stage.strip_saving
        || s.stage.strip_error.is_some()
        || s.stage.strip.collapsed == collapsed
    {
        return;
    }
    back(s);
    s.stage.strip_saving = true;
    s.stage.strip_revision = s.stage.strip_revision.wrapping_add(1);
    s.task(
        move |runtime| async move {
            runtime
                .update_control_strip(None, move |strip| strip.collapsed = collapsed)
                .await
        },
        move |s, result| {
            s.stage.strip_saving = false;
            match result {
                Ok(saved) => s.stage.strip = saved,
                Err(_) => {
                    s.notice =
                        Some("Your stage controls could not be saved. Please try again.".into())
                }
            }
            if s.stage.strip_pending {
                refresh_strip(s);
            }
        },
    );
}

fn backgrounds(s: &mut State) {
    s.more = false;
    s.stage.stickers.cancel_gesture();
    s.stage.close_panel();
    s.stage.panel = true;
}

fn set_more(s: &mut State, tx: &mut Tx, open: bool) {
    s.more = open;
    s.stage.close_panel();
    if open {
        s.stage.stickers.cancel_gesture();
        tx.focus("stage-manage-character", true);
    }
}

/// Insets within the actual stage pane, not the containing (possibly split) window.
/// Phone chat covers the lower stage. On a tablet only its resize grip overlaps.
fn overlay_insets(s: &State, cx: &Cx<State>) -> [f32; 4] {
    if s.mobile {
        if let Some([x, y, width, height]) = cx.layout("mobile-stage")
            && let Some([chat_x, chat_y, _, _]) = cx.layout("mobile-conversation")
        {
            if chat_x < x + width - 0.5 {
                return [0.0, 0.0, 0.0, (y + height - chat_y).clamp(0.0, height)];
            }
            if let Some([grip_x, _, _, _]) = cx.layout("mobile-chat-resize") {
                return [0.0, 0.0, (x + width - grip_x).clamp(0.0, width), 0.0];
            }
        }
        return [0.0; 4];
    }
    if s.screen != Screen::Stage {
        return [0.0; 4];
    }
    match s.stage.strip.docked_edge {
        ControlStripDockedEdge::Left => [72.0, 0.0, 0.0, 0.0],
        ControlStripDockedEdge::Top => [0.0, 72.0, 0.0, 0.0],
        ControlStripDockedEdge::Right => [0.0, 0.0, 72.0, 0.0],
        ControlStripDockedEdge::Bottom => [0.0, 0.0, 0.0, 72.0],
    }
}

fn overlay_height(s: &State, cx: &Cx<State>) -> f32 {
    let [_, top, _, bottom] = overlay_insets(s, cx);
    let height = cx
        .layout_size("stage-backdrop")
        .map_or_else(|| cx.window_size().1, |size| size[1]);
    (height - top - bottom).max(0.0)
}

fn controls(s: &State) -> El {
    use ControlStripDockedEdge::{Bottom, Left, Right, Top};
    let t = &s.theme;
    let edge = s.stage.strip.docked_edge;
    let horizontal = matches!(edge, Top | Bottom);
    // Expanding a broken saved strip would require a write to that very
    // section. Keep essential actions reachable without replacing its data.
    let collapsed = s.stage.dock_collapsed();
    let ids = if s.stage.strip_error.is_some() {
        ["stage", "caption"]
            .into_iter()
            .chain(strip::DEFAULT)
            .collect()
    } else if collapsed {
        Vec::new()
    } else {
        control_ids(&s.stage.strip)
    };
    let hide_character = !s.stage.hidden;
    // Keep the drag handle and More reachable even when the custom list overflows.
    let length = 58.0 + (ids.len() + 1) as f32 * 52.0;
    let frame = match edge {
        Left => el().pin(Some(8.0), Some(8.0), None, Some(8.0)).w(58.0),
        Right => el().pin(None, Some(8.0), Some(8.0), Some(8.0)).w(58.0),
        Top => el().pin(Some(8.0), Some(8.0), Some(8.0), None).h(58.0),
        Bottom => el().pin(Some(8.0), None, Some(8.0), Some(8.0)).h(58.0),
    };
    let mut dock = if horizontal {
        row().size(length, 58.0).max_w_full()
    } else {
        col().size(58.0, length).max_h_full()
    }
    .key("stage-controls")
    .padding(4.0)
    .gap(4.0)
    .items_center()
    .radius(28.0)
    .fill(t.surface)
    .border(1.0, t.border)
    .child(circle(
        t,
        "stage-grip",
        "Move companion window",
        glyph(t, "grip"),
        |_, tx| tx.drag_window(),
    ));
    if collapsed {
        return frame.center().child(
            dock.child(
                circle(
                    t,
                    "stage-expand",
                    "Expand stage controls",
                    glyph(t, "expand"),
                    |s, _| set_collapsed(s, false),
                )
                .disabled(s.stage.strip_saving),
            ),
        );
    }
    if !ids.is_empty() {
        let mut actions = if horizontal { row() } else { col() }.gap(4.0);
        for id in ids {
            let action = match id {
                "mic" => circle(
                    t,
                    "stage-mic",
                    "Microphone settings",
                    glyph(t, "mic"),
                    |s, _| s.navigate(Screen::Voice),
                ),
                "chat" => circle(
                    t,
                    "stage-chat",
                    "Open conversation",
                    glyph(t, "chat"),
                    |s, _| s.navigate(Screen::Chat),
                ),
                "actor" => circle(
                    t,
                    "stage-actor",
                    "Choose character",
                    glyph(t, "actor"),
                    |s, _| s.navigate(Screen::Cards),
                ),
                "stage-atmosphere" => circle(
                    t,
                    "stage-scenes",
                    "Background",
                    glyph(t, "stage"),
                    |s, _| backgrounds(s),
                ),
                "settings" => circle(
                    t,
                    "stage-open-settings",
                    "Settings",
                    glyph(t, "settings"),
                    |s, _| s.navigate(Screen::Settings),
                ),
                "stage" => circle(
                    t,
                    "stage-visibility",
                    visibility_label(s),
                    glyph(t, "stage"),
                    move |s, _| set_hidden(s, hide_character),
                ),
                "caption" => circle(
                    t,
                    "stage-caption-toggle",
                    caption_label(s),
                    glyph(t, "caption"),
                    |s, _| caption_settings::toggle(s),
                )
                .role("switch")
                .checked(caption_settings::visible(s))
                .disabled(!caption_settings::can_toggle(s)),
                "edit" => circle(
                    t,
                    "stage-edit",
                    "Edit stage controls",
                    glyph(t, "edit"),
                    |s, _| settings::open_stage(s, StagePage::Controls),
                ),
                "collapse" => circle(
                    t,
                    "stage-collapse",
                    "Collapse stage controls",
                    glyph(t, "collapse"),
                    |s, _| set_collapsed(s, true),
                )
                .disabled(s.stage.strip_saving),
                _ => continue,
            };
            actions = actions.child(action);
        }
        let viewport = if horizontal {
            row().min_w(0.0).h(48.0).scroll_x().scroll_x_wheel(true)
        } else {
            col().min_h(0.0).w(48.0).scroll(ScrollSpec::default())
        };
        dock = dock.child(viewport.grow(1.0).child(actions));
    }
    frame.center().child(
        dock.child(
            circle(t, "stage-more", "More", glyph(t, "more"), |s, tx| {
                set_more(s, tx, !s.more);
            })
            .expanded(s.more),
        ),
    )
}

fn playback_meter(s: &State) -> El {
    let t = &s.theme;
    let mut dot = el().key("stage-playback-dot").size(10., 10.).radius(5.);
    let label = if let Some(seq) = s.stage.spoken_sequence {
        if !t.reduced_motion {
            dot = dot.scale(1. + 0.7 * s.stage.mouth.level);
        }
        dot = dot.fill(t.accent);
        text(format!(
            "{} · level {:.2} · frame {seq}",
            s.card_name, s.stage.mouth.level
        ))
    } else {
        dot = dot.fill(t.muted);
        text("No lip-sync frames yet")
    };
    row()
        .w_full()
        .center_y()
        .gap(6.)
        .child(el().size(22., 22.).center().child(dot))
        .child(
            label
                .key("stage-playback-level")
                .font(t.kit.ty.small)
                .color(t.muted)
                .min_w(0.)
                .grow(1.)
                .wrap_anywhere()
                .max_lines(2)
                .elide_head(),
        )
}

/// Switch only decoded layers on this mounted portrait, never the card defaults.
pub(crate) fn outfit_controls(s: &State) -> El {
    let t = &s.theme;
    let Some(portrait) = s.stage.portrait.as_ref().filter(|p| !p.layers.is_empty()) else {
        return theme::hint(t, "Outfits require a Tachie portrait with outfit layers.")
            .key("stage-outfits-unavailable");
    };
    let epoch = s.stage.actor_epoch;
    let mut controls = col()
        .key(format!("stage-outfits-{epoch}"))
        .w_full()
        .gap(8.)
        .child(theme::hint(
            t,
            "Outfits · temporary until you switch characters",
        ));
    for (index, layer) in portrait.layers.iter().enumerate() {
        let status = if layer.visible { "On" } else { "Off" };
        controls = controls.child(
            theme::tx_button(
                t,
                &format!("stage-outfit-{index}"),
                &format!("{status} · {}", layer.id),
                move |s, tx| {
                    if s.stage.actor_epoch != epoch || s.stage.actor != s.card_id {
                        return;
                    }
                    let Some(layer) = s
                        .stage
                        .portrait
                        .as_mut()
                        .and_then(|p| p.layers.get_mut(index))
                    else {
                        return;
                    };
                    layer.visible = !layer.visible;
                    if s.mobile {
                        crate::adaptive::back(s);
                    } else {
                        back(s);
                    }
                    tx.focus(menu_key(s), tx.by_keys());
                },
            )
            .role("switch")
            .checked(layer.visible),
        );
    }
    controls
}

fn more(s: &State, cx: &Cx<State>) -> El {
    let t = &s.theme;
    let [left, top, right, bottom] = overlay_insets(s, cx).map(|v| v.max(8.0));
    let mut items = col()
        .w_full()
        .gap(8.0)
        .child(theme::button(
            t,
            "stage-manage-character",
            "Characters",
            |s| s.navigate(Screen::Cards),
        ))
        .child(
            theme::tx_button(t, "stage-menu-model", "Choose a model file", choose_model)
                .disabled(s.stage.saving),
        )
        .child(theme::button(
            t,
            "stage-backgrounds",
            "Background",
            backgrounds,
        ))
        .child(theme::button(
            t,
            "stage-voice",
            "Voice and microphone",
            |s| s.navigate(Screen::Voice),
        ))
        .child(playback_meter(s))
        .child(outfit_controls(s))
        .child(theme::button(
            t,
            "stage-more-visibility",
            visibility_label(s),
            |s| {
                back(s);
                toggle_visibility(s);
            },
        ))
        .child(
            theme::button(t, "stage-more-caption-toggle", caption_label(s), |s| {
                back(s);
                caption_settings::toggle(s);
            })
            .role("switch")
            .checked(caption_settings::visible(s))
            .disabled(!caption_settings::can_toggle(s)),
        )
        .child(theme::button(
            t,
            "stage-edit-captions",
            "Caption settings",
            |s| settings::open_stage(s, StagePage::Captions),
        ))
        .child(theme::button(
            t,
            "stage-edit-controls",
            "Edit stage controls",
            |s| settings::open_stage(s, StagePage::Controls),
        ))
        .child(theme::button(
            t,
            "stage-model-customizer",
            "Model customizer",
            |s| settings::open_stage(s, StagePage::Models),
        ))
        .child(theme::button(t, "stage-stickers", "Stickers", |s| {
            settings::open_stage(s, StagePage::Stickers)
        }))
        .child(theme::button(
            t,
            "stage-user-profile",
            "Your profile",
            |s| settings::open_stage(s, StagePage::Profile),
        ));
    if s.stage.strip_error.is_some() {
        items = items.child(
            theme::button(t, "stage-retry-controls", "Retry stage controls", |s| {
                back(s);
                refresh_strip(s);
            })
            .disabled(s.stage.strip_pending),
        );
    } else if !s.stage.strip.collapsed {
        items = items.child(
            theme::button(t, "stage-more-collapse", "Collapse controls", |s| {
                set_collapsed(s, true)
            })
            .disabled(s.stage.strip_saving),
        );
    }
    items = items
        .child(theme::button(t, "stage-appearance", "Appearance", |s| {
            s.navigate(Screen::Appearance)
        }))
        .child(theme::button(t, "stage-settings", "Settings", |s| {
            s.navigate(Screen::Settings)
        }))
        .child(theme::button(t, "stage-quit", "Quit Anima", |s| s.quit()));
    let panel = col()
        .key("stage-more-menu")
        .role("menu")
        .label("Companion actions")
        .w_full()
        .max_w(288.0)
        .h_full()
        .max_h(864.0)
        .min_w(0.0)
        .min_h(0.0)
        .padding(12.0)
        .radius(24.0)
        .fill(t.surface)
        .border(1.0, t.border)
        .child(
            col()
                .key("stage-more-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(items),
        );
    let bounds = el()
        .pin(Some(left), Some(top), Some(right), Some(bottom))
        .items_start();
    let bounds = if left > right {
        bounds.justify_start()
    } else {
        bounds.justify_end()
    };
    bounds.child(panel)
}

fn portrait_view(s: &State, portrait: &Portrait) -> El {
    let emotion = s
        .stage
        .cue
        .as_ref()
        .filter(|cue| cue.value.kind == CueKind::Emotion)
        .map(|cue| cue.value.tag.as_str());
    let base = emotion
        .and_then(|tag| portrait.expressions.get(tag))
        .or_else(|| portrait.expressions.get("neutral"))
        .or(portrait.base.as_ref());
    let mut view = el()
        .key("stage-model-frame")
        .role("img")
        .label("Portrait character")
        .w_full()
        .h_full();
    let layer = |pixels: &Pixels| {
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels_fit(pixels, SurfaceFit::Fit)
    };
    // Inserting an outfit must not remount the sprites above it. Index in
    // the complete, z-sorted wardrobe, not in the visible subset.
    let mut outfits = portrait.layers.iter().enumerate().peekable();
    let outfit = |index: usize, part: &OutfitLayer| {
        layer(&part.pixels).key(format!("stage-portrait-layer-{index}"))
    };
    while let Some((index, part)) = outfits.next_if(|(_, part)| part.z < 0) {
        if part.visible {
            view = view.child(outfit(index, part));
        }
    }
    if let Some(base) = base {
        view = view.child(layer(base).key("stage-portrait-base"));
    }
    for (index, part) in outfits.filter(|(_, part)| part.visible) {
        view = view.child(outfit(index, part));
    }
    let mouth = if s.stage.mouth.level >= 0.1 {
        portrait.mouths.get("open").or_else(|| {
            portrait
                .mouths
                .iter()
                .find(|(key, _)| key.as_str() != "closed")
                .map(|(_, pixels)| pixels)
        })
    } else {
        portrait.mouths.get("closed")
    };
    if let Some(mouth) = mouth {
        view = view.child(layer(mouth).key("stage-portrait-mouth"));
    }
    if s.stage.blinking
        && let Some(blink) = &portrait.blink
    {
        view = view.child(layer(blink).key("stage-portrait-blink"));
    }
    view
}

fn placed_actor(s: &State, model: El) -> El {
    let stage = &s.stage;
    let scale = stage.placement.scale.clamp(0.1, 5.0) as f32;
    let mut x = stage.placement.x as f32;
    let mut y = stage.placement.y as f32;
    let mut model_scale = scale;
    if let Some(portrait) = &stage.portrait {
        let impulse = stage
            .cue
            .as_ref()
            .filter(|cue| cue.value.kind == CueKind::Motion && !s.theme.reduced_motion)
            .map_or(0.0, |cue| cue.value.intensity * 5.0);
        x += portrait.offset[0];
        y += portrait.offset[1] - impulse;
        model_scale *= portrait.scale;
    }
    // Move the fitted frame, not just its paint transform. Opposite insets
    // preserve the fit box; the unscaled backdrop clips the enlarged artwork.
    let (dx, dy) = (x * scale, y * scale);
    el().pin(
        Some(16.0 + dx),
        Some(64.0 + dy),
        Some(16.0 - dx),
        Some(24.0 - dy),
    )
    .center()
    .child(model.scale(model_scale))
}

/// All stage panes share the same artwork and overlays. The dock and chat sit above them.
pub(crate) fn backdrop(s: &State, cx: &mut Cx<State>) -> El {
    let t = &s.theme;
    let stage = &s.stage;
    let mut root = el()
        .key("stage-backdrop")
        .w_full()
        .h_full()
        .fill(t.bg)
        .clip_rounded(0.0);
    if let Some(pixels) = &stage.background.pixels {
        root = root.child(
            el().key("stage-background-image")
                .role("img")
                .label(stage.background.label.clone())
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .pixels_fit(pixels, SurfaceFit::Fill),
        );
    } else if let Some(tint) = stage.background.tint {
        root = root.child(
            el().key("stage-background-colour")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(rune::Color::srgb(tint & 0x00ff_ffff)),
        );
    }
    let mut recovery = None;
    if !stage.hidden {
        let error = stage.error.or(stage.player.error());
        let compact = s.mobile && overlay_height(s, cx) < 280.0;
        let model = if let Some(error) = error {
            col()
                .key("stage-model-error")
                .role("alert")
                .max_w(330.0)
                .gap(if compact { 8.0 } else { 16.0 })
                .padding(if compact { 8.0 } else { 16.0 })
                .radius(24.0)
                .fill(t.surface)
                .child(
                    text("Model unavailable")
                        .hidden(compact)
                        .font(rune::tok::TextStyle::new(18.0, 600.0))
                        .color(t.text),
                )
                .child(text(error).color(t.danger).wrap())
                .child(
                    if compact { row().flex_wrap() } else { col() }
                        .w_full()
                        .gap(8.0)
                        .child(
                            theme::tx_button(
                                t,
                                "stage-change-model",
                                if compact {
                                    "Change model"
                                } else {
                                    "Choose another model"
                                },
                                choose_model,
                            )
                            .disabled(stage.saving),
                        )
                        .child(
                            theme::button(t, "stage-retry-model", "Retry", refresh)
                                .disabled(stage.saving),
                        ),
                )
        } else if let Some(pixels) = stage.player.pixels() {
            el().key("stage-model-frame")
                .role("img")
                .label(format!("{} — native model", s.card_name))
                .w_full()
                .h_full()
                .pixels_fit(pixels, SurfaceFit::Fit)
        } else if let Some(portrait) = &stage.portrait {
            portrait_view(s, portrait)
        } else if stage.resolving || stage.player.loading() {
            col()
                .key("stage-model-loading")
                .role("status")
                .max_w(300.0)
                .padding(16.0)
                .radius(24.0)
                .fill(t.surface)
                .child(theme::hint(
                    t,
                    if stage.loading_detail > 1 {
                        "This model is taking a little longer. You can choose another file."
                    } else if stage.loading_detail > 0 {
                        "Opening your model…"
                    } else {
                        "Opening character…"
                    },
                ))
        } else {
            col()
                .key("stage-no-model")
                .max_w(310.0)
                .padding(if compact { 8.0 } else { 20.0 })
                .gap(if compact { 8.0 } else { 16.0 })
                .radius(28.0)
                .fill(t.surface)
                .child(
                    text(if s.card_id.is_empty() {
                        "Make room for a companion"
                    } else {
                        "Meet your companion"
                    })
                    .hidden(compact)
                    .font(rune::tok::TextStyle::new(22.0, 600.0))
                    .color(t.text)
                    .wrap(),
                )
                .child(
                    theme::hint(
                        t,
                        if s.card_id.is_empty() {
                            "Create or import a character to get started."
                        } else {
                            "Choose a model or portrait for your character."
                        },
                    )
                    .hidden(compact),
                )
                .child(
                    theme::tx_button(
                        t,
                        "stage-choose-model",
                        if stage.saving {
                            "Saving model…"
                        } else if s.card_id.is_empty() {
                            "Choose character"
                        } else {
                            "Choose a model"
                        },
                        |s, tx| request_model(s, tx, None),
                    )
                    .disabled(stage.saving),
                )
        };
        if error.is_none() && (stage.player.pixels().is_some() || stage.portrait.is_some()) {
            root = root.child(placed_actor(s, model));
        } else {
            // Placement belongs to artwork, never to a picker or error action.
            let [left, top, right, bottom] = overlay_insets(s, cx).map(|v| v.max(8.0));
            recovery = Some(
                el().pin(Some(left), Some(top), Some(right), Some(bottom))
                    .center()
                    .child(
                        model
                            .w_full()
                            .min_w(0.0)
                            .min_h(0.0)
                            .max_h_full()
                            .scroll(ScrollSpec::default()),
                    ),
            );
        }
    }
    if accepts_reply(s)
        && let Some(cue) = &stage.cue
        && (cue.value.kind != CueKind::Emotion || cue.aura.is_some())
    {
        // An admitted aura belongs to the stage, even while artwork is unavailable.
        if let Some(aura) = cue.aura.as_deref() {
            let alpha = if t.reduced_motion {
                0.6
            } else {
                cue.value.intensity * 0.6
            };
            let mut effect = el()
                .key("stage-vfx-aura")
                .pin(Some(8.0), Some(8.0), Some(8.0), Some(8.0))
                .radius(32.0)
                .border(2.0, aura_colour(aura).alpha(alpha));
            if !t.reduced_motion {
                // Rune retains even a finished sequence at the same path. Remount
                // only on an accepted aura, not on every redraw of the backdrop.
                effect = el()
                    .key(format!("stage-aura-play-{}", stage.aura_generation))
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .child(effect.sequence(Sequence::new(AURA_FRAMES).release()));
            }
            root = root.child(effect.inert().a11y_hidden());
        }
        let channel = if cue.value.kind == CueKind::Motion {
            "Motion"
        } else {
            "VFX"
        };
        let label = cue_label(cue);
        let [left, _, _, bottom] = overlay_insets(s, cx);
        root = root.child(
            text(format!("{channel} · {label}"))
                .key("stage-cue")
                .role("status")
                .pin(Some(left.max(16.0)), None, None, Some(bottom.max(16.0)))
                .padding(8.0)
                .radius(16.0)
                .fill(t.surface)
                .color(t.muted),
        );
    }
    if accepts_reply(s)
        && let Some(layer) = stickers::overlay(s, cx)
    {
        root = root.child(layer);
    }
    // Recovery actions must remain clickable even under a placed sticker.
    if let Some(card) = recovery {
        root = root.child(card);
    }
    if let Some(message) = stage.background.error {
        let [left, top, right, _] = overlay_insets(s, cx).map(|v| v.max(8.0));
        root = root.child(
            col()
                .key("stage-background-error")
                .role("alert")
                .pin(Some(left), Some(top), Some(right), None)
                .max_w(300.0)
                .max_h(overlay_height(s, cx))
                .padding(12.0)
                .gap(8.0)
                .radius(16.0)
                .fill(t.surface)
                .scroll(ScrollSpec::default())
                .child(text(message).color(t.danger).wrap())
                .child(theme::button(
                    t,
                    "stage-retry-background",
                    "Retry background",
                    refresh,
                ))
                .child(theme::button(
                    t,
                    "stage-change-background",
                    "Choose background",
                    |s| {
                        if s.mobile {
                            crate::adaptive::open_background(s);
                        } else {
                            backgrounds(s);
                        }
                    },
                )),
        );
    }
    if let Some(layer) = captions::overlay(s, cx) {
        root = root.child(layer);
    }
    if let Some(notice) = caption_settings::notice(s, cx) {
        root = root.child(notice);
    }
    root
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let mut view = el()
        .key("companion-stage")
        .w_full()
        .h_full()
        .on_secondary_press(|s: &mut State, _, tx| set_more(s, tx, true))
        .on_key(|s: &mut State, event, tx| {
            if event.key == rune::Key::Escape && back(s) {
                tx.focus(menu_key(s), true);
                return true;
            }
            false
        })
        .on_back_gesture(|s: &mut State, event, tx| {
            if !s.more && !s.stage.panel {
                return false;
            }
            if matches!(event, rune::BackGestureEvent::Committed) {
                back(s);
                tx.focus(menu_key(s), true);
            }
            true
        })
        .child(backdrop(s, cx));
    if !s.mobile && s.screen == Screen::Stage {
        view = view.child(controls(s));
    }
    if s.more {
        view = view.child(more(s, cx));
    }
    if let Some(message) = s
        .stage
        .message
        .and_then(|message| match message {
            StageMessage::General(error) => Some(error),
            StageMessage::Scene(_) => None,
        })
        .or(s.stage.strip_error)
        .filter(|_| !s.stage.panel && !s.more)
    {
        let [left, _, right, bottom] = overlay_insets(s, cx).map(|v| v.max(16.0));
        view = view.child(
            text(message)
                .key("stage-feedback")
                .role("alert")
                .wrap()
                .color(s.theme.danger)
                .pin(Some(left), None, Some(right), Some(bottom))
                .padding(16.0)
                .radius(16.0)
                .fill(s.theme.surface),
        );
    }
    if s.stage.panel {
        let [left, top, right, bottom] = overlay_insets(s, cx).map(|v| v.max(8.0));
        let mut panel = col()
            .key("stage-background-panel")
            .pin(Some(left), Some(top), Some(right), Some(bottom))
            .padding(12.0)
            .gap(16.0)
            .radius(28.0)
            .fill(s.theme.surface)
            .border(1.0, s.theme.border)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .center_y()
                    .child(
                        theme::title(&s.theme, "Background and model")
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .child(theme::tx_button(
                        &s.theme,
                        "stage-close-backgrounds",
                        "Close",
                        |s, tx| {
                            back(s);
                            tx.focus(menu_key(s), true);
                        },
                    )),
            );
        let mut body = col().w_full().gap(16.0);
        if s.stage.picked_model.is_some() {
            body = body.child(model_formats(s));
        } else {
            body = body.child(scene_controls(s));
        }
        if !s.card_id.is_empty() && s.stage.picked_model.is_none() {
            body = body
                .child(theme::title(&s.theme, "Choose a model format"))
                .child(model_formats(s));
            for model in &s.stage.catalogue {
                let id = model.id.clone();
                let format = discover::format_label(&model.format);
                let choose = theme::button(&s.theme, &format!("stage-catalog-{}", model.id), &model.name, move |s| {
                    if !s.interactive() || s.stage.saving { return; }
                    s.stage.supersede_picker();
                    s.stage.saving = true;
                    let id = id.clone();
                    let card = s.card_id.clone();
                    let target = card.clone();
                    let revision = s.stage.picker_revision;
                    s.task(move |runtime| async move { runtime.select_card_model(&target, &id).await }, move |s, result| {
                        s.stage.saving = false;
                        if s.stage.picker_revision != revision || s.card_id != card { return; }
                        match result { Ok(_) => { s.stage.close_panel(); s.refresh(); }, Err(_) => s.stage.message = Some(StageMessage::General("The model selection could not be saved. Please try again.")) }
                    });
                }).description(format).disabled(s.stage.saving);
                body = body.child(
                    col()
                        .w_full()
                        .gap(4.)
                        .child(discover::format_caption(
                            discover::format_icon(&s.theme, &model.format),
                            theme::hint(&s.theme, format),
                        ))
                        .child(choose),
                );
            }
        }
        panel = panel.child(
            col()
                .grow(1.0)
                .min_h(0.0)
                .w_full()
                .scroll(ScrollSpec::default())
                .child(body),
        );
        view = view.child(panel);
    }
    view
}

#[cfg(feature = "ui-test")]
pub(crate) fn seed(s: &mut State, scene: &str) {
    s.stage.actor = s.card_id.clone();
    if matches!(
        scene,
        "stage"
            | "phone"
            | "tablet"
            | "contacts"
            | "drawer"
            | "model-error"
            | "model-ready"
            | "display-settings"
            | "caption-stage"
            | "sticker-stage"
            | "stickers"
    ) {
        refresh(s);
    }
}

#[cfg(feature = "ui-test")]
pub(super) fn capture_ready(s: &State, scene: &str) -> bool {
    let stage = &s.stage;
    if stage.resolving
        || stage.strip_pending
        || stage.scenes.is_none()
        || stage.player.loading()
        || stage.hidden
    {
        return false;
    }
    match scene {
        "model-ready" | "caption-stage" | "sticker-stage" | "stickers" => character_visible(s),
        "model-error" => stage.descriptor.is_some() && stage.error == Some(MISSING_FILE),
        _ => stage.descriptor.is_none() && stage.error.is_none() && stage.player.error().is_none(),
    }
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::*;
    use serde_json::json;

    fn card(airi: Value) -> Value {
        json!({"name":"Aster", "extensions":{"airi":airi}})
    }

    /// The fixture's async stage refresh lands after the first frame; tests
    /// that inject state must wait for it (otherwise a late refresh overwrites
    /// the injected background, card id or selection).
    fn settled(runtime: &mut rune::Runtime<crate::State>) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            runtime.frame(1.0 / 60.0);
            if !runtime.state.stage.resolving {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the stage never finished resolving"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn ready_capture_waits_for_a_real_native_frame() {
        let size = (450.0, 600.0);
        let mut runtime =
            crate::test_app("model-ready", size).headless_runtime(size, rune::Env::new(true, 1.0));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            runtime.frame(0.0);
            if capture_ready(&runtime.state, "model-ready") {
                break;
            }
            assert!(Instant::now() < deadline, "the selected VRM did not render");
            std::thread::yield_now();
        }
        assert!(
            runtime
                .accessibility_json()
                .to_string()
                .contains("stage-model-frame")
        );
        runtime
            .state
            .stage
            .player
            .pixels()
            .unwrap()
            .with_rgba(|width, height, rgba| {
                assert_eq!(rgba.len(), width as usize * height as usize * 4);
                assert!(rgba.chunks_exact(4).any(|pixel| pixel[3] != 0));
                assert!(rgba.chunks_exact(4).any(|pixel| pixel[3] == 0));
            })
            .unwrap();
        assert_eq!(runtime.state.stage.player.native_attempts(), (1, 1, 0));
        runtime.update(|s, _| s.stage.player.clear());
        let player = &runtime.state.stage.player;
        let deadline = Instant::now() + Duration::from_secs(5);
        while player.native_attempts().2 == 0 {
            assert!(
                Instant::now() < deadline,
                "the mounted VRM was not disposed"
            );
            std::thread::yield_now();
        }
        assert_eq!(player.native_attempts(), (1, 1, 1));
    }

    #[test]
    fn current_state_catalogue_selection_wins_over_stale_mirrors() {
        let catalog: Vec<CatalogDescriptor> = serde_json::from_value(json!([
            {"id":"current", "name":"Current", "format":"vrm", "source":"file", "file":"/models/current.vrm", "url":""},
            {"id":"stale", "name":"Stale", "format":"pmx-zip", "source":"file", "file":"/models/stale.zip", "url":""}
        ])).unwrap();
        let selected = descriptor(
            card_model(&card(json!({
                "active_state":{"displayModelId":"current"},
                "modules":{"displayModelId":"stale"},
                "displayModelId":"missing"
            }))),
            &catalog,
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(selected.kind, ModelKind::Vrm);
        assert_eq!(selected.value, "/models/current.vrm");
        assert_eq!(
            descriptor(
                card_model(&card(json!({"modules":{"displayModelId":"unknown"}}))),
                &catalog,
                None,
            )
            .unwrap_err(),
            "The selected model is no longer in your library. Choose it again."
        );
    }

    #[test]
    fn empty_root_state_does_not_mask_data_state_or_valid_inline_assets() {
        let document = json!({"name":"Aster", "extensions":{"airi":{"active_state":{"displayModelId":""}}},
            "data":{"extensions":{"airi":{"vrm":{"source":"file","file":"/models/a.vrm"}}}}});
        let selected = descriptor(card_model(&document), &[], None)
            .unwrap()
            .unwrap();
        assert_eq!(selected.kind, ModelKind::Vrm);
        assert_eq!(selected.value, "/models/a.vrm");
        assert!(
            descriptor(card_model(&card(json!({}))), &[], None)
                .unwrap()
                .is_none()
        );
        assert!(
            descriptor(
                card_model(&card(
                    json!({"live2d":{"source":"url","url":"ftp://host/a.zip"}})
                )),
                &[],
                None,
            )
            .is_err()
        );
    }

    #[test]
    fn global_catalog_selection_fills_a_card_without_a_display_model_id() {
        let catalog: Vec<CatalogDescriptor> = serde_json::from_value(json!([
            {"id":"current", "name":"Current", "format":"vrm", "source":"file", "file":"/models/current.vrm", "url":""}
        ])).unwrap();
        let selected = descriptor(card_model(&card(json!({}))), &catalog, Some("current"))
            .unwrap()
            .unwrap();
        assert_eq!(selected.id, "current");
        assert_eq!(selected.kind, ModelKind::Vrm);
        assert_eq!(selected.value, "/models/current.vrm");
    }

    #[test]
    fn catalog_id_is_not_itself_an_imported_asset_reference() {
        let token = "model-asset:92727f2c-14ba-4c19-b96c-221de07a0b01.vrm";
        let catalog: Vec<CatalogDescriptor> = serde_json::from_value(json!([
            {"id":token, "name":"First", "format":"vrm", "source":"file", "file":"first.vrm", "url":""},
            {"id":"other", "name":"Imported", "format":"vrm", "source":"file", "file":token, "url":""}
        ])).unwrap();
        let document = card(json!({"active_state":{"displayModelId":token}}));
        let chosen = descriptor(card_model(&document), &catalog, Some("other"))
            .unwrap()
            .unwrap();
        assert_eq!(chosen.id, token);
        assert_eq!(chosen.value, "first.vrm");
    }

    #[test]
    fn starter_without_a_body_skips_only_the_profile_fallback() {
        let catalog: Vec<CatalogDescriptor> = serde_json::from_value(json!([
            {"id":"profile", "name":"Profile", "format":"vrm", "source":"file", "file":"profile.vrm", "url":""},
            {"id":"chosen", "name":"Chosen", "format":"vrm", "source":"file", "file":"chosen.vrm", "url":""}
        ])).unwrap();
        let resolve = |doc: &Value| descriptor(card_model(doc), &catalog, Some("profile"));
        let mut document = json!({"data": {"creator":"Anima Onboarding", "extensions":{"airi":{
            "active_state":{"displayModelId":""}, "modules":{"displayModelId":""}
        }}}});
        assert!(resolve(&document).unwrap().is_none());
        document["extensions"]["airi"] = json!({"active_state":{"displayModelId":"chosen"}});
        assert_eq!(resolve(&document).unwrap().unwrap().id, "chosen");
        document["extensions"]["airi"] = json!({"modules":{"displayModelId":42}});
        assert_eq!(resolve(&document).unwrap_err(), INVALID_MODEL);
        document["extensions"]["airi"] = json!({"tachie":{"file":"picked.png"}});
        assert_eq!(resolve(&document).unwrap().unwrap().value, "picked.png");
        document["extensions"] = Value::Null;
        document["data"]["creator"] = json!("Other author");
        assert_eq!(resolve(&document).unwrap().unwrap().id, "profile");
        document["data"]["creator"] = json!("Anima Onboarding");
        document["data"]["extensions"]["airi"]["modules"] = json!({});
        assert_eq!(resolve(&document).unwrap().unwrap().id, "profile");
    }

    #[test]
    fn starter_without_body_releases_the_profile_frame_until_a_local_pick() {
        let size = (450.0, 600.0);
        let mut ui =
            crate::test_app("stage", size).headless_runtime(size, rune::Env::new(true, 1.0));
        settled(&mut ui);
        let handle = ui.state.runtime_handle().unwrap();
        let actor = ui.state.card_id.clone();
        let executor = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let profile = executor
            .block_on(handle.update::<StageModelSettings>(|settings| {
                settings.model_id = "profile".into();
                settings.catalog = serde_json::from_value(json!([{
                    "id":"profile", "name":"Profile", "format":CatalogFormat::SpineZip,
                    "source":"file", "url":"", "file":concat!(env!("CARGO_MANIFEST_DIR"),
                        "/../../assets/test-models/synthetic/synthetic.zip")
                }]))
                .unwrap();
            }))
            .unwrap();
        let until = |ui: &mut rune::Runtime<crate::State>, ready: fn(&State) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                ui.frame(1.0 / 60.0);
                if ready(&ui.state) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "stage did not settle: {}",
                    ui.accessibility_json()
                );
                std::thread::yield_now();
            }
        };
        until(&mut ui, |s| {
            matches!(
                display_selection(s),
                DisplaySelection::Profile(Some("profile"))
            ) && s.stage.player.pixels().is_some()
        });
        let document = json!({
            "spec":"chara_card_v3", "spec_version":"3.0", "data":{
                "name":"Companion", "creator":"Anima Onboarding", "extensions":{"airi":{
                    "active_state":{"displayModelId":""}, "modules":{"displayModelId":""}
                }}
            }
        });
        executor
            .block_on(handle.update_card(&actor, None, document.to_string()))
            .unwrap();
        until(&mut ui, |s| {
            matches!(display_selection(s), DisplaySelection::NoBody)
        });
        assert_eq!(ui.state.card_id, actor);
        assert!(!character_visible(&ui.state));
        assert!(ui.state.stage.player.pixels().is_none());
        let empty = ui.accessibility_json().to_string();
        assert!(empty.contains("stage-no-model"));
        assert!(!empty.contains("stage-model-frame"));
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([21, 55, 89, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        ui.click("stage-choose-model");
        ui.resolve_file_dialog_handle(Some(FileHandle::from_bytes(
            "portrait.png",
            png.into_inner(),
        )))
        .unwrap();
        until(&mut ui, |s| {
            matches!(display_selection(s), DisplaySelection::Inline) && character_visible(s)
        });
        assert_eq!(ui.state.card_id, actor);
        assert!(ui.state.stage.portrait.is_some());
        assert!(
            ui.accessibility_json()
                .to_string()
                .contains("stage-model-frame")
        );
        assert_eq!(
            executor
                .block_on(handle.settings::<StageModelSettings>())
                .unwrap(),
            profile
        );
    }

    #[test]
    fn invalid_character_selection_and_ambiguous_catalog_never_load_a_sibling() {
        let catalog: Vec<CatalogDescriptor> = serde_json::from_value(json!([
            {"id":"saved","name":"One","format":"vrm","source":"file","file":"one.vrm","url":""},
            {"id":"saved","name":"Two","format":"vrm","source":"file","file":"two.vrm","url":""}
        ]))
        .unwrap();
        for invalid in [
            json!({"active_state":{"displayModelId":42}, "modules":{"displayModelId":"saved"}}),
            json!({"active_state":42, "modules":{"displayModelId":"saved"}}),
            json!({"modules":[], "displayModelId":"saved"}),
        ] {
            assert_eq!(
                descriptor(card_model(&card(invalid)), &catalog[..1], Some("saved")).unwrap_err(),
                INVALID_MODEL
            );
        }
        let cleared = card(json!({"active_state":{"displayModelId":""}}));
        assert_eq!(
            descriptor(card_model(&cleared), &catalog, Some("saved")).unwrap_err(),
            INVALID_MODEL
        );
        assert_eq!(
            descriptor(card_model(&cleared), &catalog[..1], Some("saved"))
                .unwrap()
                .unwrap()
                .value,
            "one.vrm"
        );
    }

    #[test]
    fn url_models_use_only_the_existing_url_keyed_cache() {
        let directory = tempfile::tempdir().unwrap();
        let value = "https://models.example.invalid/avatar.vrm";
        let request = descriptor(
            card_model(&card(json!({"vrm":{"source":"url","url":value}}))),
            &[],
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(request.kind, ModelKind::Vrm);
        assert_eq!(request.value, value);
        assert_eq!(request.source, "url");
        assert_eq!(
            resolve_asset(&request.value, &request.source, directory.path()).unwrap_err(),
            "This model is not available offline. Choose a local model file."
        );
        let cache = directory.path().join("model-cache");
        std::fs::create_dir_all(&cache).unwrap();
        // Existing URL cache filename produced by the legacy client.
        let cached = cache.join("beb53838690f136e11e7b1d0775c6741.bin");
        std::fs::write(&cached, b"existing user-supplied model").unwrap();
        assert_eq!(
            resolve_asset(&request.value, &request.source, directory.path()).unwrap(),
            cached.canonicalize().unwrap()
        );
        let missing = directory.path().join("missing.vrm");
        assert_eq!(
            resolve_asset(missing.to_str().unwrap(), "file", directory.path()).unwrap_err(),
            "The model file does not exist on this device."
        );
    }

    #[test]
    fn disabled_controls_stay_out_of_the_rendered_action_list() {
        let mut settings = ControlStripSettings::default();
        settings.buttons = vec![
            anima_core::settings::ControlStripButton {
                id: "mic".into(),
                enabled: false,
                label: "Microphone".into(),
                icon: String::new(),
            },
            anima_core::settings::ControlStripButton {
                id: "chat".into(),
                enabled: true,
                label: "Conversation".into(),
                icon: String::new(),
            },
        ];
        assert_eq!(control_ids(&settings), ["chat"]);
        settings.enabled_buttons.insert("chat".into(), false);
        assert!(control_ids(&settings).is_empty());
    }

    #[test]
    fn decoded_scene_pixels_preserve_real_image_content_and_reject_missing_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("scene.png");
        let image =
            image::RgbaImage::from_raw(2, 1, vec![255, 12, 0, 255, 0, 24, 255, 128]).unwrap();
        image.save(&path).unwrap();
        let pixels = decode_image(&path).unwrap();
        assert_eq!(pixels.rgba(), vec![255, 12, 0, 255, 0, 24, 255, 128]);
        assert!(decode_image(&directory.path().join("missing.png")).is_err());
    }

    #[test]
    fn portrait_load_keeps_expression_pixels_and_layer_order() {
        let directory = tempfile::tempdir().unwrap();
        for (name, rgba) in [
            ("base.png", [10, 20, 30, 255]),
            ("happy.png", [80, 90, 100, 255]),
            ("coat.png", [120, 130, 140, 255]),
            ("back.png", [160, 170, 180, 255]),
        ] {
            image::RgbaImage::from_pixel(1, 1, image::Rgba(rgba))
                .save(directory.path().join(name))
                .unwrap();
        }
        let path = directory.path().join("portrait.json");
        std::fs::write(
            &path,
            json!({"baseSprite":"base.png", "expressions":{"happy":"happy.png"},
            "outfitLayers":[{"id":"coat", "path":"coat.png", "zIndex":2, "defaultEnabled":true},
                {"id":"back", "path":"back.png", "zIndex":-1}]})
            .to_string(),
        )
        .unwrap();
        let selected = descriptor(
            card_model(&card(json!({"tachie":{"file":path.to_str().unwrap()},
            "outfits":[{"id":"coat","defaultEnabled":true}]}))),
            &[],
            None,
        )
        .unwrap()
        .unwrap();
        let portrait = load_portrait(&selected, directory.path()).unwrap();
        assert_eq!(portrait.base.as_ref().unwrap().rgba(), [10, 20, 30, 255]);
        assert_eq!(portrait.expressions["happy"].rgba(), [80, 90, 100, 255]);
        assert_eq!(
            portrait
                .layers
                .iter()
                .map(|layer| (layer.id.as_str(), layer.visible))
                .collect::<Vec<_>>(),
            [("back", false), ("coat", true)]
        );
    }

    #[test]
    fn portrait_outfit_defaults_follow_wrapped_card_precedence_and_exact_ids() {
        let dir = tempfile::tempdir().unwrap();
        let sprite = dir.path().join("layer.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]))
            .save(&sprite)
            .unwrap();
        let mut document = card(json!({
            "tachie":{"baseSprite":sprite,"outfitLayers":[
                {"id":"Coat", "path":sprite}, {"id":" Coat ", "path":sprite}
            ]},
            "outfits":[{"id":"Coat", "defaultEnabled":true}]
        }));
        document["outfits"] = json!([]);
        document["data"] = json!({"extensions":{"airi":{
            "outfits":[{"id":" Coat ", "defaultEnabled":true}]
        }}});
        let visible = |document: &Value| {
            let model = descriptor(card_model(document), &[], None)
                .unwrap()
                .unwrap();
            let portrait = load_portrait(&model, dir.path()).unwrap();
            [portrait.layers[0].visible, portrait.layers[1].visible]
        };
        assert_eq!(visible(&document), [false, true]);
        document["data"]["extensions"]["airi"]["outfits"] = Value::Null;
        assert_eq!(visible(&document), [false, false]);
    }

    #[test]
    fn temporary_outfit_pixels_follow_only_the_current_portrait_on_desktop_and_phone() {
        use anima_core::settings::CardsSettings;
        use anima_runtime::{ProfilePaths, Runtime};

        // Sample both halves of the fitted square, well away from filtering at the seam.
        fn colours(ui: &mut rune::Runtime<State>) -> [[u8; 3]; 2] {
            // Capture the committed stack after menu dismissal or actor mount,
            // never a zero-time intermediate frame of the newly inserted layer.
            ui.settle_all();
            ui.frame(1.0 / 60.0);
            ui.capture_subtree_pixels("stage-model-frame")
                .unwrap()
                .with_rgba(|w, h, rgba| {
                    let offset = w.min(h) / 4;
                    [w / 2 - offset, w / 2 + offset].map(|x| {
                        let start = ((h / 2 * w + x) * 4) as usize;
                        rgba[start..start + 3].try_into().unwrap()
                    })
                })
                .unwrap()
        }

        let blue = [0, 0, 255];
        let red = [255, 0, 0];
        let green = [0, 255, 0];
        for (scene, size, menu) in [
            ("stage", (960., 720.), "stage-more"),
            ("phone", (390., 844.), "mobile-menu"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = |name: &str| dir.path().join(name);
            image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 255, 255]))
                .save(path("base.png"))
                .unwrap();
            for (name, left, colour) in [("coat.png", true, red), ("pin.png", false, green)] {
                image::RgbaImage::from_fn(16, 16, |x, _| {
                    let [r, g, b] = colour;
                    image::Rgba([r, g, b, if (x < 8) == left { 255 } else { 0 }])
                })
                .save(path(name))
                .unwrap();
            }
            let sprite = json!({"baseSprite":path("base.png"), "outfitLayers":[
                {"id":"Coat", "path":path("coat.png")},
                {"id":"Pin", "path":path("pin.png")}
            ]});
            let profile = Runtime::open(ProfilePaths::preview(dir.path()).unwrap()).unwrap();
            let h = profile.handle();
            let executor = crate::executor().unwrap();
            let select = |id: String| h.update::<CardsSettings>(move |s| s.active_card_id = id);
            let (a, b, original) = executor.block_on(async {
                h.skip_onboarding().await.unwrap();
                let mut document = card(json!({"tachie":sprite}));
                document["outfits"] = json!([{"id":"Pin", "defaultEnabled":true}]);
                let a = h.create_card("Aster", document.to_string()).await.unwrap();
                let b = h
                    .create_card(
                        "Mira",
                        json!({"name":"Mira", "extensions":{
                    "airi":{"tachie":sprite}}})
                        .to_string(),
                    )
                    .await
                    .unwrap();
                select(a.id.clone()).await.unwrap();
                let original = h.export_card(&a.id).await.unwrap();
                (a.id, b.id, original)
            });
            let mut ui = crate::test_app_with_runtime(scene, size, profile)
                .headless_runtime(size, rune::Env::new(true, 1.));
            settled(&mut ui);
            assert_eq!(colours(&mut ui), [blue, green]);
            for expected in [[red, green], [blue, green], [red, green]] {
                ui.click(menu);
                ui.update(|_, tx| tx.scroll_into_view("stage-outfit-0"));
                ui.settle_all();
                ui.frame(0.);
                ui.click("stage-outfit-0");
                ui.frame(0.);
                assert!(ui.find("stage-outfit-0").is_none());
                assert_eq!(colours(&mut ui), expected);
            }
            assert_eq!(executor.block_on(h.export_card(&a)).unwrap(), original);
            for (actor, expected) in [(&b, [blue, blue]), (&a, [blue, green])] {
                executor.block_on(select(actor.clone())).unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    ui.frame(0.);
                    if ui.state.stage.actor == *actor && !ui.state.stage.resolving {
                        break;
                    }
                    assert!(Instant::now() < deadline, "portrait did not switch");
                    std::thread::yield_now();
                }
                assert_eq!(colours(&mut ui), expected);
            }
            assert_eq!(executor.block_on(h.export_card(&a)).unwrap(), original);
        }
    }

    #[test]
    fn stage_without_outfit_layers_explains_why_switching_is_unavailable() {
        let size = (450., 600.);
        let mut ui =
            crate::test_app("stage", size).headless_runtime(size, rune::Env::new(true, 1.));
        settled(&mut ui);
        ui.click("stage-more");
        assert!(ui.find("stage-outfits-unavailable").is_some());
        assert!(ui.find("stage-outfit-0").is_none());
    }

    fn level(level: f32) -> MouthPose {
        MouthPose {
            level,
            vowels: None,
        }
    }

    fn meter_stage(dark: bool) -> rune::Runtime<State> {
        let size = (450., 600.);
        let mut ui =
            crate::test_app("caption-stage", size).headless_runtime(size, rune::Env::new(dark, 1.));
        let handle = ui.state.runtime_handle().unwrap();
        ui.state.executor.block_on(async {
            handle
                .update::<anima_core::settings::GeneralSettings>(|g| g.disable_transitions = false)
                .await
                .unwrap();
            handle
                .update::<anima_core::settings::ThemeSettings>(move |theme| {
                    theme.dark = dark;
                    theme.hue_dynamic = false;
                })
                .await
                .unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(0.);
            if !ui.state.theme.reduced_motion
                && ui.state.theme.dark == dark
                && capture_ready(&ui.state, "caption-stage")
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "stage and motion preferences did not load"
            );
            std::thread::yield_now();
        }
        ui.click("stage-more");
        ui
    }

    fn assert_meter(ui: &rune::Runtime<State>, scale: f32, text: &str) {
        let elements = ui.elements();
        let visible = |key: &str| {
            elements
                .iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(key) && e.visible[3] > 0.)
                .unwrap_or_else(|| panic!("missing {key}"))
        };
        assert!((visible("stage-playback-dot").scale - scale).abs() < 0.001);
        assert_eq!(visible("stage-playback-level").text.as_deref(), Some(text));
    }

    #[test]
    fn reply_meter_scales_with_played_levels_and_retires_silence_on_stop() {
        let mut ui = meter_stage(false);
        assert_meter(&ui, 1., "No lip-sync frames yet");
        ui.update(|s, _| s.stage.spoken_sample(&s.card_id, 0, level(1.)));
        ui.frame(0.);
        assert_meter(&ui, 1.7, "Neko · level 1.00 · frame 0");
        ui.update(|s, _| {
            s.stage.spoken_sample(&s.card_id, 1, level(0.));
            s.stage.spoken_sample(&s.card_id, 2, level(0.));
            s.stage.spoken_sample(&s.card_id, 2, level(0.9));
        });
        ui.frame(0.);
        assert_meter(&ui, 1., "Neko · level 0.00 · frame 2");
        ui.update(|s, _| interrupt(s));
        ui.frame(0.);
        assert_meter(&ui, 1., "No lip-sync frames yet");
        ui.set_system_reduced_motion(true);
        ui.frame(0.);
        ui.update(|s, _| s.stage.spoken_sample(&s.card_id, 1, level(0.8)));
        ui.frame(0.);
        assert_meter(&ui, 1., "Neko · level 0.80 · frame 1");
    }

    #[test]
    fn reply_meter_rejects_foreign_and_non_monotonic_samples_in_the_dark_menu() {
        let mut ui = meter_stage(true);
        ui.update(|s, _| {
            spoken_level(s, level(0.9));
            s.stage.spoken_sample("other", 0, level(0.9));
        });
        ui.frame(0.);
        assert_meter(&ui, 1., "No lip-sync frames yet");
        ui.update(|s, _| s.stage.spoken_sample(&s.card_id, 1, level(0.5)));
        ui.frame(0.);
        assert_meter(&ui, 1.35, "Neko · level 0.50 · frame 1");
        ui.update(|s, _| {
            s.stage.spoken_sample("other", 2, level(0.9));
            s.stage.spoken_sample(&s.card_id, 1, level(0.1));
            s.stage.spoken_sample(&s.card_id, 0, level(0.1));
            s.stage.spoken_sample(&s.card_id, 2, level(f32::NAN));
        });
        ui.frame(0.);
        assert_meter(&ui, 1.35, "Neko · level 0.50 · frame 1");
        ui.update(|s, _| {
            pause(s, true);
            s.stage.spoken_sample(&s.card_id, 2, level(0.8));
        });
        ui.frame(0.);
        assert_meter(&ui, 1., "No lip-sync frames yet");
    }

    #[test]
    fn cue_channels_are_presented_separately_and_pause_removes_the_active_effect() {
        let mut runtime = crate::test_app("stage", (450.0, 600.0))
            .headless_runtime((450.0, 600.0), rune::Env::new(true, 1.0));
        settled(&mut runtime);
        runtime.update(|s, _| {
            let actor_id = s.card_id.clone();
            cue(
                s,
                ActCue {
                    actor_id,
                    kind: CueKind::Motion,
                    tag: "wave".into(),
                    intensity: 0.6,
                    duration_ms: None,
                },
            );
        });
        runtime.frame(0.0);
        let motion = runtime.accessibility_json().to_string();
        assert!(motion.contains("Motion · wave"));
        assert!(!motion.contains("Emotion · wave"));
        runtime.update(|s, _| {
            let actor_id = s.card_id.clone();
            cue(
                s,
                ActCue {
                    actor_id,
                    kind: CueKind::Vfx,
                    tag: "sparkle".into(),
                    intensity: 0.8,
                    duration_ms: None,
                },
            );
        });
        runtime.frame(0.0);
        let effect = runtime.accessibility_json().to_string();
        assert!(effect.contains("VFX · sparkle"));
        assert!(!effect.contains("Motion · wave"));
        runtime.update(|s, _| pause(s, true));
        runtime.frame(0.0);
        assert!(
            !runtime
                .accessibility_json()
                .to_string()
                .contains("VFX · sparkle")
        );
    }

    #[test]
    fn selected_scene_image_and_tint_replace_each_other_in_the_real_backdrop() {
        let mut runtime = crate::test_app("stage", (450.0, 600.0))
            .headless_runtime((450.0, 600.0), rune::Env::new(true, 1.0));
        settled(&mut runtime);
        runtime.update(|s, _| {
            s.stage.background = Background {
                id: Some("tint".into()),
                tint: Some(0xff00ff00),
                ..Default::default()
            }
        });
        runtime.frame(0.0);
        assert!(
            runtime
                .accessibility_json()
                .to_string()
                .contains("stage-background-colour")
        );
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("scene.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([24, 56, 88, 255]))
            .save(&path)
            .unwrap();
        let pixels = decode_image(&path).unwrap();
        runtime.update(move |s, _| {
            s.stage.background = Background {
                id: Some("image".into()),
                label: "My scene".into(),
                pixels: Some(pixels),
                ..Default::default()
            }
        });
        runtime.frame(0.0);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("stage-background-image"));
        assert!(tree.contains("My scene"));
        assert!(!tree.contains("stage-background-colour"));
    }

    #[test]
    fn background_clear_is_disabled_when_the_global_scope_has_no_selection() {
        let directory = tempfile::tempdir().unwrap();
        let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
        let profile = anima_runtime::Runtime::open(paths).unwrap();
        let executor = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let h = profile.handle();
        executor.block_on(h.skip_onboarding()).unwrap();
        let size = (450.0, 600.0);
        let mut runtime = crate::test_app_with_runtime("stage", size, profile)
            .headless_runtime(size, rune::Env::new(true, 1.0));
        settled(&mut runtime);
        assert!(runtime.state.card_id.is_empty());
        assert!(runtime.state.stage.scenes.is_some());
        assert!(runtime.state.stage.background.id.is_none());
        runtime.click("stage-more");
        runtime.click("stage-backgrounds");
        runtime.update(|_, tx| tx.scroll_into_view("stage-clear-background"));
        runtime.settle_all();
        runtime.frame(0.0);
        let tree = runtime.accessibility_json().to_string();
        assert_eq!(
            runtime.state.stage.scenes.as_ref().unwrap().entries().len(),
            2
        );
        assert!(!tree.contains("No scenes yet"));
        assert!(tree.contains("Cozy tea corner in pastel hues"));
        assert!(tree.contains("Cute streaming room with pastel decor"));
        assert!(
            runtime
                .elements()
                .iter()
                .any(
                    |element| element.key.as_deref() == Some("stage-clear-background")
                        && element.disabled
                ),
            "Clear background must be disabled when the global scope has no selection"
        );
        runtime.click("stage-clear-background");
        assert!(!runtime.state.stage.saving);
        settled(&mut runtime);
        assert!(runtime.state.stage.background.id.is_none());
        assert!(executor.block_on(h.scenes()).unwrap().active_id().is_none());

        let global = executor.block_on(async {
            let scene = h.add_scene(Some("#171717".into()), None).await.unwrap();
            h.select_scene(None, Some(scene.id.clone())).await.unwrap();
            scene.id
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            runtime.frame(1.0 / 60.0);
            let stage = &runtime.state.stage;
            if !stage.saving
                && !stage.resolving
                && stage.scenes.as_ref().and_then(|scenes| scenes.active_id())
                    == Some(global.as_str())
                && stage.background.id.as_deref() == Some(global.as_str())
                && stage.background.tint == Some(0xff17_1717)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the global tint was not refreshed"
            );
            std::thread::yield_now();
        }
        runtime.update(|_, tx| tx.scroll_into_view("stage-clear-background"));
        runtime.settle_all();
        runtime.frame(0.0);
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("stage-clear-background") && !element.disabled
        }));
        runtime.click("stage-clear-background");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            runtime.frame(1.0 / 60.0);
            let stage = &runtime.state.stage;
            if !stage.saving
                && !stage.resolving
                && stage
                    .scenes
                    .as_ref()
                    .is_some_and(|scenes| scenes.active_id().is_none())
                && stage.background.id.is_none()
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the global clear was not refreshed"
            );
            std::thread::yield_now();
        }
        assert!(executor.block_on(h.scenes()).unwrap().active_id().is_none());
        assert!(runtime.state.stage.background.tint.is_none());
        assert!(runtime.find("stage-background-colour").is_none());
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("stage-clear-background") && element.disabled
        }));
    }

    #[test]
    fn background_clear_is_disabled_for_an_inherited_global_without_removing_its_tint() {
        let directory = tempfile::tempdir().unwrap();
        let paths = anima_runtime::ProfilePaths::preview(directory.path()).unwrap();
        let profile = anima_runtime::Runtime::open(paths).unwrap();
        let executor = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let h = profile.handle();
        let (card, global) = executor.block_on(async {
            h.skip_onboarding().await.unwrap();
            let global = h.add_scene(Some("#375942".into()), None).await.unwrap();
            h.select_scene(None, Some(global.id.clone())).await.unwrap();
            let card = h
                .create_card("Mira", r#"{"name":"Mira"}"#.into())
                .await
                .unwrap();
            let selected = card.id.clone();
            h.update::<anima_core::settings::CardsSettings>(move |cards| {
                cards.active_card_id = selected;
            })
            .await
            .unwrap();
            (card.id, global.id)
        });
        let before = executor.block_on(h.export_card(&card)).unwrap();
        let size = (450.0, 600.0);
        let mut runtime = crate::test_app_with_runtime("stage", size, profile)
            .headless_runtime(size, rune::Env::new(true, 1.0));
        settled(&mut runtime);
        assert_eq!(runtime.state.card_id, card);
        assert_eq!(
            runtime.state.stage.background.id.as_deref(),
            Some(global.as_str())
        );
        assert_eq!(runtime.state.stage.background.tint, Some(0xff37_5942));
        assert!(
            executor
                .block_on(h.scenes())
                .unwrap()
                .active_for_card(&card)
                .is_none()
        );
        runtime.click("stage-more");
        runtime.click("stage-backgrounds");
        runtime.update(|_, tx| tx.scroll_into_view("stage-clear-background"));
        runtime.settle_all();
        runtime.frame(0.0);
        assert!(
            runtime
                .elements()
                .iter()
                .any(
                    |element| element.key.as_deref() == Some("stage-clear-background")
                        && element.disabled
                ),
            "Use library default must be disabled when this character already inherits it"
        );
        runtime.click("stage-clear-background");
        assert!(!runtime.state.stage.saving);
        settled(&mut runtime);
        let scenes = executor.block_on(h.scenes()).unwrap();
        assert_eq!(scenes.active_id(), Some(global.as_str()));
        assert!(scenes.active_for_card(&card).is_none());
        assert_eq!(executor.block_on(h.export_card(&card)).unwrap(), before);
        assert_eq!(
            runtime.state.stage.background.id.as_deref(),
            Some(global.as_str())
        );
        assert_eq!(runtime.state.stage.background.tint, Some(0xff37_5942));
        assert!(runtime.find("stage-background-colour").is_some());

        // Choosing the inherited scene still creates an explicit card override.
        let scene_key = format!("stage-scene-{global}");
        runtime.update(move |_, tx| tx.scroll_into_view(&scene_key));
        runtime.settle_all();
        runtime.frame(0.0);
        runtime.click(&format!("stage-scene-{global}"));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            runtime.frame(1.0 / 60.0);
            let stage = &runtime.state.stage;
            if !stage.saving
                && !stage.resolving
                && stage
                    .scenes
                    .as_ref()
                    .and_then(|scenes| scenes.active_for_card(&card))
                    .is_some_and(|scene| scene.id == global)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the explicit card selection was not refreshed"
            );
            std::thread::yield_now();
        }
        let saved: Value =
            serde_json::from_str(&executor.block_on(h.export_card(&card)).unwrap()).unwrap();
        for mirror in ["active_state", "modules"] {
            assert_eq!(
                saved["extensions"]["airi"][mirror]["activeBackgroundId"].as_str(),
                Some(global.as_str())
            );
        }
        runtime.update(|_, tx| tx.scroll_into_view("stage-clear-background"));
        runtime.settle_all();
        runtime.frame(0.0);
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("stage-clear-background") && !element.disabled
        }));
        assert_eq!(runtime.state.stage.background.tint, Some(0xff37_5942));
        runtime.click("stage-clear-background");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            runtime.frame(1.0 / 60.0);
            let stage = &runtime.state.stage;
            if !stage.saving
                && !stage.resolving
                && stage
                    .scenes
                    .as_ref()
                    .is_some_and(|scenes| scenes.active_for_card(&card).is_none())
                && stage.background.id.as_deref() == Some(global.as_str())
                && stage.background.tint == Some(0xff37_5942)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the card clear was not refreshed"
            );
            std::thread::yield_now();
        }
        let scenes = executor.block_on(h.scenes()).unwrap();
        assert_eq!(scenes.active_id(), Some(global.as_str()));
        assert!(scenes.active_for_card(&card).is_none());
        let saved: Value =
            serde_json::from_str(&executor.block_on(h.export_card(&card)).unwrap()).unwrap();
        for mirror in ["active_state", "modules"] {
            assert_eq!(
                saved["extensions"]["airi"][mirror]["activeBackgroundId"],
                "none"
            );
        }
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("stage-clear-background") && element.disabled
        }));
        assert!(runtime.back_gesture(rune::BackGestureEvent::Committed));
        runtime.frame(0.0);
        assert!(runtime.find("stage-background-panel").is_none());
        assert!(runtime.find("stage-background-colour").is_some());
        assert_eq!(runtime.state.stage.background.tint, Some(0xff37_5942));
    }

    #[test]
    fn no_card_offers_character_management_without_opening_a_model_picker() {
        let mut runtime = crate::test_app("stage", (450.0, 600.0))
            .headless_runtime((450.0, 600.0), rune::Env::new(true, 1.0));
        settled(&mut runtime);
        runtime.update(|s, _| {
            s.card_id.clear();
            s.stage.clear_actor();
            s.stage.resolving = false;
        });
        runtime.frame(0.0);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Choose character"));
        assert!(!tree.contains("stage-model-error"));
        runtime.click("stage-choose-model");
        runtime.frame(0.0);
        assert!(runtime.file_dialog().is_none());
        assert!(runtime.state.screen == Screen::Cards);
    }

    #[test]
    fn choosing_a_missing_file_cannot_claim_a_rendered_model() {
        let mut runtime = crate::test_app("stage", (450.0, 600.0))
            .headless_runtime((450.0, 600.0), rune::Env::new(true, 1.0));
        settled(&mut runtime);
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing.vrm");
        let reference = missing.to_str().unwrap().to_owned();
        let h = runtime.state.runtime_handle().unwrap();
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                h.update::<PositioningSettings>(move |saved| {
                    saved.models.insert(
                        reference,
                        PositionScale {
                            x: -2500.0,
                            y: 1800.0,
                            scale: 3.0,
                        },
                    );
                })
                .await
                .unwrap();
                h.update::<ControlStripSettings>(|strip| {
                    strip.docked_edge = ControlStripDockedEdge::Left
                })
                .await
                .unwrap();
            });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            runtime.frame(0.0);
            if !runtime.state.stage.resolving
                && runtime.state.stage.strip.docked_edge == ControlStripDockedEdge::Left
            {
                break;
            }
            assert!(Instant::now() < deadline, "the left dock was not restored");
            std::thread::yield_now();
        }
        runtime.click("stage-choose-model");
        runtime.resolve_file_dialog(Some(missing)).unwrap();
        for retry in [false, true] {
            if retry {
                let previous = runtime.state.stage.generation;
                runtime.click("stage-retry-model");
                assert_ne!(runtime.state.stage.generation, previous);
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                runtime.frame(0.0);
                let stage = &runtime.state.stage;
                let tree = runtime.accessibility_json().to_string();
                assert_eq!(
                    stage.player.native_attempts(),
                    (0, 0, 0),
                    "queued, loaded, disposed"
                );
                assert!(!tree.contains("stage-model-frame"));
                assert!(!character_visible(&runtime.state));
                if !stage.resolving
                    && !stage.saving
                    && stage.descriptor.is_some()
                    && tree.contains("stage-model-error")
                {
                    assert_eq!(stage.error, Some(MISSING_FILE));
                    assert_eq!(stage.placement.x, -2500.0);
                    let (x, y) = runtime
                        .find("stage-retry-model")
                        .expect("retry must remain on screen");
                    assert!((72.0..450.0).contains(&x) && (0.0..600.0).contains(&y));
                    assert!(tree.contains(MISSING_FILE));
                    assert!(tree.contains("stage-retry-model"));
                    assert!(tree.contains("stage-change-model"));
                    assert!(!tree.contains("stage-no-model"));
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "missing model error did not appear: {tree}"
                );
                std::thread::yield_now();
            }
        }
    }

    #[test]
    fn phone_zip_choice_mounts_coloured_spine_pixels_from_the_profile_cache() {
        let size = (390.0, 844.0);
        let mut runtime =
            crate::test_app("phone", size).headless_runtime(size, rune::Env::new(true, 1.0));
        settled(&mut runtime);
        let cache = runtime
            .state
            .runtime_handle()
            .unwrap()
            .cache_directory()
            .unwrap()
            .join("model-cache");
        runtime.click("mobile-menu");
        runtime.click("mobile-menu-model");
        let bytes = include_bytes!("../../../../assets/test-models/synthetic/synthetic.zip");
        runtime
            .resolve_file_dialog_handle(Some(FileHandle::from_bytes(
                "character.zip",
                bytes.to_vec(),
            )))
            .unwrap();
        runtime.frame(0.0);
        assert!(
            runtime
                .accessibility_json()
                .to_string()
                .contains("mobile-model-format")
        );
        runtime.click("stage-pick-spine");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            runtime.frame(0.0);
            if character_visible(&runtime.state) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Spine did not mount: {}",
                runtime.accessibility_json()
            );
            std::thread::yield_now();
        }
        let player = &runtime.state.stage.player;
        assert!(
            player
                .pixels()
                .unwrap()
                .with_rgba(|_, _, pixels| {
                    pixels.chunks_exact(4).any(|p| p[3] > 0 && p[0] != p[1])
                })
                .unwrap(),
            "the imported atlas must be coloured, not a fallback silhouette"
        );
        let original = player
            .pixels()
            .unwrap()
            .with_rgba(|w, h, _| (w, h))
            .unwrap();
        assert!(
            cache.read_dir().unwrap().any(|entry| entry
                .unwrap()
                .path()
                .join("synthetic.png")
                .is_file())
        );
        assert!(
            !runtime
                .accessibility_json()
                .to_string()
                .contains("mobile-model-format")
        );

        // A committed renderer edit must reach the already mounted character
        // through invalidation alone, not just change the Settings preview.
        let handle = runtime.state.runtime_handle().unwrap();
        let executor = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        executor.block_on(async {
            let before = handle.render_options().await.unwrap();
            let mut edited = before.clone();
            edited.spine.render_scale = 0.5;
            edited.spine.scale_pos.x = 23.0;
            handle
                .save_render_options(
                    anima_runtime::settings::render_options::RenderSection::Spine,
                    before,
                    edited,
                )
                .await
                .unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            runtime.frame(0.0);
            let stage = &runtime.state.stage;
            if stage.placement.x == 23.0
                && stage.player.pixels().is_some_and(|frame| {
                    frame.with_rgba(|w, h, _| (w, h)).unwrap() == (original.0 / 2, original.1 / 2)
                })
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "saved Spine scale and offset did not reach the character"
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn late_background_picker_cannot_modify_prior_actor_after_back() {
        let size = (450.0, 600.0);
        let mut ui =
            crate::test_app("stage", size).headless_runtime(size, rune::Env::new(true, 1.0));
        settled(&mut ui);
        let h = ui.state.runtime_handle().unwrap();
        let executor = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let actor = ui.state.card_id.clone();
        let before = executor.block_on(h.export_card(&actor)).unwrap();
        let scenes = executor.block_on(h.scenes()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let late = dir.path().join("late-scene.png");
        image::RgbaImage::from_pixel(2, 2, image::Rgba([7, 14, 21, 255]))
            .save(&late)
            .unwrap();
        ui.click("stage-more");
        ui.click("stage-backgrounds");
        ui.click("stage-add-image");
        assert!(ui.file_dialog().is_some());
        assert!(ui.back_gesture(rune::BackGestureEvent::Committed));
        ui.frame(0.0);
        assert!(ui.find("stage-background-panel").is_none());
        // A new panel for the same actor must not grant the old answer a new lifetime.
        ui.click("stage-more");
        ui.click("stage-backgrounds");
        ui.resolve_file_dialog(Some(late)).unwrap();
        ui.frame(0.0);
        assert!(
            !ui.state.stage.saving,
            "a stale picker started a background mutation"
        );
        assert!(ui.find("stage-add-image").is_some());
        assert_eq!(executor.block_on(h.export_card(&actor)).unwrap(), before);
        assert_eq!(
            executor.block_on(h.scenes()).unwrap().entries(),
            scenes.entries()
        );
    }

    #[test]
    fn phone_missing_background_opens_the_shared_mobile_editor() {
        let mut runtime = crate::test_app("phone", (390.0, 844.0))
            .headless_runtime((390.0, 844.0), rune::Env::new(true, 1.0));
        settled(&mut runtime);
        runtime.update(|s, _| {
            s.stage.background.error = Some("The background image could not be opened.")
        });
        runtime.frame(0.0);
        runtime.click("stage-change-background");
        runtime.frame(0.0);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("mobile-background"));
        assert!(tree.contains("stage-add-image"));
        assert!(!tree.contains("stage-background-panel"));
    }

    #[test]
    fn saved_expression_labels_resolve_but_disabled_or_unknown_cues_are_blocked() {
        let model: CatalogDescriptor =
            serde_json::from_value(json!({"id":"model", "name":"Model", "format":"vrm",
            "source":"file", "file":"/models/a.vrm", "url":"", "expressionCapabilities":[
                {"rawKey":"smile", "label":"Joy", "usable":true},
                {"rawKey":"angry_face", "label":"Angry", "usable":false}]}))
            .unwrap();
        assert_eq!(
            playable_tag(Some(&model), CueKind::Emotion, "joy"),
            Some("smile")
        );
        assert_eq!(
            playable_tag(Some(&model), CueKind::Emotion, "SMILE"),
            Some("smile")
        );
        assert_eq!(playable_tag(Some(&model), CueKind::Emotion, "Angry"), None);
        assert_eq!(
            playable_tag(Some(&model), CueKind::Emotion, "angry_face"),
            None
        );
        assert_eq!(
            playable_tag(Some(&model), CueKind::Emotion, "unknown"),
            None
        );
        assert_eq!(playable_tag(None, CueKind::Emotion, "happy"), Some("happy"));
    }

    fn capability_stage(
        expressions: Value,
        motions: Value,
    ) -> (tempfile::TempDir, rune::Runtime<State>) {
        use anima_core::settings::CardsSettings;
        use anima_runtime::{ProfilePaths, Runtime};

        let dir = tempfile::tempdir().unwrap();
        let profile = Runtime::open(ProfilePaths::preview(dir.path()).unwrap()).unwrap();
        // Seed a saved catalog before subscription. The editor rightly refuses
        // new collisions, but existing profiles can already contain them.
        crate::executor().unwrap().block_on(async {
            let h = profile.handle();
            h.skip_onboarding().await.unwrap();
            let file = h.cache_directory().unwrap().join("missing.vrm");
            h.update::<StageModelSettings>(move |s| {
                s.model_id = "other".into();
                s.catalog = serde_json::from_value(json!([
                    {"id":"other", "name":"Other", "format":"vrm", "source":"file",
                     "file":file, "url":"", "expressionCapabilities":[{"rawKey":"wrong"}]},
                    {"id":"mine", "name":"Mine", "format":"vrm", "source":"file",
                     "file":file, "url":"", "expressionCapabilities":expressions,
                     "motionCapabilities":motions}
                ]))
                .unwrap();
            })
            .await
            .unwrap();
            let actor = h
                .create_card("Aster", card(json!({})).to_string())
                .await
                .unwrap();
            h.select_card_model(&actor.id, "mine").await.unwrap();
            h.update::<CardsSettings>(move |s| s.active_card_id = actor.id)
                .await
                .unwrap();
        });
        let size = (450., 600.);
        let mut ui = crate::test_app_with_runtime("stage", size, profile)
            .headless_runtime(size, rune::Env::new(true, 1.));
        settled(&mut ui);
        assert!(matches!(
            display_selection(&ui.state),
            DisplaySelection::Override(Some("mine"))
        ));
        assert!(ui.find("stage-model-error").is_some());
        assert!(!character_visible(&ui.state));
        (dir, ui)
    }

    fn expect_capability_cue(
        ui: &mut rune::Runtime<State>,
        kind: CueKind,
        tag: &str,
        expected: (CueKind, &str),
    ) {
        let value = ActCue {
            actor_id: ui.state.card_id.clone(),
            kind,
            tag: tag.into(),
            intensity: 1.,
            duration_ms: None,
        };
        ui.update(move |s, _| cue(s, value));
        ui.frame(0.);
        let active = ui.state.stage.cue.as_ref().unwrap();
        assert_eq!(
            (active.value.kind, active.value.tag.as_str()),
            expected,
            "after {kind:?} {tag}"
        );
        if expected.0 == CueKind::Motion {
            let label = format!("Motion · {}", expected.1);
            assert!(ui.elements().iter().any(|e| {
                !e.exiting
                    && e.key.as_deref() == Some("stage-cue")
                    && e.text.as_ref() == Some(&label)
            }));
        } else {
            assert!(
                active.emotion,
                "expected a playable emotion, not just an aura"
            );
        }
    }

    #[test]
    fn card_capabilities_resolve_first_match_and_preserve_raw_spelling() {
        use CueKind::{Emotion, Motion};

        let (_dir, mut ui) = capability_stage(
            json!([
                {"rawKey":7, "label":"Happy", "usable":false},
                {"rawKey":"Fcl_ALL_Joy", "label":"Happy", "usable":true},
                {"rawKey":"eyeBlink", "label":"Blink", "usable":false},
                {"rawKey":"BLINK", "label":"eyeBLINK"},
                {"rawKey":"joy", "label":""}
            ]),
            json!([
                {"rawKey":"body_wave", "label":"Wave", "usable":true},
                {"rawKey":"debug_pose", "label":"Debug", "usable":false},
                {"rawKey":"other_pose", "label":"dEbUg"}
            ]),
        );
        for (kind, tag, raw) in [
            (Emotion, "joy", "joy"),
            (Emotion, "HAPPY", "Fcl_ALL_Joy"),
            (Motion, "WAVE", "body_wave"),
            (Emotion, "fcl_all_joy", "Fcl_ALL_Joy"),
            (Motion, "BODY_WAVE", "body_wave"),
        ] {
            expect_capability_cue(&mut ui, kind, tag, (kind, raw));
        }
        // Rejected cues must leave the previous motion on the stage.
        for (kind, tag) in [
            (Emotion, "wrong"),
            (Emotion, "blink"),
            (Emotion, "eyeBLINK"),
            (Motion, "debug"),
            (Motion, "DEBUG_POSE"),
            (Emotion, "unknown"),
            (Motion, "unknown"),
        ] {
            expect_capability_cue(&mut ui, kind, tag, (Motion, "body_wave"));
        }
    }

    #[test]
    fn absent_capabilities_preserve_custom_cue_spelling() {
        let (_dir, mut ui) = capability_stage(Value::Null, Value::Null);
        // Exercise the typed input directly: ACT normalizes emotion names before routing.
        for (kind, tag) in [
            (CueKind::Emotion, "CustomTag"),
            (CueKind::Motion, "CustomMotion"),
        ] {
            expect_capability_cue(&mut ui, kind, tag, (kind, tag));
        }
    }

    #[test]
    fn other_actor_invalid_and_paused_cues_cannot_replace_the_active_channel() {
        let mut stage = Stage::default();
        let make = |actor: &str, kind, tag: &str, intensity| ActCue {
            actor_id: actor.into(),
            kind,
            tag: tag.into(),
            intensity,
            duration_ms: None,
        };
        assert!(stage.accept_cue("aster", make("aster", CueKind::Motion, "wave", 0.5)));
        assert_eq!(stage.cue.as_ref().unwrap().value.kind, CueKind::Motion);
        assert!(!stage.accept_cue("aster", make("other", CueKind::Emotion, "angry", 1.0)));
        assert!(!stage.accept_cue("aster", make("aster", CueKind::Emotion, "happy", f32::NAN)));
        assert_eq!(stage.cue.as_ref().unwrap().value.tag, "wave");
        stage.paused = true;
        assert!(!stage.accept_cue("aster", make("aster", CueKind::Vfx, "sparkle", 0.8)));
        stage.paused = false;
        assert!(stage.accept_cue("aster", make("aster", CueKind::Vfx, "sparkle", 0.8)));
        assert_eq!(stage.cue.as_ref().unwrap().value.kind, CueKind::Vfx);
    }

    fn descriptor_with_vfx(id: &str, mappings: Value) -> CatalogDescriptor {
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "format": "vrm",
            "source": "file",
            "file": "/models/a.vrm",
            "url": "",
            "vfxMappings": mappings
        }))
        .unwrap()
    }

    fn stage_with_model(model: CatalogDescriptor) -> Stage {
        let mut stage = Stage::default();
        stage.descriptor = Some(Descriptor {
            kind: ModelKind::Vrm,
            source: "file".into(),
            value: model.file.clone(),
            id: model.id.clone(),
            sprite: None,
            outfits: None,
        });
        stage.catalogue = vec![model];
        stage
    }

    fn vfx(tag: &str, duration_ms: Option<u64>) -> ActCue {
        ActCue {
            actor_id: "aster".into(),
            kind: CueKind::Vfx,
            tag: tag.into(),
            intensity: 0.8,
            duration_ms,
        }
    }

    fn aura_stage(reduced_motion: bool) -> rune::Runtime<State> {
        let size = (450., 600.);
        let mut ui =
            crate::test_app("stage", size).headless_runtime(size, rune::Env::new(true, 1.));
        settled(&mut ui);
        let handle = ui.state.runtime_handle().unwrap();
        ui.state.executor.block_on(async {
            handle
                .update::<anima_core::settings::GeneralSettings>(move |s| {
                    s.disable_transitions = reduced_motion;
                })
                .await
                .unwrap();
            let missing = handle.cache_directory().unwrap().join("missing.vrm");
            handle
                .update::<StageModelSettings>(move |s| {
                    s.model_id = "selected".into();
                    s.catalog = serde_json::from_value(json!([{
                        "id":"selected", "name":"Selected", "format":"vrm",
                        "source":"file", "file":missing, "url":"",
                        "expressionCapabilities":[{"rawKey":"raw_joy", "label":"Joy"}],
                        "vfxMappings":{"magic":["celebrate"], "ice":["cold"]}
                    }]))
                    .unwrap();
                })
                .await
                .unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            ui.frame(0.);
            if capture_ready(&ui.state, "model-error") && ui.reduced_motion() == reduced_motion {
                return ui;
            }
            assert!(
                Instant::now() < deadline,
                "model and motion settings did not load"
            );
            std::thread::yield_now();
        }
    }

    fn stage_act(ui: &mut rune::Runtime<State>, marker: &str) {
        for value in anima_runtime::events::CueParser::default().feed(marker, true) {
            ui.update(move |s, _| cue(s, value));
        }
        ui.frame(0.);
    }

    fn aura_opacity(ui: &rune::Runtime<State>, name: &str) -> f32 {
        let elements = ui.elements();
        let current = |key: &str| {
            elements
                .iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key} for {name}"))
        };
        let aura = current("stage-vfx-aura");
        assert!(aura.inert && aura.visible[2] > 0. && aura.visible[3] > 0.);
        assert_eq!(aura.border_color, Some(aura_colour(name).alpha(0.6)));
        assert_eq!(aura.loop_phase.is_none(), ui.reduced_motion());
        assert_eq!(
            current("stage-cue").text.as_deref().unwrap(),
            format!("VFX · {name}")
        );
        assert_eq!(current("stage-model-error").role, "alert");
        assert!(!character_visible(&ui.state));
        assert!(ui.find("stage-model-frame").is_none());
        aura.opacity * aura.layer_opacity
    }

    // Sample the outer 16 pixels of the composed backdrop at mid-height, away
    // from the badge and the recovery card. An isolated aura could be occluded.
    fn backdrop_rim(ui: &mut rune::Runtime<State>) -> [u8; 64] {
        ui.capture_subtree_pixels("stage-backdrop")
            .unwrap()
            .with_rgba(|w, h, rgba| {
                let row = (h / 2 * w * 4) as usize;
                rgba[row..row + 64].try_into().unwrap()
            })
            .unwrap()
    }

    fn assert_no_aura_or_badge(ui: &rune::Runtime<State>) {
        assert!(
            !ui.elements()
                .iter()
                .any(|e| { matches!(e.key.as_deref(), Some("stage-vfx-aura" | "stage-cue")) })
        );
    }

    #[test]
    fn reduced_motion_saved_aura_replacement_outlives_the_previous_deadline() {
        let mut ui = aura_stage(true);
        let bare = backdrop_rim(&mut ui);
        stage_act(&mut ui, "<|ACT:emotion=celebrate intensity=0.8|>");
        assert_eq!(aura_opacity(&ui, "magic"), 1.);
        let magic = backdrop_rim(&mut ui);
        assert_ne!(magic, bare);
        ui.frame(3.9);
        assert_eq!(aura_opacity(&ui, "magic"), 1.);
        assert_eq!(backdrop_rim(&mut ui), magic);
        stage_act(&mut ui, "<|ACT:vfx=fire intensity=0.8 duration_ms=250|>");
        assert_eq!(aura_opacity(&ui, "fire"), 1.);
        ui.frame(0.150);
        assert_eq!(aura_opacity(&ui, "fire"), 1.);
        let fire = backdrop_rim(&mut ui);
        assert_ne!(fire, magic);
        assert_ne!(fire, bare);
        ui.frame(0.100);
        assert_no_aura_or_badge(&ui);
        assert_eq!(backdrop_rim(&mut ui), bare);

        stage_act(&mut ui, "<|ACT:vfx=magic|>");
        assert_eq!(aura_opacity(&ui, "magic"), 1.);
        ui.click("stage-change-model");
        assert!(ui.file_dialog().is_some());
    }

    #[test]
    fn act_seconds_animate_and_expire_builtin_and_custom_auras() {
        let mut ui = aura_stage(false);
        stage_act(&mut ui, "<|ACT:{}|>");
        assert_no_aura_or_badge(&ui);
        let bare = backdrop_rim(&mut ui);
        // Electric must start a new pulse while magic is still mounted but its
        // one-shot animation has already released back to full opacity.
        stage_act(&mut ui, "<|ACT:vfx=magic intensity=1|>");
        ui.frame(0.200);
        assert_eq!(aura_opacity(&ui, "magic"), 1.);
        assert_ne!(backdrop_rim(&mut ui), bare);
        for (tag, name) in [
            ("electric", "electric"),
            ("verdant", "verdant"),
            ("cold", "ice"),
        ] {
            stage_act(
                &mut ui,
                &format!("<|ACT:vfx={tag} intensity=1 duration=0.025|>"),
            );
            let first = aura_opacity(&ui, name);
            ui.frame(0.024);
            let animated = aura_opacity(&ui, name);
            assert!(
                animated > first && animated < 1.,
                "{name}: {first} → {animated}"
            );
            assert_ne!(backdrop_rim(&mut ui), bare, "{name} did not paint");
            ui.frame(0.001);
            assert_no_aura_or_badge(&ui);
            assert_eq!(backdrop_rim(&mut ui), bare, "{name} still painted at 25 ms");
        }
    }

    #[test]
    fn saved_vfx_keywords_resolve_exactly_and_case_insensitively() {
        let model = descriptor_with_vfx("model", json!({"magic":["celebrate"], "ice":["COLD"]}));
        assert_eq!(
            resolve_aura(Some(&model), "MAGIC").as_deref(),
            Some("magic")
        );
        assert_eq!(
            resolve_aura(Some(&model), "Celebrate").as_deref(),
            Some("magic")
        );
        assert_eq!(resolve_aura(Some(&model), "cold").as_deref(), Some("ice"));
        assert_eq!(
            resolve_aura(Some(&model), "electric").as_deref(),
            Some("electric")
        );
        assert_eq!(
            resolve_aura(Some(&model), "spark").as_deref(),
            Some("electric")
        );
        assert_eq!(
            resolve_aura(Some(&model), "verdant").as_deref(),
            Some("verdant")
        );
        assert_eq!(resolve_aura(Some(&model), "angry-ish"), None);
        assert_eq!(resolve_aura(Some(&model), "not a keyword"), None);
        assert_eq!(resolve_aura(Some(&model), ""), None);
    }

    #[test]
    fn saved_vfx_bindings_override_defaults_and_direct_names_work() {
        let model = descriptor_with_vfx("model", json!({"joy":["anger"]}));
        assert_eq!(resolve_aura(Some(&model), "ANGER").as_deref(), Some("joy"));
        assert_eq!(
            resolve_aura(Some(&model), "magic").as_deref(),
            Some("magic")
        );
        assert_eq!(
            resolve_aura(Some(&model), "spark").as_deref(),
            Some("electric")
        );
        assert_eq!(resolve_aura(Some(&model), "nope"), None);
        assert_eq!(resolve_aura(None, "fire").as_deref(), Some("fire"));
        assert_eq!(resolve_aura(None, "spark").as_deref(), Some("electric"));
        let malformed = descriptor_with_vfx("bad", json!({"ice": 7, "fire": ["anger"]}));
        assert_eq!(resolve_aura(Some(&malformed), "ice"), None);
        assert_eq!(
            resolve_aura(Some(&malformed), "anger").as_deref(),
            Some("fire")
        );
    }

    #[test]
    fn mapped_emotion_creates_saved_aura_without_changing_emotion_channel() {
        let mut stage = stage_with_model(descriptor_with_vfx("model", json!({"joy":["anger"]})));
        assert!(stage.accept_cue(
            "aster",
            ActCue {
                actor_id: "aster".into(),
                kind: CueKind::Emotion,
                tag: "anger".into(),
                intensity: 0.8,
                duration_ms: None,
            }
        ));
        let cue = stage.cue.as_ref().unwrap();
        assert_eq!(cue.value.kind, CueKind::Emotion);
        assert_eq!(cue.value.tag, "anger");
        assert_eq!(cue.aura.as_deref(), Some("joy"));
    }

    #[test]
    fn mapped_emotion_with_unplayable_capability_keeps_aura_but_no_morph() {
        let mut model = descriptor_with_vfx("model", json!({"joy":["anger"]}));
        model.expression_capabilities = Some(vec![json!({
            "rawKey": "anger", "label": "Anger", "usable": false
        })]);
        let mut stage = stage_with_model(model);
        assert!(stage.accept_cue(
            "aster",
            ActCue {
                actor_id: "aster".into(),
                kind: CueKind::Emotion,
                tag: "anger".into(),
                intensity: 0.8,
                duration_ms: None,
            }
        ));
        let cue = stage.cue.as_ref().unwrap();
        assert_eq!(cue.value.tag, "anger");
        assert_eq!(cue.aura.as_deref(), Some("joy"));
        assert!(!cue.emotion);
    }

    #[test]
    fn literal_vfx_resolves_builtin_aura_without_a_model_and_displays_it() {
        assert_eq!(resolve_aura(None, "fire").as_deref(), Some("fire"));
        assert_eq!(resolve_aura(None, "spark").as_deref(), Some("electric"));
        let mut stage = Stage::default();
        assert!(stage.accept_cue("aster", vfx("fire", None)));
        let cue = stage.cue.as_ref().unwrap();
        assert_eq!(cue.aura.as_deref(), Some("fire"));
        assert_eq!(cue_label(cue), "fire");
        assert_eq!(cue.expires, 4.0);
    }

    #[test]
    fn aura_lifetime_defaults_overrides_and_expiry_are_fenced_by_replacement() {
        let mut stage =
            stage_with_model(descriptor_with_vfx("model", json!({"magic":["celebrate"]})));
        assert!(stage.accept_cue("aster", vfx("celebrate", None)));
        let first = stage.cue.as_ref().unwrap();
        assert_eq!(first.aura.as_deref(), Some("magic"));
        assert_eq!(first.expires, 4.0);
        stage.clock_ms = 3_750;
        stage.advance_cue();
        assert!(stage.cue.is_some());
        stage.clock_ms = 4_000;
        stage.advance_cue();
        assert!(stage.cue.is_none());

        assert!(stage.accept_cue("aster", vfx("fire", Some(250))));
        assert_eq!(stage.cue.as_ref().unwrap().expires, 4.25);
        stage.clock_ms = 4_100;
        stage.advance_cue();
        assert!(stage.cue.is_some());
        assert!(stage.accept_cue("aster", vfx("electric", Some(50))));
        stage.clock_ms = 4_120;
        stage.advance_cue();
        assert_eq!(stage.cue.as_ref().unwrap().value.tag, "electric");
        stage.clock_ms = 4_200;
        stage.advance_cue();
        assert!(stage.cue.is_none());
    }

    fn foreign(mut cue: ActCue, actor: &'static str) -> ActCue {
        cue.actor_id = actor.into();
        cue
    }

    #[test]
    fn aura_bearing_vfx_keeps_its_canonical_label() {
        let mut stage =
            stage_with_model(descriptor_with_vfx("model", json!({"magic":["celebrate"]})));
        assert!(stage.accept_cue("aster", vfx("celebrate", None)));
        let cue = stage.cue.as_ref().unwrap();
        assert_eq!(cue.aura.as_deref(), Some("magic"));
        assert_eq!(cue_label(cue), "magic");
    }

    #[test]
    fn aura_label_is_bounded_and_control_free_for_unknown_groups() {
        let mut stage = Stage::default();
        assert!(stage.accept_cue("aster", vfx(&format!("\u{7}\n{}", "x".repeat(80)), None)));
        let cue = stage.cue.as_ref().unwrap();
        assert_eq!(cue.aura, None);
        let label = cue_label(cue);
        assert_eq!(label.chars().count(), 32);
        assert!(label.chars().all(|ch| !ch.is_control()));
    }

    #[test]
    fn unknown_wrong_actor_motion_and_hidden_cues_cannot_create_aura() {
        let mut stage = stage_with_model(descriptor_with_vfx("model", json!({"magic":[]})));
        assert!(!stage.accept_cue("aster", foreign(vfx("not-mapped", None), "other")));
        assert!(stage.cue.is_none());
        assert!(stage.accept_cue("aster", vfx("not-mapped", None)));
        assert_eq!(stage.cue.as_ref().unwrap().aura, None);
        assert!(stage.accept_cue(
            "aster",
            ActCue {
                actor_id: "default".into(),
                kind: CueKind::Motion,
                tag: "magic".into(),
                intensity: 1.0,
                duration_ms: None,
            }
        ));
        assert_eq!(stage.cue.as_ref().unwrap().aura, None);
        stage.hidden = true;
        assert!(!stage.accept_cue("aster", vfx("magic", None)));
        assert_eq!(stage.cue.as_ref().unwrap().aura, None);
    }
}
