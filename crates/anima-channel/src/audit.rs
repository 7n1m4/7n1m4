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
