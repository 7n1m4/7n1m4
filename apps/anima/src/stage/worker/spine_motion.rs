// SPDX-License-Identifier: MIT

use super::{BackendKind, Native, Player, RENDER_FAILED};
use std::ffi::CString;

// A single slot would let a stale catalog entry erase a valid pending cue.
// Bound the batch even if the model takes a long time to load. Stop always wins
// over earlier attempts and is never dropped when the batch is full.
const MAX_PENDING: usize = 32;

#[derive(Default)]
pub(super) struct Motions {
    stop: bool,
    plays: Vec<(CString, bool)>,
}

impl Motions {
    pub(super) fn is_empty(&self) -> bool {
        !self.stop && self.plays.is_empty()
    }
}

impl Player {
    pub(in crate::stage) fn motion(&mut self, key: &str, looping: bool) {
        if self.kind != Some(BackendKind::Spine) || key.is_empty() {
            return;
        }
        let mut control = self
            .shared
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if control.paused || control.cues.motion.plays.len() >= MAX_PENDING {
            return;
        }
        let Ok(key) = CString::new(key) else {
            return;
        };
        control.cues.motion.plays.push((key, looping));
        drop(control);
        self.shared.changed.notify_one();
    }

    pub(in crate::stage) fn stop_motion(&mut self) {
        if self.kind != Some(BackendKind::Spine) {
            return;
        }
        let mut control = self
            .shared
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        control.cues.motion.plays.clear();
        control.cues.motion.stop = true;
        drop(control);
        self.shared.changed.notify_one();
    }
}

#[cfg(all(test, feature = "ui-test"))]
impl Player {
    pub(in crate::stage) fn prepare_spine_test(&mut self) {
        self.kind = Some(BackendKind::Spine);
    }

    pub(in crate::stage) fn pending_motion(&self) -> (bool, usize) {
        let control = self.shared.control.lock().unwrap();
        let motions = &control.cues.motion;
        (motions.stop, motions.plays.len())
    }
}

impl Native {
    pub(super) fn reset_spine_motion(&mut self) -> Result<(), &'static str> {
        if self.kind == BackendKind::Spine {
            self.backend
                .stop_spine_motion(self.handle.ok_or(RENDER_FAILED)?)
                .map_err(|_| RENDER_FAILED)?;
        }
        Ok(())
    }

    pub(super) fn apply_motion(&mut self, motions: Motions) -> Result<(), &'static str> {
        if motions.is_empty() || self.kind != BackendKind::Spine {
            return Ok(());
        }
        let handle = self.handle.ok_or(RENDER_FAILED)?;
        // Only the last playable cue can affect this frame. Missing clips
        // neither tear down the model nor cancel an earlier valid command.
        for (key, looping) in motions.plays.into_iter().rev() {
            if self
                .backend
                .play_spine_motion(handle, &key, looping)
                .is_ok()
            {
                return Ok(());
            }
        }
        if motions.stop {
            self.reset_spine_motion()?;
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "ui-test"))]
mod tests {
    use super::super::{Model, TextureBook};
    use super::*;
    use crate::stage::{CardModel, Stage, descriptor};
    use anima_core::acting::CueParser;
    use anima_types::CatalogFormat;
    use serde_json::json;
    use std::sync::Arc;

