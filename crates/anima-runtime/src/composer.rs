// SPDX-License-Identifier: MIT

//! Pure composer recall, Enter gestures, and plain-prompt reply suggestions.
//!
//! Recall and key timing belong to the owning composer, not to a global store.
//! Suggestion generation reads the selected conversation without submitting a
//! turn, changing its draft, or granting model-generated text tool privileges.

use std::collections::VecDeque;
use std::sync::LazyLock;

use anima_types::{LlmCompleteMessage, LlmCompleteRequest};
use regex::Regex;
use serde_json::{json, Value};

const RECALL_LIMIT: usize = 50;
const DOUBLE_ENTER_MS: u64 = 350;

/// The newest fifty successfully submitted texts, in composer-local memory.
///
/// Call [`Recall::push`] only after acceptance. Failed attempts must not evict
/// successful sends. Editing a recalled draft never mutates a stored entry.
#[derive(Debug)]
pub struct Recall {
    sent: VecDeque<String>,
    position: Option<usize>,
}

#[allow(clippy::derivable_impls)]
impl Default for Recall {
    fn default() -> Self {
        Self {
            sent: VecDeque::new(),
            position: None,
        }
    }
}

impl Recall {
    /// Remember an accepted send verbatim and restart navigation at the newest.
    ///
    /// Only consecutive identical sends are deduplicated. Even a duplicate
    /// resets navigation; nonconsecutive repetitions remain separate sends.
    pub fn push(&mut self, text: &str) {
        self.position = None;
        if self.sent.back().is_some_and(|last| last == text) {
            return;
        }
        if self.sent.len() == RECALL_LIMIT {
            self.sent.pop_front();
        }
        self.sent.push_back(text.to_owned());
    }

    /// Return the next older successful send, or leave `current` untouched.
    ///
    /// `current` is the caller's editable draft, not a replacement history
    /// entry. Scratch text is not captured: once navigation starts, walking
    /// forward past the newest send yields an empty draft, as in the original
    /// composer. At an empty history or the oldest boundary, `None` means the
    /// caller must preserve its current text and selection.
    pub fn previous(&mut self, _current: &str) -> Option<String> {
        let position = match self.position {
            Some(position) => position.checked_sub(1)?,
            None => self.sent.len().checked_sub(1)?,
        };
        self.position = Some(position);
        Some(self.sent[position].clone())
    }

    /// Return a newer successful send, then an empty draft past the newest.
    ///
    /// Returns `None` when no recall is active. This preserves an unsent draft
    /// on ArrowDown until ArrowUp actually enters the history.
    pub fn next_entry(&mut self) -> Option<String> {
        let position = self.position? + 1;
        if position == self.sent.len() {
            self.position = None;
            return Some(String::new());
        }
        self.position = Some(position);
        Some(self.sent[position].clone())
    }
}

/// The action for one non-repeated Enter key press in an editable composer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnterAction {
    /// Leave the event to the IME/editor; never submit or request suggestions.
    Ignore,
    /// Insert the editor's normal newline without arming a double-Enter action.
    Newline,
    /// Submit the current draft through the ordinary send action.
    Send,
    /// Request suggestions; the caller still gates empty or already-busy drafts.
    Suggest,
    /// Insert a normal newline while awaiting the second plain Enter.
    Wait,
}

/// Independent send/suggest double-Enter windows for one composer.
#[derive(Debug, Default)]
pub struct EnterPolicy {
    send_enter: Option<u64>,
    suggest_enter: Option<u64>,
}

impl EnterPolicy {
    /// Clear both pending gestures on button sends, session changes, or reset.
    pub fn reset(&mut self) {
        self.send_enter = None;
        self.suggest_enter = None;
    }

