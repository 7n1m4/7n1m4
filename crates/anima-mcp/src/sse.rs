// SPDX-License-Identifier: MIT

//! Incremental Server-Sent Events (`text/event-stream`) frame parsing for
//! the MCP streamable-HTTP transport.
//!
//! Implements the subset of the WHATWG SSE wire format that matters for
//! MCP: `field: value` lines, multi-line `data:` accumulation (joined with
//! `\n` per the SSE spec), `:`-prefixed comment/keep-alive lines (ignored),
//! an optional initial UTF-8 BOM, and LF, CRLF or CR line endings across
//! arbitrary chunk boundaries. A blank line dispatches a frame. MCP skips
//! frames with no nonempty `data` fields because they cannot contain JSON.
//!
//! What is intentionally **not** implemented (see the phase note for the
//! full list): the `retry:` field is parsed but not honored (no reconnect
//! logic), `event:`/`id:` values are surfaced on the [`SseFrame`] but
//! nothing in this crate re-dispatches on them (MCP embeds its routing in
//! the JSON payload, exactly like the `airi-llm` SSE reader), and the
//! parser never panics — invalid UTF-8 is replaced lossily and malformed
//! frames are reported to the caller, not thrown.

/// A single dispatched SSE frame (a block terminated by a blank line).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SseFrame {
    /// Value of the `event:` line, when present. Not used for routing in
    /// this crate; surfaced for diagnostics.
    pub(crate) event: Option<String>,
    /// Value of the `id:` line, when present. Not used for routing in this
    /// crate; surfaced for diagnostics.
    pub(crate) id: Option<String>,
    /// The `data:` payload. When several `data:` lines appear in one frame
    /// they are joined with `\n`, per the SSE spec.
    pub(crate) data: String,
}

/// Incremental SSE parser. Feed it arbitrary byte chunks; it returns every
/// complete frame it contained.
#[derive(Default)]
pub(crate) struct SseParser {
    /// Bytes of the current unterminated line.
    pending_line: Vec<u8>,
    /// A CR already ended the line. Swallow the LF if it follows.
    after_cr: bool,
    /// Only the first line can start with a stream BOM.
    seen_line: bool,
    /// Distinguish an empty first `data:` line from no `data:` line yet.
    data_buf: Option<String>,
    /// `event:` value of the frame currently being assembled, if any.
    event_buf: Option<String>,
    /// `id:` value of the frame currently being assembled, if any.
    id_buf: Option<String>,
}

impl SseParser {
    /// Creates a parser in its initial state.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Feeds a chunk; returns every complete frame it contained.
    ///
    /// Incomplete trailing lines are buffered for the next call. A frame is
    /// emitted only when a blank line terminates it (or at [`Self::finish`],
    /// which flushes a trailing unterminated line and an unterminated final
    /// frame).
    pub(crate) fn feed(&mut self, mut chunk: &[u8]) -> Vec<SseFrame> {
        let mut frames = Vec::new();
        while !chunk.is_empty() {
            if self.after_cr {
                self.after_cr = false;
                chunk = chunk.strip_prefix(b"\n").unwrap_or(chunk);
            }
            let Some(end) = chunk.iter().position(|&b| b == b'\r' || b == b'\n') else {
                self.pending_line.extend_from_slice(chunk);
                break;
            };
            self.after_cr = chunk[end] == b'\r';
            let line = &chunk[..end];
            chunk = &chunk[end + 1..];
            let frame = if self.pending_line.is_empty() {
                self.parse_line(line)
            } else {
                let mut pending = std::mem::take(&mut self.pending_line);
                pending.extend_from_slice(line);
                let frame = self.parse_line(&pending);
                pending.clear();
                self.pending_line = pending;
                frame
            };
            if let Some(frame) = frame {
                frames.push(frame);
            }
        }
        frames
    }

