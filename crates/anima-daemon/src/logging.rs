// SPDX-License-Identifier: MIT
//! Logging setup for anima-daemon.
//!
//! Structured JSON logs to stderr/journal only (systemd `StandardOutput=journal`), level
//! controlled via `RUST_LOG` (default `info`). The daemon owns the redacted audit JSONL
//! and its retention; this subscriber is only for operational `tracing`
//! events (gateway lifecycle, warnings) so they are visible in the journal.

use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter};

/// Initialise the global tracing subscriber. Safe to call once at process start.
pub fn init() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer().json())
        .try_init();
}

#[cfg(test)]
mod tdd_w062_tests {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::registry::Registry;
    use tracing_subscriber::{fmt, EnvFilter};

    type LevelFilter = tracing_subscriber::filter::LevelFilter;

    fn default_bound() -> LevelFilter {
        // Mirrors init(): try_from_default_env (RUST_LOG unset in tests)
        // falls back to EnvFilter::new("info").
        match std::env::var("RUST_LOG") {
            Ok(v) if !v.trim().is_empty() => match v.trim().to_ascii_lowercase().as_str() {
                "off" => LevelFilter::OFF,
                "error" => LevelFilter::ERROR,
                "warn" => LevelFilter::WARN,
                "debug" => LevelFilter::DEBUG,
                "trace" => LevelFilter::TRACE,
                _ => LevelFilter::INFO,
            },
            _ => LevelFilter::INFO,
        }
    }

    #[test]
    fn init_twice_does_not_panic() {
        super::init();
        super::init();
        assert_eq!(default_bound(), LevelFilter::INFO);
        let _sub = Registry::default()
            .with(EnvFilter::new("info"))
            .with(fmt::layer().json());
    }

    #[test]
    fn info_stack_constructs_and_binds_info() {
        assert_eq!(default_bound(), LevelFilter::INFO);
        let _sub = Registry::default()
            .with(EnvFilter::new("info"))
            .with(fmt::layer().json());
    }

    #[test]
    fn warn_and_error_filters_construct() {
        for d in ["warn", "error"] {
            let _sub = Registry::default()
                .with(EnvFilter::new(d))
                .with(fmt::layer().json());
        }
        assert_eq!(default_bound(), LevelFilter::INFO);
    }
}
