// SPDX-License-Identifier: MIT

//! Deterministic integration tests for JSON-RPC 2.0 framing, id correlation,
//! notifications, structured error propagation and malformed payload recovery
//! in `anima-mcp` via the shared [`anima_jsonrpc`] envelope.
//!
//! The envelope checks use `McpError` as the concrete JSON-RPC error.
//! Malformed payload recovery also exercises a child copy of this test over stdio.

use anima_jsonrpc::{
    encode_line, jsonrpc_error_from, map_method_not_found, normalize_response_id,
    response_to_result, JsonRpcNotification, JsonRpcRequest, METHOD_NOT_FOUND,
};
use anima_mcp::{McpError, JSONRPC_METHOD_NOT_FOUND};
use serde_json::{json, Value};

const METHOD_NOT_FOUND_CODE: i64 = -32601;

#[test]
fn jsonrpc_request_frame_has_jsonrpc_2_0_and_id() {
    let request = JsonRpcRequest::new(1, "tools/list", json!({"text": "hello"}));
    let encoded = serde_json::to_string(&request).unwrap();

    let frame: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(frame["jsonrpc"], "2.0");
    assert_eq!(frame["id"], 1);
    assert_eq!(frame["method"], "tools/list");
    assert_eq!(frame["params"], json!({"text": "hello"}));
    assert_eq!(JSONRPC_METHOD_NOT_FOUND, METHOD_NOT_FOUND);
}

#[test]
fn jsonrpc_notification_frame_has_no_id() {
    let notification = JsonRpcNotification::new("notifications/initialized", json!({}));
    let encoded = serde_json::to_string(&notification).unwrap();

    let frame: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(frame["jsonrpc"], "2.0");
    assert_eq!(frame["method"], "notifications/initialized");
    assert_eq!(frame["params"], json!({}));
    assert!(frame.get("id").is_none());
    assert!(frame.get("result").is_none());
    assert!(frame.get("error").is_none());
}

#[test]
fn encode_line_is_single_newline_terminated_line() {
    let line: String =
        encode_line::<McpError>(&JsonRpcRequest::new(3, "ping", json!({"x": "a\nb"})))
            .expect("encode succeeds");

    assert!(line.ends_with('\n'));
    assert_eq!(line.matches('\n').count(), 1);
    assert!(!line.contains("\r\n"));

    let frame: Value = serde_json::from_str(line.trim_end()).unwrap();
    assert_eq!(frame["jsonrpc"], "2.0");
    assert_eq!(frame["id"], 3);
    assert_eq!(frame["method"], "ping");
}

#[test]
fn normalize_response_id_matches_numeric_and_numeric_string_ids() {
    assert_eq!(normalize_response_id(&json!(7)), Some(7));
    assert_eq!(normalize_response_id(&json!(0)), Some(0));
    assert_eq!(normalize_response_id(&json!("7")), Some(7));
    assert_eq!(normalize_response_id(&json!(" 7 ")), Some(7));
    assert_eq!(normalize_response_id(&json!("007")), Some(7));
}

#[test]
fn normalize_response_id_rejects_non_numeric_ids() {
    assert_eq!(normalize_response_id(&json!("abc")), None);
    assert_eq!(normalize_response_id(&json!(true)), None);
    assert_eq!(normalize_response_id(&json!(null)), None);
    assert_eq!(normalize_response_id(&json!([1, 2])), None);
    assert_eq!(normalize_response_id(&json!({})), None);
    assert_eq!(normalize_response_id(&json!("7.5")), None);
    assert_eq!(normalize_response_id(&json!("-1")), None);
}

