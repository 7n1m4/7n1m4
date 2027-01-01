// SPDX-License-Identifier: MIT

//! Pure Amagami dating-sim state and tick core, ported from the deleted
//! Vue reference
//! `packages/stage-ui/src/stores/dating-sim.ts:28-49,163-196,502-508,593-622`
//! (web-death C3, `f40c2d277`).
//!
//! This module owns no store, daemon verb, DTO, wire type, persistence, event,
//! clock/rAF loop, inference hook, or terminal hook. The only "outcome" is a
//! returned value from a pure query.

/// The eight Amagami-inspired metrics of the Vue store's `variables` record.
///
/// Every value mirrors the TypeScript `number` as `f64`. Defaults are exact;
/// construction and the generic setter never clamp.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Variables {
    /// `Intimacy`.
    pub intimacy: f64,
    /// `Tension`.
    pub tension: f64,
    /// `ActionPoints`.
    pub action_points: f64,
    /// `TimeOfDay` (24-hour format).
    pub time_of_day: f64,
    /// `Timer` (choice countdown).
    pub timer: f64,
    /// `positiveScore`.
    pub positive_score: f64,
    /// `negativeScore`.
    pub negative_score: f64,
    /// `turnsElapsed`.
    pub turns_elapsed: f64,
}

impl Default for Variables {
    fn default() -> Self {
        Self {
            intimacy: 0.0,
            tension: 50.0,
            action_points: 5.0,
            time_of_day: 12.0,
            timer: 0.0,
            positive_score: 0.0,
            negative_score: 0.0,
            turns_elapsed: 0.0,
        }
    }
}

/// Typed key for one metric, standing in for the TS record's string keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variable {
    /// `Intimacy`.
    Intimacy,
    /// `Tension`.
    Tension,
    /// `ActionPoints`.
    ActionPoints,
    /// `TimeOfDay`.
    TimeOfDay,
    /// `Timer`.
    Timer,
    /// `positiveScore`.
    PositiveScore,
    /// `negativeScore`.
    NegativeScore,
    /// `turnsElapsed`.
    TurnsElapsed,
}

/// Strict mood classification from the Vue `mood` computed property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoodState {
    /// `t < 30`.
    Low,
    /// Neither high nor low.
    Normal,
    /// `t > 60` (without the max precondition).
    High,
    /// `i > 80 && t > 80`.
    Max,
}

impl Variables {
    fn slot(&self, variable: Variable) -> &f64 {
        match variable {
            Variable::Intimacy => &self.intimacy,
            Variable::Tension => &self.tension,
            Variable::ActionPoints => &self.action_points,
            Variable::TimeOfDay => &self.time_of_day,
            Variable::Timer => &self.timer,
            Variable::PositiveScore => &self.positive_score,
            Variable::NegativeScore => &self.negative_score,
            Variable::TurnsElapsed => &self.turns_elapsed,
        }
    }

    fn slot_mut(&mut self, variable: Variable) -> &mut f64 {
        match variable {
            Variable::Intimacy => &mut self.intimacy,
            Variable::Tension => &mut self.tension,
            Variable::ActionPoints => &mut self.action_points,
            Variable::TimeOfDay => &mut self.time_of_day,
            Variable::Timer => &mut self.timer,
            Variable::PositiveScore => &mut self.positive_score,
            Variable::NegativeScore => &mut self.negative_score,
            Variable::TurnsElapsed => &mut self.turns_elapsed,
        }
    }

    /// Raw getter (TS `getVariable`): no clamping or normalization.
    pub fn get(&self, variable: Variable) -> f64 {
        *self.slot(variable)
    }

    /// Raw setter (TS `setVariable`): no clamping, even for Intimacy/Tension.
    pub fn set(&mut self, variable: Variable, value: f64) {
        *self.slot_mut(variable) = value;
    }

