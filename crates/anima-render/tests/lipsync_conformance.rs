// SPDX-License-Identifier: GPL-3.0-or-later

//! Rust canonical fixture for lip-sync smoothing.
//!
//! ```sh
//! cargo test -p anima-render --locked --test lipsync_conformance
//! ```

use anima_render::vrm::lipsync::LipSync;
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Deserialize)]
struct Fixture {
    schema: String,
    decay_seconds: f32,
    steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
struct Step {
    rms: f32,
    dt: f32,
    expected_weight: f32,
}

#[test]
fn variable_step_burst_then_silence() {
    let mut smoother = LipSync::new();
    let steps = [0.010_f32, 0.020_f32];

    smoother.set_rms(0.9);
    let risen = smoother.tick(steps[0]);
    assert!(risen >= 0.9, "expected fast rise to >=0.9, got {risen}");
    for dt in steps.iter().cycle().take(3) {
        let weight = smoother.tick(*dt);
        assert!(weight >= 0.9, "burst should hold weight, got {weight}");
    }

    smoother.set_rms(0.0);
    let mut weight = smoother.weight();
    for dt in steps.iter().cycle().take(20) {
        weight = smoother.tick(*dt);
    }
    assert_eq!(weight, 0.0, "expected full recovery to 0, got {weight}");
    assert_eq!(smoother.weight(), 0.0);
}

#[test]
fn rust_smoothing_matches_shared_fixture() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../anima-channel/fixtures/lipsync/smoothing.basic.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let fixture: Fixture = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", path.display()));
    assert_eq!(fixture.schema, "lipsync-smoothing-v1");
    assert_eq!(fixture.decay_seconds, 0.120);

    let mut smoother = LipSync::new();
    for (i, step) in fixture.steps.iter().enumerate() {
        smoother.set_rms(step.rms);
        let weight = smoother.tick(step.dt);
        assert_eq!(
            weight.to_bits(),
            step.expected_weight.to_bits(),
            "step {i} ({:?}) weight mismatch",
            step
        );
        assert_eq!(smoother.weight().to_bits(), weight.to_bits(), "step {i}");
    }
}

#[test]
fn out_of_range_rms_is_clamped() {
    let mut smoother = LipSync::new();
    smoother.set_rms(1.5);
    assert_eq!(
        smoother.tick(0.010),
        1.0,
        "overrange rms must clamp the attack weight to 1"
    );

    smoother.set_rms(-0.5);
    for _ in 0..20 {
        smoother.tick(0.010);
    }
    assert_eq!(
        smoother.weight(),
        0.0,
        "underrange rms must floor decay at 0, never go negative"
    );
}
