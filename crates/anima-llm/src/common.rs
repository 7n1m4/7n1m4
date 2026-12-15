// SPDX-License-Identifier: MIT

//! Internal helpers shared by the client implementations.

use crate::registry::{ProviderConfig, ProviderDef};
use crate::types::{ChatMessage, ChatRequest, Role, ToolSpec};
use crate::LlmError;

/// Resolve the effective base URL: config override, then the registry default.
/// Returns an error if neither is set (e.g. the `openai-compatible` entry).
pub(crate) fn effective_base_url(
    def: &ProviderDef,
    config: &ProviderConfig,
) -> Result<String, LlmError> {
    if let Some(url) = config
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .or(def.base_url)
    {
        return Ok(url.trim_end_matches('/').to_owned());
    }
    if def.id == "cloudflare-workers-ai" {
        let account = config
            .extra_str("account_id")
            .map(str::trim)
            .filter(|id| {
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            })
            .ok_or_else(|| {
                LlmError::InvalidConfig(
                    "cloudflare-workers-ai: invalid or missing account_id".into(),
                )
            })?;
        return Ok(format!(
            "https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1"
        ));
    }
    Err(LlmError::InvalidConfig(format!(
        "{}: base_url is required",
        def.id
    )))
}

/// API key for providers whose credential schema requires one.
///
/// `Ok(None)` when the provider is keyless (Ollama, LM Studio, Pollinations).
pub(crate) fn resolve_api_key(
    def: &ProviderDef,
    config: &ProviderConfig,
) -> Result<Option<String>, LlmError> {
    let key = config.api_key.clone().filter(|k| !k.trim().is_empty());
    if key.is_none() && def.credential.requires_api_key() {
        return Err(LlmError::InvalidConfig(format!(
            "{}: api_key is required",
            def.id
        )));
    }
    Ok(key)
}

/// Build the HTTP client. No total timeout (streams are unbounded); a connect
/// timeout catches dead endpoints early.
pub(crate) fn http_client() -> Result<reqwest::Client, LlmError> {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(LlmError::Transport)
}

/// Parse a tool's serialized JSON Schema at the HTTP boundary.
pub(crate) fn parse_tool_schema(spec: &ToolSpec) -> Result<serde_json::Value, LlmError> {
    serde_json::from_str(&spec.parameters_schema).map_err(|e| {
        LlmError::InvalidConfig(format!(
            "tool `{}`: parameters_schema is not valid JSON: {e}",
            spec.name
        ))
    })
}

/// Extract the effective system prompt: explicit `req.system` wins, otherwise
/// any leading (or interleaved) system messages are joined.
pub(crate) fn effective_system(req: &ChatRequest) -> Option<String> {
    if let Some(s) = &req.system {
        if !s.trim().is_empty() {
            return Some(s.clone());
        }
    }
    let joined: Vec<&str> = req
        .messages
        .iter()
        .filter(|m| m.role == Role::System)
        .map(|m| m.content.as_str())
        .collect();
    if joined.is_empty() {
        None
    } else {
        Some(joined.join("\n\n"))
    }
}

/// Messages with system entries removed (for APIs with a dedicated system field).
pub(crate) fn non_system_messages(req: &ChatRequest) -> Vec<&ChatMessage> {
    req.messages
        .iter()
        .filter(|m| m.role != Role::System)
        .collect()
}

/// Serialize messages for OpenAI-wire payloads, prepending the effective system
/// prompt as a leading system message when present.
///
/// Text-only messages keep the legacy plain-string `content` shape
/// byte-identically; a message carrying image parts switches to the
/// content-parts array (`text` + `image_url` data URLs).
pub(crate) fn openai_messages(
    system: Option<String>,
    messages: Vec<ChatMessage>,
) -> Vec<serde_json::Value> {
    let mut out = Vec::with_capacity(messages.len() + usize::from(system.is_some()));
    if let Some(system) =
        system.filter(|s| !s.trim().is_empty() && !messages.iter().any(|m| m.role == Role::System))
    {
        let mut message = serde_json::json!({"role": "system"});
        message["content"] = system.into();
        out.push(message);
    }
    for m in messages {
        let mut obj = serde_json::Map::new();
        obj.insert("role".into(), m.role.as_openai_str().into());
        if m.has_images() {
            let mut parts = Vec::with_capacity(m.images.len() + 1);
            if !m.content.is_empty() {
                let mut text = serde_json::json!({"type":"text"});
                text["text"] = m.content.into();
                parts.push(text);
            }
            for image in &m.images {
                parts.push(serde_json::json!({
                    "type": "image_url",
                    "image_url": { "url": format!("data:{};base64,{}", image.mime_type, image.data_b64) },
                }));
            }
            obj.insert("content".into(), serde_json::Value::Array(parts));
        } else {
            obj.insert("content".into(), m.content.into());
        }
        if let Some(id) = m.tool_call_id {
            obj.insert("tool_call_id".into(), id.into());
        }
        if !m.tool_calls.is_empty() {
            let calls = m
                .tool_calls
                .into_iter()
                .map(|call| {
                    let mut wire = serde_json::json!({"type":"function", "function":{}});
                    if let Some(id) = call.id {
                        wire["id"] = id.into();
                    }
                    wire["function"]["name"] = call.name.into();
                    wire["function"]["arguments"] = call.arguments.into();
                    wire
                })
                .collect();
            obj.insert("tool_calls".into(), serde_json::Value::Array(calls));
        }
        out.push(serde_json::Value::Object(obj));
    }
    out
}

