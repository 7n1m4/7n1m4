// SPDX-License-Identifier: MIT
//! Cue, emotion and viseme routing onto Inox2D puppet parameters.

use anyhow::{Result, anyhow};
use glam::Vec2;
use inox2d::puppet::Puppet;

use crate::contract::CueStamp;

/// One mouth cue in the stage's native five-vowel form.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MouthPose {
    /// Vowel weights in `aa, ih, ou, ee, oh` order.
    pub vowels: [f32; 5],
    /// Continuous mouth-open weight in `[0, 1]`.
    pub level: f32,
}

/// Stamp of the last emotion cue applied to a puppet.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct EmotionCue {
    pub tag: String,
    pub kind: String,
    pub intensity: f32,
    pub stamp: CueStamp,
}

/// Candidate names for the puppet's mouth-open parameter.
const MOUTH_OPEN_NAMES: &[&str] = &[
    "Mouth::Open",
    "mouth_open",
    "MouthOpen",
    "mouth::open",
    "Mouth::Openness",
    "mouth_openness",
    "Open",
];

/// Candidate names for the five vowel parameters.
const VOWEL_NAMES: [&[&str]; 5] = [
    &["Mouth::A", "mouth_a", "MouthA", "Vowel::A"],
    &["Mouth::I", "mouth_i", "MouthI", "Vowel::I"],
    &["Mouth::U", "mouth_u", "MouthU", "Vowel::U"],
    &["Mouth::E", "mouth_e", "MouthE", "Vowel::E"],
    &["Mouth::O", "mouth_o", "MouthO", "Vowel::O"],
];

/// Candidate names for the composite mouth-form parameter.
const MOUTH_FORM_NAMES: &[&str] = &["Mouth::Form", "mouth_form", "MouthForm"];

/// Candidate names for idle breathing parameters.
const AMBIENT_NAMES: &[&str] = &["Idle", "Body::Breathe", "Breathe", "Breath"];

/// Emotion aliases matched case-insensitively against puppet parameters.
fn emotion_aliases(tag: &str) -> Vec<String> {
    let lower = tag.trim().to_ascii_lowercase();
    let base = match lower.as_str() {
        "happy" | "joy" | "smile" => ["happy", "joy", "smile"].as_slice(),
        "angry" | "anger" | "mad" => ["angry", "anger", "mad"].as_slice(),
        "sad" | "sadness" => ["sad", "sadness"].as_slice(),
        "surprised" | "surprise" | "shocked" => ["surprised", "surprise", "shock"].as_slice(),
        "relaxed" | "calm" | "neutral" => ["relaxed", "calm", "neutral"].as_slice(),
        _ => &[],
    };
    let mut names = vec![tag.trim().to_owned(), format!("Emotion::{tag}")];
    for alias in base {
        names.push((*alias).to_owned());
        let mut capitalized = (*alias).to_owned();
        if let Some(first) = capitalized.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        names.push(capitalized.clone());
        names.push(format!("Emotion::{capitalized}"));
        names.push(format!("Expression::{capitalized}"));
    }
    names
}

fn set_first(puppet: &mut Puppet, names: &[&str], value: Vec2) -> bool {
    puppet
        .param_ctx
        .as_mut()
        .is_some_and(|ctx| names.iter().any(|name| ctx.set(name, value).is_ok()))
}

fn set_first_owned(puppet: &mut Puppet, names: &[String], value: Vec2) -> bool {
    puppet
        .param_ctx
        .as_mut()
        .is_some_and(|ctx| names.iter().any(|name| ctx.set(name, value).is_ok()))
}

/// Set all mouth parameters for the current frame; errors when no mouth
/// parameter exists at all so lip-sync is never silently skipped.
pub(crate) fn set_mouth_params(puppet: &mut Puppet, pose: &MouthPose) -> Result<()> {
    let peak = pose.vowels.iter().copied().fold(0.0_f32, f32::max);
    let level = pose.level.max(peak).clamp(0.0, 1.0);
    if !set_first(puppet, MOUTH_OPEN_NAMES, Vec2::splat(level)) {
        return Err(anyhow!(
            "This Inochi2D puppet has no mouth parameters for lip-sync"
        ));
    }
    for (names, weight) in VOWEL_NAMES.iter().zip(pose.vowels) {
        let _ = set_first(puppet, names, Vec2::splat(weight.clamp(0.0, 1.0)));
    }
    let (dominant, dominant_weight) = pose
        .vowels
        .iter()
        .copied()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .unwrap_or((0, 0.0));
    let _ = set_first(
        puppet,
        MOUTH_FORM_NAMES,
        Vec2::new(
            (dominant as f32 / 4.0) * 2.0 - 1.0,
            dominant_weight.clamp(0.0, 1.0),
        ),
    );
    Ok(())
}

/// Validate that a puppet exposes mouth parameters for lip-sync.
pub(crate) fn validate_mouth(puppet: &mut Puppet, pose: &MouthPose) -> Result<()> {
    puppet.begin_frame();
    let result = set_mouth_params(puppet, pose);
    puppet.end_frame(0.0);
    result
}

/// Apply mouth, emotion and ambient cues together for one puppet frame.
pub(crate) fn apply_frame(
    puppet: &mut Puppet,
    mouth: &MouthPose,
    emotion: Option<&EmotionCue>,
    ambient: f32,
    dt: f32,
) -> Result<()> {
    puppet.begin_frame();
    set_mouth_params(puppet, mouth)?;
    if let Some(emotion) = emotion {
        let names = emotion_aliases(&emotion.tag);
        let _ = set_first_owned(
            puppet,
            &names,
            Vec2::splat(emotion.intensity.clamp(0.0, 1.0)),
        );
    }
    let _ = set_first(
        puppet,
        AMBIENT_NAMES,
        Vec2::splat((ambient * std::f32::consts::TAU).sin()),
    );
    puppet.end_frame(dt);
    Ok(())
}