    /// Apply saved `enter`, `ctrl-enter`, or `double-enter` preferences.
    ///
    /// Suggest also accepts `disabled`. Unknown send/suggest values use `enter`
    /// and `double-enter` respectively. Suggestions have precedence over sends.
    /// Ctrl and Meta share `ctrl_or_meta`; Shift always requests a newline,
    /// while IME confirmation and key repeat never trigger or advance timing.
    /// A double Enter includes exactly 350 ms, including a first press at zero.
    /// Every Send/Suggest clears both windows. The caller must also call
    /// [`Self::reset`] on non-keyboard submissions. `Wait` permits the first
    /// newline rather than swallowing an otherwise ordinary editor event.
    #[allow(clippy::too_many_arguments)]
    pub fn press(
        &mut self,
        send: &str,
        suggest: &str,
        ctrl_or_meta: bool,
        shift: bool,
        ime: bool,
        repeat: bool,
        now_ms: u64,
    ) -> EnterAction {
        if ime || repeat {
            return EnterAction::Ignore;
        }
        if shift {
            return EnterAction::Newline;
        }
        let send = match send {
            "enter" | "ctrl-enter" | "double-enter" => send,
            _ => "enter",
        };
        let suggest = match suggest {
            "enter" | "ctrl-enter" | "double-enter" | "disabled" => suggest,
            _ => "double-enter",
        };
        let mut waiting = false;
        let suggest_now = match (suggest, ctrl_or_meta) {
            ("enter", false) | ("ctrl-enter", true) => true,
            ("double-enter", false) => {
                let trigger = double_enter(&mut self.suggest_enter, now_ms);
                waiting = !trigger;
                trigger
            }
            _ => false,
        };
        if suggest_now {
            self.reset();
            return EnterAction::Suggest;
        }
        let send_now = match (send, ctrl_or_meta) {
            ("enter", false) | ("ctrl-enter", true) => true,
            ("double-enter", false) => {
                let trigger = double_enter(&mut self.send_enter, now_ms);
                waiting |= !trigger;
                trigger
            }
            _ => false,
        };
        if send_now {
            self.reset();
            EnterAction::Send
        } else if waiting {
            EnterAction::Wait
        } else {
            EnterAction::Newline
        }
    }
}

fn double_enter(previous: &mut Option<u64>, now: u64) -> bool {
    if previous.is_some_and(|before| {
        now.checked_sub(before)
            .is_some_and(|elapsed| elapsed <= DOUBLE_ENTER_MS)
    }) {
        *previous = None;
        true
    } else {
        *previous = Some(now);
        false
    }
}

/// Safe feedback for unsuccessful suggestion generation, without model details.
pub const PRODUCER_ERROR_MESSAGE: &str =
    "Could not generate suggestions. Check your provider settings and retry.";

/// The plain-mode roleplay prompt, with substitutions applied in source order.
pub const DEFAULT_SYSTEM_PROMPT_TEMPLATE: &str = "You are a dialogue writing assistant for an interactive roleplay. \n\
Your job is to suggest {count} things the USER could say next, written in the user's natural, personal voice, please ensure you follow their style of capitalization and punctuation and the way they say things including action brackets and asterisks to imitate the user as closely as possible.\n\
\n\
The conversation so far involves the user chatting with {characterName}.\n\
{guidance}\n\
\n\
Rules:\n\
- Each suggestion must sound like something the user would naturally say, not a formal prompt\n\
{lengthRule}\n\
- No meta-commentary, no \"(OOC)\" notes, no quotation marks around the message text\n\
- Output exactly {count} options matching the requested voice style.";

const SHORT_REPLY_RULE: &str = "- Keep each message under 2 sentences";
const LONG_REPLY_RULE: &str = "- Match the user's typical response length and depth, generating detailed, paragraph-length options (multiple sentences and rich actions) rather than short dialogue snippets";

/// Plain-mode generation choices; no provider identity or credentials are input.
#[derive(Clone, Copy, Debug)]
pub struct ProducerOptions {
    /// Maximum number of usable options to request and keep.
    pub count: usize,
    /// Number of recent user/assistant entries; zero or negative omits history.
    pub context_depth: i32,
    /// Request fewer than two sentences instead of paragraph-length replies.
    pub short_replies: bool,
}

impl Default for ProducerOptions {
    fn default() -> Self {
        Self {
            count: 2,
            context_depth: 6,
            short_replies: true,
        }
    }
}

/// A selectable next user reply; choosing it fills a draft and never auto-sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// Brief label shown on the choice.
    pub title: String,
    /// Exact trimmed text to insert into the editable composer.
    pub message: String,
}

/// A malformed or unusable suggestion response, with no provider text attached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("Could not generate suggestions. Check your provider settings and retry.")]
pub struct ProducerError;

