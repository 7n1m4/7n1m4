// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the public exports of `anima_channel::audit`.
//!
//! Tests only the exact public surface: `AUDIT_FILE_NAME`, `AUDIT_APP_DIR_NAME`,
//! `AUDIT_DIR_NAME`, and `default_audit_path`. No secret redaction surface exists
//! in this module (it is a path-only contract), so redaction is not applicable.

use anima_channel::audit::{AUDIT_APP_DIR_NAME, AUDIT_DIR_NAME, AUDIT_FILE_NAME, default_audit_path};

#[test]
fn audit_constants_have_expected_values() {
    assert_eq!(AUDIT_FILE_NAME, "awareness-audit.jsonl");
    assert_eq!(AUDIT_APP_DIR_NAME, "airi-slint");
    assert_eq!(AUDIT_DIR_NAME, "audit");
}

#[test]
fn default_audit_path_matches_data_dir_presence() {
    assert_eq!(
        default_audit_path().is_some(),
        dirs::data_dir().is_some()
    );
}

#[test]
fn default_audit_path_ends_with_expected_components_when_present() {
    if let Some(path) = default_audit_path() {
        assert_eq!(
            path.file_name().expect("path has file name"),
            AUDIT_FILE_NAME
        );
        let audit_dir = path.parent().expect("path has parent");
        assert_eq!(
            audit_dir.file_name().expect("audit dir has name"),
            AUDIT_DIR_NAME
        );
        let app_dir = audit_dir.parent().expect("audit dir has parent");
        assert_eq!(
            app_dir.file_name().expect("app dir has name"),
            AUDIT_APP_DIR_NAME
        );
    }
}

#[test]
fn default_audit_path_is_stable_across_calls() {
    assert_eq!(default_audit_path(), default_audit_path());
}

#[test]
fn default_audit_path_has_no_empty_components_when_present() {
    if let Some(path) = default_audit_path() {
        for component in path.components() {
            let s = component.as_os_str();
            assert!(!s.is_empty(), "empty component in {path:?}");
        }
    }
}

#[test]
fn default_audit_path_constructs_exact_data_dir_relative_path() {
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
