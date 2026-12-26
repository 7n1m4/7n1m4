// SPDX-License-Identifier: MIT
#![cfg(feature = "ui-test")]

use std::time::{Duration, Instant};

use anima_app::{Screen, State, test_app};
use anima_core::settings::{CaptionLayoutMode, CaptionsSettings, HeadTetheredCaptionOffset};
use rune::{ElementInfo, Env, Runtime};

const SIZE: (f32, f32) = (450., 600.);

fn visible(ui: &Runtime<State>, key: &str) -> ElementInfo {
    ui.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key) && e.visible[3] > 0.)
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn settle(ui: &mut Runtime<State>, ready: impl Fn(&Runtime<State>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        ui.frame(0.);
        if ready(ui) {
            return;
        }
        assert!(Instant::now() < deadline, "caption did not settle");
        std::thread::yield_now();
    }
}

fn stage() -> Runtime<State> {
    let mut ui = test_app("caption-stage", SIZE).headless_runtime(SIZE, Env::new(true, 1.));
    settle(&mut ui, |ui| {
        ui.find("stage-model-frame").is_some()
            && ui.find("stage-caption-toggle").is_some()
            && ui.find("stage-caption-1").is_some()
    });
    ui
}

fn toggle_ready(ui: &Runtime<State>, label: &str) -> bool {
    ui.elements().iter().any(|e| {
        !e.exiting
            && !e.disabled
            && e.key.as_deref() == Some("stage-caption-toggle")
            && e.label.as_deref() == Some(label)
    })
}

#[test]
fn showing_captions_from_none_paints_the_current_reply_at_the_bottom_before_acknowledgement() {
    let mut ui = stage();
    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    executor
        .block_on(h.update::<CaptionsSettings>(|style| {
            style.enabled = false;
            style.docking = "none".into();
        }))
        .unwrap();
    settle(&mut ui, |ui| toggle_ready(ui, "Show captions"));
    assert!(ui.find("stage-captions").is_none());

    // The press frame must already show the reply while the switch is locked;
    // the next frame may process the worker's successful write receipt.
    ui.click("stage-caption-toggle");
    let switch = visible(&ui, "stage-caption-toggle");
    assert!(switch.disabled);
    assert_eq!(switch.label.as_deref(), Some("Hide captions"));
    assert!(visible(&ui, "stage-captions").rect[1] > SIZE.1 / 2.);
    assert_eq!(
        visible(&ui, "stage-caption-active").text.as_deref(),
        Some("Hello, café.")
    );
    settle(&mut ui, |ui| toggle_ready(ui, "Hide captions"));
    let saved = executor.block_on(h.settings::<CaptionsSettings>()).unwrap();
    assert!(saved.enabled);
    assert_eq!(saved.docking, "bottom");
    assert!(visible(&ui, "stage-captions").rect[1] > SIZE.1 / 2.);
}

#[test]
fn disabled_top_captions_keep_their_typography_and_opacity_when_shown_again() {
    let mut ui = stage();
    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    executor
        .block_on(h.update::<CaptionsSettings>(|style| {
            style.docking = "bottom".into();
            style.font_size = 100.;
        }))
        .unwrap();
    settle(&mut ui, |ui| {
        ui.find("stage-captions")
            .is_some_and(|(_, y)| y > SIZE.1 / 2.)
    });
    assert_eq!(
        visible(&ui, "stage-caption-active")
            .text_style
            .unwrap()
            .size,
        16.
    );
    executor
        .block_on(h.update::<CaptionsSettings>(|style| {
            style.enabled = false;
            style.docking = "top".into();
            style.font_size = 150.;
            style.opacity = 20.;
        }))
        .unwrap();
    settle(&mut ui, |ui| toggle_ready(ui, "Show captions"));
    assert!(ui.find("stage-captions").is_none());
    assert!(ui.find("stage-caption-active").is_none());
    ui.click("stage-caption-toggle");
    settle(&mut ui, |ui| toggle_ready(ui, "Hide captions"));
    let bar = visible(&ui, "stage-captions");
    assert!(bar.rect[1] < 24.);
    assert!((bar.fill.a - 0.85 * 0.2).abs() < 0.001);
    assert_eq!(
        visible(&ui, "stage-caption-active")
            .text_style
            .unwrap()
            .size,
        24.
    );
}

