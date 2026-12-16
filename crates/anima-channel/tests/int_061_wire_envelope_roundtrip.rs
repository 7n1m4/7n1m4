//! Integration tests for `anima_channel`'s full RPC request/response/event wire
//! envelope serde roundtrip and malformed JSON rejection.
//!
//! These tests exercise [`crate::wire::GatewayClientFrame`],
//! [`crate::wire::GatewayServerFrame`], [`crate::wire::RpcErrorObject`], the
//! RPC reply payloads, [`crate::wire::EventPayload`], and
//! [`crate::wire::GatewayEvent`] against their expected wire shapes and confirm
//! that malformed / unknown frames are rejected at the boundary.

use anima_channel::wire::*;
use serde_json::json;
use std::str::FromStr;

fn decode_client_frame(raw: &str) -> GatewayClientFrame {
    serde_json::from_str(raw).unwrap()
}

#[test]
fn auth_client_frame_roundtrip() {
    let frame = GatewayClientFrame::Auth {
        auth_token: "tok-123".to_string(),
    };
    let value = serde_json::to_value(&frame).unwrap();
    assert_eq!(
        value,
        json!({ "type": "auth", "authToken": "tok-123" })
    );
    let decoded: GatewayClientFrame = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, frame);
    let decoded_str: GatewayClientFrame =
        decode_client_frame(r#"{"type":"auth","authToken":"tok-123"}"#);
    assert!(matches!(
        decoded_str,
        GatewayClientFrame::Auth { auth_token } if auth_token == "tok-123"
    ));
}

#[test]
fn rpc_client_request_frame_payload_id_and_omission() {
    // Full frame: payload + id present.
    let frame = GatewayClientFrame::Rpc {
        action: "chat.send".to_string(),
        payload: Some(json!({ "sessionId": "s1", "content": "hi" })),
        id: Some(json!("turn-9")),
    };
    let value = serde_json::to_value(&frame).unwrap();
    assert_eq!(
        value,
        json!({
            "type": "rpc",
            "action": "chat.send",
            "payload": { "sessionId": "s1", "content": "hi" },
            "id": "turn-9"
        })
    );
    let decoded: GatewayClientFrame = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, frame);
    let decoded_str: GatewayClientFrame = decode_client_frame(
        r#"{"type":"rpc","action":"runtime.ping","payload":{},"id":7}"#,
    );
    match decoded_str {
        GatewayClientFrame::Rpc { action, payload, id } => {
            assert_eq!(action, "runtime.ping");
            assert_eq!(payload, Some(json!({})));
            assert_eq!(id, Some(json!(7)));
        }
        other => panic!("expected rpc, got {other:?}"),
    }
    // Optional payload/id omitted when absent.
    let bare = GatewayClientFrame::Rpc {
        action: "ping".to_string(),
        payload: None,
        id: None,
    };
    let value = serde_json::to_value(&bare).unwrap();
    assert_eq!(value, json!({ "type": "rpc", "action": "ping" }));
    assert!(value.get("payload").is_none());
    assert!(value.get("id").is_none());
    let decoded: GatewayClientFrame = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, bare);
}

#[test]
fn rpc_server_success_and_error_reply_roundtrip() {
    // Success reply with data and id.
    let ok = GatewayServerFrame::Rpc {
        action: "runtime.ping".to_string(),
        ok: true,
        data: Some(json!({ "pong": true, "time": 10, "uptimeSeconds": 3 })),
        error: None,
        id: Some(json!(7)),
    };
    let value = serde_json::to_value(&ok).unwrap();
    assert_eq!(
        value,
        json!({
            "type": "rpc",
            "action": "runtime.ping",
            "ok": true,
            "data": { "pong": true, "time": 10, "uptimeSeconds": 3 },
            "id": 7
        })
    );
    assert!(value.get("error").is_none());
    let decoded: GatewayServerFrame = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, ok);

    // Failure reply with error, no data/id.
    let err = GatewayServerFrame::Rpc {
        action: "renderer.nope".to_string(),
        ok: false,
        data: None,
        error: Some(RpcErrorObject {
            code: "rpc_not_implemented".to_string(),
            message: "no handler".to_string(),
        }),
        id: None,
    };
    let value = serde_json::to_value(&err).unwrap();
    assert_eq!(
        value,
        json!({
            "type": "rpc",
            "action": "renderer.nope",
            "ok": false,
            "error": { "code": "rpc_not_implemented", "message": "no handler" }
        })
    );
    assert!(value.get("data").is_none());
    assert!(value.get("id").is_none());
    let decoded: GatewayServerFrame = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, err);
}

