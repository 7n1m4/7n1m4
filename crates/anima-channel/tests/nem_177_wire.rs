// Integration tests for `crates/anima-channel/src/wire.rs`, exercised only
// through the public exports of `anima_channel`.

use anima_channel::{
    AcpEventData, AcpEventKind, CardInfo, ChatMessage, CueKind, EmotionTagData,
    EventPayload, EventTopic, GatewayClientFrame, GatewayEvent, GatewayServerFrame,
    HeartbeatData, HeartbeatKind, LipSyncRmsData, LiveSessionFrameData,
    PresenceChangedData, RpcErrorObject, RuntimePingReply, SessionInfo,
    SettingsChangedData, StatusChangedData, SttTranscribeRequest, TokenDeltaData,
};
use serde_json::json;

#[test]
fn runtime_ping_reply_round_trip_and_renamed_uptime_seconds_field() {
    let reply = RuntimePingReply {
        pong: true,
        time: 1_700_000_000,
        uptime_seconds: 42,
    };
    let value = serde_json::to_value(&reply).unwrap();
    assert_eq!(
        value,
        json!({ "pong": true, "time": 1_700_000_000, "uptimeSeconds": 42 })
    );
    let back: RuntimePingReply = serde_json::from_value(value).unwrap();
    assert_eq!(back, reply);
}

#[test]
fn rpc_error_envelope_and_error_object_round_trip() {
    let err = RpcErrorObject {
        code: "rpc_unknown_method".into(),
        message: "no handler".into(),
    };
    let value = serde_json::to_value(&err).unwrap();
    assert_eq!(
        value,
        json!({ "code": "rpc_unknown_method", "message": "no handler" })
    );
    let back: RpcErrorObject = serde_json::from_value(value).unwrap();
    assert_eq!(back, err);

    // Error envelope on a failing `rpc` reply; optional `data`/`id` omitted.
    let frame: GatewayServerFrame = serde_json::from_str(
        r#"{"type":"rpc","action":"renderer.info","ok":false,"error":{"code":"rpc_unknown_method","message":"no handler"}}"#,
    )
    .unwrap();
    let value = serde_json::to_value(&frame).unwrap();
    assert_eq!(value["type"], "rpc");
    assert_eq!(value["ok"], false);
    assert_eq!(value["action"], "renderer.info");
    assert_eq!(value["error"]["code"], "rpc_unknown_method");
    assert_eq!(value["error"]["message"], "no handler");
    assert!(value.get("data").is_none());
    assert!(value.get("id").is_none());
}

