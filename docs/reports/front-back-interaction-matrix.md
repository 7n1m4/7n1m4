# Anima Front↔Back Interaction Matrix (`632f5c134`)

## Executive Totals

- **WS RPC Verbs:** **117** (`111` registered in `gateway.rs` + `6` built-in in `dispatch.rs`)
  - By gate: `gated`: **76**, `handler`: **34**, `conditional`: **1** (`settings.get`), `builtin`: **6**; deferred non-blocking: **2** (`acp.run`, `acp.prompt`)
  - By Flutter usage: `live-feature`: **107**, `wrapper-only`: **6**, `none`: **4**, `flutter-without-rust`: **0**
  - By current E2E coverage: `real-ws-e2e`: **8**, `handler-inproc`: **85**, `flutter-scripted-mock` only: **24**, `none`: **0**
- **Server→Client `EventTopic`s:** **9** (`5` auto-subscribed on connect by `DaemonClient`)
  - By current E2E coverage: `real-ws-e2e`: **2** (`lip_sync.rms`, `acp.event`), `handler-inproc`: **7**, `flutter-scripted-mock`: **0**, `none`: **0**
- **D-Bus Methods (`org.moeru.airi.Daemon1`):** **8** (`3` gateway control + `5` awareness; Flutter calls only `GetGatewayConfig` via `busctl`)
- **WS Handshake & Control Frames:** **5** (`auth`, `module:authenticate`, `ping/pong`, `transport:connection:heartbeat`, `error`)
- **Flutter `DaemonClient` API:** **111** public class members (`98` typed RPC wrappers + `13` lifecycle/transport/event members) + **11** `ProvidersEngineClient` extension methods (**109** typed RPC methods total) + **2** relay clients (`LiveSessionRelayClient`, `SttSessionClient`) + **1** Linux D-Bus helper (`discoverGatewayOnLinux`)
- **Flutter Interactive Screens/Controllers/Services Mapped:** **36**

## WS Handshake, Control Frames & D-Bus Plane

| Frame / Method | Plane | Wire / Signature | Flutter Usage | Emits Events |
|---|---|---|---|---|
| `auth (simple)` | `ws-auth` | `{"type":"auth","authToken":"<token>"}` → `{"type":"auth","ok":true}` | live | — |
| `module:authenticate (server-runtime mirror)` | `ws-auth` | `{"type":"module:authenticate","data":{"token":"<token>"}}` → `{"type":"module:authenticated","data":{"authenticated":true}}` | codec-only | — |
| `ping / pong` | `ws-control` | `{"type":"ping"}` → `{"type":"pong"}` | live | — |
| `transport:connection:heartbeat` | `ws-control` | `{"type":"transport:connection:heartbeat","data":{"kind":"ping"}}` → `{"type":"transport:connection:heartbeat","data":{"kind":"pong","message":"💛","at":<ms>}}` | codec-only | — |
| `error` | `ws-control` | `server→client` → `{"type":"error","error":{"code":"...","message":"..."}}` | live | — |
| `dbus:GetStatus` | `dbus` (awareness) | `() -> s` | none | — |
| `dbus:SetSource` | `dbus` (awareness) | `(source: s, enabled: b) -> s` | none | presence.changed |
| `dbus:Pause` | `dbus` (awareness) | `(p: b) -> ()` | none | presence.changed |
| `dbus:GetFocusDigest` | `dbus` (awareness) | `() -> s` | none | — |
| `dbus:SetExcludedApps` | `dbus` (awareness) | `(json: s) -> s` | none | — |
| `dbus:GetGatewayConfig` | `dbus` (gateway-control) | `() -> s` | connection/linux_gateway_discovery.dart (via busctl), connection/connection_settings_screen.dart | — |
| `dbus:ApplyGatewayConfig` | `dbus` (gateway-control) | `(json: s) -> s` | none | presence.changed |
| `dbus:RegenerateGatewayToken` | `dbus` (gateway-control) | `() -> s` | none | — |

**Flutter `DaemonClient._open()` Bootstrap:** `WS connect (/ws)` → `auth` → `30s ping timer` → `core.status` probe → 5× `event.subscribe` (`token.delta`, `settings.changed`, `presence.changed`, `status.changed`, `acp.event`).

## Server→Client Push Events (`EventTopic`, 9 total)

