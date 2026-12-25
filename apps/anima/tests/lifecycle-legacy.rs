// SPDX-License-Identifier: MIT
//! Legacy lifecycle behaviors that survive as direct runtime/app policies.
#![cfg(feature = "ui-test")]

use anima_runtime::display::strip_markers;

#[test]
fn malformed_or_unclosed_marker_passes_without_panicking() {
    assert_eq!(strip_markers("a<|unknown:private|>b").as_ref(), "ab");
    assert_eq!(strip_markers("a < b > c").as_ref(), "a < b > c");
    assert_eq!(
        strip_markers("<|ACT:not-closed").as_ref(),
        "<|ACT:not-closed"
    );
    assert_eq!(strip_markers("").as_ref(), "");
    assert_eq!(strip_markers("plain text").as_ref(), "plain text");
}
