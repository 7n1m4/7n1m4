// SPDX-License-Identifier: GPL-3.0-or-later

//! Export golden JSON wire fixtures for every EventPayload variant and core
//! DTO, so Dart, C#, and any other client can round-trip-test their codecs
//! against Rust-canonical wire shapes.
//!
//! ```sh
//! cargo run -p anima-channel --example export-golden-fixtures          # rewrite fixtures
//! cargo run -p anima-channel --example export-golden-fixtures -- --check   # fail if drifted
//! ```
//!
//! Fixtures are checked in under `crates/anima-channel/fixtures/golden/`.
//! CI runs a Rust test that loads every fixture, deserializes it into the
//! matching wire type, and re-serializes to confirm a byte-equal round trip.

use std::path::{Path, PathBuf};

use anima_channel::asset::{
    AssetCatalogEntry, AssetCatalogManifest, AssetDownloadMetadata, ASSET_METADATA_MAX_DATA_BYTES,
};
use anima_channel::provider::{ProviderValidationHash, ProviderValidationState};
use anima_channel::wire::{
    AcpEventData, AcpEventKind, AcpPermissionOption, CapabilitiesReply, CardCreateReply,
    CardCreateRequest, CardDeleteReply, CardDeleteRequest, CardGetReply, CardImportReply,
    CardImportRequest, CardInfo, CardListReply, CardMetadataReply, CardMetadataSetRequest,
    CardUpdateReply, CardUpdateRequest, CharacterStatsData, ChatSendRequest, CoreStatusReply,
    DiscordStatusReply, DomainStatsData, EmotionTagData, EventPayload, EventSubscriptionReply,
    EventTopic, GatewayAuthReply, GatewayConfigReply, GatewayEvent, GatewayServerFrame,
    HeartbeatData, HeartbeatKind, LipSyncRmsData, MemoryStatsData, PersonaPrompt, ProviderInfo,
    ProviderModelInfo, ProviderStatsData, ProvidersListReply, ProvidersModelsReply, RpcErrorObject,
    RuntimePingReply, RuntimeStatusReply, SessionDeleteReply, SessionDeleteRequest,
    SessionImportReply, SessionImportStatus, SettingsChangedData, SettingsGetReply,
    SettingsSetReply, StatusChangedData, TokenDeltaData, VaultStatsData, VaultStatusReply,
};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/golden")
}

struct Fixture {
    name: &'static str,
    value: serde_json::Value,
}

