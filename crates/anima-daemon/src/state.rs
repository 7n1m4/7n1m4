// SPDX-License-Identifier: MIT
//! The pause / arm / lockdown state machine (pure logic, no bus).
//!
//! Model: three independent switches, evaluated in one place.
//!
//! * per-source `armed` flags — flipped by `SetSource`, never touched by
//!   pause/lockdown;
//! * `user_paused` — the kill switch (`Pause(true)`);
//! * `lockdown_reasons` — the set of active lockdown reasons (screen locked,
//!   machine asleep). Lockdown is in effect while **any** reason is present;
//!   `lockdown_end(reason)` removes only that reason.
//!
//! Effective armed (`effective_armed`) = `armed[source] && !user_paused && no lockdown reasons active`.
//!
//! Precedence rule (spec §F rail 2 + lockdown coverage, exact):
//! lockdown clearing (unlock / wake) re-arms the T0 sources automatically
//! **only when the user has not explicitly paused**. If `user_paused`, the
//! sensors stay disarmed — the user's kill switch always wins over the
//! automatic re-arm. Per-source `armed=false` survives both transitions.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Sleep,
    Lock,
    Media,
    Network,
    Power,
    Screen,
    Units,
}

impl Source {
    pub const ALL: [Source; 7] = [
        Source::Sleep,
        Source::Lock,
        Source::Media,
        Source::Network,
        Source::Power,
        Source::Screen,
        Source::Units,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Source::Sleep => "sleep",
            Source::Lock => "lock",
            Source::Media => "media",
            Source::Network => "network",
            Source::Power => "power",
            Source::Screen => "screen",
            Source::Units => "units",
        }
    }

    pub fn from_name(name: &str) -> Option<Source> {
        match name {
            "sleep" => Some(Source::Sleep),
            "lock" => Some(Source::Lock),
            "media" => Some(Source::Media),
            "network" => Some(Source::Network),
            "power" => Some(Source::Power),
            "screen" => Some(Source::Screen),
            "units" => Some(Source::Units),
            _ => None,
        }
    }

    fn index(self) -> usize {
        match self {
            Source::Sleep => 0,
            Source::Lock => 1,
            Source::Media => 2,
            Source::Network => 3,
            Source::Power => 4,
            Source::Screen => 5,
            Source::Units => 6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockdownReason {
    Locked,
    Sleep,
}

#[derive(Debug)]
pub struct Awareness {
    armed: [bool; 7],
    user_paused: bool,
    /// Active lockdown reasons (locked / asleep). Lockdown is effective
    /// while the set is non-empty; at most one entry per reason.
    lockdown_reasons: Vec<LockdownReason>,
}

impl Default for Awareness {
    fn default() -> Self {
        Self::new()
    }
}

impl Awareness {
    pub fn new() -> Self {
        Awareness {
            armed: [true; 7],
            user_paused: false,
            lockdown_reasons: Vec::new(),
        }
    }

    pub fn effective_armed(&self, source: Source) -> bool {
        self.armed[source.index()] && !self.user_paused && self.lockdown_reasons.is_empty()
    }

    /// Pause(true) kill switch / Pause(false) resume. Returns true if the
    /// flag actually changed.
    pub fn pause(&mut self, paused: bool) -> bool {
        let changed = self.user_paused != paused;
        self.user_paused = paused;
        changed
    }

    pub fn user_paused(&self) -> bool {
        self.user_paused
    }

    /// Flip one source. Returns Err(unknown source) for anything outside the
    /// seven; Ok(true) if the flag changed, Ok(false) if it was already set.
    pub fn set_source(&mut self, source: Source, enabled: bool) -> bool {
        let idx = source.index();
        let changed = self.armed[idx] != enabled;
        self.armed[idx] = enabled;
        changed
    }

    /// Begin lockdown for `reason`. Returns true if this call started
    /// lockdown (i.e. no reason was active before). Re-beginning a reason
    /// that is already active does not restart it.
    pub fn lockdown_begin(&mut self, reason: LockdownReason) -> bool {
        let was_empty = self.lockdown_reasons.is_empty();
        if !self.lockdown_reasons.contains(&reason) {
            self.lockdown_reasons.push(reason);
        }
        was_empty
    }

    /// Clear the lockdown for `reason` (unlock / wake). Removes only that
    /// reason; others survive (sleep(false) must not clear Locked). Returns
    /// true if this call ended lockdown (the last active reason was
    /// removed). Does **not** clear a user pause — the user's kill switch
    /// wins (see module docs).
    pub fn lockdown_end(&mut self, reason: LockdownReason) -> bool {
        let before = self.lockdown_reasons.len();
        self.lockdown_reasons.retain(|&r| r != reason);
        before > 0 && self.lockdown_reasons.is_empty()
    }

    #[cfg(test)]
    pub fn lockdown_active(&self) -> bool {
        !self.lockdown_reasons.is_empty()
    }

    /// `paused` in GetStatus: true when awareness is effectively off,
    /// i.e. user kill switch **or** lockdown.
    pub fn paused(&self) -> bool {
        self.user_paused || !self.lockdown_reasons.is_empty()
    }

    /// `paused_by` in GetStatus: `"user"` | `"lockdown"` | `""`.
    /// User wins the label when both are set — same precedence as the re-arm.
    pub fn paused_by(&self) -> &'static str {
        if self.user_paused {
            "user"
        } else if !self.lockdown_reasons.is_empty() {
            "lockdown"
        } else {
            ""
        }
    }

    /// Sources map for GetStatus, keyed by the T0+a11y source names.
    /// Reflects the per-source `armed` flag (what the user toggled), not the
    /// effective state — the effective state is carried by `paused`.
    pub fn sources_json(&self) -> serde_json::Value {
        let mut map = serde_json::Map::new();
        for s in Source::ALL {
            map.insert(
                s.name().to_string(),
                serde_json::Value::Bool(self.armed[s.index()]),
            );
        }
        serde_json::Value::Object(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_state_is_all_armed_not_paused() {
        let a = Awareness::new();
        assert!(!a.paused());
        assert_eq!(a.paused_by(), "");
        for s in Source::ALL {
            assert!(a.effective_armed(s));
        }
    }

    #[test]
    fn set_source_toggles_and_unknown_names_are_rejected() {
        let mut a = Awareness::new();
        assert!(Source::from_name("media").is_some());
        assert!(Source::from_name("brightness").is_none());
        assert!(a.set_source(Source::Media, false));
        assert!(!a.effective_armed(Source::Media));
        assert!(a.effective_armed(Source::Network));
        // Idempotent: second identical set reports no change.
        assert!(!a.set_source(Source::Media, false));
        assert!(a.set_source(Source::Media, true));
        assert!(a.effective_armed(Source::Media));
    }

    #[test]
    fn pause_disarms_everything_and_resume_restores() {
        let mut a = Awareness::new();
        a.set_source(Source::Media, false);
        assert!(a.pause(true));
        for s in Source::ALL {
            assert!(
                !a.effective_armed(s),
                "{} should be disarmed by pause",
                s.name()
            );
        }
        assert!(a.paused());
        assert_eq!(a.paused_by(), "user");
        assert!(a.pause(false));
        assert!(a.effective_armed(Source::Network));
        // The per-source user choice survives the pause cycle.
        assert!(!a.effective_armed(Source::Media));
        assert!(!a.paused());
    }

    #[test]
    fn unlock_rearm_respects_explicit_user_pause() {
        let mut a = Awareness::new();
        // Lock begins (no user pause): disarmed.
        assert!(a.lockdown_begin(LockdownReason::Locked));
        assert!(!a.effective_armed(Source::Sleep));
        assert!(a.paused());
        assert_eq!(a.paused_by(), "lockdown");
        // Unlock clears lockdown: automatic re-arm, because user never paused.
        assert!(a.lockdown_end(LockdownReason::Locked));
        assert!(a.effective_armed(Source::Sleep));
        assert!(!a.paused());

        // Now the user pauses explicitly, then a lock/unlock cycle happens.
        a.pause(true);
        a.lockdown_begin(LockdownReason::Locked);
        a.lockdown_end(LockdownReason::Locked);
        assert!(
            !a.effective_armed(Source::Sleep),
            "user pause must win over unlock re-arm"
        );
        assert!(a.paused());
        assert_eq!(a.paused_by(), "user");
        // Pause(false) after unlock does resume (user changed their mind).
        a.pause(false);
        assert!(a.effective_armed(Source::Sleep));
    }

    #[test]
    fn sleep_lockdown_same_precedence_rules() {
        let mut a = Awareness::new();
        a.lockdown_begin(LockdownReason::Sleep);
        assert_eq!(a.paused_by(), "lockdown");
        assert!(!a.lockdown_begin(LockdownReason::Locked)); // re-begin does not restart it
        assert!(a.lockdown_active());
        // Ending the sleep reason alone leaves the lock reason active.
        assert!(!a.lockdown_end(LockdownReason::Sleep));
        assert!(a.lockdown_active());
        assert!(a.lockdown_end(LockdownReason::Locked));
        assert!(!a.lockdown_active());
        assert!(!a.lockdown_end(LockdownReason::Locked)); // second clear reports no lockdown
    }

    #[test]
    fn sleep_then_lock_then_wake_keeps_lockdown_active() {
        let mut a = Awareness::new();
        assert!(a.lockdown_begin(LockdownReason::Sleep));
        assert!(!a.lockdown_begin(LockdownReason::Locked)); // already in lockdown
                                                            // Wake (sleep false) must not clear the lock reason.
        assert!(!a.lockdown_end(LockdownReason::Sleep));
        assert!(a.lockdown_active());
        assert!(!a.effective_armed(Source::Media));
        assert!(a.paused());
        // Unlock then fully clears it.
        assert!(a.lockdown_end(LockdownReason::Locked));
        assert!(!a.lockdown_active());
        assert!(a.effective_armed(Source::Media));
    }

    #[test]
    fn per_source_disarm_survives_lockdown_cycle() {
        let mut a = Awareness::new();
        a.set_source(Source::Power, false);
        a.lockdown_begin(LockdownReason::Locked);
        a.lockdown_end(LockdownReason::Locked);
        assert!(!a.effective_armed(Source::Power));
        assert!(a.effective_armed(Source::Media));
    }

    #[test]
    fn units_source_toggles_and_survives_lockdown_and_pause_cycles() {
        let mut a = Awareness::new();
        assert!(Source::from_name("units").is_some());
        assert!(Source::from_name("unitss").is_none());
        assert!(a.effective_armed(Source::Units));
        // Toggle off: disarm is honest, others untouched.
        assert!(a.set_source(Source::Units, false));
        assert!(!a.effective_armed(Source::Units));
        assert!(a.effective_armed(Source::Power));
        assert!(!a.set_source(Source::Units, false));
        // Re-arm, then lockdown (sleep) disarms, wake re-arms.
        assert!(a.set_source(Source::Units, true));
        a.lockdown_begin(LockdownReason::Sleep);
        assert!(!a.effective_armed(Source::Units));
        assert!(a.lockdown_end(LockdownReason::Sleep));
        assert!(a.effective_armed(Source::Units));
        // Pause (kill switch) disarms; unlock/wake must not override it.
        a.pause(true);
        assert!(!a.effective_armed(Source::Units));
        a.lockdown_begin(LockdownReason::Locked);
        a.lockdown_end(LockdownReason::Locked);
        assert!(!a.effective_armed(Source::Units));
        a.pause(false);
        assert!(a.effective_armed(Source::Units));
    }

    #[test]
    fn pause_during_lockdown_survives_lockdown_end() {
        let mut a = Awareness::new();
        assert!(a.lockdown_begin(LockdownReason::Locked));
        // Manual pause arrives while lockdown is already active.
        assert!(a.pause(true));
        assert_eq!(a.paused_by(), "user");
        // Ending the last lockdown reason reports lockdown ended, but the
        // user kill switch must not be cleared by it.
        assert!(a.lockdown_end(LockdownReason::Locked));
        assert!(!a.lockdown_active());
        assert!(a.user_paused());
        assert!(a.paused());
        assert_eq!(a.paused_by(), "user");
        assert!(!a.effective_armed(Source::Media));
        assert!(a.pause(false));
        assert!(a.effective_armed(Source::Media));
    }

    #[test]
    fn sources_json_shape() {
        let a = Awareness::new();
        let v = a.sources_json();
        for name in Source::ALL.iter().map(|s| s.name()) {
            assert_eq!(v[name], serde_json::json!(true), "missing key {name}");
        }
    }
}
#[cfg(test)]
mod tdd_w047_tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn source_name_roundtrip_for_all_sources_and_rejects_noncanonical() {
        for s in Source::ALL {
            assert_eq!(
                Source::from_name(s.name()),
                Some(s),
                "name({s:?}) must roundtrip"
            );
        }
        // from_name is exact-match: case, whitespace, and partial names miss.
        for bad in [
            "", "Sleep", "SLEEP", " sleep", "sleep ", "slee", "lock\n", "Media", "units2",
        ] {
            assert_eq!(Source::from_name(bad), None, "{bad:?} must be rejected");
        }
    }

    #[test]
    fn source_names_are_distinct_and_all_covers_seven() {
        assert_eq!(Source::ALL.len(), 7);
        let names: HashSet<&str> = Source::ALL.iter().map(|s| s.name()).collect();
        assert_eq!(names.len(), 7, "every source name must be unique");
        let variants: HashSet<Source> = Source::ALL.iter().copied().collect();
        assert_eq!(
            variants.len(),
            7,
            "ALL must contain each variant exactly once"
        );
    }

    #[test]
    fn default_matches_new_fresh_state() {
        let a = Awareness::default();
        assert!(!a.paused());
        assert!(!a.user_paused());
        assert_eq!(a.paused_by(), "");
        assert!(!a.lockdown_active());
        for s in Source::ALL {
            assert!(
                a.effective_armed(s),
                "{} fresh via Default must be armed",
                s.name()
            );
        }
        assert_eq!(a.sources_json(), Awareness::new().sources_json());
    }

    #[test]
    fn lockdown_begin_duplicate_reason_is_single_entry_and_end_clears_once() {
        let mut a = Awareness::new();
        assert!(
            a.lockdown_begin(LockdownReason::Sleep),
            "first begin starts lockdown"
        );
        assert!(
            !a.lockdown_begin(LockdownReason::Sleep),
            "re-begin must not restart"
        );
        assert!(!a.lockdown_begin(LockdownReason::Sleep));
        // One end clears the single stored entry fully.
        assert!(a.lockdown_end(LockdownReason::Sleep));
        assert!(!a.lockdown_active());
        assert!(a.effective_armed(Source::Network));
        assert!(!a.paused());
    }

    #[test]
    fn lockdown_end_on_fresh_state_and_absent_reason_is_noop() {
        let mut a = Awareness::new();
        // Ending a lockdown that never began reports false and changes nothing.
        assert!(!a.lockdown_end(LockdownReason::Locked));
        assert!(!a.lockdown_end(LockdownReason::Sleep));
        assert!(!a.lockdown_active());
        assert!(!a.paused());
        assert_eq!(a.paused_by(), "");
        for s in Source::ALL {
            assert!(a.effective_armed(s));
        }
        // Ending the *other* reason while only one is active is also a no-op.
        assert!(a.lockdown_begin(LockdownReason::Locked));
        assert!(!a.lockdown_end(LockdownReason::Sleep));
        assert!(a.lockdown_active());
        assert_eq!(a.paused_by(), "lockdown");
        assert!(!a.effective_armed(Source::Screen));
    }

    #[test]
    fn lockdown_two_reasons_in_either_end_order_requires_both_cleared() {
        for (first_end, second_end) in [
            (LockdownReason::Sleep, LockdownReason::Locked),
            (LockdownReason::Locked, LockdownReason::Sleep),
        ] {
            let mut a = Awareness::new();
            assert!(a.lockdown_begin(LockdownReason::Sleep));
            assert!(!a.lockdown_begin(LockdownReason::Locked));
            // Clearing one of two reasons never ends lockdown / re-arms.
            assert!(!a.lockdown_end(first_end));
            assert!(a.lockdown_active());
            assert!(a.paused());
            for s in Source::ALL {
                assert!(
                    !a.effective_armed(s),
                    "{} must stay disarmed with one reason left",
                    s.name()
                );
            }
            assert!(a.lockdown_end(second_end));
            assert!(!a.lockdown_active());
            assert!(!a.paused());
            for s in Source::ALL {
                assert!(a.effective_armed(s));
            }
        }
    }

    #[test]
    fn pause_idempotent_and_user_paused_accessor_tracks_flag() {
        let mut a = Awareness::new();
        assert!(!a.user_paused());
        // pause(false) on an unpaused state is a no-change, not an error.
        assert!(!a.pause(false));
        assert!(!a.user_paused());
        assert!(a.pause(true));
        assert!(a.user_paused());
        // Re-pausing reports no change and stays paused.
        assert!(!a.pause(true));
        assert!(a.user_paused());
        assert!(a.paused());
        assert_eq!(a.paused_by(), "user");
        assert!(a.pause(false));
        assert!(!a.user_paused());
        assert!(!a.pause(false));
    }

    #[test]
    fn sources_json_reflects_per_source_flags_not_effective_state_and_exact_keys() {
        let mut a = Awareness::new();
        a.set_source(Source::Power, false);
        a.set_source(Source::Units, false);
        a.pause(true);
        a.lockdown_begin(LockdownReason::Locked);
        // Effective state is fully off, but sources_json reports the
        // per-source armed flags (user toggles), per its contract.
        let v = a.sources_json();
        let obj = v.as_object().expect("sources_json must be an object");
        assert_eq!(obj.len(), 7, "exactly the seven source keys");
        for s in Source::ALL {
            let expected = !matches!(s, Source::Power | Source::Units);
            assert_eq!(
                v[s.name()],
                serde_json::json!(expected),
                "{} in sources_json must reflect armed flag, not effective state",
                s.name()
            );
        }
        assert!(
            !a.effective_armed(Source::Media),
            "pause+lockdown disarms effectively"
        );
        // Toggling a source while paused still updates sources_json and
        // takes effect once unpaused and unlocked.
        assert!(a.set_source(Source::Power, true));
        assert_eq!(a.sources_json()["power"], serde_json::json!(true));
        assert!(!a.effective_armed(Source::Power));
        a.pause(false);
        a.lockdown_end(LockdownReason::Locked);
        assert!(a.effective_armed(Source::Power));
        assert!(!a.effective_armed(Source::Units));
    }

    #[test]
    fn every_source_index_is_independent_under_exhaustive_disarm() {
        // Walk ALL: disarming each in turn must flip exactly that source.
        let mut a = Awareness::new();
        for target in Source::ALL {
            assert!(
                a.set_source(target, false),
                "{} initial disarm must report change",
                target.name()
            );
            for s in Source::ALL {
                let expected = a.sources_json()[s.name()] == serde_json::json!(true);
                assert_eq!(
                    a.effective_armed(s),
                    expected,
                    "{} after disarming {}",
                    s.name(),
                    target.name()
                );
            }
        }
        // All disarmed: paused() is still false (pause/lockdown are separate).
        assert!(!a.paused());
        assert_eq!(a.paused_by(), "");
        // Re-arming all restores full effective arming.
        for s in Source::ALL {
            assert!(a.set_source(s, true));
        }
        for s in Source::ALL {
            assert!(a.effective_armed(s));
        }
    }
}
