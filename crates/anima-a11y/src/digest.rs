// SPDX-License-Identifier: MIT
//! Focused-subtree digest: caps, exclusions, redaction, formatting.
//!
//! `digest_from_tree` is pure and is what the unit tests exercise against
//! synthetic in-memory trees (the live D-Bus walker in `client.rs` only
//! *builds* a [`TreeNode`]; it never decides what gets shown).
//!
//! Hard rails (spec §C/§F — non-negotiable):
//!   * password-ish nodes are skipped entirely — no line, no subtree walk,
//!     only the `skipped_password_nodes` counter increments;
//!   * role `password text`, a `protected` state flag (decoded by the caller
//!     into `TreeNode::protected_state`), and a case-insensitive heuristic on
//!     role/name/description (`password|passphrase|secret|token|api-key|pin`)
//!     all trip the skip;
//!   * caps: `max_nodes` (default 200), `max_depth` (default 8, root = 0),
//!     `max_line_len` (default 500 chars, `…` truncation, char-boundary
//!     safe), `max_total_chars` (default 4000 for the whole digest);
//!   * every emitted line passes through the credential redactor;
//!   * siblings of an excluded node are NOT excluded — exclusions trim a
//!     subtree, never the walk.

use crate::redact::redact;

/// A node in the (live or synthetic) accessible tree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TreeNode {
    /// Role *name* as returned by `GetRoleName` (e.g. `"password text"`).
    pub role: String,
    pub name: String,
    pub description: String,
    /// Content of the `org.a11y.atspi.Text` interface, when read.
    pub text: Option<String>,
    /// `true` when the caller decoded a "protected" state bit. No AT-SPI
    /// state named *protected* exists in this build of at-spi2-core
    /// (verified against `AtspiStateType`, `ATSPI_STATE_LAST_DEFINED == 44`);
    /// the live walker always sets this `false` today and the rail is kept
    /// for synthetic trees and future builds. Role + heuristics carry the
    /// load on this machine.
    pub protected_state: bool,
    pub children: Vec<TreeNode>,
}

/// Caps for one digest walk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkOptions {
    pub max_nodes: usize,
    pub max_depth: usize,
    pub max_line_len: usize,
    pub max_total_chars: usize,
}

impl Default for WalkOptions {
    fn default() -> Self {
        WalkOptions {
            max_nodes: 200,
            max_depth: 8,
            max_line_len: 500,
            max_total_chars: 4000,
        }
    }
}

/// Result of a digest walk over the focused accessible's subtree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FocusedDigest {
    pub app: String,
    pub title: String,
    pub lines: Vec<String>,
    /// Sum of the chars of the (redacted) `lines` — always ≤ `max_total_chars`.
    pub text_length: usize,
    pub skipped_password_nodes: usize,
}

/// Case-insensitive substring test (ASCII + Unicode via `char` lowering).
fn contains_ci(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let h: Vec<char> = haystack.chars().flat_map(|c| c.to_lowercase()).collect();
    let n: Vec<char> = needle.chars().flat_map(|c| c.to_lowercase()).collect();
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w == n.as_slice())
}

/// Secret-ish needles: literal substrings, case-insensitive. Deliberately
/// over-inclusive — a false positive only *hides* a label from the digest,
/// a false negative would leak one into it.
const SECRETISH_NEEDLES: &[&str] = &[
    "password",
    "passphrase",
    "secret",
    "token",
    "api-key",
    "api_key",
    "apikey",
    "pin",
];

/// True when any of role/name/description looks credential-related.
pub fn is_secretish(s: &str) -> bool {
    SECRETISH_NEEDLES.iter().any(|n| contains_ci(s, n))
}

/// Should this node's content be skipped (subtree included)? Siblings of the
/// skipped node are unaffected — this is a subtree rule, not a global one.
pub fn is_excluded_node(role: &str, name: &str, description: &str) -> bool {
    let role_n = role.trim().to_lowercase();
    if role_n == "password text" || role_n == "password-text" {
        return true;
    }
    is_secretish(role) || is_secretish(name) || is_secretish(description)
}

