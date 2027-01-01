// SPDX-License-Identifier: MIT
//! Deterministic integration tests for `crate::intrusions` public exports.
//! Only the public API surface is exercised; private helpers
//! (`elapsed_minutes`, `replace_first`, `js_number`) are covered
//! indirectly through the public formatters.

use anima_core::intrusions::{
    format_artistry_prompt, format_climax_prompt, format_dream_prompt, format_journal_prompt,
};
use anima_core::intrusions::{
    ArtistryIntrusionInput, ClimaxInput, DreamIntrusionInput, JournalIntrusionInput,
    DEFAULT_ARTISTRY_INTRUSION_PROMPT, DEFAULT_DREAM_INTRUSION_PROMPT,
    DEFAULT_JOURNAL_INTRUSION_PROMPT,
};

#[test]
fn all_formatters_return_empty_when_gates_closed() {
    // Empty/disabled state: every gate must close and yield "".
    let now = 1_000_000_000_000;

    // Dream: inject disabled, no chips, None chips -> all empty.
    assert_eq!(
        format_dream_prompt(&DreamIntrusionInput {
            inject_dream_context: Some(false),
            pending_dream_chips: Some(vec!["x".to_string()]),
            pending_dream_timestamp: Some(now as f64),
            now_ms: now,
            template: None,
        }),
        ""
    );
    assert_eq!(
        format_dream_prompt(&DreamIntrusionInput {
            inject_dream_context: Some(true),
            pending_dream_chips: Some(vec![]),
            pending_dream_timestamp: Some(now as f64),
            now_ms: now,
            template: None,
        }),
        ""
    );
    assert_eq!(
        format_dream_prompt(&DreamIntrusionInput {
            inject_dream_context: Some(true),
            pending_dream_chips: None,
            pending_dream_timestamp: Some(now as f64),
            now_ms: now,
            template: None,
        }),
        ""
    );
    // inject_dream_context None -> false.
    assert_eq!(
        format_dream_prompt(&DreamIntrusionInput {
            inject_dream_context: None,
            pending_dream_chips: Some(vec!["x".to_string()]),
            pending_dream_timestamp: Some(now as f64),
            now_ms: now,
            template: None,
        }),
        ""
    );

    // Journal: inject disabled, no entry, has_entry false -> all empty.
    assert_eq!(
        format_journal_prompt(&JournalIntrusionInput {
            inject_journal_context: Some(false),
            entry_text: Some("present".to_string()),
            timestamp: Some(now as f64),
            now_ms: now,
            has_entry: None,
            template: None,
        }),
        ""
    );
    assert_eq!(
        format_journal_prompt(&JournalIntrusionInput {
            inject_journal_context: Some(true),
            entry_text: None,
            timestamp: Some(now as f64),
            now_ms: now,
            has_entry: None,
            template: None,
        }),
        ""
    );
    assert_eq!(
        format_journal_prompt(&JournalIntrusionInput {
            inject_journal_context: Some(true),
            has_entry: Some(false),
            entry_text: Some("present but suppressed".to_string()),
            timestamp: Some(now as f64),
            now_ms: now,
            template: None,
        }),
        ""
    );

    // Artistry: inject disabled, has_entry false, nothing set -> all empty.
    assert_eq!(
        format_artistry_prompt(&ArtistryIntrusionInput {
            inject_artistry_context: Some(false),
            prompt: Some("x".to_string()),
            has_entry: None,
            template: None,
        }),
        ""
    );
    assert_eq!(
        format_artistry_prompt(&ArtistryIntrusionInput {
            inject_artistry_context: Some(true),
            has_entry: Some(false),
            prompt: Some("x".to_string()),
            template: None,
        }),
        ""
    );
    assert_eq!(
        format_artistry_prompt(&ArtistryIntrusionInput {
            inject_artistry_context: Some(true),
            has_entry: None,
            prompt: None,
            template: None,
        }),
        ""
    );

    // Climax: not enabled, or not goal_driven -> empty.
    assert_eq!(
        format_climax_prompt(&ClimaxInput {
            enabled: false,
            game_mode: Some("goal_driven".to_string()),
            positive_score: None,
            negative_score: None,
            max_score: None,
            max_turns: None,
            assistant_turn_count: None,
        }),
        ""
    );
    assert_eq!(
        format_climax_prompt(&ClimaxInput {
            enabled: true,
            game_mode: Some("free_play".to_string()),
            positive_score: None,
            negative_score: None,
            max_score: None,
            max_turns: None,
            assistant_turn_count: None,
        }),
        ""
    );
    assert_eq!(
        format_climax_prompt(&ClimaxInput {
            enabled: true,
            game_mode: None,
            positive_score: None,
            negative_score: None,
            max_score: None,
            max_turns: None,
            assistant_turn_count: None,
        }),
        ""
    );
    // Below all thresholds with no turn-cap reached -> empty.
    assert_eq!(
        format_climax_prompt(&ClimaxInput {
            enabled: true,
            game_mode: Some("goal_driven".to_string()),
            positive_score: Some(3.0),
            negative_score: Some(2.0),
            max_score: Some(10.0),
            max_turns: Some(10.0),
            assistant_turn_count: Some(4.0),
        }),
        ""
    );
}

