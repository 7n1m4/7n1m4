// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

//! Legacy chat markdown and marker-display cases against the real display and
//! transcript owners in `anima-runtime`.

use anima_runtime::display::{balance_chat_code_fences, strip_markers};

#[test]
fn quoted_fence_opener_gets_same_depth_closer_and_keeps_prose() {
    let input = "> ```js\n> code\n> after";
    let balanced = balance_chat_code_fences(input).into_owned();
    let lines: Vec<&str> = balanced.split('\n').collect();
    assert_eq!(lines[0], "> ```js");
    assert_eq!(
        lines[1], "> ```",
        "a quoted opener is closed at its own depth"
    );
    assert_eq!(lines[2], "> code", "quoted code survives");
    assert_eq!(lines[3], "> after", "following prose survives");
    assert_eq!(
        balanced, "> ```js\n> ```\n> code\n> after",
        "exact output preserves the quoted code block and trailing prose"
    );
    assert_eq!(lines.len(), 4, "no extra lines are introduced");
}

#[test]
fn quoted_longer_opener_ignores_shorter_nested_delimiter() {
    const INPUT: &str = "> ````js\n> ```\n> code\n> ````\n> after";
    assert_eq!(balance_chat_code_fences(INPUT).as_ref(), INPUT);
}

#[test]
fn strip_markers_removes_closed_and_multiline_blocks() {
    assert_eq!(
        strip_markers("Hello<|ACT|>, world<|ACTOR|>\nnext line").as_ref(),
        "Hello, world\nnext line",
    );
    assert_eq!(strip_markers("a<|thinking\nacross lines|>b").as_ref(), "ab");
}
