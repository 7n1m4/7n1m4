// SPDX-License-Identifier: MIT
//! Legacy Flutter voice/audio cases ported to the in-process speech owner.
//!
//! These cover the pure priority, speech-transform and chunking contracts plus
//! the typed error/cancellation and capture-entry guarantees of the runtime.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use anima_runtime::voice::{
    apply_ust, BracketAction, Meter, Pcm, SpeechInput, SpeechPriority, TtsChunker, UstOptions,
    Voice, VoiceBackend, VoiceError, VoiceEvent, VoiceSettings,
};
use async_trait::async_trait;

struct Hold;

#[async_trait]
impl VoiceBackend for Hold {
    async fn settings(&self) -> Result<VoiceSettings, VoiceError> {
        std::future::pending::<()>().await;
        unreachable!("the pending settings future never resolves")
    }

    async fn synthesize(&self, _text: &str) -> Result<Pcm, VoiceError> {
        std::future::pending::<()>().await;
        unreachable!("the pending synthesis future never resolves")
    }

    async fn play(
        &self,
        _pcm: Pcm,
        _settings: &VoiceSettings,
        _cancel: Arc<AtomicBool>,
        _meter: Meter,
    ) -> Result<(), VoiceError> {
        std::future::pending::<()>().await;
        unreachable!("the pending playback future never resolves")
    }

    fn event(&self, _event: VoiceEvent) {}
}

fn pcm(sample: f32) -> Pcm {
    Pcm {
        samples: vec![sample],
        rate: 16_000,
        channels: 1,
    }
}

#[test]
fn speech_priority_resolves_null_named_numeric_and_unknown_values() {
    assert_eq!(
        SpeechPriority::default().weight(),
        100,
        "absent priority is normal (100)"
    );
    assert_eq!(SpeechPriority::Weight(42.0).weight(), 42);
    assert_eq!(SpeechPriority::Weight(f64::NAN).weight(), 100);
    assert!(SpeechPriority::High.weight() > 100);
    assert!(SpeechPriority::Low.weight() < 100);
    assert_eq!(SpeechPriority::named("critical"), SpeechPriority::Critical);
    assert_eq!(SpeechPriority::named("unknown"), SpeechPriority::Normal);
}

#[test]
fn ust_passthrough_flatten_and_mute_keep_arithmetic_operands_intact() {
    let input = "*smiles* hello";
    assert_eq!(
        apply_ust(input, None),
        input,
        "absent options are exact passthrough"
    );
    let flatten = UstOptions {
        asterisks: Some(BracketAction::Flatten),
        strip_emojis: false,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("*smiles* hello", Some(&flatten)), "smiles hello");
    assert_eq!(apply_ust("plain text", Some(&flatten)), "plain text");
    let mute = UstOptions {
        asterisks: Some(BracketAction::Mute),
        strip_emojis: false,
        tilde_replacement: None,
        ..UstOptions::default()
    };
    assert_eq!(apply_ust("*smiles* 2 * 3 = 6", Some(&mute)), "2 * 3 = 6");
}

#[test]
fn ust_default_options_mute_fenced_code_blocks_and_keep_their_surroundings() {
    assert_eq!(
        apply_ust(
            "Start\n```bash\npnpm dev\n```\nDone",
            Some(&UstOptions::default())
        ),
        "Start\n\nDone"
    );
}

#[test]
fn chunker_emits_english_and_cjk_sentences_before_flush() {
    let mut chunker = TtsChunker::new(1, 240);
    assert_eq!(chunker.push("Hello world. How are yo"), ["Hello world."]);
    assert_eq!(chunker.push("u?很好。"), ["How are you?", "很好。"]);
    assert_eq!(
        chunker.push("再见！真的？等等…"),
        ["再见！", "真的？", "等等…"]
    );
    assert!(chunker.flush().is_empty());
    assert!(chunker.flush().is_empty());
}

#[test]
fn chunker_coalesces_short_sentences_and_paragraphs_then_flushes_tail_once() {
    let mut chunker = TtsChunker::new(12, 240);
    assert!(chunker.push("Hi! ").is_empty());
    assert_eq!(
        chunker.push("How are you?\n\nA paragraph without punctuation\n\nend"),
        ["Hi! How are you?", "A paragraph without punctuation"]
    );
    assert_eq!(chunker.flush(), ["end"]);
    assert!(chunker.flush().is_empty());
}

#[test]
fn chunker_guards_abbreviations_decimals_and_urls_across_deltas() {
    let mut chunker = TtsChunker::new(1, 240);
    assert!(chunker.push("Dr.").is_empty());
    assert!(chunker.push(" Smith measured 3.").is_empty());
    assert!(chunker.push("14, e.g.").is_empty());
    assert!(chunker
        .push(" with Mr. Jones at https://example.")
        .is_empty());
    assert_eq!(
        chunker.push("com/a?q=one. All done!"),
        [
            "Dr. Smith measured 3.14, e.g. with Mr. Jones at https://example.com/a?q=one.",
            "All done!"
        ]
    );
    assert!(chunker.flush().is_empty());
}

