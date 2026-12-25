// SPDX-License-Identifier: MIT
#![deny(missing_docs)]

//! Shared JSON-RPC 2.0 envelope helpers for Anima's newline-delimited stdio
//! clients (`anima-mcp`, `anima-acp`).
//!
//! Each message is a single `serde_json::to_string` pass with no embedded
//! newlines. Error mapping is generic over [`JsonRpcError`]: each client
//! implements it for its own error enum, so `response_to_result` and
//! `jsonrpc_error_from` stay typed per-crate while the envelope, id
//! normalisation and `-32601` semantics live in exactly one place.

pub mod stdio;

use serde::Serialize;
use serde_json::Value;

/// JSON-RPC 2.0 error code for "method not found".
pub const METHOD_NOT_FOUND: i64 = -32601;

/// Converts the decoded parts of a JSON-RPC error object into a client's
/// typed error. Implemented by `anima-mcp::McpError` and
/// `anima-acp::AcpError`.
pub trait JsonRpcError: Sized {
    /// Build the typed error from wire `code`/`message`/`data`.
    fn json_rpc_error(code: i64, message: String, data: Option<Value>) -> Self;
    /// Build the typed error for a peer/protocol violation.
    fn protocol_error(message: String) -> Self;
    /// `true` when this error represents the JSON-RPC `-32601`
    /// (method not found) condition, in either raw or mapped form.
    fn is_method_not_found(&self) -> bool;
}

/// A JSON-RPC 2.0 request with an id. Serialises as
/// `{"jsonrpc":"2.0","id":N,"method":M,"params":P}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JsonRpcRequest<'a> {
    /// Always `"2.0"`.
    pub jsonrpc: &'a str,
    /// Numeric request id.
    pub id: u64,
    /// Method name.
    pub method: &'a str,
    /// Method parameters.
    pub params: Value,
}

impl<'a> JsonRpcRequest<'a> {
    /// Build a request envelope.
    pub fn new(id: u64, method: &'a str, params: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            method,
            params,
        }
    }
}

/// A JSON-RPC 2.0 notification (no id, no response expected). Serialises as
/// `{"jsonrpc":"2.0","method":M,"params":P}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JsonRpcNotification<'a> {
    /// Always `"2.0"`.
    pub jsonrpc: &'a str,
    /// Method name.
    pub method: &'a str,
    /// Method parameters.
    pub params: Value,
}

impl<'a> JsonRpcNotification<'a> {
    /// Build a notification envelope.
    pub fn new(method: &'a str, params: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            method,
            params,
        }
    }
}

/// Serialises a JSON-RPC message to a single newline-terminated line.
/// Encoding failures map to `E::protocol_error`.
pub fn encode_line<E: JsonRpcError>(value: &impl Serialize) -> Result<String, E> {
    let mut line = serde_json::to_string(value)
        .map_err(|e| E::protocol_error(format!("failed to encode JSON-RPC message: {e}")))?;
    line.push('\n');
    Ok(line)
}

/// Normalises an incoming JSON-RPC id to the numeric key clients use for
/// their pending-request maps. Numeric and numeric-looking string ids match;
/// anything else is `None`.
pub fn normalize_response_id(id: &Value) -> Option<u64> {
    match id {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse::<u64>().ok(),
        _ => None,
    }
}

/// Builds the typed error from the `error` member of a response, tolerating
/// missing fields (`code` 0, `"unknown error"`, no data).
pub fn jsonrpc_error_from<E: JsonRpcError>(error: &Value) -> E {
    let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("unknown error")
        .to_string();
    let data = error.get("data").cloned();
    E::json_rpc_error(code, message, data)
}

/// Maps a raw response object to either its `result` or a typed error built
/// from the `error` member. Missing `result` yields `Value::Null`; a
/// non-object response is a protocol error.
pub fn response_to_result<E: JsonRpcError>(response: &Value) -> Result<Value, E> {
    let object = response
        .as_object()
        .ok_or_else(|| E::protocol_error("response is not a JSON object".into()))?;
    if let Some(error) = object.get("error") {
        return Err(jsonrpc_error_from(error));
    }
    Ok(object.get("result").cloned().unwrap_or(Value::Null))
}

