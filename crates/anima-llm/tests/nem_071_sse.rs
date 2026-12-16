// SPDX-License-Identifier: MIT

//! Integration tests for `crates/anima-llm/src/sse.rs` using only public exports.
//!
//! Covers: split chunks across CRLF/LF, the `[DONE]` sentinel, comment lines,
//! multi-line `data:` fields, and empty events.

use anima_llm::{SseFrame, SseItem, SseParser};

fn frame(event: Option<&str>, id: Option<&str>, data: &str) -> SseItem {
    SseItem::Frame(SseFrame {
        event: event.map(str::to_owned),
        id: id.map(str::to_owned),
        data: data.to_owned(),
    })
}

#[test]
fn split_crlf_and_lf_line_endings_across_chunks() {
    let mut p = SseParser::new();
    // CR ends the line; the LF arrives in the next chunk, then a blank line.
    assert!(p.feed(b"data: crlf").is_empty());
    assert!(p.feed(b"\r").is_empty());
    assert!(p.feed(b"\n").is_empty());
    assert_eq!(p.feed(b"\n"), vec![frame(None, None, "crlf")]);

    // LF alone, split across chunks.
    assert!(p.feed(b"data: lf").is_empty());
    assert!(p.feed(b"\n").is_empty());
    assert_eq!(p.feed(b"\n"), vec![frame(None, None, "lf")]);
    assert!(p.finish().is_empty());
}

#[test]
fn done_sentinel_split_across_chunks() {
    let mut p = SseParser::new();
    assert!(p.feed(b"data: [DO").is_empty());
    assert!(p.feed(b"NE]\n").is_empty());
    assert_eq!(p.feed(b"\n"), vec![SseItem::Done]);
    assert!(p.finish().is_empty());

    // Split right in the middle of the sentinel value.
    let mut p = SseParser::new();
    assert!(p.feed(b"data: [D").is_empty());
    assert!(p.feed(b"ONE]\r\n").is_empty());
    assert_eq!(p.feed(b"\r\n"), vec![SseItem::Done]);
    assert!(p.finish().is_empty());
}

#[test]
fn comment_lines_interspersed_and_split_across_chunks() {
    let mut p = SseParser::new();
    // Comment split across chunks.
    assert!(p.feed(b": keep").is_empty());
    assert!(p.feed(b"-alive\n").is_empty());
    assert_eq!(p.feed(b"data: after-comment\n\n"), vec![frame(None, None, "after-comment")]);
    assert!(p.finish().is_empty());

    // Multiple comments and unknown fields between two data frames.
    let mut p = SseParser::new();
    assert!(p.feed(b":comment1\nretry: 3000\n:comment2\n").is_empty());
    assert_eq!(
        p.feed(b"data: first\n\n:comment3\nretry: 9999\ndata: second\n\n"),
        vec![
            frame(None, None, "first"),
            frame(None, None, "second"),
        ]
    );
    assert!(p.finish().is_empty());
}

#[test]
fn multi_line_data_joined_across_chunk_splits() {
    let mut p = SseParser::new();
    assert!(p.feed(b"data: first").is_empty());
    assert!(p.feed(b"\ndata: second\n").is_empty());
    assert_eq!(p.feed(b"\n"), vec![frame(None, None, "first\nsecond")]);
    assert!(p.finish().is_empty());

    // Split inside the second data value and before the blank delimiter.
    let mut p = SseParser::new();
    assert!(p.feed(b"data: a\n").is_empty());
    assert!(p.feed(b"data: b").is_empty());
    assert_eq!(p.feed(b"\n\n"), vec![frame(None, None, "a\nb")]);
    assert!(p.finish().is_empty());
}

#[test]
fn empty_event_value_is_some_empty_string() {
    let mut p = SseParser::new();
    // `event:` with an empty value yields Some("").
    assert_eq!(
        p.feed(b"event:\ndata: payload\n\n"),
        vec![frame(Some(""), None, "payload")]
    );
    assert!(p.finish().is_empty());
}

#[test]
fn empty_data_dispatches_and_metadata_resets() {
    let mut p = SseParser::new();
    // `data:` with an empty value dispatches a frame with empty data.
    assert_eq!(p.feed(b"data\n\n"), vec![frame(None, None, "")]);

    // Metadata does not leak into the next frame.
    assert_eq!(
        p.feed(b"event: next\ndata: kept\n\n"),
        vec![frame(Some("next"), None, "kept")]
    );
    assert!(p.finish().is_empty());
}