#[test]
fn server_error_frame_roundtrip() {
    let frame = GatewayServerFrame::Error {
        error: RpcErrorObject {
            code: "invalid_token".to_string(),
            message: "invalid token".to_string(),
        },
    };
    let value = serde_json::to_value(&frame).unwrap();
    assert_eq!(
        value,
        json!({ "type": "error", "error": { "code": "invalid_token", "message": "invalid token" } })
    );
    let decoded: GatewayServerFrame = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, frame);
}

#[test]
fn event_frame_roundtrip_for_all_event_payloads() {
    let events: Vec<GatewayEvent> = vec![
        GatewayEvent::new(
            EventTopic::LipSyncRms,
            EventPayload::LipSyncRms(LipSyncRmsData {
                actor_id: "actor-1".to_string(),
                level: 0.42,
                seq: 1,
                ts_ms: 100,
            }),
        ),
        GatewayEvent::new(
            EventTopic::EmotionTag,
            EventPayload::EmotionTag(EmotionTagData {
                session_id: Some("s-1".to_string()),
                actor_id: "actor-1".to_string(),
                tag: "happy".to_string(),
                kind: CueKind::Emotion,
                intensity: 0.9,
                duration_ms: Some(700),
                seq: 2,
                ts_ms: 200,
            }),
        ),
        GatewayEvent::new(
            EventTopic::TokenDelta,
            EventPayload::TokenDelta(TokenDeltaData {
                session_id: "s-1".to_string(),
                message_id: "m-1".to_string(),
                delta: "hel".to_string(),
                index: 0,
                final_: false,
                seq: 3,
                ts_ms: 300,
                reason: None,
            }),
        ),
        GatewayEvent::new(
            EventTopic::PresenceChanged,
            EventPayload::PresenceChanged(PresenceChangedData {
                subject: "actor-1".to_string(),
                state: "online".to_string(),
                seq: 4,
                ts_ms: 400,
            }),
        ),
        GatewayEvent::new(
            EventTopic::StatusChanged,
            EventPayload::StatusChanged(StatusChangedData {
                core_available: true,
                store_available: true,
                store_health: "ok".to_string(),
                seq: 5,
                ts_ms: 500,
            }),
        ),
        GatewayEvent::new(
            EventTopic::SettingsChanged,
            EventPayload::SettingsChanged(SettingsChangedData {
                section: "captions".to_string(),
                seq: 6,
                ts_ms: 600,
            }),
        ),
    ];
    for event in events {
        let frame = GatewayServerFrame::event(event.clone());
        let value = serde_json::to_value(&frame).unwrap();
        assert_eq!(value["type"], "event");
        assert_eq!(value["topic"], json!(event.topic.as_str()));
        let json = serde_json::to_string(&frame).unwrap();
        let decoded: GatewayServerFrame = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, frame, "round trip failed for {}", event.topic);
    }
}

#[test]
fn event_frame_with_id_echoes_verbatim_and_omits_when_absent() {
    let frame = GatewayServerFrame::event(
        GatewayEvent::new(
            EventTopic::StatusChanged,
            EventPayload::StatusChanged(StatusChangedData {
                core_available: true,
                store_available: false,
                store_health: "unavailable".to_string(),
                seq: 1,
                ts_ms: 2,
            }),
        )
        .with_id(json!("turn-42")),
    );
    let value = serde_json::to_value(&frame).unwrap();
    assert_eq!(value["type"], "event");
    assert_eq!(value["id"], json!("turn-42"));
    let decoded: GatewayServerFrame = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, frame);

    let bare = GatewayServerFrame::event(GatewayEvent::new(
        EventTopic::LipSyncRms,
        EventPayload::LipSyncRms(LipSyncRmsData {
            actor_id: "a".to_string(),
            level: 0.5,
            seq: 7,
            ts_ms: 9,
        }),
    ));
    let value = serde_json::to_value(&bare).unwrap();
    assert!(value.get("id").is_none());
    let decoded: GatewayServerFrame = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, bare);
}

