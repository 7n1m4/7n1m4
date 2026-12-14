// SPDX-License-Identifier: GPL-3.0-or-later

//! Capture DSL entries from a raw Live2D manifest (`FileReferences.Motions`)
//! as headless motion groups.
//!
//! Port of `packages/live2d-runtime/src/dsl/capture.ts` (61L, wave49
//! `f20b6054f`; spec `/tmp/wave49-live2d-spec.md` §6). Vendored from the
//! deleted `packages/stage-ui-live2d/src/runtime/dsl-capture.ts`
//! (web-death C3, `f40c2d277`): the renderer dropped motion entries
//! without a `File`/`file` during its ZipLoader sanitize step, and those
//! exact entries carry the DSL's `VarFloats` / `Choices` / `change_cos`
//! payloads. This module reads the same raw manifest object so the engine
//! sees everything the renderer discarded (plus renderable entries, which
//! can carry DSL fields too).
//!
//! Deliberate divergences from the TS original (spec §6/§10):
//! - `DslEntry` models only the fields the VM reads; other manifest keys
//!   (e.g. `FadeIn`) are dropped here instead of riding an index
//!   signature. The typed structs live in [`super::types`].
//! - `VarFloats: []` does NOT count as payload: modelled as an empty
//!   `Vec`, indistinguishable from absent, unlike the TS
//!   `!== undefined` check (same for `Choices: []`).

use super::types::{
    DslChoice, DslEntry, DslMotionGroup, IntimacyBounds, TimeLimitBounds, VarFloat,
};

