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

#[derive(Clone, Copy)]
struct Fence<'a> {
    prefix: &'a str,
    info: &'a str,
    marker_kind: u8,
    marker_len: usize,
    quote_depth: usize,
}

fn parse_fence(line: &str) -> Option<Fence<'_>> {
    let bytes = line.as_bytes();
    let mut prefix_end = 0;
    let mut quote_depth = 0;

    loop {
        let group_start = prefix_end;
        let mut cursor = group_start;
        while cursor < bytes.len() && bytes[cursor] == b' ' && cursor - group_start < 3 {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'>') {
            break;
        }

        cursor += 1;
        if bytes.get(cursor) == Some(&b' ') {
            cursor += 1;
        }
        prefix_end = cursor;
        quote_depth += 1;
    }

    let mut marker_start = prefix_end;
    let mut leading_spaces = 0;
    while marker_start < bytes.len() && bytes[marker_start] == b' ' && leading_spaces < 3 {
        marker_start += 1;
        leading_spaces += 1;
    }

    let marker_kind = *bytes.get(marker_start)?;
    if marker_kind != b'`' && marker_kind != b'~' {
        return None;
    }

    let mut marker_end = marker_start;
    while marker_end < bytes.len() && bytes[marker_end] == marker_kind {
        marker_end += 1;
    }
    let marker_len = marker_end - marker_start;
    if marker_len < 3 {
        return None;
    }

    let raw_info = &line[marker_end..];
    if marker_kind == b'`' && raw_info.contains('`') {
        return None;
    }

    Some(Fence {
        prefix: &line[..marker_start],
        info: raw_info.trim(),
        marker_kind,
        marker_len,
        quote_depth,
    })
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct FenceKey {
    quote_depth: usize,
    marker_kind: u8,
}

struct CloserIndex {
    lengths: Vec<usize>,
    tree: Vec<usize>,
    leaf_count: usize,
}

impl CloserIndex {
    fn new(mut lengths: Vec<usize>) -> Self {
        lengths.sort_unstable();
        lengths.dedup();
        let leaf_count = lengths.len().next_power_of_two();
        Self {
            lengths,
            tree: vec![usize::MAX; leaf_count * 2],
            leaf_count,
        }
    }

    fn insert(&mut self, marker_len: usize, line_index: usize) {
        let slot = self
            .lengths
            .binary_search(&marker_len)
            .expect("every closer length is indexed before the reverse scan");
        let mut node = self.leaf_count + slot;
        self.tree[node] = self.tree[node].min(line_index);
        while node > 1 {
            node /= 2;
            self.tree[node] = self.tree[node * 2].min(self.tree[node * 2 + 1]);
        }
    }

    fn nearest_at_least(&self, marker_len: usize) -> Option<usize> {
        let start = self.lengths.partition_point(|length| *length < marker_len);
        if start == self.lengths.len() {
            return None;
        }

        let mut left = self.leaf_count + start;
        let mut right = self.leaf_count + self.lengths.len();
        let mut nearest = usize::MAX;
        while left < right {
            if left & 1 == 1 {
                nearest = nearest.min(self.tree[left]);
                left += 1;
            }
            if right & 1 == 1 {
                right -= 1;
                nearest = nearest.min(self.tree[right]);
            }
            left /= 2;
            right /= 2;
        }

        (nearest != usize::MAX).then_some(nearest)
    }
}

#[derive(Clone, Copy)]
enum OutputLine<'a> {
    Source(&'a str),
    Synthetic(&'a str),
    DemotedInfo { prefix: &'a str, info: &'a str },
}

impl OutputLine<'_> {
    fn byte_len(self) -> usize {
        match self {
            Self::Source(text) | Self::Synthetic(text) => text.len(),
            Self::DemotedInfo { prefix, info } => prefix.len() + info.len(),
        }
    }

    fn append_to(self, output: &mut String) {
        match self {
            Self::Source(text) | Self::Synthetic(text) => output.push_str(text),
            Self::DemotedInfo { prefix, info } => {
                output.push_str(prefix);
                output.push_str(info);
            }
        }
    }
}

fn normalize_line_endings(text: &str) -> Option<String> {
    if !text.contains('\r') {
        return None;
    }

    let mut normalized = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut cursor = 0;
    while cursor < bytes.len() {
        if bytes[cursor] == b'\r' {
            normalized.push('\n');
            cursor += 1;
            if bytes.get(cursor) == Some(&b'\n') {
                cursor += 1;
            }
        } else {
            let character = text[cursor..]
                .chars()
                .next()
                .expect("cursor always points to a UTF-8 character boundary");
            normalized.push(character);
            cursor += character.len_utf8();
        }
    }
    Some(normalized)
}

fn utf16_prefix_end(text: &str, max_units: usize) -> Option<usize> {
    let mut used_units = 0;
    for (byte_index, character) in text.char_indices() {
        used_units += character.len_utf16();
        if used_units > max_units {
            return Some(byte_index);
        }
    }
    None
}

