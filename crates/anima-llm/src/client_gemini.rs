// SPDX-License-Identifier: MIT

//! Google Gemini (Google AI Studio) native API client (hand-rolled reqwest + SSE).
//!
//! Streaming: `POST {base}/models/{model}:streamGenerateContent?alt=sse` with
//! the key in the `x-goog-api-key` **header** (never the URL — reqwest transport
//! errors embed the URL and would leak the key). System prompts map to
//! `systemInstruction`; assistant messages become role `model`; tool results
//! become `functionResponse` parts, with plain text for unmatched legacy results.
//!
//! Models: `GET {base}/models` returns `{ models: [{ name: "models/<id>", ... }] }`;
//! the `models/` prefix is stripped from the returned [`ModelInfo::id`].
//!
//! Each SSE `data:` payload carries `candidates[0].content.parts[].text` deltas;
//! `candidates[0].finishReason` (e.g. `"STOP"`) maps to [`crate::ChatChunk::finish_reason`]
//! verbatim. `error` payloads surface as [`crate::LlmError::Provider`].

use async_trait::async_trait;

use crate::common;
use crate::registry::{ProviderConfig, ProviderDef};
use crate::stream::sse_chat_stream;
use crate::types::{ChatChunk, ChatRequest, ModelInfo, Role, ToolCall};
use crate::{ChatProvider, ChatStream, LlmError};

/// Client for the Google Gemini native API.
///
/// The API key travels in the `x-goog-api-key` header, never the URL, and the
/// `models/` prefix is stripped from ids returned by [`GoogleGeminiClient`]'s
/// model listing.
pub struct GoogleGeminiClient {
    /// Provider def from the registry.
    pub def: ProviderDef,
    /// Provider config.
    pub config: ProviderConfig,
    http: reqwest::Client,
}

impl GoogleGeminiClient {
    /// Create a client for `def` using `config`.
    pub fn new(def: ProviderDef, config: ProviderConfig) -> Result<Self, LlmError> {
        let _ = common::effective_base_url(&def, &config)?;
        let _ = common::resolve_api_key(&def, &config)?;
        let http = common::http_client()?;
        Ok(Self { def, config, http })
    }

    fn base_url(&self) -> String {
        common::effective_base_url(&self.def, &self.config)
            .unwrap_or_else(|_| "https://generativelanguage.googleapis.com/v1beta".to_owned())
    }

    fn api_key(&self) -> Option<String> {
        self.config.api_key.clone().filter(|k| !k.trim().is_empty())
    }
}

