// SPDX-License-Identifier: MIT

//! Capture-only harness mirror retained after the Live2D DSL retire
//! (option B): the interpreter VM, `test_support`, and every
//! interpreter-dependent H-scenario mirror were deleted. This test
//! pins `capture_dsl_groups` against an inline manifest only.

#[cfg(test)]
mod tests {
    use crate::live2d_dsl::capture::capture_dsl_groups;

    #[test]
    fn h01_manifest_contains_tap_groups() {
        // H01 L163: manifest contains Taphead/Tapbody/TapHandL/TapHandR.
        // TS reads the real manifest via loadGroupsFromManifest (:143-148);
        // the Rust mirror captures the inline manifest JSON instead.
        let motions = serde_json::json!({
            "Taphead": [
                { "Command": "start_mtn Face#2:01;clear_exp", "Intimacy": { "Bonus": 1 } }
            ],
            "Tapbody": [
                { "Text": "好感度大于20解锁", "Intimacy": { "Max": 19 } },
                { "Command": "start_mtn B40", "Intimacy": { "Min": 20, "Bonus": 1 } }
            ],
            "TapHandL": [{}],
            "TapHandR": [{}]
        });
        let groups = capture_dsl_groups(&motions);
        for name in ["Taphead", "Tapbody", "TapHandL", "TapHandR"] {
            assert!(groups.iter().any(|g| g.name == name), "missing {name}");
        }
    }
}
