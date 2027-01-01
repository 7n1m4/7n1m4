// SPDX-License-Identifier: MIT

//! Incremental Server-Sent Events (`text/event-stream`) frame parsing.
//!
//! Spec-shaped (`WHATWG` SSE): one initial UTF-8 BOM is ignored, lines end
//! at CR, LF, or CRLF, a blank line dispatches the frame, multiple `data:`
//! lines in one frame are joined with `\n`, and `event:` / `id:` lines are
//! captured on the frame (comment `:` lines and unknown fields such as
//! `retry:` are ignored). The `data: [DONE]` sentinel (OpenAI) is reported as
//! [`SseItem::Done`]. `finish()` treats EOF as a final line terminator, then
//! dispatches any accumulated frame — lenient for providers that close the
//! body without a trailing blank line.
//!
//! This parser is the single implementation shared by the chat clients here
//! and by `anima-speech` (MiniMax / OpenRouter audio SSE); do not copy it.

/// One dispatched SSE frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    /// Value of the frame's `event:` line, if any.
    pub event: Option<String>,
    /// Value of the frame's `id:` line, if any.
    pub id: Option<String>,
    /// Joined `data:` payload (lines joined with `\n`).
    pub data: String,
}

/// One parsed SSE item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseItem {
    /// A dispatched frame that is not the `[DONE]` sentinel.
    Frame(SseFrame),
    /// The `data: [DONE]` sentinel.
    Done,
}

/// Incremental parser fed with arbitrary byte chunks from the response stream.
///
/// Lines and frames may span chunks. Only incomplete lines need buffering.
#[derive(Default)]
pub struct SseParser {
    /// Bytes of the current unterminated line.
    pending: Vec<u8>,
    /// A CR already ended the line. Swallow the LF if it follows.
    after_cr: bool,
    /// Only the first line can start with a stream BOM.
    seen_line: bool,
    /// Joined `data:` lines. An empty value still dispatches a frame.
    data: Option<String>,
    /// Accumulated `event:` value of the frame being built.
    event: Option<String>,
    /// Accumulated `id:` value of the frame being built.
    id: Option<String>,
}

impl SseParser {
    /// Create a new parser.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a chunk of response bytes; returns all frames it completed.
    ///
    /// Incomplete trailing lines are buffered for the next call.
    pub fn feed(&mut self, mut bytes: &[u8]) -> Vec<SseItem> {
        let mut items = Vec::new();
        while !bytes.is_empty() {
            if self.after_cr {
                self.after_cr = false;
                bytes = bytes.strip_prefix(b"\n").unwrap_or(bytes);
            }
            let Some(end) = bytes.iter().position(|&b| b == b'\r' || b == b'\n') else {
                self.pending.extend_from_slice(bytes);
                break;
            };
            self.after_cr = bytes[end] == b'\r';
            let line = &bytes[..end];
            bytes = &bytes[end + 1..];
            let item = if self.pending.is_empty() {
                self.parse_line(line)
            } else {
                let mut pending = std::mem::take(&mut self.pending);
                pending.extend_from_slice(line);
                let item = self.parse_line(&pending);
                pending.clear();
                self.pending = pending;
                item
            };
            if let Some(item) = item {
                items.push(item);
            }
        }
        items
    }

    /// Flush any trailing unterminated line/frame at end-of-stream.
    pub fn finish(&mut self) -> Vec<SseItem> {
        let mut out = Vec::new();
        if !self.pending.is_empty() {
            let line = std::mem::take(&mut self.pending);
            if let Some(item) = self.parse_line(&line) {
                out.push(item);
            }
        }
        if let Some(item) = self.dispatch() {
            out.push(item);
        }
        out
    }

    /// Dispatch the accumulated frame on a blank line (or EOF). Frames with
    /// no `data:` line are not dispatched, per spec.
    fn dispatch(&mut self) -> Option<SseItem> {
        let frame = SseFrame {
            event: self.event.take(),
            id: self.id.take(),
            data: self.data.take()?,
        };
        if frame.data == "[DONE]" {
            Some(SseItem::Done)
        } else {
            Some(SseItem::Frame(frame))
        }
    }

