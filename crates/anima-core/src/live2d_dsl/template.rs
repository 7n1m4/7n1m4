// SPDX-License-Identifier: GPL-3.0-or-later

//! Template interpolation of `{$...}` tags in entry/choice text.
//!
//! Port of `packages/live2d-runtime/src/dsl/template.ts` (42L; wave49
//! spec `/tmp/wave49-live2d-spec.md` §4). Supported tags, in dispatch
//! order (`template.ts:25-41`):
//! - `{$br}` → `'\n'`
//! - `{$intimacy}` → the persistent intimacy score
//! - `{$timenow}` → the caller-supplied epoch-ms reading, or empty
//!   when `now_ms` is `None` (`template.ts:17,32-33`)
//! - `{$vi_Name}` / `{$vf_Name}` → heap read (same heap; `vi_` is the
//!   display alias of `vf_`, `template.ts:5-6`); absent names read `0`
//! - anything else → left verbatim, whole match included
//!   (`template.ts:40`)
//!
//! Inner text is trimmed before dispatch (`template.ts:26`); matching
//! is case-sensitive. `now_ms` is a caller parameter — this module
//! reads no wall clock (the interpreter passes its host clock reading,
//! or `None`).
//!
//! The heap ([`super::var_store`]) is owned by a sibling lane; this
//! module only reads it.

use super::var_store::ReactiveVarStore;

/// Format a number the way JS `String(number)` does for the ranges
/// templates observe: integers without a decimal point (spec §4 —
/// `String(6500) === "6500"`, `String(1700000000000)` likewise).
fn format_number(value: f64) -> String {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    if value.is_finite() && value == value.trunc() && value.abs() <= MAX_SAFE_INTEGER {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// Interpolate all `{$...}` tags in a text template. Unknown tags are
/// left verbatim (`template.ts:23-24`).
pub fn interpolate(
    template: &str,
    vars: &ReactiveVarStore,
    intimacy: f64,
    now_ms: Option<i64>,
) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{$") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let inner = after[..end].trim();
        let whole = &rest[start..start + 2 + end + 1];
        // TS TAG_RE is /\{\$([^{}]+)\}/g (template.ts:21): a `{` inside
        // cannot be part of a tag, so such a match stays verbatim.
        if inner.contains('{') {
            out.push_str(whole);
        } else if inner == "br" {
            out.push('\n');
        } else if inner == "intimacy" {
            out.push_str(&format_number(intimacy));
        } else if inner == "timenow" {
            if let Some(now) = now_ms {
                out.push_str(&format_number(now as f64));
            }
        } else if let Some(name) = inner.strip_prefix("vi_") {
            out.push_str(&format_number(vars.get(name)));
        } else if let Some(name) = inner.strip_prefix("vf_") {
            out.push_str(&format_number(vars.get(name)));
        } else {
            out.push_str(whole);
        }
        rest = &rest[start + 2 + end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::var_store::ReactiveVarStore;
    use super::*;

    #[test]
    fn template_tags_interpolate() {
        // Fixture mirrors template.test.ts:6-12 (IntimacyVI=5, OpenChat=1,
        // InENV=3, intimacy=6500, now=1700000000000).
        let mut vars = ReactiveVarStore::new(Arc::new(|| 0.0));
        vars.set("IntimacyVI", 5.0);
        vars.set("OpenChat", 1.0);
        vars.set("InENV", 3.0);
        let now = Some(1_700_000_000_000i64);
        let run = |text: &str| interpolate(text, &vars, 6500.0, now);

        // template.test.ts:15-17
        assert_eq!(run("闲聊开关: {$vi_OpenChat}"), "闲聊开关: 1");
        // template.test.ts:19-21
        assert_eq!(run("InENV: {$vf_InENV}"), "InENV: 3");
        // template.test.ts:23-25
        assert_eq!(run("{$vi_IntimacyVI}|{$vf_IntimacyVI}"), "5|5");
        // template.test.ts:27-29
        assert_eq!(run("当前好感度: {$intimacy}"), "当前好感度: 6500");
        // template.test.ts:31-33
        assert_eq!(run("timenow: {$timenow}"), "timenow: 1700000000000");
        // template.test.ts:35-38 — no clock renders empty.
        assert_eq!(interpolate("[{$timenow}]", &vars, 0.0, None), "[]");
        // template.test.ts:40-42
        assert_eq!(run("菜单{$br}好感度: {$vi_IntimacyVI}"), "菜单\n好感度: 5");
        // template.test.ts:44-47
        assert_eq!(
            run("菜单{$br}好感度: {$vi_IntimacyVI}").split('\n').count(),
            2
        );
        // template.test.ts:49-51
        assert_eq!(run("{$vi_MissingVar}"), "0");
        // template.test.ts:53-56
        assert_eq!(
            run("hello {$unknown_tag} world"),
            "hello {$unknown_tag} world"
        );
        assert_eq!(run("{$vi_}"), "0");
        // template.test.ts:58-62
        assert_eq!(
            run("[{$vi_IntimacyVI}] {$timenow} {$intimacy}"),
            "[5] 1700000000000 6500"
        );
    }

    #[test]
    fn repeated_placeholders_around_missing_variable() {
        let mut vars = ReactiveVarStore::new(Arc::new(|| 0.0));
        vars.set("IntimacyVI", 5.0);
        assert_eq!(
            interpolate(
                "{$vi_IntimacyVI}|{$vi_MissingVar}|{$vf_IntimacyVI}",
                &vars,
                0.0,
                None
            ),
            "5|0|5"
        );
    }
}