#[test]
fn client_and_server_frames_reject_malformed_input() {
    // Unknown client `type` is rejected at the boundary.
    assert!(serde_json::from_str::<GatewayClientFrame>(r#"{"type":"bogus"}"#).is_err());
    // Missing required `action` on rpc client frame.
    assert!(
        serde_json::from_str::<GatewayClientFrame>(r#"{"type":"rpc"}"#).is_err()
    );
    // `payload` must be an object (or absent); a scalar payload is malformed.
    assert!(
        serde_json::from_str::<GatewayClientFrame>(
            r#"{"type":"rpc","action":"runtime.ping","payload":"not-an-object"}"
        )
        .is_err()
    );
    // Auth frame missing required token.
    assert!(
        serde_json::from_str::<GatewayClientFrame>(r#"{"type":"auth"}"#).is_err()
    );
    // Completely invalid JSON.
    assert!(
        serde_json::from_str::<GatewayClientFrame>("{not json").is_err()
    );
    // `error` frame requires the nested error object.
    assert!(
        serde_json::from_str::<GatewayServerFrame>(r#"{"type":"error"}"#).is_err()
    );
    // Unknown server `type` is rejected.
    assert!(
        serde_json::from_str::<GatewayServerFrame>(r#"{"type":"bogus"}"#).is_err()
    );
}

#[test]
fn rpc_id_echoes_verbatim_through_request_and_reply() {
    // Numeric id.
    let req: GatewayClientFrame = decode_client_frame(
        r#"{"type":"rpc","action":"runtime.ping","payload":{},"id":42}"#,
    );
    match req {
        GatewayClientFrame::Rpc { id, .. } => assert_eq!(id, Some(json!(42))),
        other => panic!("expected rpc, got {other:?}"),
    }
    // String id.
    let req: GatewayClientFrame = decode_client_frame(
        r#"{"type":"rpc","action":"chat.send","payload":{},"id":"turn-1"}"#,
    );
    match req {
        GatewayClientFrame::Rpc { id, .. } => assert_eq!(id, Some(json!("turn-1"))),
        other => panic!("expected rpc, got {other:?}"),
    }
    // Object id.
    let req: GatewayClientFrame = decode_client_frame(
        r#"{"type":"rpc","action":"runtime.status","payload":{},"id":{"turn":1}}"#,
    );
    match req {
        GatewayClientFrame::Rpc { id, .. } => assert_eq!(id, Some(json!({"turn": 1}))),
        other => panic!("expected rpc, got {other:?}"),
    }
    // Echoed verbatim in the server reply.
    let reply = GatewayServerFrame::Rpc {
        action: "runtime.ping".to_string(),
        ok: true,
        data: Some(json!({ "pong": true })),
        error: None,
        id: Some(json!("turn-1")),
    };
    let decoded: GatewayServerFrame = serde_json::from_value(serde_json::to_value(&reply).unwrap()).unwrap();
    match decoded {
        GatewayServerFrame::Rpc { id, .. } => assert_eq!(id, Some(json!("turn-1"))),
        other => panic!("expected rpc, got {other:?}"),
    }
}

#[test]
fn interleaved_event_and_rpc_frames_decode() {
    let frames = [
        r#"{"type":"event","topic":"token.delta","id":"evt-1","data":{"session_id":"s-1","message_id":"m-1","delta":"hi","index":0,"final":false,"seq":1,"ts_ms":10}}"#,
        r#"{"type":"rpc","action":"chat.send","ok":true,"id":"turn-9","data":{"sessionId":"s-1","messageId":"m-1"}}"#,
        r#"{"type":"event","topic":"lip_sync.rms","data":{"actor_id":"actor-1","level":0.5,"seq":2,"ts_ms":20}}"#,
        r#"{"type":"rpc","action":"runtime.ping","ok":true,"id":7,"data":{"pong":true,"time":10,"uptimeSeconds":2}}"#,
        r#"{"type":"error","error":{"code":"invalid_token","message":"bad token"}}"#,
    ];
    let decoded: Vec<GatewayServerFrame> = frames
        .iter()
        .map(|raw| serde_json::from_str(raw).unwrap())
        .collect();
    assert_eq!(decoded.len(), 5);
    match &decoded[0] {
        GatewayServerFrame::Event { topic, id, .. } => {
            assert_eq!(*topic, EventTopic::TokenDelta);
            assert_eq!(id.as_ref(), Some(&json!("evt-1")));
        }
        other => panic!("frame 0: expected event, got {other:?}"),
    }
    match &decoded[1] {
        GatewayServerFrame::Rpc { action, ok, id, .. } => {
            assert_eq!(action, "chat.send");
            assert!(*ok);
            assert_eq!(id.as_ref(), Some(&json!("turn-9")));
        }
        other => panic!("frame 1: expected rpc, got {other:?}"),
    }
    match &decoded[2] {
        GatewayServerFrame::Event { topic, id, .. } => {
            assert_eq!(*topic, EventTopic::LipSyncRms);
            assert_eq!(*id, None);
        }
        other => panic!("frame 2: expected event, got {other:?}"),
    }
    match &decoded[3] {
        GatewayServerFrame::Rpc { action, ok, id, .. } => {
            assert_eq!(action, "runtime.ping");
            assert!(*ok);
            assert_eq!(id.as_ref(), Some(&json!(7)));
        }
        other => panic!("frame 3: expected rpc, got {other:?}"),
    }
    match &decoded[4] {
        GatewayServerFrame::Error { error } => {
            assert_eq!(error.code, "invalid_token");
            assert_eq!(error.message, "bad token");
        }
        other => panic!("frame 4: expected error, got {other:?}"),
    }
}

#[test]
fn rpc_reply_payload_shapes_match_wire_contract() {
    // settings.get reply.
    let value = serde_json::to_value(SettingsGetReply {
        section: "captions".to_string(),
        settings: "{\"enabled\":true}".to_string(),
    })
    .unwrap();
    assert_eq!(
        value,
        json!({ "section": "captions", "settings": "{\"enabled\":true}" })
    );
    let decoded: SettingsGetReply = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.section, "captions");

    // settings.set reply.
    let value = serde_json::to_value(SettingsSetReply { ok: true }).unwrap();
    assert_eq!(value, json!({ "ok": true }));
    let decoded: SettingsSetReply = serde_json::from_value(value).unwrap();
    assert!(decoded.ok);

    // discord.status reply.
    let value = serde_json::to_value(DiscordStatusReply {
        running: true,
        has_token: false,
    })
    .unwrap();
    assert_eq!(value, json!({ "running": true, "hasToken": false }));
    let decoded: DiscordStatusReply = serde_json::from_value(value).unwrap();
    assert!(decoded.running);
    assert!(!decoded.has_token);

    // chat.send reply.
    let value = serde_json::to_value(ChatSendReply {
        session_id: "s1".to_string(),
        message_id: "m1".to_string(),
        accepted: true,
    })
    .unwrap();
    assert_eq!(
        value,
        json!({ "sessionId": "s1", "messageId": "m1", "accepted": true })
    );
    let decoded: ChatSendReply = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.session_id, "s1");
    assert_eq!(decoded.message_id, "m1");
    assert!(decoded.accepted);
}

#[test]
fn event_payload_rejects_unknown_topic_and_bad_cue_kind() {
    // Unknown event topic string is rejected.
    assert!(EventTopic::from_str("noise").is_err());
    assert!(EventTopic::from_str("").is_err());
    assert!(EventTopic::from_str("TOKEN.DELTA").is_err());
    // Bad cue kind is rejected at the wire boundary.
    assert!(
        serde_json::from_str::<EmotionTagData>(
            r#"{"session_id":null,"actor_id":"a","tag":"x","kind":"bogus","intensity":0.5,"seq":1,"ts_ms":2}"#
        )
        .is_err()
    );
    // Missing required topic field on event frame is rejected.
    assert!(
        serde_json::from_str::<GatewayServerFrame>(
            r#"{"type":"event","data":{"actor_id":"a","level":0.5,"seq":1,"ts_ms":2}}"#
        )
        .is_err()
    );
}