    fn parse_line(&mut self, line: &[u8]) -> Option<SseItem> {
        // Lines are expected to be valid UTF-8; invalid bytes are replaced rather than
        // aborting the stream, mirroring `String::from_utf8_lossy` semantics.
        let line = String::from_utf8_lossy(line);
        let line = if self.seen_line {
            line.as_ref()
        } else {
            self.seen_line = true;
            line.strip_prefix('\u{feff}').unwrap_or(&line)
        };
        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            return None; // comment / keep-alive
        }
        // Field line: `field: value` (single leading space in value removed),
        // or a bare field name with an empty value.
        let (field, mut value) = match line.find(':') {
            Some(colon) => (&line[..colon], &line[colon + 1..]),
            None => (line, ""),
        };
        if let Some(stripped) = value.strip_prefix(' ') {
            value = stripped;
        }
        match field {
            "data" => match &mut self.data {
                Some(data) => {
                    data.push('\n');
                    data.push_str(value);
                }
                None => self.data = Some(value.to_owned()),
            },
            "event" => self.event = Some(value.to_owned()),
            // Spec: ignore ids containing NUL (never valid over the wire here).
            "id" if !value.contains('\0') => self.id = Some(value.to_owned()),
            _ => {} // retry: and unknown fields are ignored
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(s: &str) -> SseItem {
        SseItem::Frame(SseFrame {
            event: None,
            id: None,
            data: s.to_string(),
        })
    }

    #[test]
    fn parses_data_lines_and_done() {
        let mut p = SseParser::new();
        let items = p.feed(b"data: {\"a\":1}\n\ndata: [DONE]\n\n");
        assert_eq!(items, vec![data("{\"a\":1}"), SseItem::Done]);
        assert!(p.finish().is_empty());
    }

    #[test]
    fn buffers_partial_lines_across_chunks() {
        let mut p = SseParser::new();
        assert_eq!(p.feed(b"data: {\"a\""), vec![]);
        assert_eq!(p.feed(b":1}\r\n"), vec![]);
        assert_eq!(p.feed(b"\r\n"), vec![data("{\"a\":1}")]);
    }

    #[test]
    fn captures_event_and_id_and_ignores_comments() {
        let mut p = SseParser::new();
        let items =
            p.feed(b"event: content_block_delta\nid: 42\n: keep-alive\ndata: {\"b\":2}\n\n");
        assert_eq!(
            items,
            vec![SseItem::Frame(SseFrame {
                event: Some("content_block_delta".into()),
                id: Some("42".into()),
                data: "{\"b\":2}".into(),
            })]
        );
    }

    #[test]
    fn joins_multi_line_data_with_newline() {
        let mut p = SseParser::new();
        let items = p.feed(b"data: first\ndata:second\ndata:  spaced\n\n");
        assert_eq!(items, vec![data("first\nsecond\n spaced")]);
    }

    #[test]
    fn frame_without_data_is_not_dispatched() {
        let mut p = SseParser::new();
        assert_eq!(p.feed(b"event: ping\nretry: 100\n\n"), vec![]);
        assert_eq!(p.finish(), vec![]);
    }

    #[test]
    fn split_utf8_and_crlf_before_done() {
        let mut p = SseParser::new();
        assert_eq!(p.feed(b"data: caf\xc3"), vec![]);
        assert_eq!(p.feed(b"\xa9\r"), vec![]);
        assert_eq!(p.feed(b"\n\r"), vec![data("caf\u{e9}")]);
        assert_eq!(p.feed(b"\ndata: [DONE]\r\n\r\n"), vec![SseItem::Done]);
        assert!(p.finish().is_empty());
    }

    #[test]
    fn fragmented_cr_only_multiline_dispatches_immediately() {
        let mut p = SseParser::new();
        for byte in "data: café\rdata:\rdata: 雪\r".as_bytes().chunks(1) {
            assert!(p.feed(byte).is_empty());
        }
        assert_eq!(p.feed(b"\r"), vec![data("café\n\n雪")]);
        assert!(p.finish().is_empty());
    }

    #[test]
    fn bom_and_mixed_endings_at_every_byte_split() {
        let stream =
            "\u{feff}event: delta\r\nid: 42\rdata: 雪\ndata: ice\r\n\rdata: [DONE]\n\n".as_bytes();
        let expected = vec![
            SseItem::Frame(SseFrame {
                event: Some("delta".into()),
                id: Some("42".into()),
                data: "雪\nice".into(),
            }),
            SseItem::Done,
        ];
        for split in 0..=stream.len() {
            let mut p = SseParser::new();
            let mut items = p.feed(&stream[..split]);
            assert!(p.feed(b"").is_empty());
            items.extend(p.feed(&stream[split..]));
            assert_eq!(items, expected, "split at byte {split}");
            assert!(p.finish().is_empty());
        }
    }

    #[test]
    fn strips_only_one_bom_at_stream_start() {
        let mut p = SseParser::new();
        let first = "\u{feff}\u{feff}data: ignored\n\n";
        assert!(p.feed(first.as_bytes()).is_empty());
        assert_eq!(
            p.feed("\u{feff}data: ignored\ndata: \u{feff}kept\n\n".as_bytes()),
            vec![data("\u{feff}kept")]
        );
    }

    #[test]
    fn bom_and_lossy_utf8_on_unterminated_first_line() {
        let mut p = SseParser::new();
        assert!(p.feed(b"\xef\xbb").is_empty());
        assert!(p.feed(b"\xbfdata: tail\xc3").is_empty());
        assert_eq!(p.finish(), vec![data("tail\u{fffd}")]);
    }

    #[test]
    fn empty_data_dispatches_without_metadata_from_skipped_frame() {
        let mut p = SseParser::new();
        assert_eq!(p.feed(b"event: ping\rid: 1\r\rdata\r\r"), vec![data("")]);
    }

    #[test]
    fn finish_flushes_unterminated_line_and_frame() {
        let mut p = SseParser::new();
        assert_eq!(p.feed(b"data: tail"), vec![]);
        assert_eq!(p.finish(), vec![data("tail")]);
    }

    #[test]
    fn finish_dispatches_multi_line_data_without_blank_delimiter() {
        let mut p = SseParser::new();
        assert_eq!(p.feed(b"data: first\ndata: second"), vec![]);
        assert_eq!(p.finish(), vec![data("first\nsecond")]);
    }

    #[test]
    fn nul_id_split_within_frame_keeps_first_id_and_next_frame_is_clean() {
        let mut p = SseParser::new();
        assert_eq!(p.feed(b"event: delta\nid: first\nid: bad"), vec![]);
        assert_eq!(
            p.feed(b"\0x\ndata: {\"a\":1}\n\n"),
            vec![SseItem::Frame(SseFrame {
                event: Some("delta".into()),
                id: Some("first".into()),
                data: "{\"a\":1}".into(),
            })]
        );
        assert_eq!(
            p.feed(b"id: second\ndata: kept\n\n"),
            vec![SseItem::Frame(SseFrame {
                event: None,
                id: Some("second".into()),
                data: "kept".into(),
            })]
        );
        assert!(p.finish().is_empty());
    }
}

#[cfg(test)]
mod tdd_w025_tests {
    use super::*;

