// SPDX-License-Identifier: MIT
//! Real loopback WebSocket E2E suite for `anima-daemon` (Lane R2):
//! - Providers lifecycle, model discovery, validation & voice designs (15 verbs)
//! - Chat SSE streaming (`token.delta` + ACT-marker `emotion.tag`), cancel & persistence (2 verbs + `chat.history`)
//! - One-shot `llm.complete`, `vision.describe`, `dating_sim.generate_narrative` & `stmm.rebuild*` (6 verbs)
//! - Speech synthesis and whole-clip transcription (2 verbs), historical topic subscriptions and unknown methods
//! - Discord stub lifecycle, MCP registry + stdio JSON-RPC 2.0, and ALL 13 ACP verbs with
//!   deferred same-socket permission multiplexing + `acp.event` + `settings.changed` (23 verbs)
//! - 111/111 live gateway verb completeness proof across Lane R1 + Lane R2.

mod common;

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use common::{minimal_wav_pcm_bytes, MockOpenAiServer, TestDaemon, WsClient, WsFrame};
use serde_json::{json, Value};

/// Tiny valid 1x1 RGBA PNG encoded as bytes (used for `vision.describe`).
fn tiny_png_bytes() -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 1, 1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer
        .write_image_data(&[255, 0, 128, 255])
        .expect("png pixels");
    drop(writer);
    out
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after epoch")
        .as_millis() as i64
}

/// Configure `openai` provider in `daemon` pointing at `mock.base_url()` and make it active.
async fn configure_mock_openai_provider(
    client: &mut WsClient,
    mock: &MockOpenAiServer,
    api_key: &str,
    model: &str,
) {
    let saved = client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "openai",
                "definitionId": "openai",
                "kind": "open-ai-compatible",
                "baseUrl": mock.base_url(),
                "apiKey": api_key,
                "model": model,
                "enabled": true,
                "setPrimary": true
            }),
        )
        .await;
    assert_eq!(saved["ok"], true);
    assert_eq!(saved["id"], "openai");
}

/// Send an RPC request with an explicit integer `id` without blocking for its reply.
async fn send_rpc_raw(client: &mut WsClient, action: &str, payload: Value, id: u64) {
    client
        .send_raw(json!({
            "type": "rpc",
            "action": action,
            "payload": payload,
            "id": id
        }))
        .await;
}

/// Write an executable helper script inside `dir` and return its path.
fn write_temp_script(dir: &Path, filename: &str, contents: &str) -> PathBuf {
    let path = dir.join(filename);
    fs::write(&path, contents).expect("write helper script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .expect("chmod +x helper script");
    }
    path
}

/// Minimal loopback HTTP mock MCP registry server (`mcp.list_servers`).
struct MockMcpRegistryServer {
    port: u16,
    shutdown: Arc<AtomicBool>,
    last_request_line: Arc<Mutex<Option<String>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl MockMcpRegistryServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock mcp registry");
        let port = listener.local_addr().expect("registry local_addr").port();
        let shutdown = Arc::new(AtomicBool::new(false));
        let last_request_line = Arc::new(Mutex::new(None));

        let shutdown_bg = Arc::clone(&shutdown);
        let req_bg = Arc::clone(&last_request_line);
        let thread = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if shutdown_bg.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(mut stream) = incoming else { continue };
                if shutdown_bg.load(Ordering::Relaxed) {
                    break;
                }
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let mut reader = BufReader::new(stream.try_clone().expect("clone registry stream"));
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).unwrap_or(0) > 0 {
                    *req_bg.lock().unwrap() = Some(req_line.trim().to_string());
                }
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                }
                let body = serde_json::to_vec(&json!({
                    "servers": [
                        {
                            "server": {
                                "name": "mock-observatory-mcp",
                                "description": "Deterministic local observatory MCP server",
                                "version": "1.2.3",
                                "websiteUrl": "http://127.0.0.1/mock-observatory"
                            }
                        }
                    ]
                }))
                .unwrap();
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });

        Self {
            port,
            shutdown,
            last_request_line,
            thread: Some(thread),
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/v0/servers", self.port)
    }

    fn last_request_line(&self) -> Option<String> {
        self.last_request_line.lock().unwrap().clone()
    }
}

impl Drop for MockMcpRegistryServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

// ============================================================================
// 1. Providers Lifecycle, Validation, Models & Voice Designs (15 verbs)
// ============================================================================