#[test]
fn interleaved_request_and_notification_ids_correlate_by_normalized_key() {
    let lines = [
        r#"{"jsonrpc":"2.0","id":7,"result":{"which":"numeric"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{"pct":50}}"#,
        r#"{"jsonrpc":"2.0","id":"7","result":{"which":"string"}}"#,
    ];

    let mut replies: Vec<(u64, Value)> = Vec::new();
    let mut notifications = 0usize;
    for line in lines {
        let msg: Value = serde_json::from_str(line).unwrap();
        match msg.get("id") {
            None => {
                notifications += 1;
                assert_eq!(msg["method"], "notifications/progress");
                assert!(msg.get("result").is_none() && msg.get("error").is_none());
            }
            Some(id) => {
                let key = normalize_response_id(id).expect("numeric or numeric-string id");
                replies.push((key, response_to_result::<McpError>(&msg).unwrap()));
            }
        }
    }

    assert_eq!(notifications, 1);
    assert_eq!(
        replies,
        vec![
            (7, json!({"which": "numeric"})),
            (7, json!({"which": "string"})),
        ]
    );
    assert_ne!(replies[0].1, replies[1].1);

    const CHILD: &str = "ANIMA_MCP_CORRELATION_PEER";
    if std::env::var(CHILD).as_deref() == Ok("1") {
        use std::io::{self, BufRead, Write};

        let mut input = io::stdin().lock().lines();
        let mut read = || serde_json::from_str::<Value>(&input.next().unwrap().unwrap()).unwrap();
        let init = read();
        assert_eq!(init["method"], "initialize");
        let handshake = json!({"jsonrpc":"2.0", "id":init["id"], "result":{
            "protocolVersion":"2024-11-05", "capabilities":{"tools":{}},
            "serverInfo":{"name":"correlation", "version":"1"}
        }});
        let mut out = io::stdout().lock();
        // Separate libtest's output from the first protocol frame.
        writeln!(out, "\n{handshake}").unwrap();
        out.flush().unwrap();
        let initialized = read();
        assert_eq!(initialized["method"], "notifications/initialized");
        assert!(initialized.get("id").is_none());

        // Both requests must be pending before either reply, regardless of scheduling.
        let mut read_call = || {
            let call = read();
            assert_eq!(call["method"], "tools/call");
            let id = call["id"].as_u64().unwrap();
            let payload = match call["params"]["name"].as_str().unwrap() {
                "forecast" => json!({"weather":"sunny"}),
                "clock" => json!({"hour":14}),
                other => panic!("unexpected tool {other}"),
            };
            (id, payload)
        };
        let (first_id, first) = read_call();
        let (second_id, second) = read_call();
        assert_ne!(first_id, second_id);
        assert_ne!(first, second);
        let reply = |id: Value, payload: Value| {
            json!({
                "jsonrpc":"2.0", "id":id, "result":{"content":[], "structuredContent":payload}
            })
        };
        writeln!(out, "{}", reply(json!(second_id), second)).unwrap();
        writeln!(out, "{}", lines[1]).unwrap();
        writeln!(out, "{}", reply(json!(first_id.to_string()), first)).unwrap();
        out.flush().unwrap();
        return;
    }

    let exe = std::env::current_exe().unwrap();
    let args = [
        "--quiet",
        "--exact",
        "interleaved_request_and_notification_ids_correlate_by_normalized_key",
        "--nocapture",
    ];
    let mut client = anima_mcp::McpStdioClient::spawn(
        exe.to_str().unwrap(),
        &args,
        Some(&[(CHILD.into(), "1".into())]),
    )
    .expect("spawn correlation peer");
    client.set_timeout(std::time::Duration::from_secs(5));
    client.initialize().expect("initialize correlation peer");
    let (forecast, clock) = std::thread::scope(|scope| {
        let forecast = scope.spawn(|| client.tools_call("forecast", json!({})));
        let clock = client.tools_call("clock", json!({}));
        (forecast.join().unwrap(), clock)
    });
    client.close();
    let forecast = forecast.expect("forecast reply");
    let clock = clock.expect("clock reply");
    assert!(!forecast.is_error && !clock.is_error);
    assert_eq!(
        forecast.structured_content,
        Some(json!({"weather":"sunny"}))
    );
    assert_eq!(clock.structured_content, Some(json!({"hour":14})));
}

#[test]
fn response_to_result_returns_success_payload_and_defaults_missing_result_to_null() {
    let success = json!({"jsonrpc": "2.0", "id": 1, "result": {"ok": true}});
    assert_eq!(
        response_to_result::<McpError>(&success).unwrap(),
        json!({"ok": true})
    );

    let missing = json!({"jsonrpc": "2.0", "id": 1});
    assert_eq!(
        response_to_result::<McpError>(&missing).unwrap(),
        Value::Null
    );
}

#[test]
fn response_to_result_propagates_structured_jsonrpc_error() {
    let error_resp = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "error": {"code": METHOD_NOT_FOUND_CODE, "message": "method not found", "data": {"retry": false}}
    });

    let err = response_to_result::<McpError>(&error_resp).unwrap_err();
    assert!(matches!(err, McpError::JsonRpc { .. }));
    match err {
        McpError::JsonRpc {
            code,
            message,
            data,
        } => {
            assert_eq!(code, METHOD_NOT_FOUND_CODE);
            assert_eq!(message, "method not found");
            assert_eq!(data, Some(json!({"retry": false})));
        }
        _ => unreachable!("expected JsonRpc variant"),
    }
}

#[test]
fn jsonrpc_error_from_tolerates_missing_code_message_and_data() {
    let bare = json!({"error": {}});
    let err = jsonrpc_error_from::<McpError>(&bare);
    match err {
        McpError::JsonRpc {
            code,
            message,
            data,
        } => {
            assert_eq!(code, 0);
            assert_eq!(message, "unknown error");
            assert_eq!(data, None);
        }
        _ => unreachable!("expected JsonRpc variant"),
    }
}