fn build_fixtures() -> Result<Vec<Fixture>, Box<dyn std::error::Error>> {
    let events: Vec<(&str, EventPayload)> = vec![
        (
            "event.lip_sync_rms.silence",
            EventPayload::LipSyncRms(LipSyncRmsData {
                actor_id: "assistant-1".into(),
                level: 0.0,
                seq: 0,
                ts_ms: 1_700_000_000_000,
            }),
        ),
        (
            "event.lip_sync_rms.basic",
            EventPayload::LipSyncRms(LipSyncRmsData {
                actor_id: "character-7".into(),
                level: 0.42,
                seq: 1024,
                ts_ms: 1_700_000_000_123,
            }),
        ),
        (
            "event.lip_sync_rms.peak",
            EventPayload::LipSyncRms(LipSyncRmsData {
                actor_id: "assistant-1".into(),
                level: 1.0,
                seq: u64::MAX,
                ts_ms: 1_700_000_000_999,
            }),
        ),
        (
            "event.emotion_tag.emotion",
            EventPayload::EmotionTag(EmotionTagData {
                session_id: None,
                actor_id: "character-7".into(),
                tag: "happy".into(),
                kind: anima_channel::wire::CueKind::Emotion,
                intensity: 0.8,
                duration_ms: Some(3000),
                seq: 42,
                ts_ms: 1_700_000_000_200,
            }),
        ),
        (
            "event.emotion_tag.motion_no_duration",
            EventPayload::EmotionTag(EmotionTagData {
                session_id: None,
                actor_id: "character-7".into(),
                tag: "wave".into(),
                kind: anima_channel::wire::CueKind::Motion,
                intensity: 0.6,
                duration_ms: None,
                seq: 43,
                ts_ms: 1_700_000_000_300,
            }),
        ),
        (
            "event.emotion_tag.vfx",
            EventPayload::EmotionTag(EmotionTagData {
                session_id: None,
                actor_id: "character-7".into(),
                tag: "sparkle".into(),
                kind: anima_channel::wire::CueKind::Vfx,
                intensity: 1.0,
                duration_ms: Some(1500),
                seq: 44,
                ts_ms: 1_700_000_000_400,
            }),
        ),
        (
            // Locks the *present* session_id shape; the three fixtures above
            // only pin omission for backward compatibility.
            "event.emotion_tag.with_session",
            EventPayload::EmotionTag(EmotionTagData {
                session_id: Some("sess-abc".into()),
                actor_id: "character-7".into(),
                tag: "curious".into(),
                kind: anima_channel::wire::CueKind::Emotion,
                intensity: 0.7,
                duration_ms: None,
                seq: 45,
                ts_ms: 1_700_000_000_500,
            }),
        ),
        (
            "event.token_delta.partial",
            EventPayload::TokenDelta(TokenDeltaData {
                session_id: "sess-abc".into(),
                message_id: "msg-1".into(),
                delta: "Hello".into(),
                index: 0,
                final_: false,
                seq: 5,
                ts_ms: 1_700_000_000_900,
                reason: None,
            }),
        ),
        (
            "event.token_delta.final",
            EventPayload::TokenDelta(TokenDeltaData {
                session_id: "sess-abc".into(),
                message_id: "msg-1".into(),
                delta: " world".into(),
                index: 1,
                final_: true,
                seq: 6,
                ts_ms: 1_700_000_001_000,
                reason: Some("complete".into()),
            }),
        ),
        (
            "event.presence_changed.online",
            EventPayload::PresenceChanged(anima_channel::wire::PresenceChangedData {
                subject: "user-42".into(),
                state: "online".into(),
                seq: 7,
                ts_ms: 1_700_000_000_500,
            }),
        ),
        (
            "event.presence_changed.offline",
            EventPayload::PresenceChanged(anima_channel::wire::PresenceChangedData {
                subject: "user-42".into(),
                state: "offline".into(),
                seq: 8,
                ts_ms: 1_700_000_000_600,
            }),
        ),
        (
            "event.status_changed.healthy",
            EventPayload::StatusChanged(StatusChangedData {
                core_available: true,
                store_available: true,
                store_health: "ok".into(),
                seq: 100,
                ts_ms: 1_700_000_000_700,
            }),
        ),
        (
            "event.status_changed.unhealthy",
            EventPayload::StatusChanged(StatusChangedData {
                core_available: false,
                store_available: false,
                store_health: "unavailable".into(),
                seq: 101,
                ts_ms: 1_700_000_000_800,
            }),
        ),
        (
            "event.settings_changed.captions",
            EventPayload::SettingsChanged(SettingsChangedData {
                section: "captions".into(),
                seq: 102,
                ts_ms: 1_700_000_000_900,
            }),
        ),
        (
            "event.acp_event.permission",
            EventPayload::AcpEvent(AcpEventData {
                kind: AcpEventKind::Permission,
                session_id: "sess-abc".into(),
                request_id: Some("9001".into()),
                tool_call: Some(serde_json::json!({ "toolCallId": "tc-1", "kind": "read" })),
                options: Some(vec![AcpPermissionOption {
                    option_id: "allow-1".into(),
                    name: "Allow once".into(),
                    kind: "allow_once".into(),
                }]),
                update_kind: None,
                text: None,
                seq: 103,
                ts_ms: 1_700_000_001_000,
            }),
        ),
        (
            "event.acp_event.update",
            EventPayload::AcpEvent(AcpEventData {
                kind: AcpEventKind::Update,
                session_id: "sess-abc".into(),
                request_id: None,
                tool_call: None,
                options: None,
                update_kind: Some("agent_message_chunk".into()),
                text: Some("hi".into()),
                seq: 104,
                ts_ms: 1_700_000_001_100,
            }),
        ),
    ];

    let dto_fixtures: Vec<(&str, serde_json::Value)> = vec![
        (
            "core_status.reply",
            serde_json::to_value(CoreStatusReply {
                app: "anima-daemon".into(),
                version: "0.1.0".into(),
                core_available: true,
                store_available: true,
                store_health: "ok".into(),
                protocol: "airi-channel/1".into(),
                session_count: 10,
                message_count: 42,
            })?,
        ),
        (
            "runtime_ping.reply",
            serde_json::to_value(RuntimePingReply {
                pong: true,
                time: 1_700_000_000,
                uptime_seconds: 3600,
            })?,
        ),
        (
            "runtime_status.reply",
            serde_json::to_value(RuntimeStatusReply {
                app: "airi-slint".into(),
                version: "0.1.0".into(),
                pid: 1234,
                uptime_seconds: 3600,
                protocol: "airi-channel/1".into(),
            })?,
        ),
        (
            "providers_list.reply",
            serde_json::to_value(ProvidersListReply {
                providers: vec![ProviderInfo {
                    id: "openai".into(),
                    kind: "open-ai-compatible".into(),
                    model: "gpt-4o".into(),
                    base_url: "https://api.openai.com/v1".into(),
                    enabled: true,
                    updated_at: 1_700_000_000_000,
                    instance_id: None,
                    label: None,
                    is_primary: false,
                    config: serde_json::json!({ "base_url": "https://api.openai.com/v1", "model": "gpt-4o" }),
                }],
            })?,
        ),
        (
            "providers.models.reply",
            serde_json::to_value(ProvidersModelsReply {
                provider_id: "openai".into(),
                models: vec![ProviderModelInfo {
                    id: "gpt-4o".into(),
                    owned_by: Some("openai".to_string()),
                    name: None,
                    description: None,
                    capabilities: Vec::new(),
                    context_length: None,
                }],
            })?,
        ),
        (
            "settings_get.reply",
            serde_json::to_value(SettingsGetReply {
                section: "tts".into(),
                settings: r#"{"voice":"alloy"}"#.into(),
            })?,
        ),
        (
            "settings_set.reply",
            serde_json::to_value(SettingsSetReply { ok: true })?,
        ),
        (
            "vault_status.reply",
            serde_json::to_value(VaultStatusReply {
                available: true,
                stats: Some(VaultStatsData {
                    chats: DomainStatsData {
                        sessions: 3,
                        messages: 15,
                        bytes: 1024,
                    },
                    memory: MemoryStatsData {
                        summaries: 2,
                        journal_entries: 7,
                        bytes: 512,
                    },
                    providers: ProviderStatsData {
                        count: 1,
                        bytes: 256,
                    },
                    characters: CharacterStatsData {
                        count: 2,
                        bytes: 128,
                    },
                }),
            })?,
        ),
        (
            "gateway_config.reply",
            serde_json::to_value(GatewayConfigReply {
                hostname: "127.0.0.1".into(),
                port: 6121,
            })?,
        ),
        (
            "gateway_auth.reply",
            serde_json::to_value(GatewayAuthReply {
                authenticated: true,
                session_started_ms: 1_700_000_000_000,
            })?,
        ),
        (
            "event_subscribe.reply",
            serde_json::to_value(EventSubscriptionReply {
                topics: EventTopic::ALL.to_vec(),
            })?,
        ),
        (
            "heartbeat.pong",
            serde_json::to_value(HeartbeatData {
                kind: HeartbeatKind::Pong,
                message: Some("💛".into()),
                at: Some(1_700_000_000_000),
            })?,
        ),
        (
            "heartbeat.ping",
            serde_json::to_value(HeartbeatData {
                kind: HeartbeatKind::Ping,
                message: None,
                at: None,
            })?,
        ),
        (
            "rpc.error.invalid_token",
            serde_json::to_value(RpcErrorObject {
                code: "invalid_token".into(),
                message: "invalid token".into(),
            })?,
        ),
        (
            "cards.metadata.reply",
            serde_json::to_value(CardMetadataReply {
                id: "card-7".into(),
                liked: true,
                bookmarked: false,
            })?,
        ),
        (
            "cards.metadata.set.request",
            serde_json::to_value(CardMetadataSetRequest {
                id: "card-7".into(),
                liked: true,
                bookmarked: false,
            })?,
        ),
        (
            "cards.list.reply",
            serde_json::to_value(CardListReply {
                cards: vec![CardInfo {
                    id: "card-7".into(),
                    name: "Aria".into(),
                }],
                truncated: false,
                cursor: Some(serde_json::json!({ "updatedAt": 1_700_000_000_000i64, "rowId": 7 })),
            })?,
        ),
        (
            "cards.get.reply",
            serde_json::to_value(CardGetReply {
                card: Some(
                    serde_json::json!({ "spec": "chara_card_v2", "data": { "name": "Aria" } }),
                ),
            })?,
        ),
        (
            "cards.import.request",
            serde_json::to_value(CardImportRequest {
                card: Some(
                    serde_json::json!({ "spec": "chara_card_v2", "data": { "name": "Aria" } }),
                ),
                png_base64: None,
            })?,
        ),
        (
            "cards.import.reply",
            serde_json::to_value(CardImportReply {
                id: "card-7".into(),
                name: "Aria".into(),
                renamed: false,
            })?,
        ),
        (
            "cards.create.request",
            serde_json::to_value(CardCreateRequest {
                name: "Aria".into(),
                document: serde_json::json!({ "spec": "chara_card_v2", "data": { "name": "Aria" } }),
            })?,
        ),
        (
            "cards.create.reply",
            serde_json::to_value(CardCreateReply {
                id: "card-7".into(),
                name: "Aria".into(),
            })?,
        ),
        (
            "cards.update.request",
            serde_json::to_value(CardUpdateRequest {
                id: "card-7".into(),
                name: None,
                document: serde_json::json!({ "spec": "chara_card_v2", "data": { "name": "Aria" } }),
            })?,
        ),
        (
            "cards.update.reply",
            serde_json::to_value(CardUpdateReply { updated: true })?,
        ),
        (
            "cards.delete.request",
            serde_json::to_value(CardDeleteRequest {
                id: "card-7".into(),
            })?,
        ),
        (
            "cards.delete.reply",
            serde_json::to_value(CardDeleteReply { deleted: true })?,
        ),
        (
            "chat.send.request",
            serde_json::to_value(ChatSendRequest {
                session_id: "sess-abc".into(),
                content: "Hello, Anima!".into(),
                gen_ui: false,
                persona: None,
                attachments: Vec::new(),
                tools_enabled: None,
                trigger_only: false,
                scene_hint: None,
            })?,
        ),
        (
            "chat.send.persona.request",
            serde_json::to_value(ChatSendRequest {
                session_id: "sess-persona".into(),
                content: "Hello with persona!".into(),
                gen_ui: false,
                persona: Some(PersonaPrompt {
                    system_prompt: Some("SYS".into()),
                    nickname: Some("Ari".into()),
                    description: Some("A curious companion".into()),
                    personality: Some("Playful".into()),
                    scenario: Some("A sunny balcony".into()),
                    greetings: Some(vec!["Hi!".into(), "Hello!".into()]),
                    acting_directives: Some(vec!["ACT1".into(), "ACT2".into()]),
                    artistry_instruction: Some("ART".into()),
                    text_journal_instruction: Some("JOURNAL".into()),
                    sandbox_instruction: Some("SANDBOX".into()),
                    dating_sim_premise: Some("PREMISE".into()),
                    dating_sim_appearances: Some("LOOKS".into()),
                    dating_sim_scene: Some("PLACE".into()),
                }),
                attachments: Vec::new(),
                tools_enabled: None,
                trigger_only: false,
                scene_hint: None,
            })?,
        ),
        (
            "sessions.delete.request",
            serde_json::to_value(SessionDeleteRequest {
                session_id: "sess-abc".into(),
            })?,
        ),
        (
            "sessions.delete.reply",
            serde_json::to_value(SessionDeleteReply { deleted: true })?,
        ),
        (
            "capabilities.reply",
            serde_json::to_value(CapabilitiesReply {
                has_expressions: true,
                has_motions: true,
                expression_count: 12,
                motion_count: 30,
                vocab_limit: 64,
                truncated: false,
            })?,
        ),
        (
            "discord_status.reply",
            serde_json::to_value(DiscordStatusReply {
                running: true,
                has_token: true,
            })?,
        ),
        (
            "sessions.import.reply",
            serde_json::to_value(SessionImportReply {
                status: SessionImportStatus::Applied,
                revision: 1_700_000_000_123,
            })?,
        ),
        (
            "provider.validation.state",
            serde_json::to_value(ProviderValidationState {
                instance_id: "openai-main".into(),
                validated: true,
                validation_bypassed: false,
                hash: ProviderValidationHash {
                    algorithm: "sha256".into(),
                    // sha256 of "test" — a digest of public input, never a credential.
                    value: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
                        .into(),
                },
            })?,
        ),
        (
            "asset.catalog.manifest",
            serde_json::to_value(AssetCatalogManifest {
                catalog_id: "models".into(),
                revision: "2026-11-27T00:00:00Z".into(),
                entries: vec![AssetCatalogEntry {
                    asset_id: "kokoro-v1".into(),
                    kind: "model".into(),
                    size_bytes: 320 * 1024 * 1024,
                    // sha256 of the empty string — an integrity fixture digest.
                    content_hash:
                        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
                    mime_type: Some("application/octet-stream".into()),
                }],
                max_asset_bytes: 512 * 1024 * 1024,
                truncated: false,
            })?,
        ),
        (
            "asset.download.metadata",
            serde_json::to_value(AssetDownloadMetadata {
                catalog_id: "models".into(),
                asset_id: "kokoro-v1".into(),
                size_bytes: 320 * 1024 * 1024,
                content_hash: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
                    .into(),
                max_data_bytes: ASSET_METADATA_MAX_DATA_BYTES,
            })?,
        ),
    ];

    let mut fixtures: Vec<Fixture> = Vec::new();
    for (name, payload) in &events {
        let event = GatewayEvent::new(payload.topic(), payload.clone());
        let frame = GatewayServerFrame::event(event);
        let value = serde_json::to_value(&frame)?;
        fixtures.push(Fixture { name, value });
    }
    for (name, value) in &dto_fixtures {
        fixtures.push(Fixture {
            name,
            value: value.clone(),
        });
    }
    Ok(fixtures)
}

