// SPDX-License-Identifier: GPL-3.0-or-later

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
    config
        .base_url
        .clone()
        .or_else(|| def.base_url.map(str::to_owned))
        .filter(|u| !u.trim().is_empty())
        .map(|u| u.trim_end_matches('/').to_owned())
        .ok_or_else(|| LlmError::InvalidConfig(format!("{}: base_url is required", def.id)))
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
pub(crate) fn openai_messages(req: &ChatRequest) -> Vec<serde_json::Value> {
    let mut out = Vec::with_capacity(req.messages.len() + 1);
    if let Some(system) = effective_system(req) {
        if !req.messages.iter().any(|m| m.role == Role::System) {
            out.push(serde_json::json!({ "role": "system", "content": system }));
        }
    }
    for m in &req.messages {
        let mut obj = serde_json::Map::new();
        obj.insert("role".into(), m.role.as_openai_str().into());
        if m.has_images() {
            let mut parts = Vec::with_capacity(m.images.len() + 1);
            if !m.content.is_empty() {
                parts.push(serde_json::json!({ "type": "text", "text": m.content }));
            }
            for image in &m.images {
                parts.push(serde_json::json!({
                    "type": "image_url",
                    "image_url": { "url": format!("data:{};base64,{}", image.mime_type, image.data_b64) },
                }));
            }
            obj.insert("content".into(), serde_json::Value::Array(parts));
        } else {
            obj.insert("content".into(), m.content.clone().into());
        }
        if let Some(id) = &m.tool_call_id {
            obj.insert("tool_call_id".into(), id.clone().into());
        }
        out.push(serde_json::Value::Object(obj));
    }
    out
}

/// Anthropic-wire content blocks for one message.
///
/// Text-only messages keep the legacy plain-string shape byte-identically;
/// image parts become `image` blocks with base64 source data.
pub(crate) fn anthropic_content(m: &ChatMessage) -> serde_json::Value {
    if !m.has_images() {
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
    serde_json::Value::Array(blocks)
}

/// Gemini-wire `parts` array for one message.
///
/// Text-only messages keep the legacy single-text-part shape; image parts
/// become `inline_data` parts after the text part.
pub(crate) fn gemini_parts(m: &ChatMessage) -> Vec<serde_json::Value> {
    if !m.has_images() {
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

    fn request_with(tools: Vec<ToolSpec>) -> ChatRequest {
        ChatRequest {
            model: "m".to_string(),
            messages: Vec::new(),
            system: None,
            temperature: None,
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
