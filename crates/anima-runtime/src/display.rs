// SPDX-License-Identifier: MIT

//! Assistant presentation policies for chat, spoken replies and captions.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

const MAX_PREVIEW_LINES: usize = 2_000;
const MAX_PREVIEW_UTF16_UNITS: usize = 256 * 1024;
const MAX_INSERTED_CLOSERS: usize = 256;
const TRUNCATION_MARKER: &str = "\n\n… (truncated)";

static ATTRIBUTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?i-u:(?:ACTOR|ACT|DELAY|STICKER)(?::|\s)|llm_[A-Za-z0-9_:-])")
        .expect("legacy marker with body")
});
static LEGACY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?i-u:ACTOR|ACT|DELAY|STICKER|llm_[A-Za-z0-9_:-])").expect("legacy marker prefix")
});

/// Lexical state only: extracting presentation spans never executes a cue.
/// Match the core cue parser's quoting across slices without buffering a body.
#[derive(Default)]
pub(crate) struct Marker {
    quote: Option<u8>,
    escaped: bool,
    pipe: bool,
}

impl Marker {
    pub(crate) fn consume(&mut self, body: &str, piped_only: bool) -> Option<usize> {
        for (index, byte) in body.bytes().enumerate() {
            if self.escaped {
                self.escaped = false;
            } else if let Some(quote) = self.quote {
                if byte == b'\\' {
                    self.escaped = true;
                } else if byte == quote {
                    self.quote = None;
                }
            } else if matches!(byte, b'\'' | b'"') {
                self.quote = Some(byte);
            } else if (byte == b'>' && (!piped_only || self.pipe)) || (byte == b'}' && self.pipe) {
                return Some(index + 1);
            }
            self.pipe = byte == b'|';
        }
        None
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Attributed,
    Normalized,
    Legacy,
}

fn remove_markers(text: &str, pass: Pass) -> Cow<'_, str> {
    let mut result = String::new();
    let mut kept = 0;
    let mut cursor = 0;
    while let Some(offset) = text[cursor..].find("<|") {
        let start = cursor + offset;
        cursor = start + 2;
        let body = &text[cursor..];
        // `<|>` and `<|}` are literal operators, not overlapping delimiters.
        if body.starts_with(['>', '}'])
            || (pass == Pass::Attributed && !ATTRIBUTED.is_match(body))
            || (pass == Pass::Legacy && !LEGACY.is_match(body))
        {
            continue;
        }
        let mut marker = Marker::default();
        let end = match marker.consume(body, pass == Pass::Normalized) {
            Some(end) => end,
            // A malformed quote with a terminal normalized closer is still
            // hidden from display, even though it cannot execute as a cue.
            None if pass == Pass::Normalized && (body.ends_with("|>") || body.ends_with("|}")) => {
                body.len()
            }
            None => break,
        };
        cursor += end;
        if pass != Pass::Normalized {
            let body = &body[..end];
            if body.ends_with("|>") || body.ends_with("|}") {
                continue;
            }
            if body.contains(['\r', '\n']) && !body.ends_with("}>") {
                continue;
            }
        }
        result.push_str(&text[kept..start]);
        kept = cursor;
    }
    if kept == 0 {
        Cow::Borrowed(text)
    } else {
        result.push_str(&text[kept..]);
        Cow::Owned(result)
    }
}

fn remove_all(text: Cow<'_, str>, pass: Pass) -> Cow<'_, str> {
    match text {
        Cow::Borrowed(source) => remove_markers(source, pass),
        Cow::Owned(source) => match remove_markers(&source, pass) {
            Cow::Borrowed(_) => Cow::Owned(source),
            Cow::Owned(replaced) => Cow::Owned(replaced),
        },
    }
}

/// Removes display markers while preserving every non-marker character.
///
/// Strip attributed plain-`>` markers before a later normalized span can
/// swallow the intervening prose. Bare legacy tags retain their historical
/// lower priority. Unterminated text remains visible in the transcript.
pub fn strip_markers(text: &str) -> Cow<'_, str> {
    if !text.contains("<|") {
        return Cow::Borrowed(text);
    }
    let text = remove_markers(text, Pass::Attributed);
    let text = remove_all(text, Pass::Normalized);
    remove_all(text, Pass::Legacy)
}

// Count CRLF as one display unit. Stop before scanning or allocating for the
// rest of an oversized paste, even if its first line alone exceeds the cap.
fn preview_prefix(text: &str) -> &str {
    if text.len() <= MAX_PREVIEW_LINES {
        return text;
    }
    let mut chars = text.char_indices().peekable();
    let mut lines = 0;
    let mut units = 0;
    while let Some((offset, ch)) = chars.next() {
        if ch == '\r' {
            chars.next_if(|&(_, next)| next == '\n');
        }
        if matches!(ch, '\r' | '\n') {
            lines += 1;
            // A final newline terminates the last line; it isn't another one.
            if lines == MAX_PREVIEW_LINES && chars.peek().is_some() {
                return &text[..offset];
            }
        }
        units += ch.len_utf16();
        if units > MAX_PREVIEW_UTF16_UNITS {
            return &text[..offset];
        }
    }
    text
}

fn normalize_line_endings(text: &str) -> Cow<'_, str> {
    let Some((head, rest)) = text.split_once('\r') else {
        return Cow::Borrowed(text);
    };
    let mut normalized = String::with_capacity(text.len());
    normalized.push_str(head);
    for part in rest.split('\r') {
        normalized.push('\n');
        normalized.push_str(part.strip_prefix('\n').unwrap_or(part));
    }
    Cow::Owned(normalized)
}