    fn frame(event: Option<&str>, id: Option<&str>, data: &str) -> SseItem {
        SseItem::Frame(SseFrame {
            event: event.map(str::to_owned),
            id: id.map(str::to_owned),
            data: data.to_owned(),
        })
    }

    #[test]
    fn byte_by_byte_feed_and_split_inside_done_sentinel() {
        let mut p = SseParser::new();
        let mut items = Vec::new();
        for byte in b"data: hello\r\n\r\ndata: [DONE]\r\n\r\n".iter() {
            items.extend(p.feed(std::slice::from_ref(byte)));
        }
        assert_eq!(items, vec![frame(None, None, "hello"), SseItem::Done]);
        // Split inside the field name and inside [DONE]: still buffered.
        let mut p = SseParser::new();
        assert!(p.feed(b"da").is_empty());
        assert!(p.feed(b"ta: [DO").is_empty());
        assert_eq!(p.feed(b"NE]\n\n"), vec![SseItem::Done]);
    }

    #[test]
    fn split_between_cr_and_lf_dispatches_once() {
        let mut p = SseParser::new();
        // CR ends the data line; the LF arriving in the next chunk is the
        // second half of that CRLF, not a blank line.
        assert!(p.feed(b"data: payload\r").is_empty());
        assert!(p.feed(b"\n").is_empty());
        assert_eq!(p.feed(b"\r\n"), vec![frame(None, None, "payload")]);
        // A lone LF after CR-CRLF pairs does not produce a spurious frame.
        assert!(p.finish().is_empty());
    }