#[test]
fn climax_predicates_deterministic_win_loss_and_tie() {
    // Win checked first: both caps reached -> VICTORY.
    let p = format_climax_prompt(&ClimaxInput {
        enabled: true,
        game_mode: Some("goal_driven".to_string()),
        positive_score: Some(10.0),
        negative_score: Some(10.0),
        max_score: Some(10.0),
        max_turns: Some(15.0),
        assistant_turn_count: Some(5.0),
    });
    assert!(p.contains("climax state: VICTORY."));

    // Tie at max_turns -> DEFEAT (neg >= pos).
    let p = format_climax_prompt(&ClimaxInput {
        enabled: true,
        game_mode: Some("goal_driven".to_string()),
        positive_score: Some(6.0),
        negative_score: Some(6.0),
        max_score: Some(10.0),
        max_turns: Some(5.0),
        assistant_turn_count: Some(4.0),
    });
    assert!(p.contains("climax state: DEFEAT."));
    assert!(p.contains("Turns Elapsed: 5/5"));

    // Behind at max_turns -> DEFEAT.
    let p = format_climax_prompt(&ClimaxInput {
        enabled: true,
        game_mode: Some("goal_driven".to_string()),
        positive_score: Some(4.0),
        negative_score: Some(8.0),
        max_score: Some(10.0),
        max_turns: Some(5.0),
        assistant_turn_count: Some(4.0),
    });
    assert!(p.contains("climax state: DEFEAT."));

    // Victory on positive score cap exact.
    let p = format_climax_prompt(&ClimaxInput {
        enabled: true,
        game_mode: Some("goal_driven".to_string()),
        positive_score: Some(10.0),
        negative_score: Some(4.0),
        max_score: Some(10.0),
        max_turns: Some(15.0),
        assistant_turn_count: Some(5.0),
    });
    assert_eq!(
        p,
        "[DATING SIM CLIMAX RESOLUTION]\nThe Dating Sim session has ended. The user has achieved the climax state: VICTORY.\nFinal metrics: Intimacy Connection: 10/10, Tension/Friction: 4/10, Turns Elapsed: 6/15.\n\nYou must now react to this outcome and provide a rich, narrative-driven climax reaction to resolve this storyline/arc. Break standard reply length limits if necessary to provide a complete, satisfying story resolution. Do not generate choices, suggestions, or prompt instructions anymore."
    );

    // Absent metrics default to 0: 0 >= 0 is a win.
    let p = format_climax_prompt(&ClimaxInput {
        enabled: true,
        game_mode: Some("goal_driven".to_string()),
        positive_score: None,
        negative_score: None,
        max_score: None,
        max_turns: None,
        assistant_turn_count: None,
    });
    assert!(p.contains("climax state: VICTORY."));
    assert!(p.contains("Intimacy Connection: 0/0, Tension/Friction: 0/0, Turns Elapsed: 1/0"));

    // Case-sensitive mode: "Goal_Driven" != "goal_driven" -> empty.
    let p = format_climax_prompt(&ClimaxInput {
        enabled: true,
        game_mode: Some("Goal_Driven".to_string()),
        positive_score: Some(10.0),
        negative_score: None,
        max_score: None,
        max_turns: None,
        assistant_turn_count: None,
    });
    assert_eq!(p, "");
}

