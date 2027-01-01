//! Deterministic edge-case tests for the dating-sim core: default state,
//! delta clamping, settings-driven evaluation/prompt generation, cap
//! boundaries, and settings serialization round-trip.

use anima_core::dating_sim::{
    evaluate_with_settings, narrative_prompt_with_settings, DatingSim, MoodState, Variable,
    Variables,
};
use anima_core::dating_sim_choices::evaluate_parameters;
use anima_core::settings::DatingSimSettings;

#[test]
fn default_state_has_valid_mood_intimacy_turn_bounds() {
    let sim = DatingSim::default();
    assert!(!sim.enabled, "default sim is disabled");

    let v = sim.variables.clone();
    assert_eq!(v.intimacy, 0.0);
    assert_eq!(v.tension, 50.0);
    assert_eq!(v.action_points, 5.0);
    assert_eq!(v.time_of_day, 12.0);
    assert_eq!(v.timer, 0.0);
    assert_eq!(v.positive_score, 0.0);
    assert_eq!(v.negative_score, 0.0);
    assert_eq!(v.turns_elapsed, 0.0);
    assert_eq!(v.mood(), MoodState::Normal);

    // All bounded metrics sit within documented 0..=100 range.
    for (name, value) in [
        ("intimacy", v.intimacy),
        ("tension", v.tension),
        ("positive_score", v.positive_score),
        ("negative_score", v.negative_score),
    ] {
        assert!(
            (0.0..=100.0).contains(&value),
            "{name} out of bounds: {value}"
        );
    }
    assert_eq!(v.get(Variable::TurnsElapsed), 0.0);

    // A disabled sim keeps its metrics untouched through lifecycle calls; the
    // first enabled turn then starts from the documented initial values.
    let mut sim = sim;
    sim.disable();
    assert!(!sim.enabled);
    assert_eq!(sim.variables, Variables::default());
    sim.enable();
    assert!(sim.enabled);
    assert_eq!(sim.variables.get(Variable::Intimacy), 0.0);
    assert_eq!(sim.variables.get(Variable::Tension), 50.0);
    assert_eq!(sim.variables.get(Variable::ActionPoints), 5.0);
    assert_eq!(sim.variables.get(Variable::TurnsElapsed), 0.0);
}

