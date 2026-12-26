// SPDX-License-Identifier: MIT
//! Offscreen inputs only. Provision the disposable profile before the shell subscribes.

use std::io::Cursor;

use anima_core::settings::{
    CaptionLayoutMode, CaptionsSettings, CardsSettings, ControlStripButton, ControlStripDockedEdge,
    ControlStripSettings, OnboardingSettings, StageModelSettings, UserProfileSettings,
    onboarding_module_preset,
};
use anima_runtime::{
    RuntimeHandle, models::ModelImport, settings::VoiceProfile, stickers::StickerPut,
    voice::UstOptions,
};
use anima_types::{CatalogDescriptor, CatalogFormat};
use image::{ImageFormat, Rgba, RgbaImage};
use serde_json::json;

pub(super) const CAPTION: &str = "Hello, café. Good night!";
pub(super) const SAMPLE_VRM: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../apps/flutter/test/fixtures/AvatarSample_A.vrm"
);

// Distinct coats make it possible to sample the placed sticker over the portrait.
fn cat_png(coat: [u8; 4]) -> Vec<u8> {
    const CAT: [&[u8; 16]; 16] = [
        b"................",
        b"..#..........#..",
        b"..##........##..",
        b"..#+#......#+#..",
        b"..#++######++#..",
        b"..#++++++++**#..",
        b".#+++++++++***#.",
        b".#++##++++##++#.",
        b".#++##++++##++#.",
        b".#++++++++++++#.",
        b".#+++++##+++++#.",
        b"..#+++#++#+++#..",
        b"...#++++++++#...",
        b"....########....",
        b"................",
        b"................",
    ];
    let image = RgbaImage::from_fn(16, 16, |x, y| {
        Rgba(match CAT[y as usize][x as usize] {
            b'#' => [37, 32, 64, 255],
            b'*' => [255, 239, 196, 255],
            b'+' => coat,
            _ => [0; 4],
        })
    });
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).unwrap();
    png.into_inner()
}

async fn companion(h: &RuntimeHandle) {
    let card = h
        .create_card(
            "Neko",
            r#"{"name":"Neko","description":"A café companion."}"#.into(),
        )
        .await
        .unwrap();
    h.import_card_model(
        card.id.clone(),
        "tachie",
        "png",
        ModelImport::default(),
        || {
            let png = cat_png([95, 160, 211, 255]);
            Ok((Some(png.len() as u64), Cursor::new(png)))
        },
    )
    .await
    .unwrap();
    let session = h
        .create_session_with_metadata("Studio", json!({"characterId": card.id}))
        .await
        .unwrap();
    h.activate_session(Some(&session.id)).await.unwrap();
    h.update::<CardsSettings>(move |s| s.active_card_id = card.id)
        .await
        .unwrap();
}

pub(super) fn setup_step(scene: &str) -> Option<&'static str> {
    match scene {
        "onboarding" => Some("welcome"),
        "onboarding-experience" => Some("experience"),
        "onboarding-vessel" => Some("vessel"),
        "onboarding-persona" => Some("persona"),
        "onboarding-reasoning" => Some("consciousness"),
        "onboarding-hearing" => Some("hearing"),
        "onboarding-speech" => Some("speech"),
        "onboarding-tools" => Some("tools"),
        "onboarding-vision" => Some("vision"),
        "onboarding-review" | "onboarding-quick-review" => Some("finale"),
        _ => None,
    }
}

async fn rooftop(h: &RuntimeHandle) {
    let card = h
        .create_card(
            "Hana",
            r#"{"name":"Hana","description":"A rooftop companion."}"#.into(),
        )
        .await
        .unwrap();
    let mut scene = h.story_state(&card.id).await.unwrap();
    let revision = scene.revision;
    scene.universe_id = Some("univ-tokyo".into());
    scene.mood = Some(0.65);
    scene.intimacy = Some(0.4);
    scene.transcript = vec!["Evening breeze crosses the rooftop.".into()];
    scene.subtitle = "Hana looks toward the skyline.".into();
    scene.choices = vec!["Offer her a warm drink".into(), "Ask about her day".into()];
    h.save_story(scene, revision).await.unwrap();
    h.update::<CardsSettings>(move |s| s.active_card_id = card.id)
        .await
        .unwrap();
}

