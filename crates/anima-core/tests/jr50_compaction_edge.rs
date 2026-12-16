//! Deterministic edge-case tests for the public compaction API exposed by
//! `crates/anima-core/src/compaction.rs`.
//!
//! The only public, integration-test-reachable item in that module is
//! `WINNOW_TARGET_BUDGET_RATIO` (`0.75`). `estimate_tokens` is `pub(crate)`
//! and `is_cjk` is private, so this test file exercises the exact public API:
//! the post-compaction target budget ceiling ratio.

use anima_core::compaction::WINNOW_TARGET_BUDGET_RATIO;

#[test]
fn winnow_target_budget_ratio_is_exactly_three_quarters() {
    // Mirrors WINNOW_TARGET_BUDGET_RATIO in the TS store: 75% of the budget.
    assert_eq!(WINNOW_TARGET_BUDGET_RATIO, 0.75);
}

#[test]
fn winnow_target_budget_ratio_is_a_valid_fraction() {
    // A target ceiling must be strictly between zero and one so it both
    // reduces the budget and leaves headroom for later turns.
    let ratio = std::hint::black_box(WINNOW_TARGET_BUDGET_RATIO);
    assert!(ratio > 0.0 && ratio < 1.0);
}

#[test]
fn winnow_target_from_budget_keeps_seventy_five_percent() {
    // 0.75 is exactly representable in f64, so round budgets truncate cleanly.
    let budget: usize = 100;
    let target = (budget as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize;
    assert_eq!(target, 75);

    let budget: usize = 200;
    let target = (budget as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize;
    assert_eq!(target, 150);
}

#[test]
fn winnow_target_leaves_twenty_five_percent_headroom() {
    // For budgets divisible by four, target == 3/4 and headroom == 1/4.
    for budget in [4usize, 40, 400, 4000] {
        let target = (budget as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize;
        let headroom = budget - target;
        assert_eq!(target, budget * 3 / 4, "target for budget {budget}");
        assert_eq!(headroom, budget / 4, "headroom for budget {budget}");
    }
}

#[test]
fn zero_budget_compact_target_is_zero_without_panic() {
    // Zero budget must not panic or loop; target ceiling collapses to zero.
    let budget: usize = 0;
    let target = (budget as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize;
    assert_eq!(target, 0);
}

#[test]
fn tiny_budget_compact_target_truncates_gracefully_without_panic() {
    // A tiny budget times 0.75 truncates toward zero; no division, no loop.
    for budget in [1usize, 2, 3] {
        let target = (budget as f64 * WINNOW_TARGET_BUDGET_RATIO) as usize;
        assert!(target <= budget, "target {target} > budget {budget}");
        assert!(target < budget, "tiny budget {budget} should shrink, not stay equal");
    }
}