| Topic | Payload Struct | Priority | Auto-Sub | Triggering Verbs | Flutter Consumers | Coverage |
|---|---|---|---|---|---|---|
| `lip_sync.rms` | `LipSyncRmsData` | `realtime` | no | none (client-local) | none | `real-ws-e2e` |
| `emotion.tag` | `EmotionTagData` | `control` | no | `chat.send` | `features/chat/chat_screen.dart`, `features/stage/native_model_surface.dart`, `features/stage/stage_overlay_state.dart` | `handler-inproc` |
| `token.delta` | `TokenDeltaData` | `realtime` | yes | `chat.send`, `chat.cancel` | `features/chat/chat_screen.dart`, `features/stage/stage_overlay_state.dart`, `main.dart` | `handler-inproc` |
| `presence.changed` | `PresenceChangedData` | `control` | yes | `dbus:SetSource`, `dbus:Pause`, `dbus:ApplyGatewayConfig` | `features/stage/presence_event_state.dart` | `handler-inproc` |
| `status.changed` | `StatusChangedData` | `control` | yes | `core.status` | `features/stage/presence_event_state.dart` | `handler-inproc` |
| `settings.changed` | `SettingsChangedData` | `control` | yes | `settings.set`, `control_strip.dispatch`, `mcp.config.set`, `onboarding.commit_starter`, `discord.start`, `discord.stop`, `providers.voice_designs.save`, `providers.voice_designs.delete` | `features/chat/chat_screen.dart`, `features/modules/modules_screen.dart`, `features/settings/settings_screen.dart`, `features/stage/native_model_surface.dart`, `main.dart`, `navigation/navigation_shell.dart` | `handler-inproc` |
| `live_session.frame` | `LiveSessionFrameData` | `realtime` | no | `live_session.connect` | `daemon_client/live_session_client.dart` | `handler-inproc` |
| `stt_session.frame` | `SttSessionFrameData` | `realtime` | no | `stt_session.connect` | `daemon_client/stt_session_client.dart` | `handler-inproc` |
| `acp.event` | `AcpEventData` | `control` | yes | `acp.run`, `acp.prompt`, `acp.create_session`, `acp.load_session`, `acp.resume_session` | `features/modules/acp_status_screen.dart` | `real-ws-e2e` |

## WS RPC Verbs by Domain (117 total)

### Auth/Gateway (7 verbs)

| Action | Gate | Line | Boundary | Emits | Flutter Status / Callers | Coverage |
|---|---|---|---|---|---|---|
| `runtime.ping` | `builtin` | dispatch.rs | `memory-only` | — | `none` | `real-ws-e2e` |
| `runtime.status` | `builtin` | dispatch.rs | `memory-only` | — | `live` (1: `settings_screen.dart`) | `handler-inproc` |
| `gateway.config` | `builtin` | dispatch.rs | `memory-only` | — | `none` | `real-ws-e2e` |
| `gateway.auth` | `builtin` | dispatch.rs | `memory-only` | — | `none` | `handler-inproc` |
| `event.subscribe` | `builtin` | dispatch.rs | `memory-only` | — | `live` (5: `chat_screen.dart`, `live_session_controller.dart`, `speech_playground_screen.dart`, …) | `real-ws-e2e` |
| `event.unsubscribe` | `builtin` | dispatch.rs | `memory-only` | — | `live` (5: `chat_screen.dart`, `live_session_controller.dart`, `speech_playground_screen.dart`, …) | `real-ws-e2e` |
| `core.status` | `handler` | L1067 | `sqlite` | `status.changed` | `live` (1: `sessions_screen.dart`) | `handler-inproc` |

### Chat/Streaming/Tools (3 verbs)

| Action | Gate | Line | Boundary | Emits | Flutter Status / Callers | Coverage |
|---|---|---|---|---|---|---|
| `chat.send` | `gated` | L1796 | `llm-http` | `token.delta`, `emotion.tag` | `live` (1: `chat_composer_controller.dart`) | `handler-inproc` |
| `chat.cancel` | `gated` | L2086 | `memory-only` | `token.delta` | `live` (1: `chat_composer_controller.dart`) | `handler-inproc` |
| `chat.history` | `handler` | L2121 | `sqlite` | — | `live` (1: `chat_screen.dart`) | `handler-inproc` |

### Providers/LLM (16 verbs)