    /// Classify the current metrics into a mood, using the TS strict
    /// comparisons (`> 80`, `> 60`, `< 30`) with no inclusive boundaries.
    pub fn mood(&self) -> MoodState {
        if self.intimacy > 80.0 && self.tension > 80.0 {
            MoodState::Max
        } else if self.tension > 60.0 {
            MoodState::High
        } else if self.tension < 30.0 {
            MoodState::Low
        } else {
            MoodState::Normal
        }
    }
}

/// Pure dating-sim state: an enabled flag plus the eight metrics.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DatingSim {
    /// Whether the dating sim is active (TS `enabled`).
    pub enabled: bool,
    /// The eight Amagami metrics.
    pub variables: Variables,
}

impl DatingSim {
    /// Activate the dating sim (no IPC preset or rAF loop is started here).
    pub fn enable(&mut self) {
        self.enabled = true;
    }

    /// Deactivate and restore all eight metric defaults (TS `disable`).
    pub fn disable(&mut self) {
        self.enabled = false;
        self.reset();
    }

    /// Mirror TS `toggleDatingSim`: disabling resets, enabling does not.
    pub fn toggle(&mut self) {
        if self.enabled {
            self.disable();
        } else {
            self.enable();
        }
    }

    /// Restore the exact eight metric defaults, leaving `enabled` untouched.
    pub fn reset(&mut self) {
        self.variables = Variables::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mood_thresholds_match_ts_boundaries() {
        let cases = [
            (81.0, 81.0, MoodState::Max),    // i > 80 && t > 80
            (90.0, 70.0, MoodState::High),   // t > 60
            (90.0, 20.0, MoodState::Low),    // t < 30
            (50.0, 60.0, MoodState::Normal), // strict t > 60, strict t < 30
            (80.0, 81.0, MoodState::High),   // i == 80 does not qualify for max
            (50.0, 30.0, MoodState::Normal), // t == 30 is not < 30
            (81.0, 80.0, MoodState::High),   // t == 80 is not > 80
        ];
        for (intimacy, tension, expected) in cases {
            let variables = Variables {
                intimacy,
                tension,
                ..Variables::default()
            };
            assert_eq!(variables.mood(), expected, "i={intimacy} t={tension}");
        }
    }

    #[test]
    fn defaults_match_ts_variables_exactly() {
        let v = Variables::default();
        assert_eq!(
            (
                v.intimacy,
                v.tension,
                v.action_points,
                v.time_of_day,
                v.timer,
                v.positive_score,
                v.negative_score,
                v.turns_elapsed,
            ),
            (0.0, 50.0, 5.0, 12.0, 0.0, 0.0, 0.0, 0.0)
        );
    }

    #[test]
    fn default_state_drives_initial_mood_and_survives_persistence() {
        // The persisted defaults are what a fresh session starts from, so the
        // observable starting point is checked through the service.
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Database::open(&dir.path().join("dating_sim.sqlite")).expect("open db");
        let service = DatingSimService::new(db);
        let fresh = DatingSim::default();

        // Tension 50 is neither > 60 nor < 30, so a fresh sim is Normal and
        // not Max despite intimacy being at its 0 floor.
        assert_eq!(fresh.variables.mood(), MoodState::Normal);

        let state_json = serde_json::to_string(&fresh.variables).expect("serialize defaults");
        assert!(service.get_state("char-a").unwrap().is_none());
        service.set_state("char-a", &state_json).unwrap();
        let stored = service
            .get_state("char-a")
            .unwrap()
            .expect("persisted state");
        let restored: Variables = serde_json::from_str(&stored).expect("deserialize state");
        assert_eq!(restored, Variables::default());
        assert_eq!(restored.get(Variable::ActionPoints), 5.0);
        assert_eq!(restored.get(Variable::TimeOfDay), 12.0);
        assert_eq!(
            DatingSimService::new(Database::open(&dir.path().join("dating_sim.sqlite")).unwrap())
                .get_state("char-a")
                .unwrap()
                .as_deref(),
            Some(stored.as_str())
        );

        // A mutated sim no longer matches the untouched defaults.
        let mut moved = fresh.clone();
        moved.variables.set(Variable::Tension, 70.0);
        assert_eq!(moved.variables.mood(), MoodState::High);
        assert_ne!(moved.variables, Variables::default());
    }

    #[test]
    fn get_set_round_trip_distinguishes_all_eight_slots() {
        let values = [
            (Variable::Intimacy, 1.0),
            (Variable::Tension, 2.0),
            (Variable::ActionPoints, 3.0),
            (Variable::TimeOfDay, 4.0),
            (Variable::Timer, 5.0),
            (Variable::PositiveScore, 6.0),
            (Variable::NegativeScore, 7.0),
            (Variable::TurnsElapsed, 8.0),
        ];
        let mut v = Variables::default();
        for (key, value) in values {
            v.set(key, value);
        }
        // Distinct values make a swapped slot mapping observable through the
        // public fields, not just through get()'s own mapping.
        assert_eq!(
            (
                v.intimacy,
                v.tension,
                v.action_points,
                v.time_of_day,
                v.timer,
                v.positive_score,
                v.negative_score,
                v.turns_elapsed,
            ),
            (1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0)
        );
        for (key, value) in values {
            assert_eq!(v.get(key), value, "getter mismatch for {key:?}");
        }

        // The generic setter stays raw, even for Intimacy/Tension.
        v.set(Variable::Intimacy, -7.0);
        assert_eq!(v.intimacy, -7.0);
        v.set(Variable::Tension, 500.0);
        assert_eq!(v.tension, 500.0);
        assert_eq!(v.get(Variable::Intimacy), -7.0);
    }

    #[test]
    fn lifecycle_toggle_disable_and_reset_restore_defaults() {
        let mut sim = DatingSim::default();
        assert!(!sim.enabled);

        sim.enable();
        assert!(sim.enabled);
        sim.variables.set(Variable::Intimacy, 81.0);
        sim.variables.set(Variable::Timer, 9.0);
        sim.variables.set(Variable::ActionPoints, 0.0);

        sim.disable();
        assert!(!sim.enabled);
        assert_eq!(
            sim.variables,
            Variables::default(),
            "disable restores all defaults"
        );

        sim.toggle();
        assert!(sim.enabled);
        sim.toggle();
        assert!(!sim.enabled);
        assert_eq!(sim.variables, Variables::default());

        sim.enable();
        sim.variables.set(Variable::Tension, 99.0);
        sim.reset();
        assert_eq!(sim.variables, Variables::default());
        assert!(sim.enabled, "reset leaves the enabled flag untouched");
    }
}

use anima_store::{Database, DatingSimStateRepo};
use anyhow::Result;

/// Apply an evaluation while respecting the intimacy progression toggle.
/// Tension and the model's mood remain independent of intimacy progression.
pub fn evaluate_with_settings(
    raw: &str,
    intimacy: f64,
    tension: f64,
    settings: &crate::settings::DatingSimSettings,
) -> Result<crate::dating_sim_choices::ParameterOutcome, crate::dating_sim_choices::ParseError> {
    let mut outcome = crate::dating_sim_choices::evaluate_parameters(raw, intimacy, tension)?;
    if !settings.intimacy_gating {
        outcome.intimacy = intimacy;
    }
    Ok(outcome)
}

/// Build narrative instructions using the saved gameplay preferences.
///
/// The wire context is a newline-separated transcript, so context depth keeps
/// the most recent transcript entries. Nonpositive depths retain one entry;
/// the gateway's independent 8 KiB input limit remains authoritative.
pub fn narrative_prompt_with_settings(
    context: &str,
    mood: Option<f64>,
    intimacy: Option<f64>,
    settings: &crate::settings::DatingSimSettings,
) -> (String, String) {
    let depth = usize::try_from(settings.context_depth.max(1)).unwrap_or(usize::MAX);
    let mut start = 0;
    for (seen, (index, _)) in context.rmatch_indices('\n').enumerate() {
        if seen + 1 == depth {
            start = index + 1;
            break;
        }
    }
    let intimacy = intimacy.filter(|_| settings.intimacy_gating);
    let (mut system, user) =
        crate::dating_sim_choices::narrative_prompt(&context[start..], mood, intimacy);
    let enabled = |value| if value { "enabled" } else { "disabled" };
    let mode_instruction = if settings.game_mode == "goal_driven" {
        "Pace the scene toward its score and turn goals without inventing current scores or a completed outcome."
    } else {
        "Let the conversation develop freely rather than forcing a score-based ending."
    };
    let branching_instruction = if settings.branching_choices {
        "Offer meaningfully different directions for the scene."
    } else {
        "Keep the suggested replies on the current story path without introducing new branches."
    };
    let pacing_instruction = if settings.lightning_rounds {
        "Keep the scene and suggestions brisk for a timed decision."
    } else {
        "Allow an unhurried response; do not invent a countdown."
    };
    let hints = format!(
        "\n[Dating Sim Settings]\nGame mode: {}\nMaximum score: {}\nMaximum turns: {}\nBranching choices: {}\nLightning rounds: {}\n{mode_instruction}\n{branching_instruction}\n{pacing_instruction}\n",
        settings.game_mode.trim(),
        settings.max_score,
        settings.max_turns,
        enabled(settings.branching_choices),
        enabled(settings.lightning_rounds),
    );
    // Keep the output-schema instruction last and unchanged.
    let position = system
        .find("\nYour output MUST be EXACTLY")
        .unwrap_or(system.len());
    system.insert_str(position, &hints);
    (system, user)
}

/// Daemon-side dating-sim state service, persisting `state_json` through the
/// `dating_sim_state` table and evaluating LLM payloads via
/// [`crate::dating_sim_choices`].
#[derive(Clone)]
pub struct DatingSimService {
    repo: DatingSimStateRepo,
}

impl DatingSimService {
    /// Create a service over the given database.
    pub fn new(db: Database) -> Self {
        Self {
            repo: DatingSimStateRepo::new(db),
        }
    }