    /// Flushes any trailing unterminated line and dispatches a pending
    /// unterminated frame at end-of-stream.
    ///
    /// This is deliberately lenient: strict SSE would require the final
    /// blank line, but real-world MCP servers occasionally end the body
    /// right after the last `data:` line.
    pub(crate) fn finish(&mut self) -> Vec<SseFrame> {
        let mut frames = Vec::new();
        if !self.pending_line.is_empty() {
            let line = std::mem::take(&mut self.pending_line);
            if let Some(frame) = self.parse_line(&line) {
                frames.push(frame);
            }
        }
        if let Some(frame) = self.dispatch_frame() {
            frames.push(frame);
        }
        frames
    }

    fn parse_line(&mut self, line: &[u8]) -> Option<SseFrame> {
        // Lines are expected to be valid UTF-8; invalid bytes are replaced
        // rather than aborting the stream, mirroring `String::from_utf8_lossy`
        // semantics (and `airi-llm`'s SSE reader).
        let line = String::from_utf8_lossy(line);
        let line = if self.seen_line {
            line.as_ref()
        } else {
            self.seen_line = true;
            line.strip_prefix('\u{feff}').unwrap_or(&line)
        };

        if line.is_empty() {
            // Blank line: terminate the current frame.
            return self.dispatch_frame();
        }
        if line.starts_with(':') {
            // Comment / keep-alive line. Ignored by design.
            return None;
        }

        // `field: value` — one leading space after the colon is stripped;
        // a line without a colon is a field name with an empty value.
        let (field, value) = match line.split_once(':') {
            Some((field, rest)) => (field, rest.strip_prefix(' ').unwrap_or(rest)),
            None => (line, ""),
        };

        match field {
            "data" => {
                if let Some(data) = &mut self.data_buf {
                    data.push('\n');
                    data.push_str(value);
                } else {
                    self.data_buf = Some(value.to_owned());
                }
                None
            }
            "event" => {
                self.event_buf = Some(value.to_string());
                None
            }
            "id" => {
                // Per the SSE spec, an id containing U+0000 is ignored;
                // MCP never sends one, but honor the rule cheaply.
                if !value.contains('\0') {
                    self.id_buf = Some(value.to_string());
                }
                None
            }
            "retry" => {
                // Parsed and deliberately not honored: this crate performs
                // no automatic reconnection. Documented in the phase note.
                tracing::trace!(target: "airi-mcp", retry = %value, "ignoring SSE retry field");
                None
            }
            _ => None, // unknown extension field: ignore per SSE spec
        }
    }