/// Native object-valued tool inputs. Preserve malformed model output for
/// the next round alongside the tool executor's validation error.
pub(crate) fn tool_input(arguments: &str) -> serde_json::Value {
    if arguments.trim().is_empty() {
        return serde_json::json!({});
    }
    serde_json::from_str::<serde_json::Value>(arguments)
        .ok()
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({"raw_arguments":arguments}))
}

/// Anthropic-wire content blocks for one message.
///
/// Text-only messages keep the legacy plain-string shape byte-identically;
/// image parts become `image` blocks with base64 source data.
pub(crate) fn anthropic_content(m: &ChatMessage) -> serde_json::Value {
    if !m.has_images() && m.tool_calls.is_empty() {
        return m.content.clone().into();
    }
    let mut blocks = Vec::with_capacity(m.images.len() + 1);
    if !m.content.is_empty() {
        blocks.push(serde_json::json!({ "type": "text", "text": m.content }));
    }
    for image in &m.images {
        blocks.push(serde_json::json!({
            "type": "image",
            "source": { "type": "base64", "media_type": image.mime_type, "data": image.data_b64 },
        }));
    }
    for call in &m.tool_calls {
        blocks.push(serde_json::json!({
            "type": "tool_use", "id": call.id, "name": call.name,
            "input": tool_input(&call.arguments),
        }));
    }
    serde_json::Value::Array(blocks)
}

/// Gemini-wire `parts` array for one message.
///
/// Text-only messages keep the legacy single-text-part shape; image parts
/// become `inline_data` parts after the text part.
pub(crate) fn gemini_parts(m: &ChatMessage) -> Vec<serde_json::Value> {
    if !m.has_images() && m.tool_calls.is_empty() {
        return vec![serde_json::json!({ "text": m.content })];
    }
    let mut parts = Vec::with_capacity(m.images.len() + 1);
    if !m.content.is_empty() {
        parts.push(serde_json::json!({ "text": m.content }));
    }
    for image in &m.images {
        parts.push(serde_json::json!({
            "inline_data": { "mime_type": image.mime_type, "data": image.data_b64 },
        }));
    }
    for call in &m.tool_calls {
        let mut function = serde_json::json!({"name":call.name,"args":tool_input(&call.arguments)});
        if let Some(id) = &call.id {
            function["id"] = id.as_str().into();
        }
        parts.push(serde_json::json!({"functionCall":function}));
    }
    parts
}

/// Hosted OpenRouter web-search tool name.
///
/// A `ToolSpec` with this name serializes to the hosted shape
/// `{type: "openrouter:web_search"}` (mirrors TS `tool-result-images.ts:86-88`)
/// instead of a function tool: OpenRouter executes the search server-side and
/// never returns a client tool call for it.
pub(crate) const OPENROUTER_WEB_SEARCH_TOOL: &str = "openrouter:web_search";

/// OpenAI-wire `tools` array.
pub(crate) fn openai_tools(req: &ChatRequest) -> Result<Option<serde_json::Value>, LlmError> {
    if req.tools.is_empty() {
        return Ok(None);
    }
    let mut tools = Vec::with_capacity(req.tools.len());
    for spec in &req.tools {
        // Hosted OpenRouter tool: emit the hosted shape, never a function
        // wrapper (OpenRouter executes the search provider-side).
        if spec.name == OPENROUTER_WEB_SEARCH_TOOL {
            tools.push(serde_json::json!({ "type": OPENROUTER_WEB_SEARCH_TOOL }));
            continue;
        }
        let schema = parse_tool_schema(spec)?;
        tools.push(serde_json::json!({
            "type": "function",
            "function": {
                "name": spec.name,
                "description": spec.description,
                "parameters": schema,
            }
        }));
    }
    Ok(Some(serde_json::Value::Array(tools)))
}