    /// Read the persisted state JSON for `character_id`, if any.
    pub fn get_state(&self, character_id: &str) -> Result<Option<String>> {
        self.repo.get(character_id)
    }

    /// Persist (upsert) the state JSON for `character_id`.
    pub fn set_state(&self, character_id: &str, state_json: &str) -> Result<()> {
        self.repo.set(character_id, state_json)
    }

    /// Evaluate an `evaluateParameters` payload against the current metrics.
    pub fn evaluate(
        &self,
        raw: &str,
        intimacy: f64,
        tension: f64,
    ) -> Result<crate::dating_sim_choices::ParameterOutcome> {
        crate::dating_sim_choices::evaluate_parameters(raw, intimacy, tension)
            .map_err(|e| anyhow::anyhow!(e))
    }
}

#[cfg(test)]
mod tdd_w081_tests {
    use super::*;

    #[test]
    fn enable_preserves_variables_and_is_idempotent() {
        let mut sim = DatingSim::default();
        sim.variables.set(Variable::Intimacy, 42.0);
        sim.variables.set(Variable::TurnsElapsed, 3.0);

        sim.enable();
        sim.enable();

        assert!(sim.enabled);
        assert_eq!(sim.variables.get(Variable::Intimacy), 42.0);
        assert_eq!(sim.variables.get(Variable::TurnsElapsed), 3.0);
        assert_eq!(sim.variables.get(Variable::Tension), 50.0);
    }