| Action | Gate | Line | Boundary | Emits | Flutter Status / Callers | Coverage |
|---|---|---|---|---|---|---|
| `providers.list` | `handler` | L1090 | `sqlite` | — | `live` (2: `providers_screen.dart`, `settings_screen.dart`) | `handler-inproc` |
| `providers.save` | `gated` | L1100 | `sqlite` | — | `live` (1: `providers_screen.dart`) | `handler-inproc` |
| `providers.delete` | `gated` | L1116 | `sqlite` | — | `live` (1: `providers_screen.dart`) | `handler-inproc` |
| `providers.get_instance` | `handler` | L1149 | `sqlite` | — | `live` (1: `providers_screen.dart`) | `flutter-scripted-mock` |
| `providers.validate` | `gated` | L1169 | `llm-http` | — | `live` (1: `providers_screen.dart`) | `flutter-scripted-mock` |
| `providers.voices` | `handler` | L1183 | `memory-only` | — | `live` (1: `providers_screen.dart`) | `flutter-scripted-mock` |
| `providers.capabilities` | `handler` | L1198 | `memory-only` | — | `live` (1: `providers_screen.dart`) | `flutter-scripted-mock` |
| `providers.load_model` | `gated` | L1213 | `tts` | — | `live` (1: `providers_screen.dart`) | `flutter-scripted-mock` |
| `providers.dispose_instance` | `gated` | L1232 | `memory-only` | — | `live` (1: `providers_screen.dart`) | `flutter-scripted-mock` |
| `providers.voice_designs.list` | `handler` | L1251 | `sqlite` | — | `live` (1: `providers_screen.dart`) | `flutter-scripted-mock` |
| `providers.voice_designs.save` | `gated` | L1266 | `sqlite` | `settings.changed` | `live` (1: `providers_screen.dart`) | `flutter-scripted-mock` |
| `providers.voice_designs.delete` | `gated` | L1291 | `sqlite` | `settings.changed` | `live` (1: `providers_screen.dart`) | `flutter-scripted-mock` |
| `providers.catalog` | `handler` | L1311 | `memory-only` | — | `live` (1: `providers_screen.dart`) | `flutter-scripted-mock` |
| `providers.registry` | `handler` | L1321 | `memory-only` | — | `live` (1: `providers_screen.dart`) | `flutter-scripted-mock` |
| `providers.models` | `gated` | L3523 | `llm-http` | — | `live` (1: `providers_screen.dart`) | `handler-inproc` |
| `llm.complete` | `gated` | L5296 | `llm-http` | — | `live` (1: `producer_suggestions.dart`) | `handler-inproc` |

### Cards/Outfits/Models (17 verbs)

| Action | Gate | Line | Boundary | Emits | Flutter Status / Callers | Coverage |
|---|---|---|---|---|---|---|
| `display-model.resolve` | `handler` | L1436 | `sqlite` | — | `live` (1: `model_stage.dart`) | `handler-inproc` |
| `display-model.list` | `handler` | L1450 | `sqlite` | — | `live` (1: `display_models_screen.dart`) | `flutter-scripted-mock` |
| `stickers.list` | `handler` | L1529 | `sqlite` | — | `live` (2: `sticker_manager_screen.dart`, `sticker_overlay.dart`) | `flutter-scripted-mock` |
| `stickers.put` | `gated` | L1539 | `sqlite` | — | `live` (1: `sticker_manager_screen.dart`) | `flutter-scripted-mock` |
| `stickers.get` | `handler` | L1556 | `sqlite` | — | `live` (2: `sticker_manager_screen.dart`, `sticker_overlay.dart`) | `flutter-scripted-mock` |
| `stickers.delete` | `gated` | L1569 | `sqlite` | — | `live` (1: `sticker_manager_screen.dart`) | `flutter-scripted-mock` |
| `cards.list` | `handler` | L3285 | `sqlite` | — | `live` (4: `cards_screen.dart`, `chat_screen.dart`, `settings_screen.dart`, …) | `handler-inproc` |
| `cards.get` | `handler` | L3363 | `sqlite` | — | `live` (9: `cards_screen.dart`, `chat_composer_controller.dart`, `chat_screen.dart`, …) | `handler-inproc` |
| `cards.export` | `handler` | L3378 | `sqlite` | — | `live` (1: `cards_screen.dart`) | `handler-inproc` |
| `cards.import` | `gated` | L3394 | `sqlite` | — | `live` (1: `cards_screen.dart`) | `handler-inproc` |
| `cards.create` | `gated` | L3409 | `sqlite` | — | `live` (1: `cards_screen.dart`) | `handler-inproc` |
| `onboarding.commit_starter` | `gated` | L3424 | `sqlite` | `settings.changed` | `live` (1: `use_starter_card_commit.dart`) | `handler-inproc` |
| `cards.update` | `gated` | L3440 | `sqlite` | — | `live` (5: `cards_screen.dart`, `providers_screen.dart`, `emotion_calibration_screen.dart`, …) | `handler-inproc` |
| `cards.delete` | `gated` | L3455 | `sqlite` | — | `live` (1: `cards_screen.dart`) | `handler-inproc` |
| `cards.metadata` | `handler` | L3472 | `sqlite` | — | `live` (2: `cards_screen.dart`, `chat_screen.dart`) | `handler-inproc` |
| `cards.metadata.set` | `gated` | L3486 | `sqlite` | — | `live` (2: `cards_screen.dart`, `chat_screen.dart`) | `handler-inproc` |
| `cards.outfits.set` | `gated` | L3507 | `sqlite` | — | `live` (1: `cards_screen.dart`) | `handler-inproc` |

### Memory/Sessions/Journal/STMM/Echo/EventLog (27 verbs)