/// Convert one manifest motion entry into a [`DslEntry`].
///
/// `null`/non-object entries yield `None`; empty objects are kept as
/// pass-through entries (they still may define `NextMtn` via the group
/// chain). Wrong-typed fields are treated as absent.
fn to_dsl_entry(raw: &serde_json::Value) -> Option<DslEntry> {
    let obj = raw.as_object()?;
    let text = |key: &str| {
        obj.get(key)
            .and_then(serde_json::Value::as_str)
            .map(ToString::to_string)
    };
    let number = |key: &str| obj.get(key).and_then(serde_json::Value::as_f64);
    let integer = |key: &str| {
        obj.get(key)
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
    };
    let flag = |key: &str| obj.get(key).and_then(serde_json::Value::as_bool);
    let var_floats = obj
        .get("VarFloats")
        .and_then(serde_json::Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    let item_obj = item.as_object()?;
                    Some(VarFloat {
                        name: item_obj
                            .get("Name")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        ty: item_obj
                            .get("Type")
                            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
                            .unwrap_or(0),
                        code: item_obj
                            .get("Code")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let intimacy = obj
        .get("Intimacy")
        .and_then(serde_json::Value::as_object)
        .map(|src| IntimacyBounds {
            min: src.get("Min").and_then(serde_json::Value::as_f64),
            max: src.get("Max").and_then(serde_json::Value::as_f64),
            bonus: src.get("Bonus").and_then(serde_json::Value::as_f64),
        });
    let time_limit = obj
        .get("TimeLimit")
        .and_then(serde_json::Value::as_object)
        .map(|src| TimeLimitBounds {
            month: src
                .get("Month")
                .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))),
            sustain: src.get("Sustain").and_then(serde_json::Value::as_f64),
        });
    let choices = obj
        .get("Choices")
        .and_then(serde_json::Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    let item_obj = item.as_object()?;
                    Some(DslChoice {
                        text: item_obj
                            .get("Text")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        next_mtn: item_obj
                            .get("NextMtn")
                            .and_then(serde_json::Value::as_str)
                            .map(ToString::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(DslEntry {
        name: text("Name"),
        command: text("Command"),
        post_command: text("PostCommand"),
        var_floats,
        intimacy,
        time_limit,
        choices,
        text: text("Text"),
        text_duration: number("TextDuration"),
        weight: number("Weight"),
        next_mtn: text("NextMtn"),
        sound: text("Sound"),
        sound_channel: integer("SoundChannel"),
        sound_loop: flag("SoundLoop"),
        sound_volume: number("SoundVolume"),
        expression: text("Expression"),
        language: text("Language"),
    })
}

/// Build DSL motion groups from a manifest's `motions` map
/// (`{ [groupName]: entry[] }`).
///
/// Non-object `motions`, non-array groups, and non-object entries are
/// dropped; a group whose entries all drop still survives with an empty
/// entry list. Group order and entry order are preserved (entries are
/// positional, `Next:<idx>` selects by index).
pub fn capture_dsl_groups(motions: &serde_json::Value) -> Vec<DslMotionGroup> {
    let Some(map) = motions.as_object() else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(name, entries)| {
            let list = entries.as_array()?;
            Some(DslMotionGroup {
                name: name.clone(),
                entries: list.iter().filter_map(to_dsl_entry).collect(),
            })
        })
        .collect()
}

/// Whether a group list carries any DSL payload beyond plain renderable
/// motions. Empty `VarFloats`/`Choices` lists do not count (see the
/// module-level divergence note).
pub fn has_dsl_payload(groups: &[DslMotionGroup]) -> bool {
    groups.iter().flat_map(|g| &g.entries).any(|e| {
        !e.var_floats.is_empty()
            || !e.choices.is_empty()
            || e.command.is_some()
            || e.post_command.is_some()
            || e.next_mtn.is_some()
            || e.intimacy.is_some()
            || e.time_limit.is_some()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // TS capture.ts has no direct vitest pins (no capture.test.ts); these
    // mirror the integration fixtures (spec §6) plus the TS branch shapes
    // verbatim: non-object motions -> [], non-array group skipped,
    // null/non-object entries dropped, empty group survives, order kept.

    #[test]
    fn capture_groups_from_manifest_value() {
        let motions = json!({
            "Idle": [
                {
                    "Command": "start_mtn B40",
                    "VarFloats": [
                        {"Name": "act", "Type": 2, "Code": "assign 1"},
                        {"Name": "act", "Type": 1, "Code": "equal 0"}
                    ],
                    "Intimacy": {"Min": 20, "Bonus": 1},
                    "Weight": 4
                },
                null,
                "not-an-object"
            ],
            "Plain": [{"File": "a.moc3"}],
            "Broken": "nope",
            "Empty": [null, 42]
        });
        let mut groups = capture_dsl_groups(&motions);
        assert_eq!(groups.len(), 3); // "Broken" (non-array) skipped
                                     // serde_json without preserve_order sorts keys; group order is not
                                     // positional (only entry order is), so compare by name.
        groups.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(groups[0].name, "Empty"); // all-dropped group survives
        assert!(groups[0].entries.is_empty());
        assert_eq!(groups[1].name, "Idle");
        assert_eq!(groups[1].entries.len(), 1); // null + string dropped
        let entry = &groups[1].entries[0];
        assert_eq!(entry.command.as_deref(), Some("start_mtn B40"));
        assert_eq!(entry.var_floats.len(), 2);
        assert_eq!(entry.var_floats[0].ty, 2);
        assert_eq!(entry.var_floats[1].ty, 1);
        assert_eq!(entry.var_floats[0].name, "act");
        assert_eq!(entry.var_floats[0].code, "assign 1");
        assert_eq!(entry.intimacy.and_then(|b| b.min), Some(20.0));
        assert_eq!(entry.intimacy.and_then(|b| b.bonus), Some(1.0));
        assert_eq!(entry.weight, Some(4.0));
        assert_eq!(groups[2].name, "Plain"); // renderable-only entry kept
        assert!(has_dsl_payload(&groups));
        assert!(!has_dsl_payload(&groups[0..1]));
        assert!(!has_dsl_payload(&groups[2..]));
        assert!(capture_dsl_groups(&json!(null)).is_empty());
        assert!(capture_dsl_groups(&json!(42)).is_empty());
        assert!(capture_dsl_groups(&json!([])).is_empty());
    }

    #[test]
    fn capture_then_dispatch_inline_manifest() {
        // Inline stand-ins for the absent on-disk fixtures
        // `apps/stage-edge/.models/live2d_*` (spec §9): Idle assigns
        // act=1, A10 assigns act=5, Tick3 guards var3==0 then plays a
        // sound. The dispatch half is L-DSL-5's interpreter territory;
        // here we pin the captured shape it will consume (integration
        // test asserts: groups>0, Tick3 entries[0].VarFloats len 1).
        let motions = json!({
            "Idle": [{"VarFloats": [{"Name": "act", "Type": 2, "Code": "assign 1"}]}],
            "A10": [{"VarFloats": [{"Name": "act", "Type": 2, "Code": "assign 5"}]}],
            "Tick3": [{
                "VarFloats": [{"Name": "var3", "Type": 1, "Code": "equal 0"}],
                "Sound": "tick.wav"
            }]
        });
        let groups = capture_dsl_groups(&motions);
        assert_eq!(groups.len(), 3);
        let tick3 = groups
            .iter()
            .find(|g| g.name == "Tick3")
            .expect("Tick3 group");
        assert_eq!(tick3.entries[0].var_floats.len(), 1);
        assert_eq!(tick3.entries[0].var_floats[0].ty, 1);
        assert_eq!(tick3.entries[0].sound.as_deref(), Some("tick.wav"));
        assert!(has_dsl_payload(std::slice::from_ref(tick3)));
    }

    #[test]
    fn dispatch_isolates_named_groups() {
        use std::sync::{Arc, Mutex};

        use crate::live2d_dsl::interpreter::DslVirtualMachine;
        use crate::live2d_dsl::ports::Live2dPorts;

        // Group `a` and group `b` each carry two distinct cues in order;
        // `a`'s first entry chains into its own second entry, `b`'s first
        // into its own, so dispatching `b` must emit only b's cues.
        let motions = json!({
            "a": [
                {"Sound": "a.wav", "Expression": "a.exp", "NextMtn": "a:1"},
                {"Sound": "a2.wav", "Expression": "a2.exp"}
            ],
            "b": [
                {"Sound": "b.wav", "Expression": "b.exp", "NextMtn": "b:1"},
                {"Sound": "b2.wav", "Expression": "b2.exp"}
            ]
        });
        let groups = capture_dsl_groups(&motions);
        assert_eq!(groups.len(), 2);
        let a_sounds: Vec<&str> = groups
            .iter()
            .find(|g| g.name == "a")
            .expect("a group")
            .entries
            .iter()
            .filter_map(|e| e.sound.as_deref())
            .collect();
        assert_eq!(a_sounds, ["a.wav", "a2.wav"]);

        let cues: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sound_cues = Arc::clone(&cues);
        let expr_cues = Arc::clone(&cues);
        let ports = Live2dPorts {
            play_sound: Some(Arc::new(move |file, _| {
                sound_cues
                    .lock()
                    .unwrap()
                    .push(format!("sound:{file}"));
            })),
            apply_expression: Some(Arc::new(move |file| {
                expr_cues.lock().unwrap().push(format!("expr:{file}"));
            })),
            // Pin the roll to the first eligible entry at each hop.
            random: Some(Arc::new(|| 0.0)),
            ..Default::default()
        };
        let mut vm = DslVirtualMachine::new(ports);
        vm.load_groups(groups);
        vm.dispatch("b");

        let recorded = cues.lock().unwrap();
        assert_eq!(
            *recorded,
            ["sound:b.wav", "expr:b.exp", "sound:b2.wav", "expr:b2.exp"]
        );
    }
}
