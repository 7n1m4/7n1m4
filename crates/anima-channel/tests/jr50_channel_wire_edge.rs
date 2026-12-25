// SPDX-License-Identifier: MIT

//! Edge-case wire conformance tests for the `anima-channel` gateway protocol.
//!
//! Covers RPC request/response envelopes, event envelopes, invalid frames,
//! auth handshake messages, and optional/empty payload fields. These are
//! deterministic, self-contained JSON serde checks against the public wire
//! types in `crate::wire`.

use anima_channel::wire::{
    EmotionTagData, EventPayload, EventTopic, GatewayClientFrame, GatewayEvent, GatewayServerFrame,
    HeartbeatData, HeartbeatKind, LipSyncRmsData, RpcErrorObject,
};
use anima_types::CueKind;
use serde_json::json;

#[test]
fn chat_reports_the_first_invalid_descriptor_and_checks_metadata_before_base64() {
    use anima_channel::wire::ChatSendRequest;
    use base64::Engine as _;

    let oversized = base64::engine::general_purpose::STANDARD.encode(vec![
        0;
        anima_types::CHAT_ATTACHMENT_MAX_BYTES
            + 1
    ]);
    for (first, expected) in [
        (
            json!({"mimeType": "application/pdf", "data": "!"}),
            "unsupported attachment MIME type",
        ),
        (
            json!({"mimeType": "image/png", "fileName": "é".repeat(129), "data": "!"}),
            "attachment file name too long",
        ),
        (
            json!({"mimeType": "image/png", "url": "x".repeat(2049), "data": "!"}),
            "attachment URL too long",
        ),
        (
            json!({"mimeType": "image/png", "data": oversized}),
            "attachment too large",
        ),
    ] {
        let wire: ChatSendRequest = serde_json::from_value(json!({
            "sessionId": "chat", "content": "look",
            "attachments": [first, {"mimeType": "image/tiff", "data": "!"}]
        }))
        .unwrap();
        assert_eq!(
            anima_types::ChatSendRequest::try_from(wire).unwrap_err(),
            expected
        );
    }
}

#[test]
fn vision_reports_mime_before_image_errors_and_prompt_after_decoding() {
    use anima_channel::wire::VisionDescribeRequest;

    for (mime, image, expected) in [
        (
            "image/tiff",
            " ",
            "vision.describe: unsupported image MIME type",
        ),
        (
            "image/tiff",
            "!",
            "vision.describe: unsupported image MIME type",
        ),
        ("image/png", "!", "vision.describe: invalid image data"),
        (
            "image/png",
            "AQ==",
            "vision.describe: prompt too large (max 2 KiB)",
        ),
    ] {
        let wire: VisionDescribeRequest = serde_json::from_value(json!({
            "mimeType": mime, "imageB64": image, "prompt": "x".repeat(2049)
        }))
        .unwrap();
        assert_eq!(
            anima_types::VisionDescribeRequest::try_from(wire).unwrap_err(),
            expected
        );
    }
}

/// Round-trip a client frame through a JSON value and back.
fn client_round_trip(frame: &GatewayClientFrame) -> GatewayClientFrame {
    let value = serde_json::to_value(frame).expect("serialize client frame");
    serde_json::from_value(value).expect("deserialize client frame")
}

/// Round-trip a server frame through a JSON value and back.
fn server_round_trip(frame: &GatewayServerFrame) -> GatewayServerFrame {
    let value = serde_json::to_value(frame).expect("serialize server frame");
    serde_json::from_value(value).expect("deserialize server frame")
}

#[test]
fn rpc_request_envelope_round_trips_id_action_payload_losslessly() {
    let payload = json!({ "text": "hello", "n": 7, "nest": { "a": [1, 2, 3] } });
    let corr_id = json!("corr-123");
    let frame = GatewayClientFrame::Rpc {
        action: "chat.send".to_string(),
        payload: Some(payload.clone()),
        id: Some(corr_id.clone()),
    };

    let back = client_round_trip(&frame);
    match back {
        GatewayClientFrame::Rpc {
            action,
            payload,
            id,
        } => {
            assert_eq!(action, "chat.send");
            assert_eq!(
                payload,
                Some(json!({ "text": "hello", "n": 7, "nest": { "a": [1, 2, 3] } }))
            );
            assert_eq!(id, Some(json!("corr-123")));
        }
        other => panic!("wrong variant after round-trip: {other:?}"),
    }
}