/// Substitute count, character, guidance, then length rule, in that order.
///
/// Replacement values are not recursively substituted; tokens introduced by a
/// later replacement cannot re-enter an earlier substitution pass.
pub fn compile_producer_prompt(
    template: &str,
    count: usize,
    character_name: &str,
    guidance: Option<&str>,
    short_replies: bool,
) -> String {
    let guidance = guidance
        .map(trim_producer_text)
        .filter(|text| !text.is_empty());
    let guidance = guidance.map_or_else(String::new, |value| {
        format!("The user wants suggestions that feel like: \"{value}\"")
    });
    template
        .replace("{count}", &count.to_string())
        .replace("{characterName}", character_name)
        .replace("{guidance}", &guidance)
        .replace(
            "{lengthRule}",
            if short_replies {
                SHORT_REPLY_RULE
            } else {
                LONG_REPLY_RULE
            },
        )
}

fn trim_producer_text(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// Remove ACT, generic angle-pipe markers, then bracketed spans from context.
///
/// Each removed span becomes a space before carriage returns and whitespace
/// collapse. Incomplete spans remain ordinary text. This does not modify the
/// source transcript or its separate acting-cue parsing.
pub fn sanitize_producer_content(text: &str) -> String {
    static PATTERNS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
        [
            Regex::new(r"<\|ACT:[^>]*\|>").expect("valid ACT context pattern"),
            Regex::new(r"<\|[^>]+\|>").expect("valid marker context pattern"),
            Regex::new(r"\[[^\]]+\]").expect("valid bracket context pattern"),
        ]
    });
    let act = PATTERNS[0].replace_all(text, " ");
    let markers = PATTERNS[1].replace_all(&act, " ");
    let brackets = PATTERNS[2].replace_all(&markers, " ");
    let mut result = String::with_capacity(brackets.len());
    let mut space = false;
    for character in brackets.chars() {
        if character.is_whitespace() || character == '\u{feff}' {
            space = !result.is_empty();
        } else {
            if space {
                result.push(' ');
                space = false;
            }
            result.push(character);
        }
    }
    result
}

/// Build the two plain-mode messages from oldest-first conversation entries.
///
/// Only exact `user` and `assistant` roles count toward the context window;
/// system/tool history never enters either message. History is sanitized and
/// labeled `User` or the supplied character name, without another persona.
pub fn build_producer_messages(
    character_name: &str,
    history: &[LlmCompleteMessage],
    guidance: Option<&str>,
    options: ProducerOptions,
) -> Vec<LlmCompleteMessage> {
    let window: Vec<_> = history
        .iter()
        .rev()
        .filter(|entry| matches!(entry.role.as_str(), "user" | "assistant"))
        .take(options.context_depth.max(0) as usize)
        .collect();
    let mut transcript = String::new();
    for entry in window.into_iter().rev() {
        if !transcript.is_empty() {
            transcript.push('\n');
        }
        transcript.push_str(if entry.role == "user" {
            "User"
        } else {
            character_name
        });
        transcript.push_str(": ");
        transcript.push_str(&sanitize_producer_content(&entry.content));
    }
    vec![
        LlmCompleteMessage {
            role: "system".into(),
            content: compile_producer_prompt(DEFAULT_SYSTEM_PROMPT_TEMPLATE, options.count, character_name, guidance, options.short_replies),
        },
        LlmCompleteMessage {
            role: "user".into(),
            content: format!("Here is the conversation history so far:\n{transcript}\n\nGenerate {} options for what the User could say next.", options.count),
        },
    ]
}

/// Build a bounded structured completion without provider/model hints or tools.
///
/// Provider and model are resolved inside the runtime from its actual saved
/// selection. This uses plain prompt mode, never a cache-aligned persona flow.
pub fn producer_request(
    character_name: &str,
    history: &[LlmCompleteMessage],
    guidance: Option<&str>,
    options: ProducerOptions,
) -> LlmCompleteRequest {
    LlmCompleteRequest {
        provider_id: None,
        model: None,
        messages: build_producer_messages(character_name, history, guidance, options),
        schema: Some(json!({
            "type": "object",
            "properties": {"options": {"type": "array", "items": {
                "type": "object",
                "properties": {"title": {"type": "string"}, "message": {"type": "string"}},
                "required": ["title", "message"], "additionalProperties": false
            }}},
            "required": ["options"], "additionalProperties": false
        })),
        response_format: Some("json".into()),
        temperature: None,
        max_tokens: None,
        timeout_ms: Some(30_000),
    }
}