#[test]
fn chunker_strips_split_act_markers_and_incomplete_marker_tails() {
    let mut chunker = TtsChunker::new(1, 240);
    assert!(chunker.push("Hello <").is_empty());
    assert!(chunker.push("|ACT:joy").is_empty());
    assert!(chunker.push("|").is_empty());
    assert_eq!(chunker.push("> world! <|ACT:unfinished"), ["Hello world!"]);
    assert!(chunker.flush().is_empty());
    assert_eq!(chunker.push("Next sentence!"), ["Next sentence!"]);
}

#[test]
fn chunker_ignores_split_fences_punctuation_only_and_empty_fragments() {
    let mut chunker = TtsChunker::new(1, 240);
    assert!(chunker.push("!!! …\n\n``").is_empty());
    assert!(chunker
        .push("`dart\nprint(\"Never speak!\");\n``")
        .is_empty());
    let mut emitted = chunker.push("`Actual prose! ~~~py\nsecret?\n~~~ More prose.");
    emitted.extend(chunker.flush());
    assert_eq!(emitted, ["Actual prose!", "More prose."]);
    assert!(chunker.flush().is_empty());
}

#[test]
fn chunker_soft_splits_run_ons_within_clamped_bounds() {
    let mut chunker = TtsChunker::new(5, 30);
    assert_eq!(
        chunker.push("This is the first clause, and this is a long final clause"),
        ["This is the first clause,", "and this is a long final"]
    );
    assert_eq!(chunker.flush(), ["clause"]);
    let mut spaces = TtsChunker::new(5, 12);
    assert_eq!(spaces.push("alpha beta gamma delta"), ["alpha beta"]);
    assert_eq!(spaces.flush(), ["gamma delta"]);
    let mut unbroken = TtsChunker::new(5, 8);
    assert_eq!(unbroken.push("abcdefghijklmnopq"), ["abcdefgh", "ijklmnop"]);
    assert_eq!(unbroken.flush(), ["q"]);
}

#[test]
fn chunker_flush_strips_unfinished_controls_and_clamps_zero_bounds() {
    let mut chunker = TtsChunker::new(1, 240);
    assert!(chunker.push("before <|unfinished").is_empty());
    assert_eq!(chunker.flush(), ["before"]);
    assert!(chunker.push("after ```hidden").is_empty());
    assert_eq!(chunker.flush(), ["after"]);
    let mut tiny = TtsChunker::new(0, 0);
    assert_eq!(tiny.push("ab"), ["a"]);
    assert_eq!(tiny.flush(), ["b"]);
}

#[test]
fn chunker_keeps_unicode_scalars_intact_and_drops_stray_delimiter_tail() {
    let mut chunker = TtsChunker::new(1, 3);
    let mut chunks = chunker.push("ab😀c");
    chunks.extend(chunker.flush());
    assert_eq!(chunks, ["ab😀", "c"]);
    let mut formatting = TtsChunker::new(1, 240);
    assert!(formatting.push("hello `").is_empty());
    assert_eq!(formatting.flush(), ["hello"]);
}

#[test]
fn voice_errors_render_stable_actionable_messages() {
    assert_eq!(
        VoiceError::Unavailable.to_string(),
        "The selected voice, model or audio device is unavailable."
    );
    assert_eq!(
        VoiceError::Denied.to_string(),
        "Audio is paused, muted, disabled or permission was denied."
    );
    assert_eq!(
        VoiceError::InvalidAudio.to_string(),
        "The audio could not be played because its format is invalid."
    );
    assert_eq!(VoiceError::Cancelled.to_string(), "Audio was cancelled.");
    assert_eq!(
        VoiceError::Failed.to_string(),
        "Audio could not be completed. Check the selected provider and device."
    );
}

#[tokio::test]
async fn empty_queue_completion_and_unknown_cancel_never_start_playback() {
    let voice = Voice::default();
    assert!(!voice.cancel("missing"));
    assert_eq!(voice.pending(), 0);
    assert!(!voice.is_playing());
    voice.stop();
    voice.stop();
    assert_eq!(voice.pending(), 0);
    assert!(!voice.is_playing());
}

#[tokio::test]
async fn fresh_intent_is_not_cancelled_and_cancel_stays_idempotent_per_handle() {
    let voice = Voice::default();
    let backend: Arc<dyn VoiceBackend> = Arc::new(Hold);
    let first = voice
        .enqueue(
            Arc::clone(&backend),
            SpeechInput::Pcm(pcm(0.2)),
            Default::default(),
        )
        .unwrap();
    let second = voice
        .enqueue(
            Arc::clone(&backend),
            SpeechInput::Pcm(pcm(0.3)),
            Default::default(),
        )
        .unwrap();
    assert!(!first.is_cancelled());
    assert!(!second.is_cancelled());
    first.cancel();
    first.cancel();
    assert!(first.is_cancelled());
    assert!(
        !second.is_cancelled(),
        "canceling one handle leaves other speech alone"
    );
    second.cancel();
    assert!(second.is_cancelled());
}

#[tokio::test]
async fn capture_refuses_start_when_cancelled_without_opening_a_device() {
    let (sink, mut received) = tokio::sync::mpsc::channel(1);
    let result = anima_runtime::device::capture("", Arc::new(AtomicBool::new(true)), sink).await;
    assert!(matches!(result, Err(VoiceError::Cancelled)));
    assert!(
        received.try_recv().is_err(),
        "denied capture yields zero chunks"
    );
}