    #[test]
    fn comments_retry_and_unknown_fields_do_not_dispatch_or_leak() {
        let mut p = SseParser::new();
        assert!(p.feed(b": keepalive\nretry: 250\n").is_empty());
        assert!(p.feed(b"unknown-field: x\nnosuchdata\n").is_empty());
        assert!(p.feed(b":another\n\n").is_empty());
        assert_eq!(
            p.feed(b"datax: nope\ndata: real\n\n"),
            vec![frame(None, None, "real")]
        );
    }

    #[test]
    fn event_and_id_last_wins_and_reset_between_frames() {
        let mut p = SseParser::new();
        assert_eq!(
            p.feed(b"event: first\nevent: second\nid: 1\nid: 2\ndata: a\n\n"),
            vec![frame(Some("second"), Some("2"), "a")]
        );
        // Metadata must not leak into the next frame; empty event is Some("").
        assert_eq!(
            p.feed(b"event:\ndata: b\n\n"),
            vec![frame(Some(""), None, "b")]
        );
        assert_eq!(p.feed(b"data: c\n\n"), vec![frame(None, None, "c")]);
    }

    #[test]
    fn done_sentinel_requires_exact_joined_data() {
        let mut p = SseParser::new();
        assert_eq!(
            p.feed(b"data: [DONE]x\n\n"),
            vec![frame(None, None, "[DONE]x")]
        );
        assert_eq!(
            p.feed(b"data: [DONE]\ndata: extra\n\n"),
            vec![frame(None, None, "[DONE]\nextra")]
        );
        assert_eq!(p.feed(b"data:[DONE]\n\n"), vec![SseItem::Done]);
    }

    #[test]
    fn colon_in_value_and_only_one_leading_space_stripped() {
        let mut p = SseParser::new();
        assert_eq!(
            p.feed(b"data: {\"url\":\"http://x:8080/a\"}\n\n"),
            vec![frame(None, None, "{\"url\":\"http://x:8080/a\"}")]
        );
        assert_eq!(
            p.feed(b"data:   indented\n\n"),
            vec![frame(None, None, "  indented")]
        );
    }

    #[test]
    fn finish_after_terminated_line_and_idempotent() {
        let mut p = SseParser::new();
        assert!(p
            .feed(b"event: tail\nid: 9\ndata: done-no-blank\n")
            .is_empty());
        assert_eq!(
            p.finish(),
            vec![frame(Some("tail"), Some("9"), "done-no-blank")]
        );
        assert!(p.finish().is_empty());
        // Metadata-only buffered state flushes nothing.
        let mut p = SseParser::new();
        assert!(p.feed(b"event: ping\nretry: 10\n").is_empty());
        assert!(p.finish().is_empty());
    }
}
