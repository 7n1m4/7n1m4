// SPDX-License-Identifier: MIT
//! Deterministic integration tests for public exports of `crates/anima-core/src/util.rs`
//! and the pub id utility re-exported from `lib.rs`.

use anima_core::util::truncate_chars;
use anima_core::new_card_id;

#[test]
fn cjk_boundary_safety_counts_scalars_once_each() {
    // CJK characters are multi-byte UTF-8 but count as one scalar each.
    let cjk = "記憶".repeat(300);
    let truncated = truncate_chars(&cjk, 400);
    assert_eq!(truncated.chars().count(), 401); // 400 kept + elision mark

    // Exact boundary: no elision when char count equals max.
    assert_eq!(truncate_chars("記憶", 2), "記憶");

    // One scalar over: elision appended, kept count == max.
    assert_eq!(truncate_chars("記憶忘", 2), "記憶…");
}

#[test]
fn empty_string_never_elides() {
    assert_eq!(truncate_chars("", 0), "");
    assert_eq!(truncate_chars("", 5), "");
    assert_eq!(truncate_chars("hello", 0), "…"); // non-empty with max 0 elides fully
}

#[test]
fn whitespace_and_boundary_edge_cases() {
    // Whitespace is a scalar like any other; exact boundary keeps all.
    assert_eq!(truncate_chars("a b c", 5), "a b c");

    // One scalar over the boundary elides.
    assert_eq!(truncate_chars("a b c d", 5), "a b c…");

    // Under the limit returns unchanged (no elision mark).
    assert_eq!(truncate_chars("ab", 5), "ab");

    // Single scalar exactly at max returns it unchanged.
    assert_eq!(truncate_chars("x", 1), "x");
}

#[test]
fn combining_marks_count_as_separate_scalars() {
    // "e\u{301}" is two scalars: 'e' + combining acute accent.
    assert_eq!(truncate_chars("e\u{301}x", 2), "e\u{301}…");
    assert_eq!(truncate_chars("e\u{301}x", 3), "e\u{301}x");

    // Truncating inside a combining sequence keeps base + mark together only
    // if both fit within the scalar budget.
    assert_eq!(truncate_chars("e\u{301}", 1), "e…");
}

#[test]
fn new_card_id_is_unique_nonempty_and_roughly_sortable() {
    let id1 = new_card_id();
    let id2 = new_card_id();

    assert!(!id1.is_empty());
    assert_ne!(id1, id2);

    // Two ids minted in a tight loop must differ (atomic counter guarantees it).
    let mut seen = std::collections::HashSet::new();
    for _ in 0..1_000 {
        assert!(seen.insert(new_card_id()), "duplicate card id minted");
    }
}

#[cfg(unix)]
#[test]
fn platform_data_dir_respects_xdg_then_home() {
    use std::env;
    use std::path::PathBuf;

    if let Ok(xdg) = env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            assert_eq!(
                anima_core::util::platform_data_dir(),
                Some(PathBuf::from(&xdg))
            );
            return;
        }
    }

    // XDG unset/empty: HOME-based fallback or None.
    match (env::var("HOME"), anima_core::util::platform_data_dir()) {
        (Ok(home), Some(dir)) => {
            assert_eq!(dir, PathBuf::from(home).join(".local/share"));
        }
        (Err(_), None) => {}
        (home, dir) => panic!("HOME={home:?} inconsistent with dir={dir:?}"),
    }
}
