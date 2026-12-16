// SPDX-License-Identifier: MIT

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

#[cfg(test)]
mod tdd_w022_tests {
    use super::*;

    #[test]
    fn role_openai_str_and_serde_lowercase() {
        assert_eq!(Role::System.as_openai_str(), "system");
        assert_eq!(Role::User.as_openai_str(), "user");
        assert_eq!(Role::Assistant.as_openai_str(), "assistant");
        assert_eq!(Role::Tool.as_openai_str(), "tool");
        for (role, json) in [
            (Role::System, "\"system\""),
            (Role::User, "\"user\""),
            (Role::Assistant, "\"assistant\""),
            (Role::Tool, "\"tool\""),
        ] {
            assert_eq!(serde_json::to_string(&role).unwrap(), json);
            let back: Role = serde_json::from_str(json).unwrap();
            assert_eq!(back, role);
        }
        assert!(serde_json::from_str::<Role>("\"User\"").is_err());
        assert!(serde_json::from_str::<Role>("\"admin\"").is_err());
    }

    #[test]
    fn chat_message_text_roundtrip_skips_optionals_and_images() {
        let m = ChatMessage::text(Role::User, "hello");
        assert!(!m.has_images());
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"role":"user","content":"hello"}"#
        );
        let back: ChatMessage =
            serde_json::from_str(r#"{"role":"user","content":"hello"}"#).unwrap();
        assert_eq!(back.role, Role::User);
        assert_eq!(back.content, "hello");
        assert_eq!(back.tool_call_id, None);
        assert!(back.tool_calls.is_empty());
        assert!(back.images.is_empty());
    }

    #[test]
    fn chat_message_with_images_serializes_without_images_but_carries_them() {
        let img = ImagePart {
            mime_type: "image/png".to_string(),
            data_b64: "aGVsbG8=".to_string(),
        };
        let m = ChatMessage::with_images(Role::Assistant, "", vec![img.clone()]);
        assert!(m.has_images());
        // images is #[serde(skip)]: never on the wire, defaults empty on read.
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"role":"assistant","content":""}"#
        );
        let back: ChatMessage =
            serde_json::from_str(r#"{"role":"assistant","content":""}"#).unwrap();
        assert!(!back.has_images());
        // ImagePart itself round-trips exactly.
        assert_eq!(
            serde_json::to_string(&img).unwrap(),
            r#"{"mime_type":"image/png","data_b64":"aGVsbG8="}"#
        );
        let part_back: ImagePart =
            serde_json::from_str(r#"{"mime_type":"image/png","data_b64":"aGVsbG8="}"#).unwrap();
        assert_eq!(part_back, img);
        assert_eq!(
            ContentPart::Image(img.clone()),
            ContentPart::Image(part_back)
        );
        assert_eq!(ContentPart::Text("x".into()), ContentPart::Text("x".into()));
    }

    #[test]
    fn chat_message_tool_fields_optional_and_serialize_when_present() {
        let mut m = ChatMessage::text(Role::Tool, "result");
        m.tool_call_id = Some("call_1".to_string());
        m.tool_calls = vec![ToolCall {
            id: Some("call_1".to_string()),
            name: "lookup".to_string(),
            arguments: r#"{"q":1}"#.to_string(),
        }];
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(
            json,
            r#"{"role":"tool","content":"result","tool_call_id":"call_1","tool_calls":[{"id":"call_1","name":"lookup","arguments":"{\"q\":1}"}]}"#
        );
        let back: ChatMessage = serde_json::from_str(&json).unwrap();
        assert_eq!(back.tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(back.tool_calls.len(), 1);
        assert_eq!(back.tool_calls[0].name, "lookup");
        assert_eq!(back.tool_calls[0].arguments, r#"{"q":1}"#);
    }

    #[test]
    fn tool_spec_and_tool_call_defaults_and_serde() {
        let spec = ToolSpec::new("search", "search docs", r#"{"type":"object"}"#);
        assert_eq!(
            serde_json::to_string(&spec).unwrap(),
            r#"{"name":"search","description":"search docs","parameters_schema":"{\"type\":\"object\"}"}"#
        );
        let back: ToolSpec = serde_json::from_str(
            r#"{"name":"search","description":"search docs","parameters_schema":"{\"type\":\"object\"}"}"#,
        )
        .unwrap();
        assert_eq!(back.name, "search");
        assert_eq!(back.parameters_schema, r#"{"type":"object"}"#);

        // ToolCall: id optional-skipped, arguments defaults when absent.
        let bare = ToolCall::default();
        assert_eq!(bare.id, None);
        assert_eq!(bare.name, "");
        assert_eq!(bare.arguments, "");
        assert_eq!(
            serde_json::to_string(&ToolCall {
                name: "f".to_string(),
                ..Default::default()
            })
            .unwrap(),
            r#"{"name":"f","arguments":""}"#
        );
        let parsed: ToolCall = serde_json::from_str(r#"{"name":"f"}"#).unwrap();
        assert_eq!(parsed.id, None);
        assert_eq!(parsed.arguments, "");
    }

    #[test]
    fn chat_request_new_skips_unset_and_roundtrips_full() {
        let req = ChatRequest::new("gpt-x", vec![ChatMessage::text(Role::User, "hi")]);
        assert_eq!(
            serde_json::to_string(&req).unwrap(),
            r#"{"model":"gpt-x","messages":[{"role":"user","content":"hi"}]}"#
        );
        let mut full = req.clone();
        full.system = Some("be brief".to_string());
        full.temperature = Some(0.5);
        full.top_p = Some(0.9);
        full.max_tokens = Some(128);
        full.tools = vec![ToolSpec::new("t", "d", "{}")];
        let json = serde_json::to_string(&full).unwrap();
        assert_eq!(
            json,
            r#"{"model":"gpt-x","messages":[{"role":"user","content":"hi"}],"system":"be brief","temperature":0.5,"top_p":0.9,"max_tokens":128,"tools":[{"name":"t","description":"d","parameters_schema":"{}"}]}"#
        );
        let back: ChatRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back.model, "gpt-x");
        assert_eq!(back.system.as_deref(), Some("be brief"));
        assert_eq!(back.temperature, Some(0.5));
        assert_eq!(back.top_p, Some(0.9));
        assert_eq!(back.max_tokens, Some(128));
        assert_eq!(back.tools[0].name, "t");
        // Missing optionals deserialize to None/empty.
        let minimal: ChatRequest =
            serde_json::from_str(r#"{"model":"m","messages":[]}"#).unwrap();
        assert_eq!(minimal.system, None);
        assert_eq!(minimal.temperature, None);
        assert_eq!(minimal.top_p, None);
        assert_eq!(minimal.max_tokens, None);
        assert!(minimal.tools.is_empty());
        assert!(serde_json::from_str::<ChatRequest>(r#"{"messages":[]}"#).is_err());
    }

    #[test]
    fn chat_chunk_constructors_defaults_and_serde() {
        let text = ChatChunk::text("ab");
        assert_eq!(text.delta, "ab");
        assert_eq!(text.finish_reason, None);
        assert_eq!(text.reasoning, None);
        assert!(text.tool_calls.is_empty());
        assert_eq!(serde_json::to_string(&text).unwrap(), r#"{"delta":"ab"}"#);

        let reasoning = ChatChunk::reasoning("think");
        assert_eq!(reasoning.delta, "");
        assert_eq!(reasoning.reasoning.as_deref(), Some("think"));
        assert_eq!(
            serde_json::to_string(&reasoning).unwrap(),
            r#"{"delta":"","reasoning":"think"}"#
        );

        let finish = ChatChunk::finish("stop");
        assert_eq!(
            serde_json::to_string(&finish).unwrap(),
            r#"{"delta":"","finish_reason":"stop"}"#
        );

        let tc = ChatChunk::tool_calls(vec![ToolCall {
            id: None,
            name: "f".to_string(),
            arguments: "{}".to_string(),
        }]);
        assert_eq!(tc.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(tc.delta, "");
        assert_eq!(
            serde_json::to_string(&tc).unwrap(),
            r#"{"delta":"","finish_reason":"tool_calls","tool_calls":[{"name":"f","arguments":"{}"}]}"#
        );

        let def = ChatChunk::default();
        assert_eq!(serde_json::to_string(&def).unwrap(), r#"{"delta":""}"#);
        let back: ChatChunk = serde_json::from_str(r#"{"delta":"x"}"#).unwrap();
        assert_eq!(back.delta, "x");
        assert_eq!(back.finish_reason, None);
        assert!(back.tool_calls.is_empty());
    }

    #[test]
    fn model_info_owned_by_optional_edge_values() {
        let bare = ModelInfo {
            id: "m1".to_string(),
            owned_by: None,
        };
        assert_eq!(serde_json::to_string(&bare).unwrap(), r#"{"id":"m1"}"#);
        let owned = ModelInfo {
            id: "m1".to_string(),
            owned_by: Some("org".to_string()),
        };
        assert_eq!(
            serde_json::to_string(&owned).unwrap(),
            r#"{"id":"m1","owned_by":"org"}"#
        );
        let back: ModelInfo = serde_json::from_str(r#"{"id":"m1"}"#).unwrap();
        assert_eq!(back.id, "m1");
        assert_eq!(back.owned_by, None);
        let empty_id: ModelInfo = serde_json::from_str(r#"{"id":""}"#).unwrap();
        assert_eq!(empty_id.id, "");
        assert!(serde_json::from_str::<ModelInfo>(r#"{"owned_by":"o"}"#).is_err());
    }
}
