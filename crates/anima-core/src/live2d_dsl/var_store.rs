// SPDX-License-Identifier: GPL-3.0-or-later

//! `VarFloats` reactive heap, ported from
//! `packages/live2d-runtime/src/dsl/var-store.ts` (wave49 spec
//! `/tmp/wave49-live2d-spec.md` §2; behavior pins in
//! `/tmp/wave49-spec-var.md`).
//!
//! Two clause kinds (types.ts:10-24, imported from [`super::types`]):
//! Type 1 guards are read-only eligibility checks; Type 2 mutations write
//! the heap. An entry's clauses apply atomically: every guard must pass
//! before any mutation executes (var-store.ts:8-9,140-155).
//!
//! Randomness seam: the store holds an `Arc<dyn Fn() -> f64>` returning
//! values in `[0, 1)` (spec §10), and the pure cores
//! ([`rand_int_from`], [`ReactiveVarStore::execute_mutation_with_random`],
//! [`ReactiveVarStore::apply_all_with_random`]) take a caller-provided
//! `rand01: f64` for determinism without new crate dependencies.

use std::collections::HashMap;
use std::sync::Arc;

use super::command_parser::parse_float_prefix;
use super::types::VarFloat;

/// Type 2 mutation operators (var-store.ts:17-18).
pub const MUTATION_OPS: [&str; 4] = ["assign", "add", "subtract", "init"];

/// Inclusive-integer roll in `[min, max]` from one `[0, 1)` sample,
/// per manifest `"assign rand(20,25)"` semantics (var-store.ts:59-64):
/// `lo = ceil(min(min, max))`, `hi = floor(max(min, max))` (reversed
/// bounds swap), then `floor(rand01 * (hi - lo + 1)) + lo`.
pub fn rand_int_from(rand01: f64, min: f64, max: f64) -> f64 {
    let lo = min.min(max).ceil();
    let hi = max.max(min).floor();
    (rand01 * (hi - lo + 1.0)).floor() + lo
}

/// The `VarFloats` state heap: an open-ended name → `f64` map. Absent
/// names read as `0` (manifest convention, var-store.ts:32-35).
pub struct ReactiveVarStore {
    variables: HashMap<String, f64>,
    random: Arc<dyn Fn() -> f64 + Send + Sync>,
}

impl<F> From<F> for ReactiveVarStore
where
    F: Fn() -> f64 + Send + Sync + 'static,
{
    fn from(random: F) -> Self {
        Self::new(Arc::new(random))
    }
}

impl ReactiveVarStore {
    /// Create an empty heap with an injected RNG in `[0, 1)`.
    pub fn new(random: Arc<dyn Fn() -> f64 + Send + Sync>) -> Self {
        Self {
            variables: HashMap::new(),
            random,
        }
    }

    /// Read a variable; absent names read as `0`.
    pub fn get(&self, name: &str) -> f64 {
        self.variables.get(name).copied().unwrap_or(0.0)
    }

    /// Unconditional write (host/debug tooling).
    pub fn set(&mut self, name: &str, value: f64) {
        self.variables.insert(name.to_string(), value);
    }

    /// Ensure a variable exists in the heap at default `0` if untracked
    /// (var-store.ts:43-47). Presence matters: a touched-at-`0` name
    /// blocks a later `init` for that name.
    pub fn touch(&mut self, name: &str) {
        self.variables.entry(name.to_string()).or_insert(0.0);
    }

    /// Snapshot of the whole heap (a copy; var-store.ts:50-52).
    pub fn snapshot(&self) -> HashMap<String, f64> {
        self.variables.clone()
    }

    /// Reset the heap. Not called on costume swap — the heap survives
    /// `change_cos` (caller contract, var-store.ts:54).
    pub fn clear(&mut self) {
        self.variables.clear();
    }

    /// Inclusive-integer roll in `[min, max]` using the stored RNG.
    pub fn rand_int(&self, min: f64, max: f64) -> f64 {
        rand_int_from((self.random)(), min, max)
    }

