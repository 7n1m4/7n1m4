// SPDX-License-Identifier: MIT

//! Integration tests for ACP wire types in `crates/anima-acp/src/types.rs`.
//!
//! Exercises only public exports: serde deserialization for the wire types
//! that carry it, optional/default field handling, construction of the
//! non-serde session/agent/prompt/update/permission types, and invalid JSON
//! rejection.

use anima_acp::*;
use serde_json::json;

#[test]
fn tool_kind_and_call_status_deserialize_snake_case_and_lenient_unknown() {
    // Known values deserialize from snake_case wire strings.
    assert_eq!(
        serde_json::from_value::<ToolKind>(json!("read")).unwrap(),
        ToolKind::Read
    );
    assert_eq!(
        serde_json::from_value::<ToolKind>(json!("switch_mode")).unwrap(),
        ToolKind::SwitchMode
    );
    assert_eq!(
        serde_json::from_value::<ToolCallStatus>(json!("in_progress")).unwrap(),
        ToolCallStatus::InProgress
    );
    assert_eq!(
        serde_json::from_value::<ToolCallStatus>(json!("failed")).unwrap(),
        ToolCallStatus::Failed
    );

    // Unknown enum values are preserved as Other, never rejected.
    assert_eq!(
        serde_json::from_value::<ToolKind>(json!("teleport")).unwrap(),
        ToolKind::Other
    );
    assert_eq!(
        serde_json::from_value::<ToolCallStatus>(json!("paused")).unwrap(),
        ToolCallStatus::Other
    );
}

#[test]
fn tool_call_deserializes_camelcase_optional_defaults_and_rejects_bad_types() {
    let tc: ToolCall = serde_json::from_value(json!({
        "toolCallId": "call-1",
        "title": "Read file",
        "name": "read_file",
        "kind": "read",
        "status": "in_progress",
        "content": [{"type": "text", "text": "hi"}],
        "rawInput": {"path": "/tmp/x"},
        "rawOutput": null,
        "brandNewField": [1, 2, 3]
    }))
    .unwrap();
    assert_eq!(tc.tool_call_id, "call-1");
    assert_eq!(tc.title, "Read file");
    assert_eq!(tc.name.as_deref(), Some("read_file"));
    assert_eq!(tc.kind, Some(ToolKind::Read));
    assert_eq!(tc.status, Some(ToolCallStatus::InProgress));
    assert_eq!(tc.content.len(), 1);
    assert_eq!(tc.content[0]["type"], "text");
    assert_eq!(tc.raw_input, Some(json!({"path": "/tmp/x"})));
    assert_eq!(tc.raw_output, None);

    // Missing fields default (tool_call_id defaults to empty).
    let empty: ToolCall = serde_json::from_value(json!({})).unwrap();
    assert_eq!(empty, ToolCall::default());
    assert!(empty.tool_call_id.is_empty());
    assert!(empty.content.is_empty());

    // Wrong type for a string field is rejected.
    assert!(serde_json::from_value::<ToolCall>(json!({
        "toolCallId": 42
    }))
    .is_err());
    assert!(serde_json::from_value::<ToolCall>(json!({
        "toolCallId": "c1",
        "status": 7
    }))
    .is_err());
}

#[test]
fn tool_call_update_all_fields_optional_and_default() {
    let upd: ToolCallUpdate = serde_json::from_value(json!({
        "toolCallId": "c9",
        "status": "completed",
        "title": "Updated title"
    }))
    .unwrap();
    assert_eq!(upd.tool_call_id, "c9");
    assert_eq!(upd.status, Some(ToolCallStatus::Completed));
    assert_eq!(upd.title.as_deref(), Some("Updated title"));
    assert_eq!(upd.name, None);
    assert_eq!(upd.kind, None);
    assert_eq!(upd.content, None);
    assert_eq!(upd.raw_input, None);
    assert_eq!(upd.raw_output, None);

    // Empty object still defaults every field.
    let empty: ToolCallUpdate = serde_json::from_value(json!({})).unwrap();
    assert_eq!(empty, ToolCallUpdate::default());
    assert!(empty.tool_call_id.is_empty());

    // Wrong type for tool_call_id is rejected.
    assert!(serde_json::from_value::<ToolCallUpdate>(json!({
        "toolCallId": true
    }))
    .is_err());
}

