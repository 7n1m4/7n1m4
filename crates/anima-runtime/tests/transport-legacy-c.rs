// SPDX-License-Identifier: MIT

//! Ports of the retired transport error-filtering cases: every failure text
//! collapses to one generic bounded message, so credential-shaped input never
//! reaches a rendered error, and whitespace-only turns stay rejected.

use anima_runtime::chat::TurnError;
use anima_runtime::{ProfilePaths, Runtime};
use anima_types::{user_safe_connection_error, ChatSendRequest};

fn request(session: &str, content: &str) -> ChatSendRequest {
    ChatSendRequest {
        session_id: session.into(),
        content: content.into(),
        gen_ui: false,
        persona: None,
        attachments: Vec::new(),
        tools_enabled: false,
        trigger_only: false,
        scene_hint: None,
    }
}

#[tokio::test]
async fn error_texts_collapse_to_the_generic_user_safe_message() {
    let planted = [
        "Authorization: Bearer mixedA1 token=mixedB2 password: mixedC3",
        "tokens=nearMissVal7 secrets=nearMissVal8",
        "first line\nsecond password=multiPW9\nthird line",
        &format!("{} token=longtail9z", "x".repeat(4000)),
        " ",
        "\n\t\n",
        "plain failure",
    ];
    let generic = user_safe_connection_error("ignored");
    for secret in planted {
        let text = user_safe_connection_error(secret);
        assert_eq!(
            text, generic,
            "{secret:?}: every failure renders the same generic string"
        );
        assert!(text.len() < 80);
        assert!(!text.contains("mixedA1") && !text.contains("nearMissVal7"));
        assert!(!text.contains("multiPW9") && !text.contains("longtail9z"));
    }
}

#[tokio::test]
async fn invalid_card_documents_and_whitespace_turns_stay_rejected_without_echoes() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Runtime::open(ProfilePaths::preview(directory.path()).unwrap()).unwrap();
    let handle = runtime.handle();

    let planted = [
        "Authorization: Bearer mixedA1 token=mixedB2 password: mixedC3",
        "tokens=nearMissVal7 secrets=nearMissVal8",
        "first line\nsecond password=multiPW9\nthird line",
        &format!("{} token=longtail9z", "x".repeat(4000)),
        " ",
        "\n\t\n",
    ];
    for secret in planted {
        // Rejected documents surface a fixed bounded error without echoing
        // the input bytes, whichever typed rejection fires.
        let Err(card_error) = handle.create_card("Card", secret.to_owned()).await else {
            panic!("planted document must be rejected: {secret:?}");
        };
        let card_text = card_error.to_string();
        assert!(card_text.len() < 80);
        assert!(!card_text.contains("mixedA1") && !card_text.contains("nearMissVal7"));
        assert!(!card_text.contains("multiPW9") && !card_text.contains("longtail9z"));
    }

    // Whitespace-only turns are rejected with one fixed message.
    for blank in [" ", "\n\t\n"] {
        let turn_error = handle.send(request("s", blank)).await.unwrap_err();
        assert!(matches!(turn_error, TurnError::Invalid(_)));
        let turn_text = turn_error.to_string();
        assert!(turn_text.len() < 80);
        assert!(turn_text.is_ascii());
    }
    runtime.shutdown().await.unwrap();
}