#[test]
fn rpc_request_envelope_omits_optional_fields_when_none() {
    let frame = GatewayClientFrame::Rpc {
        action: "runtime.ping".to_string(),
        payload: None,
        id: None,
    };
    let value = serde_json::to_value(&frame).expect("serialize");
    assert_eq!(
        value,
        json!({ "type": "rpc", "action": "runtime.ping" }),
        "optional payload/id must be omitted, not null"
    );
    let back: GatewayClientFrame = serde_json::from_value(value).expect("deserialize");
    match back {
        GatewayClientFrame::Rpc {
            action,
            payload,
            id,
        } => {
            assert_eq!(action, "runtime.ping");
            assert_eq!(payload, None);
            assert_eq!(id, None);
        }
        other => panic!("wrong variant: {other:?}"),
    }
}

#[test]
fn rpc_ok_response_preserves_correlation_id_and_data() {
    let corr_id = json!(42);
    let data = json!({ "pong": true });
    let frame = GatewayServerFrame::Rpc {
        action: "runtime.ping".to_string(),
        ok: true,
        data: Some(data.clone()),
        error: None,
        id: Some(corr_id.clone()),
    };

    let back = server_round_trip(&frame);
    match back {
        GatewayServerFrame::Rpc {
            action,
            ok,
            data,
            error,
            id,
        } => {
            assert!(ok);
            assert_eq!(action, "runtime.ping");
            assert_eq!(data, Some(json!({ "pong": true })));
            assert_eq!(error, None);
            assert_eq!(id, Some(json!(42)));
        }
        other => panic!("wrong variant: {other:?}"),
    }
}

#[test]
fn rpc_error_response_preserves_correlation_id_and_error() {
    let corr_id = json!("err-corr");
    let error = RpcErrorObject {
        code: "rpc_not_implemented".to_string(),
        message: "no handler".to_string(),
    };
    let frame = GatewayServerFrame::Rpc {
        action: "renderer.info".to_string(),
        ok: false,
        data: None,
        error: Some(error.clone()),
        id: Some(corr_id.clone()),
    };

    let back = server_round_trip(&frame);
    match back {
        GatewayServerFrame::Rpc {
            action,
            ok,
            data,
            error,
            id,
        } => {
            assert!(!ok);
            assert_eq!(action, "renderer.info");
            assert_eq!(data, None);
            assert_eq!(
                error,
                Some(RpcErrorObject {
                    code: "rpc_not_implemented".to_string(),
                    message: "no handler".to_string(),
                })
            );
            assert_eq!(id, Some(json!("err-corr")));
        }
        other => panic!("wrong variant: {other:?}"),
    }
}

#[test]
fn event_envelope_round_trips_topic_seq_ts_ms_and_payload() {
    let payload = EventPayload::LipSyncRms(LipSyncRmsData {
        actor_id: "actor-1".to_string(),
        level: 0.42,
        seq: 9,
        ts_ms: 1_700_000_000_000,
    });
    let event = GatewayEvent::new(EventTopic::LipSyncRms, payload.clone()).with_id(json!("ev-1"));
    let frame = GatewayServerFrame::event(event);

    let back = server_round_trip(&frame);
    match back {
        GatewayServerFrame::Event { topic, data, id } => {
            assert_eq!(topic, EventTopic::LipSyncRms);
            assert_eq!(data, payload);
            assert_eq!(id, Some(json!("ev-1")));
        }
        other => panic!("wrong variant: {other:?}"),
    }
}

#[test]
fn event_payload_carries_seq_and_ts_ms_through_untagged_deserialization() {
    let payload = EventPayload::EmotionTag(EmotionTagData {
        session_id: Some("sess-1".to_string()),
        actor_id: "actor-2".to_string(),
        tag: "joy".to_string(),
        kind: CueKind::Emotion,
        intensity: 0.8,
        duration_ms: Some(500),
        seq: 3,
        ts_ms: 1_700_000_000_001,
    });
    let event = GatewayEvent::new(EventTopic::EmotionTag, payload.clone());
    let frame = GatewayServerFrame::event(event);

    let value = serde_json::to_value(&frame).expect("serialize");
    let back: GatewayServerFrame = serde_json::from_value(value).expect("deserialize");
    match back {
        GatewayServerFrame::Event { topic, data, .. } => {
            assert_eq!(topic, EventTopic::EmotionTag);
            assert_eq!(data, payload);
        }
        other => panic!("wrong variant: {other:?}"),
    }
}