#[test]
fn session_agent_prompt_wire_types_construct_and_default() {
    // SessionSummary: session_id/cwd required; title/updated_at optional.
    let summary = SessionSummary {
        session_id: "sess-1".to_string(),
        cwd: "/workspace".to_string(),
        title: Some("My session".to_string()),
        updated_at: Some("2026-12-16T00:00:00Z".to_string()),
        additional_directories: vec!["/root".to_string()],
        raw: json!({"extra": true}),
    };
    assert_eq!(summary.session_id, "sess-1");
    assert_eq!(summary.cwd, "/workspace");
    assert_eq!(summary.title, Some("My session".to_string()));
    assert_eq!(summary.updated_at, Some("2026-12-16T00:00:00Z".to_string()));
    assert_eq!(summary.additional_directories, vec!["/root".to_string()]);
    assert_eq!(summary.raw, json!({"extra": true}));

    // Implementation: name/version required; title optional.
    let impl_ = Implementation {
        name: "agent-x".to_string(),
        title: Some("Agent X".to_string()),
        version: "1.0.0".to_string(),
    };
    assert_eq!(impl_.name, "agent-x");
    assert_eq!(impl_.title, Some("Agent X".to_string()));
    assert_eq!(impl_.version, "1.0.0".to_string());

    // PromptResult.
    let result = PromptResult {
        session_id: "sess-1".to_string(),
        stop_reason: StopReason::MaxTokens,
        final_text: "done".to_string(),
        updates: vec![],
    };
    assert_eq!(result.session_id, "sess-1");
    assert_eq!(result.stop_reason, StopReason::MaxTokens);
    assert_eq!(result.final_text, "done");
    assert!(result.updates.is_empty());

    // AgentCapabilities with nested typed capabilities and raw passthrough.
    let caps = AgentCapabilities {
        load_session: Some(true),
        prompt: Some(PromptCapabilities {
            image: Some(true),
            audio: None,
            embedded_context: Some(false),
        }),
        mcp: Some(McpCapabilities {
            http: Some(true),
            sse: None,
        }),
        session: Some(SessionCapabilities {
            list: true,
            delete: false,
            resume: true,
            close: true,
            additional_directories: false,
        }),
        raw: json!({"custom": "value"}),
    };
    assert_eq!(caps.load_session, Some(true));
    assert_eq!(
        caps.prompt,
        Some(PromptCapabilities {
            image: Some(true),
            audio: None,
            embedded_context: Some(false),
        })
    );
    assert_eq!(
        caps.mcp,
        Some(McpCapabilities {
            http: Some(true),
            sse: None,
        })
    );
    assert_eq!(
        caps.session,
        Some(SessionCapabilities {
            list: true,
            delete: false,
            resume: true,
            close: true,
            additional_directories: false,
        })
    );
    assert_eq!(caps.raw, json!({"custom": "value"}));

    // Defaults: Option fields None, bools false, Vec empty, raw null.
    assert_eq!(AgentCapabilities::default().load_session, None);
    assert_eq!(AgentCapabilities::default().prompt, None);
    assert_eq!(AgentCapabilities::default().mcp, None);
    assert_eq!(AgentCapabilities::default().session, None);
    assert_eq!(AgentCapabilities::default().raw, json!(null));
    assert_eq!(PromptCapabilities::default().image, None);
    assert_eq!(PromptCapabilities::default().audio, None);
    assert_eq!(PromptCapabilities::default().embedded_context, None);
    assert_eq!(McpCapabilities::default().http, None);
    assert_eq!(McpCapabilities::default().sse, None);
    assert!(!SessionCapabilities::default().list);
    assert!(!SessionCapabilities::default().delete);
    assert!(!SessionCapabilities::default().resume);
    assert!(!SessionCapabilities::default().close);
    assert!(!SessionCapabilities::default().additional_directories);

    // SessionSetupResult: session_id required; modes/config_options optional.
    let setup = SessionSetupResult {
        session_id: "sess-1".to_string(),
        modes: Some(SessionModeState {
            current_mode_id: "edit".to_string(),
            available_modes: vec![SessionMode {
                id: "edit".to_string(),
                name: "Edit mode".to_string(),
                description: Some("edit files".to_string()),
            }],
        }),
        config_options: Some(vec![json!({"id": "theme", "value": "dark"})]),
        updates: vec![],
        raw: json!({"server": "x"}),
    };
    assert_eq!(setup.session_id, "sess-1");
    assert_eq!(setup.modes.as_ref().unwrap().current_mode_id, "edit");
    assert_eq!(setup.config_options.as_ref().unwrap().len(), 1);
    assert_eq!(setup.raw, json!({"server": "x"}));

    // SetSessionConfigOptionResult.
    let set_result = SetSessionConfigOptionResult {
        config_options: vec![json!({"id": "theme"})],
        raw: json!({"ok": true}),
    };
    assert_eq!(set_result.config_options.len(), 1);
    assert_eq!(set_result.raw, json!({"ok": true}));
}

