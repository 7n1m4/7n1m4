// SPDX-License-Identifier: MIT
//! Deterministic edge-case tests for `logging.rs`.
//!
//! `logging.rs` is a private module of `main.rs`; it is not re-exported from
//! `lib.rs`, so it is pulled in via `#[path]` and only its public surface is
//! exercised: the single `pub fn init()` entry point (there are no public
//! formatting or redaction helpers).
//!
//! `init()` reads `RUST_LOG` through `EnvFilter::try_from_default_env()` and
//! falls back to `EnvFilter::new("info")` on any error (unset / empty /
//! invalid). It installs via `tracing_subscriber::try_init()`, which is
//! process-global: the first call wins and every later call is a silent no-op
//! that never panics.
//!
//! `RUST_LOG` is never mutated here: filter state is process-global and tests
//! in this binary run on parallel threads sharing the environment, so per-value
//! `tracing::enabled!()` observations (and any `RUST_LOG` mutation) would be
//! non-deterministic and would also break the co-located `tdd_w062_tests`
//! inside `logging.rs`, which assert `default_bound() == INFO` assuming
//! `RUST_LOG` is unset. Those co-located tests already cover default-config and
//! invalid-level fallback; this file adds deterministic coverage of `init()`
//! idempotency — the no-panic guarantee relied on by `main` and the daemon
//! selftest path.

#[path = "../src/logging.rs"]
mod logging;

// `init()` must not panic when called once under the default configuration
// (`RUST_LOG` unset → `info` fallback).
#[test]
fn init_once_default_config_does_not_panic() {
    logging::init();
}

// `init()` is idempotent: calling twice (or more) in a row never panics,
// mirroring the guarantee relied on by `main` and the daemon selftest path.
#[test]
fn init_is_idempotent_never_panics() {
    logging::init();
    logging::init();
    logging::init();
    logging::init();
}

// `init()` never panics regardless of how many times it is reinstalled after
// an initial install, matching `try_init`'s "first call wins" semantics.
#[test]
fn init_repeated_install_is_a_silent_noop() {
    for _ in 0..10 {
        logging::init();
    }
}

// `init()` installs cleanly even when called from a context where no prior
// subscriber exists, and does not change observable filter state on repeat.
#[test]
fn init_install_is_stable_across_repeated_calls() {
    logging::init();
    // A second install must not alter the effective filter or panic.
    logging::init();
}