/// Maps a `-32601` (method not found) `result` onto `map_not_found(method)`;
/// everything else passes through unchanged. Shared by both clients so the
/// ACP typed `Unsupported` mapping and the MCP equivalent cannot drift.
pub fn map_method_not_found<E: JsonRpcError>(
    result: Result<Value, E>,
    method: &str,
    map_not_found: impl FnOnce(String) -> E,
) -> Result<Value, E> {
    match result {
        Err(e) if e.is_method_not_found() => Err(map_not_found(method.to_string())),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Debug, PartialEq)]
    enum TestError {
        JsonRpc {
            code: i64,
            message: String,
            data: Option<Value>,
        },
        Protocol(String),
    }

    impl JsonRpcError for TestError {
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
    fn request_envelope_encodes_expected_shape() {
        let request = JsonRpcRequest::new(7, "tools/list", json!({}));
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["jsonrpc"], "2.0");
        assert_eq!(value["id"], 7);
        assert_eq!(value["method"], "tools/list");
        assert_eq!(value["params"], json!({}));
    }

    #[test]
    fn notification_envelope_has_no_id() {
        let notification = JsonRpcNotification::new("notifications/initialized", json!({}));
        let value = serde_json::to_value(&notification).unwrap();
        assert_eq!(value["jsonrpc"], "2.0");
        assert_eq!(value["method"], "notifications/initialized");
        assert!(value.get("id").is_none());
    }

    #[test]
    fn encode_line_terminates_with_newline_and_is_single_line() {
        let line: String =
            encode_line::<TestError>(&JsonRpcRequest::new(1, "ping", json!({"x": "a\nb"})))
                .unwrap();
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1);
    }

    #[test]
    fn response_id_normalization_accepts_numbers_and_numeric_strings() {
        assert_eq!(normalize_response_id(&json!(42)), Some(42));
        assert_eq!(normalize_response_id(&json!("42")), Some(42));
        assert_eq!(normalize_response_id(&json!(" 42 ")), Some(42));
        assert_eq!(normalize_response_id(&json!("abc")), None);
        assert_eq!(normalize_response_id(&json!(true)), None);
    }

    #[test]
    fn interleaved_typed_reply_ids() {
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
                    replies.push((key, response_to_result::<TestError>(&msg).unwrap()));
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

    #[test]
    fn response_to_result_returns_result_payload() {
        let response = json!({"jsonrpc": "2.0", "id": 1, "result": {"ok": true}});
        assert_eq!(
            response_to_result::<TestError>(&response).unwrap(),
            json!({"ok": true})
        );
    }

    #[test]
    fn response_to_result_defaults_missing_result_to_null() {
        let response = json!({"jsonrpc": "2.0", "id": 1});
        assert_eq!(
            response_to_result::<TestError>(&response).unwrap(),
            Value::Null
        );
    }

    #[test]
    fn response_to_result_maps_error_object() {
        let response = json!({
            "jsonrpc": "2.0", "id": 9,
            "error": {"code": -32601, "message": "Method not found", "data": {"detail": "nope"}}
        });
        assert_eq!(
            response_to_result::<TestError>(&response).unwrap_err(),
            TestError::JsonRpc {
                code: -32601,
                message: "Method not found".into(),
                data: Some(json!({"detail": "nope"})),
            }
        );
    }

    #[test]
    fn jsonrpc_error_from_tolerates_missing_fields() {
        assert_eq!(
            jsonrpc_error_from::<TestError>(&json!({})),
            TestError::JsonRpc {
                code: 0,
                message: "unknown error".into(),
                data: None,
            }
        );
    }

    #[test]
    fn map_method_not_found_only_rewrites_32601() {
        let method = |m: String| TestError::Protocol(format!("unsupported {m}"));
        let not_found = Err(TestError::JsonRpc {
            code: METHOD_NOT_FOUND,
            message: "nope".into(),
            data: None,
        });
        assert_eq!(
            map_method_not_found(not_found, "tools/list", method).unwrap_err(),
            TestError::Protocol("unsupported tools/list".into())
        );
        let other = Err(TestError::JsonRpc {
            code: -32000,
            message: "boom".into(),
            data: None,
        });
        assert!(matches!(
            map_method_not_found(other, "tools/list", method),
            Err(TestError::JsonRpc { code: -32000, .. })
        ));
        assert_eq!(
            map_method_not_found(Ok(json!(1)), "tools/list", method).unwrap(),
            json!(1)
        );
    }
}

