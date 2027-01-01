// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the pause / arm / lockdown state
//! machine in `crates/anima-daemon/src/state.rs`.
//!
//! Exercises awareness/presence state transitions, sleep/lock/battery
//! lockdown updates, precedence rules, per-source arm independence, and
//! deterministic initial state.
//!
//! Only the public surface of `state.rs` is exercised:
//! `Awareness`, `Source`, `LockdownReason`, `Awareness::new`, `Default`,
//! `effective_armed`, `pause`, `user_paused`, `set_source`,
//! `lockdown_begin`, `lockdown_end`, `lockdown_active`, `paused`,
//! `paused_by`, and `sources_json`.

#[path = "../src/state.rs"]
mod state;

use state::{Awareness, LockdownReason, Source};

fn fresh() -> Awareness {
    Awareness::new()
}

// Deterministic initial state: fresh and Default behave identically, all
// seven sources armed, nothing paused, no lockdown, sources_json all true.
#[test]
fn initial_state_is_deterministic_and_fully_armed() {
    let a = fresh();
    let d = Awareness::default();
    assert_eq!(a.paused(), d.paused());
    assert_eq!(a.user_paused(), d.user_paused());
    assert_eq!(a.paused_by(), d.paused_by());
    assert_eq!(a.lockdown_active(), d.lockdown_active());
    assert!(!a.paused());
    assert!(!a.user_paused());
    assert_eq!(a.paused_by(), "");
    assert!(!a.lockdown_active());
    for s in Source::ALL {
        assert!(
            a.effective_armed(s),
            "{} must be armed in fresh state",
            s.name()
        );
        assert_eq!(
            a.effective_armed(s),
            d.effective_armed(s),
            "{} fresh vs Default must agree",
            s.name()
        );
    }
    let v = a.sources_json();
    let obj = v.as_object().expect("sources_json must be an object");
    assert_eq!(obj.len(), 7);
    for s in Source::ALL {
        assert_eq!(
            v[s.name()],
            serde_json::json!(true),
            "{} key must be true initially",
            s.name()
        );
    }
}

// Pause/disarm/re-arm: the user kill switch disarms everything while the
// per-source armed choice survives the cycle; resume restores effective
// arming for sources that were armed.
#[test]
fn pause_kill_switch_disarms_all_and_resume_restores_armed_sources() {
    let mut a = fresh();
    a.set_source(Source::Media, false);
    assert!(a.pause(true));
    assert!(a.user_paused());
    assert_eq!(a.paused_by(), "user");
    for s in Source::ALL {
        assert!(
            !a.effective_armed(s),
            "{} must be disarmed while paused",
            s.name()
        );
    }
    assert!(a.pause(false));
    assert!(!a.user_paused());
    assert_eq!(a.paused_by(), "");
    // Media was explicitly disarmed before the cycle; the choice survives.
    assert!(!a.effective_armed(Source::Media));
    assert!(a.effective_armed(Source::Network));
}

// Idempotent pause: pause(false) on unpaused and pause(true) on paused
// report no change; the flag tracks via user_paused().
#[test]
fn pause_is_idempotent_and_user_paused_tracks_flag() {
    let mut a = fresh();
    assert!(!a.user_paused());
    assert!(!a.pause(false));
    assert!(!a.user_paused());
    assert!(a.pause(true));
    assert!(a.user_paused());
    assert!(!a.pause(true));
    assert!(a.user_paused());
    assert!(a.paused());
    assert_eq!(a.paused_by(), "user");
    assert!(a.pause(false));
    assert!(!a.user_paused());
    assert!(!a.pause(false));
    assert!(!a.paused());
    assert_eq!(a.paused_by(), "");
}