// Non-fence lines also establish whether a quoted block is still contiguous.
fn quote_prefix(line: &str) -> (usize, usize) {
    let bytes = line.as_bytes();
    let mut depth = 0;
    let mut cursor = 0;
    loop {
        let group_start = cursor;
        while cursor - group_start < 3 && bytes.get(cursor) == Some(&b' ') {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'>') {
            return (depth, cursor);
        }
        depth += 1;
        cursor += 1;
        if bytes.get(cursor) == Some(&b' ') {
            cursor += 1;
        }
    }
}

fn parse_fence(content: &str) -> Option<(&str, &str)> {
    let kind = *content.as_bytes().first()?;
    if !matches!(kind, b'`' | b'~') {
        return None;
    }
    let len = content.bytes().take_while(|&byte| byte == kind).count();
    if len < 3 {
        return None;
    }
    let (marker, info) = content.split_at(len);
    if kind == b'`' && info.contains('`') {
        return None;
    }
    Some((marker, info.trim()))
}

#[derive(Eq, Hash, PartialEq)]
struct FenceKey {
    quote_depth: usize,
    quote_boundary: usize,
    marker_kind: u8,
}

#[derive(Default)]
struct CloserIndex {
    // (delimiter width, line end), from farthest/widest to nearest/narrowest.
    candidates: Vec<(usize, usize)>,
}

impl CloserIndex {
    fn insert(&mut self, width: usize, end: usize) {
        // In a reverse scan this closer supersedes every shorter or equal
        // one: any earlier opener they could close will reach this one first.
        while self.candidates.last().is_some_and(|&(len, _)| len <= width) {
            self.candidates.pop();
        }
        self.candidates.push((width, end));
    }

    fn nearest_at_least(&self, width: usize) -> Option<usize> {
        let count = self.candidates.partition_point(|&(len, _)| len >= width);
        self.candidates[..count].last().map(|&(_, end)| end)
    }
}

struct Fence<'a> {
    end: usize,
    matched_end: Option<usize>,
    closer: &'a str,
    demoted_info: Option<(&'a str, &'a str)>,
}

fn fence_repairs(text: &str) -> Vec<Fence<'_>> {
    let mut closers = HashMap::<FenceKey, CloserIndex>::new();
    let mut fences = Vec::new();
    let mut end = text.len();
    let mut quote_boundary = end;
    let mut rest_blank = true;
    for line in text.rsplit('\n') {
        let (quote_depth, start) = quote_prefix(line);
        if quote_depth == 0 {
            // Nested depths may recur within one outer quote, but not across
            // separate blockquotes divided by unquoted prose or a blank line.
            quote_boundary = end;
        }
        if let Some((marker, info)) = parse_fence(&line[start..]) {
            let key = FenceKey {
                quote_depth,
                quote_boundary: if quote_depth == 0 { 0 } else { quote_boundary },
                marker_kind: marker.as_bytes()[0],
            };
            let matched_end = closers
                .get(&key)
                .and_then(|index| index.nearest_at_least(marker.len()));
            if info.is_empty() {
                closers.entry(key).or_default().insert(marker.len(), end);
            }
            fences.push(Fence {
                end,
                matched_end,
                closer: &line[..start + marker.len()],
                demoted_info: (rest_blank && !info.is_empty()).then_some((&line[..start], info)),
            });
        }
        rest_blank = rest_blank && line.trim().is_empty();
        end = end.saturating_sub(line.len() + 1);
    }

    // Traverse in source order. A matched block owns all its lines, including
    // anything resembling another fence, through the closing delimiter.
    let mut skip_through = 0;
    fences.reverse();
    fences.retain(|fence| {
        if fence.end <= skip_through {
            return false;
        }
        if let Some(end) = fence.matched_end {
            skip_through = end;
            return false;
        }
        true
    });
    fences.truncate(MAX_INSERTED_CLOSERS);
    fences
}

/// Adds display-only closers to unmatched Markdown fences and bounds previews.
///
/// Unchanged text is borrowed. Limits apply to normalized source lines and
/// UTF-16 units before any synthetic closers or truncation notice are added.
pub fn balance_chat_code_fences(text: &str) -> Cow<'_, str> {
    let prefix = preview_prefix(text);
    let truncated = prefix.len() != text.len();
    let normalized = normalize_line_endings(prefix);
    let repairs = fence_repairs(&normalized);
    if repairs.is_empty() && !truncated {
        return normalized;
    }

    let suffix = if truncated { TRUNCATION_MARKER } else { "" };
    let mut bytes = normalized.len() + suffix.len();
    for repair in &repairs {
        bytes += 1 + repair.closer.len();
        if let Some((prefix, info)) = repair.demoted_info {
            bytes += 1 + prefix.len() + info.len();
        }
    }
    let mut output = String::with_capacity(bytes);
    let mut copied = 0;
    for repair in repairs {
        output.push_str(&normalized[copied..repair.end]);
        copied = repair.end;
        output.push('\n');
        output.push_str(repair.closer);
        if let Some((prefix, info)) = repair.demoted_info {
            output.push('\n');
            output.push_str(prefix);
            output.push_str(info);
        }
    }
    output.push_str(&normalized[copied..]);
    output.push_str(suffix);
    Cow::Owned(output)
}

/// Produces display text without changing the stored or streamed transcript.
pub fn message_text(text: &str) -> String {
    let visible = strip_markers(text);
    match visible {
        Cow::Borrowed(text) => balance_chat_code_fences(text).into_owned(),
        Cow::Owned(visible) => {
            let balanced = balance_chat_code_fences(&visible);
            if matches!(&balanced, Cow::Borrowed(_)) {
                drop(balanced);
                visible
            } else {
                balanced.into_owned()
            }
        }
    }
}
