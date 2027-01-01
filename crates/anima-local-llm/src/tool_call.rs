// SPDX-License-Identifier: MIT

//! Streaming tool-call parser and output pipeline for local GGUF inference.
//!
//! When a [`anima_llm::ChatRequest`] advertises tools, the prompt instructs
//! the model to emit calls inside `<tool_call>...</tool_call>` tags (and we
//! also recover unambiguous bare JSON tool-call objects at whitespace/start
//! boundaries). Tokens stream incrementally through [`StopMatcher`] and then
//! [`ToolCallParser`]:
//!
//! - Normal text streams immediately; only a trailing prefix of `<tool_call>`
//!   (at most 10 bytes) or an active `<tool_call>...</tool_call>` / candidate
//!   JSON object is held back so partial tags never leak as plain text.
//! - Complete payloads are parsed into [`anima_llm::ToolCall`] values with
//!   deterministic `call_local_<n>` ids (unless the model provided an `id`)
//!   and JSON-string `arguments`.
//! - Malformed `<tool_call>...</tool_call>` blocks or non-tool JSON objects
//!   fall back cleanly to plain text so output is never silently swallowed.
//! - At end of stream, [`OutputPipeline::finish`] emits any trailing text
//!   followed by [`ChatChunk::tool_calls`] (setting `finish_reason = "tool_calls"`)
//!   when at least one call was parsed, or [`ChatChunk::finish`] otherwise.

use anima_llm::{ChatChunk, ToolCall};

use crate::stop::StopMatcher;

/// Opening XML tag instructed by the local-LLM tool prompt.
pub(crate) const OPEN_TAG: &str = "<tool_call>";
/// Closing XML tag instructed by the local-LLM tool prompt.
pub(crate) const CLOSE_TAG: &str = "</tool_call>";

/// Upper bound on buffered bytes inside an unclosed tag or candidate JSON
/// object so pathological output cannot grow unboundedly in memory.
const MAX_BUFFER_BYTES: usize = 64 * 1024;

#[derive(Debug)]
enum ParserState {
    Normal {
        pending: String,
    },
    InTag {
        buf: String,
    },
    InJson {
        buf: String,
        depth: usize,
        in_string: bool,
        escaped: bool,
        saw_key_start: bool,
    },
}

/// Incremental parser extracting tool calls from streamed model text.
#[derive(Debug)]
pub(crate) struct ToolCallParser {
    state: ParserState,
    at_boundary: bool,
    calls: Vec<ToolCall>,
    next_call_id: usize,
}

impl ToolCallParser {
    /// Create a fresh parser ready to consume a model response stream.
    pub(crate) fn new() -> Self {
        Self {
            state: ParserState::Normal {
                pending: String::new(),
            },
            at_boundary: true,
            calls: Vec::new(),
            next_call_id: 1,
        }
    }

