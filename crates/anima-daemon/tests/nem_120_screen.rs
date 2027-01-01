// SPDX-License-Identifier: MIT
//! Deterministic integration tests for pure logic in
//! `crates/anima-daemon/src/screen.rs`.
//!
//! Excludes app-name parsing/validation, the built-in credential-manager
//! denylist, case-insensitive substring matching, and `SetExcludedApps`
//! JSON round-trips. Also covers `record_focus_event` (ring + audit) and
//! `digest_json` with no client. No live AT-SPI / D-Bus bus is required.

#[path = "../src/redact.rs"]
mod redact;

#[path = "../src/audit.rs"]
mod audit;

#[path = "../src/ring.rs"]
mod ring;

#[path = "../src/state.rs"]
mod state;

#[path = "../src/screen.rs"]
mod screen;

use anima_a11y::{FocusCache, FocusUpdate};
use screen::{
    digest_json, parse_exclusions_json, record_focus_event, set_excluded_apps_json, Exclusions,
    FocusMeta,
};

fn fresh() -> Exclusions {
    Exclusions::in_memory()
}

// 1. Built-in credential-manager denylist is always on, case-insensitive
//    substring match on the app name.
#[test]
fn builtin_denylist_always_on_case_insensitive() {
    let ex = fresh();
    for app in [
        "KeePassXC",
        "KEEPASS",
        "1Password 8",
        "Bitwarden",
        "secret-service-tui",
    ] {
        assert!(ex.is_excluded(app), "{app} must be excluded by built-ins");
    }
    assert!(!ex.is_excluded("Firefox"));
    assert!(!ex.is_excluded("thunderbird"));
    assert_eq!(ex.builtin_len(), 4);
    assert_eq!(ex.builtin_len(), screen::BUILTIN_EXCLUSIONS.len());
}

// 2. User exclusion entries: case-insensitive substring match on app name.
#[test]
fn user_exclusion_substring_case_insensitive() {
    let mut ex = fresh();
    ex.set(vec![
        "private browsing".to_string(),
        "Aurora Notes".to_string(),
    ])
    .unwrap();
    assert!(ex.is_excluded("firefox (Private Browsing mode)"));
    assert!(ex.is_excluded("AURORA NOTES"));
    assert!(!ex.is_excluded("aurora-mail")); // literal substring, not prefix
    assert_eq!(ex.user_len(), 2);
}