    /// True if a single Type 1 guard passes (var-store.ts:67-86). The
    /// named variable is touched first. Ops are case-insensitive
    /// (lowercased, var-store.ts:165); the value parses with JS
    /// `parseFloat` prefix semantics. Unknown ops and unparsable values
    /// fail closed (`false`, never a panic).
    pub fn evaluate_condition(&mut self, condition: &VarFloat) -> bool {
        if !condition.name.is_empty() {
            let name = condition.name.clone();
            self.touch(&name);
        }
        let current = self.get(&condition.name);
        let mut parts = condition.code.split_whitespace();
        let (Some(op), Some(value_token)) = (parts.next(), parts.next()) else {
            return false;
        };
        let value = parse_float_prefix(value_token);
        if value.is_nan() {
            return false;
        }
        match op.to_ascii_lowercase().as_str() {
            "equal" => current == value,
            "not_equal" => current != value,
            "greater" => current > value,
            "greater_equal" => current >= value,
            "less" | "lower" => current < value,
            "lower_equal" => current <= value,
            _ => false,
        }
    }

    /// Execute a single Type 2 mutation (`assign`/`add`/`subtract`/`init`)
    /// using the stored RNG for `rand(...)`. Returns `false` for
    /// unrecognized or malformed code (no write, never a panic).
    pub fn execute_mutation(&mut self, mutation: &VarFloat) -> bool {
        let rand01 = (self.random)();
        self.execute_mutation_with_random(mutation, rand01)
    }

    /// Execute a single Type 2 mutation with a caller-provided `[0, 1)`
    /// sample for `assign rand(min,max)` (determinism seam). Ops are
    /// case-sensitive (var-store.ts:90-93): anything outside
    /// [`MUTATION_OPS`] is a no-op `false`. Numeric operands parse with
    /// JS `parseFloat` prefix semantics; `NaN` rejects with no write.
    pub fn execute_mutation_with_random(&mut self, mutation: &VarFloat, rand01: f64) -> bool {
        let name = mutation.name.clone();
        let code = mutation.code.trim();
        let mut parts = code.split_whitespace();
        let Some(op) = parts.next() else {
            return false;
        };
        let expr = parts.collect::<Vec<_>>().join(" ");
        let current = self.get(&name);
        match op {
            "assign" => {
                if let Some((min, max)) = parse_rand_expr(&expr) {
                    let value = rand_int_from(rand01, min, max);
                    self.variables.insert(name, value);
                    return true;
                }
                let value = parse_float_prefix(&expr);
                if value.is_nan() {
                    return false;
                }
                self.variables.insert(name, value);
                true
            }
            "add" => {
                let delta = parse_float_prefix(&expr);
                if delta.is_nan() {
                    return false;
                }
                self.variables.insert(name, current + delta);
                true
            }
            "subtract" => {
                let delta = parse_float_prefix(&expr);
                if delta.is_nan() {
                    return false;
                }
                self.variables.insert(name, current - delta);
                true
            }
            "init" => {
                // Assign-if-absent: existing values are preserved, and
                // the result is `true` whenever the value parsed, even
                // when the write was skipped (var-store.ts:122-129).
                let value = parse_float_prefix(&expr);
                if value.is_nan() {
                    return false;
                }
                self.variables.entry(name).or_insert(value);
                true
            }
            _ => false,
        }
    }

    /// Apply an entry's clauses atomically using the stored RNG: every
    /// Type 1 guard must pass before any Type 2 mutation executes.
    /// Returns `true` when all guards passed (mutations applied);
    /// `false` on the first failing guard (zero mutations applied).
    /// Clauses of any other `Type` are ignored; an empty list passes
    /// vacuously (var-store.ts:140-155).
    pub fn apply_all(&mut self, var_floats: &[VarFloat]) -> bool {
        // Guard names are touched even when a later guard fails,
        // mirroring the TS sequential evaluation.
        for guard in var_floats.iter().filter(|v| v.ty == 1) {
            if !self.evaluate_condition(guard) {
                return false;
            }
        }
        for mutation in var_floats.iter().filter(|v| v.ty == 2) {
            self.execute_mutation(mutation);
        }
        true
    }

    /// Atomic [`apply_all`](Self::apply_all) with a caller-provided
    /// `[0, 1)` sample reused for every `rand(...)` mutation in the
    /// list (determinism seam for tests/hosts).
    pub fn apply_all_with_random(&mut self, var_floats: &[VarFloat], rand01: f64) -> bool {
        for guard in var_floats.iter().filter(|v| v.ty == 1) {
            if !self.evaluate_condition(guard) {
                return false;
            }
        }
        for mutation in var_floats.iter().filter(|v| v.ty == 2) {
            self.execute_mutation_with_random(mutation, rand01);
        }
        true
    }
}