// Sleep/lock lockdown: beginning a reason starts lockdown, re-beginning the
// same reason does not restart it, ending one of two reasons keeps
// lockdown active, and ending the last clears it and re-arms.
#[test]
fn sleep_lock_lockdown_requires_both_reasons_cleared() {
    for (first_end, second_end) in [
        (LockdownReason::Sleep, LockdownReason::Locked),
        (LockdownReason::Locked, LockdownReason::Sleep),
    ] {
        let mut a = fresh();
        assert!(a.lockdown_begin(LockdownReason::Sleep));
        assert!(!a.lockdown_begin(LockdownReason::Locked));
        assert!(a.lockdown_active());
        assert!(a.paused());
        assert_eq!(a.paused_by(), "lockdown");
        for s in Source::ALL {
            assert!(
                !a.effective_armed(s),
                "{} disarmed while any lockdown reason active",
                s.name()
            );
        }
        assert!(!a.lockdown_end(first_end));
        assert!(a.lockdown_active());
        assert!(a.paused());
        assert!(a.lockdown_end(second_end));
        assert!(!a.lockdown_active());
        assert!(!a.paused());
        assert_eq!(a.paused_by(), "");
        for s in Source::ALL {
            assert!(
                a.effective_armed(s),
                "{} re-armed after both reasons cleared",
                s.name()
            );
        }
    }
}

// Wake must not clear a lock reason: sleep(begin) then lock(begin),
// sleep(end) leaves lockdown active due to the lock reason; only
// lock(end) fully clears.
#[test]
fn wake_does_not_clear_lock_reason() {
    let mut a = fresh();
    assert!(a.lockdown_begin(LockdownReason::Sleep));
    assert!(!a.lockdown_begin(LockdownReason::Locked));
    assert!(a.lockdown_active());
    assert!(!a.effective_armed(Source::Media));
    // Wake (sleep end) must not clear the lock reason.
    assert!(!a.lockdown_end(LockdownReason::Sleep));
    assert!(a.lockdown_active());
    assert!(a.paused());
    assert!(!a.effective_armed(Source::Media));
    // Unlock fully clears.
    assert!(a.lockdown_end(LockdownReason::Locked));
    assert!(!a.lockdown_active());
    assert!(!a.paused());
    assert!(a.effective_armed(Source::Media));
}

// Unlock re-arms unless the user explicitly paused: user pause wins over
// automatic re-arm, and per-source disarm survives both transitions.
#[test]
fn unlock_rearm_respects_explicit_user_pause_and_per_source_survives() {
    let mut a = fresh();
    // Lock without user pause: unlock re-arms.
    assert!(a.lockdown_begin(LockdownReason::Locked));
    assert!(!a.effective_armed(Source::Sleep));
    assert!(a.lockdown_end(LockdownReason::Locked));
    assert!(a.effective_armed(Source::Sleep));
    assert!(!a.paused());

    // User pause, then lock/unlock: pause wins over re-arm.
    a.pause(true);
    a.lockdown_begin(LockdownReason::Locked);
    a.lockdown_end(LockdownReason::Locked);
    assert!(
        !a.effective_armed(Source::Sleep),
        "user pause must win over unlock re-arm"
    );
    assert!(a.paused());
    assert_eq!(a.paused_by(), "user");

    // Per-source disarm survives lockdown cycle and pause cycle.
    a.set_source(Source::Power, false);
    assert!(!a.effective_armed(Source::Power));
    a.pause(false);
    assert!(
        !a.effective_armed(Source::Power),
        "per-source disarm survives resume"
    );
    a.lockdown_begin(LockdownReason::Locked);
    a.lockdown_end(LockdownReason::Locked);
    assert!(
        !a.effective_armed(Source::Power),
        "per-source disarm survives lockdown cycle"
    );
    assert!(a.effective_armed(Source::Media));
}

// Battery/power source toggles independently under exhaustive disarm and
// re-arm; pause/lockdown remain separate from per-source armed flags.
#[test]
fn every_source_toggles_independently_including_power() {
    let mut a = fresh();
    for target in Source::ALL {
        assert!(
            a.set_source(target, false),
            "{} initial disarm reports change",
            target.name()
        );
        for s in Source::ALL {
            let expected = a.sources_json()[s.name()] == serde_json::json!(true);
            assert_eq!(
                a.effective_armed(s),
                expected,
                "{} effective after disarming {}",
                s.name(),
                target.name()
            );
        }
        assert!(!a.effective_armed(target));
    }
    assert!(!a.paused());
    assert_eq!(a.paused_by(), "");
    assert!(!a.lockdown_active());
    for s in Source::ALL {
        assert!(a.set_source(s, true), "{} re-arm reports change", s.name());
        assert!(a.effective_armed(s));
    }
    for s in Source::ALL {
        assert!(a.effective_armed(s));
    }
}