/// Keep valid, nonblank title/message options in order, trimmed and capped.
///
/// Malformed individual entries are skipped. An invalid root/options shape,
/// zero requested choices, or no usable survivors returns a fixed safe error.
pub fn parse_producer_choices(
    value: &Value,
    count: usize,
) -> Result<Vec<Suggestion>, ProducerError> {
    let options = value
        .as_object()
        .and_then(|object| object.get("options"))
        .and_then(Value::as_array)
        .ok_or(ProducerError)?;
    if count == 0 {
        return Err(ProducerError);
    }
    let mut choices = Vec::with_capacity(count.min(options.len()));
    for option in options {
        let Some(title) = option.get("title").and_then(Value::as_str) else {
            continue;
        };
        let Some(message) = option.get("message").and_then(Value::as_str) else {
            continue;
        };
        let title = trim_producer_text(title);
        let message = trim_producer_text(message);
        if title.is_empty() || message.is_empty() {
            continue;
        }
        choices.push(Suggestion {
            title: title.to_owned(),
            message: message.to_owned(),
        });
        if choices.len() == count {
            break;
        }
    }
    if choices.is_empty() {
        Err(ProducerError)
    } else {
        Ok(choices)
    }
}

/// Prefer a structured JSON object; decode text only if no object was provided.
///
/// A present but malformed object must not be replaced by conflicting text.
/// Text fallback is JSON, not prose, markdown-fence extraction, or code.
pub fn parse_producer_response(
    structured: Option<&Value>,
    text: &str,
    count: usize,
) -> Result<Vec<Suggestion>, ProducerError> {
    if let Some(value) = structured.filter(|value| value.is_object()) {
        return parse_producer_choices(value, count);
    }
    let value: Value = serde_json::from_str(text).map_err(|_| ProducerError)?;
    parse_producer_choices(&value, count)
}

impl crate::RuntimeHandle {
    /// Suggest next user replies from the selected session's last six entries.
    ///
    /// `character_id` and [`Self::history_revision`] identify the reviewed target.
    /// A missing session or changed speaker or revision returns `Ok(None)` before
    /// provider selection. A blank session uses the stage and the revision of
    /// `""` with empty history. `character` is only a display label; a blank one
    /// uses Companion. Nonblank labels and guidance are trimmed.
    ///
    /// Admission and the history snapshot share Send's writer gate. Completion
    /// runs after releasing it; callers must discard results after switching.
    /// No turn, draft, session, tool permission or selection is modified.
    ///
    /// Missing provider, completion, and parsing failures return a value-free
    /// [`crate::RuntimeError`]; callers may display [`PRODUCER_ERROR_MESSAGE`].
    pub async fn suggest_replies(
        &self,
        session_id: &str,
        character_id: &str,
        revision: u64,
        character: &str,
        guidance: &str,
    ) -> Result<Option<Vec<Suggestion>>, crate::RuntimeError> {
        let permit = self.acquire()?;
        let session_id = (!session_id.trim().is_empty()).then(|| session_id.to_owned());
        let character_id = character_id.to_owned();
        let Some((selection, history)) = self
            .write(move |services| -> Result<_, crate::RuntimeError> {
                let expected = Some((character_id.as_str(), revision));
                if crate::chat::resolve_target(services, session_id.as_deref(), expected)?.is_none()
                {
                    return Ok(None);
                }
                let selection = crate::providers::selection(&services.core)?
                    .ok_or(crate::RuntimeError::Store)?;
                let history = if let Some(session_id) = session_id {
                    services.core.db.with_connection(|connection| {
                        let mut statement = connection.prepare(
                            "select role, content from messages
                             where session_id = ?1 and role in ('user', 'assistant')
                             order by created_at desc, rowid desc limit 6",
                        )?;
                        let rows = statement.query_map([session_id], |row| {
                            Ok(LlmCompleteMessage {
                                role: row.get(0)?,
                                content: row.get(1)?,
                            })
                        })?;
                        let mut messages = rows.collect::<Result<Vec<_>, _>>()?;
                        messages.reverse();
                        Ok(messages)
                    })?
                } else {
                    Vec::new()
                };
                Ok(Some((selection, history)))
            })
            .await?
        else {
            return Ok(None);
        };
        let character = trim_producer_text(character);
        let character = if character.is_empty() {
            "Companion"
        } else {
            character
        };
        let options = ProducerOptions::default();
        let request = producer_request(character, &history, Some(guidance), options);
        let (provider, config, model) = selection;
        let response = permit
            .core
            .chat
            .complete(&provider, config, &model, request)
            .await
            .map_err(|_| crate::RuntimeError::Store)?;
        parse_producer_response(response.json.as_ref(), &response.text, options.count)
            .map(Some)
            .map_err(|_| crate::RuntimeError::Store)
    }
}
