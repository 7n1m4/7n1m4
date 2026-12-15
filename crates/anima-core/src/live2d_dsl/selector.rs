// SPDX-License-Identifier: GPL-3.0-or-later

//! Entry selection: the eligibility pipeline and weighted-random pick.
//!
//! Port of `packages/live2d-runtime/src/dsl/selector.ts` (112L; wave49
//! spec `/tmp/wave49-live2d-spec.md` §3). Pipeline:
//!
//! ```text
//! candidate entries
//!   → Type-1 guard filter (never commits mutations)
//!   → Intimacy Min/Max gate
//!   → TimeLimit month-quarter gate
//!   → weighted-random pick by `Weight`
//! ```
//!
//! Mutations for the *chosen* entry are applied by the interpreter
//! after selection, never during filtering (`selector.ts:5-6,11-12`).
//!
//! Caller-provided seams (core has no `Math.random` or wall clock):
//! - Time: [`SelectionContext::now_ms`] is the host clock reading in
//!   epoch milliseconds; `None` disables the `TimeLimit` gate
//!   (fail-open, `selector.ts:56-57`). Month derivation is UTC
//!   civil-from-days ([`month_from_epoch_ms`]); TS uses local `Date`
//!   (`selector.ts:61`; spec §10) — mid-month readings agree either
//!   way, and the tests use mid-month midday UTC instants.
//! - Randomness: [`weighted_pick`] / [`select_entry`] take an explicit
//!   `random: &dyn Fn() -> f64` returning `[0, 1)` (the VM supplies its
//!   RNG); TS falls back to `Math.random` when `ctx.random` is
//!   undefined (`selector.ts:29-30,88,110-111`).
//!
//! Types ([`super::types`]) and the heap ([`super::var_store`]) are
//! owned by sibling lanes; this module only reads them.

use super::types::DslEntry;
use super::var_store::ReactiveVarStore;

/// Context for entry eligibility: heap, intimacy score, and the
/// optional epoch-ms clock reading (`None` disables the `TimeLimit`
/// gate).
///
/// Mirrors TS `SelectionContext` (`selector.ts:23-31`) minus the
/// optional `random` field — callers pass the RNG explicitly to
/// [`select_entry`] / [`weighted_pick`].
pub struct SelectionContext<'a> {
    /// The `VarFloats` heap guards evaluate against. Guards *touch*
    /// their variables on read (TS `evaluateCondition`), but filtering
    /// never commits mutations.
    pub vars: &'a mut ReactiveVarStore,
    /// Persistent intimacy score.
    pub intimacy: f64,
    /// Epoch milliseconds, when the host provides a clock.
    pub now_ms: Option<i64>,
}

/// True if every Type-1 guard clause passes. Type-2 mutations are
/// ignored during filtering (`selector.ts:33-37`); an absent/empty
/// clause list passes.
fn passes_guards(entry: &DslEntry, vars: &mut ReactiveVarStore) -> bool {
    entry
        .var_floats
        .iter()
        .filter(|v| v.ty == 1)
        .all(|guard| vars.evaluate_condition(guard))
}

/// Intimacy Min/Max gate (`selector.ts:39-50`): no bounds → pass;
/// `Min` present & score < Min → reject; `Max` present & score >
/// Max → reject. `{}` and `{Bonus}`-only bounds carry no gate and
/// always pass (gift/dislike stubs).
fn passes_intimacy(entry: &DslEntry, intimacy: f64) -> bool {
    let Some(bounds) = &entry.intimacy else {
        return true;
    };
    if let Some(min) = bounds.min {
        if intimacy < min {
            return false;
        }
    }
    if let Some(max) = bounds.max {
        if intimacy > max {
            return false;
        }
    }
    true
}

/// Month (1-12) of an epoch-ms timestamp, via the civil-from-days
/// algorithm (UTC). TS source: `new Date(clock.now()).getMonth() + 1`
/// in local time (`selector.ts:61`); see module docs.
pub fn month_from_epoch_ms(epoch_ms: i64) -> i64 {
    let days = epoch_ms.div_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    if mp < 10 {
        mp + 3
    } else {
        mp - 9
    }
}

