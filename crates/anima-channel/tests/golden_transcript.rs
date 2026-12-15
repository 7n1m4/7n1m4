// SPDX-License-Identifier: GPL-3.0-or-later

//! Rust conformance test: replay a deterministic golden chat transcript
//! (prompt -> ack -> streamed deltas -> terminal marker) and the
//! cancellation branch through the channel wire types.

#[cfg(test)]
mod golden_transcript {
    use anima_channel::wire::{
        ChatCancelReply, ChatCancelRequest, ChatDelta, ChatSendReply, ChatSendRequest,
        GatewayServerFrame,
    };
    use serde::de::DeserializeOwned;
    use serde::Serialize;
    use std::path::{Path, PathBuf};

    fn fixtures_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/golden")
    }

    fn load_json(name: &str) -> serde_json::Value {
        let path = fixtures_dir().join(format!("{name}.json"));
        let text = std::fs::read_to_string(&path).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn round_trip<T>(value: &serde_json::Value)
    where
        T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let decoded: T = serde_json::from_value(value.clone()).unwrap();
        let re = serde_json::to_value(&decoded).unwrap();
        assert_eq!(value, &re);
    }

    #[test]
    fn chat_send_request_round_trips() {
        let v = serde_json::json!({"sessionId":"sess-abc","content":"hi"});
        round_trip::<ChatSendRequest>(&v);
    }

    #[test]
    fn chat_send_reply_round_trips() {
        let v = serde_json::json!({"sessionId":"sess-abc","messageId":"msg-1","accepted":true});
        round_trip::<ChatSendReply>(&v);
    }

    #[test]
    fn chat_delta_partial_and_final_round_trip() {
        for (delta, final_) in [("Hello", false), (" world", true)] {
            let v = serde_json::json!({
                "sessionId":"sess-abc","messageId":"msg-1","delta":delta,
                "index": if final_ {1} else {0}, "final":final_
            });
            round_trip::<ChatDelta>(&v);
        }
    }

    #[test]
    fn chat_cancel_round_trips() {
        let req = serde_json::json!({"sessionId":"sess-abc","requestId":"r1"});
        round_trip::<ChatCancelRequest>(&req);
        let rep = serde_json::json!({"cancelled":true});
        round_trip::<ChatCancelReply>(&rep);
    }

    #[test]
    fn chat_cancel_request_accepts_snake_case_session_id_alias() {
        // wire.rs documents `session_id` as a one-release alias for the
        // shipped Flutter wrapper; it must decode, then re-serialize in
        // canonical camelCase (with absent requestId as null, not dropped).
        let decoded: ChatCancelRequest =
            serde_json::from_value(serde_json::json!({"session_id": "sess-abc"})).unwrap();
        assert_eq!(decoded.session_id, "sess-abc");
        assert_eq!(decoded.request_id, None);
        let re = serde_json::to_value(&decoded).unwrap();
        assert_eq!(
            re,
            serde_json::json!({"sessionId": "sess-abc", "requestId": null})
        );
    }

    #[test]
    fn chat_cancel_request_fixture_locks_camel_case_ids() {
        let value = load_json("chat.cancel.request");
        round_trip::<ChatCancelRequest>(&value);
        assert_eq!(
            value.get("sessionId").and_then(|v| v.as_str()),
            Some("sess-abc"),
            "chat.cancel.request: camelCase `sessionId` must cross the wire"
        );
        assert_eq!(
            value.get("requestId").and_then(|v| v.as_str()),
            Some("r1"),
            "chat.cancel.request: camelCase `requestId` must cross the wire"
        );
        assert!(
            value.get("session_id").is_none() && value.get("request_id").is_none(),
            "chat.cancel.request: snake_case ids are not the wire shape"
        );
    }

    #[test]
    fn golden_token_delta_fixtures_round_trip() {
        for name in &["event.token_delta.partial", "event.token_delta.final"] {
            let value = load_json(name);
            round_trip::<GatewayServerFrame>(&value);
        }
    }
}
