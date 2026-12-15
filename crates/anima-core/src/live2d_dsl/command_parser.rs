// SPDX-License-Identifier: GPL-3.0-or-later

//! Command-chain parser, ported from
//! `packages/live2d-runtime/src/dsl/command-parser.ts` (wave49 spec
//! `/tmp/wave49-live2d-spec.md` §1).
//!
//! Target grammar (lane-aware): `Group[#lane][:item]`
//!   `start_mtn B40`                    -> group `B40`
//!   `start_mtn Sound#1:011501_051_01_01` -> group `Sound`, lane 1, item set
//!   `change_cos model1.json`           -> costume path form
//!   `change_cos 2` / `change_cos #2`   -> costume index form
//!   `motions disable Leave60_70_80`    -> motion-pool gate
//!   `stop_sound 2`                     -> channel stop
//!   `replace_tex 0 Motions_x.png`      -> texture swap
//!
//! Verbs are case-insensitive; unknown verbs are preserved as
//! [`DslCommand::Noop`] so sequencer ordering stays intact. Pure: no I/O.

use super::types::{DslCommand, MotionRef};

/// Parse a `Group[#lane][:item]` reference, preserving the raw string
/// (command-parser.ts:19-40). Split on the FIRST `:` for the item, then
/// the FIRST `#` in the head for the lane: `parseInt` prefix semantics,
/// so a non-numeric suffix (`Face#abc`) keeps the group name intact and
/// yields no lane.
pub fn parse_motion_ref(target: &str) -> MotionRef {
    let (head, item) = match target.find(':') {
        Some(idx) => (&target[..idx], Some(target[idx + 1..].to_string())),
        None => (target, None),
    };
    let (group, lane) = match head.find('#') {
        Some(idx) => (head[..idx].to_string(), parse_int_prefix(&head[idx + 1..])),
        None => (head.to_string(), None),
    };
    MotionRef {
        group,
        lane,
        item,
        raw: target.to_string(),
    }
}

/// JS `parseInt` prefix semantics (radix 10): optional leading whitespace,
/// optional sign, then the longest leading digit run. `None` when there
/// are no digits (JS `NaN`). Shared with the var-store lane.
pub fn parse_int_prefix(text: &str) -> Option<i64> {
    let trimmed = text.trim_start();
    let (sign, rest) = if let Some(rest) = trimmed.strip_prefix('-') {
        (-1i64, rest)
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (1i64, rest)
    } else {
        (1i64, trimmed)
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<i64>().ok().map(|value| sign * value)
    }
}

/// JS `Number.parseFloat` semantics: longest leading numeric prefix, or
/// `NaN` (command-parser consumers in the var-store lane share this).
pub fn parse_float_prefix(text: &str) -> f64 {
    let trimmed = text.trim_start();
    let body = trimmed
        .strip_prefix('-')
        .or_else(|| trimmed.strip_prefix('+'))
        .unwrap_or(trimmed);
    let word_len = body.bytes().take_while(u8::is_ascii_alphabetic).count();
    if word_len > 0 {
        return if body[..word_len].starts_with("Infinity") {
            if trimmed.starts_with('-') {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            }
        } else {
            f64::NAN
        };
    }
    for end in (1..=trimmed.len()).rev() {
        if !trimmed.is_char_boundary(end) {
            continue;
        }
        if let Ok(value) = trimmed[..end].parse::<f64>() {
            return value;
        }
    }
    f64::NAN
}

/// `enable` / `on` (case-insensitive) are on; everything else, including
/// a missing token, is off (command-parser.ts:42-44).
pub fn on_off(token: Option<&str>) -> bool {
    matches!(
        token.map(str::to_ascii_lowercase).as_deref(),
        Some("enable") | Some("on")
    )
}

