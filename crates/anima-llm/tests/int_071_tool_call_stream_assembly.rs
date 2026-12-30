// SPDX-License-Identifier: MIT

//! Deterministic integration tests for the SSE parser + stream accumulator.
//! Exercises incremental text assembly and multi-tool-call argument delta
//! assembly across arbitrary chunk splits.

use std::collections::HashMap;

use anima_llm::{SseFrame, SseItem, SseParser, ToolCall};
use serde_json::json;
use serde_json::Value;

/// Feed `bytes` through `parser` in chunks of `chunk_size`, collecting every
/// item from `feed` plus any flushed by `finish`. `chunk_size` must be > 0.
fn feed_all(parser: &mut SseParser, bytes: &[u8], chunk_size: usize) -> Vec<SseItem> {
    let mut items = Vec::new();
    for chunk in bytes.chunks(chunk_size) {
        items.extend(parser.feed(chunk));
    }
    items.extend(parser.finish());
    items
}

/// Collect the `data:` strings of all non-`[DONE]` frames.
fn frame_data(parser: &mut SseParser, bytes: &[u8], chunk_size: usize) -> Vec<String> {
    feed_all(parser, bytes, chunk_size)
        .into_iter()
        .filter_map(|item| match item {
            SseItem::Frame(frame) => Some(frame.data),
            SseItem::Done => None,
        })
        .collect()
}

/// Build an OpenAI-style SSE `data:` line for a tool-call delta fragment.
fn tool_call_delta_fragment(
    index: usize,
    id: Option<&str>,
    name: Option<&str>,
    arguments: &str,
) -> String {
    let mut call = json!({"index": index});
    if let Some(id) = id {
        call["id"] = Value::String(id.to_string());
    }
    let mut function = serde_json::Map::new();
    if let Some(name) = name {
        function.insert("name".to_string(), Value::String(name.to_string()));
    }
    function.insert(
        "arguments".to_string(),
        Value::String(arguments.to_string()),
    );
    call["function"] = Value::Object(function);
    let payload = json!({"delta": {"tool_calls": [call]}});
    serde_json::to_string(&payload).unwrap()
}

/// Parse each frame's `data` as JSON and accumulate tool-call argument
/// fragments per index, mirroring the OpenAI-compatible payload mapper.
fn accumulate_tool_calls(items: &[SseItem]) -> Vec<ToolCall> {
    let mut ids: HashMap<usize, String> = HashMap::new();
    let mut calls: Vec<ToolCall> = Vec::new();

    for item in items {
        let SseItem::Frame(frame) = item else { continue };
        let Ok(payload): Result<Value, _> = serde_json::from_str(&frame.data) else {
            continue;
        };
        let Some(delta) = payload.get("delta") else { continue };
        let Some(tc) = delta.get("tool_calls").and_then(|t| t.as_array()) else {
            continue;
        };

        for (position, c) in tc.iter().enumerate() {
            let index = c
                .get("index")
                .and_then(|i| i.as_u64())
                .unwrap_or(position as u64) as usize;
            if let Some(id) = c.get("id").and_then(|i| i.as_str()) {
                if !id.is_empty() {
                    ids.insert(index, id.to_string());
                }
            }
            while calls.len() <= index {
                calls.push(ToolCall::default());
            }
            let call = &mut calls[index];
            if let Some(name) = c
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(|n| n.as_str())
            {
                call.name = name.to_string();
            }
            if let Some(args) = c
                .get("function")
                .and_then(|f| f.get("arguments"))
                .and_then(|a| a.as_str())
            {
                call.arguments.push_str(args);
            }
        }
    }

    for (i, call) in calls.iter_mut().enumerate() {
        call.id = ids.get(&i).cloned();
    }
    calls
}

// ---------------------------------------------------------------------------
// Incremental text assembly across arbitrary chunk splits
// ---------------------------------------------------------------------------

#[test]
fn incremental_text_assembled_byte_by_byte() {
    let stream = b"data: hello\n\ndata: world\n\n";
    for split in 0..=stream.len() {
        let mut p = SseParser::new();
        let mut items = p.feed(&stream[..split]);
        items.extend(p.feed(&stream[split..]));
        items.extend(p.finish());
        let data: Vec<String> = items
            .into_iter()
            .filter_map(|item| match item {
                SseItem::Frame(frame) => Some(frame.data),
                SseItem::Done => None,
            })
            .collect();
        assert_eq!(data, vec!["hello", "world"], "split at byte {split}");
    }
}

