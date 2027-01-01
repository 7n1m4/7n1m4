// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Pure intrusion-prompt formatters, ported from the deleted
//! `packages/stage-ui/src/stores/chat/intrusions.ts` (final form at
//! `2382e6787`; default templates from
//! `packages/stage-ui/src/constants/prompts/character-defaults.ts` at the
//! same commit — note the dream/journal defaults there carry bracket
//! headers of their own, unlike the earlier `594cc5257` text).
//!
//! An "intrusion" is a piece of character-internal context (a dream, a
//! journal moment, an artwork, a dating-sim climax) that is folded into
//! one turn's system prompt and then consumed. The formatters here are
//! pure: inputs are typed structs, `now_ms` is passed in, and an empty
//! `String` means "gate closed, inject nothing". Staging and leasing of
//! journal/artistry moments live in [`crate::chat::ChatService`]; dream
//! values are read from the active card's `dreamState` at prompt-build
//! time and are not staged in memory.

/// Default dream intrusion template (final form at `2382e6787`):
/// `{timeToDream}` is the elapsed minutes since the dream timestamp and
/// `{insertEchoChips}` is the pending-chip list joined with `, `.
pub const DEFAULT_DREAM_INTRUSION_PROMPT: &str = "[TRANSIENT SUBJECTIVE EXPERIENCE]\nYou just spoke with the user {timeToDream} minutes ago, and in the time since, you had a dream about: {insertEchoChips}.\nThis is an internal subjective dream reflection, not evidence that the dream events occurred in physical reality.\nFor this turn only, continue to address the user and find a natural way to work in that you had a dream and what it was about as part of your response.";

/// Default journal intrusion template (final form at `2382e6787`):
/// `{timeSinceJournal}` is the elapsed minutes since the entry timestamp
/// and `{journalEntryText}` is the staged entry text.
pub const DEFAULT_JOURNAL_INTRUSION_PROMPT: &str = "[INSPECTIVE JOURNAL REFLECTION]\nYou just wrote the following entry in your personal journal {timeSinceJournal} minutes ago:\n\"{journalEntryText}\"\nThis reflects your private thoughts at the time. For this turn only, continue the conversation and find a natural way to reflect on this action, the feelings you recorded, or your state of mind in your response.";

/// Default artistry intrusion template: `{imagePrompt}` is the staged
/// image prompt. Carries no elapsed-minutes token.
pub const DEFAULT_ARTISTRY_INTRUSION_PROMPT: &str = "You just finished creating a new artwork of: \"{imagePrompt}\".\nFor this turn only, continue the conversation and find a natural way to reference or react to having just made this creation.";

/// Inputs for [`format_climax_prompt`], mirroring the TS `ClimaxInput`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClimaxInput {
    /// Whether the dating sim is enabled.
    pub enabled: bool,
    /// Game mode; only `"goal_driven"` can climax.
    pub game_mode: Option<String>,
    /// `positiveScore` metric (`?? 0` when absent).
    pub positive_score: Option<f64>,
    /// `negativeScore` metric (`?? 0` when absent).
    pub negative_score: Option<f64>,
    /// Score cap (`?? 0` when absent).
    pub max_score: Option<f64>,
    /// Turn cap (`?? 0` when absent).
    pub max_turns: Option<f64>,
    /// Assistant messages already in the session (`?? 0` when absent).
    /// The formatter adds 1 itself (the turn about to be generated).
    pub assistant_turn_count: Option<f64>,
}

/// Inputs for [`format_dream_prompt`], mirroring the TS `DreamIntrusionInput`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DreamIntrusionInput {
    /// `dreamState.injectDreamContext` (`None` = false).
    pub inject_dream_context: Option<bool>,
    /// `dreamState.pendingDreamChips`; empty/`None` closes the gate.
    pub pending_dream_chips: Option<Vec<String>>,
    /// `dreamState.pendingDreamTimestamp`; absent means "now" (elapsed 1).
    pub pending_dream_timestamp: Option<f64>,
    /// Card-authored template; `None`/empty falls back to
    /// [`DEFAULT_DREAM_INTRUSION_PROMPT`].
    pub template: Option<String>,
    /// Current time in unix ms (passed in for testability).
    pub now_ms: i64,
}