#[test]
fn invalid_json_frame_fails_deserialization_without_panicking() {
    let invalid_frames = [
        r#"not json at all"#,
        r#"{}"#,
        r#"{"type":"rpc"}"#,
        r#"{"type":"unknown","action":"x"}"#,
        r#"{"type":"rpc","action":123}"#,
        r#"[1,2,3]"#,
        r#""just a string""#,
    ];
    for raw in invalid_frames {
        let result: Result<GatewayClientFrame, _> = serde_json::from_str(raw);
        assert!(
            result.is_err(),
            "invalid frame should fail to deserialize: {raw:?}"
        );
    }
}

#[test]
fn unknown_server_frame_type_fails_deserialization_without_panicking() {
    let raw = r#"{"type":"does.not.exist","foo":"bar"}"#;
    let result: Result<GatewayServerFrame, _> = serde_json::from_str(raw);
    assert!(result.is_err(), "unknown server frame type should fail");
}

#[test]
fn auth_handshake_message_types_round_trip_accurately() {
    // Client → server simple auth.
    let client_auth = GatewayClientFrame::Auth {
        auth_token: "token-abc-123".to_string(),
    };
    let back: GatewayClientFrame = client_round_trip(&client_auth);
    match back {
        GatewayClientFrame::Auth { auth_token } => {
            assert_eq!(auth_token, "token-abc-123");
        }
        other => panic!("wrong variant: {other:?}"),
    }

    // Server → server-runtime mirror auth.
    let module_auth = GatewayClientFrame::ModuleAuthenticate {
        data: anima_channel::wire::ModuleAuthData {
            token: "mirror-token".to_string(),
        },
    };
    let back: GatewayClientFrame = client_round_trip(&module_auth);
    match back {
        GatewayClientFrame::ModuleAuthenticate { ref data } => {
            assert_eq!(data.token, "mirror-token");
        }
        other => panic!("wrong variant: {other:?}"),
    }

    // Server → client auth reply.
    let auth_reply = GatewayServerFrame::Auth { ok: true };
    let back: GatewayServerFrame = server_round_trip(&auth_reply);
    match back {
        GatewayServerFrame::Auth { ok } => assert!(ok),
        other => panic!("wrong variant: {other:?}"),
    }

    // Auth reply serializes to the exact wire shape.
    let value = serde_json::to_value(&GatewayServerFrame::Auth { ok: true }).unwrap();
    assert_eq!(value, json!({ "type": "auth", "ok": true }));
}

#[test]
fn empty_and_null_optional_fields_serialize_and_deserialize_cleanly() {
    // Empty heartbeat: only required `kind`, no optional fields.
    let empty = HeartbeatData {
        kind: HeartbeatKind::Ping,
        message: None,
        at: None,
    };
    let value = serde_json::to_value(&empty).unwrap();
    assert_eq!(value, json!({ "kind": "ping" }));
    let back: HeartbeatData = serde_json::from_value(value).unwrap();
    assert_eq!(back.kind, HeartbeatKind::Ping);
    assert_eq!(back.message, None);
    assert_eq!(back.at, None);

    // Pong heartbeat with all optional fields present.
    let full = HeartbeatData {
        kind: HeartbeatKind::Pong,
        message: Some("💛".to_string()),
        at: Some(1_700_000_000_000),
    };
    let value = serde_json::to_value(&full).unwrap();
    assert_eq!(
        value,
        json!({ "kind": "pong", "message": "💛", "at": 1_700_000_000_000_i64 })
    );
    let back: HeartbeatData = serde_json::from_value(value).unwrap();
    assert_eq!(back.kind, HeartbeatKind::Pong);
    assert_eq!(back.message.as_deref(), Some("💛"));
    assert_eq!(back.at, Some(1_700_000_000_000_u64));

    // Emotion tag with optional fields absent (session_id, duration_ms).
    let bare = EmotionTagData {
        session_id: None,
        actor_id: "actor".to_string(),
        tag: "neutral".to_string(),
        kind: CueKind::Emotion,
        intensity: 0.5,
        duration_ms: None,
        seq: 1,
        ts_ms: 2,
    };
    let value = serde_json::to_value(&bare).unwrap();
    assert!(!value.as_object().unwrap().contains_key("sessionId"));
    assert!(!value.as_object().unwrap().contains_key("durationMs"));
    let back: EmotionTagData = serde_json::from_value(value).unwrap();
    assert_eq!(back.session_id, None);
    assert_eq!(back.duration_ms, None);
}
