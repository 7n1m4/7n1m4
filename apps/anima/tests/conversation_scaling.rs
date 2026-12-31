// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use anima_app::{State, test_app};
use rune::{ElementInfo, Env, Key, Runtime};
use std::time::{Duration, Instant};

fn loaded(ui: &mut Runtime<State>, transcript: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(1. / 60.);
        if ui.find(transcript).is_some()
            && ui
                .elements()
                .iter()
                .any(|e| !e.exiting && !e.disabled && e.key.as_deref() == Some("composer"))
        {
            return;
        }
        assert!(Instant::now() < deadline, "conversation did not load");
        std::thread::yield_now();
    }
}

fn scale(ui: &mut Runtime<State>, factor: f32) -> Vec<ElementInfo> {
    ui.set_system_text_scale(factor);
    // The view observes the host preference; the next mutable pass applies it.
    ui.frame(0.);
    ui.frame(0.);
    ui.settle_all();
    ui.frame(0.);
    ui.elements()
}

fn element<'a>(elements: &'a [ElementInfo], key: &str) -> &'a ElementInfo {
    elements
        .iter()
        .find(|e| !e.exiting && !e.flying && e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn label_size(elements: &[ElementInfo], parent: &str, label: &str) -> f32 {
    let panel = element(elements, parent);
    let text = elements
        .iter()
        .find(|e| {
            !e.exiting
                && !e.flying
                && e.path.starts_with(&panel.path)
                && e.text.as_deref().is_some_and(|s| s.contains(label))
        })
        .unwrap_or_else(|| panic!("missing {label} in {parent}"));
    assert!(!text.text_cut, "clipped {label}");
    assert!(text.visible[2] >= text.rect[2] - 0.5, "cropped {label}");
    assert!(text.visible[3] >= text.rect[3] - 0.5, "cropped {label}");
    text.text_style.as_ref().unwrap().size
}

fn capture(ui: &mut Runtime<State>, scene: &str, scale: f32) {
    let Some(directory) = std::env::var_os("ANIMA_CE11_CAPTURE_DIR") else {
        return;
    };
    let directory = std::path::Path::new(&directory);
    std::fs::create_dir_all(directory).unwrap();
    let name = format!("{scene}-{scale}");
    let root = if scene == "desktop" {
        "chat"
    } else {
        "mobile-root"
    };
    let tree = rune::tooling::tree_json_core(ui.core(), 0.);
    let pixels = ui.capture_subtree_pixels(root).unwrap();
    pixels
        .with_rgba(|width, height, bytes| {
            image::save_buffer(
                directory.join(format!("{name}.png")),
                bytes,
                width,
                height,
                image::ColorType::Rgba8,
            )
            .unwrap();
        })
        .expect("conversation capture must be CPU readable");
    std::fs::write(directory.join(format!("{name}.json")), tree.to_string()).unwrap();
}

#[test]
fn loaded_conversation_scales_in_place_on_desktop_phone_and_tablet() {
    const QUESTION: &str = "What can we see tonight?";
    const REPLY: &str = "Look south for Orion.";
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for (scene, name, size) in [
        ("floating", "desktop", (900., 700.)),
        ("phone", "phone", (320., 844.)),
        ("tablet", "tablet", (1024., 740.)),
    ] {
        let mut ui = test_app(scene, size).headless_runtime_with_on_ready(size, Env::new(true, 1.));
        loaded(&mut ui, "chat-empty");
        let handle = ui.state.runtime_handle().unwrap();
        let mut session = executor.block_on(handle.active_session()).unwrap().unwrap();
        session.updated_at = i64::MAX - 1;
        let header = serde_json::json!({"type":"session", "session":session});
        let row = serde_json::json!({"type":"message", "message":{
            "id":"orion", "session_id":session.id, "role":"assistant", "content":REPLY,
            "created_at":session.created_at, "metadata":{}
        }});
        executor
            .block_on(handle.import_session(format!("{header}\n{row}\n").into_bytes()))
            .unwrap();
        loaded(&mut ui, "message-orion");
        loaded(&mut ui, "stage-no-model");
        ui.click("composer");
        ui.key(Key::Text(QUESTION.into()).into());
        let history = format!("chat-history-{}", session.id);
        let mut measure = |factor| {
            let elements = scale(&mut ui, factor);
            assert_eq!(element(&elements, &history).role, "log");
            let editor = element(&elements, "composer");
            assert_eq!(editor.text.as_deref(), Some(QUESTION));
            let sizes = [
                label_size(&elements, "message-orion", REPLY),
                label_size(&elements, "send", "Send"),
            ];
            capture(&mut ui, name, factor);
            if scene == "phone" {
                ui.set_keyboard_inset(300.);
                let raised = scale(&mut ui, factor);
                for key in ["composer", "send"] {
                    let el = element(&raised, key);
                    assert!(el.rect[1] + el.rect[3] <= size.1 - 300. + 0.5);
                    assert!(el.visible[3] >= el.rect[3] - 0.5);
                }
                assert_eq!(element(&raised, "composer").text.as_deref(), Some(QUESTION));
                capture(&mut ui, "phone-keyboard", factor);
                ui.set_keyboard_inset(0.);
            }
            sizes
        };
        let normal = measure(1.);
        assert_eq!(measure(1.25), normal.map(|v| v * 1.25), "{name}");
    }
}

#[test]
fn desktop_starts_enlarged_and_rescales_the_same_transcript_and_controls() {
    let size = (1100., 1000.);
    let mut ui = test_app("chat-markdown", size).headless_runtime(size, Env::new(true, 1.));
    let sizes = |elements: &[ElementInfo]| {
        [
            label_size(elements, "message-preview-markdown", "Look south."),
            label_size(elements, "chat-header", "Observatory"),
            label_size(elements, "send", "Send"),
        ]
    };
    ui.set_system_text_scale(1.5);
    loaded(&mut ui, "message-preview-markdown");
    ui.settle_all();
    ui.frame(0.);
    let enlarged = sizes(&ui.elements());
    let normal = sizes(&scale(&mut ui, 1.));
    assert_eq!(enlarged, normal.map(|value| value * 1.5));
    assert_eq!(sizes(&scale(&mut ui, 1.5)), enlarged);
}

#[test]
fn phone_live_scale_preserves_the_session_draft_and_caret_above_the_keyboard() {
    let size = (320., 844.);
    let mut ui = test_app("phone", size).headless_runtime(size, Env::new(true, 1.));
    loaded(&mut ui, "chat-empty");
    ui.set_keyboard_inset(300.);
    let normal = scale(&mut ui, 1.);
    let history = normal.iter().find(|e| e.role == "log").unwrap();
    let session = history.key.as_deref().unwrap();
    let send_size = label_size(&normal, "send", "Send");
    ui.click("composer");
    ui.key(Key::Text("draft".into()).into());
    ui.key(Key::Left.into());
    ui.frame(0.);
    assert_eq!(element(&ui.elements(), "composer").edit_range, Some([4, 4]));
    let enlarged = scale(&mut ui, 1.5);
    assert_eq!(element(&enlarged, session).role, "log");
    let editor = element(&enlarged, "composer");
    assert!(editor.focused);
    assert_eq!(editor.edit_range, Some([4, 4]));
    assert_eq!(editor.text.as_deref(), Some("draft"));
    assert_eq!(label_size(&enlarged, "send", "Send"), send_size * 1.5);
    let [x, y, w, h] = element(&enlarged, "send").rect;
    assert!(x + w <= size.0 + 0.5 && y + h <= size.1 - 300. + 0.5);
    ui.key(Key::Text("!".into()).into());
    ui.frame(0.);
    assert_eq!(
        element(&ui.elements(), "composer").text.as_deref(),
        Some("draf!t")
    );
}