/// Truncate to at most `max` chars (multi-byte safe); a truncated string ends
/// with `…` and is exactly `max` chars long.
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Build a digest from an already-constructed tree (pure — the live walker
/// produces the same shape).
pub fn digest_from_tree(
    app: &str,
    title: &str,
    root: Option<&TreeNode>,
    opts: &WalkOptions,
) -> FocusedDigest {
    let mut state = WalkState {
        lines: Vec::new(),
        total_chars: 0,
        skipped_password_nodes: 0,
        visited: 0,
        done: false,
    };
    if let Some(root) = root {
        walk_node(root, 0, opts, &mut state);
    }
    FocusedDigest {
        app: app.to_string(),
        title: title.to_string(),
        lines: state.lines,
        text_length: state.total_chars,
        skipped_password_nodes: state.skipped_password_nodes,
    }
}

struct WalkState {
    lines: Vec<String>,
    total_chars: usize,
    skipped_password_nodes: usize,
    visited: usize,
    done: bool,
}

fn first_non_empty<'a>(
    name: &'a str,
    text: Option<&'a str>,
    description: &'a str,
) -> Option<&'a str> {
    [Some(name), text, Some(description)]
        .into_iter()
        .flatten()
        .find(|c| !c.trim().is_empty())
}

fn walk_node(node: &TreeNode, depth: usize, opts: &WalkOptions, state: &mut WalkState) {
    if state.done {
        return;
    }
    if depth > opts.max_depth {
        return;
    }
    if state.visited >= opts.max_nodes {
        state.done = true;
        return;
    }

    // Exclusion: skip the node's line AND its subtree, count it, siblings live on.
    if node.protected_state || is_excluded_node(&node.role, &node.name, &node.description) {
        state.skipped_password_nodes += 1;
        return;
    }
    state.visited += 1;

    let role = if node.role.trim().is_empty() {
        "object"
    } else {
        node.role.trim()
    };

    if let Some(label) = first_non_empty(&node.name, node.text.as_deref(), &node.description) {
        let label = truncate_chars(label.trim(), opts.max_line_len);
        let line = format!("{role}: {label}");
        let line = redact(&line);
        let line_chars = line.chars().count();
        if state.total_chars + line_chars > opts.max_total_chars {
            state.done = true;
            return;
        }
        state.total_chars += line_chars;
        state.lines.push(line);
    }

    if state.done {
        return;
    }
    for child in &node.children {
        if state.done {
            break;
        }
        walk_node(child, depth + 1, opts, state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(role: &str, name: &str) -> TreeNode {
        TreeNode {
            role: role.to_string(),
            name: name.to_string(),
            ..TreeNode::default()
        }
    }

    fn leaf(role: &str, name: &str, description: &str) -> TreeNode {
        TreeNode {
            role: role.to_string(),
            name: name.to_string(),
            description: description.to_string(),
            ..TreeNode::default()
        }
    }

    // ---- exclusion heuristics (table-driven) ----

    #[test]
    fn exclusion_role_password_text_any_case() {
        for role in [
            "password text",
            "Password Text",
            "PASSWORD TEXT",
            "password-text",
        ] {
            assert!(
                is_excluded_node(role, "", ""),
                "role {role:?} must be excluded"
            );
        }
    }

    #[test]
    fn exclusion_heuristics_table() {
        // (role, name, description, excluded?)
        let cases: &[(&str, &str, &str, bool)] = &[
            ("text", "Enter your passphrase", "", true),
            ("text", "", "dbus Token for the deploy", true),
            ("text", "my api_key is here", "", true),
            ("label", "API-Key", "", true),
            ("label", "api-key", "", true),
            ("label", "APIKEY", "", true),
            ("entry", "pin code", "", true), // over-inclusive on purpose:
            // "pin" hides, never leaks
            ("label", "spinning up", "", true), // known noise: substring match
            ("label", "Normal button", "", false),
            ("push button", "Save", "", false),
            ("text", "plain document text", "", false),
            ("frame", "", "", false),
            ("label", "", "untitled plain description", false),
        ];
        for (role, name, description, want) in cases {
            assert_eq!(
                is_excluded_node(role, name, description),
                *want,
                "role={role:?} name={name:?} description={description:?}"
            );
        }
    }

    #[test]
    fn protected_state_flag_excludes_even_a_plain_node() {
        let mut n = node("text", "harmless label");
        n.protected_state = true;
        let digest = digest_from_tree("app", "t", Some(&n), &WalkOptions::default());
        assert_eq!(digest.skipped_password_nodes, 1);
        assert!(digest.lines.is_empty());
    }

    #[test]
    fn protected_parent_suppresses_visible_children_but_keeps_sibling() {
        let mut root = node("application", "test-app");
        let mut protected = node("text", "harmless label");
        protected.protected_state = true;
        protected.children = vec![node("label", "visible child label")];
        root.children = vec![protected, node("push button", "Log in")];
        let digest = digest_from_tree("myapp", "t", Some(&root), &WalkOptions::default());
        assert_eq!(digest.skipped_password_nodes, 1);
        let joined = digest.lines.join("\n");
        assert!(
            !joined.contains("visible child label"),
            "child of excluded node leaked: {joined}"
        );
        assert!(
            joined.contains("Log in"),
            "sibling of excluded node was dropped: {joined}"
        );
    }

    // ---- the password test fixture ----

    fn password_fixture() -> TreeNode {
        let mut root = node("application", "test-app");
        root.children = vec![
            node("label", "Username"),
            // The password entry: role + content must never surface.
            node("password text", "hunter2"),
            // A custom-drawn field mislabeled as ordinary text — the
            // heuristic must catch it by content.
            leaf("text", "secret token: ghp_aaaaaaaaaaaa", ""),
            node("push button", "Log in"),
        ];
        root
    }

    #[test]
    fn password_fixture_skips_credentials_keeps_siblings() {
        let digest = digest_from_tree(
            "myapp",
            "login",
            Some(&password_fixture()),
            &WalkOptions::default(),
        );
        assert_eq!(digest.skipped_password_nodes, 2);
        let joined = digest.lines.join("\n");
        assert!(
            !joined.contains("hunter2"),
            "password content leaked: {joined}"
        );
        assert!(joined.contains("Username"));
        assert!(joined.contains("Log in"));
        assert!(joined.contains("application: test-app"));
    }

    #[test]
    fn password_subtree_children_are_not_walked() {
        let mut root = node("application", "test-app");
        let mut pw = node("password text", "");
        pw.children = vec![node("text", "deeply-nested-secret")];
        root.children = vec![pw];
        let digest = digest_from_tree("myapp", "login", Some(&root), &WalkOptions::default());
        assert_eq!(digest.skipped_password_nodes, 1);
        assert!(!digest
            .lines
            .iter()
            .any(|l| l.contains("deeply-nested-secret")));
    }

    // ---- caps ----

    #[test]
    fn node_cap_is_enforced() {
        let mut root = node("application", "big");
        root.children = (0..500)
            .map(|i| node("label", &format!("item {i}")))
            .collect();
        let digest = digest_from_tree("app", "t", Some(&root), &WalkOptions::default());
        assert!(digest.lines.len() <= 200);
    }

    #[test]
    fn depth_cap_is_enforced() {
        // Marker nested 10 levels below the root; max_depth = 8 → hidden.
        let mut cur = node("label", "deepest-marker");
        for _ in 0..10 {
            cur = TreeNode {
                role: "generic".to_string(),
                children: vec![cur],
                ..TreeNode::default()
            };
        }
        let digest = digest_from_tree("app", "t", Some(&cur), &WalkOptions::default());
        assert!(
            !digest.lines.iter().any(|l| l.contains("deepest-marker")),
            "depth cap must hide 10-deep content: {:?}",
            digest.lines
        );
        // And a marker within the cap is visible.
        let mut ok = node("label", "shallow-marker");
        for _ in 0..6 {
            ok = TreeNode {
                role: "generic".to_string(),
                children: vec![ok],
                ..TreeNode::default()
            };
        }
        let digest2 = digest_from_tree("app", "t", Some(&ok), &WalkOptions::default());
        assert!(digest2.lines.iter().any(|l| l.contains("shallow-marker")));
    }

    #[test]
    fn per_node_text_is_truncated_with_ellipsis() {
        let long = "x".repeat(600);
        let n = node("label", &long);
        let digest = digest_from_tree("app", "t", Some(&n), &WalkOptions::default());
        let line = &digest.lines[0];
        // "label: " (7) + 500 chars max label
        let label = line.strip_prefix("label: ").unwrap();
        assert_eq!(label.chars().count(), 500);
        assert!(label.ends_with('…'));
    }

    #[test]
    fn multibyte_truncation_never_splits_a_char() {
        let long = "é".repeat(600);
        let n = node("label", &long);
        let digest = digest_from_tree("app", "t", Some(&n), &WalkOptions::default());
        let label = digest.lines[0].strip_prefix("label: ").unwrap().to_string();
        assert_eq!(label.chars().count(), 500);
        assert!(label.ends_with('…'));
    }

    #[test]
    fn total_digest_cap_is_enforced() {
        let mut root = node("application", "big");
        // Each label ~490 chars → after 8 lines we are past 4000 chars.
        root.children = (0..50)
            .map(|i| node("label", &format!("{i} {}", "y".repeat(480))))
            .collect();
        let digest = digest_from_tree("app", "t", Some(&root), &WalkOptions::default());
        assert!(digest.text_length <= 4000);
        assert!(
            digest.text_length
                == digest
                    .lines
                    .iter()
                    .map(|l| l.chars().count())
                    .sum::<usize>()
        );
    }

    // ---- redaction & formatting ----

    #[test]
    fn lines_are_redacted_before_leaving_memory() {
        // NB: no credential-ish needles in the name itself, or the node
        // would be excluded by the heuristic before redaction ever ran.
        let n = node("label", "connection string Bearer aaaabbbbccccddddeeee");
        let digest = digest_from_tree("app", "t", Some(&n), &WalkOptions::default());
        let joined = digest.lines.join("\n");
        assert!(!joined.contains("aaaabbbbccccddddeeee"));
        assert!(joined.contains("***"));
    }

    #[test]
    fn empty_nodes_emit_no_line_but_still_count_as_visited() {
        let mut root = node("application", "");
        root.children = vec![node("spacer", ""), node("label", "kept")];
        let digest = digest_from_tree("app", "t", Some(&root), &WalkOptions::default());
        assert_eq!(digest.lines, vec!["label: kept".to_string()]);
    }

    // ---- redactor parity (same cases as the daemon's redact) ----

    #[test]
    fn redact_matches_daemon_cases() {
        assert_eq!(crate::redact::redact("Bearer abc123 def"), "*** def");
        assert_eq!(crate::redact::redact("sk-ant-api03-AAAA rest"), "*** rest");
        assert_eq!(crate::redact::redact("ghp_AAAAAAAAAAAA rest"), "*** rest");
        assert_eq!(crate::redact::redact("disk-3 is full"), "disk-3 is full");
    }
}

#[cfg(test)]
mod tdd_w117_tests {
    use super::*;

    fn w117_node(role: &str, name: &str) -> TreeNode {
        TreeNode {
            role: role.to_string(),
            name: name.to_string(),
            ..TreeNode::default()
        }
    }

    // (a) truncate_chars edges, char-based (not byte-based).
    #[test]
    fn w117_truncate_zero_and_at_or_above_len() {
        assert_eq!(truncate_chars("hello", 0), "");
        assert_eq!(truncate_chars("", 0), "");
        assert_eq!(truncate_chars("hello", 5), "hello");
        assert_eq!(truncate_chars("hello", 99), "hello");
        assert_eq!(truncate_chars("e\u{301}x", 3), "e\u{301}x");
    }

    #[test]
    fn w117_truncate_multibyte_and_combining_are_char_based() {
        // 'aé😀b' is 4 chars; truncation keeps max-1 chars + '…' (exactly max).
        assert_eq!(truncate_chars("aé😀b", 2), "a…");
        assert_eq!(truncate_chars("aé😀b", 3), "aé…");
        assert_eq!(truncate_chars("aé😀b", 4), "aé😀b");
        // Combining accent is a separate char: "e\u{301}xyz" has 5 chars.
        assert_eq!(truncate_chars("e\u{301}xyz", 3), "e\u{301}…");
        assert_eq!(truncate_chars("e\u{301}xyz", 2), "e…");
    }

    // (b) is_secretish: actual needles are
    // password/passphrase/secret/token/api-key/api_key/apikey/pin
    #[test]
    fn w117_is_secretish_true_cases_case_insensitive() {
        for s in [
            "PASSWORD",
            "my-Api-Key",
            "a SECRET here",
            "session Token",
            "the PASSPHRASE field",
        ] {
            assert!(is_secretish(s), "expected secretish: {s:?}");
        }
    }

    #[test]
    fn w117_is_secretish_false_for_clean_strings() {
        // "passage" contains "pass" but no needle is a bare "pass".
        for s in [
            "username",
            "welcome message",
            "passage of time",
            "",
            "public label",
        ] {
            assert!(!is_secretish(s), "expected clean: {s:?}");
        }
    }

    // (c) is_excluded_node field sources.
    #[test]
    fn w117_is_excluded_node_by_field() {
        assert!(!is_excluded_node("label", "Welcome", "a public greeting"));
        assert!(is_excluded_node("label", "Welcome", "enter your password"));
        assert!(is_excluded_node("label", "Welcome", "has a token inside"));
        assert!(is_excluded_node("secret entry", "Welcome", "clean"));
        assert!(is_excluded_node("label", "my api_key", "clean"));
        assert!(is_excluded_node("  Password Text  ", "Welcome", "clean"));
        assert!(is_excluded_node("password-text", "Welcome", "clean"));
    }

    // (d) WalkOptions defaults (lines 53-64).
    #[test]
    fn w117_walk_options_default_values() {
        let o = WalkOptions::default();
        assert_eq!(o.max_nodes, 200);
        assert_eq!(o.max_depth, 8);
        assert_eq!(o.max_line_len, 500);
        assert_eq!(o.max_total_chars, 4000);
    }

    // (e) first_non_empty order via digest_from_tree.
    #[test]
    fn w117_digest_uses_description_when_name_and_text_empty() {
        let mut n = w117_node("label", "");
        n.description = "described text".to_string();
        let d = digest_from_tree("app", "t", Some(&n), &WalkOptions::default());
        assert_eq!(d.lines, vec!["label: described text".to_string()]);
    }

    #[test]
    fn w117_digest_uses_text_when_name_empty_before_description() {
        let mut n = w117_node("label", "   ");
        n.text = Some("some text".to_string());
        n.description = "described text".to_string();
        let d = digest_from_tree("app", "t", Some(&n), &WalkOptions::default());
        assert_eq!(d.lines, vec!["label: some text".to_string()]);
    }

    #[test]
    fn w117_digest_empty_root_emits_no_line_but_children_walked() {
        let mut root = w117_node("application", "");
        root.children = vec![
            w117_node("label", "child kept"),
            w117_node("button", "second"),
        ];
        let d = digest_from_tree("app", "t", Some(&root), &WalkOptions::default());
        assert_eq!(
            d.lines,
            vec![
                "label: child kept".to_string(),
                "button: second".to_string()
            ]
        );
    }

    // (f) Determinism / joining shape.
    #[test]
    fn w117_digest_is_deterministic_and_join_has_no_trailing_newline() {
        let mut root = w117_node("application", "rooty");
        root.children = vec![w117_node("label", "one"), w117_node("label", "two")];
        let opts = WalkOptions::default();
        let a = digest_from_tree("app", "t", Some(&root), &opts);
        let b = digest_from_tree("app", "t", Some(&root), &opts);
        assert_eq!(a, b);
        let joined = a.lines.join("\n");
        assert_eq!(joined, "application: rooty\nlabel: one\nlabel: two");
        assert!(!joined.ends_with('\n'));
        assert_eq!(a.text_length + 2, joined.chars().count());
    }

    #[test]
    fn w117_digest_none_root_is_empty_but_keeps_app_title() {
        let d = digest_from_tree("myapp", "mytitle", None, &WalkOptions::default());
        assert_eq!(d.app, "myapp");
        assert_eq!(d.title, "mytitle");
        assert!(d.lines.is_empty());
        assert_eq!(d.text_length, 0);
        assert_eq!(d.skipped_password_nodes, 0);
    }

    #[test]
    fn w117_digest_blank_role_falls_back_to_object() {
        let n = w117_node("  ", "thing");
        let d = digest_from_tree("app", "t", Some(&n), &WalkOptions::default());
        assert_eq!(d.lines, vec!["object: thing".to_string()]);
    }
}