| Action | Gate | Line | Boundary | Emits | Flutter Status / Callers | Coverage |
|---|---|---|---|---|---|---|
| `stmm.list` | `handler` | L2233 | `sqlite` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `stmm.upsert` | `gated` | L2249 | `sqlite` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `stmm.rebuild` | `gated` | L2289 | `llm-http` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `journal.append` | `gated` | L2421 | `sqlite` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `event_log.append` | `gated` | L2493 | `memory-only` | — | `wrapper-only` (`DaemonClient.eventLogAppend`) | `flutter-scripted-mock` |
| `event_log.recent` | `handler` | L2549 | `memory-only` | — | `live` (1: `memory_screen.dart`) | `flutter-scripted-mock` |
| `event_log.clear` | `gated` | L2564 | `memory-only` | — | `live` (1: `memory_screen.dart`) | `flutter-scripted-mock` |
| `journal.search` | `handler` | L2581 | `sqlite` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `stmm.delete` | `gated` | L2756 | `sqlite` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `stmm.rebuild_today` | `gated` | L2788 | `llm-http` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `stmm.ensure_yesterday` | `gated` | L2868 | `llm-http` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `echo.upsert` | `gated` | L3115 | `sqlite` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `echo.list` | `handler` | L3179 | `sqlite` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `echo.delete` | `gated` | L3208 | `sqlite` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `journal.delete` | `gated` | L3233 | `sqlite` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `retrieval.status` | `handler` | L3261 | `memory-only` | — | `live` (1: `memory_screen.dart`) | `handler-inproc` |
| `retrieval.search` | `handler` | L3162 | `sqlite` | — | `live` (1: `memory_screen.dart`) | `real-ws-e2e` |
| `sessions.list` | `handler` | L3536 | `sqlite` | — | `live` (3: `chat_screen.dart`, `data_screen.dart`, `sessions_screen.dart`) | `handler-inproc` |
| `sessions.export` | `handler` | L3623 | `sqlite` | — | `live` (2: `data_screen.dart`, `sessions_screen.dart`) | `handler-inproc` |
| `sessions.import` | `gated` | L3647 | `sqlite` | — | `live` (2: `data_screen.dart`, `sessions_screen.dart`) | `handler-inproc` |
| `sessions.delete` | `gated` | L3667 | `sqlite` | — | `live` (1: `sessions_screen.dart`) | `handler-inproc` |
| `sessions.fork` | `gated` | L3688 | `sqlite` | — | `live` (2: `chat_screen.dart`, `sessions_screen.dart`) | `handler-inproc` |
| `sessions.activate` | `gated` | L3722 | `sqlite` | — | `live` (2: `chat_screen.dart`, `sessions_screen.dart`) | `handler-inproc` |
| `sessions.universe.set` | `gated` | L3755 | `sqlite` | — | `live` (1: `sessions_screen.dart`) | `handler-inproc` |
| `sessions.character.set` | `gated` | L3787 | `sqlite` | — | `wrapper-only` (`DaemonClient.sessionsCharacterSet`) | `handler-inproc` |
| `sessions.auto_title` | `gated` | L3819 | `sqlite` | — | `live` (1: `sessions_screen.dart`) | `flutter-scripted-mock` |
| `sessions.create` | `gated` | L3878 | `sqlite` | — | `wrapper-only` (`DaemonClient.sessionsCreate`) | `handler-inproc` |

### Settings/Themes/Captions/ControlStrip (4 verbs)

| Action | Gate | Line | Boundary | Emits | Flutter Status / Callers | Coverage |
|---|---|---|---|---|---|---|
| `settings.get` | `conditional` | L1337 | `sqlite` | — | `live` (20: `app.dart`, `chat_composer_controller.dart`, `chat_screen.dart`, …) | `handler-inproc` |
| `settings.set` | `gated` | L1393 | `sqlite` | `settings.changed` | `live` (10: `display_models_screen.dart`, `model_customizer_screen.dart`, `modules_screen.dart`, …) | `handler-inproc` |
| `i18n.translate` | `handler` | L1425 | `memory-only` | — | `none` | `handler-inproc` |
| `control_strip.dispatch` | `gated` | L1484 | `sqlite` | `settings.changed` | `live` (1: `stage_screen.dart`) | `handler-inproc` |

### Speech/Audio/STT/LiveSession (8 verbs)