    #[test]
    fn toggle_to_enable_preserves_variables_toggle_to_disable_resets() {
        let mut sim = DatingSim::default();
        sim.variables.set(Variable::PositiveScore, 7.0);

        sim.toggle();
        assert!(sim.enabled);
        assert_eq!(
            sim.variables.get(Variable::PositiveScore),
            7.0,
            "enabling via toggle must not reset metrics"
        );

        sim.toggle();
        assert!(!sim.enabled);
        assert_eq!(sim.variables, Variables::default());
    }

    #[test]
    fn reset_while_disabled_restores_defaults_and_stays_disabled() {
        let mut sim = DatingSim::default();
        sim.variables.set(Variable::Tension, 99.0);
        sim.variables.set(Variable::NegativeScore, 12.0);

        sim.reset();

        assert!(!sim.enabled, "reset must not flip the enabled flag on");
        assert_eq!(sim.variables, Variables::default());
    }

    #[test]
    fn disable_when_already_disabled_still_resets_variables() {
        let mut sim = DatingSim::default();
        sim.variables.set(Variable::ActionPoints, 0.0);
        sim.variables.set(Variable::TimeOfDay, 23.0);

        sim.disable();
        sim.disable();

        assert!(!sim.enabled);
        assert_eq!(sim.variables, Variables::default());
    }