#[test]
fn gateway_client_frame_unknown_type_rejected_id_echoed_verbatim_unknown_fields_ignored() {
    // Unknown `type` is rejected.
    assert!(
        serde_json::from_str::<GatewayClientFrame>(r#"{"type":"not_a_real_type"}"#).is_err()
    );

    // Unknown fields are ignored (no deny_unknown_fields on client frames);
    // re-serialization drops them.
    let frame: GatewayClientFrame =
        serde_json::from_str(r#"{"type":"ping","bogus":123,"extra":null}"#).unwrap();
    let value = serde_json::to_value(&frame).unwrap();
    assert_eq!(value, json!({ "type": "ping" }));

    // `id` echoes any JSON value verbatim.
    let frame: GatewayClientFrame = serde_json::from_str(
        r#"{"type":"rpc","action":"runtime.ping","payload":{},"id":{"nested":[1,2,3],"s":"x"}}"#,
    )
    .unwrap();
    let value = serde_json::to_value(&frame).unwrap();
    assert_eq!(value["action"], "runtime.ping");
    assert_eq!(value["id"], json!({"nested": [1, 2, 3], "s": "x"}));

    // Module-auth shape round-trips.
    let frame: GatewayClientFrame =
        serde_json::from_str(r#"{"type":"module:authenticate","data":{"token":"tok"}}"#).unwrap();
    let value = serde_json::to_value(&frame).unwrap();
    assert_eq!(
        value,
        json!({ "type": "module:authenticate", "data": { "token": "tok" } })
    );
}

#[test]
fn event_payload_untagged_round_trip_every_variant_topic_matches() {
    let cases: Vec<(EventTopic, EventPayload)> = vec![
        (
            EventTopic::LipSyncRms,
            EventPayload::LipSyncRms(LipSyncRmsData {
                actor_id: "actor-1".into(),
                level: 0.42,
                seq: 1,
                ts_ms: 100,
            }),
        ),
        (
            EventTopic::EmotionTag,
            EventPayload::EmotionTag(EmotionTagData {
                session_id: Some("s-1".into()),
                actor_id: "actor-1".into(),
                tag: "happy".into(),
                kind: CueKind::Emotion,
                intensity: 0.9,
                duration_ms: Some(700),
                seq: 2,
                ts_ms: 200,
            }),
        ),
        (
            EventTopic::TokenDelta,
            EventPayload::TokenDelta(TokenDeltaData {
                session_id: "s-1".into(),
                message_id: "m-1".into(),
                delta: "hel".into(),
                index: 0,
                final_: false,
                seq: 3,
                ts_ms: 300,
                reason: None,
            }),
        ),
        (
            EventTopic::PresenceChanged,
            EventPayload::PresenceChanged(PresenceChangedData {
                subject: "actor-1".into(),
                state: "online".into(),
                seq: 4,
                ts_ms: 400,
            }),
        ),
        (
            EventTopic::StatusChanged,
            EventPayload::StatusChanged(StatusChangedData {
                core_available: true,
                store_available: true,
                store_health: "ok".into(),
                seq: 5,
                ts_ms: 500,
            }),
        ),
        (
            EventTopic::SettingsChanged,
            EventPayload::SettingsChanged(SettingsChangedData {
                section: "captions".into(),
                seq: 6,
                ts_ms: 600,
            }),
        ),
        (
            EventTopic::LiveSessionFrame,
            EventPayload::LiveSessionFrame(LiveSessionFrameData {
                session_id: "r-1".into(),
                message: "{}".into(),
                seq: 7,
                ts_ms: 700,
            }),
        ),
        (
            EventTopic::AcpEvent,
            EventPayload::AcpEvent(AcpEventData {
                kind: AcpEventKind::Update,
                session_id: "acp-1".into(),
                request_id: None,
                tool_call: None,
                options: None,
                update_kind: Some("agent_message_chunk".into()),
                text: Some("hi".into()),
                seq: 9,
                ts_ms: 900,
            }),
        ),
    ];
    for (topic, payload) in cases {
        assert_eq!(payload.topic(), topic);
        let json = serde_json::to_string(&payload).unwrap();
        let back: EventPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(back, payload, "round trip failed for {:?}", topic);
        assert_eq!(back.topic(), topic);
    }
}

#[test]
fn event_topic_all_dotted_names_and_unknown_topic_rejected() {
    let expected = [
        (EventTopic::LipSyncRms, "lip_sync.rms"),
        (EventTopic::EmotionTag, "emotion.tag"),
        (EventTopic::TokenDelta, "token.delta"),
        (EventTopic::PresenceChanged, "presence.changed"),
        (EventTopic::StatusChanged, "status.changed"),
        (EventTopic::SettingsChanged, "settings.changed"),
        (EventTopic::LiveSessionFrame, "live_session.frame"),
        (EventTopic::SttSessionFrame, "stt_session.frame"),
        (EventTopic::AcpEvent, "acp.event"),
    ];
    for (topic, name) in expected {
        assert_eq!(topic.as_str(), name);
        let value = serde_json::to_value(topic).unwrap();
        assert_eq!(value, json!(name));
        let back: EventTopic = serde_json::from_value(value).unwrap();
        assert_eq!(back, topic);
        assert_eq!(name.parse::<EventTopic>().unwrap(), topic);
    }
    // Unknown topic rejected by serde and by FromStr.
    assert!(serde_json::from_value::<EventTopic>(json!("no.such.topic")).is_err());
    assert!("no.such.topic".parse::<EventTopic>().is_err());
}

#[test]
fn empty_and_oversized_ids_round_trip() {
    let empty_id = "";
    let oversized_id: String = (0..4096).map(|_| 'x').collect();
    for id in [empty_id, oversized_id.as_str()] {
        let msg = ChatMessage {
            id: id.into(),
            session_id: "s".into(),
            role: "user".into(),
            content: "c".into(),
            created_at: 1,
            metadata: json!({}),
            cursor: None,
        };
        let back: ChatMessage =
            serde_json::from_value(serde_json::to_value(&msg).unwrap()).unwrap();
        assert_eq!(back.id, id);
        assert_eq!(back, msg);

        let sess = SessionInfo {
            id: id.into(),
            title: "t".into(),
            created_at: 1,
            updated_at: 2,
            metadata: json!({}),
        };
        let back: SessionInfo =
            serde_json::from_value(serde_json::to_value(&sess).unwrap()).unwrap();
        assert_eq!(back.id, id);
        assert_eq!(back, sess);

        let card = CardInfo {
            id: id.into(),
            name: "n".into(),
        };
        let back: CardInfo = serde_json::from_value(serde_json::to_value(&card).unwrap()).unwrap();
        assert_eq!(back.id, id);
        assert_eq!(back, card);
    }
}

#[test]
fn cue_kind_lowercase_unknown_rejected() {
    for (kind, name) in [
        (CueKind::Emotion, "emotion"),
        (CueKind::Motion, "motion"),
        (CueKind::Vfx, "vfx"),
    ] {
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(name));
        assert_eq!(
            serde_json::from_value::<CueKind>(json!(name)).unwrap(),
            kind
        );
    }
    assert!(serde_json::from_value::<CueKind>(json!("morph")).is_err());
    assert!(serde_json::from_value::<CueKind>(json!("EMOTION")).is_err());
}

#[test]
fn heartbeat_data_optional_fields_omitted_and_ping_pong_round_trip() {
    let full = HeartbeatData {
        kind: HeartbeatKind::Pong,
        message: Some("💛".into()),
        at: Some(42),
    };
    let value = serde_json::to_value(&full).unwrap();
    assert_eq!(value, json!({ "kind": "pong", "message": "💛", "at": 42 }));
    let back: HeartbeatData = serde_json::from_value(value).unwrap();
    assert_eq!(back, full);

    let bare = HeartbeatData {
        kind: HeartbeatKind::Ping,
        message: None,
        at: None,
    };
    let value = serde_json::to_value(&bare).unwrap();
    assert_eq!(value, json!({ "kind": "ping" }));
    let back: HeartbeatData = serde_json::from_value(value).unwrap();
    assert_eq!(back, bare);
    assert!(back.message.is_none());
    assert!(back.at.is_none());
}

#[test]
fn gateway_event_correlation_id_omitted_and_echoed_verbatim() {
    let payload = EventPayload::LipSyncRms(LipSyncRmsData {
        actor_id: "a".into(),
        level: 0.5,
        seq: 7,
        ts_ms: 9,
    });
    let event = GatewayEvent::new(EventTopic::LipSyncRms, payload.clone());
    let value = serde_json::to_value(&event).unwrap();
    assert!(value.get("id").is_none());
    let back: GatewayEvent = serde_json::from_value(value).unwrap();
    assert_eq!(back.data, event.data);
    assert_eq!(back.id, None);

    let correlated = json!({ "turn": "t-1", "n": 3 });
    let event = GatewayEvent::new(
        EventTopic::TokenDelta,
        EventPayload::TokenDelta(TokenDeltaData {
            session_id: "s".into(),
            message_id: "m".into(),
            delta: "x".into(),
            index: 1,
            final_: true,
            seq: 2,
            ts_ms: 3,
            reason: Some("complete".into()),
        }),
    )
    .with_id(correlated.clone());
    let value = serde_json::to_value(&event).unwrap();
    assert_eq!(value["id"], correlated);
    let back: GatewayEvent = serde_json::from_value(value).unwrap();
    assert_eq!(back.id, Some(correlated));
    assert_eq!(back, event);
}

#[test]
fn stt_transcribe_request_optional_fields_omitted() {
    let bare = SttTranscribeRequest {
        provider_id: None,
        model: None,
    };
    assert_eq!(serde_json::to_value(&bare).unwrap(), json!({}));
    let back: SttTranscribeRequest = serde_json::from_value(json!({})).unwrap();
    assert_eq!(back, bare);

    let full = SttTranscribeRequest {
        provider_id: Some("deepgram-transcription".into()),
        model: Some("nova-3".into()),
    };
    let value = serde_json::to_value(&full).unwrap();
    assert_eq!(
        value,
        json!({ "providerId": "deepgram-transcription", "model": "nova-3" })
    );
    let back: SttTranscribeRequest = serde_json::from_value(value).unwrap();
    assert_eq!(back, full);
}
