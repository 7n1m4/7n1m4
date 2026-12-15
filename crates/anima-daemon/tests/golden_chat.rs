// SPDX-License-Identifier: GPL-3.0-or-later

//! Golden chat conformance at daemon level: persisted user turn and
//! cancellation honesty.

use anima_daemon::core::CoreService;
use anima_store::MessageRepo;
use std::path::Path;
use tempfile::tempdir;

#[test]
fn golden_chat_send_persists_user_turn() {
    let profile = tempdir().unwrap();
    let svc = CoreService::open(Some(profile.path().to_path_buf()));
    assert!(svc.available());
    let msg = svc.chat_send("golden-sess", "hello").unwrap();
    assert_eq!(msg.role, "user");
    assert_eq!(msg.content, "hello");
    let db = svc.db().unwrap();
    let messages = MessageRepo::new(db).list("golden-sess").unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].content, "hello");
}

/// A user turn persisted by `chat_send` survives closing and reopening the
/// daemon store over the same profile, and the reopened service appends to
/// (rather than recreates) that history.
#[test]
fn golden_chat_send_persists_user_turn_across_reopen() {
    let profile = tempdir().unwrap();
    {
        let svc = CoreService::open(Some(profile.path().to_path_buf()));
        assert!(svc.available());
        svc.chat_send("golden-sess", "before-restart").unwrap();
    }
    let reopened = CoreService::open(Some(profile.path().to_path_buf()));
    assert!(reopened.available());
    let db = reopened.db().unwrap();
    let messages = MessageRepo::new(db.clone()).list("golden-sess").unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[0].content, "before-restart");
    reopened.chat_send("golden-sess", "after-restart").unwrap();
    let messages = MessageRepo::new(db).list("golden-sess").unwrap();
    assert_eq!(messages.len(), 2);
    let mut contents: Vec<_> = messages.iter().map(|m| m.content.as_str()).collect();
    contents.sort_unstable();
    assert_eq!(contents, ["after-restart", "before-restart"]);
    assert!(messages.iter().all(|m| m.role == "user"));
}

/// The daemon joins the golden persona fixture into the exact system prefix
/// the provider receives: fixed section order, nickname prefix, greeting
/// bullets, and no daemon-owned keys crossing the wire.
#[test]
fn golden_chat_persona_fixture_joins_in_fixed_order() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../anima-channel/fixtures/golden/chat.send.persona.request.json");
    let text = std::fs::read_to_string(&path).expect("read persona golden fixture");
    let value: serde_json::Value = serde_json::from_str(&text).expect("persona fixture is JSON");
    let request: anima_channel::wire::ChatSendRequest =
        serde_json::from_value(value).expect("persona fixture decodes as chat.send request");

    assert!(
        request.persona.is_some(),
        "persona golden carries a persona"
    );
    for forbidden in ["system", "a2ui", "genUi"] {
        let mut payload = serde_json::Map::new();
        payload.insert("systemPrompt".into(), serde_json::json!("SYS"));
        payload.insert(forbidden.into(), serde_json::json!("daemon-owned"));
        assert!(
            serde_json::from_value::<anima_channel::wire::PersonaPrompt>(
                serde_json::Value::Object(payload)
            )
            .is_err(),
            "persona must reject `{forbidden}` at the wire boundary"
        );
    }

    let joined = request.persona.unwrap().join();
    let expected = [
        "SYS",
        "Nickname: Ari",
        "A curious companion",
        "Playful",
        "A sunny balcony",
        "Greetings / Dialog Starters:\n- Hi!\n- Hello!",
        "ACT1",
        "ACT2",
        "ART",
        "JOURNAL",
        "SANDBOX",
        "The user wants to customize or tweak the premise of this encounter, please adjust to the text below: PREMISE",
        "This is what your appearance is for this story. Try to make it work with your known appearance; you're free to modify or adjust as needed: LOOKS",
        "The setting and location for this encounter is: PLACE",
    ]
    .join("\n");
    assert_eq!(joined, expected);
    assert!(
        joined.contains("The setting and location for this encounter is: PLACE"),
        "scene must carry the TS buildSystemPrompt prefix"
    );
}

#[test]
fn cancelled_turn_history_before_next_send() {
    let profile = tempdir().unwrap();
    let svc = CoreService::open(Some(profile.path().to_path_buf()));
    assert!(svc.available());
    // First (stub) turn: persists only the user message, no assistant reply.
    let first = svc.chat_send("golden-sess", "first").unwrap();
    assert_eq!(first.role, "user");
    assert_eq!(first.content, "first");
    let _ = svc.chat_cancel("golden-sess");
    // Durable history before the next send must carry no stale assistant turn.
    let db = svc.db().unwrap();
    let before = MessageRepo::new(db.clone()).list("golden-sess").unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].content, "first");
    assert!(
        before.iter().all(|m| m.role == "user"),
        "cancelled turn left a stale assistant message: {before:?}"
    );
    // Second send succeeds against the same session.
    let second = svc.chat_send("golden-sess", "second").unwrap();
    assert_eq!(second.role, "user");
    assert_eq!(second.content, "second");
    let after = MessageRepo::new(db).list("golden-sess").unwrap();
    assert_eq!(after.len(), 2);
    assert_eq!(after[0].content, "first");
    assert_eq!(after[1].content, "second");
    assert!(after.iter().all(|m| m.role == "user"));
}

#[test]
fn golden_chat_cancel_unknown_session_is_honest() {
    let profile = tempdir().unwrap();
    let svc = CoreService::open(Some(profile.path().to_path_buf()));
    assert!(svc.available());
    assert!(!svc.chat_cancel("no-such-session"));
}