/// Read the error body of a non-success response and shape it into [`LlmError::Provider`].
pub(crate) async fn provider_error(resp: reqwest::Response) -> LlmError {
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    // Never leak a full key; providers echo the request sparingly, but truncate defensively.
    let truncated: String = text.chars().take(512).collect();
    LlmError::Provider(format!("HTTP {status}: {truncated}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloudflare_required_fields_resolve_account_endpoint() {
        let config: ProviderConfig = serde_json::from_value(serde_json::json!({
            "account_id":"acct-01", "api_key":"test", "model":"model"
        }))
        .unwrap();
        let mut config: ProviderConfig =
            serde_json::from_value(serde_json::to_value(config).unwrap()).unwrap();
        let def = crate::ProviderRegistry::new()
            .get("cloudflare-workers-ai")
            .unwrap();
        assert_eq!(
            effective_base_url(def, &config).unwrap(),
            "https://api.cloudflare.com/client/v4/accounts/acct-01/ai/v1"
        );
        config.base_url = Some("https://example.org/v1/".into());
        assert_eq!(
            effective_base_url(def, &config).unwrap(),
            "https://example.org/v1"
        );
    }

    #[test]
    fn openai_text_moves_into_plain_wire_content() {
        let message = ChatMessage::text(Role::User, "hello");
        let original = message.content.as_ptr();
        let wire = openai_messages(None, vec![message]);
        assert_eq!(
            wire[0],
            serde_json::json!({"role":"user","content":"hello"})
        );
        assert_eq!(wire[0]["content"].as_str().unwrap().as_ptr(), original);
    }

    #[test]
    fn mixed_parts_keep_order() {
        let image_message = ChatMessage::with_images(
            Role::User,
            "",
            vec![crate::types::ImagePart {
                mime_type: "image/png".into(),
                data_b64: "aGVsbG8=".into(),
            }],
        );
        let wire = openai_messages(
            None,
            vec![
                ChatMessage::text(Role::User, "A"),
                image_message,
                ChatMessage::text(Role::User, "B"),
            ],
        );
        assert_eq!(wire[0]["content"], "A");
        assert_eq!(
            wire[1]["content"],
            serde_json::json!([
                {"type":"image_url","image_url":{"url":"data:image/png;base64,aGVsbG8="}},
            ])
        );
        assert_eq!(
            wire[1]["content"][0]["image_url"]["url"],
            "data:image/png;base64,aGVsbG8="
        );
        assert_eq!(wire[2]["content"], "B");
    }

    fn request_with(tools: Vec<ToolSpec>) -> ChatRequest {
        ChatRequest {
            model: "m".to_string(),
            messages: Vec::new(),
            system: None,
            temperature: None,
            top_p: None,
            max_tokens: None,
            tools,
        }
    }

    #[test]
    fn hosted_openrouter_tool_emits_hosted_shape() {
        let req = request_with(vec![ToolSpec::new(
            OPENROUTER_WEB_SEARCH_TOOL,
            "search",
            r#"{"type":"object","properties":{"query":{"type":"string"}}}"#,
        )]);
        let tools = openai_tools(&req).unwrap().unwrap();
        assert_eq!(
            tools,
            serde_json::json!([{ "type": "openrouter:web_search" }])
        );
    }

    #[test]
    fn function_tools_keep_function_shape() {
        let req = request_with(vec![ToolSpec::new(
            "srv::echo",
            "echo",
            r#"{"type":"object","properties":{"text":{"type":"string"}}}"#,
        )]);
        let tools = openai_tools(&req).unwrap().unwrap();
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["function"]["name"], "srv::echo");
    }

    #[test]
    fn hosted_and_function_tools_coexist_in_order() {
        let req = request_with(vec![
            ToolSpec::new(
                OPENROUTER_WEB_SEARCH_TOOL,
                "search",
                r#"{"type":"object","properties":{"query":{"type":"string"}}}"#,
            ),
            ToolSpec::new(
                "srv::echo",
                "echo",
                r#"{"type":"object","properties":{"text":{"type":"string"}}}"#,
            ),
        ]);
        let tools = openai_tools(&req).unwrap().unwrap();
        assert_eq!(
            tools[0],
            serde_json::json!({ "type": "openrouter:web_search" })
        );
        assert_eq!(tools[1]["type"], "function");
    }
}