#[tokio::test]
async fn e2e_ws_providers_lifecycle_and_voice_designs() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;

    let raw_secret = "sk-e2e-super-secret-provider-key-99999";

    // 1. providers.catalog
    let catalog = client.rpc_expect_ok("providers.catalog", json!({})).await;
    assert!(
        !catalog["version"].as_str().unwrap_or("").is_empty(),
        "catalog version should be populated: {catalog}"
    );
    assert!(
        catalog["platforms"].is_array() && !catalog["platforms"].as_array().unwrap().is_empty(),
        "catalog platforms should be non-empty"
    );
    assert!(
        catalog["models"].is_array() && !catalog["models"].as_array().unwrap().is_empty(),
        "catalog models should be non-empty"
    );

    // 2. providers.registry
    let registry = client.rpc_expect_ok("providers.registry", json!({})).await;
    let reg_rows = registry["providers"]
        .as_array()
        .expect("registry.providers array");
    assert!(
        reg_rows.iter().any(|r| r["id"] == "openai"),
        "registry must contain openai"
    );
    assert!(
        reg_rows.iter().any(|r| r["id"] == "airi-audio-server"),
        "registry must contain airi-audio-server"
    );
    assert!(
        reg_rows
            .iter()
            .any(|r| r["id"] == "openai-compatible-audio-transcription"),
        "registry must contain the compatible transcription provider"
    );

    // Probe an unsaved definition before it has a named-only account. A bare
    // definition must never borrow a sibling's saved configuration.
    let inline_secret = "sk-unsaved-probe-secret-777";
    let models_unsaved = client
        .rpc_expect_ok(
            "providers.models",
            json!({
                "definitionId": "openai-compatible",
                "config": {
                    "apiKey": inline_secret,
                    "baseUrl": mock.base_url()
                }
            }),
        )
        .await;
    assert_eq!(models_unsaved["providerId"], "openai-compatible");
    assert!(
        !models_unsaved.to_string().contains(inline_secret),
        "providers.models leaked inline apiKey"
    );
    assert_eq!(models_unsaved["models"].as_array().unwrap().len(), 2);

    // 3. providers.save (primary `openai` + named secondary `openai-compatible` instance)
    configure_mock_openai_provider(&mut client, &mock, raw_secret, "mock-gpt-4o").await;
    let save_secondary = client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "openai-compatible",
                "definitionId": "openai-compatible",
                "kind": "open-ai-compatible",
                "instanceId": "secondary",
                "label": "Secondary Mock",
                "baseUrl": mock.base_url(),
                "apiKey": "sk-secondary-secret-88888",
                "model": "mock-mini",
                "enabled": true
            }),
        )
        .await;
    assert_eq!(save_secondary["ok"], true);

    // 4. providers.list — secrets MUST NEVER appear on the wire!
    let listed = client.rpc_expect_ok("providers.list", json!({})).await;
    let list_str = listed.to_string();
    assert!(
        !list_str.contains(raw_secret),
        "providers.list leaked primary apiKey: {list_str}"
    );
    assert!(
        !list_str.contains("sk-secondary-secret-88888"),
        "providers.list leaked secondary apiKey: {list_str}"
    );
    let providers = listed["providers"].as_array().expect("providers array");
    assert!(
        providers.iter().any(|p| p["id"] == "openai"),
        "saved openai provider missing from providers.list: {listed}"
    );

    // 5. providers.get_instance — primary and named instance, both secret-free!
    let primary_inst = client
        .rpc_expect_ok(
            "providers.get_instance",
            json!({ "providerId": "openai", "instanceId": "" }),
        )
        .await;
    assert_eq!(primary_inst["id"], "openai");
    assert_eq!(primary_inst["enabled"], true);
    assert!(
        !primary_inst.to_string().contains(raw_secret),
        "providers.get_instance leaked raw secret: {primary_inst}"
    );

    let sec_inst = client
        .rpc_expect_ok(
            "providers.get_instance",
            json!({ "providerId": "openai-compatible", "instanceId": "secondary" }),
        )
        .await;
    assert_eq!(sec_inst["id"], "openai-compatible");
    assert_eq!(sec_inst["instanceId"], "secondary");
    assert_eq!(sec_inst["label"], "Secondary Mock");
    assert!(!sec_inst.to_string().contains("sk-secondary-secret-88888"));

    // 6. providers.validate — live probe against MockOpenAiServer + cache hit + unknown rejection.
    let val_first = client
        .rpc_expect_ok(
            "providers.validate",
            json!({ "definitionId": "openai", "force": true }),
        )
        .await;
    assert_eq!(val_first["valid"], true, "expected valid=true: {val_first}");
    assert_eq!(val_first["hasCredentials"], true);
    assert_eq!(val_first["cached"], false);

    let val_cached = client
        .rpc_expect_ok(
            "providers.validate",
            json!({ "definitionId": "openai", "force": false }),
        )
        .await;
    assert_eq!(val_cached["valid"], true);
    assert_eq!(val_cached["cached"], true);

    client
        .rpc_expect_err(
            "providers.validate",
            json!({ "definitionId": "nonexistent-provider-xyz" }),
            "rpc_handler_error",
        )
        .await;

    // 7. providers.models — discover models using the saved primary account.
    let models_saved = client
        .rpc_expect_ok("providers.models", json!({ "providerId": "openai" }))
        .await;
    assert_eq!(models_saved["providerId"], "openai");
    let model_ids: Vec<&str> = models_saved["models"]
        .as_array()
        .expect("models array")
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert!(
        model_ids.contains(&"mock-gpt-4o") && model_ids.contains(&"mock-mini"),
        "expected mock models from MockOpenAiServer, got {model_ids:?}"
    );

    // 8. providers.voices — built-in Kokoro & Ming3 voice catalogs.
    let kokoro_voices = client
        .rpc_expect_ok("providers.voices", json!({ "providerId": "kokoro-local" }))
        .await;
    assert!(
        !kokoro_voices["voices"]
            .as_array()
            .expect("voices array")
            .is_empty(),
        "kokoro-local should expose built-in voices"
    );
    let ming_voices = client
        .rpc_expect_ok("providers.voices", json!({ "providerId": "ming3-local" }))
        .await;
    assert!(
        !ming_voices["voices"].as_array().unwrap().is_empty(),
        "ming3-local should expose built-in voices"
    );

    // 9. providers.capabilities — chat and speech definitions.
    let cap_openai = client
        .rpc_expect_ok("providers.capabilities", json!({ "providerId": "openai" }))
        .await;
    assert_eq!(cap_openai["providerId"], "openai");
    assert_eq!(cap_openai["category"], "chat");
    let cap_speech = client
        .rpc_expect_ok(
            "providers.capabilities",
            json!({ "providerId": "airi-audio-server" }),
        )
        .await;
    assert_eq!(cap_speech["providerId"], "airi-audio-server");
    assert_eq!(cap_speech["category"], "speech");
    assert_eq!(cap_speech["speechSynthesize"], true);

    // 10. providers.load_model — remote no-op + client-side adapter note.
    let load_remote = client
        .rpc_expect_ok("providers.load_model", json!({ "providerId": "openai" }))
        .await;
    assert_eq!(load_remote["providerId"], "openai");
    assert_eq!(load_remote["loaded"], false);

    let load_client = client
        .rpc_expect_ok(
            "providers.load_model",
            json!({ "providerId": "whisper-local" }),
        )
        .await;
    assert_eq!(load_client["loaded"], false);
    assert!(load_client["note"]
        .as_str()
        .unwrap_or("")
        .contains("client-side"));

    // 11. providers.dispose_instance — remote vs daemon-held kokoro-local.
    let disp_remote = client
        .rpc_expect_ok(
            "providers.dispose_instance",
            json!({ "providerId": "openai" }),
        )
        .await;
    assert_eq!(disp_remote["disposed"], false);

    let disp_kokoro = client
        .rpc_expect_ok(
            "providers.dispose_instance",
            json!({ "providerId": "kokoro-local" }),
        )
        .await;
    assert_eq!(disp_kokoro["disposed"], true);

    // 12–14. providers.voice_designs.{save,list,delete} + live `settings.changed`.
    client.subscribe(&["settings.changed"]).await;
    let design_id = "ming-design-0123456789abcdef";
    let vd_saved = client
        .rpc_expect_ok(
            "providers.voice_designs.save",
            json!({
                "providerId": "ming3-local",
                "design": {
                    "id": design_id,
                    "name": "Warm Observatory Alto",
                    "designPrompt": "Calm, warm alto narrator with gentle pacing"
                }
            }),
        )
        .await;
    assert_eq!(vd_saved["ok"], true);
    assert_eq!(vd_saved["design"]["id"], design_id);

    let ev_save = client
        .next_event("settings.changed", Duration::from_secs(5))
        .await;
    assert_eq!(ev_save["topic"], "settings.changed");

    let vd_list = client
        .rpc_expect_ok(
            "providers.voice_designs.list",
            json!({ "providerId": "ming3-local" }),
        )
        .await;
    let designs = vd_list["designs"].as_array().expect("designs array");
    assert_eq!(designs.len(), 1);
    assert_eq!(designs[0]["id"], design_id);

    let vd_del = client
        .rpc_expect_ok(
            "providers.voice_designs.delete",
            json!({ "providerId": "ming3-local", "id": design_id }),
        )
        .await;
    assert_eq!(vd_del["ok"], true);
    assert_eq!(vd_del["deleted"], true);

    let ev_del = client
        .next_event("settings.changed", Duration::from_secs(5))
        .await;
    assert_eq!(ev_del["topic"], "settings.changed");

    let vd_list_after = client
        .rpc_expect_ok(
            "providers.voice_designs.list",
            json!({ "providerId": "ming3-local" }),
        )
        .await;
    assert!(vd_list_after["designs"].as_array().unwrap().is_empty());

    // 15. providers.delete — delete secondary instance, then primary instance.
    let del_sec = client
        .rpc_expect_ok(
            "providers.delete",
            json!({ "id": "openai-compatible", "instanceId": "secondary" }),
        )
        .await;
    assert_eq!(del_sec["deleted"], true);

    let del_pri = client
        .rpc_expect_ok(
            "providers.delete",
            json!({ "id": "openai", "instanceId": "" }),
        )
        .await;
    assert_eq!(del_pri["deleted"], true);

    let listed_empty = client.rpc_expect_ok("providers.list", json!({})).await;
    assert!(
        listed_empty["providers"].as_array().unwrap().is_empty(),
        "expected empty provider list after deleting all instances: {listed_empty}"
    );

    client.close().await;
}

// ============================================================================
// 2. Chat SSE Streaming (`token.delta` + ACT `emotion.tag`) & Mid-Stream Cancel
// ============================================================================