| Action | Gate | Line | Boundary | Emits | Flutter Status / Callers | Coverage |
|---|---|---|---|---|---|---|
| `speech.synthesize` | `gated` | L4783 | `tts` | — | `live` (1: `speech_playground_screen.dart`) | `flutter-scripted-mock` |
| `stt.transcribe` | `gated` | L4970 | `stt` | — | `live` (1: `speech_playground_screen.dart`) | `flutter-scripted-mock` |
| `live_session.connect` | `gated` | L5009 | `live-relay` | `live_session.frame` | `live` (2: `live_session_controller.dart`, `speech_playground_screen.dart`) | `handler-inproc` |
| `live_session.send` | `gated` | L5055 | `live-relay` | — | `live` (2: `live_session_controller.dart`, `speech_playground_screen.dart`) | `handler-inproc` |
| `live_session.close` | `gated` | L5087 | `live-relay` | — | `live` (2: `live_session_controller.dart`, `speech_playground_screen.dart`) | `handler-inproc` |
| `stt_session.connect` | `gated` | L5125 | `stt` | `stt_session.frame` | `live` (3: `chat_screen.dart`, `speech_playground_screen.dart`, `stt_session_controller.dart`) | `handler-inproc` |
| `stt_session.send` | `gated` | L5233 | `stt` | — | `live` (3: `chat_screen.dart`, `speech_playground_screen.dart`, `stt_session_controller.dart`) | `handler-inproc` |
| `stt_session.close` | `gated` | L5262 | `stt` | — | `live` (3: `chat_screen.dart`, `speech_playground_screen.dart`, `stt_session_controller.dart`) | `handler-inproc` |

### MCP/ACP/Discord (23 verbs)

| Action | Gate | Line | Boundary | Emits | Flutter Status / Callers | Coverage |
|---|---|---|---|---|---|---|
| `mcp.list_servers` | `gated` | L3934 | `mcp` | — | `live` (1: `mcp_config_screen.dart`) | `handler-inproc` |
| `mcp.tools_list` | `gated` | L3965 | `mcp` | — | `live` (1: `mcp_config_screen.dart`) | `handler-inproc` |
| `mcp.tools_call` | `gated` | L4010 | `mcp` | — | `live` (1: `mcp_config_screen.dart`) | `handler-inproc` |
| `mcp.config.get` | `gated` | L4008 | `sqlite` | — | `live` (1: `mcp_config_screen.dart`) | `real-ws-e2e` |
| `mcp.config.set` | `gated` | L4075 | `sqlite` | `settings.changed` | `live` (1: `mcp_config_screen.dart`) | `handler-inproc` |
| `mcp.status` | `handler` | L4091 | `sqlite` | — | `live` (1: `mcp_config_screen.dart`) | `handler-inproc` |
| `discord.status` | `handler` | L4104 | `sqlite` | — | `live` (1: `modules_screen.dart`) | `handler-inproc` |
| `discord.start` | `gated` | L4114 | `sqlite` | `settings.changed` | `live` (1: `modules_screen.dart`) | `handler-inproc` |
| `discord.stop` | `gated` | L4133 | `sqlite` | `settings.changed` | `live` (1: `modules_screen.dart`) | `handler-inproc` |
| `mcp.test` | `gated` | L4150 | `mcp` | — | `live` (1: `mcp_config_screen.dart`) | `handler-inproc` |
| `acp.run` | `gated` (deferred) | L4208 | `acp` | `acp.event` | `live` (1: `acp_status_screen.dart`) | `real-ws-e2e` |
| `acp.prompt` | `gated` (deferred) | L4260 | `acp` | `acp.event` | `live` (1: `acp_status_screen.dart`) | `real-ws-e2e` |
| `acp.list_agents` | `handler` | L4331 | `filesystem` | — | `live` (1: `acp_status_screen.dart`) | `handler-inproc` |
| `acp.list_sessions` | `gated` | L4337 | `acp` | — | `live` (1: `acp_status_screen.dart`) | `handler-inproc` |
| `acp.cancel` | `gated` | L4402 | `acp` | — | `live` (1: `acp_status_screen.dart`) | `handler-inproc` |
| `acp.answer_permission` | `gated` | L4436 | `acp` | — | `live` (1: `acp_status_screen.dart`) | `real-ws-e2e` |
| `acp.create_session` | `gated` | L4491 | `acp` | `acp.event` | `live` (1: `acp_status_screen.dart`) | `handler-inproc` |
| `acp.load_session` | `gated` | L4526 | `acp` | `acp.event` | `live` (1: `acp_status_screen.dart`) | `handler-inproc` |
| `acp.resume_session` | `gated` | L4566 | `acp` | `acp.event` | `live` (1: `acp_status_screen.dart`) | `handler-inproc` |
| `acp.close_session` | `gated` | L4602 | `acp` | — | `live` (1: `acp_status_screen.dart`) | `real-ws-e2e` |
| `acp.delete_session` | `gated` | L4644 | `acp` | — | `live` (1: `acp_status_screen.dart`) | `handler-inproc` |
| `acp.set_mode` | `gated` | L4682 | `acp` | — | `live` (1: `acp_status_screen.dart`) | `handler-inproc` |
| `acp.set_config_option` | `gated` | L4723 | `acp` | — | `live` (1: `acp_status_screen.dart`) | `handler-inproc` |