    #[test]
    fn setting_one_variable_leaves_all_other_slots_at_defaults() {
        let keys = [
            Variable::Intimacy,
            Variable::Tension,
            Variable::ActionPoints,
            Variable::TimeOfDay,
            Variable::Timer,
            Variable::PositiveScore,
            Variable::NegativeScore,
            Variable::TurnsElapsed,
        ];
        let defaults = Variables::default();
        for &key in &keys {
            let mut v = Variables::default();
            v.set(key, 42.5);
            assert_eq!(v.get(key), 42.5, "targeted slot for {key:?}");
            for &other in &keys {
                if other != key {
                    assert_eq!(
                        v.get(other),
                        defaults.get(other),
                        "setting {key:?} must not disturb {other:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn mood_follows_setter_sequence_across_all_states() {
        let mut v = Variables::default();
        assert_eq!(v.mood(), MoodState::Normal);

        v.set(Variable::Tension, 29.0);
        assert_eq!(v.mood(), MoodState::Low);

        v.set(Variable::Tension, 45.0);
        assert_eq!(v.mood(), MoodState::Normal);

        v.set(Variable::Tension, 61.0);
        assert_eq!(v.mood(), MoodState::High);

        v.set(Variable::Intimacy, 81.0);
        v.set(Variable::Tension, 81.0);
        assert_eq!(v.mood(), MoodState::Max);

        // Dropping intimacy to the strict boundary loses Max but keeps High.
        v.set(Variable::Intimacy, 80.0);
        assert_eq!(v.mood(), MoodState::High);
    }

    #[test]
    fn mood_with_extreme_and_just_inside_threshold_values() {
        let mut v = Variables::default();

        v.set(Variable::Tension, 29.999);
        assert_eq!(v.mood(), MoodState::Low);

        v.set(Variable::Tension, 60.001);
        assert_eq!(v.mood(), MoodState::High);

        // Huge tension alone is High, never Max, without intimacy > 80.
        v.set(Variable::Tension, 500.0);
        v.set(Variable::Intimacy, -10.0);
        assert_eq!(v.mood(), MoodState::High);

        v.set(Variable::Intimacy, 80.001);
        v.set(Variable::Tension, 80.001);
        assert_eq!(v.mood(), MoodState::Max);

        v.set(Variable::Tension, -100.0);
        assert_eq!(v.mood(), MoodState::Low);
    }

    #[test]
    fn repeated_set_last_value_wins_and_clone_is_independent() {
        let mut v = Variables::default();
        v.set(Variable::Timer, 1.0);
        v.set(Variable::Timer, 2.0);
        v.set(Variable::Timer, 3.0);
        assert_eq!(v.get(Variable::Timer), 3.0);

        let mut clone = v.clone();
        clone.set(Variable::Timer, 9.0);
        assert_eq!(
            v.get(Variable::Timer),
            3.0,
            "mutating a clone must not leak back"
        );
        assert_eq!(clone.get(Variable::Timer), 9.0);
        assert_ne!(v, clone);
    }

    #[test]
    fn default_sim_equals_fresh_sim_and_differs_after_mutation() {
        let fresh = DatingSim::default();
        assert!(!fresh.enabled);
        assert_eq!(fresh.variables, Variables::default());
        assert_eq!(fresh, DatingSim::default());

        let mut mutated = fresh.clone();
        mutated.variables.set(Variable::Intimacy, 1.0);
        assert_ne!(mutated, fresh);

        mutated.reset();
        assert_eq!(mutated, fresh, "reset restores equality with a fresh sim");
    }
}
