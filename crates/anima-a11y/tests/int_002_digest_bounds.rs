// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `anima_a11y::digest` bounds.
//!
//! Exercises subtree digest construction, node/depth/char/byte caps,
//! truncation behavior, empty/deep/wide synthetic trees, and deterministic
//! formatting through the public API only.

use anima_a11y::digest::{digest_from_tree, FocusedDigest, TreeNode, WalkOptions};

fn node(role: &str, name: &str) -> TreeNode {
    TreeNode {
        role: role.to_string(),
        name: name.to_string(),
        ..TreeNode::default()
    }
}

#[test]
fn none_root_keeps_app_and_title() {
    let d: FocusedDigest = digest_from_tree("myapp", "mytitle", None, &WalkOptions::default());
    assert_eq!(d.app, "myapp");
    assert_eq!(d.title, "mytitle");
    assert!(d.lines.is_empty());
    assert_eq!(d.text_length, 0);
    assert_eq!(d.skipped_password_nodes, 0);
}

#[test]
fn subtree_construction_emits_labeled_lines_with_role_fallback() {
    let mut root = node("application", "rooty");
    root.children = vec![
        node("  ", "thing"), // blank role -> "object"
        node("label", "name label"),
        TreeNode {
            role: "label".to_string(),
            name: "   ".to_string(), // whitespace name -> falls back to text
            text: Some("some text".to_string()),
            ..TreeNode::default()
        },
        TreeNode {
            role: "label".to_string(),
            name: "".to_string(),
            text: None,
            description: "described text".to_string(), // name+text empty -> description
            ..TreeNode::default()
        },
    ];
    let d = digest_from_tree("app", "t", Some(&root), &WalkOptions::default());
    assert_eq!(
        d.lines,
        vec![
            "application: rooty",
            "object: thing",
            "label: name label",
            "label: some text",
            "label: described text",
        ]
    );
    assert_eq!(
        d.text_length,
        d.lines.iter().map(|l| l.chars().count()).sum::<usize>()
    );
}

#[test]
fn node_cap_stops_walk_at_max_nodes() {
    let mut root = node("application", "big");
    root.children = (0..300)
        .map(|i| node("label", &format!("item {i}")))
        .collect();
    let opts = WalkOptions {
        max_nodes: 10,
        ..Default::default()
    };
    let d = digest_from_tree("app", "t", Some(&root), &opts);
    // root + 9 children = 10 visited nodes, all labeled.
    assert_eq!(d.lines.len(), 10);
    assert!(d
        .lines
        .iter()
        .all(|l| l.starts_with("application:") || l.starts_with("label:")));
}

#[test]
fn depth_cap_hides_nodes_beyond_max_depth() {
    let marker_hidden = node("label", "beyond-cap");
    let wrapper_hidden = TreeNode {
        role: "generic".to_string(),
        children: vec![marker_hidden],
        ..TreeNode::default()
    };
    let chain_hidden = TreeNode {
        role: "generic".to_string(),
        children: vec![wrapper_hidden],
        ..TreeNode::default()
    }; // marker at depth 3

    let marker_visible = node("label", "within-cap");
    let chain_visible = TreeNode {
        role: "generic".to_string(),
        children: vec![marker_visible],
        ..TreeNode::default()
    }; // marker at depth 2

    let mut root = node("application", "root");
    root.children = vec![chain_hidden, chain_visible];

    let opts = WalkOptions {
        max_depth: 2,
        ..Default::default()
    };
    let d = digest_from_tree("app", "t", Some(&root), &opts);
    let joined = d.lines.join("\n");
    assert!(
        !joined.contains("beyond-cap"),
        "depth cap must hide: {joined}"
    );
    assert!(joined.contains("within-cap"));
}

#[test]
fn per_node_line_truncated_to_max_line_len_with_ellipsis() {
    let long = "x".repeat(600);
    let n = node("label", &long);
    let opts = WalkOptions {
        max_line_len: 12,
        ..Default::default()
    };
    let d = digest_from_tree("app", "t", Some(&n), &opts);
    let line = &d.lines[0];
    let label = line.strip_prefix("label: ").unwrap();
    assert_eq!(label.chars().count(), 12);
    assert!(label.ends_with('…'));
}

#[test]
fn total_digest_cap_stops_walk_at_max_total_chars() {
    let mut root = node("application", "");
    root.children = (0..6).map(|_| node("label", "a")).collect();
    let opts = WalkOptions {
        max_total_chars: 20,
        ..Default::default()
    };
    // each "label: a" line is 8 chars: 2 lines = 16, 3rd would be 24 > 20 -> stop.
    let d = digest_from_tree("app", "t", Some(&root), &opts);
    assert_eq!(d.lines.len(), 2);
    assert_eq!(d.text_length, 16);
    assert!(d.text_length <= 20);
}

#[test]
fn excluded_node_skips_subtree_but_keeps_siblings() {
    let mut root = node("application", "root");
    let mut pw = node("password text", "hunter2");
    pw.children = vec![node("text", "deeply-nested-secret")];
    root.children = vec![node("label", "Username"), pw, node("push button", "Log in")];
    let d = digest_from_tree("myapp", "login", Some(&root), &WalkOptions::default());
    assert_eq!(d.skipped_password_nodes, 1);
    let joined = d.lines.join("\n");
    assert!(!joined.contains("hunter2"));
    assert!(!joined.contains("deeply-nested-secret"));
    assert!(joined.contains("Username"));
    assert!(joined.contains("Log in"));
}

#[test]
fn empty_whitespace_nodes_skip_line_but_walk_children() {
    let mut root = node("application", "");
    root.children = vec![node("spacer", ""), node("label", "kept")];
    let d = digest_from_tree("app", "t", Some(&root), &WalkOptions::default());
    assert_eq!(d.lines, vec!["label: kept".to_string()]);
}

#[test]
fn multibyte_truncation_is_char_safe_and_valid_utf8() {
    let long = "é".repeat(600);
    let n = node("label", &long);
    let d = digest_from_tree("app", "t", Some(&n), &WalkOptions::default());
    let label = d.lines[0].strip_prefix("label: ").unwrap();
    assert_eq!(label.chars().count(), 500);
    assert!(label.ends_with('…'));
    // Must be valid UTF-8: no split multi-byte character.
    assert!(std::str::from_utf8(label.as_bytes()).is_ok());
}

#[test]
fn digest_is_deterministic_join_no_trailing_newline() {
    let mut root = node("application", "rooty");
    root.children = vec![node("label", "one"), node("label", "two")];
    let opts = WalkOptions::default();
    let a = digest_from_tree("app", "t", Some(&root), &opts);
    let b = digest_from_tree("app", "t", Some(&root), &opts);
    assert_eq!(a, b);
    let joined = a.lines.join("\n");
    assert_eq!(joined, "application: rooty\nlabel: one\nlabel: two");
    assert!(!joined.ends_with('\n'));
}