#[test]
fn returning_to_stage_redocks_the_reply_after_a_caption_change_while_away() {
    let mut ui = stage();
    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    executor
        .block_on(h.update::<CaptionsSettings>(|style| style.docking = "bottom".into()))
        .unwrap();
    settle(&mut ui, |ui| {
        ui.find("stage-captions")
            .is_some_and(|(_, y)| y > SIZE.1 / 2.)
    });
    ui.click("stage-open-settings");
    assert_eq!(ui.state.screen, Screen::Settings);
    assert!(ui.find("stage-captions").is_none());
    executor
        .block_on(h.update::<CaptionsSettings>(|style| style.docking = "top".into()))
        .unwrap();
    ui.click("settings-back");
    settle(&mut ui, |ui| {
        ui.find("stage-captions")
            .is_some_and(|(_, y)| y < SIZE.1 / 2.)
    });
    assert_eq!(ui.state.screen, Screen::Stage);
    assert!(visible(&ui, "stage-captions").rect[1] < 24.);
    assert_eq!(
        visible(&ui, "stage-caption-active").text.as_deref(),
        Some("Hello, café.")
    );
}

#[test]
fn saved_style_moves_the_current_reply_and_switches_to_just_the_active_sentence() {
    let mut ui = stage();
    let bar = visible(&ui, "stage-captions");
    let speaker = visible(&ui, "stage-caption-speaker");
    let first = visible(&ui, "stage-caption-active");
    let second = visible(&ui, "stage-caption-1");
    let [x, _, w, _] = visible(&ui, "stage-controls").rect;
    assert!(bar.rect[0] >= x + w, "left dock must stay clear");
    let center = bar.rect[0] + bar.rect[2] / 2.;
    assert!(
        (center - (72. + SIZE.0) / 2.).abs() <= 0.5,
        "center in the usable stage pane"
    );
    assert!(bar.rect[1] < 24.);
    assert!((bar.fill.a - 0.595).abs() < 0.001);
    assert_eq!(speaker.text.as_deref(), Some("Neko"));
    assert!(speaker.rect[1] < first.rect[1] && first.rect[1] < second.rect[1]);
    assert_eq!(first.text.as_deref(), Some("Hello, café."));
    assert_eq!(second.text.as_deref(), Some("Good night!"));
    assert_eq!(first.text_style.as_ref().unwrap().size, 24.);
    assert_eq!(first.text_style.unwrap().weight, 700.);
    assert_eq!(second.text_style.unwrap().weight, 500.);
    assert_ne!(first.text_color, second.text_color);
    assert!(ui.find("stage-caption-plank").is_none());

    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    executor
        .block_on(h.update::<CaptionsSettings>(|style| {
            style.docking = "bottom".into();
            style.font_size = 200.;
            style.opacity = 100.;
            style.layout_mode = CaptionLayoutMode::Single;
        }))
        .unwrap();
    settle(&mut ui, |ui| {
        ui.find("stage-captions")
            .is_some_and(|(_, y)| y > SIZE.1 / 2.)
    });
    let bar = visible(&ui, "stage-captions");
    let line = visible(&ui, "stage-caption-active");
    assert!((bar.rect[0] + bar.rect[2] / 2. - center).abs() <= 0.5);
    assert!((SIZE.1 - 16.0..=SIZE.1).contains(&(bar.rect[1] + bar.rect[3])));
    assert!((bar.fill.a - 0.85).abs() < 0.001);
    assert_eq!(line.text.as_deref(), Some("Hello, café."));
    assert_eq!(line.text_style.unwrap().size, 32.);
    assert!(
        !ui.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Good night!"))
    );
}