/// Adds display-only closers to unmatched Markdown fences and bounds previews.
///
/// The line and UTF-16-unit limits are independent, and an unchanged transcript
/// is borrowed. Closer lookup is indexed by quote depth, delimiter kind, and
/// delimiter length, avoiding a suffix scan for every unmatched opener.
pub fn balance_chat_code_fences(text: &str) -> Cow<'_, str> {
    let normalized_owned = normalize_line_endings(text);
    let normalized = normalized_owned.as_deref().unwrap_or(text);
    let has_terminal_newline = normalized.ends_with('\n');
    let mut line_count: usize = 0;
    let mut has_fence = false;
    for line in normalized.split('\n').take(MAX_PREVIEW_LINES + 2) {
        line_count += 1;
        has_fence |= parse_fence(line).is_some();
    }
    let content_lines = if has_terminal_newline {
        line_count.saturating_sub(1)
    } else {
        line_count
    };
    let utf16_end = utf16_prefix_end(normalized, MAX_PREVIEW_UTF16_UNITS);
    let truncated = content_lines > MAX_PREVIEW_LINES || utf16_end.is_some();

    if !truncated && !has_fence {
        return match normalized_owned {
            Some(normalized) => Cow::Owned(normalized),
            None => Cow::Borrowed(text),
        };
    }

    let mut lines = normalized
        .split('\n')
        .take(MAX_PREVIEW_LINES + 2)
        .collect::<Vec<_>>();
    if truncated {
        if let Some(end) = utf16_end {
            lines = normalized[..end]
                .split('\n')
                .take(MAX_PREVIEW_LINES)
                .collect();
        } else {
            lines.truncate(MAX_PREVIEW_LINES);
        }
    }

    let fences = lines
        .iter()
        .map(|line| parse_fence(line))
        .collect::<Vec<_>>();
    let mut lengths_by_key = HashMap::<FenceKey, Vec<usize>>::new();
    for fence in fences
        .iter()
        .flatten()
        .filter(|fence| fence.info.is_empty())
    {
        lengths_by_key
            .entry(FenceKey {
                quote_depth: fence.quote_depth,
                marker_kind: fence.marker_kind,
            })
            .or_default()
            .push(fence.marker_len);
    }
    let mut closers = lengths_by_key
        .into_iter()
        .map(|(key, lengths)| (key, CloserIndex::new(lengths)))
        .collect::<HashMap<_, _>>();

    // The reverse index answers each opener with its nearest later empty-info
    // fence of compatible depth, delimiter kind, and sufficient length.
    let mut matching_closer = vec![None; lines.len()];
    for line_index in (0..lines.len()).rev() {
        let Some(fence) = fences[line_index] else {
            continue;
        };
        let key = FenceKey {
            quote_depth: fence.quote_depth,
            marker_kind: fence.marker_kind,
        };
        if let Some(index) = closers.get(&key) {
            matching_closer[line_index] = index.nearest_at_least(fence.marker_len);
        }
        if fence.info.is_empty() {
            closers
                .get_mut(&key)
                .expect("empty-info fences were indexed before the reverse scan")
                .insert(fence.marker_len, line_index);
        }
    }

    // A single suffix pass replaces the old per-opener scan of all later lines.
    let mut has_nonblank_suffix = vec![false; lines.len() + 1];
    for line_index in (0..lines.len()).rev() {
        has_nonblank_suffix[line_index] =
            !lines[line_index].trim().is_empty() || has_nonblank_suffix[line_index + 1];
    }

    let mut output_lines = Vec::with_capacity(lines.len() + MAX_INSERTED_CLOSERS);
    let mut closers_added = 0;
    let mut line_index = 0;
    while line_index < lines.len() {
        let Some(opener) = fences[line_index] else {
            output_lines.push(OutputLine::Source(lines[line_index]));
            line_index += 1;
            continue;
        };

        output_lines.push(OutputLine::Source(lines[line_index]));
        if let Some(closer_index) = matching_closer[line_index] {
            for &line in &lines[line_index + 1..=closer_index] {
                output_lines.push(OutputLine::Source(line));
            }
            line_index = closer_index + 1;
            continue;
        }

        if closers_added < MAX_INSERTED_CLOSERS {
            let closer_end = opener.prefix.len() + opener.marker_len;
            output_lines.push(OutputLine::Synthetic(&lines[line_index][..closer_end]));
            if !opener.info.is_empty() && !has_nonblank_suffix[line_index + 1] {
                output_lines.push(OutputLine::DemotedInfo {
                    prefix: opener.prefix,
                    info: opener.info,
                });
            }
            closers_added += 1;
        }
        line_index += 1;
    }

    if !truncated && normalized_owned.is_none() && closers_added == 0 {
        return Cow::Borrowed(text);
    }

    let output_bytes = output_lines
        .iter()
        .map(|line| line.byte_len())
        .sum::<usize>()
        + output_lines.len().saturating_sub(1)
        + if truncated {
            TRUNCATION_MARKER.len()
        } else {
            0
        };
    let mut output = String::with_capacity(output_bytes);
    for (line_index, line) in output_lines.into_iter().enumerate() {
        if line_index != 0 {
            output.push('\n');
        }
        line.append_to(&mut output);
    }
    if truncated {
        output.push_str(TRUNCATION_MARKER);
    }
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
