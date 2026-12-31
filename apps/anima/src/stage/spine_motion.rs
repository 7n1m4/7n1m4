// SPDX-License-Identifier: MIT

use super::{ActCue, CueKind, ModelKind, Stage, matching_capability, targets_actor};

impl Stage {
    /// Consume Spine motion attempts separately from the generic cue badge. Only
    /// the loaded skeleton knows whether a catalog entry still exists. Neither
    /// a hit nor a miss should displace an expression or announce playback.
    pub(super) fn spine_motion(&mut self, actor: &str, cue: &ActCue) -> bool {
        let Some(model) = self.descriptor.as_ref() else {
            return false;
        };
        if model.kind != ModelKind::Spine || cue.kind != CueKind::Motion {
            return false;
        }
        if self.hidden
            || self.paused
            || self.actor != actor
            || !targets_actor(actor, cue)
            || !cue.intensity.is_finite()
        {
            return true;
        }
        let rows = self
            .catalogue
            .iter()
            .find(|row| row.id == model.id)
            .and_then(|row| row.motion_capabilities.as_deref())
            .unwrap_or_default();
        // Literal names own the whole tag, even when disabled or missing from
        // the skeleton. Only unclaimed names can be playback instructions.
        if let Some((key, enabled)) = matching_capability(rows, &cue.tag) {
            if enabled {
                self.player.motion(key, false);
            }
        } else if cue.tag.eq_ignore_ascii_case("stop") {
            self.player.stop_motion();
        } else if let Some((name, suffix)) = cue.tag.split_once('#') {
            if suffix.eq_ignore_ascii_case("loop") {
                if rows.is_empty() {
                    self.player.motion(name, true);
                } else if let Some((key, true)) = matching_capability(rows, name) {
                    self.player.motion(key, true);
                }
            }
        } else if rows.is_empty() {
            self.player.motion(&cue.tag, false);
        }
        true
    }
}
