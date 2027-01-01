// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `anima_channel::audit`'s public path
//! contract: `AUDIT_FILE_NAME`, `AUDIT_APP_DIR_NAME`, `AUDIT_DIR_NAME`, and
//! `default_audit_path()`.
//!
//! `anima_channel::audit` is a path-only contract (see src/audit.rs): it
//! exposes constants and `default_audit_path()` but no audit log writing,
//! secret redaction, rotation/truncation, or reload boundary surface. Those
//! live in `anima-daemon::audit`. These tests therefore verify the path
//! contract deterministically, using `tempfile` where a stand-in data dir is
//! useful, without depending on the mutable platform data dir.

use std::path::Component;

use anima_channel::audit::{
    default_audit_path, AUDIT_APP_DIR_NAME, AUDIT_DIR_NAME, AUDIT_FILE_NAME,
};
use tempfile::tempdir;

#[test]
fn audit_constants_have_expected_values() {
    assert_eq!(AUDIT_FILE_NAME, "awareness-audit.jsonl");
    assert_eq!(AUDIT_APP_DIR_NAME, "airi-slint");
    assert_eq!(AUDIT_DIR_NAME, "audit");
}

#[test]
fn audit_constants_are_non_empty_and_separator_free() {
    for s in [AUDIT_FILE_NAME, AUDIT_APP_DIR_NAME, AUDIT_DIR_NAME] {
        assert!(!s.is_empty(), "audit constant must be non-empty");
        assert!(
            !s.contains('/'),
            "audit constant must not contain '/': {s:?}"
        );
        assert!(
            !s.contains('\\'),
            "audit constant must not contain backslash: {s:?}"
        );
    }
}

#[test]
fn audit_file_name_is_jsonl_extension() {
    assert!(AUDIT_FILE_NAME.ends_with(".jsonl"));
}

#[test]
fn default_audit_path_matches_data_dir_presence() {
    assert_eq!(default_audit_path().is_some(), dirs::data_dir().is_some());
}

#[test]
fn default_audit_path_is_stable_across_calls() {
    assert_eq!(default_audit_path(), default_audit_path());
}

#[test]
fn default_audit_path_ends_with_expected_components_when_present() {
    if let Some(path) = default_audit_path() {
        assert_eq!(path.file_name().expect("file name"), AUDIT_FILE_NAME);
        let audit_dir = path.parent().expect("audit dir parent");
        assert_eq!(
            audit_dir.file_name().expect("audit dir name"),
            AUDIT_DIR_NAME
        );
        let app_dir = audit_dir.parent().expect("app dir parent");
        assert_eq!(
            app_dir.file_name().expect("app dir name"),
            AUDIT_APP_DIR_NAME
        );
    }
}

#[test]
fn default_audit_path_constructs_exact_data_dir_relative_path_when_present() {
    if let Some(path) = default_audit_path() {
        let data_dir = dirs::data_dir().expect("data dir present when path is Some");
        assert_eq!(
            path,
            data_dir
                .join(AUDIT_APP_DIR_NAME)
                .join(AUDIT_DIR_NAME)
                .join(AUDIT_FILE_NAME)
        );
    }
}

#[test]
fn default_audit_path_has_no_empty_components_when_present() {
    if let Some(path) = default_audit_path() {
        for component in path.components() {
            assert!(
                !component.as_os_str().is_empty(),
                "empty component in {path:?}"
            );
        }
    }
}

#[test]
fn default_audit_path_is_absolute_when_present() {
    if let Some(path) = default_audit_path() {
        assert!(path.is_absolute(), "audit path must be absolute: {path:?}");
    }
}

#[test]
fn audit_path_is_exactly_three_components_below_data_dir_when_present() {
    if let Some(path) = default_audit_path() {
        let data_dir = dirs::data_dir().expect("data dir present when path is Some");
        let diff = path
            .strip_prefix(&data_dir)
            .expect("audit path must be under data dir");
        let comps: Vec<Component> = diff.components().collect();
        assert_eq!(
            comps.len(),
            3,
            "expected exactly 3 components below data dir (app/audit/file), got {comps:?}"
        );
    }
}

#[test]
fn audit_path_structure_matches_temp_dir_stand_in() {
    // A temp dir stands in for the platform data dir to verify the path
    // building contract is deterministic and independent of the environment.
    let tmp = tempdir().expect("temp dir created");
    let expected = tmp
        .path()
        .join(AUDIT_APP_DIR_NAME)
        .join(AUDIT_DIR_NAME)
        .join(AUDIT_FILE_NAME);
    assert_eq!(expected.file_name().expect("file name"), AUDIT_FILE_NAME);
    assert_eq!(
        expected
            .parent()
            .expect("audit dir parent")
            .file_name()
            .expect("audit dir name"),
        AUDIT_DIR_NAME
    );
    assert_eq!(
        expected
            .parent()
            .and_then(|p| p.parent())
            .expect("app dir parent")
            .file_name()
            .expect("app dir name"),
        AUDIT_APP_DIR_NAME
    );
    assert!(!expected.exists(), "stand-in audit path must not pre-exist");
    tmp.close().expect("temp dir removed");
}