#[test]
fn dream_timestamp_fallbacks_and_chip_join() {
    let now = 100_000_000;

    // Absent / zero / non-finite timestamps fall back to now -> elapsed 1.
    for ts in [
        None,
        Some(0.0),
        Some(f64::NAN),
        Some(f64::INFINITY),
        Some(f64::NEG_INFINITY),
    ] {
        let out = format_dream_prompt(&DreamIntrusionInput {
            inject_dream_context: Some(true),
            pending_dream_chips: Some(vec!["x".to_string()]),
            pending_dream_timestamp: ts,
            now_ms: now,
            template: None,
        });
        assert!(out.contains("user 1 minutes ago"), "ts={ts:?} out={out:?}");
    }

    // Negative finite timestamp is preserved (only 0/non-finite fall back).
    let out = format_dream_prompt(&DreamIntrusionInput {
        inject_dream_context: Some(true),
        pending_dream_chips: Some(vec!["solo".to_string()]),
        pending_dream_timestamp: Some(-60_000.0),
        now_ms: 60_000,
        template: Some("dream:{timeToDream}:{insertEchoChips}".to_string()),
    });
    assert_eq!(out, "dream:2:solo");

    // Future timestamp -> negative elapsed -> clamped to 1.
    let out = format_dream_prompt(&DreamIntrusionInput {
        inject_dream_context: Some(true),
        pending_dream_chips: Some(vec!["x".to_string()]),
        pending_dream_timestamp: Some((now + 300_000) as f64),
        now_ms: now,
        template: None,
    });
    assert!(out.contains("user 1 minutes ago"));

    // Chips join with ", " and empty-string chip still counts as present.
    let out = format_dream_prompt(&DreamIntrusionInput {
        inject_dream_context: Some(true),
        pending_dream_chips: Some(vec![String::new(), "tail".to_string()]),
        pending_dream_timestamp: Some(now as f64),
        now_ms: now,
        template: Some("[{insertEchoChips}]".to_string()),
    });
    assert_eq!(out, "[, tail]");

    // Second token occurrence stays literal (JS replace-first semantics).
    let out = format_dream_prompt(&DreamIntrusionInput {
        inject_dream_context: Some(true),
        pending_dream_chips: Some(vec!["a".to_string(), "b".to_string()]),
        pending_dream_timestamp: Some(0.0),
        now_ms: 60_000,
        template: Some("{insertEchoChips} / {insertEchoChips}".to_string()),
    });
    assert_eq!(out, "a, b / {insertEchoChips}");

    // Empty/absent template falls back to default.
    let out = format_dream_prompt(&DreamIntrusionInput {
        inject_dream_context: Some(true),
        pending_dream_chips: Some(vec!["x".to_string()]),
        pending_dream_timestamp: Some(now as f64),
        now_ms: now,
        template: Some(String::new()),
    });
    assert!(out.contains("[TRANSIENT SUBJECTIVE EXPERIENCE]"));
}

#[test]
fn journal_has_entry_override_and_empty_entry() {
    let now = 1000;

    // has_entry false overrides present text.
    let p = format_journal_prompt(&JournalIntrusionInput {
        inject_journal_context: Some(true),
        has_entry: Some(false),
        entry_text: Some("present but suppressed".to_string()),
        timestamp: Some(0.0),
        now_ms: now,
        template: Some("T:{journalEntryText}:{timeSinceJournal}".to_string()),
    });
    assert_eq!(p, "");

    // Empty-string entry still formats when has_entry is true.
    let p = format_journal_prompt(&JournalIntrusionInput {
        inject_journal_context: Some(true),
        has_entry: Some(true),
        entry_text: Some(String::new()),
        timestamp: None,
        now_ms: now,
        template: Some("Reflect on: {journalEntryText}".to_string()),
    });
    assert_eq!(p, "Reflect on: ");

    // No text at all with has_entry true also formats (text defaults to "").
    let p = format_journal_prompt(&JournalIntrusionInput {
        inject_journal_context: Some(true),
        has_entry: Some(true),
        entry_text: None,
        timestamp: None,
        now_ms: now,
        template: Some("Reflect on: {journalEntryText}".to_string()),
    });
    assert_eq!(p, "Reflect on: ");

    // Preserved zero timestamp -> full epoch-relative elapsed (journal uses `??`).
    let p = format_journal_prompt(&JournalIntrusionInput {
        inject_journal_context: Some(true),
        has_entry: Some(true),
        entry_text: Some("entry".to_string()),
        timestamp: Some(0.0),
        now_ms: 100_000_000,
        template: None,
    });
    assert!(p.contains("journal 1667 minutes ago"));

    // Repeated tokens: second occurrence stays literal.
    let p = format_journal_prompt(&JournalIntrusionInput {
        inject_journal_context: Some(true),
        has_entry: Some(true),
        entry_text: Some("present but suppressed".to_string()),
        timestamp: Some(0.0),
        template: Some(
            "{journalEntryText}/{journalEntryText}@{timeSinceJournal}/{timeSinceJournal}"
                .to_string(),
        ),
        now_ms: 120_000,
    });
    assert_eq!(
        p,
        "present but suppressed/{journalEntryText}@2/{timeSinceJournal}"
    );
}