#[test]
fn positive_and_negative_deltas_clamp_within_zero_and_one_hundred() {
    // Large positive delta clamps at 100, not the advertised +/-20 window.
    let high =
        evaluate_parameters(r#"{"intimacyChange":999,"tensionChange":999}"#, 30.0, 40.0).unwrap();
    assert_eq!(high.intimacy, 100.0);
    assert_eq!(high.tension, 100.0);

    // Large negative delta clamps at 0.
    let low = evaluate_parameters(
        r#"{"intimacyChange":-999,"tensionChange":-999}"#,
        30.0,
        40.0,
    )
    .unwrap();
    assert_eq!(low.intimacy, 0.0);
    assert_eq!(low.tension, 0.0);

    // Missing/non-numeric changes leave current values untouched.
    let none = evaluate_parameters(r#"{"mood":"happy"}"#, 30.0, 40.0).unwrap();
    assert_eq!((none.intimacy, none.tension), (30.0, 40.0));
    assert_eq!(none.mood.as_deref(), Some("happy"));

    // Partial application: only present keys change.
    let partial = evaluate_parameters(r#"{"intimacyChange":25}"#, 10.0, 70.0).unwrap();
    assert_eq!(partial.intimacy, 35.0);
    assert_eq!(partial.tension, 70.0);
}

#[test]
fn intimacy_gating_overrides_evaluated_intimacy() {
    let raw = r#"{"intimacyChange":10,"tensionChange":0}"#;

    let gated = DatingSimSettings {
        intimacy_gating: true,
        ..DatingSimSettings::default()
    };
    let gated_outcome = evaluate_with_settings(raw, 50.0, 50.0, &gated).unwrap();
    assert_eq!(gated_outcome.intimacy, 60.0, "gated applies the delta");

    let ungated = DatingSimSettings {
        intimacy_gating: false,
        ..DatingSimSettings::default()
    };
    let ungated_outcome = evaluate_with_settings(raw, 50.0, 50.0, &ungated).unwrap();
    assert_eq!(
        ungated_outcome.intimacy, 50.0,
        "ungated keeps the input intimacy, not the evaluated value"
    );
    assert_eq!(
        ungated_outcome.tension, 50.0,
        "tension is independent of gating"
    );
}

#[test]
fn settings_fields_shape_narrative_prompt_hints() {
    let settings = DatingSimSettings {
        game_mode: "goal_driven".to_string(),
        max_score: 42,
        max_turns: 7,
        context_depth: 3,
        lightning_rounds: true,
        ..DatingSimSettings::default()
    };
    let context = "A\nB\nC\nD\nE";
    let (system, user) = narrative_prompt_with_settings(context, Some(50.0), Some(30.0), &settings);

    assert!(system.contains("Game mode: goal_driven"), "{system}");
    assert!(system.contains("Maximum score: 42"), "{system}");
    assert!(system.contains("Maximum turns: 7"), "{system}");
    assert!(system.contains("Lightning rounds: enabled"), "{system}");
    assert!(system.contains("Branching choices: enabled"), "{system}");

    // context_depth=3 splits on newlines from the right and keeps text after
    // the 3rd-from-last '\n' (between B and C), so "C\nD\nE" is retained.
    assert!(user.contains("C\nD\nE"), "{user}");
    assert!(!user.contains("\nA\nB\n"), "{user}");

    // Nonpositive context depth retains one entry (the last line).
    let shallow = DatingSimSettings {
        context_depth: 0,
        ..DatingSimSettings::default()
    };
    let (_system2, user2) = narrative_prompt_with_settings(context, None, None, &shallow);
    assert!(user2.contains("E"), "{user2}");
    assert!(!user2.contains("A\nB\nC\nD\n"), "{user2}");
}

#[test]
fn cap_and_floor_boundaries_hold_at_exact_values() {
    // Reaching exactly 100 stays at 100 (no overshoot beyond the cap).
    let at_cap =
        evaluate_parameters(r#"{"intimacyChange":100,"tensionChange":100}"#, 0.0, 0.0).unwrap();
    assert_eq!((at_cap.intimacy, at_cap.tension), (100.0, 100.0));

    // Already at the cap with a positive delta remains at 100.
    let past_cap =
        evaluate_parameters(r#"{"intimacyChange":50,"tensionChange":50}"#, 100.0, 100.0).unwrap();
    assert_eq!((past_cap.intimacy, past_cap.tension), (100.0, 100.0));

    // Reaching exactly 0 stays at 0 (no undershoot below the floor).
    let at_floor =
        evaluate_parameters(r#"{"intimacyChange":-50,"tensionChange":-50}"#, 50.0, 50.0).unwrap();
    assert_eq!((at_floor.intimacy, at_floor.tension), (0.0, 0.0));

    // Already at the floor with a negative delta remains at 0.
    let past_floor =
        evaluate_parameters(r#"{"intimacyChange":-999,"tensionChange":-999}"#, 0.0, 0.0).unwrap();
    assert_eq!((past_floor.intimacy, past_floor.tension), (0.0, 0.0));
}

#[test]
fn dating_sim_settings_serde_round_trip_preserves_all_fields() {
    let settings = DatingSimSettings {
        intimacy_gating: false,
        auto_ticks: true,
        branching_choices: false,
        lightning_rounds: true,
        inline_caption: false,
        context_depth: 4,
        game_mode: "open_ended".to_string(),
        show_choice_weights: true,
        max_score: 99,
        max_turns: 13,
        scenery_route: "widget".to_string(),
    };

    let json = serde_json::to_string(&settings).unwrap();
    let restored: DatingSimSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(restored, settings, "round-trip preserves every field");

    // CamelCase wire names match the task's documented field names.
    assert!(json.contains("\"intimacyGating\""), "{json}");
    assert!(json.contains("\"gameMode\""), "{json}");
    assert!(json.contains("\"maxScore\""), "{json}");
    assert!(json.contains("\"maxTurns\""), "{json}");
    assert!(json.contains("\"contextDepth\""), "{json}");
    assert!(json.contains("\"lightningRounds\""), "{json}");
}