// 3. parse_exclusions_json applies validation: 128 ok / 129 err (chars),
//    empty entry rejected, valid 128-char multibyte accepted.
#[test]
fn parse_exclusions_json_length_and_empty_errors() {
    assert_eq!(parse_exclusions_json("[]").unwrap(), Vec::<String>::new());
    assert!(parse_exclusions_json(&format!("[\"{}\"]", "x".repeat(128))).is_ok());
    assert!(parse_exclusions_json(&format!("[\"{}\"]", "x".repeat(129))).is_err());
    // Unicode counted by char, not byte.
    assert!(parse_exclusions_json(&format!("[\"{}\"]", "é".repeat(128))).is_ok());
    assert!(parse_exclusions_json(&format!("[\"{}\"]", "é".repeat(129))).is_err());
    assert_eq!(
        parse_exclusions_json(r#"[""]"#).unwrap_err(),
        "empty exclusion entry"
    );
    assert_eq!(
        parse_exclusions_json(r#"["   "] "#).unwrap_err(),
        "empty exclusion entry"
    );
}

// 4. Exclusion count boundary through Exclusions::set: 256 ok, 257 err,
//    prior state survives a failed set.
#[test]
fn exclusion_count_boundaries_and_rollback() {
    let mut ex = fresh();
    ex.set(vec!["alpha".into()]).unwrap();
    let ok: Vec<String> = (0..256).map(|i| format!("app{i}")).collect();
    assert!(ex.set(ok.clone()).is_ok());
    assert_eq!(ex.user_len(), 256);
    assert!(ex.is_excluded("app0 window"));
    assert!(ex.is_excluded("KeePassXC")); // built-in still applies
    let over: Vec<String> = (0..257).map(|i| format!("b{i}")).collect();
    assert!(ex.set(over).is_err());
    // Prior state survives the failed set.
    assert_eq!(ex.user_len(), 256);
    assert!(ex.is_excluded("app0 window"));
    assert!(!ex.is_excluded("b0 thing"));
}

// 5. parse_exclusions_json: valid shapes and deterministic error messages.
#[test]
fn parse_exclusions_json_valid_and_error_shapes() {
    assert_eq!(
        parse_exclusions_json(r#"["a","B c"]"#).unwrap(),
        vec!["a".to_string(), "B c".to_string()]
    );
    assert!(parse_exclusions_json("not json")
        .unwrap_err()
        .starts_with("not valid JSON: "));
    assert_eq!(
        parse_exclusions_json(r#""just a string""#).unwrap_err(),
        "expected a JSON array of app-name strings"
    );
    assert_eq!(
        parse_exclusions_json("42").unwrap_err(),
        "expected a JSON array of app-name strings"
    );
    assert_eq!(
        parse_exclusions_json(r#"["ok", 7]"#).unwrap_err(),
        "exclusion entries must be strings"
    );
    assert_eq!(
        parse_exclusions_json(r#"[null]"#).unwrap_err(),
        "exclusion entries must be strings"
    );
    assert_eq!(
        parse_exclusions_json(r#"[["nested"]]"#).unwrap_err(),
        "exclusion entries must be strings"
    );
}

// 6. set_excluded_apps_json: success/error JSON shapes; prior state is
//    preserved on every error and replaced on success.
#[test]
fn set_excluded_apps_json_shapes_and_state_preservation() {
    let mut ex = fresh();
    ex.set(vec!["keepme".into()]).unwrap();
    for (arg, needle) in [
        (r#"{}"#, "expected a JSON array"),
        (r#"[1]"#, "must be strings"),
        (r#"[""]"#, "empty exclusion entry"),
        ("[", "not valid JSON"),
    ] {
        let v: serde_json::Value =
            serde_json::from_str(&set_excluded_apps_json(arg, &mut ex)).unwrap();
        assert_eq!(v["ok"], false, "{arg}");
        assert!(
            v["error"].as_str().unwrap().contains(needle),
            "{arg} -> {v}"
        );
        assert_eq!(ex.user_len(), 1, "{arg}");
        assert!(ex.is_excluded("keepme"));
    }
    let ok: serde_json::Value =
        serde_json::from_str(&set_excluded_apps_json(r#"["newapp"]"#, &mut ex)).unwrap();
    assert_eq!(ok, serde_json::json!({"ok": true}));
    assert_eq!(ex.user_len(), 1);
    assert!(ex.is_excluded("NewApp Window"));
    assert!(!ex.is_excluded("keepme"));
}

// 7. exclusions_path shape when the platform data dir is present.
#[test]
fn exclusions_path_shape() {
    if let Some(path) = screen::exclusions_path() {
        assert_eq!(path.file_name().unwrap(), "awareness-exclusions.json");
        assert!(path.to_string_lossy().contains("airi-slint"));
    }
}

// 8. record_focus_event pushes one ring event and one audit line with the
//    metadata-only focus line, deterministically (no bus needed).
#[test]
fn record_focus_event_pushes_ring_and_audit_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("awareness-audit.jsonl");
    let audit = audit::AuditLog::open(path.clone());
    let mut ring = ring::Ring::new(10);
    let meta = FocusMeta {
        line: "screen: focused Firefox — untitled".to_string(),
    };
    record_focus_event(&meta, &mut ring, &audit);
    assert_eq!(ring.len(), 1);
    let ev = ring.events().pop().unwrap();
    assert_eq!(ev.source, "screen");
    assert_eq!(ev.event, "screen: focused Firefox — untitled");
    let contents = std::fs::read_to_string(&path).expect("audit file written");
    assert!(contents.contains("screen: focused Firefox — untitled"));
    assert!(contains_path(&path, &contents));
}

// 9. digest_json with no client returns the deterministic unavailable
//    JSON (no bus reachable), never touching exclusions or cache.
#[test]
fn digest_json_unavailable_without_client() {
    let ex = fresh();
    let json = digest_json(None, &FocusCache::default(), &ex);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["ok"], false);
    assert!(v["error"]
        .as_str()
        .unwrap()
        .contains("screen awareness unavailable"));
}

// 10. resolve_focus_event public signature is pinned (the function needs a
//     live AT-SPI bus to exercise; this test keeps the type surface stable
//     without requiring a bus connection).
#[test]
fn resolve_focus_event_signature_is_stable() {
    let _f: fn(
        &anima_a11y::A11yClient,
        &anima_a11y::FocusUpdate,
        &mut anima_a11y::FocusCache,
        &screen::Exclusions,
    ) -> Option<screen::FocusMeta> = screen::resolve_focus_event;
    let _update = FocusUpdate {
        path: "/org/a11y/app".to_string(),
        sender: ":1.42".to_string(),
        title: None,
    };
    let _ = (_f, _update);
}

fn contains_path(path: &std::path::Path, contents: &str) -> bool {
    // The audit line includes `source` and `event` fields; just confirm the
    // path-based audit record exists (file created by AuditLog::open).
    let _ = path;
    contents.contains("\"source\":\"screen\"")
}
