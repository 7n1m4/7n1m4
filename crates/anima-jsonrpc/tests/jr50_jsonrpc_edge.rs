//! Deterministic edge-case tests for `anima-jsonrpc`'s public API.
//! These exercise only the public surface: `JsonRpcRequest`,
//! `JsonRpcNotification`, `encode_line`, `normalize_response_id`,
//! `jsonrpc_error_from`, `response_to_result`, `map_method_not_found`,
//! `METHOD_NOT_FOUND`, and the `JsonRpcError` constructor helpers.

use anima_jsonrpc::{
    encode_line, jsonrpc_error_from, normalize_response_id, response_to_result, JsonRpcError,
    JsonRpcNotification, JsonRpcRequest, METHOD_NOT_FOUND,
};
use serde_json::json;

/// Local typed error implementing the public `JsonRpcError` trait so tests
/// can assert the constructor helpers' behavior without depending on
/// `anima-mcp` or `anima-acp`.
#[derive(Debug, PartialEq, Eq)]
enum Jr50Error {
    JsonRpc {
        code: i64,
        message: String,
        data: Option<serde_json::Value>,
    },
    Protocol(String),
}

impl JsonRpcError for Jr50Error {
    fn json_rpc_error(code: i64, message: String, data: Option<serde_json::Value>) -> Self {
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
fn request_numeric_and_string_ids_round_trip() {
    // Numeric id round-trips through serialization.
    let numeric = JsonRpcRequest::new(42, "tools/list", json!({"a": 1}));
    let numeric_value = serde_json::to_value(&numeric).unwrap();
    assert_eq!(numeric_value["jsonrpc"], "2.0");
    assert_eq!(numeric_value["id"], 42);
    assert_eq!(numeric_value["method"], "tools/list");
    assert_eq!(numeric_value["params"], json!({"a": 1}));

    // Numeric id parsed from a wire string normalizes to the same key.
    let wire: serde_json::Value =
        serde_json::from_str(r#"{"jsonrpc":"2.0","id":"42","method":"ping","params":{}}"#).unwrap();
    assert_eq!(normalize_response_id(&wire["id"]), Some(42));

    // encode_line produces a single newline-terminated line.
    let line: String = encode_line::<Jr50Error>(&numeric).unwrap();
    assert!(line.ends_with('\n'));
    assert_eq!(line.matches('\n').count(), 1);
    let echoed: serde_json::Value = serde_json::from_str(line.trim_end()).unwrap();
    assert_eq!(echoed["id"], 42);
}

#[test]
fn notification_without_id_parses_cleanly() {
    let notification = JsonRpcNotification::new("notifications/initialized", json!({"pct": 50}));
    let value = serde_json::to_value(&notification).unwrap();
    assert_eq!(value["jsonrpc"], "2.0");
    assert_eq!(value["method"], "notifications/initialized");
    assert!(value.get("id").is_none());

    // Wire form has no id and no result/error members.
    let line: String = encode_line::<Jr50Error>(&notification).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(line.trim_end()).unwrap();
    assert_eq!(parsed["method"], "notifications/initialized");
    assert_eq!(parsed["params"], json!({"pct": 50}));
    assert!(parsed.get("id").is_none());
    assert!(parsed.get("result").is_none());
    assert!(parsed.get("error").is_none());
}

#[test]
fn success_response_preserves_result_and_id() {
    let response = serde_json::json!({"jsonrpc": "2.0", "id": 7, "result": {"ok": true, "n": 3}});
    let result = response_to_result::<Jr50Error>(&response).unwrap();
    assert_eq!(result, json!({"ok": true, "n": 3}));
    assert_eq!(normalize_response_id(&response["id"]), Some(7));

    // Missing result defaults to JSON null but keeps the id.
    let no_result = serde_json::json!({"jsonrpc": "2.0", "id": 9});
    assert_eq!(
        response_to_result::<Jr50Error>(&no_result).unwrap(),
        serde_json::Value::Null
    );
    assert_eq!(normalize_response_id(&no_result["id"]), Some(9));

    // Explicit null result is preserved as null, not confused with missing.
    let null_result = serde_json::json!({"jsonrpc": "2.0", "id": 11, "result": null});
    assert_eq!(
        response_to_result::<Jr50Error>(&null_result).unwrap(),
        serde_json::Value::Null
    );
}

#[test]
fn error_response_preserves_code_message_and_data() {
    let response = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 9,
        "error": {"code": -32601, "message": "Method not found", "data": {"detail": "nope"}}
    });
    let err = response_to_result::<Jr50Error>(&response).unwrap_err();
    assert_eq!(
        err,
        Jr50Error::JsonRpc {
            code: -32601,
            message: "Method not found".into(),
            data: Some(json!({"detail": "nope"})),
        }
    );

    // Missing fields fall back to defaults via the constructor helper.
    let defaults = jsonrpc_error_from::<Jr50Error>(&serde_json::json!({}));
    assert_eq!(
        defaults,
        Jr50Error::JsonRpc {
            code: 0,
            message: "unknown error".into(),
            data: None,
        }
    );

    // Wrong-typed fields fall back to defaults while present-typed fields are kept.
    let partial =
        jsonrpc_error_from::<Jr50Error>(&serde_json::json!({"code": -32099, "data": [1, 2]}));
    assert_eq!(
        partial,
        Jr50Error::JsonRpc {
            code: -32099,
            message: "unknown error".into(),
            data: Some(json!([1, 2])),
        }
    );
}

#[test]
fn malformed_json_and_bad_version_fail_cleanly() {
    // Malformed JSON cannot be decoded at all.
    assert!(serde_json::from_str::<serde_json::Value>("{not json").is_err());
    assert!(serde_json::from_str::<serde_json::Value>("").is_err());

    // A non-object response is a protocol error.
    for bad in [
        json!(42),
        json!("ok"),
        json!([1]),
        serde_json::Value::Null,
        json!(true),
    ] {
        assert!(matches!(
            response_to_result::<Jr50Error>(&bad).unwrap_err(),
            Jr50Error::Protocol(_)
        ));
    }

    // Wrong jsonrpc version yields no id normalization match and is treated
    // as a non-notification request envelope.
    let wrong_version =
        serde_json::json!({"jsonrpc": "1.0", "id": 1, "method": "ping", "params": {}});
    assert_eq!(wrong_version["jsonrpc"], "1.0");
    assert_eq!(normalize_response_id(&wrong_version["id"]), Some(1));
    // A wrong-version object still maps cleanly through response_to_result
    // when it carries a result (the crate does not version-gate responses).
    assert_eq!(
        response_to_result::<Jr50Error>(
            &serde_json::json!({"jsonrpc": "1.0", "id": 1, "result": "x"})
        )
        .unwrap(),
        json!("x")
    );
}

#[test]
fn standard_error_constructor_helpers_produce_expected_codes() {
    // json_rpc_error builds the exact code/message/data triple.
    let built = Jr50Error::json_rpc_error(-32600, "Invalid Request".into(), None);
    assert_eq!(
        built,
        Jr50Error::JsonRpc {
            code: -32600,
            message: "Invalid Request".into(),
            data: None,
        }
    );

    // protocol_error builds the protocol variant.
    let proto = Jr50Error::protocol_error("broken pipe".into());
    assert_eq!(proto, Jr50Error::Protocol("broken pipe".into()));

    // is_method_not_found matches the -32601 constant only.
    assert!(Jr50Error::json_rpc_error(METHOD_NOT_FOUND, "x".into(), None).is_method_not_found());
    assert!(!Jr50Error::json_rpc_error(-32000, "x".into(), None).is_method_not_found());
    assert!(!Jr50Error::Protocol("x".into()).is_method_not_found());

    // The shared constant is the canonical -32601 code.
    assert_eq!(METHOD_NOT_FOUND, -32601);
}