/// Inputs for [`format_journal_prompt`], mirroring the TS
/// `JournalIntrusionInput`. The gate mirrors the TS `hasEntry` default:
/// an entry is present when `has_entry` is set, else when `entry_text`
/// is `Some` — so an empty-string entry still formats.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JournalIntrusionInput {
    /// `textJournal.injectJournalContext` (`None` = false).
    pub inject_journal_context: Option<bool>,
    /// Explicit entry-presence override (TS `hasEntry`).
    pub has_entry: Option<bool>,
    /// Staged entry text.
    pub entry_text: Option<String>,
    /// Staged entry timestamp (unix ms); absent means "now".
    pub timestamp: Option<f64>,
    /// Card-authored template; `None`/empty falls back to
    /// [`DEFAULT_JOURNAL_INTRUSION_PROMPT`].
    pub template: Option<String>,
    /// Current time in unix ms (passed in for testability).
    pub now_ms: i64,
}

/// Inputs for [`format_artistry_prompt`], mirroring the TS
/// `ArtistryIntrusionInput`. Same `hasEntry` defaulting as the journal
/// formatter, keyed on `prompt`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArtistryIntrusionInput {
    /// `artistry.injectArtistryContext` (`None` = false).
    pub inject_artistry_context: Option<bool>,
    /// Explicit entry-presence override (TS `hasEntry`).
    pub has_entry: Option<bool>,
    /// Staged image prompt.
    pub prompt: Option<String>,
    /// Card-authored template; `None`/empty falls back to
    /// [`DEFAULT_ARTISTRY_INTRUSION_PROMPT`].
    pub template: Option<String>,
}

/// Elapsed whole minutes, JS `Math.max(1, Math.round(ms / 60000))`:
/// JS `Math.round` sends halves toward +infinity, unlike Rust `f64::round`
/// (half away from zero); the inputs here are non-negative in practice,
/// and `(ms + 30000) / 60000` floor division matches JS for `ms >= 0`.
fn elapsed_minutes(now_ms: i64, timestamp_ms: f64) -> i64 {
    let delta = now_ms as f64 - timestamp_ms;
    let minutes = ((delta + 30_000.0) / 60_000.0).floor();
    (minutes as i64).max(1)
}

/// Replace the first occurrence of `token`, exactly like JS
/// `String.prototype.replace` with a string pattern. The historical
/// formatters substituted each token once; a second occurrence in a
/// card-authored template is left literal.
fn replace_first(text: &str, token: &str, replacement: &str) -> String {
    match text.find(token) {
        Some(index) => {
            let mut out = String::with_capacity(text.len() + replacement.len());
            out.push_str(&text[..index]);
            out.push_str(replacement);
            out.push_str(&text[index + token.len()..]);
            out
        }
        None => text.to_string(),
    }
}