/// TimeLimit month-quarter gate (`selector.ts:52-67`): no
/// `TimeLimit`/`Month` → pass; no clock reading → pass (fail-open).
/// Otherwise the entry is active for its quarter `[Month, Month+2]`,
/// wrapping the year boundary. `Sustain` never gates.
fn passes_time_limit(entry: &DslEntry, now_ms: Option<i64>) -> bool {
    let Some(season_start) = entry.time_limit.and_then(|tl| tl.month) else {
        return true;
    };
    let Some(now) = now_ms else {
        return true;
    };
    let month = month_from_epoch_ms(now);
    let season_end = (season_start + 1).rem_euclid(12) + 1;
    if season_start <= season_end {
        month >= season_start && month <= season_end
    } else {
        month >= season_start || month <= season_end
    }
}

/// Filter entries to those currently eligible (guards + intimacy +
/// time-of-day), preserving order (`selector.ts:73-79`). Filtering
/// never commits mutations.
pub fn filter_eligible_entries<'a>(
    entries: &'a [DslEntry],
    ctx: &mut SelectionContext<'a>,
) -> Vec<&'a DslEntry> {
    entries
        .iter()
        .filter(|entry| {
            passes_guards(entry, ctx.vars)
                && passes_intimacy(entry, ctx.intimacy)
                && passes_time_limit(entry, ctx.now_ms)
        })
        .collect()
}

/// Weighted-random pick among already-eligible entries
/// (`selector.ts:88-107`):
/// - empty pool → `None`;
/// - entries with `Weight > 0` form the lottery pool; unweighted
///   entries are excluded whenever any weighted entry exists;
/// - no positive weights anywhere → uniform pick over all eligible
///   entries, index clamped to the last;
/// - otherwise `roll = random() * total`, subtract each weight in
///   order, first `roll < 0` wins; float-tail → last weighted entry.
///
/// `random` must return values in `[0, 1)`.
pub fn weighted_pick<'a>(
    eligible: &[&'a DslEntry],
    random: &dyn Fn() -> f64,
) -> Option<&'a DslEntry> {
    if eligible.is_empty() {
        return None;
    }
    let weighted: Vec<&DslEntry> = eligible
        .iter()
        .copied()
        .filter(|e| matches!(e.weight, Some(w) if w > 0.0))
        .collect();
    if weighted.is_empty() {
        let idx = ((random() * eligible.len() as f64).floor() as usize).min(eligible.len() - 1);
        return Some(eligible[idx]);
    }
    let total: f64 = weighted.iter().map(|e| e.weight.unwrap_or(0.0)).sum();
    let mut roll = random() * total;
    for entry in &weighted {
        roll -= entry.weight.unwrap_or(0.0);
        if roll < 0.0 {
            return Some(entry);
        }
    }
    weighted.last().copied()
}

