//! Deterministic integration tests for the combined incremental UTF-8
//! decoding + multi-sequence stop-token matching + partial-prefix flushing
//! pipeline in `anima-local-llm`.
//!
//! The `utf8` and `stop` modules are private (`pub(crate)`) inside the
//! library crate, so include them by path directly from `src/` — this
//! exercises their exact exports without touching `src/`.

#[path = "../src/utf8.rs"]
mod utf8;
#[path = "../src/stop.rs"]
mod stop;

use stop::StopMatcher;
use utf8::PartialUtf8;

/// Drive the combined pipeline: raw byte pieces are decoded incrementally
/// through [`PartialUtf8`] and each decoded text piece is fed through
/// [`StopMatcher`]. Returns `(emitted_text, hit)` where `hit` is true once a
/// stop pattern matched (stream ends immediately, mirroring the generation
/// loop) and `emitted_text` is everything safe to emit up to that point. At
/// end-of-stream (no hit) the UTF-8 tail is flushed lossily and the stop
/// holdback is flushed, both appended to the emitted text.
fn run_pipeline(patterns: &[&str], pieces: &[&[u8]]) -> (String, bool) {
    let mut acc = PartialUtf8::new();
    let mut m = StopMatcher::new(patterns);
    let mut out = String::new();
    let mut hit = false;

    for piece in pieces {
        let text = acc.push(piece);
        if !text.is_empty() {
            let (emit, h) = m.feed(&text);
            out.push_str(&emit);
            if h {
                hit = true;
                break;
            }
        }
    }

    if !hit {
        let tail = acc.finish();
        if !tail.is_empty() {
            let (emit, h) = m.feed(&tail);
            out.push_str(&emit);
            hit = hit || h;
        }
        out.push_str(&m.flush());
    }

    (out, hit)
}

#[test]
fn emoji_split_across_two_chunks_then_stop_hit() {
    // U+1F980 CRAB = F0 9F A6 80, lead pair then tail pair, stop right after.
    let (out, hit) = run_pipeline(
        &["<|eot_id|>"],
        &[
            b"answer ",
            &[0xF0, 0x9F],
            &[0xA6, 0x80],
            b" done<|eot_id|>",
            b" trailing",
        ],
    );
    assert!(hit);
    assert_eq!(out, "answer \u{1F980} done");
}

#[test]
fn cjk_three_way_split_stop_across_chunk_boundary() {
    // U+5B57 = E5 AD 97 delivered one byte at a time, then "<|end|>" split
    // across two chunks.
    let (out, hit) = run_pipeline(
        &["<|end|>"],
        &[&[0xE5], &[0xAD], &[0x97], b"<|en", b"d|>", b" more"],
    );
    assert!(hit);
    assert_eq!(out, "字");
}

#[test]
fn overlapping_stop_sequences_earliest_match_wins() {
    // "<|end|>" is a prefix of "<|endoftext|>"; the earlier occurrence wins.
    let (out, hit) = run_pipeline(
        &["<|endoftext|>", "<|end|>"],
        &[b"text<|end|>oftext<|endoftext|>"],
    );
    assert!(hit);
    assert_eq!(out, "text");
}

#[test]
fn false_prefix_held_then_flushed_on_mismatch() {
    // "### U" is a valid partial prefix of "### User" and is held back, but
    // the following "X" breaks the match, so the held prefix is emitted.
    let (out, hit) = run_pipeline(&["### User"], &[b"hello ### U", b"X"]);
    assert!(!hit);
    assert_eq!(out, "hello ### UX");
}

#[test]
fn eof_flush_holds_stop_prefix_and_lossy_utf8_tail() {
    // "### U" held as a partial prefix, then a dangling 4-byte lead tail at
    // EOF flushes lossily as a replacement char; no stop hit.
    let (out, hit) = run_pipeline(&["### User"], &[b"say ### U", &[0xF0, 0x9F]]);
    assert!(!hit);
    assert_eq!(out, "say ### U\u{FFFD}");
}

#[test]
fn empty_chunk_boundaries_are_no_ops() {
    let (out, hit) = run_pipeline(
        &["<|eot_id|>"],
        &[
            b"",
            b"hi",
            b"",
            &[0xF0, 0x9F],
            b"",
            &[0xA6, 0x80],
            b"",
            b"<|eot_id|>",
            b"",
        ],
    );
    assert!(hit);
    assert_eq!(out, "hi\u{1F980}");
}

#[test]
fn single_huge_chunk_with_stop_near_end() {
    const LEN: usize = 100_000;
    let mut big = Vec::with_capacity(LEN + 64);
    big.resize(LEN, b'a');
    big.extend_from_slice(b"<|endofturn|>tail");
    let (out, hit) = run_pipeline(&["<|endofturn|>"], &[&big]);
    assert!(hit);
    assert_eq!(out.len(), LEN);
    assert!(out.as_bytes().iter().all(|&b| b == b'a'));
}

#[test]
fn multi_sequence_overlapping_prefix_resolved_to_second_match() {
    // "<|end" is held as a shared prefix of "<|end|>" and "<|endoftext|>";
    // the following chunk completes the longer pattern.
    let (out, hit) = run_pipeline(&["<|end|>", "<|endoftext|>"], &[b"done<|end", b"oftext|>"]);
    assert!(hit);
    assert_eq!(out, "done");
}

#[test]
fn invalid_utf8_replacement_then_stop_still_matches() {
    let (out, hit) = run_pipeline(&["<|eot_id|>"], &[b"ok", &[0xFF], b"k<|eot_id|>"]);
    assert!(hit);
    assert_eq!(out, "ok\u{FFFD}k");
}

#[test]
fn byte_by_byte_stream_emoji_plus_stop() {
    // Every byte arrives in its own chunk: ASCII, a split 4-byte emoji, then
    // the stop pattern one byte at a time.
    let stop = b"<|eot_id|>";
    let mut pieces: Vec<&[u8]> = Vec::with_capacity(2 + 4 + stop.len());
    pieces.push(b"h");
    pieces.push(b"i");
    pieces.push(&[0xF0]);
    pieces.push(&[0x9F]);
    pieces.push(&[0xA6]);
    pieces.push(&[0x80]);
    for i in 0..stop.len() {
        pieces.push(&stop[i..=i]);
    }
    let (out, hit) = run_pipeline(&["<|eot_id|>"], &pieces);
    assert!(hit);
    assert_eq!(out, "hi\u{1F980}");
}