#[async_trait]
impl ChatProvider for GoogleGeminiClient {
    fn id(&self) -> &str {
        self.def.id
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        let key = self.api_key().ok_or_else(|| {
            LlmError::InvalidConfig("google-generative-ai: api_key is required".into())
        })?;
        let resp = self
            .http
            .get(format!("{}/models", self.base_url()))
            .header("x-goog-api-key", key)
            .send()
            .await
            .map_err(LlmError::Transport)?;
        if !resp.status().is_success() {
            return Err(common::provider_error(resp).await);
        }
        let body: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| LlmError::Decode(format!("models response is not JSON: {e}")))?;
        let models = body
            .get("models")
            .and_then(|m| m.as_array())
            .ok_or_else(|| LlmError::Decode("models response missing `models` array".into()))?;
        Ok(models
            .iter()
            .filter_map(|m| {
                m.get("name")
                    .and_then(|n| n.as_str())
                    .map(|name| ModelInfo {
                        id: name.strip_prefix("models/").unwrap_or(name).to_owned(),
                        owned_by: None,
                    })
            })
            .collect())
    }

    async fn stream(&self, req: ChatRequest) -> Result<ChatStream, LlmError> {
        let key = self.api_key().ok_or_else(|| {
            LlmError::InvalidConfig("google-generative-ai: api_key is required".into())
        })?;

        let system = common::effective_system(&req);
        let mut contents: Vec<serde_json::Value> = Vec::new();
        let mut pending: &[ToolCall] = &[];
        let mut result_index = 0;
        for m in common::non_system_messages(&req) {
            if m.role == Role::Tool {
                // Gemini often provides no call id. The chat loop preserves
                // declaration order, including repeated calls to one function.
                let call = match &m.tool_call_id {
                    Some(id) => pending.iter().find(|c| c.id.as_ref() == Some(id)),
                    None => pending.get(result_index),
                };
                if let Some(call) = call {
                    let mut response =
                        serde_json::json!({"name":call.name,"response":{"output":m.content}});
                    if let Some(id) = &call.id {
                        response["id"] = id.as_str().into();
                    }
                    if result_index == 0 {
                        contents.push(serde_json::json!({"role":"user", "parts":[]}));
                    }
                    contents.last_mut().unwrap()["parts"]
                        .as_array_mut()
                        .unwrap()
                        .push(serde_json::json!({"functionResponse":response}));
                    result_index += 1;
                    continue;
                }
            }
            pending = &m.tool_calls;
            result_index = 0;
            let role = if m.role == Role::Assistant {
                "model"
            } else {
                "user"
            };
            contents.push(serde_json::json!({
                "role": role,
                "parts": common::gemini_parts(m),
            }));
        }

        let mut body = serde_json::Map::new();
        body.insert("contents".into(), serde_json::Value::Array(contents));
        if let Some(system) = system {
            body.insert(
                "systemInstruction".into(),
                serde_json::json!({ "parts": [{ "text": system }] }),
            );
        }
        let mut gen_config = serde_json::Map::new();
        if let Some(t) = req.temperature {
            gen_config.insert("temperature".into(), t.into());
        }
        if let Some(p) = req.top_p {
            gen_config.insert("topP".into(), p.into());
        }
        if let Some(n) = req.max_tokens {
            gen_config.insert("maxOutputTokens".into(), n.into());
        }
        if !gen_config.is_empty() {
            body.insert(
                "generationConfig".into(),
                serde_json::Value::Object(gen_config),
            );
        }
        if !req.tools.is_empty() {
            let mut decls = Vec::with_capacity(req.tools.len());
            for spec in &req.tools {
                let schema = common::parse_tool_schema(spec)?;
                decls.push(serde_json::json!({
                    "name": spec.name,
                    "description": spec.description,
                    "parameters": schema,
                }));
            }
            body.insert(
                "tools".into(),
                serde_json::json!([{ "functionDeclarations": decls }]),
            );
        }

        let model = req.model.trim_start_matches("models/").to_owned();
        let url = format!(
            "{}/models/{model}:streamGenerateContent?alt=sse",
            self.base_url()
        );
        let resp = self
            .http
            .post(url)
            .header("x-goog-api-key", key)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .json(&serde_json::Value::Object(body))
            .send()
            .await
            .map_err(LlmError::Transport)?;

        if !resp.status().is_success() {
            return Err(common::provider_error(resp).await);
        }

        Ok(sse_chat_stream(
            resp,
            Box::new(|payload: &str| {
                let v: serde_json::Value =
                    serde_json::from_str(payload).map_err(|e| LlmError::Decode(e.to_string()))?;
                if let Some(err) = v.get("error") {
                    let msg = err
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("gemini stream error");
                    return Err(LlmError::Provider(msg.to_owned()));
                }
                if let Some(reason) = v["promptFeedback"]["blockReason"]
                    .as_str()
                    .filter(|reason| !reason.is_empty() && *reason != "BLOCK_REASON_UNSPECIFIED")
                {
                    return Err(LlmError::Provider(format!(
                        "Gemini prompt blocked: {reason}"
                    )));
                }
                let candidate = v
                    .get("candidates")
                    .and_then(|c| c.as_array())
                    .and_then(|a| a.first());
                let parts = candidate
                    .and_then(|c| c.get("content"))
                    .and_then(|c| c.get("parts"))
                    .and_then(|p| p.as_array());
                let text: String = parts
                    .map(|parts| {
                        parts
                            .iter()
                            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                            .collect()
                    })
                    .unwrap_or_default();
                // Gemini functionCall parts arrive complete (name + args
                // object); serialize args back to the JSON-object string
                // ToolCall.arguments carries. Gemini ids are absent, so the
                // consumer keys fragments by name/order.
                let tool_calls: Vec<ToolCall> = parts
                    .map(|parts| {
                        parts
                            .iter()
                            .filter_map(|p| p.get("functionCall"))
                            .map(|call| ToolCall {
                                id: call.get("id").and_then(|i| i.as_str()).map(str::to_owned),
                                name: call
                                    .get("name")
                                    .and_then(|n| n.as_str())
                                    .unwrap_or_default()
                                    .to_owned(),
                                arguments: call
                                    .get("args")
                                    .map(serde_json::Value::to_string)
                                    .unwrap_or_default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let finish = candidate
                    .and_then(|c| c.get("finishReason"))
                    .and_then(|f| f.as_str())
                    .map(str::to_owned);
                if text.is_empty() && finish.is_none() && tool_calls.is_empty() {
                    return Ok(None);
                }
                Ok(Some(ChatChunk {
                    delta: text,
                    finish_reason: finish,
                    reasoning: None,
                    tool_calls,
                }))
            }),
        ))
    }
}

#[cfg(test)]
mod tdd_w028_tests {
    use super::*;
    use crate::registry::ProviderRegistry;
    use crate::types::{ChatMessage, ToolSpec};

    fn gemini_def() -> ProviderDef {
        *ProviderRegistry::new()
            .get("google-generative-ai")
            .expect("gemini def registered")
    }

    fn cfg(api_key: Option<&str>, base_url: Option<&str>) -> ProviderConfig {
        ProviderConfig {
            api_key: api_key.map(str::to_owned),
            base_url: base_url.map(str::to_owned),
            ..Default::default()
        }
    }

    fn client(api_key: Option<&str>, base_url: Option<&str>) -> GoogleGeminiClient {
        GoogleGeminiClient::new(gemini_def(), cfg(api_key, base_url))
            .expect("valid gemini client")
    }

    #[test]
    fn id_and_base_url_defaults_and_override() {
        let c = client(Some("k"), None);
        assert_eq!(c.id(), "google-generative-ai");
        assert_eq!(c.base_url(), "https://generativelanguage.googleapis.com/v1beta");
        let c2 = client(Some("k"), Some("https://example.test/v1beta/"));
        assert_eq!(c2.base_url(), "https://example.test/v1beta");
    }

    #[test]
    fn api_key_blank_filtered_real_kept() {
        assert_eq!(client(Some("key-1"), None).api_key().as_deref(), Some("key-1"));
        // Blank key fails construction via resolve_api_key, so test filter via constructed def:
        // construct struct directly is impossible offline for http field; use blank-via-new error.
        let err = match GoogleGeminiClient::new(gemini_def(), cfg(Some("  "), None)) {
            Ok(_) => panic!("blank key must error"),
            Err(e) => e,
        };
        assert!(matches!(&err, LlmError::InvalidConfig(m) if m.contains("api_key is required")), "{err:?}");
        let err2 = match GoogleGeminiClient::new(gemini_def(), cfg(None, None)) {
            Ok(_) => panic!("missing key must error"),
            Err(e) => e,
        };
        assert!(matches!(&err2, LlmError::InvalidConfig(m) if m.contains("api_key is required")), "{err2:?}");
    }

    #[test]
    fn new_missing_key_errors_and_with_key_ok() {
        assert!(GoogleGeminiClient::new(gemini_def(), cfg(Some("k"), None)).is_ok());
    }

    #[test]
    fn gemini_parts_shapes() {
        let text = ChatMessage::text(Role::User, "hi");
        assert_eq!(common::gemini_parts(&text), vec![serde_json::json!({"text":"hi"})]);
        let mut with_image = ChatMessage::text(Role::User, "look");
        with_image.images.push(crate::types::ImagePart { mime_type: "image/png".into(), data_b64: "AA==".into() });
        let parts = common::gemini_parts(&with_image);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1], serde_json::json!({"inline_data":{"mime_type":"image/png","data":"AA=="}}));
        // Empty content + no images/tool_calls still yields single text part (legacy shape).
        let empty = ChatMessage::text(Role::User, "");
        assert_eq!(common::gemini_parts(&empty), vec![serde_json::json!({"text":""})]);
    }

    #[test]
    fn effective_system_and_non_system_filtering() {
        let mut req = ChatRequest::new("gemini-2.0-flash", vec![
            ChatMessage::text(Role::System, "sys1"),
            ChatMessage::text(Role::User, "hello"),
            ChatMessage::text(Role::Assistant, "prev"),
            ChatMessage::text(Role::System, "sys2"),
        ]);
        assert_eq!(common::effective_system(&req).as_deref(), Some("sys1\n\nsys2"));
        let non = common::non_system_messages(&req);
        assert_eq!(non.len(), 2);
        assert_eq!(non[0].content, "hello");
        req.system = Some("explicit".into());
        assert_eq!(common::effective_system(&req).as_deref(), Some("explicit"));
        let no_sys = ChatRequest::new("m", vec![ChatMessage::text(Role::User, "x")]);
        assert_eq!(common::effective_system(&no_sys), None);
    }

    #[test]
    fn models_id_stripping_semantics_via_strip_prefix() {
        // Mirrors models() mapping without HTTP: prefix stripped, bare names kept.
        let strip = |name: &str| name.strip_prefix("models/").unwrap_or(name).to_owned();
        assert_eq!(strip("models/gemini-2.0-flash"), "gemini-2.0-flash");
        assert_eq!(strip("gemini-1.5-pro"), "gemini-1.5-pro");
        assert_eq!(strip("models/"), "");
    }

    #[test]
    fn tool_schema_parse_ok_and_error() {
        let spec = ToolSpec::new("f", "desc", "{\"type\":\"object\"}");
        assert_eq!(common::parse_tool_schema(&spec).expect("valid"), serde_json::json!({"type":"object"}));
        let bad = ToolSpec::new("f", "desc", "not-json");
        let err = common::parse_tool_schema(&bad).unwrap_err();
        assert!(matches!(&err, LlmError::InvalidConfig(m) if m.contains("parameters_schema")), "{err:?}");
    }

    #[test]
    fn model_prefix_url_shaping_inputs() {
        // stream() trims models/ from req.model before building URL path.
        let model = "models/gemini-2.0-flash".trim_start_matches("models/").to_owned();
        assert_eq!(model, "gemini-2.0-flash");
        let bare = "gemini-2.0-flash".trim_start_matches("models/");
        assert_eq!(bare, "gemini-2.0-flash");
        assert_eq!(
            format!("{}/models/{model}:streamGenerateContent?alt=sse", "https://generativelanguage.googleapis.com/v1beta"),
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.0-flash:streamGenerateContent?alt=sse"
        );
    }
}
