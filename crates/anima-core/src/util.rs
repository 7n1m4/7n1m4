// SPDX-License-Identifier: MIT
//! Small shared helpers used across native surfaces.

use std::path::PathBuf;

/// Truncate to at most `max` Unicode scalar values, appending `…` when cut.
/// Multi-byte scalars count once each.
pub fn truncate_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let kept: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{kept}…")
    } else {
        kept
    }
}

/// Per-user data directory (`$XDG_DATA_HOME` or `~/.local/share` on unix,
/// nothing elsewhere). Callers append their own app namespace.
#[cfg(unix)]
pub fn platform_data_dir() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            return Some(PathBuf::from(xdg));
        }
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
}

/// Per-user data directory placeholder on non-unix platforms.
#[cfg(not(unix))]
pub fn platform_data_dir() -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_chars_counts_scalars_and_marks_elision() {
        assert_eq!(truncate_chars("hello", 400), "hello");
        assert_eq!(truncate_chars("hello world", 5), "hello…");
        let cjk = "記憶".repeat(300);
        assert_eq!(truncate_chars(&cjk, 400).chars().count(), 401);
        assert_eq!(truncate_chars(&"a".repeat(400), 400), "a".repeat(400));
    }

    #[test]
    fn truncate_chars_multibyte_one_scalar_over_limit_elides() {
        assert_eq!(truncate_chars(&"é".repeat(5), 4), "éééé…");
    }
}

#[cfg(test)]
mod tdd_w086_tests {
    use super::*;

    #[test]
    fn empty_text_never_elides() {
        assert_eq!(truncate_chars("", 0), "");
        assert_eq!(truncate_chars("", 5), "");
    }

    #[test]
    fn zero_max_elides_any_nonempty_text() {
        assert_eq!(truncate_chars("a", 0), "…");
        assert_eq!(truncate_chars("éé", 0), "…");
    }

    #[test]
    fn exact_boundary_no_elision_one_over_elides() {
        assert_eq!(truncate_chars("abc", 3), "abc");
        assert_eq!(truncate_chars("abcd", 3), "abc…");
        assert_eq!(truncate_chars("ab", 3), "ab");
    }

    #[test]
    fn emoji_scalars_count_once_each() {
        // Each crab is one Unicode scalar (4 UTF-8 bytes).
        assert_eq!(truncate_chars("🦀🦀🦀", 2), "🦀🦀…");
        assert_eq!(truncate_chars("🦀🦀", 2), "🦀🦀");
    }

    #[test]
    fn combining_and_ascii_mixed_truncation() {
        // "e\u{301}" is two scalars: 'e' + combining acute.
        assert_eq!(truncate_chars("e\u{301}x", 2), "e\u{301}…");
        assert_eq!(truncate_chars("e\u{301}x", 3), "e\u{301}x");
    }

    #[cfg(unix)]
    #[test]
    fn platform_data_dir_respects_nonempty_xdg() {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                assert_eq!(platform_data_dir(), Some(PathBuf::from(xdg)));
                return;
            }
        }
        // XDG unset/empty: result is HOME-based or None, never XDG-derived.
        match (std::env::var_os("HOME"), platform_data_dir()) {
            (Some(home), Some(dir)) => {
                assert_eq!(dir, PathBuf::from(home).join(".local/share"))
            }
            (None, None) => {}
            (home, dir) => panic!("HOME={home:?} inconsistent with dir={dir:?}"),
        }
    }
}