### DatingSim/Awareness/Vision/Vault (12 verbs)

| Action | Gate | Line | Boundary | Emits | Flutter Status / Callers | Coverage |
|---|---|---|---|---|---|---|
| `gaming.ping` | `gated` | L1460 | `memory-only` | — | `wrapper-only` (`DaemonClient.gamingPing`) | `flutter-scripted-mock` |
| `vault.status` | `handler` | L1586 | `sqlite` | — | `live` (3: `data_screen.dart`, `memory_screen.dart`, `sessions_screen.dart`) | `handler-inproc` |
| `vault.secret_key_policy` | `handler` | L1600 | `memory-only` | — | `live` (1: `data_screen.dart`) | `handler-inproc` |
| `vault.archive.collect` | `gated` | L1673 | `sqlite` | — | `live` (1: `data_screen.dart`) | `handler-inproc` |
| `vault.archive.inspect` | `handler` | L1702 | `memory-only` | — | `live` (1: `data_screen.dart`) | `handler-inproc` |
| `vault.archive.apply` | `gated` | L1727 | `sqlite` | — | `live` (1: `data_screen.dart`) | `handler-inproc` |
| `sessions.media.scrub` | `gated` | L1762 | `filesystem` | — | `live` (1: `data_screen.dart`) | `handler-inproc` |
| `dating_sim.get` | `handler` | L2942 | `sqlite` | — | `live` (1: `dating_screen.dart`) | `handler-inproc` |
| `dating_sim.set` | `gated` | L2962 | `sqlite` | — | `live` (1: `dating_screen.dart`) | `handler-inproc` |
| `dating_sim.evaluate` | `handler` | L2992 | `memory-only` | — | `wrapper-only` (`DaemonClient.datingSimEvaluate`) | `handler-inproc` |
| `dating_sim.generate_narrative` | `gated` | L3024 | `llm-http` | — | `live` (1: `dating_screen.dart`) | `handler-inproc` |
| `vision.describe` | `gated` | L5455 | `vision` | — | `wrapper-only` (`DaemonClient.visionDescribe`) | `handler-inproc` |

## Flutter Screens & Controllers → Verbs/Events Map (36 files)