/// Parse one whitespace-split command token-list into a [`DslCommand`]
/// (command-parser.ts:47-105). Empty statements become an empty-raw
/// `noop`.
pub fn parse_one(statement: &str) -> DslCommand {
    let raw = statement.trim().to_string();
    if raw.is_empty() {
        return DslCommand::Noop { raw };
    }
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    let verb = tokens[0].to_ascii_lowercase();
    let rest = &tokens[1..];
    let joined = |from: usize| -> String {
        rest.get(from..)
            .map_or_else(String::new, |parts| parts.join(" "))
    };
    match verb.as_str() {
        "start_mtn" => DslCommand::StartMtn {
            target: parse_motion_ref(&joined(0)),
            raw,
        },
        "clear_exp" => DslCommand::ClearExp { raw },
        "change_cos" | "changecos" => {
            // Structured target: a sibling manifest path (`model1.json`)
            // AND a numeric costume slot (`1`, `#2`). Hosts resolve
            // whichever is present; the index is a logical selector,
            // never parsed from inside a real path.
            let target = joined(0);
            let bare = target.strip_prefix('#').unwrap_or(&target);
            if !bare.is_empty() && bare.bytes().all(|b| b.is_ascii_digit()) {
                DslCommand::ChangeCos {
                    model_file: String::new(),
                    index: bare.parse::<i64>().ok(),
                    raw,
                }
            } else {
                DslCommand::ChangeCos {
                    model_file: target,
                    index: None,
                    raw,
                }
            }
        }
        "motions" => DslCommand::Motions {
            enabled: on_off(rest.first().copied()),
            target: parse_motion_ref(&joined(1)),
            raw,
        },
        "mouse_tracking" => DslCommand::MouseTracking {
            enabled: on_off(rest.first().copied()),
            raw,
        },
        "eye_blink" => DslCommand::EyeBlink {
            enabled: on_off(rest.first().copied()),
            raw,
        },
        "stop_sound" => DslCommand::StopSound {
            channel: parse_int_prefix(rest.first().copied().unwrap_or("0")).unwrap_or(0),
            raw,
        },
        "replace_tex" => DslCommand::ReplaceTex {
            texture_index: parse_int_prefix(rest.first().copied().unwrap_or("0")).unwrap_or(0),
            file: joined(1),
            raw,
        },
        "hit_areas" => DslCommand::HitAreas {
            enabled: on_off(rest.first().copied()),
            targets: joined(1)
                .split([',', '，'])
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(ToString::to_string)
                .collect(),
            raw,
        },
        // Unrecognized verbs are preserved as noops rather than dropped,
        // so the sequencer ordering stays intact and a host can
        // introspect them.
        _ => DslCommand::Noop { raw },
    }
}