#[test]
fn head_only_and_independent_plank_use_the_visible_stage_without_covering_the_dock_or_bar() {
    let mut ui = stage();
    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    executor
        .block_on(h.update::<CaptionsSettings>(|style| {
            style.docking = "head".into();
            style.head_tethered_caption_enabled = false;
            style.head_tethered_caption_offset = HeadTetheredCaptionOffset { x: -200., y: 35. };
            style.opacity = 50.;
            style.font_size = 100.;
        }))
        .unwrap();
    settle(&mut ui, |ui| ui.find("stage-caption-plank").is_some());
    assert!(ui.find("stage-captions").is_none());
    let plank = visible(&ui, "stage-caption-plank");
    let text = visible(&ui, "stage-caption-phrase");
    let [x, _, w, _] = visible(&ui, "stage-controls").rect;
    assert!(plank.rect[0] >= x + w);
    assert!((plank.rect[1] - 35.).abs() <= 0.5);
    assert!((plank.rect[2] - 300.).abs() <= 0.5);
    assert!((plank.fill.a - 0.425).abs() < 0.001);
    assert!((plank.border_color.unwrap().a - 0.06).abs() < 0.001);
    assert_eq!(text.text.as_deref(), Some("Hello, café."));
    let style = text.text_style.unwrap();
    assert_eq!(style.weight, 600.);
    assert!((style.line_height / style.size - 1.35).abs() < 0.001);

    executor
        .block_on(h.update::<CaptionsSettings>(|style| {
            style.docking = "top".into();
            style.head_tethered_caption_enabled = true;
            style.head_tethered_caption_offset = HeadTetheredCaptionOffset { x: 200., y: -100. };
        }))
        .unwrap();
    settle(&mut ui, |ui| {
        ui.find("stage-captions").is_some() && ui.find("stage-caption-plank").is_some()
    });
    let bar = visible(&ui, "stage-captions");
    let plank = visible(&ui, "stage-caption-plank");
    assert!(plank.rect[1] >= bar.rect[1] + bar.rect[3]);
    assert!((plank.rect[0] + plank.rect[2] - (SIZE.0 - 12.)).abs() <= 0.5);
    assert_eq!(
        visible(&ui, "stage-caption-phrase").text.as_deref(),
        Some("Hello, café.")
    );
    assert_eq!(
        visible(&ui, "stage-caption-1").text.as_deref(),
        Some("Good night!")
    );

    let assert_clear = |ui: &Runtime<State>| {
        assert!(ui.find("stage-model-frame").is_some());
        for key in [
            "stage-captions",
            "stage-caption-plank",
            "stage-caption-phrase",
        ] {
            assert!(ui.find(key).is_none(), "stale {key}");
        }
        assert!(!ui.elements().iter().any(|e| {
            !e.exiting
                && e.text
                    .as_deref()
                    .is_some_and(|text| text.contains("Hello, café."))
        }));
    };
    ui.click("stage-caption-toggle");
    settle(&mut ui, |ui| toggle_ready(ui, "Show captions"));
    let disabled = executor.block_on(h.settings::<CaptionsSettings>()).unwrap();
    assert!(!disabled.enabled && disabled.head_tethered_caption_enabled);
    assert_clear(&ui);
    ui.click("stage-caption-toggle");
    settle(&mut ui, |ui| toggle_ready(ui, "Hide captions"));
    assert_eq!(
        visible(&ui, "stage-caption-phrase").text.as_deref(),
        Some("Hello, café.")
    );

    // Handle::block_on drives admission and its blocking write, not spawned
    // generation on this current-thread executor. Observe an empty, *live*
    // replacement before any terminal outcome can clear the old caption.
    let session = executor.block_on(h.active_session()).unwrap().unwrap();
    let accepted = executor
        .handle()
        .block_on(h.send(anima_types::ChatSendRequest {
            session_id: session.id.clone(),
            content: "What happens next?".into(),
            attachments: Vec::new(),
            gen_ui: false,
            persona: None,
            tools_enabled: false,
            trigger_only: false,
            scene_hint: None,
        }))
        .unwrap();
    let mut pending = executor
        .handle()
        .block_on(h.subscribe_turn(&session.id))
        .unwrap();
    let empty = pending.snapshot().unwrap();
    assert_eq!(empty.message_id, accepted.message_id);
    assert_eq!(
        empty.character_id,
        session.metadata["characterId"].as_str().unwrap()
    );
    assert!(empty.text.is_empty() && empty.outcome.is_none());
    ui.click("stage-chat");
    settle(&mut ui, |ui| ui.find("stop").is_some());
    ui.click("chat-fold");
    settle(&mut ui, |ui| toggle_ready(ui, "Hide captions"));
    assert_clear(&ui);

    // Release the accepted turn without contacting a provider.
    assert!(
        executor
            .handle()
            .block_on(h.stop(&session.id, &accepted.message_id))
            .unwrap()
    );
    executor.block_on(async {
        let terminal = tokio::time::timeout(Duration::from_secs(5), pending.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            terminal.outcome,
            Some(anima_runtime::chat::TurnOutcome::Cancelled)
        );
    });
}

#[test]
fn hide_character_obeys_follow_visibility_and_deselecting_chat_revokes_the_caption() {
    let mut ui = stage();
    ui.click("stage-visibility");
    ui.frame(0.);
    assert!(ui.find("stage-model-frame").is_none());
    assert!(ui.find("stage-captions").is_none());
    let h = ui.state.runtime_handle().unwrap();
    let executor = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    executor
        .block_on(h.update::<CaptionsSettings>(|style| {
            style.follow_stage_visibility = false;
        }))
        .unwrap();
    settle(&mut ui, |ui| ui.find("stage-captions").is_some());
    assert!(ui.find("stage-model-frame").is_none());
    assert_eq!(
        visible(&ui, "stage-caption-speaker").text.as_deref(),
        Some("Neko")
    );
    ui.update(|s, _| {
        s.open_session(String::new());
        s.navigate(Screen::Stage);
    });
    ui.frame(0.);
    assert!(ui.find("stage-backdrop").is_some());
    assert!(ui.find("stage-captions").is_none());
    assert!(ui.find("stage-caption-speaker").is_none());
    assert!(!ui.accessibility_json().to_string().contains("Hello, café."));
}
