// SPDX-License-Identifier: MIT

//! Caption boundaries belong to the visible answer, not to a provider's
//! rewritten words, clip count or duration.

use super::{TtsChunker, UstOptions};
use regex::{Captures, Regex, Replacer};
use std::borrow::Cow;
use std::ops::Range;

/// Upper bound in source Unicode scalars for a compact caption plank.
pub const CAPTION_CHUNK_CHARS: usize = 80;

// A short exchange still gets separately paced clips. A burst of single-word
// sentences must not turn into a provider request per word.
const EXTRA_SHORT_CUTS: usize = 4;

/// Visible caption surface at admission. It determines which source cuts can
/// justify separate clips, not whether this reply owns its playback meter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptionMode {
    /// Retain ordinary speech chunking and publish only scoped mouth levels.
    Off,
    /// Follow the current sentence in the docked caption bar.
    Sentences,
    /// Follow compact chunks within each sentence in the active head plank.
    Plank,
}

/// Visible assistant prose for captions and completed-turn speech. Use the
/// authoritative snapshot, not a single delta: incomplete controls and fences
/// stay hidden until the next snapshot. No voice-profile transform is applied.
pub fn caption_text(text: &str) -> Cow<'_, str> {
    let text = crate::display::strip_markers(text);
    if !text.contains("<|")
        && !text.contains("```")
        && !text.contains("~~~")
        && !text.ends_with('<')
    {
        return text;
    }
    let mut chunker = TtsChunker {
        wire: text.into_owned(),
        ..TtsChunker::default()
    };
    chunker.sanitize(false);
    // In presentation a trailing tilde or inline backtick is still authored
    // text. In particular, the voice profile may pronounce a single tilde.
    if chunker.fence.is_none() && chunker.wire.starts_with(['~', '`']) {
        chunker.text.push_str(&chunker.wire);
    }
    Cow::Owned(chunker.text)
}

/// Split the result of [`caption_text`] into the source sentences indexed by
/// [`super::VoiceRoute::speak_captioned`]. Keep punctuation and the final
/// fragment, without imposing speech clip lengths or coalescing short replies.
pub fn caption_sentences(text: &str) -> impl Iterator<Item = &str> {
    ranges(text).map(move |range| &text[range])
}

/// Compact pieces of a single visible sentence, preferring a clause then a
/// word break. A word exceeding the limit is cut only between Unicode scalars.
pub fn caption_chunks(sentence: &str, max_chars: usize) -> impl Iterator<Item = &str> {
    chunk_ranges(sentence, max_chars).map(move |range| &sentence[range])
}

fn chunk_ranges(text: &str, max_chars: usize) -> impl Iterator<Item = Range<usize>> + '_ {
    let text = text.trim_end();
    let limit = max_chars.max(1);
    let mut cursor = 0;
    std::iter::from_fn(move || {
        let remaining = text[cursor..].trim_start();
        if remaining.is_empty() {
            return None;
        }
        let start = text.len() - remaining.len();
        let mut end = remaining.len();
        let mut clause = None;
        let mut word = None;
        let mut previous = ' ';
        for (count, (offset, ch)) in remaining.char_indices().enumerate() {
            if ch.is_whitespace() && !previous.is_whitespace() {
                word = Some(offset);
                if ".,!?;—~:。、！？；：".contains(previous) {
                    clause = word;
                }
            }
            if count == limit {
                end = clause.or(word).unwrap_or(offset);
                break;
            }
            previous = ch;
        }
        cursor = start + end;
        Some(start..cursor)
    })
}

fn ranges(mut text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let len = text.len();
    std::iter::from_fn(move || {
        text = text.trim_start();
        if text.is_empty() {
            return None;
        }
        let start = len - text.len();
        let end = TtsChunker::sentence_end(text, 1, usize::MAX, true).unwrap_or(text.len());
        let (sentence, rest) = text.split_at(end);
        text = rest;
        Some(start..start + sentence.trim_end().len())
    })
}

#[derive(Default)]
struct Cut {
    offset: usize,
    sentence: usize,
    chunk: usize,
}

/// Offsets of the second and subsequent source parts in the spoken copy.
/// Keep duplicates: a muted part takes no clips but still occupies its original
/// display index. Uncaptioned jobs have no offsets or mapping work.
#[derive(Default)]
pub(super) struct SentenceCuts(Vec<Cut>);

