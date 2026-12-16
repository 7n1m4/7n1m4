//! Deterministic integration tests for UTF-8 accumulation and stop-pattern
//! matching edge cases in `anima-local-llm`.
//!
//! The `utf8` and `stop` modules are private (`pub(crate)`) inside the
//! library crate, so a normal `anima_local_llm::utf8` import is rejected
//! with E0603. Include them by path directly from `src/` instead — this
//! exercises their exact exports without touching `src/`.

#[path = "../src/utf8.rs"]
mod utf8;
#[path = "../src/stop.rs"]
mod stop;

use stop::StopMatcher;
use utf8::PartialUtf8;

#[test]
fn partial_emoji_split_across_two_chunks_reassembles_then_ascii() {
    // U+1F980 CRAB = F0 9F A6 80; split the lead pair from the tail pair.
    let mut acc = PartialUtf8::new();
    assert_eq!(acc.push(&[0xF0, 0x9F]), "");
    assert_eq!(acc.push(&[0xA6, 0x80]), "\u{1F980}");
    assert_eq!(acc.push(b"z"), "z");
    assert_eq!(acc.finish(), "");
}

#[test]
fn dangling_tail_flushes_lossy_on_finish() {
    let mut acc = PartialUtf8::new();
    assert_eq!(acc.push(&[0xF0, 0x9F]), "");
    // Incomplete 4-byte tail at end of stream becomes one replacement char.
    assert_eq!(acc.finish(), "\u{FFFD}");
    // finish() lossily renders the retained pending bytes without draining.
    assert_eq!(acc.finish(), "\u{FFFD}");
}

#[test]
fn invalid_byte_becomes_replacement_while_ascii_passes() {
    let mut acc = PartialUtf8::new();
    assert_eq!(acc.push(&[b'a', 0xFF, b'b']), "a\u{FFFD}b");
    assert_eq!(acc.finish(), "");
}

#[test]
fn stop_pattern_split_across_chunks_hits_at_boundary() {
    let mut m = StopMatcher::new(&["<|eot_id|>"]);
    let mut out = String::new();
    for piece in ["answer<|eot", "_id|>", "more"] {
        let (emit, hit) = m.feed(piece);
        out.push_str(&emit);
        if hit {
            break;
        }
    }
    assert_eq!(out, "answer");
    assert_eq!(m.flush(), "");
}

#[test]
fn empty_stop_list_passes_everything_through_never_hits() {
    let mut m = StopMatcher::new(&[]);
    let (emit, hit) = m.feed("anything <|eot_id|> ### User 途中");
    assert!(!hit);
    assert_eq!(emit, "anything <|eot_id|> ### User 途中");
    assert_eq!(m.flush(), "");
}

#[test]
fn holdback_prefix_held_then_resolved_to_match() {
    let mut m = StopMatcher::new(&["### User"]);
    let (emit1, hit1) = m.feed("hello ###");
    assert!(!hit1);
    assert_eq!(emit1, "hello ");
    let (emit2, hit2) = m.feed(" User");
    assert!(hit2);
    assert_eq!(emit2, "");
    assert_eq!(m.flush(), "");
}