    fn dispatch_frame(&mut self) -> Option<SseFrame> {
        let event = self.event_buf.take();
        let id = self.id_buf.take();
        let data = self.data_buf.take()?;
        // Separators alone cannot form a JSON payload.
        if data.trim_start_matches('\n').is_empty() {
            return None;
        }
        Some(SseFrame { event, id, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_all(chunks: &[&[u8]]) -> Vec<SseFrame> {
        let mut parser = SseParser::new();
        let mut frames = Vec::new();
        for chunk in chunks {
            frames.extend(parser.feed(chunk));
        }
        frames.extend(parser.finish());
        frames
    }

    #[test]
    fn single_data_frame_dispatches_on_blank_line() {
        let frames = parse_all(&[b"data: {\"a\":1}\n\n"]);
        assert_eq!(
            frames,
            vec![SseFrame {
                event: None,
                id: None,
                data: "{\"a\":1}".into(),
            }]
        );
    }

    #[test]
    fn multiline_data_is_joined_with_newlines() {
        let frames = parse_all(&[b"data: {\"jsonrpc\":\ndata: \"2.0\"}\n\n"]);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].data, "{\"jsonrpc\":\n\"2.0\"}");
        // The joined payload is still valid JSON (newlines are legal in JSON).
        let _: serde_json::Value = serde_json::from_str(&frames[0].data).unwrap();
    }

    #[test]
    fn comment_keep_alive_lines_are_ignored() {
        let frames = parse_all(&[b": keep-alive\n\n: another\ndata: x\n\n"]);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].data, "x");
    }

    #[test]
    fn event_and_id_fields_are_surfaced_but_not_routing() {
        let frames = parse_all(&[b"event: message\nid: 42\ndata: y\n\n"]);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].event.as_deref(), Some("message"));
        assert_eq!(frames[0].id.as_deref(), Some("42"));
    }

    #[test]
    fn crlf_and_split_chunks_are_handled() {
        let frames = parse_all(&[b"data: {\"a\"", b":1}\r", b"\n\r\n"]);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].data, "{\"a\":1}");
    }

    #[test]
    fn split_crlf_event_boundaries() {
        let frames = parse_all(&[b"data: A\r", b"\n\r", b"\n", b"data: B\r", b"\n\r", b"\n"]);
        assert_eq!(
            frames,
            vec![
                SseFrame {
                    event: None,
                    id: None,
                    data: "A".into()
                },
                SseFrame {
                    event: None,
                    id: None,
                    data: "B".into()
                },
            ]
        );
    }

    #[test]
    fn split_crlf_across_final_two_data_lines_joins_before_dispatch() {
        let frames = parse_all(&[b"data: first\r", b"\ndata: second\r", b"\n\r", b"\n"]);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].data, "first\nsecond");
    }

    #[test]
    fn initial_bom_and_mixed_endings_dispatch_before_eof_even_bytewise() {
        let input = "\u{feff}data: 雪\r\rid: 7\r\nevent: message\ndata:\r\ndata: café\rdata:\n\r";
        let expected = [
            SseFrame {
                event: None,
                id: None,
                data: "雪".into(),
            },
            SseFrame {
                event: Some("message".into()),
                id: Some("7".into()),
                data: "\ncafé\n".into(),
            },
        ];
        for size in [1, 2, input.len()] {
            let mut parser = SseParser::new();
            let mut frames = Vec::new();
            for chunk in input.as_bytes().chunks(size) {
                frames.extend(parser.feed(chunk));
            }
            assert_eq!(frames, expected);
            assert!(parser.finish().is_empty());
        }
    }

    #[test]
    fn empty_events_clear_metadata_and_only_the_initial_bom_is_stripped() {
        let frames = parse_all(&[
            b"event: ignored\rid: old\rdata:\rdata\r\rdata:\n\n",
            "\u{feff}data: ignored\ndata: \u{feff}tail".as_bytes(),
        ]);
        assert_eq!(
            frames,
            [SseFrame {
                event: None,
                id: None,
                data: "\u{feff}tail".into(),
            }]
        );
    }

    #[test]
    fn bytewise_and_contiguous_feeds_agree_for_long_and_many_lines() {
        for (input, frame_count, scalar, scalar_count) in [
            (
                format!("data: {}\r\n\r\n", "é".repeat(32768)),
                1,
                'é',
                32768,
            ),
            ("data:a\n\n".repeat(8192), 8192, 'a', 1),
        ] {
            let bytes = input.as_bytes();
            let expected = parse_all(&[bytes]);
            assert_eq!(expected.len(), frame_count);
            for frame in &expected {
                assert_eq!(frame.data.chars().count(), scalar_count);
                assert!(frame.data.chars().all(|ch| ch == scalar));
                assert_eq!(frame.event, None);
                assert_eq!(frame.id, None);
            }
            let mut parser = SseParser::new();
            let mut actual = Vec::new();
            for byte in bytes.chunks(1) {
                actual.extend(parser.feed(byte));
            }
            actual.extend(parser.finish());
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn frame_without_trailing_blank_line_is_flushed_at_eof() {
        let frames = parse_all(&[b"data: tail"]);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].data, "tail");
    }

    #[test]
    fn frame_with_only_comments_and_blank_lines_dispatches_nothing() {
        let frames = parse_all(&[b": ping\n\n\n"]);
        assert!(frames.is_empty());
    }

    #[test]
    fn data_line_without_space_after_colon_is_accepted() {
        let frames = parse_all(&[b"data:nospace\n\n"]);
        assert_eq!(frames[0].data, "nospace");
    }

    #[test]
    fn retry_field_does_not_create_a_frame() {
        let frames = parse_all(&[b"retry: 5000\ndata: z\n\n"]);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].data, "z");
    }

    #[test]
    fn split_malformed_utf8_replaces_once_and_clean_eof_frame_has_no_prior_metadata() {
        let mut parser = SseParser::new();
        assert!(parser
            .feed(b"event: bad\nid: old\ndata: pre\xC3")
            .is_empty());
        assert_eq!(
            parser.feed(b"\x28post\n\n"),
            vec![SseFrame {
                event: Some("bad".into()),
                id: Some("old".into()),
                data: "pre\u{fffd}(post".into(),
            }]
        );
        assert!(parser.feed(b"data: clean").is_empty());
        assert_eq!(
            parser.finish(),
            vec![SseFrame {
                event: None,
                id: None,
                data: "clean".into(),
            }]
        );
        assert!(parser.finish().is_empty());
    }
}

