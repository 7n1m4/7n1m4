// SPDX-License-Identifier: MIT
//! Deterministic integration tests for the public API of
//! `anima_core::single_instance`. Uses only exported items and unique temp
//! dirs under the system temp dir (`/tmp` on Linux) for isolation.

use anima_core::single_instance::{acquire, default_lock_dir, SingleInstanceError, LOCK_FILE_NAME};
use std::fs;
use std::path::Path;

use dirs::data_dir;

fn new_dir(label: &str) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(label)
        .tempdir()
        .expect("failed to create isolated temp dir")
}

#[test]
fn acquire_fresh_writes_current_pid_and_guard_path() {
    let dir = new_dir("nem100-fresh");
    let guard = acquire(dir.path()).expect("acquire fresh lock");

    assert!(guard.path().exists());
    assert_eq!(guard.path().file_name().unwrap(), LOCK_FILE_NAME);
    assert!(guard.path().starts_with(dir.path()));

    let contents = fs::read_to_string(guard.path()).unwrap();
    assert_eq!(contents.trim(), std::process::id().to_string());
}

#[test]
fn second_acquire_rejected_with_pid_and_path() {
    let dir = new_dir("nem100-second");
    let guard = acquire(dir.path()).expect("first acquire");
    let lock_path = guard.path().to_path_buf();

    match acquire(dir.path()) {
        Err(SingleInstanceError::AlreadyRunning { pid, lock_path: lp }) => {
            assert_eq!(pid, std::process::id());
            assert_eq!(lp, lock_path);
        }
        other => panic!("expected AlreadyRunning, got {other:?}"),
    }

    // The original guard still holds the lock; its file is untouched.
    assert!(lock_path.exists());
}

#[test]
fn drop_releases_lock_then_reacquire_succeeds() {
    let dir = new_dir("nem100-drop");
    let lock_path = dir.path().join(LOCK_FILE_NAME);

    {
        let _guard = acquire(dir.path()).expect("acquire");
        assert!(lock_path.exists());
    }
    assert!(
        !lock_path.exists(),
        "dropping the guard must remove the lock file"
    );

    let guard = acquire(dir.path()).expect("reacquire after release");
    assert!(guard.path().exists());
    let contents = fs::read_to_string(guard.path()).unwrap();
    assert_eq!(contents.trim(), std::process::id().to_string());
}

#[test]
fn stale_lock_with_dead_pid_is_recovered() {
    if !Path::new("/proc").is_dir() {
        return; // stale recovery is provable only where /proc exists
    }
    let dir = new_dir("nem100-stale");
    let lock_path = dir.path().join(LOCK_FILE_NAME);
    // pid 0 has no /proc entry on Linux, so it is provably dead.
    fs::write(&lock_path, "0\n").expect("write dead-pid lock");

    let guard = acquire(dir.path()).expect("acquire over stale lock");
    assert_eq!(guard.path(), lock_path);
    let contents = fs::read_to_string(guard.path()).unwrap();
    assert_eq!(contents.trim(), std::process::id().to_string());

    drop(guard);
    assert!(
        !lock_path.exists(),
        "dropping the replacement lock removes it"
    );

    // Recovery happens only for a provably dead pid: an ambiguous lock stays
    // put and reports AlreadyRunning with pid 0 instead of being reclaimed.
    fs::write(&lock_path, "not-a-pid").expect("write ambiguous lock");
    match acquire(dir.path()) {
        Err(SingleInstanceError::AlreadyRunning { pid, lock_path: lp }) => {
            assert_eq!(pid, 0);
            assert_eq!(lp, lock_path);
        }
        other => panic!("expected AlreadyRunning(pid 0), got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), "not-a-pid");
    fs::remove_file(&lock_path).expect("cleanup");
}

#[test]
fn unparseable_lock_fails_safe_with_pid_zero() {
    let dir = new_dir("nem100-unparseable");
    let lock_path = dir.path().join(LOCK_FILE_NAME);
    fs::write(&lock_path, "not-a-pid").expect("write unparseable lock");

    match acquire(dir.path()) {
        Err(SingleInstanceError::AlreadyRunning { pid, lock_path: lp }) => {
            assert_eq!(pid, 0);
            assert_eq!(lp, lock_path);
        }
        other => panic!("expected AlreadyRunning(pid 0), got {other:?}"),
    }

    // Fail-safe path must not overwrite the existing unreadable lock.
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), "not-a-pid");
}

#[test]
fn separate_dirs_can_each_acquire_independently() {
    let dir_a = new_dir("nem100-dir-a");
    let dir_b = new_dir("nem100-dir-b");

    let guard_a = acquire(dir_a.path()).expect("acquire lock a");
    let guard_b = acquire(dir_b.path()).expect("acquire lock b");

    assert_ne!(guard_a.path(), guard_b.path());
    assert!(guard_a.path().exists());
    assert!(guard_b.path().exists());

    drop(guard_a);
    drop(guard_b);
    assert!(!dir_a.path().join(LOCK_FILE_NAME).exists());
    assert!(!dir_b.path().join(LOCK_FILE_NAME).exists());
}

#[test]
fn default_lock_dir_is_airi_slint_under_temp_dir() {
    let dir = default_lock_dir();
    assert_eq!(dir.file_name().unwrap(), "airi-slint");
    let expected = data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("airi-slint");
    assert_eq!(dir, expected);

    // Acquisition really uses that leaf name, and a second application launch
    // against the same resolved directory is refused rather than ignored.
    let root = new_dir("nem100-default");
    let shared = root.path().join("airi-slint");
    let guard = acquire(&shared).expect("acquire under the resolved default dir");
    assert_eq!(guard.path(), shared.join(LOCK_FILE_NAME));
    let expected_lock = guard.path().to_path_buf();
    match acquire(&shared) {
        Err(SingleInstanceError::AlreadyRunning { pid, lock_path }) => {
            assert_eq!(pid, std::process::id());
            assert_eq!(lock_path, expected_lock);
        }
        other => panic!("expected AlreadyRunning, got {other:?}"),
    }
    drop(guard);
    assert!(!shared.join(LOCK_FILE_NAME).exists());
}