#[tokio::test]
async fn e2e_ws_chat_streaming_act_cues_and_cancel() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;

    configure_mock_openai_provider(&mut client, &mock, "sk-chat-e2e-key", "mock-gpt-4o").await;

    // Subscribe to both streaming topics before starting the turn.
    let sub = client.subscribe(&["token.delta", "emotion.tag"]).await;
    let topics: Vec<&str> = sub["topics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(topics.contains(&"token.delta"));
    assert!(topics.contains(&"emotion.tag"));

    // Fail-closed guard: daemon-owned prompt keys (`system`, `a2ui`) must be rejected.
    client
        .rpc_expect_err(
            "chat.send",
            json!({ "content": "hi", "system": "override" }),
            "rpc_handler_error",
        )
        .await;
    client
        .rpc_expect_err(
            "chat.send",
            json!({ "content": "hi", "a2ui": true }),
            "rpc_handler_error",
        )
        .await;

    // Stream an ACT marker split across two SSE chunks to verify CueParser reassembly
    // and live `emotion.tag` + `token.delta` delivery over the real WS.
    mock.set_chat_chunks(vec![
        "Hello from the observatory! ".to_string(),
        r#"<|ACT:emotion="joy""#.to_string(),
        r#",intensity="0.85",duration_ms="2500",actor="hiyori"|>"#.to_string(),
        " Look at Orion tonight.".to_string(),
    ]);

    let ack = client
        .rpc_expect_ok(
            "chat.send",
            json!({
                "sessionId": "",
                "content": "Hi Hiyori, how is the sky tonight?",
                "persona": { "systemPrompt": "You are Hiyori at the observatory." }
            }),
        )
        .await;
    assert_eq!(ack["accepted"], true);
    let session_id = ack["sessionId"].as_str().expect("sessionId").to_string();
    let message_id = ack["messageId"].as_str().expect("messageId").to_string();
    assert!(!session_id.is_empty());
    assert!(!message_id.is_empty());

    // Collect `token.delta` frames until `final: true` with `reason: "complete"`.
    let mut partial_indices = Vec::new();
    let mut combined_text = String::new();
    let mut terminal_event: Option<Value> = None;

    for _ in 0..32 {
        let ev = client
            .next_event_matching(
                "token.delta",
                |v| v["data"]["session_id"] == session_id,
                Duration::from_secs(10),
            )
            .await;
        let data = &ev["data"];
        assert_eq!(data["message_id"], message_id);
        assert!(data["seq"].as_u64().unwrap_or(0) > 0);
        assert!(data["ts_ms"].as_u64().unwrap_or(0) > 0);
        if data["final"].as_bool() == Some(true) {
            terminal_event = Some(ev);
            break;
        }
        partial_indices.push(data["index"].as_u64().expect("delta index"));
        combined_text.push_str(data["delta"].as_str().unwrap_or(""));
    }

    let term = terminal_event.expect("expected final token.delta event");
    assert_eq!(term["data"]["reason"], "complete");
    assert!(
        !partial_indices.is_empty(),
        "expected at least one non-final token.delta"
    );
    for (expected_idx, actual_idx) in partial_indices.iter().enumerate() {
        assert_eq!(
            *actual_idx, expected_idx as u64,
            "token.delta indices must be strictly 0-based sequential"
        );
    }
    assert!(
        combined_text.contains("Hello from the observatory!")
            && combined_text.contains("Look at Orion tonight."),
        "streamed text missing expected content: {combined_text:?}"
    );

    // Live `emotion.tag` event derived from the streamed `<|ACT:emotion="joy",...|>` marker!
    let emotion_ev = client
        .next_event_matching(
            "emotion.tag",
            |v| v["data"]["session_id"] == session_id,
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(emotion_ev["topic"], "emotion.tag");
    assert_eq!(emotion_ev["data"]["tag"], "joy");
    assert_eq!(emotion_ev["data"]["kind"], "emotion");
    assert_eq!(emotion_ev["data"]["actor_id"], "hiyori");
    assert_eq!(emotion_ev["data"]["duration_ms"], 2500);
    let intensity = emotion_ev["data"]["intensity"]
        .as_f64()
        .expect("intensity f64");
    assert!(
        (intensity - 0.85).abs() < 0.01,
        "unexpected emotion intensity: {intensity}"
    );

    // Verify user turn + final assistant message persisted to SQLite via `chat.history`.
    let history = client
        .rpc_expect_ok("chat.history", json!({ "session_id": session_id }))
        .await;
    let messages = history["messages"].as_array().expect("messages array");
    assert!(
        messages.len() >= 2,
        "expected user + assistant messages persisted, got: {history}"
    );
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], "Hi Hiyori, how is the sky tonight?");
    let assistant_msg = messages
        .iter()
        .find(|m| m["role"] == "assistant")
        .expect("assistant message in chat.history");
    assert!(
        assistant_msg["content"]
            .as_str()
            .unwrap_or("")
            .contains("Look at Orion tonight."),
        "assistant message did not persist streamed text: {assistant_msg}"
    );

    // --- Mid-stream `chat.cancel` with chunk delay ---
    mock.set_chat_chunks((0..15).map(|i| format!("chunk-{i} ")).collect());
    mock.set_chat_chunk_delay(Duration::from_millis(120));

    let cancel_ack = client
        .rpc_expect_ok(
            "chat.send",
            json!({ "sessionId": "", "content": "Count slowly please." }),
        )
        .await;
    let cancel_sid = cancel_ack["sessionId"]
        .as_str()
        .expect("cancel sessionId")
        .to_string();

    // Wait for the first partial delta so we know the generation is actively streaming.
    let first_chunk = client
        .next_event_matching(
            "token.delta",
            |v| {
                v["data"]["session_id"] == cancel_sid && v["data"]["final"].as_bool() == Some(false)
            },
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(first_chunk["data"]["index"], 0);

    // Cancel mid-stream!
    let cancel_reply = client
        .rpc_expect_ok("chat.cancel", json!({ "sessionId": cancel_sid }))
        .await;
    assert_eq!(cancel_reply["cancelled"], true);

    // Expect a terminal `token.delta` with `final: true, reason: "cancelled"`.
    let cancelled_ev = client
        .next_event_matching(
            "token.delta",
            |v| {
                v["data"]["session_id"] == cancel_sid
                    && v["data"]["final"].as_bool() == Some(true)
                    && v["data"]["reason"] == "cancelled"
            },
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(cancelled_ev["data"]["final"], true);
    assert_eq!(cancelled_ev["data"]["reason"], "cancelled");

    // Cancelling an idle / unknown session returns `cancelled: false`.
    let idle_cancel = client
        .rpc_expect_ok(
            "chat.cancel",
            json!({ "sessionId": "no-such-active-session" }),
        )
        .await;
    assert_eq!(idle_cancel["cancelled"], false);

    client.close().await;
}

// ============================================================================
// 3. `llm.complete`, `vision.describe`, `dating_sim.generate_narrative`,
//    `stmm.rebuild`, `stmm.rebuild_today`, `stmm.ensure_yesterday` (6 verbs)
// ============================================================================

#[tokio::test]
async fn e2e_ws_llm_vision_dating_narrative_and_stmm_rebuilds() {
    // Run just this daemon at a fixed offset near local noon so neither DST
    // nor midnight can move the seeded days between import and generation.
    // POSIX TZ offsets count hours west of UTC.
    let now_ms = now_epoch_ms();
    let utc_hour = now_ms / 3_600_000 % 24;
    let daemon = TestDaemon::start_with_config(common::TestDaemonConfig {
        extra_env: vec![("TZ".into(), format!("UTC{}", utc_hour - 12))],
        ..Default::default()
    });
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;

    configure_mock_openai_provider(&mut client, &mock, "sk-llm-e2e-key", "mock-gpt-4o").await;

    // --- 1. `llm.complete` ---
    // Rejects client-supplied credentials (apiKey / baseUrl).
    client
        .rpc_expect_err(
            "llm.complete",
            json!({
                "apiKey": "sk-forged",
                "messages": [{ "role": "user", "content": "hi" }]
            }),
            "rpc_handler_error",
        )
        .await;
    client
        .rpc_expect_err(
            "llm.complete",
            json!({
                "baseUrl": "http://127.0.0.1:9999/v1",
                "messages": [{ "role": "user", "content": "hi" }]
            }),
            "rpc_handler_error",
        )
        .await;

    // Plain text completion.
    mock.set_chat_chunks(vec!["Clear skies over Tokyo.".to_string()]);
    mock.set_chat_response("Clear skies over Tokyo.");
    let comp_text = client
        .rpc_expect_ok(
            "llm.complete",
            json!({
                "messages": [
                    { "role": "system", "content": "Be concise." },
                    { "role": "user", "content": "Forecast?" }
                ],
                "temperature": 0.2,
                "maxTokens": 128
            }),
        )
        .await;
    assert_eq!(comp_text["text"], "Clear skies over Tokyo.");
    assert_eq!(comp_text["providerId"], "openai");
    assert_eq!(comp_text["model"], "mock-gpt-4o");

    // Structured JSON mode completion.
    let json_reply = r#"{"mood":"calm","rating":5}"#;
    mock.set_chat_chunks(vec![json_reply.to_string()]);
    mock.set_chat_response(json_reply);
    let comp_json = client
        .rpc_expect_ok(
            "llm.complete",
            json!({
                "messages": [{ "role": "user", "content": "Return JSON." }],
                "responseFormat": "json",
                "schema": {
                    "type": "object",
                    "properties": { "mood": { "type": "string" }, "rating": { "type": "integer" } }
                }
            }),
        )
        .await;
    assert_eq!(comp_json["json"]["mood"], "calm");
    assert_eq!(comp_json["json"]["rating"], 5);

    // --- 2. `vision.describe` ---
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(tiny_png_bytes());
    // Rejects client-supplied credentials and disallowed MIME types.
    client
        .rpc_expect_err(
            "vision.describe",
            json!({
                "apiKey": "sk-forged",
                "imageB64": png_b64,
                "mimeType": "image/png"
            }),
            "rpc_handler_error",
        )
        .await;
    client
        .rpc_expect_err(
            "vision.describe",
            json!({
                "baseUrl": "http://127.0.0.1:9999/v1",
                "imageB64": png_b64,
                "mimeType": "image/png"
            }),
            "rpc_handler_error",
        )
        .await;
    client
        .rpc_expect_err(
            "vision.describe",
            json!({
                "imageB64": png_b64,
                "mimeType": "application/pdf"
            }),
            "rpc_handler_error",
        )
        .await;

    mock.clear_requests();
    mock.set_chat_chunks(vec!["A vivid magenta 1x1 test pixel.".to_string()]);
    mock.set_chat_response("A vivid magenta 1x1 test pixel.");
    let vis = client
        .rpc_expect_ok(
            "vision.describe",
            json!({
                "imageB64": png_b64,
                "mimeType": "image/png",
                "prompt": "Describe this pixel."
            }),
        )
        .await;
    assert_eq!(vis["caption"], "A vivid magenta 1x1 test pixel.");
    assert_eq!(vis["providerId"], "openai");
    assert_eq!(vis["model"], "mock-gpt-4o");
    let vis_reqs = mock.requests();
    assert!(
        vis_reqs
            .iter()
            .any(|r| { String::from_utf8_lossy(&r.body).contains("data:image/png;base64,") }),
        "vision.describe should forward base64 image data URL to upstream provider"
    );

    // --- 3. `dating_sim.generate_narrative` ---
    client
        .rpc_expect_err(
            "dating_sim.generate_narrative",
            json!({ "apiKey": "sk-forged", "context": "We met at the observatory." }),
            "rpc_handler_error",
        )
        .await;

    let narrative_json = r#"{"subtitle":"Hiyori tilts the brass telescope toward Orion.","topics":["Ask about Betelgeuse","Pour hot cocoa","Watch in quiet awe","Sketch the constellation"]}"#;
    mock.set_chat_chunks(vec![narrative_json.to_string()]);
    mock.set_chat_response(narrative_json);
    let narr = client
        .rpc_expect_ok(
            "dating_sim.generate_narrative",
            json!({
                "characterId": "char-hiyori",
                "universeId": "univ-tokyo",
                "context": "User: Ready to look at Orion?\nHiyori: Always!",
                "mood": 78.0,
                "intimacy": 62.5
            }),
        )
        .await;
    assert_eq!(
        narr["subtitle"],
        "Hiyori tilts the brass telescope toward Orion."
    );
    let choices = narr["choices"].as_array().expect("choices array");
    assert_eq!(choices.len(), 4);
    assert_eq!(choices[0], "Ask about Betelgeuse");
    assert_eq!(narr["providerId"], "openai");

    // --- 4. `stmm.ensure_yesterday`, `stmm.rebuild_today`, `stmm.rebuild` ---
    let yesterday_ms = now_ms - 24 * 60 * 60 * 1000;

    // Seed a session for TODAY and a session for YESTERDAY via `sessions.import`.
    for (sid, ts, user_msg, asst_msg) in [
        (
            "sess-stmm-today",
            now_ms,
            "Let us catalog Orion tonight.",
            "I brought the star charts for Orion.",
        ),
        (
            "sess-stmm-yesterday",
            yesterday_ms,
            "Yesterday we calibrated the lens.",
            "The mirror alignment came out razor sharp.",
        ),
    ] {
        let jsonl = format!(
            "{}\n{}\n{}\n",
            json!({
                "type": "session",
                "session": {
                    "id": sid,
                    "title": sid,
                    "created_at": ts,
                    "updated_at": ts + 2000,
                    "metadata": { "characterId": "char-hiyori", "universeId": "univ-tokyo" }
                }
            }),
            json!({
                "type": "message",
                "message": {
                    "id": format!("{sid}-m1"),
                    "session_id": sid,
                    "role": "user",
                    "content": user_msg,
                    "created_at": ts + 500,
                    "metadata": {}
                }
            }),
            json!({
                "type": "message",
                "message": {
                    "id": format!("{sid}-m2"),
                    "session_id": sid,
                    "role": "assistant",
                    "content": asst_msg,
                    "created_at": ts + 1000,
                    "metadata": {}
                }
            })
        );
        let imp = client
            .rpc_expect_ok("sessions.import", json!({ "jsonl": jsonl }))
            .await;
        assert_eq!(imp["status"], "applied");
    }

    let summary_text = "Stargazing and telescope calibration session with Hiyori.";
    mock.set_chat_chunks(vec![summary_text.to_string()]);
    mock.set_chat_response(summary_text);

    // 4a. stmm.ensure_yesterday -> creates yesterday's summary once, then idempotent false.
    let ens1 = client
        .rpc_expect_ok(
            "stmm.ensure_yesterday",
            json!({
                "character_id": "char-hiyori",
                "universe_id": "univ-tokyo"
            }),
        )
        .await;
    assert_eq!(
        ens1["created"], true,
        "expected stmm.ensure_yesterday to create yesterday summary: {ens1}"
    );
    let ens2 = client
        .rpc_expect_ok(
            "stmm.ensure_yesterday",
            json!({
                "character_id": "char-hiyori",
                "universe_id": "univ-tokyo"
            }),
        )
        .await;
    assert_eq!(
        ens2["created"], false,
        "second stmm.ensure_yesterday should be idempotent"
    );

    // 4b. stmm.rebuild_today -> creates today's summary.
    let reb_today = client
        .rpc_expect_ok(
            "stmm.rebuild_today",
            json!({
                "character_id": "char-hiyori",
                "universe_id": "univ-tokyo"
            }),
        )
        .await;
    assert_eq!(
        reb_today["created"], 1,
        "expected 1 today summary: {reb_today}"
    );
    assert_eq!(reb_today["skipped"], 0);

    // 4c. stmm.rebuild -> updates both existing daily summaries (today + yesterday).
    let reb_all = client
        .rpc_expect_ok(
            "stmm.rebuild",
            json!({
                "character_id": "char-hiyori",
                "universe_id": "univ-tokyo"
            }),
        )
        .await;
    assert_eq!(
        reb_all["updated"], 2,
        "expected 2 updated summaries: {reb_all}"
    );
    assert_eq!(reb_all["skipped"], 0);

    // Verify summaries persisted in SQLite via `stmm.list`.
    let listed_stmm = client
        .rpc_expect_ok(
            "stmm.list",
            json!({
                "character_id": "char-hiyori",
                "universe_id": "univ-tokyo"
            }),
        )
        .await;
    let summaries = listed_stmm["summaries"]
        .as_array()
        .expect("summaries array");
    let distinct_days: BTreeSet<&str> =
        summaries.iter().filter_map(|s| s["day"].as_str()).collect();
    assert_eq!(
        distinct_days.len(),
        2,
        "expected summaries covering both yesterday and today: {listed_stmm}"
    );
    assert!(summaries
        .iter()
        .all(|s| s["content"].as_str().unwrap_or("").contains("Hiyori")));

    client.close().await;
}

// ============================================================================
// 4. Speech synthesis and whole-clip transcription (2 verbs)
// ============================================================================

#[tokio::test]
async fn e2e_ws_speech_and_transcription() {
    let daemon = TestDaemon::start();
    let mock = MockOpenAiServer::start();
    let mut client = daemon.connect().await;

    // --- 1. `speech.synthesize` ---
    let expected_wav = minimal_wav_pcm_bytes();
    mock.set_tts_bytes(expected_wav.clone());

    let tts_reply = client
        .rpc_expect_ok(
            "speech.synthesize",
            json!({
                "providerId": "airi-audio-server",
                "baseUrl": mock.base_url(),
                "text": "Good evening from the observatory.",
                "voice": "alloy",
                "responseFormat": "wav"
            }),
        )
        .await;
    let b64_audio = tts_reply["audio"].as_str().expect("base64 audio");
    let decoded_audio = base64::engine::general_purpose::STANDARD
        .decode(b64_audio)
        .expect("decode base64 audio");
    assert_eq!(decoded_audio, expected_wav);
    assert_eq!(tts_reply["bytes"].as_u64(), Some(expected_wav.len() as u64));

    // SSRF guard: non-loopback `baseUrl` on loopback-family provider must fail closed.
    client
        .rpc_expect_err(
            "speech.synthesize",
            json!({
                "providerId": "airi-audio-server",
                "baseUrl": "https://attacker.invalid/v1",
                "text": "blocked"
            }),
            "rpc_handler_error",
        )
        .await;
    // Unadmitted TTS provider id fails cleanly.
    client
        .rpc_expect_err(
            "speech.synthesize",
            json!({ "providerId": "unknown-tts-provider", "text": "hello" }),
            "rpc_handler_error",
        )
        .await;

    // --- 2. `stt.transcribe` ---
    let wav_b64 = base64::engine::general_purpose::STANDARD.encode(&expected_wav);
    client
        .rpc_expect_ok(
            "providers.save",
            json!({
                "id": "openai-compatible-audio-transcription",
                "kind": "open-ai-compatible",
                "baseUrl": mock.base_url(),
                "apiKey": "sk-stt-e2e-key",
                "model": "whisper-1",
                "enabled": true
            }),
        )
        .await;
    mock.clear_requests();
    // Reject client overrides even when a usable account exists.
    client
        .rpc_expect_err(
            "stt.transcribe",
            json!({
                "apiKey": "sk-forged",
                "providerId": "openai-compatible-audio-transcription",
                "audio": wav_b64
            }),
            "rpc_handler_error",
        )
        .await;
    client
        .rpc_expect_err(
            "stt.transcribe",
            json!({
                "baseUrl": mock.base_url(),
                "providerId": "openai-compatible-audio-transcription",
                "audio": wav_b64
            }),
            "rpc_handler_error",
        )
        .await;

    mock.set_stt_text("Orion shines brightly tonight");
    let stt_reply = client
        .rpc_expect_ok(
            "stt.transcribe",
            json!({
                "providerId": "openai-compatible-audio-transcription",
                "audio": wav_b64,
                "language": "en"
            }),
        )
        .await;
    assert_eq!(stt_reply["text"], "Orion shines brightly tonight");
    assert!(!stt_reply.to_string().contains("sk-stt-e2e-key"));
    let requests = mock.requests();
    assert_eq!(requests.len(), 1, "rejected overrides must not send audio");
    assert_eq!(requests[0].path, "/v1/audio/transcriptions");
    assert_eq!(
        requests[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-stt-e2e-key")
    );

    // Historical topics remain subscribable, but have no session producers.
    let sub_live = client
        .subscribe(&["live_session.frame", "stt_session.frame"])
        .await;
    let sub_topics: Vec<&str> = sub_live["topics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(sub_topics.contains(&"live_session.frame"));
    assert!(sub_topics.contains(&"stt_session.frame"));

    for action in [
        "live_session.connect",
        "live_session.send",
        "live_session.close",
        "stt_session.connect",
        "stt_session.send",
        "stt_session.close",
    ] {
        let (_, message) = client
            .rpc_expect_err(action, json!({}), "rpc_unknown_method")
            .await;
        assert_eq!(message, format!("unknown rpc method: '{action}'"));
    }
    client.close().await;
}

// ============================================================================
// 5. Discord Stub Lifecycle (3 verbs) + MCP Registry & Stdio JSON-RPC (7 verbs)
// ============================================================================

#[tokio::test]
async fn e2e_ws_discord_and_mcp_stdio_and_registry() {
    let daemon = TestDaemon::start();
    let mcp_registry = MockMcpRegistryServer::start();
    let mut client = daemon.connect().await;

    client.subscribe(&["settings.changed"]).await;

    // --- 1. Discord lifecycle (3 verbs: discord.status, discord.start, discord.stop) ---
    let d_initial = client.rpc_expect_ok("discord.status", json!({})).await;
    assert_eq!(d_initial["running"], false);
    assert_eq!(d_initial["hasToken"], false);

    let d_start = client.rpc_expect_ok("discord.start", json!({})).await;
    assert_eq!(d_start["ok"], true);
    assert_eq!(d_start["connected"], false);
    assert_eq!(d_start["stub"], true);

    let ev_d_start = client
        .next_event_matching(
            "settings.changed",
            |v| v["data"]["section"] == "discord",
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(ev_d_start["data"]["section"], "discord");

    let d_running = client.rpc_expect_ok("discord.status", json!({})).await;
    assert_eq!(d_running["running"], true);

    let d_stop = client.rpc_expect_ok("discord.stop", json!({})).await;
    assert_eq!(d_stop["ok"], true);
    assert_eq!(d_stop["stub"], true);

    let ev_d_stop = client
        .next_event_matching(
            "settings.changed",
            |v| v["data"]["section"] == "discord",
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(ev_d_stop["data"]["section"], "discord");

    let d_stopped = client.rpc_expect_ok("discord.status", json!({})).await;
    assert_eq!(d_stopped["running"], false);

    // --- 2. MCP registry + config/status + real stdio JSON-RPC 2.0 server (7 verbs) ---
    // 2a. mcp.list_servers against our local loopback HTTP registry mock.
    let reg_reply = client
        .rpc_expect_ok(
            "mcp.list_servers",
            json!({
                "base_url": mcp_registry.url(),
                "query": "observatory",
                "limit": 10
            }),
        )
        .await;
    let reg_servers = reg_reply["servers"].as_array().expect("servers array");
    assert_eq!(reg_servers.len(), 1);
    assert_eq!(reg_servers[0]["name"], "mock-observatory-mcp");
    assert_eq!(reg_servers[0]["version"], "1.2.3");
    let req_line = mcp_registry.last_request_line().unwrap_or_default();
    assert!(
        req_line.contains("search=observatory") && req_line.contains("limit=10"),
        "unexpected registry query: {req_line}"
    );

    // 2b. Write a deterministic Python3 stdio fake MCP JSON-RPC 2.0 server in TempDir.
    let fake_mcp_script = write_temp_script(
        daemon.temp_dir(),
        "fake_mcp_server.py",
        r#"#!/usr/bin/env python3
import json, sys

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fake-e2e-mcp", "version": "0.1.0"},
            },
        }
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "tools": [
                    {
                        "name": "observatory_add",
                        "description": "Adds two numbers deterministically",
                        "inputSchema": {
                            "type": "object",
                            "properties": {"a": {"type": "number"}, "b": {"type": "number"}},
                            "required": ["a", "b"],
                        },
                    }
                ]
            },
        }
    elif method == "tools/call":
        params = msg.get("params") or {}
        args = params.get("arguments") or {}
        total = args.get("a", 0) + args.get("b", 0)
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "content": [{"type": "text", "text": f"sum={total}"}],
                "structuredContent": {"sum": total},
                "isError": False,
            },
        }
    elif req_id is not None:
        resp = {
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {"code": -32601, "message": f"unknown method: {method}"},
        }
    else:
        continue
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#,
    );
    let script_str = fake_mcp_script.to_str().expect("utf8 script path");

    // 2c. mcp.config.get -> mcp.config.set (with secret env) -> verify settings.changed & redaction -> mcp.status.
    let mcp_cfg_initial = client.rpc_expect_ok("mcp.config.get", json!({})).await;
    assert!(mcp_cfg_initial.is_object());

    let mcp_secret = "mcp-super-secret-token-e2e-12345";
    let mcp_set = client
        .rpc_expect_ok(
            "mcp.config.set",
            json!({
                "fake-obs": {
                    "transport": "stdio",
                    "command": "python3",
                    "args": [script_str],
                    "env": { "API_TOKEN": mcp_secret },
                    "enabled": true
                }
            }),
        )
        .await;
    assert_eq!(mcp_set["ok"], true);
    assert!(
        !mcp_set.to_string().contains(mcp_secret),
        "mcp.config.set must never echo secrets"
    );

    let ev_mcp_cfg = client
        .next_event_matching(
            "settings.changed",
            |v| v["data"]["section"] == "mcp",
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(ev_mcp_cfg["data"]["section"], "mcp");

    let mcp_cfg_after = client.rpc_expect_ok("mcp.config.get", json!({})).await;
    assert!(
        !mcp_cfg_after.to_string().contains(mcp_secret),
        "mcp.config.get leaked secret env value: {mcp_cfg_after}"
    );

    let mcp_st = client.rpc_expect_ok("mcp.status", json!({})).await;
    assert!(
        !mcp_st.to_string().contains(mcp_secret),
        "mcp.status leaked secret: {mcp_st}"
    );
    assert!(mcp_st.is_object());

    // 2d. mcp.test — spawns fake_mcp_server.py over stdio, initializes & counts tools!
    let mcp_tested = client
        .rpc_expect_ok(
            "mcp.test",
            json!({
                "transport": "stdio",
                "command": "python3",
                "args": [script_str],
                "timeout": 5
            }),
        )
        .await;
    assert_eq!(mcp_tested["ok"], true);
    assert_eq!(mcp_tested["toolCount"], 1);

    // 2e. mcp.tools_list — lists `observatory_add` over stdio.
    let mcp_tools = client
        .rpc_expect_ok(
            "mcp.tools_list",
            json!({
                "transport": "stdio",
                "command": "python3",
                "args": [script_str],
                "timeout": 5
            }),
        )
        .await;
    let tools = mcp_tools["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "observatory_add");

    // 2f. mcp.tools_call — invokes `observatory_add(19, 23)` -> `sum=42`!
    let mcp_call = client
        .rpc_expect_ok(
            "mcp.tools_call",
            json!({
                "transport": "stdio",
                "command": "python3",
                "args": [script_str],
                "tool": "observatory_add",
                "arguments": { "a": 19, "b": 23 },
                "timeout": 5
            }),
        )
        .await;
    assert_eq!(mcp_call["text"], "sum=42");
    assert_eq!(mcp_call["structuredContent"]["sum"], 42);
    assert_eq!(mcp_call["isError"], false);

    client.close().await;
}

// ============================================================================
// 6. ALL 13 `acp.*` Verbs + Live `acp.event` + Deferred Same-Socket Permission
// ============================================================================

#[tokio::test]
async fn e2e_ws_acp_all_13_verbs_and_multiplexed_permissions() {
    let daemon = TestDaemon::start();

    // Write deterministic Python3 fake ACP stdio agent implementing every ACP JSON-RPC method.
    let fake_acp_script = write_temp_script(
        daemon.temp_dir(),
        "fake_acp_agent.py",
        r#"#!/usr/bin/env python3
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

counter = 0
modes = ["default", "architect"]
config_options = [
    {"id": "thinking", "name": "Thinking", "currentValue": "medium"}
]

def read_msg():
    line = sys.stdin.readline()
    if not line:
        return None
    line = line.strip()
    if not line:
        return {}
    return json.loads(line)

while True:
    msg = read_msg()
    if msg is None:
        break
    if not msg:
        continue
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "loadSession": True,
                    "sessionCapabilities": {
                        "list": {},
                        "resume": {},
                        "close": {},
                        "delete": {}
                    }
                },
                "authMethods": []
            }
        })
    elif method == "session/new":
        counter += 1
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"sessionId": f"acp-sess-{counter}"}
        })
    elif method == "session/list":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "sessions": [
                    {
                        "sessionId": "acp-listed-1",
                        "cwd": "/tmp",
                        "title": "Observatory Refactor",
                        "updatedAt": "2026-12-16T00:00:00Z"
                    }
                ]
            }
        })
    elif method == "session/load":
        sid = params.get("sessionId", "")
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "replayed-history"}
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "modes": {"currentModeId": "default", "availableModes": [{"id": "default", "name": "Default"}, {"id": "architect", "name": "Architect"}]},
                "configOptions": config_options
            }
        })
    elif method == "session/resume":
        sid = params.get("sessionId", "")
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "resumed-update"}
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "modes": {"currentModeId": "default", "availableModes": [{"id": "default", "name": "Default"}]},
                "configOptions": config_options
            }
        })
    elif method == "session/set_mode":
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "session/set_config_option":
        cid = params.get("configId", "")
        val = params.get("value", "")
        for opt in config_options:
            if opt["id"] == cid:
                opt["currentValue"] = val
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"configOptions": config_options}
        })
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "session/delete":
        send({"jsonrpc": "2.0", "id": req_id, "result": {}})
    elif method == "session/prompt":
        sid = params.get("sessionId", "")
        prompt_parts = params.get("prompt") or []
        text = " ".join(p.get("text", "") for p in prompt_parts if isinstance(p, dict))
        if "ask-perm" in text:
            send({
                "jsonrpc": "2.0",
                "id": 9001,
                "method": "session/request_permission",
                "params": {
                    "sessionId": sid,
                    "toolCall": {"kind": "read", "title": "Read star chart"},
                    "options": [
                        {"optionId": "allow-opt", "name": "Allow once", "kind": "allow_once"},
                        {"optionId": "reject-opt", "name": "Reject", "kind": "reject_once"}
                    ]
                }
            })
            # Wait for permission reply from client.
            reply = read_msg()
            if reply is None:
                break
            chosen = ((reply.get("result") or {}).get("outcome") or {}).get("optionId", "cancelled")
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"perm-result:{chosen}"}
                    }
                }
            })
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
        elif "slow-cancel" in text:
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": "working-before-cancel"}
                    }
                }
            })
            # Block until `session/cancel` notification arrives.
            while True:
                nxt = read_msg()
                if nxt is None:
                    sys.exit(0)
                if nxt.get("method") == "session/cancel":
                    send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled"}})
                    break
        else:
            send({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": sid,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": f"echo:{text}"}
                    }
                }
            })
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
    elif method == "session/cancel":
        pass
    elif req_id is not None:
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {"code": -32601, "message": f"unsupported method: {method}"}
        })