    /// Feed one decoded text chunk. Returns plain text that is safe to emit
    /// immediately; potential tool-call tags/objects are buffered until
    /// resolved.
    pub(crate) fn feed(&mut self, piece: &str) -> String {
        if piece.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        let mut input = piece.to_string();

        loop {
            match &mut self.state {
                ParserState::Normal { pending } => {
                    if !input.is_empty() {
                        pending.push_str(&input);
                        input.clear();
                    }
                    if pending.is_empty() {
                        break;
                    }

                    let tag_idx = pending.find(OPEN_TAG);
                    let brace_idx = find_boundary_brace(pending, self.at_boundary);

                    match (tag_idx, brace_idx) {
                        (Some(t), Some(b)) if t < b => {
                            emit_normal(&mut out, &pending[..t], &mut self.at_boundary);
                            let rest = pending[t + OPEN_TAG.len()..].to_string();
                            self.state = ParserState::InTag { buf: String::new() };
                            input = rest;
                        }
                        (Some(t), None) => {
                            emit_normal(&mut out, &pending[..t], &mut self.at_boundary);
                            let rest = pending[t + OPEN_TAG.len()..].to_string();
                            self.state = ParserState::InTag { buf: String::new() };
                            input = rest;
                        }
                        (_, Some(b)) => {
                            emit_normal(&mut out, &pending[..b], &mut self.at_boundary);
                            let rest = pending[b..].to_string();
                            self.state = ParserState::InJson {
                                buf: String::new(),
                                depth: 0,
                                in_string: false,
                                escaped: false,
                                saw_key_start: false,
                            };
                            input = rest;
                        }
                        (None, None) => {
                            let keep = longest_trailing_tag_prefix(pending);
                            let emit_len = pending.len() - keep;
                            if emit_len > 0 {
                                emit_normal(&mut out, &pending[..emit_len], &mut self.at_boundary);
                                pending.drain(..emit_len);
                            }
                            break;
                        }
                    }
                }
                ParserState::InTag { buf } => {
                    if !input.is_empty() {
                        buf.push_str(&input);
                        input.clear();
                    }
                    if let Some(close_idx) = buf.find(CLOSE_TAG) {
                        let body = buf[..close_idx].to_string();
                        let rest = buf[close_idx + CLOSE_TAG.len()..].to_string();
                        if let Some(parsed) = parse_payload(&body, true) {
                            self.push_calls(parsed);
                        } else {
                            emit_normal(&mut out, OPEN_TAG, &mut self.at_boundary);
                            emit_normal(&mut out, &body, &mut self.at_boundary);
                            emit_normal(&mut out, CLOSE_TAG, &mut self.at_boundary);
                        }
                        self.state = ParserState::Normal {
                            pending: String::new(),
                        };
                        input = rest;
                    } else if buf.len() > MAX_BUFFER_BYTES {
                        let raw = std::mem::take(buf);
                        emit_normal(&mut out, OPEN_TAG, &mut self.at_boundary);
                        emit_normal(&mut out, &raw, &mut self.at_boundary);
                        self.state = ParserState::Normal {
                            pending: String::new(),
                        };
                        break;
                    } else {
                        break;
                    }
                }
                ParserState::InJson {
                    buf,
                    depth,
                    in_string,
                    escaped,
                    saw_key_start,
                } => {
                    let mut transition: Option<(bool, usize)> = None;
                    for (byte_idx, ch) in input.char_indices() {
                        let next_idx = byte_idx + ch.len_utf8();
                        if *in_string {
                            buf.push(ch);
                            if *escaped {
                                *escaped = false;
                            } else if ch == '\\' {
                                *escaped = true;
                            } else if ch == '"' {
                                *in_string = false;
                            }
                        } else {
                            if *depth == 1 && !*saw_key_start {
                                if ch.is_whitespace() {
                                    buf.push(ch);
                                    if buf.len() > MAX_BUFFER_BYTES {
                                        transition = Some((false, next_idx));
                                        break;
                                    }
                                    continue;
                                } else if ch == '"' {
                                    *saw_key_start = true;
                                    *in_string = true;
                                    buf.push(ch);
                                    continue;
                                } else {
                                    // Not a JSON object with a string key;
                                    // emit what we buffered so far and let
                                    // Normal mode re-scan starting at `ch`.
                                    transition = Some((false, byte_idx));
                                    break;
                                }
                            }

                            buf.push(ch);
                            match ch {
                                '"' => *in_string = true,
                                '{' => *depth += 1,
                                '}' => {
                                    *depth = depth.saturating_sub(1);
                                    if *depth == 0 {
                                        transition = Some((true, next_idx));
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        }

                        if buf.len() > MAX_BUFFER_BYTES {
                            transition = Some((false, next_idx));
                            break;
                        }
                    }

                    if let Some((completed, resume_idx)) = transition {
                        let candidate = std::mem::take(buf);
                        let rest = input[resume_idx..].to_string();
                        if completed {
                            if let Some(parsed) = parse_payload(&candidate, false) {
                                self.push_calls(parsed);
                            } else {
                                emit_normal(&mut out, &candidate, &mut self.at_boundary);
                            }
                        } else {
                            emit_normal(&mut out, &candidate, &mut self.at_boundary);
                        }
                        self.state = ParserState::Normal {
                            pending: String::new(),
                        };
                        input = rest;
                    } else {
                        input.clear();
                        break;
                    }
                }
            }
        }

        out
    }

    /// Flush any held-back state at end of stream and return
    /// `(trailing_plain_text, accumulated_tool_calls)`.
    pub(crate) fn finish(mut self) -> (String, Vec<ToolCall>) {
        let mut out = String::new();
        let state = std::mem::replace(
            &mut self.state,
            ParserState::Normal {
                pending: String::new(),
            },
        );
        match state {
            ParserState::Normal { pending } => {
                out.push_str(&pending);
            }
            ParserState::InTag { buf } => {
                // If the model stopped immediately after a complete JSON
                // payload inside `<tool_call>` without emitting `</tool_call>`,
                // recover it; otherwise flush the raw text so nothing is lost.
                if let Some(parsed) = parse_payload(&buf, true) {
                    self.push_calls(parsed);
                } else {
                    out.push_str(OPEN_TAG);
                    out.push_str(&buf);
                }
            }
            ParserState::InJson { buf, .. } => {
                out.push_str(&buf);
            }
        }
        (out, self.calls)
    }

    fn push_calls(&mut self, parsed: Vec<ToolCall>) {
        for mut call in parsed {
            if call.id.is_none() {
                call.id = Some(format!("call_local_{}", self.next_call_id));
                self.next_call_id += 1;
            }
            self.calls.push(call);
        }
    }
}

/// Combined stop-pattern matcher and optional streaming tool-call parser used
/// by the generation loop.
pub(crate) struct OutputPipeline {
    stop: StopMatcher,
    tool_parser: Option<ToolCallParser>,
}

impl OutputPipeline {
    /// Create a pipeline with default stop patterns and optional tool-call
    /// extraction (`tools_enabled == !req.tools.is_empty()`).
    pub(crate) fn new(tools_enabled: bool) -> Self {
        Self {
            stop: StopMatcher::with_defaults(),
            tool_parser: tools_enabled.then(ToolCallParser::new),
        }
    }

    /// Feed one decoded text slice; returns `(text_to_emit_now, hit_stop)`.
    pub(crate) fn feed(&mut self, text: &str) -> (String, bool) {
        let (emit, hit) = self.stop.feed(text);
        if emit.is_empty() {
            return (String::new(), hit);
        }
        let out = match &mut self.tool_parser {
            Some(parser) => parser.feed(&emit),
            None => emit,
        };
        (out, hit)
    }

    /// Flush the UTF-8 tail, stop holdback, and tool parser, producing any
    /// remaining text chunks followed by either [`ChatChunk::tool_calls`] or
    /// [`ChatChunk::finish`].
    pub(crate) fn finish(mut self, utf8_tail: &str, finish_reason: &'static str) -> Vec<ChatChunk> {
        let mut chunks = Vec::new();
        if !utf8_tail.is_empty() {
            let (emit, _) = self.stop.feed(utf8_tail);
            if !emit.is_empty() {
                let out = match &mut self.tool_parser {
                    Some(parser) => parser.feed(&emit),
                    None => emit,
                };
                if !out.is_empty() {
                    chunks.push(ChatChunk::text(out));
                }
            }
        }
        let rest = self.stop.flush();
        if !rest.is_empty() {
            let out = match &mut self.tool_parser {
                Some(parser) => parser.feed(&rest),
                None => rest,
            };
            if !out.is_empty() {
                chunks.push(ChatChunk::text(out));
            }
        }
        if let Some(parser) = self.tool_parser {
            let (tail_text, calls) = parser.finish();
            if !tail_text.is_empty() {
                chunks.push(ChatChunk::text(tail_text));
            }
            if !calls.is_empty() {
                chunks.push(ChatChunk::tool_calls(calls));
                return chunks;
            }
        }
        chunks.push(ChatChunk::finish(finish_reason));
        chunks
    }
}

fn emit_normal(out: &mut String, text: &str, at_boundary: &mut bool) {
    if text.is_empty() {
        return;
    }
    out.push_str(text);
    if let Some(last) = text.chars().last() {
        *at_boundary = last.is_whitespace();
    }
}

fn find_boundary_brace(text: &str, at_boundary: bool) -> Option<usize> {
    let mut prev_is_boundary = at_boundary;
    for (idx, ch) in text.char_indices() {
        if ch == '{' && prev_is_boundary {
            return Some(idx);
        }
        prev_is_boundary = ch.is_whitespace();
    }
    None
}

fn longest_trailing_tag_prefix(text: &str) -> usize {
    let max_len = (OPEN_TAG.len() - 1).min(text.len());
    for len in (1..=max_len).rev() {
        if text.ends_with(&OPEN_TAG[..len]) {
            return len;
        }
    }
    0
}

fn strip_optional_code_fence(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(after_open) = trimmed.strip_prefix("```") {
        if let Some(newline) = after_open.find('\n') {
            let body = &after_open[newline + 1..];
            if let Some(inner) = body.trim_end().strip_suffix("```") {
                return inner.trim();
            }
        }
    }
    trimmed
}

fn parse_payload(raw: &str, inside_tag: bool) -> Option<Vec<ToolCall>> {
    let body = if inside_tag {
        strip_optional_code_fence(raw)
    } else {
        raw.trim()
    };
    if body.is_empty() {
        return None;
    }

    let mut calls = Vec::new();
    let mut saw_value = false;
    for item in serde_json::Deserializer::from_str(body).into_iter::<serde_json::Value>() {
        let value = item.ok()?;
        saw_value = true;
        extract_calls_from_value(&value, inside_tag, &mut calls)?;
    }

    if saw_value && !calls.is_empty() {
        Some(calls)
    } else {
        None
    }
}

fn extract_calls_from_value(
    value: &serde_json::Value,
    inside_tag: bool,
    out: &mut Vec<ToolCall>,
) -> Option<()> {
    match value {
        serde_json::Value::Array(items) => {
            if items.is_empty() {
                return None;
            }
            for item in items {
                out.push(tool_call_from_object(item, inside_tag)?);
            }
            Some(())
        }
        serde_json::Value::Object(obj) => {
            if let Some(nested) = obj.get("tool_calls") {
                let items = nested.as_array()?;
                if items.is_empty() {
                    return None;
                }
                for item in items {
                    out.push(tool_call_from_object(item, inside_tag)?);
                }
                return Some(());
            }
            out.push(tool_call_from_object(value, inside_tag)?);
            Some(())
        }
        _ => None,
    }
}

fn tool_call_from_object(value: &serde_json::Value, inside_tag: bool) -> Option<ToolCall> {
    let obj = value.as_object()?;
    let id = obj
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // OpenAI wire shape: {"id": ..., "function": {"name": ..., "arguments": ...}}
    if let Some(func) = obj.get("function").and_then(|f| f.as_object()) {
        let name = func
            .get("name")
            .and_then(|n| n.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        let arguments = normalize_arguments(func.get("arguments"), inside_tag)?;
        return Some(ToolCall {
            id,
            name: name.to_string(),
            arguments,
        });
    }

    // Flat shape: {"name": ..., "arguments": ...}
    let name = obj
        .get("name")
        .and_then(|n| n.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let arguments = normalize_arguments(obj.get("arguments"), inside_tag)?;
    Some(ToolCall {
        id,
        name: name.to_string(),
        arguments,
    })
}

fn normalize_arguments(arg: Option<&serde_json::Value>, inside_tag: bool) -> Option<String> {
    match arg {
        Some(obj @ serde_json::Value::Object(_)) => Some(obj.to_string()),
        Some(serde_json::Value::String(text)) => {
            if inside_tag {
                Some(text.clone())
            } else {
                let trimmed = text.trim();
                if trimmed.is_empty() || trimmed.starts_with('{') {
                    Some(text.clone())
                } else {
                    None
                }
            }
        }
        Some(serde_json::Value::Null) | None => {
            if inside_tag {
                Some("{}".to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_pipeline(
        tools_enabled: bool,
        pieces: &[&str],
        finish_reason: &'static str,
    ) -> (String, Vec<ToolCall>, Option<String>) {
        let mut pipeline = OutputPipeline::new(tools_enabled);
        let mut text = String::new();
        let mut reason = finish_reason;
        for piece in pieces {
            let (emit, hit) = pipeline.feed(piece);
            text.push_str(&emit);
            if hit {
                reason = "stop";
                break;
            }
        }
        let mut calls = Vec::new();
        let mut terminal_reason = None;
        for chunk in pipeline.finish("", reason) {
            text.push_str(&chunk.delta);
            calls.extend(chunk.tool_calls);
            if chunk.finish_reason.is_some() {
                terminal_reason = chunk.finish_reason;
            }
        }
        (text, calls, terminal_reason)
    }

    #[test]
    fn parses_single_tool_call_split_into_one_char_chunks() {
        let payload = "Let me check.\n<tool_call>\n{\"name\": \"weather::lookup\", \"arguments\": {\"city\": \"Kyoto\"}}\n</tool_call>";
        let mut parser = ToolCallParser::new();
        let mut emitted = String::new();
        for ch in payload.chars() {
            let mut buf = [0u8; 4];
            let piece = ch.encode_utf8(&mut buf);
            let out = parser.feed(piece);
            // Partial `<tool_call` tag must never leak into streamed text.
            assert!(
                !out.contains("<tool_call"),
                "leaked opening tag fragment: {out:?}"
            );
            emitted.push_str(&out);
        }
        let (tail, calls) = parser.finish();
        emitted.push_str(&tail);

        assert_eq!(emitted, "Let me check.\n");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id.as_deref(), Some("call_local_1"));
        assert_eq!(calls[0].name, "weather::lookup");
        assert_eq!(calls[0].arguments, r#"{"city":"Kyoto"}"#);
    }

    #[test]
    fn parses_multiple_tool_calls_in_separate_tags_and_array() {
        let separate = r#"<tool_call>{"name":"a","arguments":{"x":1}}</tool_call>
<tool_call>{"name":"b","arguments":"{\"y\":2}"}</tool_call>"#;
        let (text, calls, reason) = run_pipeline(true, &[separate], "stop");
        assert_eq!(text, "\n");
        assert_eq!(reason.as_deref(), Some("tool_calls"));
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id.as_deref(), Some("call_local_1"));
        assert_eq!(calls[0].name, "a");
        assert_eq!(calls[0].arguments, r#"{"x":1}"#);
        assert_eq!(calls[1].id.as_deref(), Some("call_local_2"));
        assert_eq!(calls[1].name, "b");
        assert_eq!(calls[1].arguments, r#"{"y":2}"#);

        let array_inside =
            r#"<tool_call>[{"name":"first","arguments":{}},{"name":"second"}]</tool_call>"#;
        let (text2, calls2, reason2) = run_pipeline(true, &[array_inside], "stop");
        assert_eq!(text2, "");
        assert_eq!(reason2.as_deref(), Some("tool_calls"));
        assert_eq!(calls2.len(), 2);
        assert_eq!(calls2[0].name, "first");
        assert_eq!(calls2[0].arguments, "{}");
        assert_eq!(calls2[1].name, "second");
        assert_eq!(calls2[1].arguments, "{}");
    }

    #[test]
    fn parses_openai_tool_calls_wrapper_and_bare_json_at_boundary() {
        let wrapped = r#"{"tool_calls":[{"id":"call_custom","function":{"name":"calc","arguments":{"expr":"2+2"}}}]}"#;
        let (text, calls, reason) =
            run_pipeline(true, &["{\"tool_calls\":", &wrapped[14..]], "stop");
        assert_eq!(text, "");
        assert_eq!(reason.as_deref(), Some("tool_calls"));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id.as_deref(), Some("call_custom"));
        assert_eq!(calls[0].name, "calc");
        assert_eq!(calls[0].arguments, r#"{"expr":"2+2"}"#);

        let bare = r#"Checking now.
{"name": "time::now", "arguments": {"tz": "UTC"}}"#;
        let (text2, calls2, reason2) = run_pipeline(true, &[bare], "stop");
        assert_eq!(text2, "Checking now.\n");
        assert_eq!(reason2.as_deref(), Some("tool_calls"));
        assert_eq!(calls2.len(), 1);
        assert_eq!(calls2[0].id.as_deref(), Some("call_local_1"));
        assert_eq!(calls2[0].name, "time::now");
        assert_eq!(calls2[0].arguments, r#"{"tz":"UTC"}"#);
    }

    #[test]
    fn malformed_tool_call_falls_back_to_plain_text_with_stop_reason() {
        let broken = "<tool_call>{not valid json}</tool_call>";
        let (text, calls, reason) = run_pipeline(true, &[broken], "stop");
        assert_eq!(text, broken);
        assert!(calls.is_empty());
        assert_eq!(reason.as_deref(), Some("stop"));
    }

    #[test]
    fn truncated_unclosed_tool_call_flushes_raw_text_on_length() {
        let truncated = r#"<tool_call>{"name":"weather","arguments":{"city":"Kyo"#;
        let (text, calls, reason) = run_pipeline(true, &[truncated], "length");
        assert_eq!(text, truncated);
        assert!(calls.is_empty());
        assert_eq!(reason.as_deref(), Some("length"));
    }

    #[test]
    fn ordinary_json_without_tool_shape_is_emitted_as_plain_text() {
        let prose =
            r#"Here is an object: {"name": "Alice", "age": 30} and {not json} and {{nested}}."#;
        let (text, calls, reason) = run_pipeline(true, &[prose], "stop");
        assert_eq!(text, prose);
        assert!(calls.is_empty());
        assert_eq!(reason.as_deref(), Some("stop"));
    }

    #[test]
    fn disabled_pipeline_passes_tool_call_tags_through_verbatim() {
        let raw = r#"<tool_call>{"name":"weather","arguments":{"city":"Kyoto"}}</tool_call>"#;
        let (text, calls, reason) = run_pipeline(false, &[raw], "stop");
        assert_eq!(text, raw);
        assert!(calls.is_empty());
        assert_eq!(reason.as_deref(), Some("stop"));
    }

    #[test]
    fn stop_marker_immediately_after_tool_call_emits_tool_calls_finish_reason() {
        let (text, calls, reason) = run_pipeline(
            true,
            &[
                "<tool_call>{\"name\":\"ping\",\"arguments\":{}}</tool_call><|im_",
                "end|>ignored",
            ],
            "length",
        );
        assert_eq!(text, "");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "ping");
        assert_eq!(calls[0].arguments, "{}");
        assert_eq!(reason.as_deref(), Some("tool_calls"));
    }

    #[test]
    fn code_fenced_tool_call_inside_tags_and_utf8_arguments_parse_cleanly() {
        let fenced = "<tool_call>\n```json\n{\"name\":\"greet\",\"arguments\":{\"msg\":\"こんにちは 🌸\"}}\n```\n</tool_call>";
        let (text, calls, reason) = run_pipeline(true, &[fenced], "stop");
        assert_eq!(text, "");
        assert_eq!(reason.as_deref(), Some("tool_calls"));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "greet");
        assert_eq!(calls[0].arguments, r#"{"msg":"こんにちは 🌸"}"#);
    }

    #[test]
    fn stray_open_brace_before_tool_call_tag_still_parses_tag() {
        let input = r#"{<tool_call>{"name":"ping","arguments":{}}</tool_call>"#;
        let (text, calls, reason) = run_pipeline(true, &[input], "stop");
        assert_eq!(text, "{");
        assert_eq!(reason.as_deref(), Some("tool_calls"));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "ping");
    }

    #[test]
    fn bare_json_handles_braces_and_escaped_quotes_inside_string_arguments() {
        let input = r#"{"name":"notes::save","arguments":{"body":"say \"hi } there\" ok"}}"#;
        let chunks: Vec<&str> = input
            .as_bytes()
            .chunks(3)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect();
        let (text, calls, reason) = run_pipeline(true, &chunks, "stop");
        assert_eq!(text, "");
        assert_eq!(reason.as_deref(), Some("tool_calls"));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "notes::save");
        assert_eq!(calls[0].arguments, r#"{"body":"say \"hi } there\" ok"}"#);
    }

    #[test]
    fn unclosed_tool_call_tag_with_complete_valid_json_recovers_on_finish() {
        let input = r#"<tool_call>{"name":"time::now","arguments":{}}"#;
        let (text, calls, reason) = run_pipeline(true, &[input], "stop");
        assert_eq!(text, "");
        assert_eq!(reason.as_deref(), Some("tool_calls"));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id.as_deref(), Some("call_local_1"));
        assert_eq!(calls[0].name, "time::now");
        assert_eq!(calls[0].arguments, "{}");
    }
}