| Flutter File (`apps/flutter/lib/...`) | Verbs Called | Events Consumed |
|---|---|---|
| `app.dart` | `settings.get` | — |
| `connection/connection_settings_screen.dart` | `dbus:GetGatewayConfig` | — |
| `features/cards/cards_screen.dart` | `cards.create`, `cards.delete`, `cards.export`, `cards.get`, `cards.import`, `cards.list`, `cards.metadata`, `cards.metadata.set`, `cards.outfits.set`, `cards.update` | — |
| `features/chat/chat_composer_controller.dart` | `cards.get`, `chat.cancel`, `chat.send`, `settings.get` | — |
| `features/chat/chat_screen.dart` | `cards.get`, `cards.list`, `cards.metadata`, `cards.metadata.set`, `chat.history`, `event.subscribe`, `event.unsubscribe`, `sessions.activate`, `sessions.fork`, `sessions.list`, `settings.get`, `stt_session.close`, `stt_session.connect`, `stt_session.send` | `emotion.tag`, `settings.changed`, `token.delta` |
| `features/chat/producer_suggestions.dart` | `cards.get`, `llm.complete`, `settings.get` | — |
| `features/data/data_screen.dart` | `sessions.export`, `sessions.import`, `sessions.list`, `sessions.media.scrub`, `vault.archive.apply`, `vault.archive.collect`, `vault.archive.inspect`, `vault.secret_key_policy`, `vault.status` | — |
| `features/dating_sim/dating_screen.dart` | `dating_sim.generate_narrative`, `dating_sim.get`, `dating_sim.set` | — |
| `features/memory/memory_screen.dart` | `echo.delete`, `echo.list`, `echo.upsert`, `event_log.clear`, `event_log.recent`, `journal.append`, `journal.delete`, `journal.search`, `retrieval.search`, `retrieval.status`, `settings.get`, `stmm.delete`, `stmm.ensure_yesterday`, `stmm.list`, `stmm.rebuild`, `stmm.rebuild_today`, `stmm.upsert`, `vault.status` | — |
| `features/models/display_models_screen.dart` | `display-model.list`, `settings.get`, `settings.set` | — |
| `features/models/model_customizer_screen.dart` | `settings.get`, `settings.set` | — |
| `features/modules/acp_status_screen.dart` | `acp.answer_permission`, `acp.cancel`, `acp.close_session`, `acp.create_session`, `acp.delete_session`, `acp.list_agents`, `acp.list_sessions`, `acp.load_session`, `acp.prompt`, `acp.resume_session`, `acp.run`, `acp.set_config_option`, `acp.set_mode` | `acp.event` |
| `features/modules/mcp_config_screen.dart` | `mcp.config.get`, `mcp.config.set`, `mcp.list_servers`, `mcp.status`, `mcp.test`, `mcp.tools_call`, `mcp.tools_list` | — |
| `features/modules/modules_screen.dart` | `discord.start`, `discord.status`, `discord.stop`, `settings.get`, `settings.set` | `settings.changed` |
| `features/onboarding/draft_store.dart` | `settings.get`, `settings.set` | — |
| `features/onboarding/first_run_gate.dart` | `settings.get` | — |
| `features/onboarding/use_starter_card_commit.dart` | `onboarding.commit_starter` | — |
| `features/providers/providers_screen.dart` | `cards.get`, `cards.update`, `providers.capabilities`, `providers.catalog`, `providers.delete`, `providers.dispose_instance`, `providers.get_instance`, `providers.list`, `providers.load_model`, `providers.models`, `providers.registry`, `providers.save`, `providers.validate`, `providers.voice_designs.delete`, `providers.voice_designs.list`, `providers.voice_designs.save`, `providers.voices`, `settings.get`, `settings.set` | — |
| `features/sessions/sessions_screen.dart` | `core.status`, `sessions.activate`, `sessions.auto_title`, `sessions.delete`, `sessions.export`, `sessions.fork`, `sessions.import`, `sessions.list`, `sessions.universe.set`, `vault.status` | — |
| `features/settings/audio_llm_settings_screen.dart` | `settings.get`, `settings.set` | — |
| `features/settings/avatar_model_settings_editor.dart` | `settings.get`, `settings.set` | — |
| `features/settings/emotion_calibration_screen.dart` | `cards.get`, `cards.update`, `settings.get` | — |
| `features/settings/memory_signals_screen.dart` | `cards.get`, `cards.update`, `settings.get` | — |
| `features/settings/settings_screen.dart` | `cards.list`, `providers.list`, `runtime.status`, `settings.get`, `settings.set` | `settings.changed` |
| `features/speech/live_session_controller.dart` | `event.subscribe`, `event.unsubscribe`, `live_session.close`, `live_session.connect`, `live_session.send` | — |
| `features/speech/speech_playground_screen.dart` | `event.subscribe`, `event.unsubscribe`, `live_session.close`, `live_session.connect`, `live_session.send`, `settings.get`, `speech.synthesize`, `stt.transcribe`, `stt_session.close`, `stt_session.connect`, `stt_session.send` | — |
| `features/speech/stt_session_controller.dart` | `event.subscribe`, `event.unsubscribe`, `stt_session.close`, `stt_session.connect`, `stt_session.send` | — |
| `features/stage/native_model_surface.dart` | `settings.get` | `emotion.tag`, `settings.changed` |
| `features/stage/presence_event_state.dart` | — | `presence.changed`, `status.changed` |
| `features/stage/stage_overlay_state.dart` | `event.subscribe`, `event.unsubscribe` | `emotion.tag`, `token.delta` |
| `features/stage/stage_screen.dart` | `control_strip.dispatch`, `settings.set` | — |
| `features/stickers/sticker_manager_screen.dart` | `stickers.delete`, `stickers.get`, `stickers.list`, `stickers.put` | — |
| `features/stickers/sticker_overlay.dart` | `stickers.get`, `stickers.list` | — |
| `main.dart` | `settings.get` | `settings.changed`, `token.delta` |
| `navigation/navigation_shell.dart` | `cards.get`, `cards.list`, `cards.update`, `settings.get`, `settings.set` | `settings.changed` |
| `ui/model_stage.dart` | `cards.get`, `display-model.resolve` | — |

## Rust↔Flutter Mismatches & Critical E2E Gaps

- **Flutter calls without a Rust handler:** **0** (100% of Flutter wire actions resolve to a live Rust built-in or registered handler).
- **Rust verbs with 0 Flutter wrappers/callers (4):** `runtime.ping`, `gateway.config`, `gateway.auth`, `i18n.translate`
- **Wrapper-only Flutter verbs (0 feature screen callers, 6):** `gaming.ping`, `event_log.append`, `dating_sim.evaluate`, `sessions.character.set`, `sessions.create`, `vision.describe`
- **Verbs with 0 Rust gateway-handler tests (24, Flutter-mock-only):** `providers.get_instance`, `providers.validate`, `providers.voices`, `providers.capabilities`, `providers.load_model`, `providers.dispose_instance`, `providers.voice_designs.list`, `providers.voice_designs.save`, `providers.voice_designs.delete`, `providers.catalog`, `providers.registry`, `display-model.list`, `gaming.ping`, `stickers.list`, `stickers.put`, `stickers.get`, `stickers.delete`, `event_log.append`, `event_log.recent`, `event_log.clear`, `retrieval.search`, `sessions.auto_title`, `speech.synthesize`, `stt.transcribe`
- **Verbs lacking real-WS E2E tests:** **109 / 117** (only 8 verbs currently traverse a real TCP/WS socket in tests).
- **Events lacking real-WS E2E tests (7 / 9):** `emotion.tag`, `token.delta`, `presence.changed`, `status.changed`, `settings.changed`, `live_session.frame`, `stt_session.frame`
- **Retired / Honest-Unavailable / Stub verbs:** `i18n.translate` (retired error), `discord.start` & `discord.stop` (local stub flag). (`retrieval.search` wired live via `MemoryRetrieval` in Track-A Wave 2.)
- **Client-only event topic:** `lip_sync.rms` is never emitted by the daemon in production; Flutter measures local PCM amplitude directly.

