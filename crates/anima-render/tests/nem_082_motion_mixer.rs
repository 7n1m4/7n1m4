// SPDX-License-Identifier: MIT

use std::collections::BTreeMap;
use std::fmt;

use anima_render::motion_mixer::{
    MotionClip, MotionError, MotionPlayOptions, MotionPose, MotionRegistry, NamedMotionMixer,
    STOP_CROSSFADE_SECS,
};

struct SignatureClip {
    name: &'static str,
    duration: f32,
    loop_intent: bool,
}

impl fmt::Debug for SignatureClip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignatureClip")
            .field("name", &self.name)
            .field("duration", &self.duration)
            .finish()
    }
}

impl MotionClip for SignatureClip {
    fn duration_secs(&self) -> f32 {
        self.duration
    }

    fn sample(&self, _time_secs: f32, _looping: bool) -> MotionPose {
        let mut rotations = BTreeMap::new();
        rotations.insert(self.name.to_string(), [0.0, 0.0, 0.0, 1.0]);
        MotionPose {
            rotations,
            ..Default::default()
        }
    }

    fn default_loop(&self) -> bool {
        self.loop_intent
    }
}

fn mixer_with_idle() -> NamedMotionMixer {
    let mut registry = MotionRegistry::default();
    registry
        .register(
            "idle",
            SignatureClip {
                name: "idle",
                duration: 2.0,
                loop_intent: true,
            },
        )
        .unwrap();
    registry
        .register(
            "wave",
            SignatureClip {
                name: "wave",
                duration: 1.0,
                loop_intent: false,
            },
        )
        .unwrap();
    let mut mixer = NamedMotionMixer::new(registry);
    mixer.set_idle("idle").unwrap();
    mixer
}

fn mixer_no_idle() -> NamedMotionMixer {
    let mut registry = MotionRegistry::default();
    registry
        .register(
            "wave",
            SignatureClip {
                name: "wave",
                duration: 1.0,
                loop_intent: false,
            },
        )
        .unwrap();
    NamedMotionMixer::new(registry)
}

#[test]
fn custom_vrma_id_lookup_and_play() {
    let mut mixer = mixer_with_idle();
    mixer
        .registry_mut()
        .register(
            "custom-vrma:abc-123",
            SignatureClip {
                name: "custom",
                duration: 1.5,
                loop_intent: false,
            },
        )
        .unwrap();

    // Exact key lookup resolves the custom-vrma entry.
    let entry = mixer.registry().lookup("custom-vrma:abc-123").unwrap();
    assert_eq!(entry.name, "custom-vrma:abc-123");
    assert!(!entry.default_loop);

    // Playing the custom-vrma key activates it as the transient motion.
    mixer
        .play_motion("custom-vrma:abc-123", MotionPlayOptions::default())
        .unwrap();
    assert_eq!(mixer.active_motion(), Some("custom-vrma:abc-123"));
}

#[test]
fn loop_suffix_stripped_on_register() {
    let mut mixer = mixer_with_idle();
    mixer
        .registry_mut()
        .register(
            "dance#loop",
            SignatureClip {
                name: "dance",
                duration: 1.0,
                loop_intent: false,
            },
        )
        .unwrap();

    // The stored canonical name strips the suffix; the intent is retained.
    let entry = mixer.registry().lookup("dance").unwrap();
    assert_eq!(entry.name, "dance");
    assert!(entry.default_loop);

    // Lookup with the suffixed key still resolves.
    assert!(mixer.registry().lookup("dance#loop").is_some());
}

#[test]
fn loop_suffix_on_play_sets_looping() {
    let mut mixer = mixer_with_idle();
    mixer
        .registry_mut()
        .register(
            "dance",
            SignatureClip {
                name: "dance",
                duration: 1.0,
                loop_intent: false,
            },
        )
        .unwrap();

    mixer
        .play_motion("dance#loop", MotionPlayOptions::default())
        .unwrap();
    let state = mixer.active_state().unwrap();
    assert_eq!(state.0, "dance");
    assert!(state.1.loop_clip.unwrap());
}

#[test]
fn stop_aliases_use_zero_point_three_second_fade() {
    let duration = 0.3_f32;
    assert_eq!(STOP_CROSSFADE_SECS, duration);
    let halfway = duration / 2.0;
    let just_before = duration.next_down();

    for stop_name in ["stop", "__STOP__", ""] {
        let mut mixer = mixer_no_idle();
        mixer
            .play_motion("wave", MotionPlayOptions::default())
            .unwrap();
        assert_eq!(mixer.active_motion(), Some("wave"));

        // Stop aliases halt the transient and start the fixed 0.3s stop fade.
        mixer
            .play_motion(stop_name, MotionPlayOptions::default())
            .unwrap();
        assert!(mixer.active_motion().is_none());
        assert!(mixer.has_playback()); // fade still running

        mixer.update(halfway);
        assert!(mixer.has_playback(), "{stop_name:?} ended by half-time");
        mixer.update(just_before - halfway);
        assert!(mixer.has_playback(), "{stop_name:?} ended before 0.3s");
        mixer.update(duration - just_before);
        assert!(!mixer.has_playback(), "{stop_name:?} lasted beyond 0.3s");
    }
}

#[test]
fn one_shot_auto_returns_to_idle() {
    let mut mixer = mixer_with_idle();
    mixer
        .play_motion(
            "wave",
            MotionPlayOptions {
                crossfade_secs: 0.0,
                ..MotionPlayOptions::default()
            },
        )
        .unwrap();
    assert_eq!(mixer.active_motion(), Some("wave"));

    // The one-shot clip runs to its 1.0s end and auto-returns with no fade.
    mixer.update(1.0);
    assert!(mixer.active_motion().is_none());
    assert_eq!(mixer.current_idle(), Some("idle"));
}

#[test]
fn unknown_motion_returns_error_and_preserves_playback() {
    let mut mixer = mixer_with_idle();
    mixer
        .play_motion("wave", MotionPlayOptions::default())
        .unwrap();
    assert_eq!(mixer.active_motion(), Some("wave"));

    let err = mixer
        .play_motion("nonexistent", MotionPlayOptions::default())
        .unwrap_err();
    assert_eq!(err, MotionError::UnknownMotion("nonexistent".to_string()));

    // Existing playback is left unchanged.
    assert_eq!(mixer.active_motion(), Some("wave"));
}