/// Split a command chain on `;` and parse each statement in order
/// (command-parser.ts:111-118). Unknown verbs are preserved as
/// [`DslCommand::Noop`]; blank statements vanish. `None` parses to an
/// empty chain.
pub fn parse_command_chain(chain: Option<&str>) -> Vec<DslCommand> {
    let Some(chain) = chain else {
        return Vec::new();
    };
    chain
        .split(';')
        .map(parse_one)
        .filter(|c| c.kind() != "noop" || !c.raw().is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // TS pins: packages/live2d-runtime/test/command-parser.test.ts
    #[test]
    fn motion_ref_grammar() {
        // command-parser.test.ts:6-8 'plain group'
        let plain = parse_motion_ref("B40");
        assert_eq!(plain.group, "B40");
        assert_eq!(plain.lane, None);
        assert_eq!(plain.item, None);
        assert_eq!(plain.raw, "B40");

        // command-parser.test.ts:10-12 'group with lane hint (Sound#1)'
        let laned = parse_motion_ref("Sound#1");
        assert_eq!((laned.group.as_str(), laned.lane), ("Sound", Some(1)));

        // command-parser.test.ts:14-21 'group with lane and item'
        let full = parse_motion_ref("Sound#1:011501_051_01_01");
        assert_eq!(
            (full.group.as_str(), full.lane, full.item.as_deref()),
            ("Sound", Some(1), Some("011501_051_01_01"))
        );

        // command-parser.test.ts:23-30 'group with item but no lane'
        let item_only = parse_motion_ref("Next:011501_002_05_02");
        assert_eq!(
            (
                item_only.group.as_str(),
                item_only.lane,
                item_only.item.as_deref()
            ),
            ("Next", None, Some("011501_002_05_02"))
        );

        // command-parser.test.ts:32-34 'high lane numbers are parsed (RepairTimer#99)'
        assert_eq!(parse_motion_ref("RepairTimer#99").lane, Some(99));

        // command-parser.test.ts:36-43 'item with lane and Chinese name (送礼#99:香水)'
        let chinese = parse_motion_ref("送礼#99:香水");
        assert_eq!(
            (
                chinese.group.as_str(),
                chinese.lane,
                chinese.item.as_deref()
            ),
            ("送礼", Some(99), Some("香水"))
        );

        // command-parser.test.ts:45-51 'non-numeric # suffix is kept in group'
        let non_numeric = parse_motion_ref("Face#abc:07");
        assert_eq!(non_numeric.group, "Face");
        assert_eq!(non_numeric.lane, None);
        assert_eq!(non_numeric.item.as_deref(), Some("07"));
    }

    #[test]
    fn command_chain_flandre_start() {
        // command-parser.test.ts:55-63 'parses the Flandre Start chain'
        let cmds = parse_command_chain(Some(
            "start_mtn B10;start_mtn Sound#1:011501_051_01_01;start_mtn Face#2:07;clear_exp",
        ));
        assert_eq!(cmds.len(), 4);
        assert_eq!(cmds[0].kind(), "start_mtn");
        let DslCommand::StartMtn { target, .. } = &cmds[0] else {
            panic!("expected start_mtn");
        };
        assert_eq!(target.group, "B10");
        let DslCommand::StartMtn { target, .. } = &cmds[1] else {
            panic!("expected start_mtn");
        };
        assert_eq!(
            (target.group.as_str(), target.lane, target.item.as_deref()),
            ("Sound", Some(1), Some("011501_051_01_01"))
        );
        let DslCommand::StartMtn { target, .. } = &cmds[2] else {
            panic!("expected start_mtn");
        };
        assert_eq!(
            (target.group.as_str(), target.lane, target.item.as_deref()),
            ("Face", Some(2), Some("07"))
        );
        assert_eq!(cmds[3].kind(), "clear_exp");

        // command-parser.test.ts:65-68 'clear_exp is order-preserved mid-chain'
        let ordered = parse_command_chain(Some("clear_exp;start_mtn Face#2:01"));
        assert_eq!(
            ordered.iter().map(DslCommand::kind).collect::<Vec<_>>(),
            ["clear_exp", "start_mtn"]
        );
    }

    #[test]
    fn command_chain_change_cos_forms() {
        // command-parser.test.ts:70-73 'change_cos carries the model file'
        let path = parse_command_chain(Some("change_cos model1.json"));
        assert_eq!(
            path,
            vec![DslCommand::ChangeCos {
                model_file: "model1.json".to_string(),
                index: None,
                raw: "change_cos model1.json".to_string(),
            }]
        );
        // command-parser.ts:62-74 index forms (pins: harness S7; parser
        // header examples command-parser.ts:8-10)
        let indexed = parse_command_chain(Some("change_cos 2"));
        let DslCommand::ChangeCos {
            model_file, index, ..
        } = &indexed[0]
        else {
            panic!("expected change_cos");
        };
        assert_eq!(model_file, "");
        assert_eq!(*index, Some(2));

        let lane = parse_command_chain(Some("change_cos #2"));
        let DslCommand::ChangeCos { index, .. } = &lane[0] else {
            panic!("expected change_cos");
        };
        assert_eq!(*index, Some(2));

        let alias = parse_command_chain(Some("ChangeCos 1"));
        let DslCommand::ChangeCos { index, .. } = &alias[0] else {
            panic!("expected change_cos");
        };
        assert_eq!(*index, Some(1));

        // command-parser.test.ts:134-138 'multi-token file args are joined'
        let spaced = parse_command_chain(Some("change_cos model with spaces.json"));
        let DslCommand::ChangeCos { model_file, .. } = &spaced[0] else {
            panic!("expected change_cos");
        };
        assert_eq!(model_file, "model with spaces.json");
    }

    #[test]
    fn command_chain_feature_verbs() {
        // command-parser.test.ts:75-86 'motions enable/disable parse with target group'
        let motions_on = parse_command_chain(Some("motions enable Leave60_70_80"));
        let DslCommand::Motions {
            enabled, target, ..
        } = &motions_on[0]
        else {
            panic!("expected motions");
        };
        assert!(*enabled);
        assert_eq!(target.group, "Leave60_70_80");
        let motions_off = parse_command_chain(Some("motions disable Leave60_70_80"));
        let DslCommand::Motions { enabled, .. } = &motions_off[0] else {
            panic!("expected motions");
        };
        assert!(!*enabled);

        // command-parser.test.ts:88-93 'mouse_tracking / eye_blink toggles'
        for (source, expected_enabled, kind) in [
            ("mouse_tracking enable", true, "mouse_tracking"),
            ("mouse_tracking disable", false, "mouse_tracking"),
            ("eye_blink enable", true, "eye_blink"),
            ("eye_blink disable", false, "eye_blink"),
        ] {
            let parsed = parse_command_chain(Some(source));
            assert_eq!(parsed[0].kind(), kind);
            let enabled = match &parsed[0] {
                DslCommand::MouseTracking { enabled, .. }
                | DslCommand::EyeBlink { enabled, .. } => *enabled,
                other => panic!("unexpected {other:?}"),
            };
            assert_eq!(enabled, expected_enabled, "{source}");
        }

        // command-parser.test.ts:95-98 'stop_sound parses the channel'
        for (source, expected) in [("stop_sound 2", 2i64), ("stop_sound 1", 1i64)] {
            let stop = parse_command_chain(Some(source));
            let DslCommand::StopSound { channel, .. } = &stop[0] else {
                panic!("expected stop_sound");
            };
            assert_eq!(*channel, expected, "{source}");
        }

        // command-parser.test.ts:100-106 'replace_tex parses index + file'
        let replace = parse_command_chain(Some("replace_tex 0 Motions_normal_0.png"));
        let DslCommand::ReplaceTex {
            texture_index,
            file,
            ..
        } = &replace[0]
        else {
            panic!("expected replace_tex");
        };
        assert_eq!(*texture_index, 0);
        assert_eq!(file, "Motions_normal_0.png");

        // command-parser.test.ts:108-114 'standalone replace_tex chain'
        let skin = parse_command_chain(Some("replace_tex 0 a.png;replace_tex 1 b.png"));
        assert_eq!(skin.len(), 2);
        let DslCommand::ReplaceTex {
            texture_index,
            file,
            ..
        } = &skin[1]
        else {
            panic!("expected replace_tex");
        };
        assert_eq!(*texture_index, 1);
        assert_eq!(file, "b.png");

        // hit_areas: unpinned in vitest (spec §1 row 9); grammar from
        // command-parser.ts:92-96 (split on `,`/`，`, trim, drop empties).
        let areas = parse_command_chain(Some("hit_areas enable head,menu"));
        let DslCommand::HitAreas {
            enabled, targets, ..
        } = &areas[0]
        else {
            panic!("expected hit_areas");
        };
        assert!(*enabled);
        assert_eq!(targets, &["head".to_string(), "menu".to_string()]);
        let wide = parse_command_chain(Some("hit_areas disable head，menu"));
        let DslCommand::HitAreas {
            enabled, targets, ..
        } = &wide[0]
        else {
            panic!("expected hit_areas");
        };
        assert!(!*enabled);
        assert_eq!(targets, &["head".to_string(), "menu".to_string()]);
    }

    #[test]
    fn command_chain_noop_empty_and_case() {
        // command-parser.test.ts:116-120 'unknown verbs become noop'
        let cmds = parse_command_chain(Some("start_mtn B10;frobnicate the_thing;clear_exp"));
        assert_eq!(
            cmds.iter().map(DslCommand::kind).collect::<Vec<_>>(),
            ["start_mtn", "noop", "clear_exp"]
        );
        assert_eq!(cmds[1].raw(), "frobnicate the_thing");

        // command-parser.test.ts:122-126 'handles empty / undefined / whitespace'
        assert!(parse_command_chain(None).is_empty());
        assert!(parse_command_chain(Some("")).is_empty());
        assert!(parse_command_chain(Some("  ;  ; ")).is_empty());

        // command-parser.test.ts:128-132 'is case-insensitive on verbs'
        let upper = parse_command_chain(Some("START_MTN B10"));
        assert_eq!(upper[0].kind(), "start_mtn");
        let mixed = parse_command_chain(Some("Clear_Exp"));
        assert_eq!(mixed[0].kind(), "clear_exp");
        let tracking = parse_command_chain(Some("MOUSE_TRACKING ENABLE"));
        let DslCommand::MouseTracking { enabled, .. } = &tracking[0] else {
            panic!("expected mouse_tracking");
        };
        assert!(*enabled);
    }

    #[test]
    fn chained_motion_and_costume_options() {
        let cmds = parse_command_chain(Some("start_mtn wave;change_cos 2"));
        assert_eq!(cmds.len(), 2);
        assert_eq!(
            cmds.iter().map(DslCommand::kind).collect::<Vec<_>>(),
            ["start_mtn", "change_cos"]
        );
        let DslCommand::StartMtn { target, raw } = &cmds[0] else {
            panic!("expected start_mtn");
        };
        assert_eq!(target.group, "wave");
        assert_eq!(target.lane, None);
        assert_eq!(target.item, None);
        assert_eq!(target.raw, "wave");
        assert_eq!(raw, "start_mtn wave");
        let DslCommand::ChangeCos {
            model_file,
            index,
            raw,
        } = &cmds[1]
        else {
            panic!("expected change_cos");
        };
        assert_eq!(model_file, "");
        assert_eq!(*index, Some(2));
        assert_eq!(raw, "change_cos 2");
    }

    #[test]
    fn unknown_command_between_two_motions_is_preserved_noop() {
        let cmds = parse_command_chain(Some(
            "start_mtn B10;frobnicate the_thing;start_mtn Face#2:07",
        ));
        assert_eq!(cmds.len(), 3);
        assert_eq!(
            cmds.iter().map(DslCommand::kind).collect::<Vec<_>>(),
            ["start_mtn", "noop", "start_mtn"]
        );
        assert_eq!(cmds[1].raw(), "frobnicate the_thing");
        let DslCommand::StartMtn { target, raw } = &cmds[0] else {
            panic!("expected start_mtn");
        };
        assert_eq!(target.group, "B10");
        assert_eq!(raw, "start_mtn B10");
        let DslCommand::StartMtn { target, raw } = &cmds[2] else {
            panic!("expected start_mtn");
        };
        assert_eq!(
            (target.group.as_str(), target.lane, target.item.as_deref()),
            ("Face", Some(2), Some("07"))
        );
        assert_eq!(raw, "start_mtn Face#2:07");
    }
}