    // A stationary bar fixes the raster fit; the square above it moves right
    // for Wave, left for Bow. The disabled Hold would visibly move left too.
    fn fixture(directory: &std::path::Path) -> (Stage, Native) {
        let animation =
            |x: i32| json!({"bones":{"hand":{"translate":[{"time":0,"x":0},{"time":1,"x":x}]}}});
        let skeleton = json!({
            "skeleton":{"spine":"4.2.18"},
            "bones":[{"name":"root"},{"name":"hand","parent":"root","y":10}],
            "slots":[{"name":"base","bone":"root","attachment":"part"},
                     {"name":"square","bone":"hand","attachment":"part"}],
            "skins":[{"name":"default","attachments":{
                "base":{"part":{"width":64,"height":2}},
                "square":{"part":{"width":10,"height":10}}
            }}],
            "animations":{"idle":animation(0),"Wave":animation(24),"Stop":animation(-18),
                          "Bow":animation(-24),"Hold":animation(-12),"Wave#loop":animation(-16)}
        })
        .to_string();
        let atlas = b"part.png\nsize:32,32\nformat:RGBA8888\nfilter:Nearest,Nearest\npart\nbounds:0,0,32,32\n";
        image::RgbaImage::from_pixel(32, 32, image::Rgba([210, 60, 90, 255]))
            .save(directory.join("part.png"))
            .unwrap();
        let mut bundle = vec![BackendKind::Spine.to_wire() as u8, 0];
        for bytes in [skeleton.as_bytes(), atlas.as_slice()] {
            bundle.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            bundle.extend_from_slice(bytes);
        }
        let path = directory.join("actor.airi");
        std::fs::write(&path, bundle).unwrap();
        let mut stage = Stage::default();
        stage.actor = "hero".into();
        stage.catalogue = serde_json::from_value(json!([{
            "id":"actor", "name":"Actor", "format":CatalogFormat::SpineZip,
            "source":"file", "file":path, "url":"",
            "expressionCapabilities":[{"rawKey":"Wave","label":"Salute"},
                                      {"rawKey":"Bow","label":"Sad"}],
            "motionCapabilities":[{"rawKey":"Wave","label":"Salute","usable":true},
                                  {"rawKey":"Bow","label":"Greet"},
                                  {"rawKey":"Hold","label":"Freeze","usable":false},
                                  {"rawKey":"Missing","label":"Gone"}]
        }]))
        .unwrap();
        stage.descriptor = descriptor(CardModel::Catalog("actor"), &stage.catalogue, None).unwrap();
        stage.player.prepare_spine_test();
        let model = Model {
            kind: BackendKind::Spine,
            path,
            cache_root: directory.into(),
            options: r#"{"renderScale":0.25}"#.into(),
            max_fps: 30,
        };
        let native = Native::load(&model, Arc::<TextureBook>::default()).unwrap();
        (stage, native)
    }

    fn send(stage: &mut Stage, body: &str) {
        let cues = CueParser::default().feed(&format!("<|ACT:{body}|>"), true);
        assert_eq!(cues.len(), 1);
        assert!(stage.spine_motion("hero", &cues[0]));
    }

    // Drain the same mailbox as the worker, advancing only by the requested
    // timestep. Compare horizontal centers of the actual rendered pixels.
    fn frame(stage: &Stage, native: &mut Native, dt: f32) -> usize {
        let cues = std::mem::take(&mut stage.player.shared.control.lock().unwrap().cues);
        native.controls(cues).unwrap();
        let mut rgba = Vec::new();
        let (width, _) = native.frame(dt, &mut rgba).unwrap();
        let mut sum = 0;
        let mut count = 0;
        for (index, pixel) in rgba.chunks_exact(4).enumerate() {
            if pixel == [210, 60, 90, 255] {
                sum += index % width as usize;
                count += 1;
            }
        }
        assert!(count > 0, "missing Spine atlas pixels");
        sum / count
    }

    #[test]
    fn spine_motion_named_one_shot_and_replacement_move_real_pixels_without_expression() {
        let directory = tempfile::tempdir().unwrap();
        let (mut stage, mut native) = fixture(directory.path());
        let idle = frame(&stage, &mut native, 0.25);
        send(&mut stage, "motion=SaLuTe");
        let quarter = frame(&stage, &mut native, 0.25);
        let half = frame(&stage, &mut native, 0.25);
        assert!(idle < quarter && quarter < half);
        frame(&stage, &mut native, 0.5);
        assert_eq!(frame(&stage, &mut native, 0.25), idle);
        assert_eq!(frame(&stage, &mut native, 1.0), idle);

        send(&mut stage, "motion=wAvE#loop");
        assert_eq!(frame(&stage, &mut native, 0.25), quarter);
        assert_eq!(frame(&stage, &mut native, 2.25), half);
        send(&mut stage, "motion=Bow");
        let bow = frame(&stage, &mut native, 0.25);
        assert!(bow < idle);
        assert!(frame(&stage, &mut native, 0.25) < bow);
        frame(&stage, &mut native, 0.5);
        assert_eq!(frame(&stage, &mut native, 0.25), idle);
        let handle = native.handle.unwrap();
        assert!(native.backend.get_emotion(handle).unwrap().0.is_empty());
    }

    #[test]
    fn spine_motion_after_expression_expiry_is_not_masked_without_a_neutral_clip() {
        let directory = tempfile::tempdir().unwrap();
        let (mut stage, mut native) = fixture(directory.path());
        stage.player.visible = true;
        let idle = frame(&stage, &mut native, 0.0);
        let mut cues = CueParser::default().feed("<|ACT:emotion=sad duration_ms=500|>", true);
        assert!(stage.accept_cue("hero", cues.remove(0)));
        let expression = &stage.cue.as_ref().unwrap().value;
        stage.player.emotion(&expression.tag, expression.intensity);
        assert!(frame(&stage, &mut native, 0.5) < idle);
        stage.clock_ms = 500;
        assert!(stage.advance_cue());
        send(&mut stage, "motion=Wave");
        assert!(frame(&stage, &mut native, 0.5) > idle);
    }