fn write_fixtures() -> Result<Vec<(String, String)>, Box<dyn std::error::Error>> {
    let dir = fixtures_dir();
    std::fs::create_dir_all(&dir)?;
    let fixtures = build_fixtures()?;
    let mut written = Vec::new();
    for f in &fixtures {
        let json = serde_json::to_string_pretty(&f.value)?;
        let json = format!("{json}\n");
        std::fs::write(dir.join(format!("{}.json", f.name)), &json)?;
        written.push((f.name.to_string(), json));
    }
    Ok(written)
}

fn check_fixtures() -> Result<(), Box<dyn std::error::Error>> {
    // Read-only drift check: build expected data in memory and diff it against
    // the checked-in files. This MUST NOT rewrite fixtures, or a stale fixture
    // would pass the check by being silently updated first.
    let dir = fixtures_dir();
    let expected = build_fixtures()?;
    let mut stale = Vec::new();
    for f in &expected {
        let json = serde_json::to_string_pretty(&f.value)?;
        let json = format!("{json}\n");
        let path = dir.join(format!("{}.json", f.name));
        let current = std::fs::read_to_string(&path).map_err(|e| {
            format!(
                "cannot read {}: {e} (run the exporter once to create it)",
                path.display()
            )
        })?;
        if current != json {
            stale.push(f.name);
        }
    }
    if !stale.is_empty() {
        eprintln!(
            "error: {} fixture(s) are stale. Run `cargo run -p anima-channel --example export-golden-fixtures` and commit the result.",
            stale.len()
        );
        for name in &stale {
            eprintln!("  stale: {name}");
        }
        return Err("stale golden fixtures".into());
    }
    println!("ok: all {} golden fixtures are up to date", expected.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// airi-jy5: `--check` must reject a drifted fixture without rewriting it.
    /// We prove the read-only path by temporarily modifying the real fixtures
    /// dir, running check, and confirming the file was not changed.
    #[test]
    fn check_does_not_rewrite_fixtures() {
        let dir = fixtures_dir();
        let fixture_name = "core_status.reply.json";
        let fixture_path: PathBuf = dir.join(fixture_name);
        let original = std::fs::read_to_string(&fixture_path).unwrap();

        // Inject a deliberate mutation.
        let mutated = format!("{original}\nX");
        std::fs::write(&fixture_path, &mutated).unwrap();
        let mutated_bytes = std::fs::read(&fixture_path).unwrap();

        // check_fixtures() must fail because the fixture is stale.
        let result = check_fixtures();
        assert!(result.is_err(), "check must fail on stale fixtures");

        // The fixture file must be unchanged after the check.
        let after = std::fs::read(&fixture_path).unwrap();
        assert_eq!(
            after, mutated_bytes,
            "fixture file was rewritten by --check"
        );

        // Restore the original fixture.
        std::fs::write(&fixture_path, original).unwrap();
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let check = std::env::args().skip(1).any(|arg| arg == "--check");
    if check {
        check_fixtures()
    } else {
        let written = write_fixtures()?;
        for (name, _) in &written {
            println!("wrote {name}.json");
        }
        Ok(())
    }
}
