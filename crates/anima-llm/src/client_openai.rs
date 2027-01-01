// SPDX-License-Identifier: MIT

//! OpenAI-compatible client (hand-rolled reqwest + SSE).
//!
//! Covers `POST {base}/chat/completions` with `stream: true` and
//! `GET {base}/models`. `data: [DONE]` terminates the stream. Both
//! `delta.content` and `delta.reasoning_content` (DeepSeek-style) are surfaced.

use async_trait::async_trait;

use crate::common;
use crate::registry::{ProviderConfig, ProviderDef};
use crate::stream::sse_chat_stream;
use crate::types::{ChatChunk, ChatRequest, ModelInfo, ToolCall};
use crate::{ChatProvider, ChatStream, LlmError};

/// Client for OpenAI-compatible HTTP APIs.
///
/// One implementation serves every `OpenAiCompatible` / `LocalServer` registry
/// row (OpenAI, Groq, Ollama, LM Studio, Pollinations, …): those are config
/// rows, not new code. Construct it through [`crate::build_client`] so the
/// registry's credential schema is honoured.
pub struct OpenAiCompatibleClient {
    /// Provider def from the registry.
    pub def: ProviderDef,
    /// Provider config.
    pub config: ProviderConfig,
    http: reqwest::Client,
}

impl OpenAiCompatibleClient {
    /// Create a client for `def` using `config`.
    pub fn new(def: ProviderDef, config: ProviderConfig) -> Result<Self, LlmError> {
        // Validate eagerly: base_url and (if required) api_key.
        let _ = common::effective_base_url(&def, &config)?;
        let _ = common::resolve_api_key(&def, &config)?;
        let http = common::http_client()?;
        Ok(Self { def, config, http })
    }

    fn base_url(&self) -> Result<String, LlmError> {
        common::effective_base_url(&self.def, &self.config)
    }

    fn api_key(&self) -> Option<String> {
        self.config.api_key.clone().filter(|k| !k.trim().is_empty())
    }
}

#[async_trait]
impl ChatProvider for OpenAiCompatibleClient {
    fn id(&self) -> &str {
        self.def.id
    }