#[cfg(test)]
mod tdd_w113_tests {
    use super::*;

    fn parse_all(chunks: &[&[u8]]) -> Vec<SseFrame> {
        let mut parser = SseParser::new();
        let mut frames = Vec::new();
        for chunk in chunks {
            frames.extend(parser.feed(chunk));
        }
        frames.extend(parser.finish());
        frames
    }

    fn frame(event: Option<&str>, id: Option<&str>, data: &str) -> SseFrame {
        SseFrame {
            event: event.map(str::to_owned),
            id: id.map(str::to_owned),
            data: data.to_owned(),
        }
    }

    #[test]
    fn id_containing_nul_is_ignored_and_prior_id_is_kept() {
        let frames = parse_all(&[
            b"id: first\nid: bad\0value\ndata: x\n\n",
            b"id: bad\0only\ndata: y\n\n",
        ]);
        assert_eq!(
            frames,
            vec![frame(None, Some("first"), "x"), frame(None, None, "y")]
        );
    }

    #[test]
    fn later_event_and_id_overwrite_earlier_in_same_frame() {
        let frames = parse_all(&[b"event: first\nid: 1\nevent: second\nid: 2\ndata: payload\n\n"]);
        assert_eq!(frames, vec![frame(Some("second"), Some("2"), "payload")]);
    }

    #[test]
    fn only_one_space_after_colon_is_stripped_from_value() {
        // Two spaces: one is the separator, the other belongs to the value.
        let frames = parse_all(&[b"data:  leading\ndata:tail:with:colons\n\n"]);
        assert_eq!(
            frames,
            vec![frame(None, None, " leading\ntail:with:colons")]
        );
    }

    #[test]
    fn unknown_and_misspelled_fields_are_ignored_per_spec() {
        let frames = parse_all(&[b"unknown: v\ndata : notdata\nfoo\nData: upper\ndata: real\n\n"]);
        assert_eq!(frames, vec![frame(None, None, "real")]);
    }

    #[test]
    fn bare_event_field_sets_empty_event_and_unknown_bare_line_is_ignored() {
        let frames = parse_all(&[b"justafield\nevent\ndata: x\n\n"]);
        assert_eq!(frames, vec![frame(Some(""), None, "x")]);
    }

    #[test]
    fn data_of_only_newline_separators_dispatches_nothing_but_leading_newlines_with_payload_do() {
        let frames = parse_all(&[b"event: e1\ndata:\ndata:\n\ndata:\ndata:\ndata: payload\n\n"]);
        assert_eq!(frames, vec![frame(None, None, "\n\npayload")]);
    }

    #[test]
    fn cr_not_followed_by_lf_does_not_swallow_next_line() {
        let frames = parse_all(&[b"data: a\r", b"data: b\r\r"]);
        assert_eq!(frames, vec![frame(None, None, "a\nb")]);
    }

    #[test]
    fn parser_is_reusable_after_finish_and_empty_and_repeated_finish_are_noops() {
        let mut parser = SseParser::new();
        assert!(parser.feed(b"").is_empty());
        assert!(parser.finish().is_empty());
        assert!(parser.finish().is_empty());
        assert_eq!(
            parser.feed(b"data: one\n\n"),
            vec![frame(None, None, "one")]
        );
        assert!(parser.feed(b"data: two").is_empty());
        assert_eq!(parser.finish(), vec![frame(None, None, "two")]);
        // A later frame must not resurrect metadata from a finished frame.
        assert_eq!(
            parser.feed(b"data: three\n\n"),
            vec![frame(None, None, "three")]
        );
    }
}

