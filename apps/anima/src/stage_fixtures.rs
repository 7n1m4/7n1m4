// SPDX-License-Identifier: MIT
//! Offscreen inputs only. Provision the disposable profile before the shell subscribes.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use anima_core::settings::{
    AudioDeviceSettings, CaptionLayoutMode, CaptionsSettings, CardsSettings, ChatSendMode,
    ChatSettings, ChatSuggestMode, ControlStripButton, ControlStripDockedEdge,
    ControlStripSettings, LocalLlmSettings, OnboardingSettings, SpineSettings, StageModelSettings,
    UserProfileSettings, onboarding_module_preset,
};
use anima_runtime::{
    ProfilePaths, Runtime, RuntimeHandle, downloads::ModelId, integrations::DiscordEdit,
    models::ModelImport, settings::VoiceProfile, stickers::StickerPut, voice::UstOptions,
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

// Only called for a fresh TempDir, never a supplied runtime or a desktop profile.
fn private_file(path: &Path, data: &[u8]) {
    let mut dir = std::fs::DirBuilder::new();
    let mut file = std::fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        dir.mode(0o700);
        file.mode(0o600);
    }
    dir.recursive(true).create(path.parent().unwrap()).unwrap();
    file.write(true)
        .create_new(true)
        .open(path)
        .unwrap()
        .write_all(data)
        .unwrap();
}

pub(super) fn open(paths: ProfilePaths, scene: &str) -> Runtime {
    if scene == "onboarding-hearing-recovery" {
        private_file(&paths.managed_model_path(ModelId::Whisper), b"broken");
    }
    #[cfg(target_os = "linux")]
    if matches!(scene, "login" | "login-conflict") {
        let root = paths.data.parent().unwrap();
        let config = root.join("login-config");
        if scene == "login-conflict" {
            private_file(
                &config.join("autostart/anima-rune.desktop"),
                b"[Desktop Entry]\nType=Application\nName=Other application\n",
            );
        }
        let login = anima_runtime::login::LoginRegistration::isolated(root, &config);
        return Runtime::open_with_login(paths, login).unwrap();
    }
    Runtime::open(paths).unwrap()
}

fn awareness_action(scene: &str) -> Option<&'static str> {
    match scene.strip_suffix("-phone").unwrap_or(scene) {
        "onboarding-screen-consent" => Some("setup-awareness-list"),
        "onboarding-screen-sources" => Some("setup-awareness-source-0"),
        "onboarding-screen-active" => Some("setup-awareness-pause"),
        "onboarding-screen-paused" => Some("setup-awareness-resume"),
        _ => None,
    }
}

pub(super) fn model_action(scene: &str) -> Option<(&'static str, &'static str)> {
    Some(match scene {
        "onboarding-hearing" | "onboarding-hearing-phone" => {
            ("setup-scroll", "model-whisper-review")
        }
        "onboarding-hearing-review" => ("setup-scroll", "model-whisper-start"),
        "onboarding-hearing-recovery" => ("setup-scroll", "model-whisper-retry"),
        "onboarding-analysis" | "onboarding-analysis-phone" => {
            ("setup-scroll", "model-moondream-review")
        }
        "local-inference" | "local-inference-phone" => {
            ("settings-stage-scroll", "model-whisper-review")
        }
        _ => return awareness_action(scene).map(|action| ("setup-scroll", action)),
    })
}

pub(super) fn setup_step(scene: &str) -> Option<&'static str> {
    match scene {
        "onboarding" => Some("welcome"),
        "onboarding-experience" => Some("experience"),
        "onboarding-vessel" | "onboarding-vessel-library" => Some("vessel"),
        "onboarding-persona" => Some("persona"),
        "onboarding-reasoning" => Some("consciousness"),
        "onboarding-hearing"
        | "onboarding-hearing-phone"
        | "onboarding-hearing-review"
        | "onboarding-hearing-recovery" => Some("hearing"),
        "onboarding-analysis" | "onboarding-analysis-phone" => Some("screen"),
        _ if awareness_action(scene).is_some() => Some("screen"),
        "onboarding-speech" => Some("speech"),
        "onboarding-tools" | "onboarding-tools-check" => Some("tools"),
        "onboarding-vision" => Some("vision"),
        "onboarding-review" | "onboarding-quick-review" => Some("finale"),
        _ => None,
    }
}