#[test]
fn artistry_gate_has_entry_and_first_occurrence_only() {
    let p = format_artistry_prompt(&ArtistryIntrusionInput {
        inject_artistry_context: Some(true),
        has_entry: Some(true),
        prompt: Some(String::new()),
        template: Some("Art generated: {imagePrompt}".to_string()),
    });
    assert_eq!(p, "Art generated: ");

    // Static template (no token) returns verbatim when gate is open.
    let p = format_artistry_prompt(&ArtistryIntrusionInput {
        inject_artistry_context: Some(true),
        has_entry: Some(true),
        prompt: Some("neon alley".to_string()),
        template: Some("nothing to fill".to_string()),
    });
    assert_eq!(p, "nothing to fill");

    // Prompt text containing the token is inserted verbatim, not re-expanded;
    // only the first template occurrence is substituted.
    let p = format_artistry_prompt(&ArtistryIntrusionInput {
        inject_artistry_context: Some(true),
        has_entry: Some(true),
        prompt: Some("x{imagePrompt}y".to_string()),
        template: Some("{imagePrompt}|{imagePrompt}".to_string()),
    });
    assert_eq!(p, "x{imagePrompt}y|{imagePrompt}");

    // Default template exact output.
    let p = format_artistry_prompt(&ArtistryIntrusionInput {
        inject_artistry_context: Some(true),
        has_entry: None,
        prompt: Some("A neon-lit cyberpunk alleyway".to_string()),
        template: None,
    });
    assert_eq!(
        p,
        "You just finished creating a new artwork of: \"A neon-lit cyberpunk alleyway\".\nFor this turn only, continue the conversation and find a natural way to reference or react to having just made this creation."
    );
}

#[test]
fn deterministic_evaluation_and_default_template_constants() {
    // Same input -> same output across repeated calls (deterministic).
    let input = DreamIntrusionInput {
        inject_dream_context: Some(true),
        pending_dream_chips: Some(vec![
            "midnight ocean".to_string(),
            "shooting star".to_string(),
        ]),
        pending_dream_timestamp: Some(99_700_000.0),
        now_ms: 100_000_000,
        template: None,
    };
    let first = format_dream_prompt(&input);
    let second = format_dream_prompt(&input);
    assert_eq!(first, second);
    assert_eq!(
        first,
        "[TRANSIENT SUBJECTIVE EXPERIENCE]\nYou just spoke with the user 5 minutes ago, and in the time since, you had a dream about: midnight ocean, shooting star.\nThis is an internal subjective dream reflection, not evidence that the dream events occurred in physical reality.\nFor this turn only, continue to address the user and find a natural way to work in that you had a dream and what it was about as part of your response."
    );

    // Default template constants are non-empty.
    assert!(!DEFAULT_DREAM_INTRUSION_PROMPT.is_empty());
    assert!(!DEFAULT_JOURNAL_INTRUSION_PROMPT.is_empty());
    assert!(!DEFAULT_ARTISTRY_INTRUSION_PROMPT.is_empty());

    // Journal default template exact.
    let p = format_journal_prompt(&JournalIntrusionInput {
        inject_journal_context: Some(true),
        entry_text: Some("Today was quiet and reflective.".to_string()),
        timestamp: Some(99_400_000.0),
        now_ms: 100_000_000,
        has_entry: None,
        template: None,
    });
    assert_eq!(
        p,
        "[INSPECTIVE JOURNAL REFLECTION]\nYou just wrote the following entry in your personal journal 10 minutes ago:\n\"Today was quiet and reflective.\"\nThis reflects your private thoughts at the time. For this turn only, continue the conversation and find a natural way to reflect on this action, the feelings you recorded, or your state of mind in your response."
    );
}