#[cfg(test)]
mod tdd_w113_step2_tests {
    use super::*;

    fn parse_all(chunks: &[&[u8]]) -> Vec<SseFrame> {
        let mut parser = SseParser::new();
        let mut frames = Vec::new();
        for chunk in chunks {
            frames.extend(parser.feed(chunk));
        }
        frames.extend(parser.finish());
        frames
    }

    fn frame(event: Option<&str>, id: Option<&str>, data: &str) -> SseFrame {
        SseFrame {
            event: event.map(str::to_owned),
            id: id.map(str::to_owned),
            data: data.to_owned(),
        }
    }

    #[test]
    fn bare_data_line_without_colon_is_empty_data_value_not_a_frame_by_itself() {
        // Per split_once fallback: field="data", value="". Alone the data
        // is empty and dispatch_frame suppresses it; followed by a real
        // data line it contributes the empty first line (leading "\n").
        assert!(parse_all(&[b"data\n\n"]).is_empty());
        assert_eq!(
            parse_all(&[b"data\ndata: payload\n\n"]),
            vec![frame(None, None, "\npayload")]
        );
    }

    #[test]
    fn bare_garbage_line_without_colon_is_ignored_unknown_field() {
        assert!(parse_all(&[b"garbage\n\n"]).is_empty());
        assert_eq!(
            parse_all(&[b"garbage\ndata: real\n\n"]),
            vec![frame(None, None, "real")]
        );
    }

    #[test]
    fn data_colon_with_empty_value_alone_dispatches_nothing() {
        assert!(parse_all(&[b"data:\n\n"]).is_empty());
        assert!(parse_all(&[b"data: \n\n"]).is_empty());
        // Metadata on such a suppressed frame must not leak into the next.
        assert_eq!(
            parse_all(&[b"event: lost\nid: 9\ndata:\n\ndata: kept\n\n"]),
            vec![frame(None, None, "kept")]
        );
    }

    #[test]
    fn three_spaces_after_colon_strip_exactly_one() {
        assert_eq!(
            parse_all(&[b"data:   x\n\n"]),
            vec![frame(None, None, "  x")]
        );
    }

    #[test]
    fn empty_id_value_overrides_in_its_frame_and_id_does_not_carry_across_frames() {
        // Frame 1: explicit empty id => Some(""), not None.
        // Frame 2: no id line => None (no carry-over).
        // Frame 3: id present only there => that id.
        let frames = parse_all(&[b"id:\ndata: a\n\nid: 42\ndata: b\n\ndata: c\n\n"]);
        assert_eq!(
            frames,
            vec![
                frame(None, Some(""), "a"),
                frame(None, Some("42"), "b"),
                frame(None, None, "c"),
            ]
        );
    }

    #[test]
    fn three_complete_frames_in_one_feed_chunk_return_in_order() {
        let mut parser = SseParser::new();
        let frames = parser.feed(b"event: e1\ndata: one\n\ndata: two\n\nid: 3\ndata: three\n\n");
        assert_eq!(
            frames,
            vec![
                frame(Some("e1"), None, "one"),
                frame(None, None, "two"),
                frame(None, Some("3"), "three"),
            ]
        );
        assert!(parser.finish().is_empty());
    }

    #[test]
    fn lone_cr_alone_terminates_lines_and_blank_cr_dispatches() {
        // Old-Mac style: \r is a line terminator on its own; "\r\r" is
        // the blank-line dispatch.
        assert_eq!(
            parse_all(&[b"data: a\rdata: b\r\r"]),
            vec![frame(None, None, "a\nb")]
        );
        assert_eq!(
            parse_all(&[b"data: only\r\rdata: next\r\r"]),
            vec![frame(None, None, "only"), frame(None, None, "next")]
        );
    }
}
