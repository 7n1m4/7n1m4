//! Deterministic integration tests for the dating-sim engine end-to-end:
//! multi-step storyline state progression, positive/negative choice effects
//! on mood and intimacy bounds, persistence JSON roundtrip, and prompt /
//! narrative generation inputs.

use anima_core::dating_sim::{
    evaluate_with_settings, narrative_prompt_with_settings, DatingSim, MoodState, Variable,
    Variables,
};
use anima_core::dating_sim_choices::{
    evaluate_parameters, parse_choices, parse_narrative, NARRATIVE_MAX_CHOICE_BYTES,
};
use anima_core::settings::DatingSimSettings;

#[test]
fn multi_step_storyline_progression_advances_state_across_turns() {
    // Simulate a short storyline: several turns of choices accumulate
    // metrics, advancing mood from Normal toward High/Max.
    let mut sim = DatingSim::default();
    assert_eq!(sim.variables.mood(), MoodState::Normal);
    assert_eq!(sim.variables.get(Variable::TurnsElapsed), 0.0);

    for (intimacy_delta, tension_delta) in [
        (10.0, 10.0),
        (10.0, 5.0),
        (10.0, 5.0),
        (10.0, 5.0),
        (10.0, 5.0),
    ] {
        let outcome = evaluate_parameters(
            &format!(
                r#"{{"intimacyChange":{intimacy_delta},"tensionChange":{tension_delta},"mood":"turn"}}"#
            ),
            sim.variables.intimacy,
            sim.variables.tension,
        )
        .unwrap();
        sim.variables.set(Variable::Intimacy, outcome.intimacy);
        sim.variables.set(Variable::Tension, outcome.tension);
        sim.variables.set(Variable::TurnsElapsed, sim.variables.turns_elapsed + 1.0);
    }

    // 5 turns accumulate without hitting the clamp: intimacy 0+50=50,
    // tension 50+30=80. Mood advances from Normal to High.
    assert_eq!(sim.variables.get(Variable::Intimacy), 50.0);
    assert_eq!(sim.variables.get(Variable::Tension), 80.0);
    assert_eq!(sim.variables.get(Variable::TurnsElapsed), 5.0);
    assert_eq!(sim.variables.mood(), MoodState::High);
}

#[test]
fn positive_and_negative_choice_effects_clamp_intimacy_to_bounds() {
    // Positive choices raise intimacy, negative choices lower it; both are
    // clamped strictly to [0, 100].
    let mut intimacy = 50.0;

    // Large positive change clamps at 100.
    let outcome = evaluate_parameters(
        r#"{"intimacyChange":200,"tensionChange":0}"#,
        intimacy,
        50.0,
    )
    .unwrap();
    intimacy = outcome.intimacy;
    assert_eq!(intimacy, 100.0);

    // Large negative change clamps at 0, not below.
    let outcome = evaluate_parameters(
        r#"{"intimacyChange":-500,"tensionChange":0}"#,
        intimacy,
        50.0,
    )
    .unwrap();
    intimacy = outcome.intimacy;
    assert_eq!(intimacy, 0.0);

    // Mood follows the clamped tension independently of intimacy.
    let mut tension = 50.0;
    let outcome = evaluate_parameters(r#"{"tensionChange":20}"#, intimacy, tension).unwrap();
    tension = outcome.tension;
    assert_eq!(tension, 70.0);

    let variables = Variables {
        intimacy,
        tension,
        ..Variables::default()
    };
    assert_eq!(variables.mood(), MoodState::High);
}

#[test]
fn negative_choice_never_drops_intimacy_or_tension_below_zero() {
    let variables = Variables {
        intimacy: 5.0,
        tension: 10.0,
        ..Variables::default()
    };

    let outcome = evaluate_parameters(
        r#"{"intimacyChange":-1000,"tensionChange":-1000}"#,
        variables.intimacy,
        variables.tension,
    )
    .unwrap();

    assert_eq!(outcome.intimacy, 0.0);
    assert_eq!(outcome.tension, 0.0);
}

#[test]
fn persistence_json_roundtrip_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let db = anima_store::Database::open(&dir.path().join("dating.sqlite")).unwrap();
    let service = anima_core::dating_sim::DatingSimService::new(db.clone());

    let character_id = "character-alice";
    // Nothing persisted yet.
    assert_eq!(service.get_state(character_id).unwrap(), None);

    // Persist a mutated state as JSON (the wire shape the daemon stores).
    let state_json = r#"{"enabled":true,"variables":{"intimacy":73.0,"tension":41.0,"action_points":5.0,"time_of_day":12.0,"timer":0.0,"positive_score":0.0,"negative_score":0.0,"turns_elapsed":3.0}}"#;

    service.set_state(character_id, state_json).unwrap();

    // Read back through a fresh service handle (simulating daemon restart).
    let service2 = anima_core::dating_sim::DatingSimService::new(db);
    let restored = service2.get_state(character_id).unwrap().unwrap();
    assert_eq!(restored, state_json);

    // The JSON decodes into the expected dating-sim metrics.
    let parsed: serde_json::Value = serde_json::from_str(&restored).unwrap();
    assert_eq!(parsed["enabled"], true);
    assert_eq!(parsed["variables"]["intimacy"], 73.0);
    assert_eq!(parsed["variables"]["tension"], 41.0);
    assert_eq!(parsed["variables"]["turns_elapsed"], 3.0);
}

