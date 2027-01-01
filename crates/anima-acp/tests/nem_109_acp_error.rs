// SPDX-License-Identifier: MIT

//! Integration tests for edge cases of [`crate::AcpError`].
//!
//! Covers Display/Debug formatting, error code/variant mapping, constructor
//! ("From") conversions, and non-empty diagnostic messages.

use std::time::Duration;

use anima_acp::{AcpError, JSONRPC_METHOD_NOT_FOUND, JSONRPC_RESOURCE_NOT_FOUND};
use anima_jsonrpc::JsonRpcError as _;
use std::error::Error as _;

#[test]
fn debug_formatting_is_non_empty_and_informative_for_every_variant() {
    let cases: Vec<(AcpError, &'static str)> = vec![
        (AcpError::Transport("broken pipe".into()), "broken pipe"),
        (AcpError::Closed, "Closed"),
        (
            AcpError::Unsupported {
                method: "fs/read".into(),
            },
            "fs/read",
        ),
        (AcpError::SessionNotFound("sess-1".into()), "sess-1"),
        (
            AcpError::JsonRpc {
                code: -32002,
                message: "gone".into(),
                data: Some(serde_json::json!({"id": 1})),
            },
            "-32002",
        ),
        (
            AcpError::Timeout {
                method: "session/prompt".into(),
                timeout: Duration::from_secs(3),
            },
            "session/prompt",
        ),
        (AcpError::Protocol("bad frame".into()), "bad frame"),
        (AcpError::PromptInProgress("sess-1".into()), "sess-1"),
        (AcpError::UnknownPermissionRequest("p-7".into()), "p-7"),
        (
            AcpError::Spawn(std::io::Error::from_raw_os_error(2)),
            "code: 2",
        ),
    ];
    for (err, needle) in cases {
        let debug = format!("{err:?}");
        assert!(!debug.is_empty(), "Debug must be non-empty for {err}");
        assert!(
            debug.contains(needle),
            "Debug for {err:?} should contain {needle:?}, got {debug}"
        );
    }
}

#[test]
fn display_messages_are_non_empty_for_every_variant() {
    let cases: Vec<AcpError> = vec![
        AcpError::Transport("".into()),
        AcpError::Closed,
        AcpError::Unsupported { method: "".into() },
        AcpError::SessionNotFound("".into()),
        AcpError::JsonRpc {
            code: 0,
            message: "".into(),
            data: None,
        },
        AcpError::Timeout {
            method: "".into(),
            timeout: Duration::ZERO,
        },
        AcpError::Protocol("".into()),
        AcpError::PromptInProgress("".into()),
        AcpError::UnknownPermissionRequest("".into()),
        AcpError::Spawn(std::io::Error::from_raw_os_error(2)),
    ];
    for err in cases {
        let displayed = err.to_string();
        assert!(
            !displayed.is_empty(),
            "Display must be non-empty for {err:?}, got {displayed:?}"
        );
    }
}

#[test]
fn is_method_not_found_edge_codes_and_variants() {
    // -32601 with non-None data is still method-not-found.
    let with_data = AcpError::JsonRpc {
        code: JSONRPC_METHOD_NOT_FOUND,
        message: "missing".into(),
        data: Some(serde_json::json!({"detail": "x"})),
    };
    assert!(with_data.is_method_not_found());

    // -32002 resource-not-found is NOT method-not-found.
    let not_found = AcpError::JsonRpc {
        code: JSONRPC_RESOURCE_NOT_FOUND,
        message: "gone".into(),
        data: None,
    };
    assert!(!not_found.is_method_not_found());

    // Other JSON-RPC codes are not method-not-found.
    for code in [-32600, -32602, -32603, -32700, 0, 1] {
        let err = AcpError::JsonRpc {
            code,
            message: "msg".into(),
            data: None,
        };
        assert!(!err.is_method_not_found(), "code {code} should not match");
    }

    // Unsupported is always method-not-found regardless of method string.
    for method in ["", "fs/read", "session/new", "initialize"] {
        let err = AcpError::Unsupported {
            method: method.to_string(),
        };
        assert!(
            err.is_method_not_found(),
            "Unsupported({method}) should match"
        );
    }

    // All other variants are not method-not-found.
    for err in [
        AcpError::Closed,
        AcpError::SessionNotFound("s".into()),
        AcpError::Protocol("p".into()),
        AcpError::PromptInProgress("s".into()),
        AcpError::UnknownPermissionRequest("p".into()),
        AcpError::Transport("t".into()),
        AcpError::Timeout {
            method: "m".into(),
            timeout: Duration::ZERO,
        },
    ] {
        assert!(!err.is_method_not_found(), "{err:?} should not match");
    }
}

