// SPDX-License-Identifier: MIT

//! Error type for the ACP client.

use std::time::Duration;

use thiserror::Error;

/// JSON-RPC 2.0 error code for "method not found".
pub const JSONRPC_METHOD_NOT_FOUND: i64 = anima_jsonrpc::METHOD_NOT_FOUND;

/// ACP-specific error code for "resource not found" (see `ErrorCode` in the
/// SDK schema). ACP has no session-specific not-found code; session-scoped
/// RPCs treat this as [`AcpError::SessionNotFound`].
pub const JSONRPC_RESOURCE_NOT_FOUND: i64 = -32002;

/// Errors returned by [`crate::AcpAgentClient`].
#[derive(Debug, Error)]
pub enum AcpError {
    /// The agent process could not be spawned (missing binary, permission
    /// denied, …). The inner error is the OS spawn failure.
    #[error("failed to spawn ACP agent: {0}")]
    Spawn(#[source] std::io::Error),

    /// An I/O failure while writing to the agent's stdin or while the
    /// background reader thread was draining the agent's stdout/stderr.
    #[error("ACP transport error: {0}")]
    Transport(String),

    /// The agent closed the connection (stdout hit EOF) or died while a
    /// request was in flight. All pending requests are resolved with this
    /// error instead of blocking until the timeout.
    #[error("ACP transport closed: the agent closed its output stream or exited")]
    Closed,

    /// The agent answered with a JSON-RPC error for a method it does not
    /// implement (`-32601` method not found). Distinct from
    /// [`AcpError::JsonRpc`] so callers can feature-detect agent support
    /// without string matching.
    #[error("ACP agent does not support `{method}` (method not found, JSON-RPC -32601)")]
    Unsupported {
        /// The method the agent did not implement.
        method: String,
    },

    /// The agent reported that the session does not exist — ACP has no
    /// session-specific not-found code, so session-scoped RPCs map the
    /// documented `-32002` "resource not found" (`ErrorCode` in the SDK
    /// schema) onto this variant. The inner string is the session id the
    /// caller asked about.
    #[error("session not found: {0}")]
    SessionNotFound(String),

    /// The agent answered a request with a JSON-RPC 2.0 error object.
    #[error("JSON-RPC error {code}: {message}")]
    JsonRpc {
        /// Agent-supplied error code (e.g. `-32601` method not found).
        code: i64,
        /// Agent-supplied error message.
        message: String,
        /// Optional agent-supplied error data, preserved verbatim.
        data: Option<serde_json::Value>,
    },

    /// No response arrived within the configured timeout.
    #[error("timed out after {timeout:?} waiting for response to `{method}`")]
    Timeout {
        /// The JSON-RPC method that timed out.
        method: String,
        /// The timeout that was exceeded.
        timeout: Duration,
    },

    /// The peer sent something that is valid JSON but not valid for the
    /// JSON-RPC 2.0 / ACP protocol as used by this client (e.g. a `session/new`
    /// response without a string `sessionId`).
    #[error("ACP protocol violation: {0}")]
    Protocol(String),

    /// A prompt was requested for a session that already has a prompt turn in
    /// flight. Only one outstanding `session/prompt` per session is supported;
    /// wait for the current turn to finish (or [`crate::AcpAgentClient::cancel`]
    /// it) before sending the next.
    #[error("a prompt is already in progress for session `{0}`")]
    PromptInProgress(String),

    /// No pending permission request with the given id — either it was never
    /// enqueued, it was already answered, or the enqueue queue was full and
    /// the request was rejected without reaching the user.
    #[error("no pending permission request with id `{0}`")]
    UnknownPermissionRequest(String),
}

impl AcpError {
    /// Returns `true` for a JSON-RPC `-32601` (method not found) error.
    /// Recognises both the raw [`AcpError::JsonRpc`] form and the mapped
    /// [`AcpError::Unsupported`] form.
    pub fn is_method_not_found(&self) -> bool {
        matches!(
            self,
            AcpError::JsonRpc {
                code: JSONRPC_METHOD_NOT_FOUND,
                ..
            } | AcpError::Unsupported { .. }
        )
    }
}

impl anima_jsonrpc::JsonRpcError for AcpError {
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
        AcpError::is_method_not_found(self)
    }
}

#[cfg(test)]
mod tdd_w103_tests {
    use super::*;
    use anima_jsonrpc::JsonRpcError as _;
    use std::error::Error as _;

    #[test]
    fn error_code_constants_have_concrete_values() {
        assert_eq!(JSONRPC_METHOD_NOT_FOUND, -32601);
        assert_eq!(JSONRPC_RESOURCE_NOT_FOUND, -32002);
    }

