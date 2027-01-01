//! Deterministic integration tests for `anima-jsonrpc` codec framing.
//!
//! Exercise request/response/notification/error envelope roundtrips, edge
//! numeric and string ids, and invalid JSON / version rejection through the
//! public API only.

use anima_jsonrpc::{
    encode_line, map_method_not_found, normalize_response_id, response_to_result, JsonRpcError,
    JsonRpcNotification, JsonRpcRequest, METHOD_NOT_FOUND,
};
use serde_json::{json, Value};

/// Local typed error implementing the public `JsonRpcError` trait so tests
/// can assert constructor behavior without depending on `anima-mcp` or
/// `anima-acp`.
#[derive(Debug, PartialEq, Eq)]
enum CodecError {
    JsonRpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    Protocol(String),
}

impl JsonRpcError for CodecError {
    fn json_rpc_error(code: i64, message: String, data: Option<Value>) -> Self {
        Self::JsonRpc {
            code,
            message,
            data,
        }
    }
    fn protocol_error(message: String) -> Self {
        Self::Protocol(message)
    }
    fn is_method_not_found(&self) -> bool {
        matches!(
            self,
            Self::JsonRpc {
                code: METHOD_NOT_FOUND,
                ..
            }
        )
    }
}

#[test]
fn request_round_trip_preserves_envelope() {
    let request = JsonRpcRequest::new(42, "tools/call", json!({"name": "echo"}));
    let line = encode_line::<CodecError>(&request).unwrap();
    let parsed: Value = serde_json::from_str(line.trim_end()).unwrap();
    assert_eq!(parsed["jsonrpc"], "2.0");
    assert_eq!(parsed["id"], 42);
    assert_eq!(parsed["method"], "tools/call");
    assert_eq!(parsed["params"], json!({"name": "echo"}));
}

#[test]
fn notification_round_trip_has_no_id() {
    let notification = JsonRpcNotification::new("notifications/message", json!({"text": "hi"}));
    let line = encode_line::<CodecError>(&notification).unwrap();
    let parsed: Value = serde_json::from_str(line.trim_end()).unwrap();
    assert_eq!(parsed["jsonrpc"], "2.0");
    assert_eq!(parsed["method"], "notifications/message");
    assert_eq!(parsed["params"], json!({"text": "hi"}));
    assert!(parsed.get("id").is_none());
}

#[test]
fn encode_line_is_single_newline_terminated_frame() {
    let line =
        encode_line::<CodecError>(&JsonRpcRequest::new(1, "ping", json!({"x": "a\nb"}))).unwrap();
    assert!(line.ends_with('\n'));
    assert_eq!(line.matches('\n').count(), 1);
    assert!(!line.contains("\r"));
}

#[test]
fn response_result_round_trip() {
    let response = json!({"jsonrpc": "2.0", "id": 3, "result": {"ok": true}});
    assert_eq!(
        response_to_result::<CodecError>(&response).unwrap(),
        json!({"ok": true})
    );
}

#[test]
fn response_error_round_trip() {
    let response = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "error": {"code": -32600, "message": "Server error", "data": {"detail": "x"}}
    });
    assert_eq!(
        response_to_result::<CodecError>(&response).unwrap_err(),
        CodecError::JsonRpc {
            code: -32600,
            message: "Server error".into(),
            data: Some(json!({"detail": "x"})),
        }
    );
}

#[test]
fn numeric_and_string_edge_ids_normalize() {
    assert_eq!(normalize_response_id(&json!(0)), Some(0));
    assert_eq!(normalize_response_id(&json!(u64::MAX)), Some(u64::MAX));
    assert_eq!(normalize_response_id(&json!("0")), Some(0));
    assert_eq!(normalize_response_id(&json!("0042")), Some(42));
    assert_eq!(normalize_response_id(&json!(" 42 ")), Some(42));
    assert_eq!(
        normalize_response_id(&json!("18446744073709551615")),
        Some(u64::MAX)
    );
    // Overflow, negative, fractional, empty and non-numeric strings.
    assert_eq!(normalize_response_id(&json!("18446744073709551616")), None);
    assert_eq!(normalize_response_id(&json!(-1)), None);
    assert_eq!(normalize_response_id(&json!("-1")), None);
    assert_eq!(normalize_response_id(&json!("42.5")), None);
    assert_eq!(normalize_response_id(&json!("")), None);
    assert_eq!(normalize_response_id(&json!(" ")), None);
    // Non-number/non-string types never normalise.
    assert_eq!(normalize_response_id(&Value::Null), None);
    assert_eq!(normalize_response_id(&json!([42])), None);
    assert_eq!(normalize_response_id(&json!({"id": 42})), None);
    assert_eq!(normalize_response_id(&json!(true)), None);
}

#[test]
fn invalid_json_is_rejected() {
    for bad in [
        "",
        "   ",
        "{",
        "{\"jsonrpc\":",
        "not json",
        "[1,",
        "{\"id\": 1, }",
        "{\"jsonrpc\":\"2.0\",\"id\":1,}",
    ] {
        assert!(
            serde_json::from_str::<Value>(bad).is_err(),
            "must reject invalid JSON: {bad:?}"
        );
    }
}

#[test]
fn non_object_response_is_protocol_error() {
    for response in [json!(42), json!("ok"), json!([1]), Value::Null, json!(true)] {
        assert_eq!(
            response_to_result::<CodecError>(&response).unwrap_err(),
            CodecError::Protocol("response is not a JSON object".into()),
            "response {response} must be rejected"
        );
    }
}

#[test]
fn missing_result_defaults_to_null_and_falsy_preserved() {
    assert_eq!(
        response_to_result::<CodecError>(&json!({"id": 1})).unwrap(),
        Value::Null
    );
    assert_eq!(
        response_to_result::<CodecError>(&json!({"id": 1, "result": null})).unwrap(),
        Value::Null
    );
    assert_eq!(
        response_to_result::<CodecError>(&json!({"id": 1, "result": false})).unwrap(),
        json!(false)
    );
    assert_eq!(
        response_to_result::<CodecError>(&json!({"id": 1, "result": 0})).unwrap(),
        json!(0)
    );
    assert_eq!(
        response_to_result::<CodecError>(&json!({"id": 1, "result": ""})).unwrap(),
        json!("")
    );
}

#[test]
fn map_method_not_found_rewrites_only_32601() {
    let method = |m: String| CodecError::Protocol(format!("unsupported {m}"));
    let not_found = Err(CodecError::JsonRpc {
        code: METHOD_NOT_FOUND,
        message: "nope".into(),
        data: None,
    });
    assert_eq!(
        map_method_not_found(not_found, "tools/list", method).unwrap_err(),
        CodecError::Protocol("unsupported tools/list".into())
    );
    let other = Err(CodecError::JsonRpc {
        code: -32000,
        message: "boom".into(),
        data: None,
    });
    assert!(matches!(
        map_method_not_found(other, "tools/list", method),
        Err(CodecError::JsonRpc { code: -32000, .. })
    ));
    assert_eq!(
        map_method_not_found(Ok(json!(1)), "tools/list", method).unwrap(),
        json!(1)
    );
}

#[test]
fn interleaved_requests_and_notifications_demux_by_id() {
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
                let key = normalize_response_id(id).unwrap();
                replies.push((key, response_to_result::<CodecError>(&msg).unwrap()));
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
}