/// Select one entry: eligibility filter, then weighted pick
/// (`selector.ts:110-112`). `random` supplies the `[0, 1)` roll
/// (TS: `ctx.random ?? Math.random`).
pub fn select_entry<'a>(
    entries: &'a [DslEntry],
    ctx: &mut SelectionContext<'a>,
    random: &dyn Fn() -> f64,
) -> Option<&'a DslEntry> {
    let eligible = filter_eligible_entries(entries, ctx);
    weighted_pick(&eligible, random)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;

    use super::super::types::{IntimacyBounds, TimeLimitBounds, VarFloat};
    use super::super::var_store::ReactiveVarStore;
    use super::*;

    fn heap() -> ReactiveVarStore {
        ReactiveVarStore::new(Arc::new(|| 0.0))
    }

    /// Flandre Tapbody ladder — `selector.test.ts:12-19`.
    fn tapbody_ladder() -> Vec<DslEntry> {
        vec![
            DslEntry {
                command: Some("start_mtn B40".to_string()),
                intimacy: Some(IntimacyBounds {
                    bonus: Some(1.0),
                    ..Default::default()
                }),
                weight: Some(1.0),
                ..Default::default()
            },
            DslEntry {
                command: Some("start_mtn B20".to_string()),
                intimacy: Some(IntimacyBounds {
                    min: Some(40.0),
                    bonus: Some(1.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
            DslEntry {
                command: Some("start_mtn B50".to_string()),
                intimacy: Some(IntimacyBounds {
                    min: Some(60.0),
                    bonus: Some(1.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
            DslEntry {
                command: Some("start_mtn B40".to_string()),
                intimacy: Some(IntimacyBounds {
                    min: Some(80.0),
                    bonus: Some(1.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
            DslEntry {
                command: Some("start_mtn B50".to_string()),
                intimacy: Some(IntimacyBounds {
                    min: Some(100.0),
                    bonus: Some(1.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
            DslEntry {
                text: Some("好感度大于20解锁".to_string()),
                intimacy: Some(IntimacyBounds {
                    max: Some(19.0),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn selector_intimacy_ladder() {
        // selector.test.ts:21-29
        let ladder = tapbody_ladder();
        let mut vars = heap();
        let eligible = filter_eligible_entries(
            &ladder,
            &mut SelectionContext {
                vars: &mut vars,
                intimacy: 0.0,
                now_ms: None,
            },
        );
        assert_eq!(eligible.len(), 2);
        assert!(!eligible
            .iter()
            .any(|e| e.intimacy.and_then(|b| b.min) == Some(40.0)));

        let at40 = filter_eligible_entries(
            &ladder,
            &mut SelectionContext {
                vars: &mut vars,
                intimacy: 40.0,
                now_ms: None,
            },
        );
        assert!(at40
            .iter()
            .any(|e| e.intimacy.and_then(|b| b.min) == Some(40.0)));
        assert!(!at40
            .iter()
            .any(|e| e.intimacy.and_then(|b| b.min) == Some(100.0)));
    }

    #[test]
    fn overlapping_tiers_at_intimacy_boundary() {
        // Two overlapping tiers: base [0, 10], threshold tier [5, 10].
        // Below 5 only the base tier is eligible; at exactly 5 (the
        // inclusive Min boundary) both tiers become eligible and the
        // weighted pick is deterministic for a fixed roll.
        let entries = vec![
            DslEntry {
                command: Some("low".to_string()),
                intimacy: Some(IntimacyBounds {
                    min: Some(0.0),
                    max: Some(10.0),
                    ..Default::default()
                }),
                weight: Some(1.0),
                ..Default::default()
            },
            DslEntry {
                command: Some("high".to_string()),
                intimacy: Some(IntimacyBounds {
                    min: Some(5.0),
                    max: Some(10.0),
                    ..Default::default()
                }),
                weight: Some(1.0),
                ..Default::default()
            },
        ];
        for (intimacy, expected) in [(4.999, &["low"][..]), (5.0, &["low", "high"][..])] {
            let mut filter_vars = heap();
            let eligible = filter_eligible_entries(
                &entries,
                &mut SelectionContext {
                    vars: &mut filter_vars,
                    intimacy,
                    now_ms: None,
                },
            );
            let commands = eligible.iter().map(|entry| entry.command.as_deref());
            assert!(
                commands.eq(expected.iter().copied().map(Some)),
                "unexpected eligible commands at intimacy {intimacy}"
            );

            for (roll, expected_pick) in [(0.0, expected[0]), (0.999, *expected.last().unwrap())] {
                let mut pick_vars = heap();
                let picked = select_entry(
                    &entries,
                    &mut SelectionContext {
                        vars: &mut pick_vars,
                        intimacy,
                        now_ms: None,
                    },
                    &|| roll,
                )
                .and_then(|entry| entry.command.as_deref());
                assert_eq!(
                    picked,
                    Some(expected_pick),
                    "intimacy {intimacy}, roll {roll}"
                );
            }
        }
    }

    #[test]
    fn selector_reward_only_and_empty_bounds_eligible() {
        // selector.test.ts:31-34 — {Bonus}-only is always eligible.
        let mut vars = heap();
        let reward_only = vec![DslEntry {
            intimacy: Some(IntimacyBounds {
                bonus: Some(1.0),
                ..Default::default()
            }),
            ..Default::default()
        }];
        assert_eq!(
            filter_eligible_entries(
                &reward_only,
                &mut SelectionContext {
                    vars: &mut vars,
                    intimacy: 0.0,
                    now_ms: None,
                },
            )
            .len(),
            1
        );

        // selector.test.ts:36-39 — empty {} stub is eligible.
        let stub = vec![DslEntry {
            intimacy: Some(IntimacyBounds::default()),
            next_mtn: Some("礼物:礼物-讨厌".to_string()),
            ..Default::default()
        }];
        assert_eq!(
            filter_eligible_entries(
                &stub,
                &mut SelectionContext {
                    vars: &mut vars,
                    intimacy: 5000.0,
                    now_ms: None,
                },
            )
            .len(),
            1
        );
    }

    #[test]
    fn selector_intimacy_vi_tiers() {
        // selector.test.ts:41-55
        let ladder = vec![
            DslEntry {
                intimacy: Some(IntimacyBounds {
                    min: Some(0.0),
                    max: Some(99.0),
                    ..Default::default()
                }),
                var_floats: vec![VarFloat::mutation("IntimacyVI", "assign 1")],
                ..Default::default()
            },
            DslEntry {
                intimacy: Some(IntimacyBounds {
                    min: Some(100.0),
                    max: Some(219.0),
                    ..Default::default()
                }),
                var_floats: vec![VarFloat::mutation("IntimacyVI", "assign 2")],
                ..Default::default()
            },
            DslEntry {
                intimacy: Some(IntimacyBounds {
                    min: Some(6350.0),
                    max: Some(6969.0),
                    ..Default::default()
                }),
                var_floats: vec![VarFloat::mutation("IntimacyVI", "assign 21")],
                ..Default::default()
            },
            DslEntry {
                intimacy: Some(IntimacyBounds {
                    min: Some(73850.0),
                    ..Default::default()
                }),
                var_floats: vec![VarFloat::mutation("IntimacyVI", "assign 50")],
                ..Default::default()
            },
        ];
        let mut vars = heap();
        let pick_code = |intimacy: f64, vars: &mut ReactiveVarStore| {
            let zero = || 0.0;
            select_entry(
                &ladder,
                &mut SelectionContext {
                    vars,
                    intimacy,
                    now_ms: None,
                },
                &zero,
            )
            .map(|e| e.var_floats[0].code.clone())
        };
        assert_eq!(pick_code(0.0, &mut vars).as_deref(), Some("assign 1"));
        assert_eq!(pick_code(150.0, &mut vars).as_deref(), Some("assign 2"));
        assert_eq!(pick_code(6500.0, &mut vars).as_deref(), Some("assign 21"));
        assert_eq!(
            pick_code(100_000.0, &mut vars).as_deref(),
            Some("assign 50")
        );
        assert!(filter_eligible_entries(
            &ladder,
            &mut SelectionContext {
                vars: &mut vars,
                intimacy: 500.0,
                now_ms: None,
            },
        )
        .is_empty());
    }

    #[test]
    fn selector_guard_excludes_entry() {
        // selector.test.ts:59-65
        let mut vars = heap();
        vars.set("DateFlag", 2.0);
        let entries = vec![DslEntry {
            var_floats: vec![VarFloat::condition("DateFlag", "greater_equal 4")],
            weight: Some(6.0),
            ..Default::default()
        }];
        assert!(filter_eligible_entries(
            &entries,
            &mut SelectionContext {
                vars: &mut vars,
                intimacy: 0.0,
                now_ms: None,
            },
        )
        .is_empty());
    }

    #[test]
    fn select_entry_weighted_survivor_after_guards_fail() {
        // All but one weighted entry fail their Type-1 guards, so the
        // sole survivor is picked regardless of the roll — the guard
        // filter runs before the weighted pick in `select_entry`.
        let mut vars = heap();
        vars.set("DateFlag", 2.0);
        let entries = vec![
            DslEntry {
                command: Some("excluded".to_string()),
                var_floats: vec![VarFloat::condition("DateFlag", "greater_equal 4")],
                weight: Some(100.0),
                ..Default::default()
            },
            DslEntry {
                command: Some("survivor".to_string()),
                weight: Some(1.0),
                ..Default::default()
            },
        ];
        for roll in [0.0, 0.999] {
            let picked = select_entry(
                &entries,
                &mut SelectionContext {
                    vars: &mut vars,
                    intimacy: 0.0,
                    now_ms: None,
                },
                &|| roll,
            )
            .and_then(|entry| entry.command.as_deref());
            assert_eq!(picked, Some("survivor"), "roll {roll}");
        }
    }

    #[test]
    fn selector_time_limit_quarter_wrap() {
        // selector.test.ts:68-79. Epoch ms for 2026-04-14T12:00Z and
        // 2026-01-10T12:00Z (TS uses local midday dates; UTC here, spec §10).
        const APR_14_2026: i64 = 1_776_168_000_000;
        const JAN_10_2026: i64 = 1_768_046_400_000;
        assert_eq!(month_from_epoch_ms(APR_14_2026), 4);
        assert_eq!(month_from_epoch_ms(JAN_10_2026), 1);

        let spring = DslEntry {
            time_limit: Some(TimeLimitBounds {
                month: Some(3),
                sustain: Some(92160.0),
            }),
            ..Default::default()
        };
        let winter = DslEntry {
            time_limit: Some(TimeLimitBounds {
                month: Some(12),
                sustain: Some(92160.0),
            }),
            ..Default::default()
        };
        let entries = vec![spring.clone(), winter.clone()];
        let mut vars = heap();

        let eligible = filter_eligible_entries(
            &entries,
            &mut SelectionContext {
                vars: &mut vars,
                intimacy: 0.0,
                now_ms: Some(APR_14_2026),
            },
        );
        assert_eq!(eligible, vec![&spring]);

        let eligible = filter_eligible_entries(
            &entries,
            &mut SelectionContext {
                vars: &mut vars,
                intimacy: 0.0,
                now_ms: Some(JAN_10_2026),
            },
        );
        assert_eq!(eligible, vec![&winter]);
    }

    /// Deterministic SplitMix64 RNG for the proportion asserts (TS uses
    /// `Math.random`; bounds identical, seed fixed so the gate cannot flake).
    fn splitmix64_rng(seed: u64) -> impl Fn() -> f64 {
        let state = std::cell::Cell::new(seed);
        move || {
            let next = state.get().wrapping_add(0x9E37_79B9_7F4A_7C15);
            state.set(next);
            let mut z = next;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            ((z >> 11) as f64) / 9_007_199_254_740_992.0
        }
    }

    #[test]
    fn weighted_pick_proportional_and_fallbacks() {
        // selector.test.ts:83-87 — weighted pool 4:6:8.
        let weighted = [
            DslEntry {
                weight: Some(4.0),
                command: Some("A".to_string()),
                ..Default::default()
            },
            DslEntry {
                weight: Some(6.0),
                command: Some("B".to_string()),
                ..Default::default()
            },
            DslEntry {
                weight: Some(8.0),
                command: Some("C".to_string()),
                ..Default::default()
            },
        ];
        let refs: Vec<&DslEntry> = weighted.iter().collect();

        // selector.test.ts:89-100 — proportions over 6000 rolls.
        let rng = splitmix64_rng(0x1234_5678);
        let (mut a, mut c) = (0u32, 0u32);
        for _ in 0..6000 {
            match weighted_pick(&refs, &rng).and_then(|e| e.command.as_deref()) {
                Some("A") => a += 1,
                Some("C") => c += 1,
                _ => {}
            }
        }
        let pa = f64::from(a) / 6000.0;
        let pc = f64::from(c) / 6000.0;
        assert!((0.14..0.31).contains(&pa), "A share {pa}");
        assert!((0.36..0.53).contains(&pc), "C share {pc}");

        // selector.test.ts:102-108 — uniform fallback covers all 3.
        let plain = [
            DslEntry {
                command: Some("a".to_string()),
                ..Default::default()
            },
            DslEntry {
                command: Some("b".to_string()),
                ..Default::default()
            },
            DslEntry {
                command: Some("c".to_string()),
                ..Default::default()
            },
        ];
        let plain_refs: Vec<&DslEntry> = plain.iter().collect();
        let rng = splitmix64_rng(0x1234_5678);
        let mut seen = HashSet::new();
        for _ in 0..200 {
            seen.insert(
                weighted_pick(&plain_refs, &rng)
                    .and_then(|e| e.command.clone())
                    .unwrap(),
            );
        }
        assert_eq!(seen.len(), 3);

        // selector.test.ts:110-112 — empty pool.
        let empty: Vec<&DslEntry> = Vec::new();
        assert!(weighted_pick(&empty, &rng).is_none());

        // selector.test.ts:114-118 — solo entry regardless of roll.
        let solo = [DslEntry {
            weight: Some(999.0),
            command: Some("only".to_string()),
            ..Default::default()
        }];
        let solo_refs: Vec<&DslEntry> = solo.iter().collect();
        let zero = || 0.0;
        let near_one = || 0.9999;
        assert_eq!(
            weighted_pick(&solo_refs, &zero).and_then(|e| e.command.as_deref()),
            Some("only")
        );
        assert_eq!(
            weighted_pick(&solo_refs, &near_one).and_then(|e| e.command.as_deref()),
            Some("only")
        );
    }
}