#[cfg(test)]
mod tdd_w088_tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    #[derive(Debug, PartialEq)]
    enum Err2 {
        Rpc {
            code: i64,
            message: String,
            data: Option<Value>,
        },
        Proto(String),
        Unsupported(String),
    }

    impl JsonRpcError for Err2 {
        fn json_rpc_error(code: i64, message: String, data: Option<Value>) -> Self {
            Self::Rpc {
                code,
                message,
                data,
            }
        }
        fn protocol_error(message: String) -> Self {
            Self::Proto(message)
        }
        fn is_method_not_found(&self) -> bool {
            matches!(self, Self::Unsupported(_))
                || matches!(
                    self,
                    Self::Rpc {
                        code: METHOD_NOT_FOUND,
                        ..
                    }
                )
        }
    }

    #[test]
    fn encode_line_notification_roundtrips_and_stays_one_line() {
        let line =
            encode_line::<Err2>(&JsonRpcNotification::new("ping", json!({"n": [1, 2]}))).unwrap();
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1);
        let parsed: Value = serde_json::from_str(line.trim_end()).unwrap();
        assert_eq!(
            parsed,
            json!({"jsonrpc": "2.0", "method": "ping", "params": {"n": [1, 2]}})
        );
    }

    #[test]
    fn encode_line_serialize_failure_maps_to_protocol_error() {
        struct Failing;
        impl serde::Serialize for Failing {
            fn serialize<S: serde::Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("boom-encode"))
            }
        }
        assert_eq!(
            encode_line::<Err2>(&Failing).unwrap_err(),
            Err2::Proto("failed to encode JSON-RPC message: boom-encode".into())
        );
    }

    #[test]
    fn normalize_response_id_edge_cases() {
        assert_eq!(normalize_response_id(&json!(0)), Some(0));
        assert_eq!(normalize_response_id(&json!("0")), Some(0));
        assert_eq!(normalize_response_id(&json!("0042")), Some(42));
        assert_eq!(normalize_response_id(&json!(u64::MAX)), Some(u64::MAX));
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
        assert_eq!(normalize_response_id(&json!("  ")), None);
        // Non-number/non-string types never normalise.
        assert_eq!(normalize_response_id(&Value::Null), None);
        assert_eq!(normalize_response_id(&json!([42])), None);
        assert_eq!(normalize_response_id(&json!({"id": 42})), None);
    }

    #[test]
    fn response_to_result_non_object_is_protocol_error() {
        for response in [json!(42), json!("ok"), json!([1]), Value::Null, json!(true)] {
            assert_eq!(
                response_to_result::<Err2>(&response).unwrap_err(),
                Err2::Proto("response is not a JSON object".into()),
                "response {response} must be rejected"
            );
        }
    }

    #[test]
    fn response_to_result_preserves_falsy_and_explicit_null_results() {
        assert_eq!(
            response_to_result::<Err2>(&json!({"id": 1, "result": null})).unwrap(),
            Value::Null
        );
        assert_eq!(
            response_to_result::<Err2>(&json!({"id": 1, "result": false})).unwrap(),
            json!(false)
        );
        assert_eq!(
            response_to_result::<Err2>(&json!({"id": 1, "result": 0})).unwrap(),
            json!(0)
        );
        assert_eq!(
            response_to_result::<Err2>(&json!({"id": 1, "result": ""})).unwrap(),
            json!("")
        );
    }

    #[test]
    fn jsonrpc_error_from_defaults_and_ignores_wrong_typed_fields() {
        // Error present but null / wrong-typed fields fall back to defaults.
        let null_error_response = json!({"jsonrpc": "2.0", "id": 3, "error": null});
        assert_eq!(
            response_to_result::<Err2>(&null_error_response).unwrap_err(),
            Err2::Rpc {
                code: 0,
                message: "unknown error".into(),
                data: None,
            }
        );
        assert_eq!(
            jsonrpc_error_from::<Err2>(&json!({"code": "-32601", "message": 7, "data": [1]})),
            Err2::Rpc {
                code: 0,
                message: "unknown error".into(),
                data: Some(json!([1])),
            }
        );
        // Partial objects keep the field that is present.
        assert_eq!(
            jsonrpc_error_from::<Err2>(&json!({"code": -32099})),
            Err2::Rpc {
                code: -32099,
                message: "unknown error".into(),
                data: None,
            }
        );
        assert_eq!(
            jsonrpc_error_from::<Err2>(&json!({"message": "only message"})),
            Err2::Rpc {
                code: 0,
                message: "only message".into(),
                data: None,
            }
        );
        assert_eq!(
            jsonrpc_error_from::<Err2>(&json!([1, 2])),
            Err2::Rpc {
                code: 0,
                message: "unknown error".into(),
                data: None,
            }
        );
    }

    #[test]
    fn map_method_not_found_rewrites_mapped_form_and_skips_closure_otherwise() {
        let seen: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let map = |m: String| {
            seen.borrow_mut().push(m.clone());
            Err2::Unsupported(m)
        };

        // Already-mapped form also rewrites (idempotence for chained clients).
        let mapped = Err(Err2::Unsupported("tools/list".into()));
        assert_eq!(
            map_method_not_found(mapped, "tools/list", map).unwrap_err(),
            Err2::Unsupported("tools/list".into())
        );
        assert_eq!(*seen.borrow(), vec!["tools/list".to_string()]);

        // Ok and non-not-found errors pass through untouched, closure not called.
        seen.borrow_mut().clear();
        assert_eq!(
            map_method_not_found(Ok(json!({"ok": 1})), "tools/call", map).unwrap(),
            json!({"ok": 1})
        );
        let proto = Err(Err2::Proto("broken pipe".into()));
        assert_eq!(
            map_method_not_found(proto, "tools/call", map).unwrap_err(),
            Err2::Proto("broken pipe".into())
        );
        assert!(seen.borrow().is_empty());
    }
}