#[test]
fn response_to_result_rejects_non_object_as_protocol_error() {
    let err = response_to_result::<McpError>(&json!(42)).unwrap_err();
    assert!(matches!(err, McpError::Protocol(_)));
    assert_eq!(
        err.to_string(),
        "MCP protocol violation: response is not a JSON object"
    );
}

#[test]
fn map_method_not_found_maps_minus_32601_to_unsupported_and_passes_other_errors_through() {
    let not_found = response_to_result::<McpError>(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "error": {"code": METHOD_NOT_FOUND_CODE, "message": "no such method"}
    }));
    let mapped = map_method_not_found(not_found, "tools/list", |method| McpError::Unsupported {
        method,
    });
    match mapped {
        Err(McpError::Unsupported { method }) => assert_eq!(method, "tools/list"),
        other => panic!("expected Unsupported, got {other:?}"),
    }

    let other_error = response_to_result::<McpError>(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "error": {"code": -32603, "message": "internal error"}
    }));
    let passed = map_method_not_found(other_error, "tools/list", |method| McpError::Unsupported {
        method,
    });
    assert!(passed.is_err());
    match passed.unwrap_err() {
        McpError::JsonRpc { code, .. } => assert_eq!(code, -32603),
        other => panic!("expected JsonRpc -32603 passthrough, got {other:?}"),
    }
}

#[test]
fn invalid_json_payload_does_not_panic_and_can_be_skipped_for_recovery() {
    let payloads = [
        r#"not json at all"#,
        r#"{"jsonrpc": "2.0", "id": 1, "result": {"ok": true}"#, // truncated
        r#"{"jsonrpc": "2.0", "id": 1"#,                         // truncated object
        "",                                                      // empty line
        r#"{"jsonrpc": "2.0", "id": 2, "result": {"ok": true, "n": 5}}"#,
        r#"[1, 2, 3]"#, // valid JSON, wrong shape
    ];

    let mut recovered_results: Vec<Value> = Vec::new();
    for payload in payloads {
        match serde_json::from_str::<Value>(payload) {
            Ok(msg) => {
                if let Ok(result) = response_to_result::<McpError>(&msg) {
                    recovered_results.push(result);
                }
            }
            Err(_) => {
                // Malformed payload: skip it, continue reading the stream.
                continue;
            }
        }
    }

    // Only the well-formed success response yields a result; malformed ones are skipped.
    assert_eq!(recovered_results.len(), 1);
    assert_eq!(recovered_results[0], json!({"ok": true, "n": 5}));

    const CHILD: &str = "ANIMA_MCP_RECOVERY_PEER";
    if std::env::var(CHILD).as_deref() == Ok("1") {
        use std::io::{self, BufRead, Write};

        let mut lines = io::stdin().lock().lines();
        let mut read = || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
        let init = read();
        assert_eq!(init["method"], "initialize");
        let mut out = io::stdout().lock();
        // Separate libtest's output from the first protocol frame.
        writeln!(out).unwrap();
        let handshake = json!({"jsonrpc":"2.0", "id":init["id"], "result":{
            "protocolVersion":"2024-11-05", "capabilities":{"tools":{}},
            "serverInfo":{"name":"recovery", "version":"1"}
        }});
        writeln!(out, "{handshake}").unwrap();
        out.flush().unwrap();
        assert_eq!(read()["method"], "notifications/initialized");
        let call = read();
        assert_eq!(call["method"], "tools/call");
        assert_eq!(call["id"], 2);
        for line in &payloads[..4] {
            writeln!(out, "{line}").unwrap();
        }
        writeln!(out, "{}", payloads[5]).unwrap();
        let reply = json!({"jsonrpc":"2.0", "id":call["id"], "result":{
            "content":[], "structuredContent":recovered_results[0], "isError":false
        }});
        writeln!(out, "{reply}").unwrap();
        out.flush().unwrap();
        return;
    }

    let exe = std::env::current_exe().unwrap();
    let args = [
        "--quiet",
        "--exact",
        "invalid_json_payload_does_not_panic_and_can_be_skipped_for_recovery",
        "--nocapture",
    ];
    let mut client = anima_mcp::McpStdioClient::spawn(
        exe.to_str().unwrap(),
        &args,
        Some(&[(CHILD.into(), "1".into())]),
    )
    .expect("spawn recovery peer");
    client.set_timeout(std::time::Duration::from_secs(5));
    client.initialize().expect("initialize recovery peer");
    let result = client.tools_call("recover", json!({}));
    client.close();
    let result = result.expect("recover tool response after malformed lines");
    assert!(!result.is_error);
    assert_eq!(result.structured_content, Some(json!({"ok": true, "n": 5})));
}