/// Anchored `rand(<num>,<num>)` parse (var-store.ts:97): full-string,
/// case-insensitive keyword, bounds are `-?\d+(\.\d+)?` only (no
/// exponent form, no trailing junk).
fn parse_rand_expr(expr: &str) -> Option<(f64, f64)> {
    let head = expr.get(..5)?;
    if !head.eq_ignore_ascii_case("rand(") {
        return None;
    }
    let inner = expr[5..].strip_suffix(')')?;
    let mut parts = inner.split(',');
    let lo = parse_manifest_number(parts.next()?)?;
    let hi = parse_manifest_number(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((lo, hi))
}

/// Parse one manifest number token (`-?\d+(\.\d+)?`, surrounding
/// whitespace ignored per the TS `\s*` in the rand pattern).
fn parse_manifest_number(token: &str) -> Option<f64> {
    let token = token.trim();
    let body = token.strip_prefix('-').unwrap_or(token);
    let (int_part, frac_part) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    if int_part.is_empty() || !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Some(frac) = frac_part {
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    token.parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vf1(name: &str, code: &str) -> VarFloat {
        VarFloat::condition(name, code)
    }

    fn vf2(name: &str, code: &str) -> VarFloat {
        VarFloat::mutation(name, code)
    }

    // TS pin: packages/live2d-runtime/test/var-store.test.ts:8-32 —
    // operator table rows, driven by L30:
    // `expect(store.evaluateCondition({ Name: 'x', Type: 1, Code: \`${op} ${target}\` })).toBe(expected)`
    #[test]
    fn condition_ops_table() {
        let cases: [(&str, f64, f64, bool); 14] = [
            ("equal", 5.0, 5.0, true),          // test L10
            ("equal", 5.0, 4.0, false),         // test L11
            ("not_equal", 5.0, 4.0, true),      // test L12
            ("not_equal", 5.0, 5.0, false),     // test L13
            ("greater", 6.0, 5.0, true),        // test L14
            ("greater", 5.0, 5.0, false),       // test L15 (strictness)
            ("greater_equal", 5.0, 5.0, true),  // test L16
            ("greater_equal", 4.0, 5.0, false), // test L17
            ("less", 4.0, 5.0, true),           // test L18
            ("less", 5.0, 5.0, false),          // test L19
            ("lower", 4.0, 5.0, true),          // test L20
            ("lower", 5.0, 5.0, false),         // test L21
            ("lower_equal", 0.0, 0.0, true),    // test L22
            ("lower_equal", 1.0, 0.0, false),   // test L23
        ];
        for (op, current, target, expected) in cases {
            let mut store = ReactiveVarStore::from(|| 0.0);
            store.set("x", current);
            assert_eq!(
                store.evaluate_condition(&vf1("x", &format!("{op} {target}"))),
                expected,
                "{op}: {current} vs {target}"
            );
        }
        // Code-derived (var-store.ts:165 lowercases the op; unpinned):
        // condition ops are case-insensitive.
        let mut store = ReactiveVarStore::from(|| 0.0);
        store.set("x", 5.0);
        assert!(store.evaluate_condition(&vf1("x", "EQUAL 5")));
    }

    // TS pin: var-store.test.ts:34-38 —
    // L36 `expect(store.get('NeverSet')).toBe(0)`;
    // L37 `expect(store.evaluateCondition({ Name: 'NeverSet', Type: 1, Code: 'equal 0' })).toBe(true)`
    #[test]
    fn absent_variables_read_as_zero() {
        let mut store = ReactiveVarStore::from(|| 0.0);
        assert_eq!(store.get("NeverSet"), 0.0);
        assert!(store.evaluate_condition(&vf1("NeverSet", "equal 0")));
        // Code-derived (var-store.ts:68-70 touches the guard name):
        // evaluating the guard materializes the name at 0.
        let snap = store.snapshot();
        assert_eq!(snap.get("NeverSet"), Some(&0.0));
    }

    // TS pins: var-store.test.ts:42-46 (`assign 1` -> get('act') toBe 1,
    // L44-45) and L86-91 (malformed rejected: L88
    // `expect(s.executeMutation({ Name: 'x', Type: 2, Code: 'assign notanumber' })).toBe(false)`,
    // L89-90 bogus 'frobnicate 3' -> toBe(false)).
    #[test]
    fn assign_literal_and_malformed_rejected() {
        let mut store = ReactiveVarStore::from(|| 0.0);
        assert!(store.execute_mutation(&vf2("act", "assign 1")));
        assert_eq!(store.get("act"), 1.0);
        assert!(!store.execute_mutation(&vf2("x", "assign notanumber")));
        assert!(!store.execute_mutation(&vf2("x", "frobnicate 3")));
        // Code-derived (var-store.ts:93,131-132; mutation opToken is
        // NOT lowercased): `Assign` hits the default branch.
        assert!(!store.execute_mutation(&vf2("x", "Assign 1")));
        assert!(!store.snapshot().contains_key("x"));
    }

    #[test]
    fn consecutive_assignments_update_condition() {
        let mut store = ReactiveVarStore::from(|| 0.0);
        assert!(store.execute_mutation(&vf2("x", "assign 1")));
        assert!(!store.evaluate_condition(&vf1("x", "greater 2")));
        assert!(store.execute_mutation(&vf2("x", "assign 3")));
        assert!(store.evaluate_condition(&vf1("x", "greater 2")));
    }

    // TS pin: var-store.test.ts:48-54 —
    // L50 `expect(new ReactiveVarStore(() => 0).randInt(20, 25)).toBe(20)`;
    // L51 `expect(new ReactiveVarStore(() => 0.999999).randInt(20, 25)).toBe(25)`;
    // L52-53 `() => 0.5` on (0,10) -> `expect(mid).toBe(5)`.
    #[test]
    fn rand_int_bounds() {
        assert_eq!(rand_int_from(0.0, 20.0, 25.0), 20.0);
        assert_eq!(rand_int_from(0.999999, 20.0, 25.0), 25.0);
        assert_eq!(rand_int_from(0.5, 0.0, 10.0), 5.0);
        // Same pins through the stored-RNG surface.
        assert_eq!(ReactiveVarStore::from(|| 0.0).rand_int(20.0, 25.0), 20.0);
        assert_eq!(
            ReactiveVarStore::from(|| 0.999999).rand_int(20.0, 25.0),
            25.0
        );
        assert_eq!(ReactiveVarStore::from(|| 0.5).rand_int(0.0, 10.0), 5.0);
    }

    // TS pin: var-store.test.ts:56-65 — 500x `assign rand(20,25)` (L59),
    // asserting L61 `toBeGreaterThanOrEqual(20)`, L62
    // `toBeLessThanOrEqual(25)`, L63 `Number.isInteger(v)` toBe(true).
    // rand01 samples are a deterministic spread over [0, 1).
    #[test]
    fn assign_rand_code_stays_in_range() {
        let mut store = ReactiveVarStore::from(|| 0.0);
        for i in 0..500u64 {
            let rand01 = ((i * 37) % 101) as f64 / 101.0;
            assert!(
                store.execute_mutation_with_random(&vf2("ChatTimer", "assign rand(20,25)"), rand01)
            );
            let v = store.get("ChatTimer");
            assert!((20.0..=25.0).contains(&v), "roll {v} out of [20,25]");
            assert_eq!(v, v.trunc(), "roll must be an integer");
        }
    }

    // TS pin: var-store.test.ts:67-74 — Affinity seeded 10 (L69),
    // `add 15` -> L71 `expect(s.get('Affinity')).toBe(25)`,
    // `subtract 0.5` -> L73 `expect(s.get('Affinity')).toBe(24.5)`.
    #[test]
    fn add_and_subtract_apply_deltas() {
        let mut store = ReactiveVarStore::from(|| 0.0);
        store.set("Affinity", 10.0);
        assert!(store.execute_mutation(&vf2("Affinity", "add 15")));
        assert_eq!(store.get("Affinity"), 25.0);
        assert!(store.execute_mutation(&vf2("Affinity", "subtract 0.5")));
        assert_eq!(store.get("Affinity"), 24.5);
    }

    // TS pin: var-store.test.ts:76-84 — `init 1` on absent OpenChat
    // (L78-79 -> toBe(1)); after `assign 0` (L81), second `init 1`
    // (L82) -> L83 `expect(s.get('OpenChat')).toBe(0)` (preserved).
    #[test]
    fn init_sets_only_if_absent() {
        let mut store = ReactiveVarStore::from(|| 0.0);
        assert!(store.execute_mutation(&vf2("OpenChat", "init 1")));
        assert_eq!(store.get("OpenChat"), 1.0);
        assert!(store.execute_mutation(&vf2("OpenChat", "assign 0")));
        // Code-derived (var-store.ts:129): well-formed init returns
        // true even when the write is skipped.
        assert!(store.execute_mutation(&vf2("OpenChat", "init 1")));
        assert_eq!(store.get("OpenChat"), 0.0);
    }

    // TS pins: var-store.test.ts:95-104 (apply: L98-101 applyAll guard
    // `not_equal 1` + `assign 1`, L102 ok toBe(true), L103 get toBe(1))
    // and L106-115 (reject: L113 ok toBe(false),
    // L114 `expect(s.get('OpenChat')).toBe(1) // unchanged`).
    #[test]
    fn toggle_idiom_applies_only_when_guard_passes() {
        let mut store = ReactiveVarStore::from(|| 0.0);
        store.set("OpenChat", 0.0);
        let entry = [vf1("OpenChat", "not_equal 1"), vf2("OpenChat", "assign 1")];
        assert!(store.apply_all(&entry));
        assert_eq!(store.get("OpenChat"), 1.0);
        // Already ON: the ON-variant must not run again.
        assert!(!store.apply_all(&entry));
        assert_eq!(store.get("OpenChat"), 1.0);
    }

    // TS pin: var-store.test.ts:117-129 — failing guard `greater 0`
    // (L122) blocks `subtract 1` + `InDebug assign 0` (L123-124):
    // L126 ok toBe(false), L127 DoubleClickTimer toBe(0),
    // L128 InDebug toBe(0) (not written). Rust snapshot additionally
    // pins the no-write at map level.
    #[test]
    fn apply_all_is_atomic() {
        let mut store = ReactiveVarStore::from(|| 0.0);
        store.set("DoubleClickTimer", 0.0);
        let ok = store.apply_all(&[
            vf1("DoubleClickTimer", "greater 0"),
            vf2("DoubleClickTimer", "subtract 1"),
            vf2("InDebug", "assign 0"),
        ]);
        assert!(!ok);
        assert_eq!(store.get("DoubleClickTimer"), 0.0);
        assert!(!store.snapshot().contains_key("InDebug"));
        // Code-derived (var-store.ts:141-142): empty list passes vacuously.
        assert!(store.apply_all(&[]));
    }

    // TS pin: var-store.test.ts:131-150 — A: `equal 1 -> assign 0`
    // (L135-138), B: `equal 0 -> assign 1` (L139-142); L143
    // `applyAll(A) toBe(false)`, flips assert L144-149.
    #[test]
    fn promise_toggle_pair_flips() {
        let mut store = ReactiveVarStore::from(|| 0.0);
        let a = [vf1("var", "equal 1"), vf2("var", "assign 0")];
        let b = [vf1("var", "equal 0"), vf2("var", "assign 1")];
        assert!(!store.apply_all(&a));
        assert!(store.apply_all(&b));
        assert_eq!(store.get("var"), 1.0);
        assert!(store.apply_all(&a));
        assert_eq!(store.get("var"), 0.0);
        assert!(store.apply_all(&b));
        assert_eq!(store.get("var"), 1.0);
    }

    // TS pin: var-store.test.ts:152-177 — Valentine on: DateFlag
    // `add 4` -> L160 toBe(4); guarded re-entry L163-168 DateFlag
    // stays 4; off-path L171-176 `subtract 4` -> toBe(0).
    #[test]
    fn dateflag_bitmask_accumulation() {
        let mut store = ReactiveVarStore::from(|| 0.0);
        assert!(store.apply_all(&[
            vf1("InValentine", "not_equal 1"),
            vf2("InValentine", "assign 1"),
            vf2("DateFlag", "add 4"),
        ]));
        assert_eq!(store.get("InValentine"), 1.0);
        assert_eq!(store.get("DateFlag"), 4.0);
        // Guard now fails: DateFlag must not increment again.
        assert!(!store.apply_all(&[
            vf1("InValentine", "not_equal 1"),
            vf2("InValentine", "assign 1"),
            vf2("DateFlag", "add 4"),
        ]));
        assert_eq!(store.get("DateFlag"), 4.0);
        // Turn off path.
        assert!(store.apply_all(&[
            vf1("InValentine", "not_equal 0"),
            vf2("InValentine", "assign 0"),
            vf2("DateFlag", "subtract 4"),
        ]));
        assert_eq!(store.get("DateFlag"), 0.0);
    }

    #[test]
    fn snapshot_after_conditional_mutation_then_clear() {
        let mut store = ReactiveVarStore::from(|| 0.0);
        assert!(store.apply_all(&[
            vf1("OpenChat", "equal 0"),
            vf2("OpenChat", "assign 1"),
        ]));
        let snap = store.snapshot();
        assert_eq!(snap.get("OpenChat"), Some(&1.0));
        store.clear();
        assert!(store.snapshot().is_empty());
        assert_eq!(store.get("OpenChat"), 0.0);
        // snapshot is a copy: clearing the live store leaves it intact.
        assert_eq!(snap.get("OpenChat"), Some(&1.0));
    }
}