"#,
    );
    let script_str = fake_acp_script.to_str().expect("utf8 acp script path");

    // Seed `XDG_DATA_HOME/airi-slint/acp.json` so `acp.list_agents` returns our registered agent
    // (including a secret-shaped CLI arg to verify masking!).
    let acp_json_dir = daemon.data_dir().join("airi-slint");
    fs::create_dir_all(&acp_json_dir).expect("create airi-slint dir");
    fs::write(
        acp_json_dir.join("acp.json"),
        serde_json::to_string_pretty(&json!({
            "agents": {
                "fake-observatory-agent": {
                    "command": "python3",
                    "args": [script_str, "--api-key=secret-acp-cli-val-999"],
                    "enabled": true,
                    "permissionPolicy": "prompt"
                }
            }
        }))
        .unwrap(),
    )
    .expect("write acp.json");

    let mut client = daemon.connect().await;
    client.subscribe(&["acp.event"]).await;

    // 1. acp.list_agents — reads acp.json live & masks secret args.
    let listed_agents = client.rpc_expect_ok("acp.list_agents", json!({})).await;
    assert!(
        !listed_agents.to_string().contains("secret-acp-cli-val-999"),
        "acp.list_agents leaked secret CLI arg: {listed_agents}"
    );
    let agents = listed_agents["agents"].as_array().expect("agents array");
    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0]["name"], "fake-observatory-agent");
    assert_eq!(agents[0]["permissionPolicy"], "prompt");

    // 2. acp.list_sessions — lists agent's stored sessions.
    let listed_sessions = client
        .rpc_expect_ok(
            "acp.list_sessions",
            json!({
                "command": "python3",
                "args": [script_str],
                "timeout": 5
            }),
        )
        .await;
    let sess_list = listed_sessions["sessions"]
        .as_array()
        .expect("sessions array");
    assert_eq!(sess_list.len(), 1);
    assert_eq!(sess_list[0]["sessionId"], "acp-listed-1");
    assert_eq!(sess_list[0]["title"], "Observatory Refactor");

    // 3 & 4. Deferred `acp.run` + same-socket `acp.answer_permission` + live `acp.event`!
    send_rpc_raw(
        &mut client,
        "acp.run",
        json!({
            "command": "python3",
            "args": [script_str],
            "prompt": "ask-perm read star chart",
            "permission_policy": "prompt",
            "prompt_timeout": 10,
            "timeout": 5
        }),
        101,
    )
    .await;

    // Receive `acp.event` (kind == "permission") while `acp.run` is still deferred in flight!
    let perm_ev = client
        .next_event_matching(
            "acp.event",
            |v| v["data"]["kind"] == "permission",
            Duration::from_secs(10),
        )
        .await;
    let perm_req_id = perm_ev["data"]["requestId"]
        .as_str()
        .expect("permission requestId")
        .to_string();
    assert_ne!(
        perm_req_id, "9001",
        "requestId on wire must be opaque, never the raw agent JSON-RPC id"
    );

    // Answer the permission over the SAME WebSocket while `acp.run` (id=101) is pending!
    send_rpc_raw(
        &mut client,
        "acp.answer_permission",
        json!({ "requestId": perm_req_id, "decision": "allow_once" }),
        102,
    )
    .await;

    // Collect both RPC replies (id 101 and 102) plus the streamed `acp.event` update!
    let mut replies: HashMap<u64, Value> = HashMap::new();
    let mut saw_perm_update = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while replies.len() < 2 {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let frame = client
            .recv_frame(remaining)
            .await
            .expect("collect multiplexed acp.run + acp.answer_permission replies");
        match frame {
            WsFrame::Json(v) if v["type"] == "rpc" => {
                if let Some(id) = v["id"].as_u64() {
                    replies.insert(id, v);
                }
            }
            WsFrame::Json(v) if v["type"] == "event" && v["topic"] == "acp.event" => {
                if v["data"]["kind"] == "update"
                    && v["data"]["text"].as_str() == Some("perm-result:allow-opt")
                {
                    saw_perm_update = true;
                }
            }
            WsFrame::Json(_) => {}
            WsFrame::Close(c, r) => panic!("unexpected close ({c:?}, {r:?})"),
        }
    }
    assert_eq!(replies[&102]["ok"], true);
    assert_eq!(replies[&102]["data"]["ok"], true);
    assert_eq!(replies[&102]["data"]["requestId"], perm_req_id);

    assert_eq!(
        replies[&101]["ok"], true,
        "acp.run failed: {:?}",
        replies[&101]
    );
    assert_eq!(replies[&101]["data"]["stopReason"], "end_turn");
    assert_eq!(replies[&101]["data"]["finalText"], "perm-result:allow-opt");
    let run_sid = replies[&101]["data"]["sessionId"]
        .as_str()
        .expect("run sessionId")
        .to_string();
    assert!(!run_sid.is_empty());
    if !saw_perm_update {
        // Event may have been buffered or arrive just after reply; confirm delivery.
        let ev = client
            .next_event_matching(
                "acp.event",
                |v| {
                    v["data"]["kind"] == "update"
                        && v["data"]["text"].as_str() == Some("perm-result:allow-opt")
                },
                Duration::from_secs(5),
            )
            .await;
        assert_eq!(ev["data"]["sessionId"], run_sid);
    }

    // 5. acp.create_session — spawns a live registered session handle.
    let created = client
        .rpc_expect_ok(
            "acp.create_session",
            json!({
                "command": "python3",
                "args": [script_str],
                "permission_policy": "prompt",
                "timeout": 5
            }),
        )
        .await;
    let live_sid = created["sessionId"]
        .as_str()
        .expect("created sessionId")
        .to_string();
    assert!(!live_sid.is_empty());

    // 6 & 7. Deferred `acp.prompt` (reusing `live_sid`) + same-socket `acp.cancel`!
    send_rpc_raw(
        &mut client,
        "acp.prompt",
        json!({
            "sessionId": live_sid,
            "prompt": "slow-cancel task",
            "prompt_timeout": 10
        }),
        201,
    )
    .await;

    // Wait for `acp.event` update confirming the agent is actively working on `slow-cancel`.
    let working_ev = client
        .next_event_matching(
            "acp.event",
            |v| {
                v["data"]["sessionId"] == live_sid
                    && v["data"]["kind"] == "update"
                    && v["data"]["text"] == "working-before-cancel"
            },
            Duration::from_secs(10),
        )
        .await;
    assert_eq!(working_ev["data"]["updateKind"], "agent_message_chunk");

    // Cancel the in-flight prompt over the SAME WebSocket!
    send_rpc_raw(
        &mut client,
        "acp.cancel",
        json!({ "sessionId": live_sid }),
        202,
    )
    .await;

    let mut cancel_replies: HashMap<u64, Value> = HashMap::new();
    let cancel_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while cancel_replies.len() < 2 {
        let remaining = cancel_deadline.saturating_duration_since(tokio::time::Instant::now());
        let frame = client
            .recv_frame(remaining)
            .await
            .expect("collect acp.prompt + acp.cancel replies");
        match frame {
            WsFrame::Json(v) if v["type"] == "rpc" => {
                if let Some(id) = v["id"].as_u64() {
                    cancel_replies.insert(id, v);
                }
            }
            WsFrame::Json(_) => {}
            WsFrame::Close(c, r) => panic!("unexpected close ({c:?}, {r:?})"),
        }
    }
    assert_eq!(cancel_replies[&202]["ok"], true);
    assert_eq!(cancel_replies[&202]["data"]["ok"], true);
    assert_eq!(cancel_replies[&201]["ok"], true);
    assert_eq!(cancel_replies[&201]["data"]["stopReason"], "cancelled");

    // 8. acp.load_session — replays history via `acp.event`!
    let loaded = client
        .rpc_expect_ok("acp.load_session", json!({ "sessionId": live_sid }))
        .await;
    assert_eq!(loaded["sessionId"], live_sid);
    let replay_ev = client
        .next_event_matching(
            "acp.event",
            |v| {
                v["data"]["sessionId"] == live_sid
                    && v["data"]["kind"] == "update"
                    && v["data"]["text"] == "replayed-history"
            },
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(replay_ev["data"]["text"], "replayed-history");

    // 9. acp.resume_session — resumes session and emits update event!
    let resumed = client
        .rpc_expect_ok("acp.resume_session", json!({ "sessionId": live_sid }))
        .await;
    assert_eq!(resumed["sessionId"], live_sid);
    let resume_ev = client
        .next_event_matching(
            "acp.event",
            |v| {
                v["data"]["sessionId"] == live_sid
                    && v["data"]["kind"] == "update"
                    && v["data"]["text"] == "resumed-update"
            },
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(resume_ev["data"]["text"], "resumed-update");

    // 10. acp.set_mode
    let set_mode = client
        .rpc_expect_ok(
            "acp.set_mode",
            json!({ "sessionId": live_sid, "modeId": "architect" }),
        )
        .await;
    assert_eq!(set_mode["ok"], true);
    assert_eq!(set_mode["modeId"], "architect");

    // 11. acp.set_config_option
    let set_cfg = client
        .rpc_expect_ok(
            "acp.set_config_option",
            json!({
                "sessionId": live_sid,
                "configId": "thinking",
                "value": "high"
            }),
        )
        .await;
    assert_eq!(set_cfg["ok"], true);
    assert_eq!(set_cfg["configId"], "thinking");
    let opts = set_cfg["configOptions"]
        .as_array()
        .expect("configOptions array");
    assert_eq!(opts[0]["currentValue"], "high");

    // 12. acp.close_session — cleanly closes `live_sid`.
    let closed = client
        .rpc_expect_ok("acp.close_session", json!({ "sessionId": live_sid }))
        .await;
    assert_eq!(closed["ok"], true);
    assert_eq!(closed["acknowledged"], true);

    // 13. acp.delete_session — create a fresh session and delete it cleanly.
    let created_for_del = client
        .rpc_expect_ok(
            "acp.create_session",
            json!({
                "command": "python3",
                "args": [script_str],
                "timeout": 5
            }),
        )
        .await;
    let del_sid = created_for_del["sessionId"]
        .as_str()
        .expect("del sessionId")
        .to_string();
    let deleted = client
        .rpc_expect_ok("acp.delete_session", json!({ "sessionId": del_sid }))
        .await;
    assert_eq!(deleted["ok"], true);
    assert_eq!(deleted["acknowledged"], true);

    client.close().await;
}

// ============================================================================
// 7. 111/111 Live WS RPC Verb Completeness Proof (Lane R1 ∪ Lane R2)
// ============================================================================

#[test]
fn e2e_ws_retained_verb_completeness_proof() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let gateway_src =
        fs::read_to_string(manifest_dir.join("src/gateway.rs")).expect("read gateway.rs");
    let r1_src = fs::read_to_string(manifest_dir.join("tests/e2e_ws_core_and_data.rs"))
        .expect("read e2e_ws_core_and_data.rs");
    let r2_src = fs::read_to_string(manifest_dir.join("tests/e2e_ws_streaming_and_agents.rs"))
        .expect("read e2e_ws_streaming_and_agents.rs");

    // Extract every registered verb directly from `Gateway::renderer_handlers`.
    let (_, handlers) = gateway_src
        .split_once("pub(crate) fn renderer_handlers(")
        .expect("find renderer_handlers");
    let (body, _) = handlers
        .split_once("\n    }\n")
        .expect("find end of renderer_handlers");
    let mut live_verbs: BTreeSet<_> = body
        .split("m.insert(")
        .skip(1)
        .filter_map(|call| {
            let key = call.trim_start().strip_prefix('"')?;
            let (verb, rest) = key.split_once('"')?;
            rest.starts_with(".to_string()").then_some(verb)
        })
        .collect();

    // Compare names, not just the count: swapping a retained operation for a
    // retired handler must fail even if the latter still appears in a rejection test.
    let retained: BTreeSet<_> = "
        acp.answer_permission acp.cancel acp.close_session acp.create_session acp.delete_session
        acp.list_agents acp.list_sessions acp.load_session acp.prompt acp.resume_session acp.run
        acp.set_config_option acp.set_mode
        cards.create cards.delete cards.export cards.get cards.import cards.list cards.metadata
        cards.metadata.set cards.outfits.set cards.update
        chat.cancel chat.history chat.send control_strip.dispatch core.status
        dating_sim.evaluate dating_sim.generate_narrative dating_sim.get dating_sim.set
        discord.start discord.status discord.stop display-model.list display-model.resolve
        echo.delete echo.list echo.upsert event_log.append event_log.clear event_log.recent
        gaming.ping i18n.translate journal.append journal.delete journal.search llm.complete
        mcp.config.get mcp.config.set mcp.list_servers mcp.status mcp.test mcp.tools_call mcp.tools_list
        onboarding.commit_starter providers.capabilities providers.catalog providers.delete
        providers.dispose_instance providers.get_instance providers.list providers.load_model
        providers.models providers.registry providers.save providers.validate providers.voice_designs.delete
        providers.voice_designs.list providers.voice_designs.save providers.voices
        retrieval.search retrieval.status sessions.activate sessions.auto_title sessions.character.set
        sessions.create sessions.delete sessions.export sessions.fork sessions.import sessions.list
        sessions.media.scrub sessions.universe.set settings.get settings.set speech.synthesize
        stickers.delete stickers.get stickers.list stickers.put stmm.delete stmm.ensure_yesterday
        stmm.list stmm.rebuild stmm.rebuild_today stmm.upsert stt.transcribe
        vault.archive.apply vault.archive.collect vault.archive.inspect vault.secret_key_policy
        vault.status vision.describe
    "
    .split_whitespace()
    .collect();
    assert_eq!(live_verbs, retained, "unexpected renderer handler set");
    live_verbs.extend([
        "runtime.ping",
        "runtime.status",
        "gateway.config",
        "gateway.auth",
        "event.subscribe",
        "event.unsubscribe",
    ]);
    assert_eq!(
        live_verbs.len(),
        111,
        "105 registered plus 6 built-in verbs"
    );

    // Exclude the contract above so the proof cannot credit its own verb list.
    let (r2_tests_only, _) = r2_src
        .split_once("fn e2e_ws_retained_verb_completeness_proof()")
        .expect("find completeness proof");

    let mut covered_r1 = BTreeSet::new();
    let mut covered_r2 = BTreeSet::new();
    for &verb in &live_verbs {
        let quoted = format!("\"{verb}\"");
        if r1_src.contains(&quoted)
            || (verb == "event.subscribe" && r1_src.contains(".subscribe("))
            || (verb == "event.unsubscribe" && r1_src.contains(".unsubscribe("))
        {
            covered_r1.insert(verb);
        }
        if r2_tests_only.contains(&quoted) {
            covered_r2.insert(verb);
        }
    }

    let union: BTreeSet<_> = covered_r1.union(&covered_r2).copied().collect();
    assert_eq!(union, live_verbs, "uncovered WS RPC verbs");
    assert_eq!(
        live_verbs.difference(&covered_r1).count(),
        47,
        "expected 64 verbs in Lane R1 and 47 additional verbs in Lane R2"
    );
}