#[test]
fn json_rpc_error_and_protocol_error_constructors_preserve_fields() {
    // json_rpc_error with Some data round-trips.
    let with_data = AcpError::json_rpc_error(
        -32601,
        "method missing".into(),
        Some(serde_json::json!({"key": "val"})),
    );
    match with_data {
        AcpError::JsonRpc {
            code,
            message,
            data,
        } => {
            assert_eq!(code, -32601);
            assert_eq!(message, "method missing");
            assert_eq!(data, Some(serde_json::json!({"key": "val"})));
        }
        other => panic!("expected JsonRpc, got {other:?}"),
    }

    // json_rpc_error with None data round-trips.
    let without_data = AcpError::json_rpc_error(-32002, "gone".into(), None);
    match without_data {
        AcpError::JsonRpc {
            code,
            message,
            data,
        } => {
            assert_eq!(code, -32002);
            assert_eq!(message, "gone");
            assert_eq!(data, None);
        }
        other => panic!("expected JsonRpc, got {other:?}"),
    }

    // protocol_error maps to Protocol variant preserving message.
    let proto = AcpError::protocol_error("missing sessionId".into());
    match proto {
        AcpError::Protocol(message) => assert_eq!(message, "missing sessionId"),
        other => panic!("expected Protocol, got {other:?}"),
    }
}

#[test]
fn spawn_source_chain_present_others_absent() {
    let io = std::io::Error::from_raw_os_error(2);
    let expected = io.to_string();
    let err = AcpError::Spawn(io);
    assert_eq!(
        err.to_string(),
        format!("failed to spawn ACP agent: {expected}")
    );
    let src = err.source().expect("Spawn must expose io source");
    assert_eq!(src.to_string(), expected);

    // Variants without #[source] have no source chain.
    assert!(AcpError::Closed.source().is_none());
    assert!(AcpError::Transport("x".into()).source().is_none());
    assert!(AcpError::Unsupported { method: "m".into() }
        .source()
        .is_none());
    assert!(AcpError::SessionNotFound("s".into()).source().is_none());
    assert!(AcpError::JsonRpc {
        code: 0,
        message: "m".into(),
        data: None,
    }
    .source()
    .is_none());
    assert!(AcpError::Timeout {
        method: "m".into(),
        timeout: Duration::ZERO,
    }
    .source()
    .is_none());
    assert!(AcpError::Protocol("p".into()).source().is_none());
    assert!(AcpError::PromptInProgress("s".into()).source().is_none());
    assert!(AcpError::UnknownPermissionRequest("p".into())
        .source()
        .is_none());
}

#[test]
fn debug_and_display_contain_method_session_and_timeout_fields() {
    // Timeout carries method and human-readable duration in both Display and Debug.
    let timeout = AcpError::Timeout {
        method: "session/prompt".into(),
        timeout: Duration::from_millis(250),
    };
    let display = timeout.to_string();
    let debug = format!("{timeout:?}");
    assert!(display.contains("session/prompt"));
    assert!(debug.contains("session/prompt"));
    assert!(display.contains("250ms"));
    assert!(debug.contains("250ms"));

    // Unsupported carries method name.
    let unsupported = AcpError::Unsupported {
        method: "fs/read".into(),
    };
    assert!(unsupported.to_string().contains("`fs/read`"));
    assert!(format!("{unsupported:?}").contains("fs/read"));

    // SessionNotFound / PromptInProgress / UnknownPermissionRequest carry ids.
    assert!(AcpError::SessionNotFound("sess-9".into())
        .to_string()
        .contains("sess-9"));
    assert!(AcpError::PromptInProgress("sess-1".into())
        .to_string()
        .contains("sess-1"));
    assert!(AcpError::UnknownPermissionRequest("p-7".into())
        .to_string()
        .contains("p-7"));
}
