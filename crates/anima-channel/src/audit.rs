// SPDX-License-Identifier: MIT
//! Shared audit-log contract for the awareness daemon.
//!
//! The daemon appends to the audit file below. This module is the single
//! source of truth for the file name and its data-dir-relative location —
//! change it here, never in one consumer.

use std::path::PathBuf;

/// File name of the append-only audit JSONL.
pub const AUDIT_FILE_NAME: &str = "awareness-audit.jsonl";
/// App namespace directory under the platform data dir.
pub const AUDIT_APP_DIR_NAME: &str = "airi-slint";
/// Directory holding the audit file.
pub const AUDIT_DIR_NAME: &str = "audit";

/// `<data_dir>/airi-slint/audit/awareness-audit.jsonl`.
pub fn default_audit_path() -> Option<PathBuf> {
    dirs::data_dir().map(|d| {
        d.join(AUDIT_APP_DIR_NAME)
            .join(AUDIT_DIR_NAME)
            .join(AUDIT_FILE_NAME)
    })
}

#[cfg(test)]
mod tdd_w121_tests {
    use super::*;

    #[test]
    fn constants_have_expected_values() {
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
    fn default_audit_path_ends_with_app_audit_and_file_when_present() {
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
            // Path is rooted under the platform data dir by construction.
            let data_dir = dirs::data_dir().expect("data dir present when path is Some");
            assert!(
                path.starts_with(&data_dir),
                "path {path:?} should start with data_dir {data_dir:?}"
            );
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
}