    #[test]
    fn spine_motion_catalog_owns_stop_even_when_disabled_or_missing() {
        let directory = tempfile::tempdir().unwrap();
        let (mut stage, mut native) = fixture(directory.path());
        let idle = frame(&stage, &mut native, 0.0);
        let rows = stage.catalogue[0].motion_capabilities.as_mut().unwrap();
        rows[0]["label"] = json!("Big Wave");
        rows[2]["label"] = json!("Stop");
        send(&mut stage, r#"motion="bIG WaVe#loop""#);
        let wave = frame(&stage, &mut native, 0.5);
        assert!(wave > idle);
        send(&mut stage, "motion=STOP");
        assert_eq!(frame(&stage, &mut native, 1.0), wave);
        let rows = stage.catalogue[0].motion_capabilities.as_mut().unwrap();
        rows[2]["label"] = json!("Freeze");
        rows[3]["label"] = json!("Stop");
        send(&mut stage, "motion=Stop");
        assert_eq!(frame(&stage, &mut native, 1.0), wave);
        let rows = stage.catalogue[0].motion_capabilities.as_mut().unwrap();
        rows[3]["label"] = json!("Gone");
        rows[1]["label"] = json!("Stop");
        send(&mut stage, "motion=stop");
        assert!(frame(&stage, &mut native, 0.5) < idle);
        let rows = stage.catalogue[0].motion_capabilities.as_mut().unwrap();
        rows[1] = json!({"rawKey":"Stop","label":"Stand Still"});
        send(&mut stage, r#"{"motion":"Stand Still#loop"}"#);
        let literal = frame(&stage, &mut native, 0.5);
        assert!(literal < idle);
        send(&mut stage, "motion=STOP");
        assert_eq!(frame(&stage, &mut native, 0.5), literal);
    }

    #[test]
    fn spine_motion_literal_loop_names_take_priority_over_the_modifier() {
        let directory = tempfile::tempdir().unwrap();
        let (mut stage, mut native) = fixture(directory.path());
        let idle = frame(&stage, &mut native, 0.0);
        send(&mut stage, "motion=Bow#loop");
        let bow = frame(&stage, &mut native, 0.5);
        assert!(bow < idle);
        for row in [
            json!({"rawKey":"Hold","label":"Wave#loop","usable":false}),
            json!({"rawKey":"Absent","label":"Wave#loop"}),
        ] {
            stage.catalogue[0].motion_capabilities.as_mut().unwrap()[2] = row;
            send(&mut stage, "motion=WaVe#LoOp");
            assert_eq!(frame(&stage, &mut native, 1.0), bow);
        }
        for row in [
            json!({"rawKey":"Hold","label":"Wave#loop"}),
            json!({"rawKey":"Wave#loop","label":"Literal"}),
        ] {
            stage.catalogue[0].motion_capabilities.as_mut().unwrap()[2] = row;
            send(&mut stage, "motion=Wave#loop");
            let literal = frame(&stage, &mut native, 0.5);
            assert!(bow < literal && literal < idle);
            frame(&stage, &mut native, 0.5);
            assert_eq!(frame(&stage, &mut native, 0.5), idle);
        }
    }

    #[test]
    fn spine_motion_rejections_preserve_playback_and_stop_supersedes_pending_clips() {
        let directory = tempfile::tempdir().unwrap();
        let (mut stage, mut native) = fixture(directory.path());
        let idle = frame(&stage, &mut native, 0.0);
        send(&mut stage, "motion=Salute#LOOP");
        send(&mut stage, "motion=Gone");
        let wave = frame(&stage, &mut native, 0.5);
        assert!(wave > idle);
        for body in [
            "motion=Hold",
            "motion=Freeze",
            "motion=idle",
            "motion=Missing",
            "motion=Greet actor=other",
            "motion=stop actor=other",
        ] {
            send(&mut stage, body);
            assert_eq!(frame(&stage, &mut native, 1.0), wave, "{body}");
        }
        send(&mut stage, "motion=Greet#loop");
        send(&mut stage, "motion=STOP");
        send(&mut stage, "motion=Gone");
        assert_eq!(frame(&stage, &mut native, 0.25), idle);
        send(&mut stage, "motion=Bow#loop");
        assert!(frame(&stage, &mut native, 0.25) < idle);
        native.reset_spine_motion().unwrap();
        assert_eq!(frame(&stage, &mut native, 0.25), idle);
    }
}
