// SPDX-License-Identifier: MIT
//! Integration tests for `crates/anima-daemon/src/audit.rs`.
//!
//! `audit` is a private module of the daemon binary (not re-exported by the
//! `anima_daemon` lib), so this test crate mounts `src/audit.rs` (and its
//! dependency `src/redact.rs`) via `#[path]` and exercises only the public
//! exports: `RETENTION_MS`, `default_audit_path`, `now_ms`, `prune_contents`,
//! and `AuditLog::{open, append, prune_on_start}`.
//!
//! Each test uses a unique temp dir under /tmp.

#[path = "../src/redact.rs"]
mod redact;

#[path = "../src/audit.rs"]
mod audit;

use audit::{default_audit_path, now_ms, prune_contents, AuditLog, RETENTION_MS};

use serde_json::Value;
use tempfile::tempdir;

const DAY_MS: u64 = 24 * 3600 * 1000;

// 1. JSONL audit record append: each append writes one redacted JSONL line;
//    successive appends append (preserve) existing content.
#[test]
fn append_writes_one_redacted_jsonl_line_per_call() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("awareness-audit.jsonl");
    let log = AuditLog::open(path.clone());
    log.append("media", "media: Playing", "track changed");
    let contents = std::fs::read_to_string(&path).expect("audit file written");
    let line: Value = serde_json::from_str(contents.trim()).expect("valid jsonl line");
    assert_eq!(line.get("source").and_then(|v| v.as_str()), Some("media"));
    assert_eq!(
        line.get("event").and_then(|v| v.as_str()),
        Some("media: Playing")
    );
    assert_eq!(
        line.get("detail").and_then(|v| v.as_str()),
        Some("track changed")
    );
    assert!(line.get("ts_ms").and_then(|v| v.as_u64()).is_some());
    // second append appends a second line (preserves the first)
    log.append("power", "power: on AC", "");
    let contents = std::fs::read_to_string(&path).expect("audit file written");
    assert_eq!(contents.lines().count(), 2);
}

// 2. Secret redaction: secrets in both `event` and `detail` are redacted
//    before the bytes hit disk; `***` appears in their place.
#[test]
fn append_redacts_secrets_in_event_and_detail() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("awareness-audit.jsonl");
    let log = AuditLog::open(path.clone());
    log.append(
        "media",
        "media: sk-ant-abc123 apiKey=supersecretvalue123",
        "resumed with Bearer eyJhbGciOi123",
    );
    let contents = std::fs::read_to_string(&path).expect("audit file written");
    for secret in ["sk-ant-abc123", "supersecretvalue123", "eyJhbGciOi123"] {
        assert!(!contents.contains(secret), "secret leaked: {secret}");
    }
    assert!(contents.contains("***"));
    let line: Value = serde_json::from_str(contents.trim()).expect("valid jsonl line");
    let event = line.get("event").and_then(|v| v.as_str()).unwrap();
    let detail = line.get("detail").and_then(|v| v.as_str()).unwrap();
    assert!(!event.contains("sk-ant-abc123"));
    assert!(!event.contains("supersecretvalue123"));
    assert!(!detail.contains("eyJhbGciOi123"));
}

// 3. Read-back / prune retention: prune drops aged lines and read-back
//    reflects the pruned file; a second prune is a no-op.
#[test]
fn prune_on_start_read_back_keeps_fresh_drops_old() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("awareness-audit.jsonl");
    let now = 1_800_000_000_000u64;
    let eight_days = now - 8 * DAY_MS;
    std::fs::write(
        &path,
        format!(
            "{{\"ts_ms\":{eight_days},\"source\":\"media\",\"event\":\"old\",\"detail\":\"\"}}\n\
             {{\"ts_ms\":{now},\"source\":\"media\",\"event\":\"fresh\",\"detail\":\"\"}}\n"
        ),
    )
    .expect("seed");
    let log = AuditLog::open(path.clone());
    assert_eq!(log.prune_on_start(now), 1);
    let kept = std::fs::read_to_string(&path).expect("read back");
    assert!(!kept.contains("\"old\""));
    assert!(kept.contains("\"fresh\""));
    // Second prune is a no-op.
    assert_eq!(log.prune_on_start(now), 0);
}

// 4. Empty / corrupt line tolerance: malformed JSON, blank lines, lines with
//    no ts_ms, and future timestamps survive prune untouched; only genuinely
//    aged numeric-timestamp lines are dropped.
#[test]
fn prune_tolerates_empty_and_corrupt_lines() {
    let now = 1_800_000_000_000u64;
    let old = now - 30 * DAY_MS;
    let future = now + 10 * DAY_MS;
    let contents = format!(
        "{{not json}}\n\n\
         {{\"source\":\"media\",\"event\":\"no ts\"}}\n\
         {{\"ts_ms\":{old},\"event\":\"numeric-old\"}}\n\
         {{\"ts_ms\":{future},\"event\":\"numeric-future\"}}\n"
    );
    let (kept, dropped) = prune_contents(&contents, now);
    assert_eq!(dropped, 1); // only the 30-day-old numeric line
    assert!(kept.contains("{not json}"));
    assert!(kept.contains("no ts"));
    assert!(kept.contains("numeric-future"));
    assert!(!kept.contains("numeric-old"));
}

// 5. Prune rewrite: tmp+rename leaves no `.prune-tmp` behind and preserves
//    order of surviving lines.
#[test]
fn prune_rewrite_leaves_no_tmp_and_preserves_order() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("awareness-audit.jsonl");
    let now = 1_800_000_000_000u64;
    let old = now - 8 * DAY_MS;
    std::fs::write(
        &path,
        format!(
            "{{\"ts_ms\":{old},\"source\":\"media\",\"event\":\"b\",\"detail\":\"\"}}\n\
             {{\"ts_ms\":{now},\"source\":\"power\",\"event\":\"a\",\"detail\":\"\"}}\n"
        ),
    )
    .expect("seed");
    let log = AuditLog::open(path.clone());
    assert_eq!(log.prune_on_start(now), 1);
    assert!(!path.with_extension("jsonl.prune-tmp").exists());
    let kept = std::fs::read_to_string(&path).expect("read back");
    let lines: Vec<&str> = kept.lines().collect();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("\"a\""));
}

// 6. `now_ms` plausibility and the `RETENTION_MS` constant; `default_audit_path`
//    shape when the platform data dir is present.
#[test]
fn now_ms_plausible_and_retention_constant() {
    let before = now_ms();
    let after = now_ms();
    assert!(before > 1_000_000_000_000, "before={before}");
    assert!(after >= before, "{after} < {before}");
    assert!(after < 3_000_000_000_000, "after={after}");
    assert_eq!(RETENTION_MS, 7 * DAY_MS);
    if let Some(p) = default_audit_path() {
        assert_eq!(p.file_name().unwrap(), "awareness-audit.jsonl");
    }
}