#[test]
fn permission_wire_types_construct_and_display() {
    // PermissionPolicy: default is Prompt; as_str and Display match wire strings.
    assert_eq!(PermissionPolicy::default(), PermissionPolicy::Prompt);
    assert_eq!(PermissionPolicy::Prompt.as_str(), "prompt");
    assert_eq!(PermissionPolicy::AutoRead.as_str(), "auto-read");
    assert_eq!(PermissionPolicy::AutoAll.as_str(), "auto-all");
    assert_eq!(format!("{}", PermissionPolicy::Prompt), "prompt");
    assert_eq!(format!("{}", PermissionPolicy::AutoRead), "auto-read");
    assert_eq!(format!("{}", PermissionPolicy::AutoAll), "auto-all");

    // PromptDecision variants are distinct.
    assert_ne!(PromptDecision::AllowOnce, PromptDecision::AllowSession);
    assert_ne!(PromptDecision::AllowOnce, PromptDecision::Reject);
    assert_ne!(PromptDecision::AllowSession, PromptDecision::Reject);

    // PermissionOption: option_id/name required; kind is a free string.
    let option = PermissionOption {
        option_id: "opt-1".to_string(),
        name: "Allow once".to_string(),
        kind: "allow_once".to_string(),
    };
    assert_eq!(option.option_id, "opt-1");
    assert_eq!(option.name, "Allow once");
    assert_eq!(option.kind, "allow_once");

    // PermissionRequest: request_id/session_id/tool_call/options.
    let request = PermissionRequest {
        request_id: "req-42".to_string(),
        session_id: "sess-1".to_string(),
        tool_call: json!({"toolCallId": "c1", "title": "x"}),
        options: vec![option.clone()],
    };
    assert_eq!(request.request_id, "req-42");
    assert_eq!(request.session_id, "sess-1");
    assert_eq!(request.tool_call, json!({"toolCallId": "c1", "title": "x"}));
    assert_eq!(request.options.len(), 1);
    assert_eq!(request.options[0], option);

    // CloseSessionResult / DeleteSessionResult: acknowledged vs refused.
    let acked = CloseSessionResult::AgentAcknowledged;
    let refused = CloseSessionResult::AgentRefused("method not found".to_string());
    assert_ne!(acked, refused);
    assert_eq!(
        refused,
        CloseSessionResult::AgentRefused("method not found".to_string())
    );

    let del_acked = DeleteSessionResult::AgentAcknowledged;
    let del_refused = DeleteSessionResult::AgentRefused("error".to_string());
    assert_ne!(del_acked, del_refused);
}

#[test]
fn content_block_session_update_config_value_shapes() {
    // ContentBlock text vs other.
    let text = ContentBlock::Text {
        text: "hello".to_string(),
    };
    let img = ContentBlock::Other {
        block_type: "image".to_string(),
        raw: json!({"type": "image", "data": "AA=="}),
    };
    assert_ne!(text, img);
    assert_eq!(
        text,
        ContentBlock::Text {
            text: "hello".to_string()
        }
    );
    match &img {
        ContentBlock::Other { raw, .. } => {
            assert_eq!(*raw, json!({"type": "image", "data": "AA=="}))
        }
        ContentBlock::Text { .. } => panic!("expected Other variant"),
    }

    // ContentChunk: content + optional message_id.
    let chunk = ContentChunk {
        content: text,
        message_id: Some("m1".to_string()),
    };
    assert_eq!(chunk.message_id, Some("m1".to_string()));
    let chunk_no_id = ContentChunk {
        content: img,
        message_id: None,
    };
    assert_eq!(chunk_no_id.message_id, None);

    // SessionUpdate: update_kind tags and agent_text extraction.
    let agent_chunk = SessionUpdate::AgentMessageChunk(ContentChunk {
        content: ContentBlock::Text {
            text: "partial".to_string(),
        },
        message_id: Some("m1".to_string()),
    });
    assert_eq!(agent_chunk.update_kind(), "agent_message_chunk");
    assert_eq!(agent_chunk.agent_text(), Some("partial"));

    let other_update = SessionUpdate::Other {
        update: "future_kind".to_string(),
        raw: json!({"sessionUpdate": "future_kind", "x": 1}),
    };
    assert_eq!(other_update.update_kind(), "future_kind");
    assert_eq!(other_update.agent_text(), None);

    // SessionConfigValue: ValueId vs Boolean are distinct payloads.
    assert_ne!(
        SessionConfigValue::ValueId("model-x".to_string()),
        SessionConfigValue::Boolean(true)
    );
    assert_eq!(
        SessionConfigValue::ValueId("model-x".to_string()),
        SessionConfigValue::ValueId("model-x".to_string())
    );
    assert_eq!(
        SessionConfigValue::Boolean(false),
        SessionConfigValue::Boolean(false)
    );
}