fn vrm(id: &str, name: &str, file: PathBuf) -> CatalogDescriptor {
    CatalogDescriptor {
        id: id.into(),
        name: name.into(),
        format: CatalogFormat::Vrm,
        source: "file".into(),
        file: file.into_os_string().into_string().unwrap(),
        url: String::new(),
        preview_image: None,
        tags: None,
        groups: None,
        nsfw: None,
        external_catalog_id: None,
        expression_capabilities: None,
        motion_capabilities: None,
        outfits: None,
        vfx_mappings: None,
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
        let awareness = awareness_action(scene).is_some();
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
                "hearing" => {
                    draft["modules"]["hearing"] = json!(true);
                    draft["sttProvider"] = json!("whisper-local");
                }
                "screen" => {
                    draft["modules"]["screen"] = json!(true);
                    if awareness {
                        draft["modules"]["proactivity"] = json!(true);
                        draft["screenWatcherEnabled"] = json!(false);
                        draft["heartbeatsEnabled"] = json!(false);
                    } else {
                        draft["screenWatcherTier"] = json!("moondream");
                    }
                }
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
        "chat-preferences" => {
            h.update::<ChatSettings>(|s| {
                s.send_mode = ChatSendMode::CtrlEnter;
                s.suggest_mode = ChatSuggestMode::Disabled;
                s.stream_idle_timeout_ms = 90_000;
            })
            .await
            .unwrap();
        }
        "local-inference" | "local-inference-phone" => {
            let expected = h.local_inference().await.unwrap();
            let draft = LocalLlmSettings {
                context_size: 8192,
                temperature: 0.7,
                max_tokens: 1024,
                ..Default::default()
            };
            h.update_local_inference(expected, draft).await.unwrap();
        }
        "render-options" => {
            h.update::<SpineSettings>(|s| s.render_scale = 1.25)
                .await
                .unwrap();
        }
        "discord" => {
            let mut edit = DiscordEdit::default();
            edit.settings.owner_username = "Starling".into();
            edit.settings.chat_mode = "collect".into();
            edit.settings.voice_mode = "none".into();
            h.save_discord(edit).await.unwrap();
        }
        "voice-devices" => {
            h.update::<AudioDeviceSettings>(|s| {
                s.selected_input_device = "USB-Mic-1".into();
                s.selected_output_device = "Studio-Out".into();
                s.input_enabled = false;
            })
            .await
            .unwrap();
        }
        "onboarding-vessel-library" => {
            let installed = std::fs::canonicalize(SAMPLE_VRM).unwrap();
            let missing = h.cache_directory().unwrap().join("lupin.vrm");
            h.update::<StageModelSettings>(move |s| {
                s.catalog = vec![
                    vrm("aria", "Aria", installed),
                    vrm("lupin", "Lupin", missing),
                ];
            })
            .await
            .unwrap();
        }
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
            let missing = (scene == "display-settings").then(|| h.cache_directory().unwrap());
            h.update::<StageModelSettings>(move |s| {
                s.model_id = "aria".into();
                s.catalog = vec![CatalogDescriptor {
                    expression_capabilities: Some(vec![
                        json!({"rawKey":"Joy", "label":"Happy", "usable":true}),
                        json!({"rawKey":"Blink", "usable":false}),
                    ]),
                    motion_capabilities: Some(vec![json!({"rawKey":"Wave"})]),
                    ..vrm(&s.model_id, "Aria", SAMPLE_VRM.into())
                }];
                // Only Aria is installed. Keep the other formats visible as missing files.
                if let Some(directory) = missing {
                    for (id, name, format, file) in [
                        ("nova", "Nova", CatalogFormat::Live2dZip, "nova.zip"),
                        ("sol", "Sol", CatalogFormat::SpineZip, "sol.zip"),
                        ("lyra", "Lyra", CatalogFormat::PmxZip, "lyra.zip"),
                        ("vega", "Vega", CatalogFormat::Pmd, "vega.pmd"),
                    ] {
                        s.catalog.push(CatalogDescriptor {
                            format,
                            ..vrm(id, name, directory.join(file))
                        });
                    }
                }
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