#[test]
fn incremental_text_chunked_at_various_sizes() {
    let stream = b"data: The quick brown fox jumps over the lazy dog\n\n";
    for size in [1, 2, 3, 5, 7, 11, 13, 17, stream.len()] {
        let mut p = SseParser::new();
        let data = frame_data(&mut p, stream, size);
        assert_eq!(
            data,
            vec!["The quick brown fox jumps over the lazy dog"],
            "size {size}"
        );
    }
}

// ---------------------------------------------------------------------------
// Single tool-call argument delta assembly across splits
// ---------------------------------------------------------------------------

#[test]
fn single_tool_call_arguments_assembled_across_splits() {
    use anima_llm::{
        build_client, ChatMessage, ChatRequest, ProviderConfig, ProviderRegistry, Role, ToolSpec,
    };
    use futures_util::StreamExt as _;
    use mockito::{Matcher, Server};

    let fragment = tool_call_delta_fragment(
        0,
        Some("call_1"),
        Some("get_weather"),
        r#"{"city":"Paris"}"#,
    );
    let stream = format!("data: {fragment}\n\n");
    let stream_bytes = stream.as_bytes();
    for split in 0..=stream_bytes.len() {
        let mut p = SseParser::new();
        let items = feed_all(&mut p, stream_bytes, split.max(1));
        let calls = accumulate_tool_calls(&items);
        assert_eq!(calls.len(), 1, "split at byte {split}");
        assert_eq!(
            calls[0].id.as_deref(),
            Some("call_1"),
            "split at byte {split}"
        );
        assert_eq!(calls[0].name, "get_weather", "split at byte {split}");
        assert_eq!(
            calls[0].arguments, r#"{"city":"Paris"}"#,
            "split at byte {split}"
        );
    }

    let mut server = Server::new();
    let client = build_client(
        ProviderRegistry::new().get("openai-compatible").unwrap(),
        ProviderConfig {
            base_url: Some(format!("{}/v1", server.url())),
            api_key: Some("sk-test".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let schema = json!({"type":"object", "properties":{"city":{"type":"string"}}});

    // Index zero carries an ID within the first completion, never across completions.
    for (message, id, prefix, suffix, expected) in [
        (
            "Weather in Paris?",
            Some("call_1"),
            r#"{"city":"Pa"#,
            "ris\"}",
            r#"{"city":"Paris"}"#,
        ),
        (
            "Weather in Lyon?",
            None,
            r#"{"city":"Ly"#,
            "on\"}",
            r#"{"city":"Lyon"}"#,
        ),
    ] {
        let first = tool_call_delta_fragment(0, id, Some("get_weather"), prefix);
        let continuation = tool_call_delta_fragment(0, None, None, suffix);
        let mut last: Value = serde_json::from_str(&continuation).unwrap();
        last["finish_reason"] = "tool_calls".into();
        let body = format!(
            "data: {{\"choices\":[{first}]}}\n\ndata: {{\"choices\":[{last}]}}\n\ndata: [DONE]\n\n"
        );
        let post = server
            .mock("POST", "/v1/chat/completions")
            .match_header("accept", "text/event-stream")
            .match_body(Matcher::PartialJson(json!({
                "model": "weather-model",
                "messages": [{"role":"user", "content":message}],
                "stream": true,
                "tools": [{"type":"function", "function":{
                    "name":"get_weather", "parameters":schema
                }}]
            })))
            .with_header("content-type", "text/event-stream")
            .with_body(body)
            .expect(1)
            .create();
        let mut request = ChatRequest::new(
            "weather-model",
            vec![ChatMessage::text(Role::User, message)],
        );
        request.tools.push(ToolSpec::new(
            "get_weather",
            "Get city weather",
            schema.to_string(),
        ));
        let consume = async {
            let mut stream = client.stream(request).await.unwrap();
            let mut arguments = String::new();
            for (name, fragment, finish) in [
                ("get_weather", prefix, None),
                ("", suffix, Some("tool_calls")),
            ] {
                let chunk = stream.next().await.expect("missing tool fragment").unwrap();
                assert_eq!(chunk.tool_calls.len(), 1);
                let call = &chunk.tool_calls[0];
                assert_eq!(call.id.as_deref(), id);
                assert_eq!(call.name, name);
                assert_eq!(call.arguments, fragment);
                assert_eq!(chunk.finish_reason.as_deref(), finish);
                arguments.push_str(&call.arguments);
            }
            assert_eq!(arguments, expected);
            assert!(stream.next().await.is_none());
        };
        runtime
            .block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(5), consume).await
            })
            .expect("single tool stream timed out");
        post.assert();
    }
}