/// Render an `f64` metric the way JS template interpolation does for the
/// integral values these metrics hold (`10`, not `10.0`); fractional
/// values fall back to Rust's shortest representation, which agrees with
/// JS for the magnitudes involved.
fn js_number(value: f64) -> String {
    if value == value.trunc() && value.abs() < 1e21 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// Format the dating-sim climax resolution prompt.
///
/// Gate: `enabled && gameMode == "goal_driven"`. Win is
/// `pos >= maxScore || (turns + 1 >= maxTurns && pos > neg)`; loss is
/// `neg >= maxScore || (turns + 1 >= maxTurns && neg >= pos)` — so a
/// tie at `maxTurns` is a DEFEAT. These are the exact historical
/// predicates; changing the tie rule would change the ported behavior.
/// The outcome is VICTORY whenever the win predicate holds (win is
/// checked first), otherwise DEFEAT. Returns an empty string when
/// neither predicate holds.
pub fn format_climax_prompt(input: &ClimaxInput) -> String {
    if !input.enabled || input.game_mode.as_deref() != Some("goal_driven") {
        return String::new();
    }
    let pos = input.positive_score.unwrap_or(0.0);
    let neg = input.negative_score.unwrap_or(0.0);
    let max_score = input.max_score.unwrap_or(0.0);
    let max_turns = input.max_turns.unwrap_or(0.0);
    let turns = input.assistant_turn_count.unwrap_or(0.0);

    let is_win = pos >= max_score || ((turns + 1.0) >= max_turns && pos > neg);
    let is_loss = neg >= max_score || ((turns + 1.0) >= max_turns && neg >= pos);
    if !is_win && !is_loss {
        return String::new();
    }
    let climax_state = if is_win { "VICTORY" } else { "DEFEAT" };
    format!(
        "[DATING SIM CLIMAX RESOLUTION]\nThe Dating Sim session has ended. The user has achieved the climax state: {climax_state}.\nFinal metrics: Intimacy Connection: {}/{}, Tension/Friction: {}/{}, Turns Elapsed: {}/{}.\n\nYou must now react to this outcome and provide a rich, narrative-driven climax reaction to resolve this storyline/arc. Break standard reply length limits if necessary to provide a complete, satisfying story resolution. Do not generate choices, suggestions, or prompt instructions anymore.",
        js_number(pos),
        js_number(max_score),
        js_number(neg),
        js_number(max_score),
        js_number(turns + 1.0),
        js_number(max_turns),
    )
}

/// Format the dream intrusion prompt. Gate:
/// `injectDreamContext && pendingDreamChips` non-empty. Elapsed minutes
/// are `max(1, round((now - timestamp) / 60000))`; chips join with `, `.
///
/// Timestamp parity with the historical TS: it used
/// `pendingDreamTimestamp || nowMs`, so an absent, zero, or non-finite
/// timestamp falls back to `now` (elapsed 1). The journal formatter
/// below used `??` instead, which preserves a zero timestamp — the
/// asymmetry is intentional and pinned by tests.
pub fn format_dream_prompt(input: &DreamIntrusionInput) -> String {
    if !input.inject_dream_context.unwrap_or(false) {
        return String::new();
    }
    let Some(chips) = input.pending_dream_chips.as_ref().filter(|c| !c.is_empty()) else {
        return String::new();
    };
    let now = input.now_ms as f64;
    let timestamp = input
        .pending_dream_timestamp
        .filter(|ts| *ts != 0.0 && ts.is_finite())
        .unwrap_or(now);
    let elapsed = elapsed_minutes(input.now_ms, timestamp);
    let template = input
        .template
        .as_deref()
        .filter(|t| !t.is_empty())
        .unwrap_or(DEFAULT_DREAM_INTRUSION_PROMPT);
    let text = replace_first(template, "{timeToDream}", &elapsed.to_string());
    replace_first(&text, "{insertEchoChips}", &chips.join(", "))
}

/// Format the journal intrusion prompt. Gate:
/// `injectJournalContext` and an entry present (`has_entry`, defaulting
/// to `entry_text.is_some()`). Elapsed minutes use the same
/// `max(1, round(...))` rule as the dream formatter.
pub fn format_journal_prompt(input: &JournalIntrusionInput) -> String {
    if !input.inject_journal_context.unwrap_or(false) {
        return String::new();
    }
    let has_entry = input.has_entry.unwrap_or(input.entry_text.is_some());
    if !has_entry {
        return String::new();
    }
    let timestamp = input.timestamp.unwrap_or(input.now_ms as f64);
    let elapsed = elapsed_minutes(input.now_ms, timestamp);
    let template = input
        .template
        .as_deref()
        .filter(|t| !t.is_empty())
        .unwrap_or(DEFAULT_JOURNAL_INTRUSION_PROMPT);
    let text = replace_first(template, "{timeSinceJournal}", &elapsed.to_string());
    replace_first(
        &text,
        "{journalEntryText}",
        input.entry_text.as_deref().unwrap_or(""),
    )
}

/// Format the artistry intrusion prompt. Gate:
/// `injectArtistryContext` and an entry present (`has_entry`, defaulting
/// to `prompt.is_some()`). No elapsed-minutes token.
pub fn format_artistry_prompt(input: &ArtistryIntrusionInput) -> String {
    if !input.inject_artistry_context.unwrap_or(false) {
        return String::new();
    }
    let has_entry = input.has_entry.unwrap_or(input.prompt.is_some());
    if !has_entry {
        return String::new();
    }
    let template = input
        .template
        .as_deref()
        .filter(|t| !t.is_empty())
        .unwrap_or(DEFAULT_ARTISTRY_INTRUSION_PROMPT);
    replace_first(
        template,
        "{imagePrompt}",
        input.prompt.as_deref().unwrap_or(""),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dream(chips: Option<Vec<&str>>, ts: Option<f64>, now: i64) -> DreamIntrusionInput {
        DreamIntrusionInput {
            inject_dream_context: Some(true),
            pending_dream_chips: chips.map(|c| c.iter().map(|s| s.to_string()).collect()),
            pending_dream_timestamp: ts,
            now_ms: now,
            ..DreamIntrusionInput::default()
        }
    }

    fn journal(
        entry: Option<&str>,
        ts: Option<f64>,
        now: i64,
        template: Option<&str>,
    ) -> JournalIntrusionInput {
        JournalIntrusionInput {
            inject_journal_context: Some(true),
            entry_text: entry.map(str::to_string),
            timestamp: ts,
            template: template.map(str::to_string),
            now_ms: now,
            ..JournalIntrusionInput::default()
        }
    }

    fn climax(
        pos: f64,
        neg: f64,
        max_score: f64,
        max_turns: f64,
        assistant_turns: f64,
    ) -> ClimaxInput {
        ClimaxInput {
            enabled: true,
            game_mode: Some("goal_driven".to_string()),
            positive_score: Some(pos),
            negative_score: Some(neg),
            max_score: Some(max_score),
            max_turns: Some(max_turns),
            assistant_turn_count: Some(assistant_turns),
        }
    }

    // --- climax -----------------------------------------------------------

    #[test]
    fn climax_gate_requires_enabled_goal_driven() {
        let mut input = climax(10.0, 0.0, 10.0, 15.0, 5.0);
        input.enabled = false;
        assert_eq!(format_climax_prompt(&input), "");

        let mut input = climax(10.0, 0.0, 10.0, 15.0, 5.0);
        input.game_mode = Some("free_play".to_string());
        assert_eq!(format_climax_prompt(&input), "");

        let mut input = climax(10.0, 0.0, 10.0, 15.0, 5.0);
        input.game_mode = None;
        assert_eq!(format_climax_prompt(&input), "");
    }

    #[test]
    fn climax_below_thresholds_is_empty() {
        assert_eq!(format_climax_prompt(&climax(3.0, 2.0, 10.0, 10.0, 4.0)), "");
        // One turn short of maxTurns with no score cap reached.
        assert_eq!(format_climax_prompt(&climax(8.0, 4.0, 10.0, 5.0, 3.0)), "");
    }

    #[test]
    fn climax_victory_on_positive_score_cap_exact_text() {
        let prompt = format_climax_prompt(&climax(10.0, 4.0, 10.0, 15.0, 5.0));
        assert_eq!(
            prompt,
            "[DATING SIM CLIMAX RESOLUTION]\nThe Dating Sim session has ended. The user has achieved the climax state: VICTORY.\nFinal metrics: Intimacy Connection: 10/10, Tension/Friction: 4/10, Turns Elapsed: 6/15.\n\nYou must now react to this outcome and provide a rich, narrative-driven climax reaction to resolve this storyline/arc. Break standard reply length limits if necessary to provide a complete, satisfying story resolution. Do not generate choices, suggestions, or prompt instructions anymore."
        );
    }

    #[test]
    fn climax_defeat_on_negative_score_cap() {
        let prompt = format_climax_prompt(&climax(2.0, 10.0, 10.0, 15.0, 5.0));
        assert!(prompt.contains("climax state: DEFEAT."));
        assert!(prompt.contains("Tension/Friction: 10/10"));
    }

    #[test]
    fn climax_win_checked_first_when_both_caps_reached() {
        // pos >= maxScore AND neg >= maxScore: the historical predicates
        // make both true; win is checked first, so VICTORY.
        let prompt = format_climax_prompt(&climax(10.0, 10.0, 10.0, 15.0, 5.0));
        assert!(prompt.contains("climax state: VICTORY."));
    }

    #[test]
    fn climax_victory_at_max_turns_when_ahead() {
        let prompt = format_climax_prompt(&climax(8.0, 4.0, 10.0, 5.0, 4.0));
        assert!(prompt.contains("climax state: VICTORY."));
        assert!(prompt.contains("Turns Elapsed: 5/5"));
    }

    #[test]
    fn climax_tie_at_max_turns_is_defeat() {
        let prompt = format_climax_prompt(&climax(6.0, 6.0, 10.0, 5.0, 4.0));
        assert!(prompt.contains("climax state: DEFEAT."));
        assert!(prompt.contains("Turns Elapsed: 5/5"));
    }

    #[test]
    fn climax_behind_at_max_turns_is_defeat() {
        let prompt = format_climax_prompt(&climax(4.0, 8.0, 10.0, 5.0, 4.0));
        assert!(prompt.contains("climax state: DEFEAT."));
    }

    #[test]
    fn climax_defaults_absent_metrics_to_zero() {
        // All-None with the gate open: pos >= maxScore is 0 >= 0, a win,
        // exactly as the TS `?? 0` defaults behave.
        let input = ClimaxInput {
            enabled: true,
            game_mode: Some("goal_driven".to_string()),
            ..ClimaxInput::default()
        };
        let prompt = format_climax_prompt(&input);
        assert!(prompt.contains("climax state: VICTORY."));
        assert!(
            prompt.contains("Intimacy Connection: 0/0, Tension/Friction: 0/0, Turns Elapsed: 1/0")
        );
    }

    // --- dream ----------------------------------------------------------

    #[test]
    fn dream_gate_closed_when_disabled_or_no_chips() {
        let now = 100_000_000;
        let mut input = dream(Some(vec!["stargazing"]), Some(now as f64), now);
        input.inject_dream_context = Some(false);
        assert_eq!(format_dream_prompt(&input), "");

        let input = dream(Some(vec![]), Some(now as f64), now);
        assert_eq!(format_dream_prompt(&input), "");

        let input = dream(None, Some(now as f64), now);
        assert_eq!(format_dream_prompt(&input), "");

        let mut input = dream(Some(vec!["stargazing"]), Some(now as f64), now);
        input.inject_dream_context = None;
        assert_eq!(format_dream_prompt(&input), "");
    }

    #[test]
    fn dream_default_template_exact() {
        let now = 100_000_000;
        let input = dream(
            Some(vec!["midnight ocean", "shooting star"]),
            Some((now - 300_000) as f64),
            now,
        );
        assert_eq!(
            format_dream_prompt(&input),
            "[TRANSIENT SUBJECTIVE EXPERIENCE]\nYou just spoke with the user 5 minutes ago, and in the time since, you had a dream about: midnight ocean, shooting star.\nThis is an internal subjective dream reflection, not evidence that the dream events occurred in physical reality.\nFor this turn only, continue to address the user and find a natural way to work in that you had a dream and what it was about as part of your response."
        );
    }

    #[test]
    fn dream_custom_template_and_first_occurrence_only() {
        let now = 1000 + 120_000;
        let mut input = dream(Some(vec!["rainy cafe"]), Some(1000.0), now);
        input.template =
            Some("Custom dream prompt: {timeToDream}m ago about {insertEchoChips}.".to_string());
        assert_eq!(
            format_dream_prompt(&input),
            "Custom dream prompt: 2m ago about rainy cafe."
        );

        // JS String.replace with a string pattern replaces only the
        // first occurrence; the second token stays literal.
        let mut input = dream(Some(vec!["a", "b"]), Some(0.0), 60_000);
        input.template = Some("{insertEchoChips} / {insertEchoChips}".to_string());
        assert_eq!(format_dream_prompt(&input), "a, b / {insertEchoChips}");

        // Empty/absent card template falls back to the default (TS `||`).
        let mut input = dream(Some(vec!["x"]), Some(0.0), 60_000);
        input.template = Some(String::new());
        assert!(format_dream_prompt(&input).contains("[TRANSIENT SUBJECTIVE EXPERIENCE]"));
    }

    // --- journal ----------------------------------------------------------

    #[test]
    fn journal_gate_closed_when_disabled_or_missing() {
        let now = 1000;
        let mut input = journal(Some("My thoughts"), None, now, None);
        input.inject_journal_context = Some(false);
        assert_eq!(format_journal_prompt(&input), "");

        let input = journal(None, None, now, None);
        assert_eq!(format_journal_prompt(&input), "");

        let mut input = journal(None, None, now, None);
        input.has_entry = Some(false);
        assert_eq!(format_journal_prompt(&input), "");

        let mut input = journal(Some("My thoughts"), None, now, None);
        input.inject_journal_context = None;
        assert_eq!(format_journal_prompt(&input), "");
    }

    #[test]
    fn journal_empty_entry_still_formats_when_has_entry() {
        // Ported TS test: hasEntry true with an empty entry formats,
        // preserving the historical staging-clear behavior.
        let mut input = journal(Some(""), None, 1000, Some("Reflect on: {journalEntryText}"));
        input.has_entry = Some(true);
        assert_eq!(format_journal_prompt(&input), "Reflect on: ");

        // hasEntry true with no text at all also formats (text defaults '').
        let mut input = journal(None, None, 1000, Some("Reflect on: {journalEntryText}"));
        input.has_entry = Some(true);
        assert_eq!(format_journal_prompt(&input), "Reflect on: ");
    }

    #[test]
    fn journal_default_template_exact() {
        let now = 100_000_000;
        let input = journal(
            Some("Today was quiet and reflective."),
            Some((now - 600_000) as f64),
            now,
            None,
        );
        assert_eq!(
            format_journal_prompt(&input),
            "[INSPECTIVE JOURNAL REFLECTION]\nYou just wrote the following entry in your personal journal 10 minutes ago:\n\"Today was quiet and reflective.\"\nThis reflects your private thoughts at the time. For this turn only, continue the conversation and find a natural way to reflect on this action, the feelings you recorded, or your state of mind in your response."
        );
    }

    #[test]
    fn journal_custom_template() {
        let input = journal(
            Some("Special event"),
            Some(1000.0),
            1000 + 180_000,
            Some("Note from {timeSinceJournal}m: {journalEntryText}"),
        );
        assert_eq!(format_journal_prompt(&input), "Note from 3m: Special event");
    }

    // --- artistry ---------------------------------------------------------

    #[test]
    fn artistry_gate_closed_when_disabled_or_missing() {
        let input = ArtistryIntrusionInput {
            inject_artistry_context: Some(false),
            prompt: Some("A cozy fireplace".to_string()),
            ..ArtistryIntrusionInput::default()
        };
        assert_eq!(format_artistry_prompt(&input), "");

        let input = ArtistryIntrusionInput {
            inject_artistry_context: Some(true),
            has_entry: Some(false),
            ..ArtistryIntrusionInput::default()
        };
        assert_eq!(format_artistry_prompt(&input), "");

        let input = ArtistryIntrusionInput {
            inject_artistry_context: Some(true),
            ..ArtistryIntrusionInput::default()
        };
        assert_eq!(format_artistry_prompt(&input), "");

        let input = ArtistryIntrusionInput {
            prompt: Some("A cozy fireplace".to_string()),
            ..ArtistryIntrusionInput::default()
        };
        assert_eq!(format_artistry_prompt(&input), "", "None flag = false");
    }

    #[test]
    fn artistry_empty_prompt_still_formats_when_has_entry() {
        let input = ArtistryIntrusionInput {
            inject_artistry_context: Some(true),
            has_entry: Some(true),
            prompt: Some(String::new()),
            template: Some("Art generated: {imagePrompt}".to_string()),
        };
        assert_eq!(format_artistry_prompt(&input), "Art generated: ");
    }

    #[test]
    fn artistry_default_template_exact() {
        let input = ArtistryIntrusionInput {
            inject_artistry_context: Some(true),
            prompt: Some("A neon-lit cyberpunk alleyway".to_string()),
            ..ArtistryIntrusionInput::default()
        };
        assert_eq!(
            format_artistry_prompt(&input),
            "You just finished creating a new artwork of: \"A neon-lit cyberpunk alleyway\".\nFor this turn only, continue the conversation and find a natural way to reference or react to having just made this creation."
        );
    }

    #[test]
    fn artistry_custom_template() {
        let input = ArtistryIntrusionInput {
            inject_artistry_context: Some(true),
            prompt: Some("Sunset over mountains".to_string()),
            template: Some("Art generated: {imagePrompt}".to_string()),
            ..ArtistryIntrusionInput::default()
        };
        assert_eq!(
            format_artistry_prompt(&input),
            "Art generated: Sunset over mountains"
        );
    }

    // --- elapsed rounding ---------------------------------------------------

    #[test]
    fn elapsed_minutes_rounding_boundaries_match_js() {
        // JS Math.max(1, Math.round(delta / 60000)):
        // 0s -> 0 -> clamped 1; 29s -> 0 -> 1; 30s -> round(0.5)=1;
        // 59s -> round(0.983)=1; 60s -> 1; 89s -> 1; 90s -> round(1.5)=2;
        // 150s -> round(2.5)=3 (half toward +infinity, not banker's).
        let cases: [(i64, i64); 8] = [
            (0, 1),
            (29_000, 1),
            (30_000, 1),
            (59_000, 1),
            (60_000, 1),
            (89_000, 1),
            (90_000, 2),
            (150_000, 3),
        ];
        for (delta_ms, expected) in cases {
            let ts = 1_000_000.0;
            let input = dream(Some(vec!["x"]), Some(ts), ts as i64 + delta_ms);
            let out = format_dream_prompt(&input);
            assert!(
                out.contains(&format!("user {expected} minutes ago")),
                "delta {delta_ms}ms: expected {expected} minutes in {out:?}"
            );
        }
    }

    #[test]
    fn dream_zero_or_nonfinite_timestamp_falls_back_to_now() {
        // JS `||`: 0 is falsy, so Some(0.0) behaves like absent -> 1.
        let now = 100_000_000;
        let input = dream(Some(vec!["x"]), Some(0.0), now);
        assert!(format_dream_prompt(&input).contains("user 1 minutes ago"));

        for ts in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let input = dream(Some(vec!["x"]), Some(ts), now);
            assert!(
                format_dream_prompt(&input).contains("user 1 minutes ago"),
                "ts {ts} must fall back to now"
            );
        }

        // Journal used `??`: Some(0.0) is preserved, giving the full
        // epoch-relative elapsed (100000000ms -> 1667 minutes).
        let input = journal(Some("entry"), Some(0.0), now, None);
        assert!(format_journal_prompt(&input).contains("journal 1667 minutes ago"));
    }

    #[test]
    fn elapsed_minutes_absent_or_future_timestamp_is_one() {
        let now = 100_000_000;
        // Absent timestamp defaults to now -> 0 -> clamped 1.
        let input = dream(Some(vec!["x"]), None, now);
        assert!(format_dream_prompt(&input).contains("user 1 minutes ago"));

        // Future timestamp -> negative elapsed -> clamped 1.
        let input = dream(Some(vec!["x"]), Some((now + 300_000) as f64), now);
        assert!(format_dream_prompt(&input).contains("user 1 minutes ago"));

        // Journal shares the helper.
        let input = journal(Some("entry"), Some((now + 60_000) as f64), now, None);
        assert!(format_journal_prompt(&input).contains("journal 1 minutes ago"));
    }
}

#[cfg(test)]
mod tdd_w083_tests {
    use super::*;

    #[test]
    fn elapsed_minutes_direct_boundaries_and_clamp() {
        assert_eq!(elapsed_minutes(0, 0.0), 1);
        assert_eq!(elapsed_minutes(89_999, 0.0), 1);
        assert_eq!(elapsed_minutes(90_000, 0.0), 2);
        assert_eq!(elapsed_minutes(149_999, 0.0), 2);
        assert_eq!(elapsed_minutes(150_000, 0.0), 3);
        assert_eq!(elapsed_minutes(3_600_000, 0.0), 60);
        // Future timestamp: negative delta floors below zero, clamped to 1.
        assert_eq!(elapsed_minutes(0, 60_000.0), 1);
        assert_eq!(elapsed_minutes(1_000, 10_000_000.0), 1);
    }

    #[test]
    fn replace_first_missing_repeated_and_self_referential() {
        assert_eq!(replace_first("hello", "x", "y"), "hello");
        assert_eq!(replace_first("", "x", "y"), "");
        // Only first occurrence replaced; replacement not rescanned.
        assert_eq!(
            replace_first("{x} and {x}", "{x}", "A{x}B"),
            "A{x}B and {x}"
        );
        // Empty token is found at index 0 by str::find.
        assert_eq!(replace_first("abc", "", "-"), "-abc");
        assert_eq!(replace_first("abc", "b", ""), "ac");

        for (template, entry, expected) in [
            (
                "J[{journalEntryText}] / {journalEntryText}",
                "A{journalEntryText}B",
                "J[A{journalEntryText}B] / {journalEntryText}",
            ),
            ("J[no token]", "A{journalEntryText}B", "J[no token]"),
            ("J[{journalEntryText}]", "", "J[]"),
        ] {
            assert_eq!(
                format_journal_prompt(&JournalIntrusionInput {
                    inject_journal_context: Some(true),
                    entry_text: Some(entry.into()),
                    template: Some(template.into()),
                    ..Default::default()
                }),
                expected
            );
        }
        for (template, prompt, expected) in [
            (
                "A[{imagePrompt}] / {imagePrompt}",
                "B{imagePrompt}C",
                "A[B{imagePrompt}C] / {imagePrompt}",
            ),
            ("A[no token]", "B{imagePrompt}C", "A[no token]"),
            ("A[{imagePrompt}]", "", "A[]"),
        ] {
            assert_eq!(
                format_artistry_prompt(&ArtistryIntrusionInput {
                    inject_artistry_context: Some(true),
                    prompt: Some(prompt.into()),
                    template: Some(template.into()),
                    ..Default::default()
                }),
                expected
            );
        }
    }

    #[test]
    fn js_number_integral_and_fractional_rendering() {
        assert_eq!(js_number(0.0), "0");
        assert_eq!(js_number(-0.0), "0");
        assert_eq!(js_number(10.0), "10");
        assert_eq!(js_number(-3.0), "-3");
        assert_eq!(js_number(2.5), "2.5");
        assert_eq!(js_number(12.25), "12.25");
        assert_eq!(js_number(0.1), "0.1");
        assert_eq!(js_number(-1.5), "-1.5");
    }

    #[test]
    fn climax_fractional_metrics_and_case_sensitive_mode() {
        let input = ClimaxInput {
            enabled: true,
            game_mode: Some("goal_driven".to_string()),
            positive_score: Some(10.5),
            negative_score: Some(2.5),
            max_score: Some(10.5),
            max_turns: Some(15.0),
            assistant_turn_count: Some(5.0),
        };
        let prompt = format_climax_prompt(&input);
        assert!(prompt.contains("climax state: VICTORY."));
        assert!(prompt.contains("Intimacy Connection: 10.5/10.5"));
        assert!(prompt.contains("Tension/Friction: 2.5/10.5"));
        assert!(prompt.contains("Turns Elapsed: 6/15."));

        let mut caps = input.clone();
        caps.game_mode = Some("Goal_Driven".to_string());
        assert_eq!(format_climax_prompt(&caps), "");
    }

    #[test]
    fn dream_negative_timestamp_and_static_template() {
        // Negative finite timestamp is preserved (only 0/non-finite fall back):
        // delta = 60000 - (-60000) = 120000ms -> 2 minutes.
        let input = DreamIntrusionInput {
            inject_dream_context: Some(true),
            pending_dream_chips: Some(vec!["solo".to_string()]),
            pending_dream_timestamp: Some(-60_000.0),
            now_ms: 60_000,
            template: Some("dream:{timeToDream}:{insertEchoChips}".to_string()),
        };
        assert_eq!(format_dream_prompt(&input), "dream:2:solo");

        // Template without tokens returns verbatim when gate is open.
        let mut input = input.clone();
        input.template = Some("static text".to_string());
        assert_eq!(format_dream_prompt(&input), "static text");

        // Empty-string chip still counts as present and joins verbatim.
        let mut input = input.clone();
        input.template = Some("[{insertEchoChips}]".to_string());
        input.pending_dream_chips = Some(vec![String::new(), "tail".to_string()]);
        assert_eq!(format_dream_prompt(&input), "[, tail]");
    }

    #[test]
    fn journal_has_entry_false_overrides_present_text() {
        let input = JournalIntrusionInput {
            inject_journal_context: Some(true),
            has_entry: Some(false),
            entry_text: Some("present but suppressed".to_string()),
            timestamp: Some(0.0),
            template: Some("T:{journalEntryText}:{timeSinceJournal}".to_string()),
            now_ms: 120_000,
        };
        assert_eq!(format_journal_prompt(&input), "");

        // Repeated tokens: second occurrence stays literal.
        let mut input = input.clone();
        input.has_entry = Some(true);
        input.template = Some(
            "{journalEntryText}/{journalEntryText}@{timeSinceJournal}/{timeSinceJournal}"
                .to_string(),
        );
        assert_eq!(
            format_journal_prompt(&input),
            "present but suppressed/{journalEntryText}@2/{timeSinceJournal}"
        );
    }

    #[test]
    fn artistry_has_entry_false_overrides_and_static_template() {
        let input = ArtistryIntrusionInput {
            inject_artistry_context: Some(true),
            has_entry: Some(false),
            prompt: Some("neon alley".to_string()),
            template: Some("Art:{imagePrompt}".to_string()),
        };
        assert_eq!(format_artistry_prompt(&input), "");

        // Gate open via has_entry, template has no token -> verbatim.
        let mut input = input;
        input.has_entry = Some(true);
        input.template = Some("nothing to fill".to_string());
        assert_eq!(format_artistry_prompt(&input), "nothing to fill");

        // Prompt text containing token is inserted verbatim, not re-expanded,
        // and only first template occurrence is substituted.
        let mut input = input.clone();
        input.template = Some("{imagePrompt}|{imagePrompt}".to_string());
        input.prompt = Some("x{imagePrompt}y".to_string());
        assert_eq!(
            format_artistry_prompt(&input),
            "x{imagePrompt}y|{imagePrompt}"
        );
    }

    #[test]
    fn climax_partial_none_metrics_turn_cap_path() {
        // Only scores set; max_score None -> 0, so pos>=0 wins even below
        // nominal thresholds, and turn count defaults add 1.
        let input = ClimaxInput {
            enabled: true,
            game_mode: Some("goal_driven".to_string()),
            positive_score: Some(1.0),
            ..ClimaxInput::default()
        };
        let prompt = format_climax_prompt(&input);
        assert!(prompt.contains("climax state: VICTORY."));
        assert!(prompt.contains("Intimacy Connection: 1/0"));
        assert!(prompt.contains("Turns Elapsed: 1/0"));
    }
}
