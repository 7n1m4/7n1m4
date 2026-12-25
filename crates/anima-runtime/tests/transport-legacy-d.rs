// SPDX-License-Identifier: MIT

//! Ports of the retired wire-envelope cases whose types survived in
//! `anima-types`: `LlmCompleteRequest`/`LlmCompleteReply` and `PersonaPrompt`
//! keep their camel-case wire shapes and round trips, so the serde contract
//! is asserted directly against the shipped types instead of the retired
//! channel codec.

use anima_types::{LlmCompleteReply, LlmCompleteRequest, PersonaPrompt};
use serde_json::json;

#[test]
fn llm_complete_request_defaults_omit_optional_keys() {
    let decoded: LlmCompleteRequest =
        serde_json::from_value(json!({ "messages": [{ "role": "user", "content": "hi" }] }))
            .unwrap();
    let value = serde_json::to_value(&decoded).unwrap();

    assert_eq!(decoded.messages.len(), 1);
    assert_eq!(decoded.messages[0].role, "user");
    assert_eq!(decoded.messages[0].content, "hi");
    assert_eq!(decoded.provider_id, None);
    assert_eq!(decoded.model, None);
    assert_eq!(decoded.response_format, None);
    assert_eq!(decoded.max_tokens, None);
    assert_eq!(decoded.timeout_ms, None);
    assert!(value.get("providerId").is_none());
    assert!(value.get("responseFormat").is_none());
    assert!(value.get("maxTokens").is_none());
    assert!(value.get("timeoutMs").is_none());
}

#[test]
fn llm_complete_request_full_round_trip() {
    let decoded: LlmCompleteRequest = serde_json::from_value(json!({
        "providerId": "openai",
        "model": "gpt-4o-mini",
        "messages": [
            { "role": "system", "content": "Be terse." },
            { "role": "user", "content": "Hi" },
        ],
        "schema": { "type": "object", "properties": { "ok": { "type": "boolean" } } },
        "responseFormat": "json",
        "temperature": 0.2,
        "maxTokens": 512,
        "timeoutMs": 15000,
    }))
    .unwrap();
    let value = serde_json::to_value(&decoded).unwrap();
    let round: LlmCompleteRequest = serde_json::from_value(value.clone()).unwrap();

    assert_eq!(decoded.provider_id.as_deref(), Some("openai"));
    assert_eq!(decoded.model.as_deref(), Some("gpt-4o-mini"));
    assert_eq!(decoded.messages.len(), 2);
    assert!(decoded.schema.is_some());
    assert_eq!(decoded.response_format.as_deref(), Some("json"));
    assert_eq!(decoded.temperature, Some(0.2));
    assert_eq!(decoded.max_tokens, Some(512));
    assert_eq!(decoded.timeout_ms, Some(15000));
    assert_eq!(value["responseFormat"], json!("json"));
    assert_eq!(value["maxTokens"], json!(512));
    assert_eq!(value["timeoutMs"], json!(15000));
    assert_eq!(round, decoded);
}

#[test]
fn llm_complete_reply_omits_json_when_absent() {
    let reply = LlmCompleteReply {
        text: "hello".into(),
        json: None,
        finish_reason: Some("stop".into()),
        provider_id: "openai".into(),
        model: "gpt-4o-mini".into(),
    };
    let value = serde_json::to_value(&reply).unwrap();
    let decoded: LlmCompleteReply = serde_json::from_value(value.clone()).unwrap();

    assert_eq!(value["text"], json!("hello"));
    assert!(value.get("json").is_none());
    assert_eq!(value["finishReason"], json!("stop"));
    assert_eq!(value["providerId"], json!("openai"));
    assert_eq!(value["model"], json!("gpt-4o-mini"));
    assert_eq!(decoded, reply);

    let with_json = LlmCompleteReply {
        text: "{\"ok\":true}".into(),
        json: Some(json!({ "ok": true })),
        finish_reason: None,
        provider_id: "openai".into(),
        model: "gpt-4o-mini".into(),
    };
    let value = serde_json::to_value(&with_json).unwrap();
    assert_eq!(value["json"], json!({ "ok": true }));
    assert!(value.get("finishReason").is_none());
}

#[test]
fn persona_prompt_join_uses_fixed_section_order() {
    let persona = PersonaPrompt {
        system_prompt: Some("SYS".into()),
        nickname: Some("Ari".into()),
        description: Some("DESC".into()),
        personality: Some("PLAY".into()),
        scenario: Some("SCENE".into()),
        greetings: Some(vec!["Hi!".into(), "Hello!".into()]),
        acting_directives: Some(vec!["ACT1".into(), "ACT2".into()]),
        artistry_instruction: Some("ART".into()),
        text_journal_instruction: Some("JOURNAL".into()),
        sandbox_instruction: Some("SANDBOX".into()),
        dating_sim_premise: Some("PREMISE".into()),
        dating_sim_appearances: Some("LOOKS".into()),
        dating_sim_scene: Some("PLACE".into()),
    };
    let expected = [
        "SYS",
        "Nickname: Ari",
        "DESC",
        "PLAY",
        "SCENE",
        "Greetings / Dialog Starters:\n- Hi!\n- Hello!",
        "ACT1",
        "ACT2",
        "ART",
        "JOURNAL",
        "SANDBOX",
        "The user wants to customize or tweak the premise of this encounter, please adjust to the text below: PREMISE",
        "This is what your appearance is for this story. Try to make it work with your known appearance; you're free to modify or adjust as needed: LOOKS",
        "The setting and location for this encounter is: PLACE",
    ];
    assert_eq!(persona.join(), expected.join("\n"));

    // Empty directives disappear but empty greeting entries are retained.
    let sparse = PersonaPrompt {
        system_prompt: None,
        nickname: None,
        description: None,
        personality: None,
        scenario: None,
        greetings: Some(vec!["".into(), "Hey".into()]),
        acting_directives: Some(vec!["".into()]),
        artistry_instruction: None,
        text_journal_instruction: None,
        sandbox_instruction: None,
        dating_sim_premise: None,
        dating_sim_appearances: None,
        dating_sim_scene: None,
    };
    assert_eq!(sparse.join(), "Greetings / Dialog Starters:\n- \n- Hey");
}

#[test]
fn persona_prompt_denies_unknown_fields_at_the_wire_boundary() {
    let payload = json!({
        "nickname": "Nia",
        "systemPrompt": "SYS",
        "a2ui": "injected",
        "genUi": "injected",
        "systemPromptObj": { "x": 1 },
    });
    assert!(
        serde_json::from_value::<PersonaPrompt>(payload.clone()).is_err(),
        "persona must reject unknown/mistyped key: {payload}"
    );
    assert!(
        serde_json::from_str::<PersonaPrompt>(r#"{"systemPrompt":{"injected":true}}"#).is_err(),
        "object-valued systemPrompt must be rejected"
    );
}