## Recommended E2E Lane Breakdown

| Lane | Verbs | Events | Mock Boundary | Scope |
|---|---|---|---|---|
| `L1-rust-ws-core-and-auth` | 11 | `status.changed`, `settings.changed`, `presence.changed` | Real SQLite TempDir; loopback TCP listener for gaming.ping | Real TCP/WS ChannelServer + Gateway handshake, auth (simple + module:authenticate + 1008 fail), ping/pong + heartbeat, all 6 built-in RPCs, core.status + status.changed, settings.get (H4 conditional gate for mcp/discord/twitter + ungated sections), settings.set + settings.changed, control_strip.dispatch, i18n.translate, gaming.ping. |
| `L2-rust-ws-cards-models-stickers-vault` | 23 | `settings.changed` | Real SQLite TempDir + TempDir media fixtures; zero external HTTP | Real WS E2E over SQLite for all cards.* (10), onboarding.commit_starter, display-model.* (2), stickers.* (4), vault.* (5), sessions.media.scrub. |
| `L3-rust-ws-memory-sessions-dating` | 28 | — | Real SQLite TempDir; zero external HTTP | Real WS E2E over SQLite for sessions.* (10), chat.history, stmm.list/upsert/delete, journal.append/search/delete, echo.* (3), event_log.* (3), retrieval.* (2), dating_sim.get/set/evaluate. |
| `L4-rust-ws-llm-chat-streaming` | 24 | `token.delta`, `emotion.tag`, `settings.changed` | Local loopback HTTP SSE/JSON stub server for LLM/OpenAI-compat + Real SQLite | Real WS E2E against a local loopback mock HTTP LLM/SSE server covering providers.* (15), chat.send + token.delta + ACT->emotion.tag, chat.cancel + cancelled token.delta, llm.complete, vision.describe, dating_sim.generate_narrative, stmm.rebuild/rebuild_today/ensure_yesterday. |
| `L5-rust-ws-mcp-acp-discord` | 23 | `acp.event`, `settings.changed` | Local fake stdio MCP/ACP child scripts + local HTTP MCP registry mock | Real WS E2E with fake stdio MCP/ACP helper binaries (reusing gateway.rs fake ACP agent pattern) covering mcp.* (7), discord.* (3), acp.* (13) including deferred non-blocking acp.run/acp.prompt + same-socket acp.answer_permission + acp.event. |
| `L6-rust-ws-speech-stt-live-relay` | 8 | `live_session.frame`, `stt_session.frame` | Local loopback mock WS/HTTP TTS, Deepgram STT & Gemini Live Bidi upstream servers | Real WS E2E against local loopback mock HTTP/WS upstream servers covering speech.synthesize, stt.transcribe, live_session.* (3) + live_session.frame, stt_session.* (3) + stt_session.frame. |
| `L7-flutter-full-scripted-mock-e2e` | 113 | `token.delta`, `emotion.tag`, `settings.changed`, `presence.changed`, `status.changed`, `acp.event`, `live_session.frame`, `stt_session.frame` | In-memory ScriptedTransport + stateful FakeDaemonRouter (zero sockets) | Exhaustive Flutter widget+client E2E using a single comprehensive FakeDaemonRouter over ScriptedTransport covering all 113 Flutter-emitted verbs, all 8 daemon-emitted EventTopics + client lip_sync.rms, auth/reconnect/bootstrap, and every one of the 36 interactive Flutter screens/controllers. |
| `L8-cross-stack-loopback-e2e` | 25 | `status.changed`, `settings.changed`, `token.delta`, `emotion.tag`, `acp.event` | Live anima-daemon child process + DirectWebSocketTransport + loopback mock LLM | Real Flutter DaemonClient (DirectWebSocketTransport) <-> real compiled anima-daemon binary on ephemeral loopback port (TempDir SQLite + allowActions:true) verifying end-to-end auth, bootstrap, core.status, settings.set->settings.changed roundtrip, cards/sessions CRUD, chat.send->token.delta+emotion.tag (mock loopback LLM), and acp.run->acp.event->acp.answer_permission. |