#[test]
fn settings_driven_evaluation_respects_intimacy_gating() {
    let settings = DatingSimSettings::default();
    assert!(settings.intimacy_gating);

    // With gating on, evaluated intimacy is applied.
    let outcome = evaluate_with_settings(
        r#"{"intimacyChange":25,"tensionChange":0}"#,
        50.0,
        50.0,
        &settings,
    )
    .unwrap();
    assert_eq!(outcome.intimacy, 75.0);

    // With gating off, intimacy is left at its current value regardless of
    // the evaluated change; tension still applies.
    let settings = DatingSimSettings {
        intimacy_gating: false,
        ..Default::default()
    };
    let outcome = evaluate_with_settings(
        r#"{"intimacyChange":999,"tensionChange":10}"#,
        50.0,
        50.0,
        &settings,
    )
    .unwrap();
    assert_eq!(outcome.intimacy, 50.0);
    assert_eq!(outcome.tension, 60.0);
}

#[test]
fn narrative_prompt_inputs_reflect_mood_and_intimacy() {
    let (system, user) = narrative_prompt_with_settings(
        "User: hello\nCharacter: hi there",
        Some(42.0),
        Some(10.5),
        &DatingSimSettings::default(),
    );

    assert!(system.contains("Current mood: 42"));
    assert!(system.contains("Current intimacy: 10.5"));
    assert!(system.contains("\"topics\""));
    assert!(user.contains("User: hello"));
    assert!(user.contains("Character: hi there"));
    assert!(user.ends_with(
        "Generate 4 options for what the User could say next and the subtitle."
    ));
}

#[test]
fn narrative_prompt_omits_non_finite_metrics_and_depth_crops_context() {
    // Non-finite mood/intimacy must not be interpolated.
    let (system, _) = narrative_prompt_with_settings(
        "ctx",
        Some(f64::NAN),
        Some(f64::INFINITY),
        &DatingSimSettings::default(),
    );
    assert!(!system.contains("Current mood"));
    assert!(!system.contains("Current intimacy"));

    // Context depth 1 keeps only the last newline-delimited entry.
    let settings = DatingSimSettings {
        context_depth: 1,
        ..Default::default()
    };
    let (_, user) = narrative_prompt_with_settings(
        "line one\nline two\nline three",
        None,
        None,
        &settings,
    );
    assert!(user.contains("line three"));
    assert!(!user.contains("line one"));
}

#[test]
fn storyline_choice_payload_is_validated_and_capped() {
    // Five choices are trimmed to four; each is capped at the wire limit.
    let long_choice = "x".repeat(600);
    let raw = format!(
        r#"{{"subtitle":"Hi","topics":["one","two","three","four","five","{long_choice}"]}}"#
    );
    let outcome = parse_narrative(&raw).unwrap();
    assert_eq!(outcome.choices.len(), 4);
    assert_eq!(outcome.choices, ["one", "two", "three", "four"]);

    // A single over-limit choice is capped at NARRATIVE_MAX_CHOICE_BYTES.
    let raw = format!(
        r#"{{"subtitle":"Hi","topics":["{long_choice}"]}}"#
    );
    let outcome = parse_narrative(&raw).unwrap();
    assert_eq!(outcome.choices.len(), 1);
    assert_eq!(outcome.choices[0].len(), NARRATIVE_MAX_CHOICE_BYTES);
}

#[test]
fn empty_or_blank_narrative_inputs_are_rejected_without_echoing_raw() {
    let err = parse_narrative("not json at all").unwrap_err();
    assert!(!err.to_string().contains("not json at all"));

    let err = parse_narrative(r#"{"subtitle":"   ","topics":["go"]}"#).unwrap_err();
    assert!(err.to_string().contains("subtitle"));

    let err = parse_narrative(r#"{"subtitle":"Hi","topics":[]}"#).unwrap_err();
    assert!(err.to_string().contains("choices"));

    let err = parse_narrative(r#"{"subtitle":"Hi","topics":["  ",""]}"#).unwrap_err();
    assert!(err.to_string().contains("choices"));
}

#[test]
fn choice_parsing_preserves_weights_and_indexed_ids() {
    let raw = r#"{"subtitle":"S","topics":["plain",{"text":"weighted","positive":5,"negative":-2},{"text":"obj"}]}"#;
    let parsed = parse_choices(raw).unwrap();

    assert_eq!(parsed.subtitle, "S");
    assert_eq!(parsed.choices.len(), 3);
    assert_eq!(
        parsed
            .choices
            .iter()
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>(),
        ["t0", "t1", "t2"]
    );
    assert_eq!(parsed.choices[0].text, "plain");
    assert_eq!(
        (
            parsed.choices[0].positive_score_change,
            parsed.choices[0].negative_score_change,
        ),
        (0.0, 0.0)
    );
    assert_eq!(parsed.choices[1].text, "weighted");
    assert_eq!(
        (
            parsed.choices[1].positive_score_change,
            parsed.choices[1].negative_score_change,
        ),
        (5.0, -2.0)
    );
    assert_eq!(parsed.choices[2].text, "obj");
    assert_eq!(
        (
            parsed.choices[2].positive_score_change,
            parsed.choices[2].negative_score_change,
        ),
        (0.0, 0.0)
    );
}
