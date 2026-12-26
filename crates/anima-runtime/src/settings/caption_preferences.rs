// SPDX-License-Identifier: MIT

//! One caption contract for profile reads, editor validation and stage changes.

use super::sealed::Sealed;
use anima_core::settings::CaptionsSettings;
use serde_json::{Map, Value};

// Resolve the old spelling on the working copy before serde supplies defaults
// or the extension merge can resurrect it. Even a malformed current value wins:
// an old alias must never turn a corrupt row into a writable preference.
pub(super) fn caption_size(fields: &mut Map<String, Value>) {
    if let Some(size) = fields.remove("font_size") {
        fields.entry("fontSize").or_insert(size);
    }
}

fn known_docking(docking: &str) -> bool {
    matches!(docking, "top" | "bottom" | "head" | "none")
}

/// Validate the whole draft before preview or save. A legacy percentage can be
/// corrected in the editor; clamping it on read would hide an invalid sibling.
pub fn valid_captions(settings: &CaptionsSettings) -> bool {
    let offset = settings.head_tethered_caption_offset;
    known_docking(&settings.docking)
        && (50.0..=200.0).contains(&settings.font_size)
        && (0.0..=100.0).contains(&settings.opacity)
        && (0.0..=100.0).contains(&settings.head_tethered_caption_follow_strength)
        && offset.x.is_finite()
        && offset.y.is_finite()
}

impl Sealed for CaptionsSettings {
    fn project(&mut self) {
        // An unrecognized string can contain private text. Leave the choice
        // unselected and invalid until the user explicitly picks an edge.
        if !known_docking(&self.docking) {
            self.docking = String::new();
        }
    }

    fn valid_for_update(&self) -> bool {
        valid_captions(self)
    }
}