    #[test]
    fn is_method_not_found_recognises_raw_and_mapped_forms() {
        let raw = AcpError::JsonRpc {
            code: JSONRPC_METHOD_NOT_FOUND,
            message: "nope".into(),
            data: None,
        };
        assert!(raw.is_method_not_found());
        assert!(<AcpError as anima_jsonrpc::JsonRpcError>::is_method_not_found(&raw));
        let mapped = AcpError::Unsupported {
            method: "session/new".into(),
        };
        assert!(mapped.is_method_not_found());
    }

    #[test]
    fn is_method_not_found_rejects_other_codes_and_variants() {
        for err in [
            AcpError::JsonRpc {
                code: -32600,
                message: "invalid request".into(),
                data: Some(serde_json::json!(1)),
            },
            AcpError::JsonRpc {
                code: JSONRPC_RESOURCE_NOT_FOUND,
                message: "gone".into(),
                data: None,
            },
            AcpError::Closed,
            AcpError::SessionNotFound("s1".into()),
            AcpError::Protocol("bad".into()),
        ] {
            assert!(!err.is_method_not_found(), "{err:?}");
        }
    }

    #[test]
    fn json_rpc_error_constructor_preserves_fields_and_display() {
        let err = AcpError::json_rpc_error(
            -32002,
            "resource gone".into(),
            Some(serde_json::json!({"id": "s1"})),
        );
        match &err {
            AcpError::JsonRpc {
                code,
                message,
                data,
            } => {
                assert_eq!(*code, -32002);
                assert_eq!(message, "resource gone");
                assert_eq!(data, &Some(serde_json::json!({"id": "s1"})));
            }
            other => panic!("expected JsonRpc, got {other:?}"),
        }
        assert_eq!(err.to_string(), "JSON-RPC error -32002: resource gone");
        assert!(!err.is_method_not_found());
    }

    #[test]
    fn protocol_error_constructor_maps_to_protocol_variant() {
        let err = AcpError::protocol_error("missing sessionId".into());
        assert!(matches!(&err, AcpError::Protocol(m) if m == "missing sessionId"));
        assert_eq!(
            err.to_string(),
            "ACP protocol violation: missing sessionId"
        );
        assert!(!err.is_method_not_found());
    }

    #[test]
    fn display_strings_are_concrete_for_each_variant() {
        assert_eq!(
            AcpError::Closed.to_string(),
            "ACP transport closed: the agent closed its output stream or exited"
        );
        assert_eq!(
            AcpError::Unsupported {
                method: "fs/read".into()
            }
            .to_string(),
            "ACP agent does not support `fs/read` (method not found, JSON-RPC -32601)"
        );
        assert_eq!(
            AcpError::SessionNotFound("sess-9".into()).to_string(),
            "session not found: sess-9"
        );
        assert_eq!(
            AcpError::Timeout {
                method: "session/prompt".into(),
                timeout: Duration::from_millis(250),
            }
            .to_string(),
            "timed out after 250ms waiting for response to `session/prompt`"
        );
        assert_eq!(
            AcpError::PromptInProgress("sess-1".into()).to_string(),
            "a prompt is already in progress for session `sess-1`"
        );
        assert_eq!(
            AcpError::UnknownPermissionRequest("p-7".into()).to_string(),
            "no pending permission request with id `p-7`"
        );
        assert_eq!(
            AcpError::Transport("pipe broken".into()).to_string(),
            "ACP transport error: pipe broken"
        );
    }

    #[test]
    fn spawn_variant_display_and_source() {
        let io = std::io::Error::from_raw_os_error(2);
        let expected = io.to_string();
        let err = AcpError::Spawn(io);
        assert_eq!(err.to_string(), format!("failed to spawn ACP agent: {expected}"));
        let src = err.source().expect("Spawn must expose io source");
        assert_eq!(src.to_string(), expected);
        assert!(!err.is_method_not_found());
        // Non-spawn variants without #[source] have no source chain.
        assert!(AcpError::Closed.source().is_none());
        assert!(AcpError::Transport("x".into()).source().is_none());
    }

    #[test]
    fn json_rpc_error_with_method_not_found_code_via_trait_is_detected() {
        let err = AcpError::json_rpc_error(JSONRPC_METHOD_NOT_FOUND, "method missing".into(), None);
        assert!(err.is_method_not_found());
        assert_eq!(err.to_string(), "JSON-RPC error -32601: method missing");
    }
}
