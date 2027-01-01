// SPDX-License-Identifier: MIT
//! Append-only audit JSONL at `<data_dir>/airi-slint/audit/awareness-audit.jsonl`.
//!
//! - every arm/disarm/observed event is one line;
//! - `event` and `detail` are redacted (see [`crate::redact`]) before they are
//!   written;
//! - on startup the file is pruned to a 7-day retention window;
//! - lines that cannot be aged (malformed JSON, no numeric `ts_ms`, or a
//!   timestamp in the future) survive prune untouched — never silently lost;
//! - the only file write outside append is the prune rewrite, done via
//!   write-tmp-then-rename inside the same audit directory.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::redact::redact;

pub const RETENTION_MS: u64 = 7 * 24 * 3600 * 1000; // hardcoded 7 days (spec)
                                                    // The path contract lives in `airi-channel::audit` so thin clients (e.g. the
                                                    // Slint shell) tail-read and archive the same file. Re-exported here so
                                                    // existing daemon call sites keep working unchanged.
pub use anima_channel::audit::default_audit_path;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Pure prune: returns (kept_contents, dropped_count). The rewrite decision
/// lives in [`AuditLog::prune_on_start`] so tests exercise everything.
pub fn prune_contents(contents: &str, now_ms: u64) -> (String, u64) {
    let mut kept = String::with_capacity(contents.len());
    let mut dropped = 0u64;
    for line in contents.lines() {
        if line.trim().is_empty() {
            // Blank lines are not audit records; treat as malformed and keep
            // them verbatim rather than silently editing the user's log.
            kept.push_str(line);
            kept.push('\n');
            continue;
        }
        let aged_out = match serde_json::from_str::<serde_json::Value>(line) {
            Ok(v) => match v.get("ts_ms").and_then(|t| t.as_u64()) {
                Some(ts) => now_ms > ts.saturating_add(RETENTION_MS),
                // Valid JSON but no usable timestamp: cannot age it, keep it.
                None => false,
            },
            // Malformed: survives prune untouched (spec §F rail 3, honest).
            Err(_) => false,
        };
        if aged_out {
            dropped += 1;
        } else {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    (kept, dropped)
}

pub struct AuditLog {
    path: PathBuf,
    enabled: bool,
}

// Check the opened file, since archiving or pruning can replace the path
// between appends. Never write sensitive records if tightening fails.
fn open_private(path: &std::path::Path, append: bool) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata()?.permissions().mode() & 0o7777 != 0o600 {
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(file)
}

impl AuditLog {
    /// Open (creating the audit directory). Never fails hard; on any error
    /// the log is disabled and the daemon keeps running with `eprintln` notes.
    pub fn open(path: PathBuf) -> Self {
        match path.parent().map(fs::create_dir_all) {
            Some(Ok(())) => AuditLog {
                path,
                enabled: true,
            },
            other => {
                eprintln!(
                    "airi-daemon: audit disabled: cannot create audit dir for {path:?}: {other:?}"
                );
                AuditLog {
                    path,
                    enabled: false,
                }
            }
        }
    }

    /// Append one redacted line. Redaction happens here, unconditionally,
    /// before the bytes hit disk — callers cannot bypass it.
    pub fn append(&self, source: &str, event: &str, detail: &str) {
        if !self.enabled {
            return;
        }
        let line = serde_json::json!({
            "ts_ms": now_ms(),
            "source": source,
            "event": redact(event),
            "detail": redact(detail),
        });
        let mut f = match open_private(&self.path, true) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("airi-daemon: audit append failed for {:?}: {e}", self.path);
                return;
            }
        };
        let bytes = format!("{line}\n");
        if let Err(e) = f.write_all(bytes.as_bytes()) {
            eprintln!("airi-daemon: audit append failed for {:?}: {e}", self.path);
        }
    }

    /// Prune the log to the retention window. Returns the number of lines
    /// dropped. `now_ms` is injectable so tests can time-travel.
    pub fn prune_on_start(&self, now_ms: u64) -> u64 {
        if !self.enabled {
            return 0;
        }
        let contents = match fs::read_to_string(&self.path) {
            Ok(c) => c,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return 0, // first run
            Err(e) => {
                eprintln!(
                    "airi-daemon: audit prune skipped: cannot read {:?}: {e}",
                    self.path
                );
                return 0;
            }
        };
        let (kept, dropped) = prune_contents(&contents, now_ms);
        if dropped == 0 {
            return 0;
        }
        // Rewrite via tmp + rename inside the audit dir (same filesystem).
        // tmp is tightened to 0600 before the rename so the renamed log
        // never widens the permission window.
        let tmp = self.path.with_extension("jsonl.prune-tmp");
        let write_result = (|| -> io::Result<()> {
            open_private(&tmp, false)?.write_all(kept.as_bytes())?;
            fs::rename(&tmp, &self.path)
        })();
        match write_result {
            Ok(()) => dropped,
            Err(e) => {
                eprintln!(
                    "airi-daemon: audit prune rewrite failed for {:?}: {e}",
                    self.path
                );
                let _ = fs::remove_file(&tmp);
                0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY_MS: u64 = 24 * 3600 * 1000;

    #[test]
    fn prune_drops_eight_day_old_keeps_six_day_old() {
        let now = 1_800_000_000_000u64;
        let eight_days = now - 8 * DAY_MS;
        let six_days = now - 6 * DAY_MS;
        let contents = format!(
            "{{\"ts_ms\":{eight_days},\"source\":\"media\",\"event\":\"media: Playing\",\"detail\":\"\"}}\n\
             {{\"ts_ms\":{six_days},\"source\":\"power\",\"event\":\"power: on AC\",\"detail\":\"\"}}\n"
        );
        let (kept, dropped) = prune_contents(&contents, now);
        assert_eq!(dropped, 1);
        assert!(!kept.contains("media: Playing"));
        assert!(kept.contains("power: on AC"));
    }

    #[test]
    fn malformed_line_survives_prune_untouched() {
        let now = 1_800_000_000_000u64;
        let eight_days = now - 8 * DAY_MS;
        let malformed = "{not json at all,,,";
        let contents = format!(
            "{malformed}\n{{\"ts_ms\":{eight_days},\"source\":\"media\",\"event\":\"media: Stopped\",\"detail\":\"\"}}\n"
        );
        let (kept, dropped) = prune_contents(&contents, now);
        assert_eq!(dropped, 1);
        assert!(kept.contains(malformed));
    }

    #[test]
    fn line_without_ts_and_future_ts_survive() {
        let now = 1_800_000_000_000u64;
        let future = now + 10 * DAY_MS;
        let contents = format!(
            "{{\"source\":\"media\",\"event\":\"no ts\"}}\n\
             {{\"ts_ms\":{future},\"source\":\"media\",\"event\":\"future\",\"detail\":\"\"}}\n"
        );
        let (kept, dropped) = prune_contents(&contents, now);
        assert_eq!(dropped, 0);
        assert!(kept.contains("no ts"));
        assert!(kept.contains("future"));
    }

    #[test]
    fn exactly_seven_days_old_is_kept() {
        let now = 1_800_000_000_000u64;
        let boundary = now - RETENTION_MS;
        let contents =
            format!("{{\"ts_ms\":{boundary},\"source\":\"network\",\"event\":\"network: online\",\"detail\":\"\"}}\n");
        let (_kept, dropped) = prune_contents(&contents, now);
        assert_eq!(dropped, 0);
    }

    #[test]
    fn one_ms_past_retention_boundary_is_dropped() {
        let now = 1_800_000_000_000u64;
        let past_boundary = now - RETENTION_MS - 1;
        let contents =
            format!(
                "{{\"ts_ms\":{past_boundary},\"source\":\"network\",\"event\":\"network: online\",\"detail\":\"\"}}\n"
            );
        let (kept, dropped) = prune_contents(&contents, now);
        assert_eq!(dropped, 1);
        assert!(!kept.contains("network: online"));
    }

    #[test]
    fn append_redacts_before_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("awareness-audit.jsonl");
        let log = AuditLog::open(path.clone());
        log.append(
            "media",
            "media: Playing",
            "resumed with Bearer supersecretvalue123",
        );
        let contents = fs::read_to_string(&path).expect("audit file written");
        assert!(
            !contents.contains("supersecretvalue123"),
            "secret leaked into audit log"
        );
        assert!(contents.contains("resumed with ***"));
    }

    #[test]
    fn append_redacts_event_and_detail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("awareness-audit.jsonl");
        let log = AuditLog::open(path.clone());
        // Both free-form fields carry a sk- key and an apiKey value. Redaction
        // must apply to each field, not just `detail` (regression for F4).
        let secret_event = "media: sk-ant-abc123 apiKey=supersecretvalue123";
        log.append("media", secret_event, secret_event);

        let contents = fs::read_to_string(&path).expect("audit file written");
        assert!(
            !contents.contains("sk-ant-abc123"),
            "sk key leaked into audit log: {contents}"
        );
        assert!(
            !contents.contains("supersecretvalue123"),
            "apiKey value leaked into audit log: {contents}"
        );
        let line: serde_json::Value =
            serde_json::from_str(contents.trim()).expect("valid jsonl line");
        let event = line.get("event").and_then(|v| v.as_str()).unwrap();
        let detail = line.get("detail").and_then(|v| v.as_str()).unwrap();
        for (field, value) in [("event", event), ("detail", detail)] {
            assert!(!value.contains("sk-ant-abc123"), "{field} leaked sk key");
            assert!(
                !value.contains("supersecretvalue123"),
                "{field} leaked apiKey value"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn append_tightens_each_replacement_and_leaves_archived_log_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        let archived = dir.path().join("archived.jsonl");
        let log = AuditLog::open(path.clone());
        for generation in 0..2 {
            if generation == 1 {
                fs::rename(&path, &archived).unwrap();
            }
            fs::write(&path, "").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            for _ in 0..2 {
                log.append("focus", "changed", "");
                let mode = fs::metadata(&path).unwrap().permissions().mode();
                assert_eq!(mode & 0o7777, 0o600);
            }
        }
        for file in [path, archived] {
            assert_eq!(fs::read_to_string(file).unwrap().lines().count(), 2);
        }
    }

    #[test]
    fn audit_file_is_owner_only_after_append_and_prune() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("awareness-audit.jsonl");
        // Pre-existing 0644 log: append must tighten it in place.
        fs::write(&path, "{}\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let log = AuditLog::open(path.clone());
        log.append("media", "media: Playing", "hello");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "append must tighten a pre-existing 0644 log");

        // Prune rewrite: tmp is tightened before the rename.
        let now = 1_800_000_000_000u64;
        let eight_days = now - 8 * DAY_MS;
        fs::write(
            &path,
            format!("{{\"ts_ms\":{eight_days},\"source\":\"media\",\"event\":\"old\",\"detail\":\"\"}}\n{{\"ts_ms\":{now},\"source\":\"media\",\"event\":\"fresh\",\"detail\":\"\"}}\n"),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(log.prune_on_start(now), 1);
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "prune rewrite must not widen the log");
    }

    #[test]
    fn prune_on_start_roundtrip_drops_old_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("awareness-audit.jsonl");
        let now = 1_800_000_000_000u64;
        let eight_days = now - 8 * DAY_MS;
        fs::write(
            &path,
            format!("{{\"ts_ms\":{eight_days},\"source\":\"media\",\"event\":\"old\",\"detail\":\"\"}}\n{{\"ts_ms\":{now},\"source\":\"media\",\"event\":\"fresh\",\"detail\":\"\"}}\n"),
        )
        .expect("seed");
        let log = AuditLog::open(path.clone());
        let dropped = log.prune_on_start(now);
        assert_eq!(dropped, 1);
        let kept = fs::read_to_string(&path).expect("read back");
        assert!(!kept.contains("\"old\""));
        assert!(kept.contains("\"fresh\""));
        // Second prune is a no-op.
        assert_eq!(log.prune_on_start(now), 0);
    }
}

#[cfg(test)]
mod tdd_w061_tests {
    use super::*;

    const DAY_MS_W061: u64 = 24 * 3600 * 1000;

    #[test]
    fn now_ms_is_plausible_and_non_decreasing_w061() {
        let before = now_ms();
        let after = now_ms();
        assert!(before > 1_000_000_000_000, "before={before}");
        assert!(after >= before, "{after} < {before}");
        // Sanity upper bound: not far-future garbage (2026-12-16 ~1.79e12)
        assert!(after < 3_000_000_000_000, "after={after}");
    }

    #[test]
    fn retention_constant_is_seven_days_w061() {
        assert_eq!(RETENTION_MS, 7 * DAY_MS_W061);
        assert!(default_audit_path().is_some());
    }

    #[test]
    fn prune_empty_and_blank_only_contents_w061() {
        let (kept, dropped) = prune_contents("", 1_800_000_000_000);
        assert_eq!(kept, "");
        assert_eq!(dropped, 0);
        let (kept, dropped) = prune_contents("\n  \n", 1_800_000_000_000);
        assert_eq!(kept, "\n  \n");
        assert_eq!(dropped, 0);
    }

    #[test]
    fn prune_non_numeric_ts_lines_survive_w061() {
        let now = 1_800_000_000_000u64;
        let old = now - 30 * DAY_MS_W061;
        let contents = format!(
            "{{\"ts_ms\":\"{old}\",\"event\":\"string-ts\"}}\n\
             {{\"ts_ms\":-5,\"event\":\"neg-ts\"}}\n\
             {{\"ts_ms\":1.5,\"event\":\"float-ts\"}}\n\
             {{\"ts_ms\":null,\"event\":\"null-ts\"}}\n\
             {{\"ts_ms\":{old},\"event\":\"numeric-old\"}}\n"
        );
        let (kept, dropped) = prune_contents(&contents, now);
        assert_eq!(dropped, 1);
        for ev in ["string-ts", "neg-ts", "float-ts", "null-ts"] {
            assert!(kept.contains(ev), "missing {ev} in {kept}");
        }
        assert!(!kept.contains("numeric-old"));
        assert_eq!(kept.lines().count(), 4);
    }

    #[test]
    fn prune_non_object_json_lines_survive_w061() {
        let contents = "123\n\"hello\"\n[1,2]\nnull\ntrue\n";
        let (kept, dropped) = prune_contents(contents, u64::MAX);
        assert_eq!(dropped, 0);
        assert_eq!(kept, contents);
    }

    #[test]
    fn prune_saturating_near_u64_max_w061() {
        // ts near MAX: ts+RETENTION would wrap without saturating_add.
        let contents = format!(
            "{{\"ts_ms\":{},\"event\":\"max\"}}\n{{\"ts_ms\":0,\"event\":\"epoch\"}}\n",
            u64::MAX
        );
        let (kept, dropped) = prune_contents(&contents, u64::MAX);
        assert_eq!(dropped, 1, "only epoch line aged out: {kept}");
        assert!(kept.contains("max"));
        assert!(!kept.contains("epoch"));
    }

    #[test]
    fn prune_preserves_order_and_no_trailing_newline_input_w061() {
        let now = 1_800_000_000_000u64;
        let old = now - 9 * DAY_MS_W061;
        let contents = format!(
            "{{\"ts_ms\":{now},\"event\":\"a\"}}\n{{\"ts_ms\":{old},\"event\":\"b\"}}\n{{\"ts_ms\":{now},\"event\":\"c\"}}"
        );
        let (kept, dropped) = prune_contents(&contents, now);
        assert_eq!(dropped, 1);
        let events: Vec<&str> = kept.lines().collect();
        assert_eq!(events.len(), 2);
        assert!(events[0].contains("\"a\"") && events[1].contains("\"c\""));
        assert!(kept.ends_with('\n'));
    }

    #[test]
    fn open_disabled_when_parent_is_file_w061() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("blocker");
        fs::write(&blocker, "x").unwrap();
        let log = AuditLog::open(blocker.join("audit.jsonl"));
        assert!(!log.enabled);
        // append/prune on disabled log are no-ops (no panic, no file)
        log.append("s", "e", "d");
        assert_eq!(log.prune_on_start(1_800_000_000_000), 0);
        assert!(!blocker.join("audit.jsonl").exists());
    }

    #[test]
    fn open_creates_nested_audit_dir_w061() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b/c/audit.jsonl");
        let log = AuditLog::open(path.clone());
        assert!(log.enabled);
        assert!(dir.path().join("a/b/c").is_dir());
        log.append("src", "evt", "det");
        let v: serde_json::Value =
            serde_json::from_str(fs::read_to_string(&path).unwrap().trim()).unwrap();
        assert_eq!(v["source"], "src");
        assert_eq!(v["event"], "evt");
        assert_eq!(v["detail"], "det");
        assert!(v["ts_ms"].as_u64().unwrap() > 0);
    }

    #[test]
    fn append_disabled_log_writes_nothing_w061() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nope.jsonl");
        let log = AuditLog {
            path: path.clone(),
            enabled: false,
        };
        log.append("s", "e", "d");
        assert!(!path.exists());
    }

    #[test]
    fn append_to_unwritable_path_does_not_panic_w061() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("blocker");
        fs::write(&blocker, "x").unwrap();
        // enabled=true but open_private will fail (parent is a file)
        let log = AuditLog {
            path: blocker.join("audit.jsonl"),
            enabled: true,
        };
        log.append("s", "e", "d");
        assert!(!blocker.join("audit.jsonl").exists());
    }

    #[test]
    fn prune_on_start_notfound_returns_zero_w061() {
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::open(dir.path().join("missing.jsonl"));
        assert_eq!(log.prune_on_start(1_800_000_000_000), 0);
        assert!(!dir.path().join("missing.jsonl").exists());
    }

    #[test]
    fn prune_on_start_when_path_is_directory_returns_zero_w061() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("adir");
        fs::create_dir(&sub).unwrap();
        let log = AuditLog::open(sub.clone());
        // read_to_string on a dir errors (not NotFound) -> 0, dir untouched
        assert_eq!(log.prune_on_start(1_800_000_000_000), 0);
        assert!(sub.is_dir());
    }

    #[test]
    fn prune_on_start_no_drops_leaves_file_untouched_w061() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audit.jsonl");
        let now = 1_800_000_000_000u64;
        let fresh = format!("{{\"ts_ms\":{now},\"event\":\"fresh\"}}\n");
        fs::write(&path, &fresh).unwrap();
        let log = AuditLog::open(path.clone());
        assert_eq!(log.prune_on_start(now), 0);
        assert_eq!(fs::read_to_string(&path).unwrap(), fresh);
        // no prune-tmp left behind
        assert!(!path.with_extension("jsonl.prune-tmp").exists());
    }

    #[cfg(unix)]
    #[test]
    fn open_private_append_preserves_and_truncate_clears_w061() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.jsonl");
        fs::write(&path, "seed\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        {
            let mut f = open_private(&path, true).unwrap();
            f.write_all(b"more\n").unwrap();
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "seed\nmore\n");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            0o600
        );
        {
            let mut f = open_private(&path, false).unwrap();
            f.write_all(b"only\n").unwrap();
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "only\n");
    }

    #[cfg(unix)]
    #[test]
    fn open_private_creates_new_file_0600_w061() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new.jsonl");
        let _f = open_private(&path, true).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            0o600
        );
    }

    #[test]
    fn open_private_missing_parent_is_error_w061() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("no-such-dir/x.jsonl");
        let err = open_private(&path, true).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }
}
