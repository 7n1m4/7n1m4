// SPDX-License-Identifier: MIT
//! Deterministic integration tests for wake/suspend facts (pure logic, no bus).
//!
//! Exercises sleep/wake transitions, failure-window reset rules, unit-failure
//! dedup/cap behavior, duration edge cases, and initial/default facts.

#[path = "../src/wake_facts.rs"]
mod wake_facts;

#[test]
fn wake_facts_initial_and_default_facts_are_zeroed_and_equal() {
    let a = wake_facts::WakeFacts::new();
    let b = wake_facts::WakeFacts::default();
    assert_eq!(a, b);
    assert_eq!(a.last_suspend_ms, 0);
    assert_eq!(a.last_wake_ms, 0);
    assert_eq!(a.units_failed_since_wake, 0);
    assert!(a.recent_failed_units.is_empty());
    // Clone is independent storage.
    let mut c = a.clone();
    c.on_unit_failure("x.service".to_string());
    assert_eq!(c.units_failed_since_wake, 1);
    assert_eq!(a.units_failed_since_wake, 0);
}

#[test]
fn wake_facts_wake_resets_while_suspend_does_not() {
    let mut f = wake_facts::WakeFacts::new();
    f.on_wake(1_000);
    f.on_unit_failure("alpha.service".to_string());
    f.on_unit_failure("beta.service".to_string());
    assert_eq!(f.units_failed_since_wake, 2);

    // Suspend is recorded but is not a reset point.
    f.on_suspend(5_000);
    assert_eq!(f.last_suspend_ms, 5_000);
    assert_eq!(f.units_failed_since_wake, 2);
    assert_eq!(
        f.recent_failed_units,
        vec!["beta.service".to_string(), "alpha.service".to_string()]
    );

    // Wake resets the window and stamps its own instant.
    f.on_wake(9_000);
    assert_eq!(f.last_wake_ms, 9_000);
    assert_eq!(f.units_failed_since_wake, 0);
    assert!(f.recent_failed_units.is_empty());

    // Window accumulates afresh after the wake.
    f.on_unit_failure("gamma.service".to_string());
    assert_eq!(f.units_failed_since_wake, 1);
    assert_eq!(f.recent_failed_units, vec!["gamma.service".to_string()]);
}

#[test]
fn wake_facts_repeated_suspends_overwrite_without_resetting_failures() {
    let mut f = wake_facts::WakeFacts::new();
    f.on_unit_failure("keep.service".to_string());
    f.on_suspend(1_000);
    f.on_suspend(2_000);
    f.on_suspend(3_500);
    assert_eq!(f.last_suspend_ms, 3_500);
    assert_eq!(f.last_wake_ms, 0);
    assert_eq!(f.units_failed_since_wake, 1);
    assert_eq!(f.recent_failed_units, vec!["keep.service".to_string()]);

    // Repeated wakes: last wins, failure window cleared each time.
    f.on_wake(4_000);
    f.on_unit_failure("after.service".to_string());
    f.on_wake(9_999);
    assert_eq!(f.last_wake_ms, 9_999);
    assert_eq!(f.last_suspend_ms, 3_500);
    assert_eq!(f.units_failed_since_wake, 0);
    assert!(f.recent_failed_units.is_empty());
}

#[test]
fn wake_facts_unit_failure_consecutive_dedup_and_cap_of_three() {
    let mut f = wake_facts::WakeFacts::new();
    for _ in 0..5 {
        f.on_unit_failure("flaky.service".to_string());
    }
    // Counter always counts raw failures; list dedups consecutively.
    assert_eq!(f.units_failed_since_wake, 5);
    assert_eq!(f.recent_failed_units, vec!["flaky.service".to_string()]);

    // Newest first, cap 3.
    for name in ["a.service", "b.service", "c.service", "d.service"] {
        f.on_unit_failure(name.to_string());
    }
    assert_eq!(
        f.recent_failed_units,
        vec![
            "d.service".to_string(),
            "c.service".to_string(),
            "b.service".to_string()
        ]
    );
    assert_eq!(f.units_failed_since_wake, 9);
}

#[test]
fn wake_facts_non_consecutive_duplicates_are_kept() {
    let mut f = wake_facts::WakeFacts::new();
    for name in ["a.service", "a.service", "b.service", "a.service"] {
        f.on_unit_failure(name.to_string());
    }
    assert_eq!(
        f.recent_failed_units,
        vec![
            "a.service".to_string(),
            "b.service".to_string(),
            "a.service".to_string()
        ]
    );
    assert_eq!(f.units_failed_since_wake, 4);
}

#[test]
fn wake_facts_same_instant_suspend_and_wake_zero_duration() {
    let mut f = wake_facts::WakeFacts::new();
    f.on_suspend(5_000);
    f.on_wake(5_000);
    assert_eq!(f.last_suspend_ms, 5_000);
    assert_eq!(f.last_wake_ms, 5_000);
    assert_eq!(f.last_wake_ms, f.last_suspend_ms);

    // Timestamps are stored verbatim; callers handle ordering. No clamping
    // occurs inside this module — u64 cannot be negative, and a wake before a
    // suspend is simply recorded as observed.
    let mut g = wake_facts::WakeFacts::new();
    g.on_wake(100);
    g.on_suspend(200);
    assert_eq!(g.last_wake_ms, 100);
    assert_eq!(g.last_suspend_ms, 200);
}