impl SentenceCuts {
    pub(super) fn prepare<'a>(
        raw: &'a str,
        options: &UstOptions,
        mode: Option<CaptionMode>,
    ) -> (Cow<'a, str>, Self) {
        let source = if mode.is_some() {
            caption_text(raw)
        } else {
            Cow::Borrowed(raw)
        };
        let mut cuts = Self::default();
        if let Some(mode @ (CaptionMode::Sentences | CaptionMode::Plank)) = mode {
            for (sentence, span) in ranges(&source).enumerate() {
                if sentence != 0 {
                    cuts.0.push(Cut {
                        offset: span.start,
                        sentence,
                        chunk: 0,
                    });
                }
                if mode == CaptionMode::Plank {
                    let start = span.start;
                    for (chunk, piece) in chunk_ranges(&source[span], CAPTION_CHUNK_CHARS)
                        .enumerate()
                        .skip(1)
                    {
                        cuts.0.push(Cut {
                            offset: start + piece.start,
                            sentence,
                            chunk,
                        });
                    }
                }
            }
        }
        // Transform exactly once. Splitting first could utter a muted annotation
        // spanning two sentences or change a whole-answer replacement rule.
        let spoken = if options.enabled {
            Cow::Owned(super::transform_ust(&source, options, &mut cuts))
        } else {
            source
        };
        (spoken, cuts)
    }

    pub(super) fn split(
        mut self,
        text: &str,
        min: usize,
    ) -> impl Iterator<Item = (usize, usize, &str)> {
        // Never claim a later coordinate inside a coalesced clip. Empty spans
        // keep their cuts so the next audible one retains its own identity.
        if self.0.len() > EXTRA_SHORT_CUTS {
            let mut start = 0;
            let mut extra = EXTRA_SHORT_CUTS;
            self.0.retain(|cut| {
                let part = text[start..cut.offset].trim();
                if cut.chunk == 0
                    && part.chars().nth(min - 1).is_none()
                    && part.chars().any(char::is_alphanumeric)
                    && !part.contains("<|")
                {
                    if extra == 0 {
                        return false;
                    }
                    extra -= 1;
                }
                start = cut.offset;
                true
            });
        }
        let mut start = Cut::default();
        let last = Cut {
            offset: text.len(),
            ..Cut::default()
        };
        self.0.into_iter().chain([last]).map(move |end| {
            let part = (start.sentence, start.chunk, &text[start.offset..end.offset]);
            start = end;
            part
        })
    }

    // A Markdown label is retained source, not newly spoken words. Cuts inside
    // it must survive even when the destination and delimiters disappear.
    pub(super) fn link_labels(&mut self, re: &Regex, text: &str) -> String {
        if self.0.is_empty() {
            return re.replace_all(text, "$1").into_owned();
        }
        let mut edits = Edits::new(&mut self.0);
        let mut result = String::new();
        let mut copied = 0;
        for captures in re.captures_iter(text) {
            let whole = captures.get(0).expect("whole link");
            let label = captures.get(1).expect("visible label");
            result.push_str(&text[copied..whole.start()]);
            result.push_str(label.as_str());
            edits.replace(whole.start()..label.start(), 0);
            edits.replace(label.end()..whole.end(), 0);
            copied = whole.end();
        }
        result.push_str(&text[copied..]);
        edits.finish();
        result
    }

    pub(super) fn replace_all<'a>(
        &mut self,
        re: &Regex,
        text: &'a str,
        replacement: impl Replacer,
    ) -> Cow<'a, str> {
        self.replace(re, text, replacement, true)
    }

    pub(super) fn replace<'a>(
        &mut self,
        re: &Regex,
        text: &'a str,
        replacement: impl Replacer,
        global: bool,
    ) -> Cow<'a, str> {
        let limit = usize::from(!global);
        if self.0.is_empty() {
            return re.replacen(text, limit, replacement);
        }
        let mut edits = Edits::new(&mut self.0);
        let result = re.replacen(
            text,
            limit,
            Tracked {
                edits: &mut edits,
                replacement,
            },
        );
        edits.finish();
        result
    }

    pub(super) fn literal(&mut self, text: &str, from: &str, to: &str) -> String {
        if self.0.is_empty() {
            return text.replace(from, to);
        }
        let mut edits = Edits::new(&mut self.0);
        let mut result = String::with_capacity(text.len());
        let mut copied = 0;
        for (start, _) in text.match_indices(from) {
            result.push_str(&text[copied..start]);
            result.push_str(to);
            copied = start + from.len();
            edits.replace(start..copied, to.len());
        }
        result.push_str(&text[copied..]);
        edits.finish();
        result
    }

    pub(super) fn retain(&mut self, text: &mut String, keep: impl Fn(char) -> bool) {
        if self.0.is_empty() {
            text.retain(keep);
            return;
        }
        let mut edits = Edits::new(&mut self.0);
        let mut pos = 0;
        text.retain(|ch| {
            let start = pos;
            pos += ch.len_utf8();
            if keep(ch) {
                true
            } else {
                edits.replace(start..pos, 0);
                false
            }
        });
        edits.finish();
    }
}

// Reuse regex's actual expansion (including captures) without inserting
// sentinel characters into user text or running a rule a second time.
struct Tracked<'a, 'b, R> {
    edits: &'a mut Edits<'b>,
    replacement: R,
}

impl<R: Replacer> Replacer for Tracked<'_, '_, R> {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        let before = dst.len();
        self.replacement.replace_append(caps, dst);
        self.edits.replace(
            caps.get(0).expect("whole match").range(),
            dst.len() - before,
        );
    }
}

// Both edit spans and cuts are ordered UTF-8 offsets. Map each cut at most once
// per pass. A substitution crossing a cut belongs to its first source sentence.
struct Edits<'a> {
    cuts: std::slice::IterMut<'a, Cut>,
    read: usize,
    written: usize,
}

impl<'a> Edits<'a> {
    fn new(cuts: &'a mut [Cut]) -> Self {
        Self {
            cuts: cuts.iter_mut(),
            read: 0,
            written: 0,
        }
    }

    fn replace(&mut self, range: Range<usize>, len: usize) {
        let end = self.written + (range.start - self.read) + len;
        while self
            .cuts
            .as_slice()
            .first()
            .is_some_and(|cut| cut.offset <= range.end)
        {
            let cut = self.cuts.next().expect("remaining cut");
            cut.offset = if cut.offset <= range.start {
                self.written + (cut.offset - self.read)
            } else {
                end
            };
        }
        self.read = range.end;
        self.written = end;
    }

    fn finish(self) {
        if self.written != self.read {
            for cut in self.cuts {
                cut.offset = self.written + (cut.offset - self.read);
            }
        }
    }
}