// ---------------------------------------------------------------------------
// Multi-tool-call argument delta assembly across splits
// ---------------------------------------------------------------------------

#[test]
fn multi_tool_call_arguments_interleaved_across_splits() {
    use anima_llm::{
        build_client, ChatMessage, ChatRequest, ProviderConfig, ProviderRegistry, Role, ToolSpec,
    };
    use futures_util::StreamExt as _;
    use mockito::{Matcher, Server};
    use std::fmt::Write as _;

    // First frame: call_a partial args "city":"Pa", call_b partial args "q":"he"
    let frame1 = tool_call_delta_fragment(0, Some("call_a"), Some("get_weather"), r#"{"city":"Pa"#);
    let frame2 = tool_call_delta_fragment(1, Some("call_b"), Some("lookup"), r#"{"q":"he"#);
    // Second frame: call_a completes with "ris"}", call_b completes with "llo"}"
    let frame3 = tool_call_delta_fragment(0, None, None, "ris\"}");
    let frame4 = tool_call_delta_fragment(1, None, None, "llo\"}");

    let stream =
        format!("data: {frame1}\n\ndata: {frame2}\n\ndata: {frame3}\n\ndata: {frame4}\n\n");
    let stream_bytes = stream.as_bytes();
    for split in 0..=stream_bytes.len() {
        let mut p = SseParser::new();
        let items = feed_all(&mut p, stream_bytes, split.max(1));
        let calls = accumulate_tool_calls(&items);
        assert_eq!(calls.len(), 2, "split at byte {split}");
        assert_eq!(
            calls[0].id.as_deref(),
            Some("call_a"),
            "split at byte {split}"
        );
        assert_eq!(calls[0].name, "get_weather", "split at byte {split}");
        assert_eq!(
            calls[0].arguments, r#"{"city":"Paris"}"#,
            "split at byte {split}"
        );
        assert_eq!(
            calls[1].id.as_deref(),
            Some("call_b"),
            "split at byte {split}"
        );
        assert_eq!(calls[1].name, "lookup", "split at byte {split}");
        assert_eq!(
            calls[1].arguments, r#"{"q":"hello"}"#,
            "split at byte {split}"
        );
    }

    // Every choice has just one fragment, so array position cannot identify the call.
    let mut body = String::new();
    for frame in [frame1, frame2, frame3] {
        writeln!(body, "data: {{\"choices\":[{frame}]}}\n").unwrap();
    }
    let mut last: Value = serde_json::from_str(&frame4).unwrap();
    last["finish_reason"] = "tool_calls".into();
    writeln!(body, "data: {{\"choices\":[{last}]}}\n").unwrap();
    body.push_str("data: [DONE]\n\n");

    let query = json!({"type":"object", "properties":{"q":{"type":"string"}}});
    let city = json!({"type":"object", "properties":{"city":{"type":"string"}}});
    let mut server = Server::new();
    let post = server
        .mock("POST", "/v1/chat/completions")
        .match_header("accept", "text/event-stream")
        .match_body(Matcher::PartialJson(json!({
            "model": "parallel-model",
            "stream": true,
            "tools": [
                {"type":"function", "function":{"name":"lookup", "parameters":query}},
                {"type":"function", "function":{"name":"get_weather", "parameters":city}}
            ]
        })))
        .with_header("content-type", "text/event-stream")
        .with_body(body)
        .create();
    let client = build_client(
        ProviderRegistry::new().get("openai-compatible").unwrap(),
        ProviderConfig {
            base_url: Some(format!("{}/v1", server.url())),
            api_key: Some("sk-test".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let mut request = ChatRequest::new(
        "parallel-model",
        vec![ChatMessage::text(
            Role::User,
            "Look up hello and Paris weather",
        )],
    );
    request.tools = vec![
        ToolSpec::new("lookup", "Look up a query", query.to_string()),
        ToolSpec::new("get_weather", "Get city weather", city.to_string()),
    ];
    let consume = async {
        let mut stream = client.stream(request).await.unwrap();
        let mut calls = HashMap::<String, (String, String)>::new();
        let expected = [
            ("call_a", "get_weather", r#"{"city":"Pa"#),
            ("call_b", "lookup", r#"{"q":"he"#),
            ("call_a", "", "ris\"}"),
            ("call_b", "", "llo\"}"),
        ];
        for (index, fragment) in expected.into_iter().enumerate() {
            let mut chunk = stream.next().await.expect("missing tool fragment").unwrap();
            assert_eq!(
                chunk.finish_reason.as_deref(),
                (index == 3).then_some("tool_calls")
            );
            assert_eq!(chunk.tool_calls.len(), 1);
            let call = chunk.tool_calls.pop().unwrap();
            let id = call
                .id
                .expect("adapter must correlate continuations by index");
            assert_eq!(
                (id.as_str(), call.name.as_str(), call.arguments.as_str()),
                fragment
            );
            let (name, arguments) = calls.entry(id).or_default();
            name.push_str(&call.name);
            arguments.push_str(&call.arguments);
        }
        assert!(stream.next().await.is_none());
        assert_eq!(calls.len(), 2);
        for (id, name, arguments) in [
            ("call_a", "get_weather", r#"{"city":"Paris"}"#),
            ("call_b", "lookup", r#"{"q":"hello"}"#),
        ] {
            let (actual_name, actual_arguments) = &calls[id];
            assert_eq!(actual_name, name);
            assert_eq!(actual_arguments, arguments);
        }
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async { tokio::time::timeout(std::time::Duration::from_secs(5), consume).await })
        .expect("interleaved tool stream timed out");
    post.assert();
}

// ---------------------------------------------------------------------------
// Text and tool-call deltas mixed
// ---------------------------------------------------------------------------

#[test]
fn text_and_tool_calls_mixed_across_splits() {
    use anima_llm::{
        ChatMessage, ChatRequest, ProviderConfig, ProviderRegistry, Role, ToolSpec, build_client,
    };
    use futures_util::StreamExt as _;
    use mockito::{Matcher, Server};
    use std::fmt::Write as _;

    let frame1 = format!(
        "data: {}\n\n",
        serde_json::to_string(&json!({
            "delta": {
                "content": "Thinking",
                "tool_calls": [
                    {
                        "index": 0,
                        "id": "call_1",
                        "function": {
                            "name": "calc",
                            "arguments": r#"{"x":"1"#
                        }
                    }
                ]
            }
        }))
        .unwrap()
    );
    let frame2 = format!(
        "data: {}\n\n",
        serde_json::to_string(&json!({
            "delta": {
                "content": ", ",
                "tool_calls": [
                    {
                        "index": 0,
                        "function": {
                            "arguments": "\"}"
                        }
                    }
                ]
            }
        }))
        .unwrap()
    );
    let frame3 = format!(
        "data: {}\n\n",
        serde_json::to_string(&json!({
            "delta": {
                "content": "2",
                "tool_calls": [
                    {
                        "index": 0,
                        "function": {
                            "arguments": "+="
                        }
                    }
                ]
            }
        }))
        .unwrap()
    );

    let stream = format!("{frame1}{frame2}{frame3}");
    let stream_bytes = stream.as_bytes();
    for split in 0..=stream_bytes.len() {
        let mut p = SseParser::new();
        let items = feed_all(&mut p, stream_bytes, split.max(1));
        let calls = accumulate_tool_calls(&items);
        assert_eq!(calls.len(), 1, "split at byte {split}");
        assert_eq!(
            calls[0].arguments, r#"{"x":"1"}+="#,
            "split at byte {split}"
        );
    }

    // Put the same three deltas in the adapter's choices envelope.
    let mut body = String::new();
    for (index, frame) in [frame1, frame2, frame3].iter().enumerate() {
        let mut choice: Value =
            serde_json::from_str(frame.strip_prefix("data: ").unwrap()).unwrap();
        if index == 2 {
            choice["finish_reason"] = "tool_calls".into();
        }
        writeln!(body, "data: {{\"choices\":[{choice}]}}\n").unwrap();
    }
    body.push_str("data: [DONE]\n\n");
    let mut server = Server::new();
    let post = server
        .mock("POST", "/v1/chat/completions")
        .match_header("accept", "text/event-stream")
        .match_body(Matcher::PartialJson(json!({
            "model": "mixed-model",
            "stream": true,
            "messages": [{"role": "user", "content": "Calculate"}],
            "tools": [{"type": "function", "function": {"name": "calc"}}]
        })))
        .with_header("content-type", "text/event-stream")
        .with_body(body)
        .create();
    let client = build_client(
        ProviderRegistry::new().get("openai-compatible").unwrap(),
        ProviderConfig {
            base_url: Some(format!("{}/v1", server.url())),
            api_key: Some("sk-test".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let mut request = ChatRequest::new(
        "mixed-model",
        vec![ChatMessage::text(Role::User, "Calculate")],
    );
    request
        .tools
        .push(ToolSpec::new("calc", "Calculate", r#"{"type":"object"}"#));
    let consume = async {
        let mut stream = client.stream(request).await.unwrap();
        let mut arguments = String::new();
        for (index, text) in ["Thinking", ", ", "2"].into_iter().enumerate() {
            let chunk = stream.next().await.expect("missing mixed delta").unwrap();
            assert_eq!(chunk.delta, text);
            assert_eq!(
                chunk.finish_reason.as_deref(),
                (index == 2).then_some("tool_calls")
            );
            assert_eq!(chunk.tool_calls.len(), 1);
            let call = &chunk.tool_calls[0];
            assert_eq!(call.id.as_deref(), Some("call_1"));
            if index == 0 {
                assert_eq!(call.name, "calc");
            }
            arguments.push_str(&call.arguments);
        }
        assert_eq!(arguments, r#"{"x":"1"}+="#);
        assert!(stream.next().await.is_none());
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async { tokio::time::timeout(std::time::Duration::from_secs(5), consume).await })
        .expect("mixed SSE stream timed out");
    post.assert();
}

// ---------------------------------------------------------------------------
// Done sentinel across splits
// ---------------------------------------------------------------------------

#[test]
fn done_sentinel_split_across_every_byte_boundary() {
    let stream = b"data: [DONE]\n\n";
    for split in 0..=stream.len() {
        let mut p = SseParser::new();
        let mut items = p.feed(&stream[..split]);
        items.extend(p.feed(&stream[split..]));
        items.extend(p.finish());
        let done_count = items.iter().filter(|i| matches!(i, SseItem::Done)).count();
        assert_eq!(done_count, 1, "split at byte {split}");
    }
}

// ---------------------------------------------------------------------------
// Finish flushes trailing frame without blank line
// ---------------------------------------------------------------------------

#[test]
fn finish_flushes_trailing_frame_without_blank_line() {
    let mut p = SseParser::new();
    assert_eq!(p.feed(b"data: tail"), vec![]);
    let items = p.finish();
    assert_eq!(
        items,
        vec![SseItem::Frame(SseFrame {
            event: None,
            id: None,
            data: "tail".to_string()
        })]
    );
    assert!(p.finish().is_empty());
}

// ---------------------------------------------------------------------------
// Mixed line endings across splits
// ---------------------------------------------------------------------------

#[test]
fn mixed_line_endings_across_splits() {
    // caf\u{e9} = UTF-8 bytes c3 a9; 雪 = UTF-8 bytes e9 9b aa
    let stream = "data: caf\u{e9}\rdata: ice\n\rdata: \u{96ea}\r\n\r\n".as_bytes();
    let expected = vec!["caf\u{e9}\nice", "\u{96ea}"];
    for split in 0..=stream.len() {
        let mut p = SseParser::new();
        let data = frame_data(&mut p, stream, split.max(1));
        assert_eq!(data, expected, "split at byte {split}");
    }
}

// ---------------------------------------------------------------------------
// BOM stripped at stream start across splits
// ---------------------------------------------------------------------------

#[test]
fn bom_stripped_at_stream_start_across_splits() {
    let stream = "\u{feff}data: hello\n\ndata: world\n\n".as_bytes();
    for split in 0..=stream.len() {
        let mut p = SseParser::new();
        let data = frame_data(&mut p, stream, split.max(1));
        assert_eq!(data, vec!["hello", "world"], "split at byte {split}");
    }
}

// ---------------------------------------------------------------------------
// Multi-line data joined with newline across splits
// ---------------------------------------------------------------------------

#[test]
fn multi_line_data_joined_with_newline_across_splits() {
    let stream = b"data: first\ndata: second\ndata:  spaced\n\n";
    for split in 0..=stream.len() {
        let mut p = SseParser::new();
        let data = frame_data(&mut p, stream, split.max(1));
        assert_eq!(data, vec!["first\nsecond\n spaced"], "split at byte {split}");
    }
}

// ---------------------------------------------------------------------------
// Frame without data is not dispatched
// ---------------------------------------------------------------------------

#[test]
fn frame_without_data_not_dispatched_across_splits() {
    let stream = b"event: ping\nretry: 100\n\n";
    for split in 0..=stream.len() {
        let mut p = SseParser::new();
        let items = feed_all(&mut p, stream, split.max(1));
        assert!(items.is_empty(), "split at byte {split}");
    }
}

// ---------------------------------------------------------------------------
// Full stream accumulator simulation: text + multi-tool-call args
// ---------------------------------------------------------------------------

#[test]
fn stream_accumulator_assembles_text_and_multi_tool_calls() {
    // Simulate what sse_chat_stream's payload mapper does: parse each data
    // payload as JSON, extract text delta and tool-call argument fragments,
    // assemble them incrementally across arbitrary chunk splits.
    let frame1 = format!(
        "data: {}\n\n",
        serde_json::to_string(&json!({
            "delta": {
                "content": "The ",
                "tool_calls": [
                    {
                        "index": 0,
                        "id": "call_1",
                        "function": {
                            "name": "get_weather",
                            "arguments": "{\"city\":\""
                        }
                    }
                ]
            }
        }))
        .unwrap()
    );
    let frame2 = format!(
        "data: {}\n\n",
        serde_json::to_string(&json!({
            "delta": {
                "content": "weather ",
                "tool_calls": [
                    {
                        "index": 0,
                        "function": {
                            "arguments": "Paris"
                        }
                    }
                ]
            }
        }))
        .unwrap()
    );
    let frame3 = format!(
        "data: {}\n\n",
        serde_json::to_string(&json!({
            "delta": {
                "content": "in ",
                "tool_calls": [
                    {
                        "index": 0,
                        "function": {
                            "arguments": "\""
                        }
                    }
                ]
            }
        }))
        .unwrap()
    );
    let frame4 = format!(
        "data: {}\n\n",
        serde_json::to_string(&json!({
            "delta": {
                "content": "NYC",
                "tool_calls": [
                    {
                        "index": 0,
                        "function": {
                            "arguments": " }"
                        }
                    }
                ]
            }
        }))
        .unwrap()
    );

    let stream = format!("{frame1}{frame2}{frame3}{frame4}");
    let stream_bytes = stream.as_bytes();

    for split in [1, 2, 3, 5, 8, 13, 21, 34, 55, stream_bytes.len()] {
        let mut p = SseParser::new();
        let items = feed_all(&mut p, stream_bytes, split);

        let text: String = items
            .iter()
            .filter_map(|item| match item {
                SseItem::Frame(frame) => {
                    let payload: Value = serde_json::from_str(&frame.data).ok()?;
                    payload
                        .get("delta")
                        .and_then(|d| d.get("content"))
                        .and_then(|c| c.as_str())
                        .map(str::to_owned)
                }
                SseItem::Done => None,
            })
            .collect();

        let calls = accumulate_tool_calls(&items);

        assert_eq!(text, "The weather in NYC", "split {split}");
        assert_eq!(calls.len(), 1, "split {split}");
        assert_eq!(calls[0].id.as_deref(), Some("call_1"), "split {split}");
        assert_eq!(calls[0].name, "get_weather", "split {split}");
        assert_eq!(
            calls[0].arguments,
            r#"{"city":"Paris" }"#,
            "split {split}"
        );
    }
}
