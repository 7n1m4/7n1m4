// SPDX-License-Identifier: GPL-3.0-or-later

//! Incremental Server-Sent Events (`text/event-stream`) frame parsing.
//!
//! Spec-shaped (`WHATWG` SSE): lines are split on `\n` (a trailing `\r` is
//! stripped), a blank line dispatches the accumulated frame, multiple `data:`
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
/// Handles `\n` and `\r\n` line endings and lines/frames split across chunk
/// boundaries: unterminated bytes stay buffered instead of being reparsed.
#[derive(Default)]
pub struct SseParser {
    /// Bytes of the current unterminated line.
    pending: Vec<u8>,
    /// Accumulated `data:` lines of the frame being built.
    data_lines: Vec<String>,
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
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<SseItem> {
        let mut items = Vec::new();
        self.pending.extend_from_slice(bytes);
        while let Some(pos) = self.pending.iter().position(|&b| b == b'\n') {
            let mut line: Vec<u8> = self.pending.drain(..=pos).collect();
            line.pop(); // '\n'
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if let Some(item) = self.parse_line(&line) {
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
        if self.data_lines.is_empty() {
            self.event = None;
            self.id = None;
            return None;
        }
        let data = std::mem::take(&mut self.data_lines).join("\n");
        let frame = SseFrame {
            event: self.event.take(),
            id: self.id.take(),
            data,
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
        let line = line.strip_suffix('\r').unwrap_or(&line);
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
            "data" => self.data_lines.push(value.to_owned()),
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
        assert_eq!(p.feed(b"\n\r"), vec![]);
        assert_eq!(
            p.feed(b"\ndata: [DONE]\r\n\r\n"),
            vec![data("caf\u{e9}"), SseItem::Done]
        );
        assert!(p.finish().is_empty());
    }

    #[test]
    fn finish_flushes_unterminated_line_and_frame() {
        let mut p = SseParser::new();
        assert_eq!(p.feed(b"data: tail"), vec![]);
        assert_eq!(p.finish(), vec![data("tail")]);
    }
}