pub(super) async fn seed(h: &RuntimeHandle, scene: &str) {
    if let Some(step) = setup_step(scene).filter(|step| *step != "welcome") {
        let quiet = scene == "onboarding-review";
        let quick = scene == "onboarding-quick-review";
        h.update::<OnboardingSettings>(move |s| {
            let archetype = if quiet {
                "quiet"
            } else if step == "tools" {
                "copilot"
            } else {
                "casual"
            };
            let draft = &mut s.draft;
            draft["currentStep"] = json!(step);
            draft["experienceArchetype"] = json!(archetype);
            draft["modules"] = onboarding_module_preset(archetype);
            draft["quickStart"] = json!(quick);
            draft["userName"] = json!("Alice");
            draft["personaCardId"] = json!(if quiet { "lupin" } else { "aria" });
            draft["companionName"] = json!(if quick { "Airi Star" } else { "" });
            if quiet {
                draft["vesselDisplayModelId"] = json!("");
            }
            if quick || matches!(step, "consciousness" | "tools" | "vision") {
                draft["llmProvider"] = json!("openai");
                draft["llmModel"] = json!("gpt-4o-mini");
            }
            // Only draft preferences: no consent, device use or account checks.
            match step {
                "vessel" => {
                    draft["vesselDisplayModelId"] =
                        json!(anima_runtime::onboarding::starter_vessel("aria"));
                }
                "hearing" => draft["sttProvider"] = json!("whisper-local"),
                "speech" => {
                    draft["ttsProvider"] = json!("kokoro-local");
                    draft["ttsVoiceId"] = json!("af_heart");
                }
                "tools" => draft["mcpWebSearchEnabled"] = json!(true),
                "vision" => {
                    draft["visionProvider"] = json!("ollama");
                    draft["visionModel"] = json!("llava");
                }
                _ => {}
            }
        })
        .await
        .unwrap();
    }
    if matches!(
        scene,
        "caption-stage"
            | "stickers"
            | "sticker-stage"
            | "display-settings"
            | "discover-avatars"
            | "emotion-settings"
            | "signal-settings"
    ) {
        companion(h).await;
    }
    if matches!(scene, "caption-stage" | "strip-settings") {
        h.update::<ControlStripSettings>(|s| {
            s.docked_edge = ControlStripDockedEdge::Left;
            s.buttons = [
                ("stage", "Stage"),
                ("caption", "Captions"),
                ("chat", "Chat"),
                ("settings", "Settings"),
            ]
            .into_iter()
            .map(|(id, label)| ControlStripButton {
                id: id.into(),
                enabled: true,
                label: label.into(),
                icon: String::new(),
            })
            .collect();
        })
        .await
        .unwrap();
    }
    match scene {
        "story-rooftop" => rooftop(h).await,
        "caption-stage" | "caption-settings" => {
            h.update::<CaptionsSettings>(|s| {
                s.enabled = true;
                s.docking = "top".into();
                s.font_size = 150.;
                s.opacity = 70.;
                s.layout_mode = CaptionLayoutMode::Multi;
            })
            .await
            .unwrap();
        }
        "stickers" | "sticker-stage" => {
            h.put_sticker(StickerPut {
                id: "cat".into(),
                name: "Cat".into(),
                data: cat_png([250, 115, 45, 255]),
                label: None,
                character_id: None,
                mime_type: Some("image/png".into()),
                expected_updated_at: None,
            })
            .await
            .unwrap();
        }
        "model-customizer" | "display-settings" | "discover-avatars" | "emotion-settings"
        | "onboarding-vessel" => {
            h.update::<StageModelSettings>(|s| {
                s.model_id = "aria".into();
                s.catalog = vec![CatalogDescriptor {
                    id: s.model_id.clone(),
                    name: "Aria".into(),
                    format: CatalogFormat::Vrm,
                    source: "file".into(),
                    file: SAMPLE_VRM.into(),
                    url: String::new(),
                    preview_image: None,
                    tags: None,
                    groups: None,
                    nsfw: None,
                    external_catalog_id: None,
                    expression_capabilities: Some(vec![
                        json!({"rawKey":"Joy", "label":"Happy", "usable":true}),
                        json!({"rawKey":"Blink", "usable":false}),
                    ]),
                    motion_capabilities: Some(vec![json!({"rawKey":"Wave"})]),
                    outfits: None,
                    vfx_mappings: None,
                }];
            })
            .await
            .unwrap();
        }
        "voice-profiles" => {
            let saved = h
                .create_voice_profile(VoiceProfile {
                    id: "cafe".into(),
                    name: "Café".into(),
                    base_provider: "kokoro-local".into(),
                    base_voice: "af_heart".into(),
                    ust: UstOptions {
                        tilde_replacement: Some("meow".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .await
                .unwrap();
            let cafe = saved.profiles.into_iter().find(|p| p.id == "cafe").unwrap();
            h.select_voice_profile(cafe).await.unwrap();
        }
        "user-profile" => {
            h.update::<UserProfileSettings>(|s| {
                s.name = "Ada".into();
                s.description = "Systems programmer".into();
                s.prompt = "Be concise.".into();
                s.voice_profile_id = "voice-42".into();
            })
            .await
            .unwrap();
        }
        _ => {}
    }
}