    async fn models(&self) -> Result<Vec<ModelInfo>, LlmError> {
        let mut req = self.http.get(format!("{}/models", self.base_url()?));
        if let Some(key) = self.api_key() {
            req = req.bearer_auth(key);
        }
        let resp = req.send().await.map_err(LlmError::Transport)?;
        if !resp.status().is_success() {
            return Err(common::provider_error(resp).await);
        }
        let body: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| LlmError::Decode(format!("models response is not JSON: {e}")))?;
        let data = body
            .get("data")
            .and_then(|d| d.as_array())
            .ok_or_else(|| LlmError::Decode("models response missing `data` array".into()))?;
        Ok(data
            .iter()
            .filter_map(|m| {
                m.get("id").and_then(|id| id.as_str()).map(|id| ModelInfo {
                    id: id.to_owned(),
                    owned_by: m
                        .get("owned_by")
                        .and_then(|o| o.as_str())
                        .map(str::to_owned),
                })
            })
            .collect())
    }

    async fn stream(&self, req: ChatRequest) -> Result<ChatStream, LlmError> {
        let base = self.base_url()?;
        let mut body = serde_json::Map::new();
        let tools = common::openai_tools(&req)?;
        body.insert("model".into(), req.model.into());
        body.insert(
            "messages".into(),
            serde_json::Value::Array(common::openai_messages(req.system, req.messages)),
        );
        body.insert("stream".into(), true.into());
        if let Some(t) = req.temperature {
            body.insert("temperature".into(), t.into());
        }
        if let Some(n) = req.max_tokens {
            body.insert("max_tokens".into(), n.into());
        }
        if let Some(p) = req.top_p {
            body.insert("top_p".into(), p.into());
        }
        if let Some(tools) = tools {
            body.insert("tools".into(), tools);
        }

        let mut http_req = self.http.post(format!("{base}/chat/completions"));
        if let Some(key) = self.api_key() {
            http_req = http_req.bearer_auth(key);
        }
        let resp = http_req
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .json(&serde_json::Value::Object(body))
            .send()
            .await
            .map_err(LlmError::Transport)?;

        if !resp.status().is_success() {
            return Err(common::provider_error(resp).await);
        }

        // OpenAI omits the id after the first fragment. Indexes may be
        // interleaved across parallel invocations in the same completion.
        let mut ids = std::collections::HashMap::<u64, String>::new();
        Ok(sse_chat_stream(
            resp,
            Box::new(move |payload: &str| {
                let v: serde_json::Value =
                    serde_json::from_str(payload).map_err(|e| LlmError::Decode(e.to_string()))?;
                if let Some(err) = v.get("error") {
                    let msg = err
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("provider error");
                    return Err(LlmError::Provider(msg.to_owned()));
                }
                let Some(choice) = v
                    .get("choices")
                    .and_then(|c| c.as_array())
                    .and_then(|a| a.first())
                else {
                    return Ok(None);
                };
                let finish = choice
                    .get("finish_reason")
                    .and_then(|f| f.as_str())
                    .map(str::to_owned);
                let delta = choice.get("delta");
                let content = delta
                    .and_then(|d| d.get("content"))
                    .and_then(|c| c.as_str())
                    .unwrap_or("");
                let reasoning = delta
                    .and_then(|d| d.get("reasoning_content"))
                    .and_then(|c| c.as_str())
                    .map(str::to_owned);
                // OpenAI tool-call fragments: index-stable call id/name with
                // incremental `function.arguments` text. Kept verbatim on the
                // chunk; the consumer concatenates fragments per id.
                let tool_calls: Vec<ToolCall> = delta
                    .and_then(|d| d.get("tool_calls"))
                    .and_then(|t| t.as_array())
                    .map(|calls| {
                        calls
                            .iter()
                            .enumerate()
                            .map(|(position, c)| {
                                let function = c.get("function");
                                let index = c["index"].as_u64().unwrap_or(position as u64);
                                if let Some(id) = c["id"].as_str().filter(|id| !id.is_empty()) {
                                    ids.insert(index, id.to_owned());
                                }
                                ToolCall {
                                    id: ids.get(&index).cloned(),
                                    name: function
                                        .and_then(|f| f.get("name"))
                                        .and_then(|n| n.as_str())
                                        .unwrap_or_default()
                                        .to_owned(),
                                    arguments: function
                                        .and_then(|f| f.get("arguments"))
                                        .and_then(|a| a.as_str())
                                        .unwrap_or_default()
                                        .to_owned(),
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if content.is_empty()
                    && reasoning.is_none()
                    && finish.is_none()
                    && tool_calls.is_empty()
                {
                    return Ok(None);
                }
                Ok(Some(ChatChunk {
                    delta: content.to_owned(),
                    finish_reason: finish,
                    reasoning,
                    tool_calls,
                }))
            }),
        ))
    }
}

#[cfg(test)]
mod tdd_w029_tests {
    use super::*;
    use crate::types::{ChatMessage, Role, ToolCall, ToolSpec};

    fn def(id: &str) -> ProviderDef {
        crate::registry::PROVIDER_DEFS
            .iter()
            .find(|d| d.id == id)
            .copied()
            .unwrap_or_else(|| panic!("registry def {id}"))
    }

    fn config(api_key: Option<&str>, base_url: Option<&str>) -> ProviderConfig {
        ProviderConfig {
            api_key: api_key.map(str::to_owned),
            base_url: base_url.map(str::to_owned),
            model: None,
            extra_json: serde_json::Map::new(),
        }
    }

    #[test]
    fn new_strips_trailing_slashes_and_id_matches_def() {
        let client = OpenAiCompatibleClient::new(
            def("openai"),
            config(Some("sk-test"), Some("https://example.test/v1///")),
        )
        .expect("valid config");
        assert_eq!(client.id(), "openai");
        assert_eq!(client.base_url().unwrap(), "https://example.test/v1");
        assert_eq!(client.api_key().as_deref(), Some("sk-test"));
    }

    #[tokio::test]
    async fn new_uses_registry_default_base_url_when_unset() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let lm = def("lm-studio");
        assert_eq!(lm.base_url, Some("http://localhost:1234/v1"));
        let client =
            OpenAiCompatibleClient::new(lm, config(None, None)).expect("keyless local provider");
        assert_eq!(client.base_url().unwrap(), "http://localhost:1234/v1");
        assert_eq!(client.api_key(), None);

        // The keyless row reaches its server without credentials: the models
        // request is a plain GET on that base URL with no Authorization header.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind models fixture");
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let keyless = OpenAiCompatibleClient::new(lm, config(None, Some(&base_url)))
            .expect("keyless local override");
        assert_eq!(keyless.api_key(), None);
        let capture = async move {
            let (mut socket, _) = listener.accept().await.expect("accept models GET");
            let mut wire = Vec::new();
            let mut buffer = [0_u8; 1024];
            loop {
                let count = socket
                    .read(&mut buffer)
                    .await
                    .expect("read request headers");
                assert_ne!(count, 0, "request ended before headers");
                wire.extend_from_slice(&buffer[..count]);
                assert!(wire.len() <= 16 * 1024, "request exceeds fixture bound");
                if wire.windows(4).any(|part| part == b"\r\n\r\n") {
                    break;
                }
            }
            let body = "{\"data\":[{\"id\":\"qwen\",\"owned_by\":\"lm-studio\"}]}";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write models JSON");
            socket.shutdown().await.expect("close fixture response");
            String::from_utf8(wire).expect("utf8 request headers")
        };
        let fetch = async { keyless.models().await.expect("models discovery") };
        let (wire, models) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(capture, fetch)
        })
        .await
        .expect("models request finishes within fixture deadline");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "qwen");
        let mut lines = wire.split("\r\n");
        assert_eq!(lines.next(), Some("GET /v1/models HTTP/1.1"), "{wire}");
        assert!(
            !lines.any(|line| line
                .split_once(':')
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case("authorization"))),
            "keyless provider sent credentials: {wire}"
        );
    }

    #[test]
    fn new_rejects_missing_base_url() {
        let err = match OpenAiCompatibleClient::new(def("openai-compatible"), config(None, None)) {
            Ok(_) => panic!("missing base_url must fail"),
            Err(e) => e,
        };
        match err {
            LlmError::InvalidConfig(msg) => {
                assert_eq!(msg, "openai-compatible: base_url is required")
            }
            other => panic!("expected InvalidConfig, got {other:?}"),
        }
        // The factory entry point propagates the same validation with a key
        // supplied and no registry default endpoint.
        let err = match crate::build_client(
            &crate::ProviderRegistry::new()
                .get("openai-compatible")
                .unwrap(),
            config(Some("sk-test"), None),
        ) {
            Ok(_) => panic!("build_client must fail without a base_url"),
            Err(e) => e,
        };
        assert!(
            matches!(&err, LlmError::InvalidConfig(m) if m == "openai-compatible: base_url is required"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn clearing_a_required_endpoint_does_not_redirect_requests_to_a_local_server() {
        let mut client = OpenAiCompatibleClient::new(
            def("openai-compatible"),
            config(Some("sk-test"), Some("https://example.test/v1")),
        )
        .unwrap();
        client.config.base_url = None;
        assert!(matches!(
            client.models().await,
            Err(LlmError::InvalidConfig(_))
        ));
        let req = ChatRequest::new("model", vec![ChatMessage::text(Role::User, "hi")]);
        assert!(matches!(
            client.stream(req).await,
            Err(LlmError::InvalidConfig(_))
        ));
    }

    #[test]
    fn new_rejects_blank_api_key_when_required() {
        for key in [None, Some(""), Some("   ")] {
            let err = match OpenAiCompatibleClient::new(def("openai"), config(key, None)) {
                Ok(_) => panic!("missing api_key must fail"),
                Err(e) => e,
            };
            match err {
                LlmError::InvalidConfig(msg) => assert_eq!(msg, "openai: api_key is required"),
                other => panic!("expected InvalidConfig, got {other:?}"),
            }
        }
        // The factory entry point propagates the same validation.
        for key in [None, Some(""), Some("   ")] {
            let err = match crate::build_client(&def("openai"), config(key, None)) {
                Ok(_) => panic!("build_client must reject a blank api_key"),
                Err(e) => e,
            };
            assert!(
                matches!(&err, LlmError::InvalidConfig(m) if m == "openai: api_key is required"),
                "{err:?}"
            );
        }
        // Blank key is dropped (not sent) for keyless providers.
        let client = OpenAiCompatibleClient::new(def("lm-studio"), config(Some("  "), None))
            .expect("blank key ok when not required");
        assert_eq!(client.api_key(), None);
        let ollama = OpenAiCompatibleClient::new(def("ollama"), config(Some("   "), None))
            .expect("ollama ignores a whitespace key");
        assert_eq!(ollama.api_key(), None);
        // A real key survives resolution untouched for hosted providers.
        let keyed = OpenAiCompatibleClient::new(def("openai"), config(Some("sk-test"), None))
            .expect("sk-test key accepted");
        assert_eq!(keyed.api_key().as_deref(), Some("sk-test"));
    }

    #[tokio::test]
    async fn request_body_helpers_cover_messages_tool_calls_and_stream_flag() {
        use futures_util::StreamExt as _;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind request fixture");
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let client = OpenAiCompatibleClient::new(
            def("openai-compatible"),
            config(Some("sk-test"), Some(&base_url)),
        )
        .expect("local client config");
        let capture = async move {
            let (mut socket, _) = listener.accept().await.expect("accept stream POST");
            let mut wire = Vec::new();
            let mut buffer = [0_u8; 1024];
            let header_end = loop {
                let count = socket
                    .read(&mut buffer)
                    .await
                    .expect("read request headers");
                assert_ne!(count, 0, "request ended before headers");
                wire.extend_from_slice(&buffer[..count]);
                assert!(
                    wire.len() <= 64 * 1024,
                    "request headers exceed fixture bound"
                );
                if let Some(end) = wire.windows(4).position(|part| part == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let headers = std::str::from_utf8(&wire[..header_end]).expect("HTTP headers");
            let mut lines = headers.split("\r\n");
            assert_eq!(lines.next(), Some("POST /v1/chat/completions HTTP/1.1"));
            let content_length = lines
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .expect("JSON request content length")
                .1
                .trim()
                .parse::<usize>()
                .expect("numeric content length");
            assert!(
                content_length <= 64 * 1024,
                "request body exceeds fixture bound"
            );
            while wire.len() < header_end + content_length {
                let count = socket.read(&mut buffer).await.expect("read request body");
                assert_ne!(count, 0, "request ended before body");
                wire.extend_from_slice(&buffer[..count]);
            }
            let body: serde_json::Value =
                serde_json::from_slice(&wire[header_end..header_end + content_length])
                    .expect("captured stream request JSON");
            let sse = "data: [DONE]\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                sse.len()
            );
            socket
                .write_all(response.as_bytes())
                .await
                .expect("write finite SSE");
            socket.shutdown().await.expect("close fixture response");
            body
        };
        let mut req = ChatRequest::new(
            "gpt-test",
            vec![
                ChatMessage::text(Role::User, "hi"),
                ChatMessage {
                    tool_call_id: None,
                    tool_calls: vec![ToolCall {
                        id: Some("call-1".into()),
                        name: "get_weather".into(),
                        arguments: "{\"city\":\"Paris\"}".into(),
                    }],
                    ..ChatMessage::text(Role::Assistant, "")
                },
                ChatMessage {
                    tool_call_id: Some("call-1".into()),
                    ..ChatMessage::text(Role::Tool, "sunny")
                },
            ],
        );
        req.system = Some("be brief".into());
        req.temperature = Some(0.5);
        req.max_tokens = Some(128);
        req.top_p = Some(0.9);
        req.tools = vec![ToolSpec::new(
            "get_weather",
            "weather lookup",
            "{\"type\":\"object\",\"properties\":{\"city\":{\"type\":\"string\"}}}",
        )];
        let send = async {
            let mut stream = client.stream(req).await.expect("open production stream");
            assert!(stream.next().await.is_none(), "finite SSE ends at DONE");
        };
        let (body, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(capture, send)
        })
        .await
        .expect("request capture and SSE finish within fixture deadline");
        assert_eq!(body["model"], "gpt-test");
        assert_eq!(body["stream"], true);
        assert_eq!(body["temperature"], 0.5);
        assert_eq!(body["max_tokens"], 128);
        assert_eq!(body["top_p"], 0.9);
        assert_eq!(
            body["messages"][0],
            serde_json::json!({"role":"system","content":"be brief"})
        );
        assert_eq!(
            body["messages"][1],
            serde_json::json!({"role":"user","content":"hi"})
        );
        assert_eq!(body["messages"][2]["role"], "assistant");
        assert_eq!(body["messages"][2]["tool_calls"][0]["id"], "call-1");
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["function"]["name"],
            "get_weather"
        );
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["function"]["arguments"],
            "{\"city\":\"Paris\"}"
        );
        assert_eq!(
            body["messages"][3],
            serde_json::json!({"role":"tool","content":"sunny","tool_call_id":"call-1"})
        );
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "get_weather");
        assert_eq!(body["tools"][0]["function"]["parameters"]["type"], "object");
        assert_eq!(
            body["tools"][0]["function"]["description"],
            "weather lookup"
        );
        assert_eq!(
            body["tools"][0]["function"]["parameters"]["properties"]["city"]["type"],
            "string"
        );
    }

    #[test]
    fn openai_tools_empty_and_invalid_schema() {
        let req = ChatRequest::new("m", vec![ChatMessage::text(Role::User, "x")]);
        assert_eq!(common::openai_tools(&req).expect("no tools"), None);
        let mut bad = req;
        bad.tools = vec![ToolSpec::new("broken", "d", "not-json")];
        match common::openai_tools(&bad) {
            Err(LlmError::InvalidConfig(msg)) => {
                assert!(
                    msg.contains("broken") && msg.contains("not valid JSON"),
                    "{msg}"
                )
            }
            other => panic!("expected InvalidConfig, got {other:?}"),
        }
    }
}
