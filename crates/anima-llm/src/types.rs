// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared typed request/response shapes for chat providers.

use serde::{Deserialize, Serialize};

/// Chat message role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// System message.
    System,
    /// User message.
    User,
    /// Assistant message.
    Assistant,
    /// Tool message.
    Tool,
}

impl Role {
    /// Wire representation used by OpenAI-compatible APIs.
    pub fn as_openai_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        }
    }
}

/// One binary image attached to a chat message (content part).
///
/// `data_b64` carries the raw image bytes base64-encoded (no `data:` prefix);
/// `mime_type` is the media type (e.g. `image/png`). Carried alongside the
/// plain-text `content` so text-only messages keep their legacy shape; the
/// HTTP clients emit image parts only when at least one image is present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImagePart {
    /// Image media type (`image/png`, `image/jpeg`, `image/webp`, `image/gif`, ...).
    pub mime_type: String,
    /// Base64-encoded image bytes (no data-URL prefix).
    pub data_b64: String,
}

/// One part of a multimodal chat message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentPart {
    /// Text part.
    Text(String),
    /// Image part.
    Image(ImagePart),
}

/// Chat message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    /// Role.
    pub role: Role,
    /// Text content. Empty for image-only messages.
    pub content: String,
    /// Optional tool call id (for [`Role::Tool`] messages).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Assistant invocations answered by subsequent tool messages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// Image content parts, in order. Empty for text-only messages; skipped
    /// in serialization so legacy text-only payloads stay byte-identical.
    #[serde(default, skip)]
    pub images: Vec<ImagePart>,
}

impl ChatMessage {
    /// Text-only message.
    pub fn text(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            tool_call_id: None,
            tool_calls: Vec::new(),
            images: Vec::new(),
        }
    }

    /// Message with text plus image parts (text may be empty).
    pub fn with_images(role: Role, content: impl Into<String>, images: Vec<ImagePart>) -> Self {
        Self {
            role,
            content: content.into(),
            tool_call_id: None,
            tool_calls: Vec::new(),
            images,
        }
    }

    /// Whether the message carries any image parts.
    pub fn has_images(&self) -> bool {
        !self.images.is_empty()
    }

    /// Content parts in wire order: the text part first (when non-empty),
    /// then one part per image.
    pub fn content_parts(&self) -> Vec<ContentPart> {
        let mut parts = Vec::with_capacity(self.images.len() + 1);
        if !self.content.is_empty() {
            parts.push(ContentPart::Text(self.content.clone()));
        }
        parts.extend(self.images.iter().cloned().map(ContentPart::Image));
        parts
    }
}

/// A tool the model may call, described by a serialized JSON Schema.
///
/// `parameters_schema` holds the tool's JSON Schema as a JSON *string*
/// (e.g. `{"type":"object","properties":{...}}`). Keeping it a string keeps raw
/// `serde_json::Value` out of the public API; it is parsed back into a value
/// only at the HTTP boundary when a request body is assembled.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    /// Tool name (unique within a request).
    pub name: String,
    /// Human-readable tool description sent to the model.
    pub description: String,
    /// Serialized JSON Schema for the tool parameters.
    pub parameters_schema: String,
}

impl ToolSpec {
    /// Create a tool spec from a name, description, and serialized JSON Schema.
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters_schema: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            parameters_schema: parameters_schema.into(),
        }
    }
}

/// One tool invocation the model asked for.
///
/// Providers can report these before the terminal finish reason arrives.
/// `arguments` is the raw JSON object text the model produced; it may be empty
/// or arrive split across chunks, so callers concatenate before use.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolCall {
    /// Provider-assigned correlation id; the tool result must echo it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Tool name to invoke.
    pub name: String,
    /// Tool arguments as a JSON object string (may be empty).
    #[serde(default)]
    pub arguments: String,
}

/// Chat request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatRequest {
    /// Model name.
    pub model: String,
    /// Messages.
    pub messages: Vec<ChatMessage>,
    /// Optional system prompt (also appendable as a [`Role::System`] message).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// Temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Nucleus sampling probability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    /// Max tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Tools the model may call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolSpec>,
}

impl ChatRequest {
    /// Create a minimal request with no optional fields set.
    pub fn new(model: impl Into<String>, messages: Vec<ChatMessage>) -> Self {
        Self {
            model: model.into(),
            messages,
            system: None,
            temperature: None,
            top_p: None,
            max_tokens: None,
            tools: Vec::new(),
        }
    }
}

/// One streamed chunk of a chat completion.
///
/// `delta` carries incremental text (empty for control-only chunks).
/// `finish_reason` is set on the terminal chunk (`"stop"`, `"length"`,
/// `"tool_calls"`, ... — provider-native spelling) when known.
/// `reasoning` carries incremental reasoning/thinking tokens for providers
/// that expose them separately (e.g. `reasoning_content`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatChunk {
    /// Incremental text delta (may be empty).
    pub delta: String,
    /// Provider-reported finish reason, set on the terminal chunk when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    /// Incremental reasoning delta, for providers with a separate reasoning channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    /// Tool calls or incremental argument fragments requested in this chunk.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
}

impl ChatChunk {
    /// Text-only delta chunk.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            delta: text.into(),
            finish_reason: None,
            reasoning: None,
            tool_calls: Vec::new(),
        }
    }

    /// Reasoning-only delta chunk.
    pub fn reasoning(text: impl Into<String>) -> Self {
        Self {
            delta: String::new(),
            finish_reason: None,
            reasoning: Some(text.into()),
            tool_calls: Vec::new(),
        }
    }

    /// Terminal chunk carrying a finish reason.
    pub fn finish(reason: impl Into<String>) -> Self {
        Self {
            delta: String::new(),
            finish_reason: Some(reason.into()),
            reasoning: None,
            tool_calls: Vec::new(),
        }
    }

    /// Terminal chunk that asks the caller to run `tool_calls`.
    pub fn tool_calls(calls: Vec<ToolCall>) -> Self {
        Self {
            delta: String::new(),
            finish_reason: Some("tool_calls".to_string()),
            reasoning: None,
            tool_calls: calls,
        }
    }
}

/// Model descriptor returned by a provider's model list endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Model identifier (as the provider expects it back in requests).
    pub id: String,
    /// Owning organization, when the provider reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
}
