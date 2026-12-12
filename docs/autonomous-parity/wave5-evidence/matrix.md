# Wave-5 Matrix — FLATTENED mode (6 read-only mapping lanes)

> Wave-7 Phase-0 re-freeze 2026-12-11 by `wave7-freeze` (evidence-builder only; app code untouched).
> HEAD `4652ad53085efc559343196f7f2f2f20839d48d9` (`git rev-parse HEAD`).
> Tree modifications: none outside `docs/autonomous-parity/wave5-evidence/` (builder isolation).
>
> **Mode: FLATTENED** (AGENTS.md §11.10 reading for this wave): the coordinator is the
> **sole spawner** and sole committer; lane leads (if any) are validators/aggregators
> only — they spawn nobody and edit no lane-owned file. Workers report to the
> coordinator directly (single-channel final output, §11.7 handoff JSON gate applies).
> All six lanes below are **read-only mapping lanes** (lane_type: mapping/audit):
> no application-code edits in Wave-5 mapping; verdicts only.
>
> `rulings_head: R-041@4cd7647e29f1`
> (first 12 hex of sha256 of `rulings.jsonl`; full sha256
> `4cd7647e29f16ac504fd5b7e74719fe4c657c91fc52771761e407b8f5004fcee`; 42 lines:
> R-001..R-015 + R-010a + R-016..R-041, each exactly once, incl. R-035..R-041 Wave-6 Phase-0. Escrow:
> `docs/autonomous-parity/wave5-evidence/rulings.jsonl`.
>
> Frozen blob (read-only evidence, pins HEAD above):
> `docs/autonomous-parity/wave5-evidence/frozen-evidence.json`
> sha256 `a9d4a8d0756becaf79831a496faa6a11a5b6d3351ffd39339a2e995ff952e6ca`
> (+ `.sha256` sidecar, verified with `sha256sum --check` from this dir). Builder:
> `docs/autonomous-parity/wave5-evidence/wave5-build-evidence.py`
> (adapted from wave4 builder; verb/flutter/importer sections reused verbatim,
> scope widened, allowlist source moved to `core.rs`). Gate record: `gate.json`
> in this dir. Slices: `docs/autonomous-parity/wave5-evidence/slices/*.json`
> (one per target file).

## Scope & census (full purge-candidate universe)

- **Targets: 484** = 162 non-test TS stores under
  `packages/stage-ui/src/stores/**` + 322 Vue SFCs on disk under `apps/`+`packages/` excluding
  `apps/stage-tamagotchi/**` (reference-only: inside the 2,128-file importer
  universe, 0 targets; its prod importer edges into targets are recorded in
  each slice `importers` list). Census gate: resolver keys == targets ==
  slices = 484/484/484 (N/N). Wave-6 pin was 503 (165 TS + 338 Vue); delta -19 is purge batches v9/v10 + Wave-6 TS drops now on disk (3 stores + 16 Vue deleted), no new targets.
- **Verbs: 91 registered, 0 not-implemented** at HEAD. Wave-4 D1/D2
  verbs are implemented: `acp.list_agents` (gateway.rs:3873) + the full
  `providers.*` spine — `providers.get_instance` (:990), `providers.validate`
  (:1010), `providers.voices` (:1024), `providers.capabilities` (:1039),
  `providers.load_model` (:1054), `providers.dispose_instance` (:1073),
  `providers.voice_designs.list` (:1092), `.save` (:1107), `.delete` (:1132),
  `providers.catalog` (:1155), `providers.registry` (:1165) — plus existing
  `providers.list/save/delete/models`. Wave-6 gap verbs added (`d4f65c24`): `display-model.list` (gateway.rs:1290), `gaming.ping` (:1300), `stickers.list/put/get/delete` (:1317+). `speech.synthesize` (:4072) allowlist
  is 25 ids from `crates/anima-daemon/src/core.rs` `SPEECH_SYNTHESIZE_ALLOWED`
  (builder reads core.rs; gateway inline const no longer exists).
- **`display-model.list` present** (gateway.rs:1290, implemented; Wave-6 fixture PASS — supersedes the Wave-6 Phase-0 absent pin);
  `display-model.resolve` (:1265) is implemented. R-019 merge scope stands (daemon owns catalog; binaries client-side).
- **Flutter callers (blob `verb_summary`):** `providers.get_instance` class
  `feature` (feat2 via `providers_engine.dart` post-4b; wrapper+feature legs
  landed — daemon spine now has a Flutter client leg via providers_engine.dart);
  `display-model.resolve` class `feature` (feature=1, wrapper-method
  `displayModelResolve`); `display-model.list` class `feature` (feature=1, `displayModelList`); `stickers.*` class `feature` (feature=2 each); `speech.synthesize`/`stt.transcribe` now
  **feature** (feature=1 each via `speech_playground_screen.dart` `707eee51`; were wrapper-only feature=0 at `d7bdadee` — R-005 flip recorded); `gaming.ping` class `none` (feature=0, no wrapper leg); `acp.list_agents` implemented
  (see blob `wave5_verbs` for per-verb callers).
- **Settings inventory:** 28 sections in blob `settings_sections` (daemon
  `core.rs` + Flutter hits; +twitter/factorio/backup in Wave-6).
- **Lane partition (mechanical, disjoint, exhaustive):** providers-purge 39, speech-purge 19, display-model-purge 1, settings-purge 106, sessions-purge 25, misc-purge 300 = 490 Owned rows (484 alive in census + 6 pre-existing misc ghost rows not on disk, see Wave-7 remap). (Wave-5 original census was 39/26/1/233/25/446 = 770; lane counts above are the surviving Owned rows on disk at `4652ad53` — 19 rows deleted by purge batches v9/v10 + Wave-6 drops since the `d7bdadee` pin were struck from Owned in the Deleted section but counted in the original misc total.) Partition rule
  (applied in this order): `stores/providers/**`+`stores/providers.ts` →
  providers-purge; `display-model*` → display-model-purge;
  `stores/settings/**` or path contains `settings` or settings-shaped store
  names (positioning/user-profile/theme/general/control-strip/
  faculty-defaults/controls-island/stage-model/background/stickers/twitter/
  custom-characters) → settings-purge; `stores/chat/**`+`stores/chat.ts` or
  `*session*` basename → sessions-purge; speech/hearing/audio/caption/
  whisper/... keywords → speech-purge; remainder → misc-purge. Coordinator
  may re-cut misc/settings rows by amendment (escrow `class:matrix`);
  workers never move files across lanes (§11.6/§11.12).

### providers-purge — providers-purge (lane_type: mapping/audit, read-only)

TS providers subtree + `stores/providers.ts` shim (Wave-4 T1 set + shim). Daemon spine V-01..V-05+V-08 implemented; judge each file against `providers.*` verbs + Flutter `summary` (R-005 wrapper-only = no caller).

Owned items:
`packages/stage-ui/src/stores/providers.ts`
`packages/stage-ui/src/stores/providers/aliyun/index.ts`
`packages/stage-ui/src/stores/providers/aliyun/stream-transcription.ts`
`packages/stage-ui/src/stores/providers/aliyun/token.ts`
`packages/stage-ui/src/stores/providers/aliyun/utils.ts`
`packages/stage-ui/src/stores/providers/apple-core-ai/index.ts`
`packages/stage-ui/src/stores/providers/converters.ts`
`packages/stage-ui/src/stores/providers/elevenlabs/list-models.ts`
`packages/stage-ui/src/stores/providers/elevenlabs/native.ts`
`packages/stage-ui/src/stores/providers/free-ai-catalog.ts`
`packages/stage-ui/src/stores/providers/helpers.ts`
`packages/stage-ui/src/stores/providers/kokoro-audio-utils.ts`
`packages/stage-ui/src/stores/providers/ming3-audio-utils.ts`
`packages/stage-ui/src/stores/providers/ming3-catalog.ts`
`packages/stage-ui/src/stores/providers/moondream/index.ts`
`packages/stage-ui/src/stores/providers/moss-audio-utils.ts`
`packages/stage-ui/src/stores/providers/openai-compatible-builder.ts`
`packages/stage-ui/src/stores/providers/pocket-audio-utils.ts`
`packages/stage-ui/src/stores/providers/registry/chat-local.ts`
`packages/stage-ui/src/stores/providers/registry/index.ts`
`packages/stage-ui/src/stores/providers/registry/local-engines.ts`
`packages/stage-ui/src/stores/providers/registry/speech.ts`
`packages/stage-ui/src/stores/providers/registry/transcription.ts`
`packages/stage-ui/src/stores/providers/runtime/daemon-providers.ts`
`packages/stage-ui/src/stores/providers/runtime/instance-store.ts`
`packages/stage-ui/src/stores/providers/runtime/instances.ts`
`packages/stage-ui/src/stores/providers/runtime/lifecycle.ts`
`packages/stage-ui/src/stores/providers/runtime/models.ts`
`packages/stage-ui/src/stores/providers/runtime/validation.ts`
`packages/stage-ui/src/stores/providers/selectors/availability.ts`
`packages/stage-ui/src/stores/providers/selectors/config.ts`
`packages/stage-ui/src/stores/providers/sse-audio-stream.ts`
`packages/stage-ui/src/stores/providers/types.ts`
`packages/stage-ui/src/stores/providers/voicevox/engine.ts`
`packages/stage-ui/src/stores/providers/web-llm/index.ts`
`packages/stage-ui/src/stores/providers/web-rwkv/format.ts`
`packages/stage-ui/src/stores/providers/web-rwkv/index.ts`
`packages/stage-ui/src/stores/providers/web-speech-api/index.ts`
`packages/stage-ui/src/stores/providers/whisper-local/index.ts`

Escrow: `docs/autonomous-parity/wave5-evidence/rulings.jsonl`. Blob: `docs/autonomous-parity/wave5-evidence/frozen-evidence.json`.

### speech-purge — speech-purge (lane_type: mapping/audit, read-only)

Speech/hearing/audio/caption surfaces (stores + SFCs). `speech.synthesize` allowlist 25 ids (core.rs); `stt.transcribe` wrapper-only (R-005); V-06/V-07 specced.

Owned items:
`packages/stage-layouts/src/components/Layouts/MobileWhisperSheet.vue`
`packages/stage-ui/src/components/gadgets/audio-spectrum-visualizer.vue`
`packages/stage-ui/src/components/gadgets/audio-spectrum.vue`
`packages/stage-ui/src/components/scenarios/chat/WhisperComposerBar.vue`
`packages/stage-ui/src/components/scenarios/chat/WhisperDock.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-hearing.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-speech.vue`
`packages/stage-ui/src/components/scenes/CaptionPanel.vue`
`packages/stage-ui/src/stores/audio.ts`
`packages/stage-ui/src/stores/modules/gemini-live-seams.ts`
`packages/stage-ui/src/stores/modules/hearing-speech-input-pipeline.ts`
`packages/stage-ui/src/stores/modules/hearing-store.ts`
`packages/stage-ui/src/stores/modules/hearing.ts`
`packages/stage-ui/src/stores/modules/speech.ts`
`packages/stage-ui/src/stores/speech-runtime.ts`

Escrow: `docs/autonomous-parity/wave5-evidence/rulings.jsonl`. Blob: `docs/autonomous-parity/wave5-evidence/frozen-evidence.json`.

### display-model-purge — display-model-purge (lane_type: mapping/audit, read-only)

`display-models.ts` only — R-019 merge: daemon `display-model.resolve` implemented, `display-model.list` still missing; binaries stay client-side.

Owned items:
`packages/stage-ui/src/stores/display-models.ts`

Escrow: `docs/autonomous-parity/wave5-evidence/rulings.jsonl`. Blob: `docs/autonomous-parity/wave5-evidence/frozen-evidence.json`.

### settings-purge — settings-purge (lane_type: mapping/audit, read-only)

Settings-shaped stores + all settings SFCs/pages. 25 daemon sections (blob `settings_sections`); R-017/R-021 inventory rulings apply. Unified settings store is prerequisite, handled last (standing deletion-order rule).

Owned items:
`apps/stage-web/src/pages/settings/system/developer.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/CardImportWizard.vue`
`packages/stage-pages/src/pages/settings/components/SettingsSearchBar.vue`
`packages/stage-pages/src/pages/settings/components/SettingsUpdateBanner.vue`
`packages/stage-pages/src/pages/settings/dating-sim.vue`
`packages/stage-pages/src/pages/settings/modules/agentic-os.vue`
`packages/stage-pages/src/pages/settings/modules/cloud-sync.vue`
`packages/stage-pages/src/pages/settings/modules/components/GlobalFacultiesMatrix.vue`
`packages/stage-pages/src/pages/settings/modules/components/LifetimeHistoryModal.vue`
`packages/stage-pages/src/pages/settings/modules/components/LifetimeMemoryView.vue`
`packages/stage-pages/src/pages/settings/modules/components/LifetimeProvisioningModal.vue`
`packages/stage-pages/src/pages/settings/modules/components/McpConnectionTestPanel.vue`
`packages/stage-pages/src/pages/settings/modules/libp2p.vue`
`packages/stage-pages/src/pages/settings/modules/memory-lifetime.vue`
`packages/stage-pages/src/pages/settings/modules/memory-short-term.vue`
`packages/stage-pages/src/pages/settings/modules/messaging-friends.vue`
`packages/stage-pages/src/pages/settings/modules/system-one.vue`
`packages/stage-pages/src/pages/settings/modules/text-to-motion.vue`
`packages/stage-pages/src/pages/settings/providers/cloud/local-fs.vue`
`packages/stage-pages/src/pages/settings/providers/motion/flowmdm.vue`
`packages/stage-pages/src/pages/settings/providers/system1/[providerId].vue`
`packages/stage-pages/src/pages/settings/providers/system1/laya-local.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-advanced-settings.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-basic-settings.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-settings-container.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-settings-layout.vue`
`packages/stage-ui/src/components/scenarios/settings/ModelCacheManager.vue`
`packages/stage-ui/src/components/scenarios/settings/StageControlEditor.vue`
`packages/stage-ui/src/components/scenarios/settings/bar.vue`
`packages/stage-ui/src/components/scenarios/settings/button-bar.vue`
`packages/stage-ui/src/components/scenarios/settings/check-bar.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/ModelCustomizer.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/components/ModelCustomizerSkeleton.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/components/ModelPromptGeneratorModal.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/components/ModelSceneSettings.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/components/WardrobeMeshTreeNode.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/hacker-studio/HackerStudioShell.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/vrm-expressions.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/vrm-vhack/HackerPanel.vue`
`packages/stage-ui/src/components/widgets/SettingsSearchBar.vue`
`packages/stage-ui/src/components/widgets/SettingsThemeHeaderWidget.vue`
`packages/stage-ui/src/stores/background.ts`
`packages/stage-ui/src/stores/faculty-defaults.ts`
`packages/stage-ui/src/stores/settings/audio-device.ts`
`packages/stage-ui/src/stores/settings/captions.ts`
`packages/stage-ui/src/stores/settings/chat.ts`
`packages/stage-ui/src/stores/settings/control-strip.ts`
`packages/stage-ui/src/stores/settings/controls-island.ts`
`packages/stage-ui/src/stores/settings/general.ts`
`packages/stage-ui/src/stores/settings/index.ts`
`packages/stage-ui/src/stores/settings/live2d.ts`
`packages/stage-ui/src/stores/settings/positioning.ts`
`packages/stage-ui/src/stores/settings/spine.ts`
`packages/stage-ui/src/stores/settings/stage-model.ts`
`packages/stage-ui/src/stores/settings/theme.ts`
`packages/stage-ui/src/stores/settings/user-profile.ts`
`packages/stage-ui/src/stores/stickers.ts`

Escrow: `docs/autonomous-parity/wave5-evidence/rulings.jsonl`. Blob: `docs/autonomous-parity/wave5-evidence/frozen-evidence.json`.

### sessions-purge — sessions-purge (lane_type: mapping/audit, read-only)

Chat/session stores (`stores/chat/**`, `stores/chat.ts`, `*session*`, `live-session`). R-023 three-leg rule for live-session applies.

Owned items:
`packages/stage-ui/src/stores/chat.ts`
`packages/stage-ui/src/stores/chat/compaction.ts`
`packages/stage-ui/src/stores/chat/composer-draft-bridge.ts`
`packages/stage-ui/src/stores/chat/constants.ts`
`packages/stage-ui/src/stores/chat/context-providers/index.ts`
`packages/stage-ui/src/stores/chat/context-providers/scenes.ts`
`packages/stage-ui/src/stores/chat/error-formatter.ts`
`packages/stage-ui/src/stores/chat/hooks.ts`
`packages/stage-ui/src/stores/chat/input-bridge.ts`
`packages/stage-ui/src/stores/chat/intrusion-staging.ts`
`packages/stage-ui/src/stores/chat/intrusions.ts`
`packages/stage-ui/src/stores/chat/message-sanitizer.ts`
`packages/stage-ui/src/stores/chat/recent-topics.ts`
`packages/stage-ui/src/stores/chat/session-message-merge.ts`
`packages/stage-ui/src/stores/chat/session-store.ts`
`packages/stage-ui/src/stores/chat/stream-store.ts`
`packages/stage-ui/src/stores/chat/tool-bridge.ts`
`packages/stage-ui/src/stores/modules/live-session.ts`

Escrow: `docs/autonomous-parity/wave5-evidence/rulings.jsonl`. Blob: `docs/autonomous-parity/wave5-evidence/frozen-evidence.json`.

### misc-purge — misc-purge (lane_type: mapping/audit, read-only)

Everything else in the purge-candidate universe (remaining stores + non-settings SFCs). Default lane; coordinator may carve sub-lanes by amendment before spawn.

Owned items:
`apps/component-calling/src/App.vue`
`apps/component-calling/src/pages/index.vue`
`apps/component-calling/src/plugins/plugin-component-calling-weather/components/Skeleton.vue`
`apps/component-calling/src/plugins/plugin-component-calling-weather/components/Weather.vue`
`apps/stage-web/src/App.vue`
`apps/stage-web/src/components/Devtools/PerformanceOverlay.vue`
`apps/stage-web/src/pages/index.vue`
`packages/stage-layouts/src/components/Backgrounds/DialogPicker.vue`
`packages/stage-layouts/src/components/Backgrounds/Provider.vue`
`packages/stage-layouts/src/components/Backgrounds/default/index.vue`
`packages/stage-layouts/src/components/Backgrounds/default/part-animated-wave.vue`
`packages/stage-layouts/src/components/Backgrounds/default/pattern-cross.vue`
`packages/stage-layouts/src/components/Backgrounds/default/preview.vue`
`packages/stage-layouts/src/components/Backgrounds/patterns/pattern-bubbles.vue`
`packages/stage-layouts/src/components/Backgrounds/patterns/pattern-crosses.vue`
`packages/stage-layouts/src/components/Backgrounds/patterns/pattern-hearts.vue`
`packages/stage-layouts/src/components/Backgrounds/patterns/pattern-notes.vue`
`packages/stage-layouts/src/components/Backgrounds/patterns/pattern-petals.vue`
`packages/stage-layouts/src/components/Backgrounds/patterns/pattern-stars.vue`
`packages/stage-layouts/src/components/Layouts/HeaderLink.vue`
`packages/stage-layouts/src/components/Layouts/InteractiveArea.vue`
`packages/stage-layouts/src/components/Layouts/MobileHeader.vue`
`packages/stage-layouts/src/components/Layouts/MobileHeaderLink.vue`
`packages/stage-layouts/src/components/Layouts/MobileSessionSwitcherPopover.vue`
`packages/stage-layouts/src/components/Layouts/MobileUtilityPopover.vue`
`packages/stage-layouts/src/components/Layouts/ViewControls/Inputs.vue`
`packages/stage-layouts/src/components/Widgets/ChatArea.vue`
`packages/stage-layouts/src/components/Widgets/ChatContainer.vue`
`packages/stage-layouts/src/components/Widgets/IndicatorMicVolume.vue`
`packages/stage-pages/src/pages/knowledge-graph/MindMapExplorer.vue`
`packages/stage-pages/src/pages/knowledge-graph/components/ChronologicalTimelineView.vue`
`packages/stage-pages/src/pages/knowledge-graph/components/ConstellationCanvas.vue`
`packages/stage-pages/src/pages/knowledge-graph/components/EntityDetailDrawer.vue`
`packages/stage-pages/src/pages/knowledge-graph/components/KnowledgeGraphOverview.vue`
`packages/stage-pages/src/pages/knowledge-graph/components/MindMapHeader.vue`
`packages/stage-pages/src/pages/knowledge-graph/components/MindMapZeroState.vue`
`packages/stage-pages/src/pages/knowledge-graph/components/UniversalTimeScrubber.vue`
`packages/stage-pages/src/pages/v2/index.vue`
`packages/stage-ui-live2d/src/components/devtools/Live2dGimmickDeck.vue`
`packages/stage-ui-live2d/src/components/scenes/Live2D.vue`
`packages/stage-ui-live2d/src/components/scenes/live2d/Canvas.vue`
`packages/stage-ui-live2d/src/components/scenes/live2d/Model.vue`
`packages/stage-ui-mmd/src/components/scenes/MMD.vue`
`packages/stage-ui-spine/src/components/scenes/Spine.vue`
`packages/stage-ui-spine/src/components/scenes/spine/Canvas.vue`
`packages/stage-ui-spine/src/components/scenes/spine/Model.vue`
`packages/stage-ui-three/src/components/Controls/OrbitControls.vue`
`packages/stage-ui-three/src/components/Environment/SkyBox.vue`
`packages/stage-ui-three/src/components/Model/VRMModel.vue`
`packages/stage-ui-three/src/components/ThreeScene.vue`
`packages/stage-ui/src/components/data-pane/color-picker.vue`
`packages/stage-ui/src/components/data-pane/container.vue`
`packages/stage-ui/src/components/data-pane/property-color.vue`
`packages/stage-ui/src/components/data-pane/property-number.vue`
`packages/stage-ui/src/components/form/range/color-hue-range.story.vue`
`packages/stage-ui/src/components/form/range/round-range.story.vue`
`packages/stage-ui/src/components/gadgets/level-meter.vue`
`packages/stage-ui/src/components/gadgets/test-dummy-marker-flat.vue`
`packages/stage-ui/src/components/gadgets/test-dummy-marker.vue`
`packages/stage-ui/src/components/graphics/volumed.vue`
`packages/stage-ui/src/components/layouts/backgrounds/background-gradient-overlay.vue`
`packages/stage-ui/src/components/layouts/page-header.vue`
`packages/stage-ui/src/components/layouts/ripple-grid/index.vue`
`packages/stage-ui/src/components/layouts/section.vue`
`packages/stage-ui/src/components/markdown/markdown-renderer.vue`
`packages/stage-ui/src/components/menu/icon-item.vue`
`packages/stage-ui/src/components/menu/radio-card-detail.vue`
`packages/stage-ui/src/components/menu/radio-card-simple.vue`
`packages/stage-ui/src/components/misc/CharacterAvatar.vue`
`packages/stage-ui/src/components/misc/ProcessLifecycleCard.vue`
`packages/stage-ui/src/components/misc/alert.vue`
`packages/stage-ui/src/components/misc/profile-switcher-popover.vue`
`packages/stage-ui/src/components/modules/MessagingFriends.vue`
`packages/stage-ui/src/components/physics/cursor-momentum.vue`
`packages/stage-ui/src/components/scenarios/StageConfigOverlay.vue`
`packages/stage-ui/src/components/scenarios/about/about-content.vue`
`packages/stage-ui/src/components/scenarios/acting/EmotionCalibrationStudio.vue`
`packages/stage-ui/src/components/scenarios/arcade/ArcadeGhostCursor.vue`
`packages/stage-ui/src/components/scenarios/arcade/ArcadeGridOverlay.vue`
`packages/stage-ui/src/components/scenarios/arcade/ArcadeViewport.vue`
`packages/stage-ui/src/components/scenarios/chat/BrainModelFavoriteModal.vue`
`packages/stage-ui/src/components/scenarios/chat/BrainModelPicker.vue`
`packages/stage-ui/src/components/scenarios/chat/ChatBrainPopover.vue`
`packages/stage-ui/src/components/scenarios/chat/ChatImagesPopover.vue`
`packages/stage-ui/src/components/scenarios/chat/ChatMemoryPopover.vue`
`packages/stage-ui/src/components/scenarios/chat/ChatSessionModal.vue`
`packages/stage-ui/src/components/scenarios/chat/DirectorNoteBubble.vue`
`packages/stage-ui/src/components/scenarios/chat/JournalMomentModal.vue`
`packages/stage-ui/src/components/scenarios/chat/JournalPreviewModal.vue`
`packages/stage-ui/src/components/scenarios/chat/MusicTrackPreview.vue`
`packages/stage-ui/src/components/scenarios/chat/ProducerChoiceBubble.vue`
`packages/stage-ui/src/components/scenarios/chat/ProducerGuidanceModal.vue`
`packages/stage-ui/src/components/scenarios/chat/VoiceInputHover.vue`
`packages/stage-ui/src/components/scenarios/chat/VoiceInputHoverCard.vue`
`packages/stage-ui/src/components/scenarios/chat/assistant-item.vue`
`packages/stage-ui/src/components/scenarios/chat/components/CharacterContextView.vue`
`packages/stage-ui/src/components/scenarios/chat/components/DirectorMonitorView.vue`
`packages/stage-ui/src/components/scenarios/chat/components/action-menu/index.vue`
`packages/stage-ui/src/components/scenarios/chat/components/sticker.vue`
`packages/stage-ui/src/components/scenarios/chat/error-item.vue`
`packages/stage-ui/src/components/scenarios/chat/history.vue`
`packages/stage-ui/src/components/scenarios/chat/response-part.vue`
`packages/stage-ui/src/components/scenarios/chat/tool-call-block.vue`
`packages/stage-ui/src/components/scenarios/chat/user-item.vue`
`packages/stage-ui/src/components/scenarios/consciousness/ConsciousnessProbeTester.vue`
`packages/stage-ui/src/components/scenarios/consciousness/ConsciousnessRouteSelector.vue`
`packages/stage-ui/src/components/scenarios/consciousness/ConsciousnessWorkspace.vue`
`packages/stage-ui/src/components/scenarios/dialogs/CharacterContextDialog.vue`
`packages/stage-ui/src/components/scenarios/dialogs/ExpressionCurationModal.vue`
`packages/stage-ui/src/components/scenarios/dialogs/UniversePickerModal.vue`
`packages/stage-ui/src/components/scenarios/dialogs/VoiceCreatorModal.vue`
`packages/stage-ui/src/components/scenarios/dialogs/background-picker/background-picker-dialog.vue`
`packages/stage-ui/src/components/scenarios/dialogs/background-picker/background-picker.vue`
`packages/stage-ui/src/components/scenarios/dialogs/cloudflare/CloudflareConnectDialog.vue`
`packages/stage-ui/src/components/scenarios/dialogs/download/GetNativeAppDialog.vue`
`packages/stage-ui/src/components/scenarios/dialogs/lifetime-memory/LifetimeProvisioningModal.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/step-provider-configuration.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/assistant-bubble.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/experience-compatibility-panel.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/provider-picker-grid.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/sliding-stepper.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/vessel-coverflow.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/onboarding-v3.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/quick-start.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-appearance.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-artistry.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-consciousness.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-emotions.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-experience.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-finale.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-memory.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-persona.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-proactivity.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-profile.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-sensory.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-thinking.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-tools.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-triage.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-vessel.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-vision.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-welcome.vue`
`packages/stage-ui/src/components/scenarios/dialogs/stage-background-picker/StageBackgroundDialogPicker.vue`
`packages/stage-ui/src/components/scenarios/dialogs/stage-background-picker/StageBackgroundPicker.vue`
`packages/stage-ui/src/components/scenarios/layout/ControlStrip.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-api-key-input.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-base-url-input.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-instances-section.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-model-browser.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-validation-alerts.vue`
`packages/stage-ui/src/components/scenarios/providers/selective-sync-panel.vue`
`packages/stage-ui/src/components/scenarios/toasters/toaster-pwa-update-ready.vue`
`packages/stage-ui/src/components/scenarios/toasters/toaster-root.vue`
`packages/stage-ui/src/components/scenarios/widgets/MicroAppCatalog.vue`
`packages/stage-ui/src/components/scenarios/widgets/StageWidgetOverlay.vue`
`packages/stage-ui/src/components/scenarios/widgets/StageWidgetsContainer.vue`
`packages/stage-ui/src/components/scenes/ControlStripHost.vue`
`packages/stage-ui/src/components/scenes/DatingSimOverlay.vue`
`packages/stage-ui/src/components/scenes/HeadTetheredCanvas2D.vue`
`packages/stage-ui/src/components/scenes/HeadTetheredRadialMenu.vue`
`packages/stage-ui/src/components/scenes/ModeSelectorModal.vue`
`packages/stage-ui/src/components/scenes/RendererStage.vue`
`packages/stage-ui/src/components/scenes/StorySelectorModal.vue`
`packages/stage-ui/src/components/widgets/ColorPalette.vue`
`packages/stage-ui/src/stores/agentic-intentions.ts`
`packages/stage-ui/src/stores/agentic.ts`
`packages/stage-ui/src/stores/ai/models/vad.ts`
`packages/stage-ui/src/stores/analytics/index.ts`
`packages/stage-ui/src/stores/character/index.ts`
`packages/stage-ui/src/stores/character/notebook.ts`
`packages/stage-ui/src/stores/character/orchestrator/agents/event-handler-spark-notify/index.ts`
`packages/stage-ui/src/stores/character/orchestrator/index.ts`
`packages/stage-ui/src/stores/character/orchestrator/store.ts`
`packages/stage-ui/src/stores/characters.ts`
`packages/stage-ui/src/stores/companion.ts`
`packages/stage-ui/src/stores/dating-sim.ts`
`packages/stage-ui/src/stores/devtools/websocket-inspector.ts`
`packages/stage-ui/src/stores/echo-chips.ts`
`packages/stage-ui/src/stores/embassy-inbox.ts`
`packages/stage-ui/src/stores/entity-ledger.ts`
`packages/stage-ui/src/stores/event-log.ts`
`packages/stage-ui/src/stores/index.ts`
`packages/stage-ui/src/stores/journal-preview.ts`
`packages/stage-ui/src/stores/lhack.ts`
`packages/stage-ui/src/stores/live2d.ts`
`packages/stage-ui/src/stores/llm.ts`
`packages/stage-ui/src/stores/markdown-stress.ts`
`packages/stage-ui/src/stores/mcp-tool-bridge.ts`
`packages/stage-ui/src/stores/mcp-web-config.ts`
`packages/stage-ui/src/stores/mcp.ts`
`packages/stage-ui/src/stores/memory-lifetime.ts`
`packages/stage-ui/src/stores/memory-short-term.ts`
`packages/stage-ui/src/stores/memory-text-journal.ts`
`packages/stage-ui/src/stores/mods/api/channel-server.ts`
`packages/stage-ui/src/stores/mods/api/context-bridge.ts`
`packages/stage-ui/src/stores/modules/airi-card.ts`
`packages/stage-ui/src/stores/modules/arcade-knowledge.ts`
`packages/stage-ui/src/stores/modules/cloudflare-auth.ts`
`packages/stage-ui/src/stores/modules/cloudflare.ts`
`packages/stage-ui/src/stores/modules/consciousness.ts`
`packages/stage-ui/src/stores/modules/cors-proxy-worker-script.ts`
`packages/stage-ui/src/stores/modules/discord-outbound.ts`
`packages/stage-ui/src/stores/modules/discord.ts`
`packages/stage-ui/src/stores/modules/index.ts`
`packages/stage-ui/src/stores/modules/libp2p.ts`
`packages/stage-ui/src/stores/modules/nan0.ts`
`packages/stage-ui/src/stores/modules/screen-watcher.ts`
`packages/stage-ui/src/stores/modules/system-one.ts`
`packages/stage-ui/src/stores/modules/text-to-motion.ts`
`packages/stage-ui/src/stores/modules/tools/bash.ts`
`packages/stage-ui/src/stores/modules/tools/motion.ts`
`packages/stage-ui/src/stores/modules/tools/text-journal.ts`
`packages/stage-ui/src/stores/modules/vision.ts`
`packages/stage-ui/src/stores/modules/vision/orchestrator.ts`
`packages/stage-ui/src/stores/nap-chat-coordinator.ts`
`packages/stage-ui/src/stores/nap-chat.ts`
`packages/stage-ui/src/stores/onboarding.ts`
`packages/stage-ui/src/stores/peers.ts`
`packages/stage-ui/src/stores/perf-tracer-bridge.ts`
`packages/stage-ui/src/stores/presence.ts`
`packages/stage-ui/src/stores/proactivity-telemetry.ts`
`packages/stage-ui/src/stores/proactivity.ts`
`packages/stage-ui/src/stores/stage-widgets.ts`
`packages/stage-ui/src/stores/sync-engine-merge.ts`
`packages/stage-ui/src/stores/sync-engine.ts`
`packages/stage-ui/src/stores/sync-lease.ts`
`packages/stage-ui/src/stores/sync-tombstones.ts`
`packages/stage-ui/src/stores/vhack.ts`
`packages/ui-transitions/src/components/ArrowTransition.vue`
`packages/ui-transitions/src/components/BubbleWaveOutTransition.vue`
`packages/ui-transitions/src/components/FantasyFallTransition.vue`
`packages/ui-transitions/src/components/MultipleBlocksRevealTransition.vue`
`packages/ui-transitions/src/components/RectanglesRotateTransition.vue`
`packages/ui-transitions/src/components/SlideTransition.vue`
`packages/ui-transitions/src/components/SlopeSlideTransition.vue`
`packages/ui-transitions/src/components/StageTransitionGroup.vue`
`packages/ui/src/components/animations/transition-bidirectional.vue`
`packages/ui/src/components/animations/transition-vertical.vue`
`packages/ui/src/components/form/checkbox/checkbox.vue`
`packages/ui/src/components/form/combobox/combobox.vue`
`packages/ui/src/components/form/content-editable/basic-content-editable.vue`
`packages/ui/src/components/form/field/field-checkbox.vue`
`packages/ui/src/components/form/field/field-input.vue`
`packages/ui/src/components/form/field/field-range.vue`
`packages/ui/src/components/form/field/field-select.vue`
`packages/ui/src/components/form/field/field-text-area.vue`
`packages/ui/src/components/form/field/field-values.vue`
`packages/ui/src/components/form/input/basic-input-file.vue`
`packages/ui/src/components/form/input/input.vue`
`packages/ui/src/components/form/range/color-hue-range.vue`
`packages/ui/src/components/form/range/range.vue`
`packages/ui/src/components/form/range/round-range.vue`
`packages/ui/src/components/form/select-tab/select-tab.vue`
`packages/ui/src/components/form/select/option.vue`
`packages/ui/src/components/form/select/select.vue`
`packages/ui/src/components/form/textarea/basic-text-area.vue`
`packages/ui/src/components/form/textarea/textarea.vue`
`packages/ui/src/components/layouts/collapsible.vue`
`packages/ui/src/components/layouts/screen.vue`
`packages/ui/src/components/misc/alert.vue`
`packages/ui/src/components/misc/button.vue`
`packages/ui/src/components/misc/callout.vue`
`packages/ui/src/components/misc/double-check-button.vue`
`packages/ui/src/components/misc/progress.vue`
`packages/ui/src/components/misc/qrcode.vue`

Escrow: `docs/autonomous-parity/wave5-evidence/rulings.jsonl`. Blob: `docs/autonomous-parity/wave5-evidence/frozen-evidence.json`.

## Reconciliation / spawn notes

- FLATTENED: coordinator spawns all workers directly; ≥6 lanes are read-only
  mapping (writer-count cap §11.6 binds concurrent *editing* lanes only —
  mapping workers write nothing, so this wave is exempt). Coordinator is sole
  committer (§11.7); workers commit nothing.
- Lane rows are pairwise disjoint and exhaustive over the 484-target census
  (490 Owned rows = 484 alive + 6 pre-existing misc ghost rows not on disk: ViewControls/Inputs.vue, 2× range story, ui range×2, ui select/option — see Deleted section; deletion lanes strike, this freeze does not).
- misc-purge (300 owned, 294 alive) and settings-purge (106 owned) are large: coordinator should
  split each into ≤40-file worker slices (2–4 files/worker per §11.10 sizing)
  at spawn without changing lane ownership.
- Frozen blob HEAD must equal spawn-time HEAD; a HEAD move touching evidence
  surfaces invalidates the freeze — builder re-runs, new hash = new matrix
  version (§11.11).

## Verification gate (Wave-7 Phase-0 re-freeze, all pass, this build)

1. `providers.get_instance` implemented:true (gateway.rs:990) + full spine
   implemented; `acp.list_agents` implemented:true (gateway.rs:3873);
   0 not-implemented verbs of 91. ✓ (blob `fixtures`)
2. Multiline-import catch: resolver `multiline-v3` — CharacterAvatar.vue →
   `display-models.ts`, MessagingFriends.vue → `session-store.ts`,
   HeadTetheredCanvas2D.vue → `settings/index.ts` all present in blob importers
   (`multiline_import_catch_*` fixtures true). ✓
3. `dating_sim.*` feature:0 — `dating_sim.get/set/evaluate/generate_choices` all
   class `wrapper-only`, feature=0 (blob `verb_summary`; `dating_sim_feature_zero` true). ✓
4. `speech.synthesize` allowlist = 25 ids from core.rs
   `SPEECH_SYNTHESIZE_ALLOWED`; class now `feature` feature=1 (speech playground
   caller `707eee51`). ✓
5. Known zero-consumer shapes: 62 targets with 0 prod importers (builder
   `zero_prod_importer_count`); Wave-7 R-002 probe re-ran slice dynamic_risk +
   `import()` basename sweep + package-alias sweep + template-tag sweep.
   Alias-miss corrections (live, NOT ready): `InteractiveArea.vue`/`MobileHeader.vue`/
   `MobileWhisperSheet.vue` via `@proj-anima/stage-layouts` from stage-web
   `pages/index.vue`. Routed-file correction: stage-pages `pages/**` files are
   `vue-router/auto-routes` entries (`exclude **/components/**`) — zero slice prod
   ≠ dead for route roots; components under `pages/.../components/` ARE orphans
   when zero-ref. ✓
6. New Wave-6 fixtures: `display-model.list` present+implemented (feature f1),
   `stickers.*` present+implemented (feature f2 each), `gaming.ping` present
   (implemented, class none f0), `settings/twitter|factorio|backup` registered
   (core.rs:458-460; twitter flutter hits 2, factorio/backup 0). ✓
7. Blob sha256 == sidecar: `a9d4a8d0756becaf79831a496faa6a11a5b6d3351ffd39339a2e995ff952e6ca` (`sha256sum --check` OK). ✓
8. Census: importer keys == targets == slices = 484/484/484 (162 TS + 322 Vue, delta -19 vs Wave-6 503);
   blob `git_sha` == `4652ad53085efc559343196f7f2f2f20839d48d9`. ✓
9. Rulings 42/42 valid JSON, ids R-001..R-041 exactly once (+R-010a within range),
   sha256 `4cd7647e29f16ac504fd5b7e74719fe4c657c91fc52771761e407b8f5004fcee`;
   `rulings_head: R-041@4cd7647e29f1`. ✓ (no new ruling needed this freeze)
10. No repo edits outside `docs/autonomous-parity/wave5-evidence/`. ✓

## Wave-7 remap (2026-12-11, `wave7-freeze`)

> Verdicts vs fresh slices (`a9d4a8d0…`) + disk existence. Order: consumers → verb → caller → dynamic-risk (first failing criterion named). `READY-OUTRIGHT` requires R-034 end-consumer walk ∅ + R-002 probe clean. `NEEDS-REPOINT` names the daemon/Flutter replacement. `tam-scope` = sole prod importers under `apps/stage-tamagotchi/**` (R-031 terminal wave). `ghost` = Owned row not on disk / not in census. Reuse: files whose prod importer sets are unchanged vs the `d7bdadee` blob reuse prior walks; the 19 changed targets (incl. `configurator.ts` parents died, model-settings quartet parents died, `speech-streaming-playground` parent died, onboarding picker repoint) were re-walked fresh. Owned lists below are NOT struck (deletion lanes do that).

- **Totals (490 Owned rows): READY-OUTRIGHT 45, NEEDS-REPOINT 35, BLOCKED 399, tam-scope 5, ghost 6.**
- providers-purge (39): READY 0, REPOINT 0, BLOCKED 39 (all live-consumers; `providers.*` spine implemented+feature, `providers.registry` none f0).
- speech-purge (19): READY 2 (`step-1-hearing.vue`, `step-6-speech.vue` — R-036 v2 tree), REPOINT 3 (`speech-streaming-playground.vue` template-dead, `hearing.ts` mic/VAD gap, `speech.ts` 3 named gaps), BLOCKED 14.
- display-model-purge (1): `display-models.ts` NEEDS-REPOINT → `display-model.list/resolve` + Flutter `display_models_screen.dart` (47 non-tam consumers repoint first).
- settings-purge (106): READY 16 (topology/header set, card-dialog orphans, model-settings quartet `live2d/mmd/spine/vrm.vue` parents died in v10, `motion/index.vue`), REPOINT 28 (settings section stores → `settings.get/set`, `stickers.ts` leg, explore pair → Flutter explore, routed module pages), BLOCKED 62.
- sessions-purge (25): READY 0, tam-scope 2 (`chat/maintenance.ts`, `chat/salience.ts` — sole tam importers), BLOCKED 23 (incl. `live-session.ts` R-023 three-leg).
- misc-purge (300): READY 27 (R-036 v2 tree 13 files + onboarding-dialog, v3 orphans 3, context-flow pair, layouts plain/stage/default, `IndicatorMicVolume.vue`, `MicroAppCatalog.vue`, `configurator.ts`, `markdown-stress.ts`, component-calling index, v2 index), REPOINT 3 (EmotionCalibrationStudio, sticker-stack/widget), tam-scope 3 (`backup.ts`, `plugin-host-debug.ts`, `plugin-host-capabilities.ts`), ghost 6, BLOCKED 261.
- Top 5 READY-OUTRIGHT purge candidates: (1) onboarding R-036 tree (14 files, atomic with barrel strips `onboarding/index.ts`, `v2/index.ts`); (2) model-settings quartet (`live2d/mmd/spine/vrm.vue`, parents died v10 — verify no router/catalog refs first); (3) topology headers (`SettingsHeaderCombined/Orbital/Track.vue` + `SettingsDynamicClusterList.vue` + `SettingsRecallOverlay.vue`, cluster islands, zero refs); (4) `configurator.ts` + `markdown-stress.ts` (zero prod, parents `gaming-module-factory`/`twitter` deleted in `6b3f26cf`; test co-delete for configurator); (5) v3 orphans (`art-preview-modal.vue`, `comfyui-workflow-modal.vue`, `step-screen.vue`).
- Top 3 construction gaps by unblock-count: (1) live-consumers/repoint-ends (379 BLOCKED files — consumer migration, not verb construction); (2) Flutter feature-caller missing for `dating_sim.*`/`echo.*`/`event_log.append`/`gaming.ping`/`providers.registry` (wrapper-only/none f0 — unblocks `dating-sim.ts`, `echo-chips.ts`, `event-log.ts` legs); (3) flow-parity for foundry/guided + CardCreationTab set (R-033/R-041, 11 files).
- Full per-file verdict list: retained in the builder session artifact; lane totals above are canonical. Deletion lanes must still run pre-delete R-002/R-034 re-verification (alias + routed-page checks) before striking any READY row.
## Deleted (batches v1+)

> Amendment 2026-12-10 (purge-remap2): files below were deleted by purge batch v1 (`8f252e5a`) and struck from their lane Owned lists. Pins, totals, and blob lines above are unchanged; census drift vs blob `5f41e736…` (770 targets) is expected - the blob predates the deletions. Restored kit leaves (revert `11e76311`) are NOT listed: they exist on disk again.

- `8f252e5a` `apps/stage-web/src/pages/settings/characters/components/CharacterCreate.vue`
- `8f252e5a` `packages/stage-pages/src/components/settings-general-fields.vue`
- `8f252e5a` `packages/stage-pages/src/pages/settings/airi-card/components/CardCreate.vue`
- `8f252e5a` `packages/stage-pages/src/pages/settings/airi-card/components/tabs/CardCreationTabArtistry.vue`
- `8f252e5a` `packages/stage-pages/src/pages/settings/airi-card/edit.vue`
- `8f252e5a` `packages/stage-pages/src/pages/settings/modules/mcp.vue`
- `8f252e5a` `packages/stage-pages/src/pages/settings/modules/memory-long-term.vue`
- `8f252e5a` `packages/stage-pages/src/pages/settings/providers/speech/chatterbox.vue`
- `8f252e5a` `packages/stage-pages/src/pages/settings/system/ConnectionSettings.vue`
- `8f252e5a` `packages/stage-pages/src/pages/settings/system/chat.vue`
- `8f252e5a` `packages/stage-pages/src/pages/settings/system/color-scheme.vue`
- `8f252e5a` `packages/stage-pages/src/pages/settings/system/connection.vue`
- `8f252e5a` `packages/stage-ui/src/components/scenarios/settings/model-settings/live2d-customization.vue`
- `8f252e5a` `packages/stage-ui/src/components/scenarios/settings/model-settings/live2d-lhack/LHackerPanel.vue`
- `8f252e5a` `packages/stage-ui/src/components/scenarios/chat/history.story.vue`
- `5f539552f5` `packages/ui/src/components/form/select/option.vue`
- `5f539552f5` `packages/ui/src/components/form/range/color-hue-range.vue`
- `5f539552f5` `packages/ui/src/components/form/range/round-range.vue`
- `5f539552f5` `packages/stage-ui/src/components/form/range/color-hue-range.story.vue`
- `5f539552f5` `packages/stage-ui/src/components/form/range/round-range.story.vue`
- `5f539552f5` `packages/stage-layouts/src/components/Layouts/ViewControls/Inputs.vue`
- `5f539552f5` `packages/stage-layouts/src/components/Layouts/ViewControls/index.ts`
- `5f539552f5` note: barrel-line strips are edits, not deletions - `packages/ui/src/components/form/range/index.ts`, `packages/ui/src/components/form/select/index.ts`; follow-up `0e5ece4646` `packages/stage-layouts/package.json` dangling ViewControls export removed
- `eef695fd` state: 66 files (62 stage-pages settings + 3 stage-web settings + 1 stage-layouts); 13 coordinator holds: `packages/stage-pages/src/pages/settings/providers/artistry/comfyui.vue`, `packages/stage-pages/src/pages/settings/providers/artistry/index.vue`, `packages/stage-pages/src/pages/settings/providers/artistry/nanobanana.vue`, `packages/stage-pages/src/pages/settings/providers/artistry/pollinations.vue`, `packages/stage-pages/src/pages/settings/providers/artistry/replicate.vue`, `packages/stage-pages/src/pages/settings/providers/motion/flowmdm.vue`, `packages/stage-pages/src/pages/settings/providers/motion/index.vue`, `packages/stage-pages/src/pages/settings/providers/vision/index.vue`, `packages/stage-pages/src/pages/settings/providers/system1/[providerId].vue`, `packages/stage-pages/src/pages/settings/providers/system1/laya-local.vue`, `packages/stage-pages/src/pages/settings/providers/transcription/browser-web-speech-api.vue`, `packages/stage-pages/src/pages/settings/providers/speech/app-local-audio-speech.vue`, `packages/stage-pages/src/pages/settings/providers/cloud/local-fs.vue`; 3 ghosts skipped (developer.vue, v2/settings.vue, v2/settings/index.vue absent on disk)
- `eef695fd` `apps/stage-web/src/pages/settings/characters/index.vue`
- `eef695fd` `apps/stage-web/src/pages/settings/index.vue`
- `eef695fd` `apps/stage-web/src/pages/settings/system/index.vue`
- `eef695fd` `packages/stage-layouts/src/layouts/settings.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/about/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/airi-card/components/CardCreationDialog.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/airi-card/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/data/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/memory/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/models/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/modules/artistry.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/modules/consciousness.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/modules/hearing.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/modules/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/modules/memory-signals.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/modules/messaging-discord.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/modules/speech.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/modules/vision.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/[providerId].vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/amazon-bedrock.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/apple-core-ai.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/azure-ai-foundry.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/blip-local.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/lm-studio.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/moondream-local.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/ollama.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/qwen-portal.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/web-llm.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/chat/web-rwkv.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/cloud/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/cloud/s3.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/free-hub/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/airi-audio-server.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/alibaba-cloud-model-studio.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/aws-polly-tts.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/comet-api-speech.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/deepgram-tts.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/elevenlabs.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/index-tts-vllm.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/kokoro-local.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/microsoft-speech.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/moss-nano-local.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/openai-audio-speech.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/openai-compatible-audio-speech.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/openrouter-audio-speech.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/player2-speech.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/pocket-tts-local.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/virtual-audio-studio.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/volcengine.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/speech/xai-audio-speech.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/transcription/aliyun-nls-transcription.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/transcription/comet-api-transcription.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/transcription/deepgram-transcription.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/transcription/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/transcription/openai-audio-transcription.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/transcription/openai-compatible-audio-transcription.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/transcription/whisper-local.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/providers/transcription/xai-audio-transcription.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/scene/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/stage/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/system/general.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/system/index.vue`
- `eef695fd` `packages/stage-pages/src/pages/settings/system/user-profile.vue`

- `8b21aa55` (purge batch v4, 5 files): `apps/stage-web/src/components/AudioWaveform.vue`, `apps/stage-web/src/pages/devtools/audio-record.vue`, `packages/stage-ui/src/components/gadgets/audio-spectrum.story.vue`, `packages/stage-ui/src/components/scenarios/dialogs/audio-input/hearing-config-dialog.vue`, `packages/stage-ui/src/components/scenarios/dialogs/audio-input/hearing-config.vue`
- `81a0e0c9` (v4 follow-up): strip `packages/stage-ui/src/components/scenarios/dialogs/index.ts:3` (`export * from './audio-input'`), delete `packages/stage-ui/src/components/scenarios/dialogs/audio-input/index.ts` (emptied audio-input barrel + dir)
- `6186f22b` (purge batch v5, 114 files struck from lane Owned lists; 118 deletions + 9 barrel-line strips, 127 paths total; full list: git show --stat 6186f22b): group counts — 53 stories, 24 components, 22 devtools+cluster, 18 playground/orphans, 3 trio, 4 tag-lines (trio and tag-lines are the `589c00fd`/`b352272c` follow-ups below; counts are descriptive groupings across both commits, not a partition of the 114). Full list: `git show --stat 6186f22b`, `git show --stat 589c00fd`, `git show --stat b352272c`
- `589c00fd` (setup trio, 4 paths): delete `packages/stage-ui/stories/components/CharacterCardColorControls.vue`, `packages/stage-ui/stories/components/ColorPickerControl.vue`, `packages/stage-ui/stories/components/ThemeColorsHueControl.vue`; strip `packages/stage-ui/stories/setup.ts` (2 imports + 2 `app.component` registrations)
- `b352272c` (4 tag drops, edits not deletions): drop dangling `<ThemeColorsHueControl />` tags from `provider-advanced-settings.story.vue`, `provider-basic-settings.story.vue`, `provider-settings-container.story.vue`, `provider-settings-layout.story.vue` (files remain in Owned lists)
- `4d48c075` (purge batch v6, 8 files): `packages/stage-pages/src/pages/settings/providers/artistry/comfyui.vue`, `packages/stage-pages/src/pages/settings/providers/artistry/index.vue`, `packages/stage-pages/src/pages/settings/providers/artistry/nanobanana.vue`, `packages/stage-pages/src/pages/settings/providers/artistry/pollinations.vue`, `packages/stage-pages/src/pages/settings/providers/artistry/replicate.vue`, `packages/stage-pages/src/pages/settings/providers/vision/index.vue`, `packages/stage-pages/src/pages/settings/providers/speech/app-local-audio-speech.vue`, `packages/stage-pages/src/pages/settings/providers/transcription/browser-web-speech-api.vue`; 5 holds stay in Owned: `packages/stage-pages/src/pages/settings/providers/motion/flowmdm.vue`, `packages/stage-pages/src/pages/settings/providers/motion/index.vue`, `packages/stage-pages/src/pages/settings/providers/system1/[providerId].vue`, `packages/stage-pages/src/pages/settings/providers/system1/laya-local.vue`, `packages/stage-pages/src/pages/settings/providers/cloud/local-fs.vue`
- `e89fb7ec` (purge batch v7, 34 files struck from lane Owned lists; groups per brief: characters 2, layouts 4, topology 6, airi-card dialogs 6, vault modals 3, settings pages 3 (`settings/index.vue`, `ModelSettingsSkeleton.vue`, `EntityDetailModal.vue`), v2 pair 2, audio-studio 1, provider stories 4, misc 2 (`[...all].vue`, `context-flow-entry-card.vue` — the latter also described as counted in devtools); full list: `git show --stat e89fb7ec`. Discrepancy vs `git show --stat e89fb7ec` (34 files): the brief groups sum to 33 (2+4+6+6+3+3+2+1+4+2); `packages/stage-layouts/src/layouts/home.vue` is in no brief group (layouts 4 + `home.vue` = the 5th layout-ish file), and `context-flow-entry-card.vue` is double-described (misc + devtools). True partition of the 34: characters 2, layouts 5 (incl. `home.vue`), topology 6, airi-card dialogs 6, vault modals 3, settings pages 3, v2 pair 2, audio-studio 1, provider stories 4, misc 1 (`[...all].vue`), devtools 1 (`context-flow-entry-card.vue`) = 34. Not forced.
- `0194a93f` (purge batch v8, 16 files struck from lane Owned lists; 31 paths total in commit incl. barrel strips/deletions; full list: `git show --stat 0194a93f`): groups — stage-ui 8: gadgets/threshold-meter, menu/voice-card, misc/error-container, modules/MessagingDiscord, physics/cursor-floating, dialogs/about-dialog, validation-details dialog, PoppinText.web; ui 8: animations×2, field×2 (FieldWithEndcap, field-key-values), radio, input-file + input-key-value cluster, skeleton. Note: brief described the split as 7 stage-ui + 9 ui; actual deletions split 8 + 8 (`PoppinText.web.vue` is stage-ui widgets), total 16 either way. Barrel surgery: 10 live-barrel strips (gadgets ThresholdMeter, menu VoiceCard, misc ErrorContainer, modules MessagingDiscord, physics CursorFloating, widgets PoppinText, animations AnimatedHeight/TransitionHorizontal, field FieldKeyValues/FieldWithEndcap, input InputFile/InputKeyValue, layouts Skeleton); 3 emptied barrels deleted + parent strips (scenarios/dialogs/about/index.ts + dir, dialogs/index.ts `export *` removed; scenarios/dialogs/validation-details/index.ts + dir, dialogs/index.ts `export *` removed; ui form/radio/index.ts + dir, form/index.ts `export *` removed); cluster atomic (field-key-values.vue + input-key-value.vue deleted together, sole consumer was the pair itself; input-file.vue deleted, BasicInputFile sibling untouched). Gates: stage-ui 6 pre-existing only; ui 0.
- `707eee51` feat(flutter): speech playground screen (synthesize/transcribe feature caller) — 2 files (`speech_playground_screen.dart` new + `navigation_shell.dart` route, Speech destination 6); R-005 flip: `speech.synthesize`/`stt.transcribe` gain a feature caller (were wrapper-only feature=0 at `d7bdadee`). Freeze pins/`756f0878` blob lines above untouched (re-freeze is a separate Phase-0 step).
- `d4f65c24` feat(daemon): wave-6 gap verbs — MIXED-COMMIT attribution explicit: 6 daemon-owned paths (`crates/anima-core/src/settings.rs`, `crates/anima-store/src/lib.rs`, `crates/anima-daemon/src/core.rs`, `crates/anima-daemon/src/gateway.rs`, `crates/anima-channel/src/wire.rs`, generated `packages/server-shared/src/types/generated/anima-channel.ts`) swept in 7 caption-lane paths pre-staged in the shared index (`apps/flutter/lib/features/stage/head_tethered_caption.dart` new, `stage_caption_overlay.dart`, `stage_overlay_state.dart`, `stage_overlays.dart`, `apps/flutter/test/stage_caption_overlay_test.dart`, `apps/flutter/test/stage_parity_test.dart`, `packages/stage-ui/src/components/scenes/RendererStage.vue`); brief said 7 caption Flutter files, `git show` counts 6 + `RendererStage.vue`. Verbs: `gaming.ping`, `display-model.list`, `stickers.list/get/put/delete`, factorio/twitter/backup settings sections, Live2D magic fields; store schema v10 (stickers table).
- `fdc210e3` fix(parity): journal_scoping schema version 10 — 1 file (`crates/anima-store/tests/journal_scoping.rs`, assert 9→10 at :97); fixes the sole scoped failure left by `d4f65c24`. Note: brief cited `fdc210e9`; that SHA does not exist, `git show fdc210e3` is this commit.
- `9de4ccb2` feat(parity): wave-6 TS drops — 2 deletions struck from lane Owned lists (both verified in `git show --name-only --diff-filter=D 9de4ccb2`): `packages/stage-ui/src/components/scenes/HeadTetheredCaption.vue` (speech-purge), `packages/stage-pages/src/pages/settings/modules/beat-sync.vue` (settings-purge).
- `e1353773` feat(flutter): wave-6 factorio/twitter/live2d-magic sections — 2 files (`modules_screen.dart`, `avatar_model_settings_editor.dart`); load-count pin intentionally stale 6 (see `e930dbbb`).
- `e930dbbb` test(flutter): modules load-count pin 6 to 7 (factorio section) — 1 file (`modules_screen_test.dart`, both assertions).
- `d70b6804` feat(flutter): wave-6 models + stickers screens — 7 files (`daemon_client.dart` wrappers `displayModelList`/`stickers*`, `display_models_screen.dart`, `model_explore_screen.dart`, `emotion_calibration_screen.dart`, `sticker_manager_screen.dart` new, `settings_catalog.dart`/`settings_screen.dart` routes).
- `340595a5` feat(parity): purge batch v9 — wave-6 unblocked leaves + v3 picker repoint — 9 paths (+1/−1437): 5 deletions struck from lane Owned lists (each verified in `git show --name-only --diff-filter=D 340595a5`): `packages/stage-ui/src/features/motions/live2d/components/magic-settings.vue` (settings-purge), `packages/stage-pages/src/pages/settings/airi-card/import-hub.vue` (settings-purge), `packages/stage-ui/src/components/scenarios/stickers/sticker-manager.vue` + `sticker-upload-dialog.vue` (atomic pair, misc-purge), `packages/stage-ui/src/components/scenarios/providers/speech-playground.vue` (speech-purge); 2 barrel strips (`providers/index.ts:13`, `stickers/index.ts:1`; both barrels non-empty, kept); `SettingsQuickAccess.vue` card-hub-importer entry stripped whole-object (file kept in Owned); ONE-LINE variance: the `step-consciousness.vue` v2→v3 picker repoint rode this purge commit instead of a separate commit (subject describes it).
- HOLD `packages/stage-ui/src/components/scenarios/dialogs/model-assignment/model-assignment-modal.vue` (misc-purge Owned, stays): live importer `packages/stage-ui/src/components/scenarios/settings/model-settings/index.vue:16,312-324` (imports + instantiates); closureF ends-∅ claim overturned by the v9 probe. Visual-assets cover question moot until that importer dies.
- HOLD `packages/stage-ui/src/components/scenarios/dialogs/onboarding/onboarding-dialog.vue` + `onboarding/v2/**` (misc-purge + speech-purge `step-1-hearing.vue`/`step-6-speech.vue`, stay): last non-tamagotchi consumer repointed in `340595a5` (`step-consciousness.vue:16` now imports v3 `../components/provider-picker-grid.vue`; post-change grep: no non-tam file imports v2 picker grid); tree now tamagotchi-only (reference shell) — terminal wave pending.
- HOLD `packages/stage-ui/src/stores/stickers.ts` + `packages/stage-ui/src/components/scenarios/stickers/sticker-stack.vue` + `sticker-widget.vue` (settings/misc Owned, stay): named gaps placement rendering, bg-removal cutout. HOLD `packages/stage-ui/src/stores/modules/hearing.ts` (speech-purge Owned, stays): named gap live mic/VAD pipeline.
- `f28fcb6d` feat(parity): repoint emotions/explore ends, drop pages — 3 paths (1 delete + 2 repoint edits, verified `git show --name-status f28fcb6d`): delete `packages/stage-pages/src/pages/settings/models/emotions.vue` (settings-purge, struck from Owned); repoints in `ActingSubTabCues.vue` + `ModelCustomizer.vue` (route pushes removed). HOLD `packages/stage-pages/src/pages/settings/models/explore.vue` + `components/DiscoverCarousel.vue` (settings-purge Owned, stay): sole remaining push end was `model-settings/index.vue` at landing, already struck by `3f8ab49a` below; page stays live via `model-selector.vue` consumers (foundry/guided/tabs) per R-041. Note: tam dead-route ref `chat_rehearsal.vue:644` (tamagotchi reference shell, no action).
- `6b3f26cf` feat(parity): repoint X/twitter + gaming onto daemon sections — 15 paths: 7 deletions struck from Owned (verified `git show --name-status --diff-filter=D 6b3f26cf`): `packages/stage-ui/src/stores/modules/twitter.ts` (settings-purge), `packages/stage-ui/src/stores/modules/gaming-factorio.ts` + `gaming-module-factory.ts` (misc-purge), `packages/stage-ui/src/components/modules/X.vue` + `GamingFactorio.vue` (misc-purge), `packages/stage-pages/src/pages/settings/modules/x.vue` + `gaming-factorio.vue` (settings-purge); 2 test deletions `gaming-factorio.test.ts` + `gaming-module-factory.test.ts` were never census targets (mismatch vs Owned: absent, not struck); strips in `modules/index.ts`, `components/modules/index.ts`, `modules/index.test.ts`; `use-data-maintenance.ts` + test resets (live file, resets only); `use-modules-list.ts` strip approved (dead file, zero consumers). Residue flagged at landing: `GamingModuleSettings.vue` (deleted by `695b3d0b` below); catalog lines reported to follow-up lane.
- `695b3d0b` chore(parity): sweep dead catalog entries — 3 paths (508 deletions): `settings-catalog.ts` 29 dead entries stripped + `settings-topology/fixtures.ts` 3 fixtures stripped (edits, files stay); delete `packages/stage-ui/src/components/modules/GamingModuleSettings.vue` (settings-purge, struck from Owned; orphan, zero importers, R-002 probed). HOLD catalog entry for `models/explore.vue` (page live on disk).
- `c435107e` feat(parity): repoint speech store ends — 2 paths (`apps/stage-web/src/App.vue`, `apps/stage-web/src/main.ts`; debug bridge dropped, −5 lines): HOLD `packages/stage-ui/src/stores/modules/speech.ts` (speech-purge Owned, stays): 3 named gaps block deletion — no TS synthesis caller onto `speech.synthesize`, voice-listing, playback semantics (live chat TTS host `ControlStripHost` + UST/settings-sync ends have no TS-side daemon replacement wired). Store not half-repointed.
- `9e7c7f17` test(parity): topology pins after catalog sweep — 1 path (`settings-topology/topology.test.ts` only): count pins 27/26/24 → 24/23/21 (verified against actuals), `mod-consciousness` absence asserted post-sweep, hub order = models/modules/providers/system/docs. Gates: topology test 32/32 green.
- `3f8ab49a` feat(parity): purge batch v10 — model-settings domino — 6 paths (1430 deletions): 4 deletions struck from Owned (verified `git show --name-status --diff-filter=D 3f8ab49a`): `packages/stage-ui/src/components/scenarios/settings/model-settings/index.vue` (settings-purge), `packages/stage-ui/src/components/scenarios/dialogs/model-assignment/model-assignment-modal.vue` (misc-purge; supersedes the v9 HOLD above — its sole live importer `model-settings/index.vue:16,312-324` died in this same commit, domino order), `packages/stage-pages/src/pages/settings/components/SettingsQuickAccess.vue` (settings-purge); barrel `model-assignment/index.ts` deleted (never a census target: absent from Owned, mismatch noted, not struck); strips in `dialogs/index.ts` + `model-settings/index.ts` (barrel kept alive by `ModelCustomizer.vue` sibling).
- HOLD `packages/stage-ui/src/components/scenarios/dialogs/model-selector/model-selector.vue` (misc-purge Owned, stays): live consumers via foundry/guided/tabs (R-041 defer); deletion pending those ends. HOLD `packages/stage-ui/src/components/scenarios/dialogs/onboarding/onboarding-dialog.vue` + `onboarding/v2/**` (misc/speech Owned, stay, unchanged from v9): tree now tamagotchi-only reference shell — terminal wave pending. HOLD `packages/stage-ui/src/stores/stickers.ts` + `sticker-stack.vue` + `sticker-widget.vue` and `packages/stage-ui/src/stores/modules/hearing.ts` (unchanged BLOCKEDs): named gaps placement rendering, bg-removal cutout, live mic/VAD pipeline.
- `5de92353` chore(parity): wave-7 phase-0 freeze + remap — blob `a9d4a8d0756becaf79831a496faa6a11a5b6d3351ffd39339a2e995ff952e6ca` (`a9d4a8d0…`, sidecar verified); census 484 = 162 TS + 322 Vue, delta -19 vs Wave-6 503; verdicts READY 45 / REPOINT 35 / BLOCKED 399 / tam 5 / ghost 6 (490 Owned rows). Header pins/blob lines updated by that commit, verified here, not duplicated.
- `352e4896` feat(parity): purge batch v11 — quartet, topology cascade, configurator, whisper move — 18 paths: 13 deletions struck from Owned (verified `git diff --diff-filter=D --name-only 352e4896^ 352e4896` = 14 paths: the 13 Owned below + `packages/stage-ui/src/stores/configurator.test.ts` test co-delete, never in Owned — mismatch reported, not struck): model-settings quartet 4 (`packages/stage-ui/src/components/scenarios/settings/model-settings/live2d.vue`, `mmd.vue`, `spine.vue`, `vrm.vue`, settings-purge), topology cascade 8 (`packages/stage-pages/src/composables/settings-topology/components/KineticOrbitalMechanism.vue`, `QuantizedOdometerMechanism.vue`, `SettingsDynamicClusterList.vue`, `SettingsHeaderCombined.vue`, `SettingsHeaderOrbital.vue`, `SettingsHeaderTrack.vue`, `SettingsRecallOverlay.vue`, `TopologySvgScene.vue`, settings-purge), `packages/stage-ui/src/stores/configurator.ts` (misc-purge).
- `352e4896` whisper move (same commit): `onboarding/v2/whisper-loader.ts` -> `onboarding/v3/whisper-loader.ts` (R100) + 3 import repoints — `v2/steps/step-1-hearing.vue` (`../../v3/whisper-loader`, the v2 step-1-hearing consequence repoint), `v3/quick-start.vue` (`./whisper-loader`), `v3/steps/step-hearing.vue` (`../whisper-loader`, type + value). `step-1-hearing.vue` stays in Owned (speech-purge) and now imports from v3 — fine, not struck.
- Post-v11 state: `onboarding-dialog.vue` + `onboarding/v2/**` now tam-only (17 tracked files under `v2/` after the whisper-loader move out; 18 incl. `onboarding-dialog.vue`) — terminal wave pending. `markdown-stress.ts` stays BLOCKED in Owned (misc-purge) under standing R-017 — no DROP ruling, coordinator decision recorded here (supersedes its wave-7 READY listing above).
- `389cb906` feat(parity): purge batch v12 — orphaned airi-card/devtools leaves — 5 deletions struck from lane Owned lists, no strips (verified `git show --name-status --diff-filter=D 389cb906` = exactly these 5; no mismatch vs Owned): `packages/stage-pages/src/pages/settings/airi-card/components/DeleteCardDialog.vue` + `FieldAiGeneratorModal.vue` + `TabLoadingPlaceholder.vue` (settings-purge), `packages/stage-pages/src/pages/devtools/context-flow/components/context-flow-preview.vue` + `context-flow-spark-notify.vue` (misc-purge). Correction: the brief said 6 deletions but enumerated only these 5 — no 6th deletion exists in `389cb906` (5 files, 983 deletions). Pins/blob lines above untouched.
- Coordinator adjudication holds from the 32-walk (all stay in Owned): `packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/art-preview-modal.vue` + `comfyui-workflow-modal.vue` + `packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-screen.vue` BLOCKED (capability review queued, no DROP ruling); `packages/stage-layouts/src/layouts/plain.vue` HELD (conflicting tamagotchi evidence — closureD tam-scope vs closureI ready); `packages/stage-layouts/src/components/Widgets/IndicatorMicVolume.vue` + `packages/stage-ui/src/components/scenarios/widgets/MicroAppCatalog.vue` BLOCKED (prior standing).
- `f755d1c4` docs(parity): escrow R-042/R-043 + plain correction — 2 files (`docs/autonomous-parity/wave5-evidence/rulings.jsonl` +2 rulings until `rulings_head` R-043, `docs/autonomous-parity/parity-loop-log.md` +1): R-042 DROP `packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/art-preview-modal.vue` + `comfyui-workflow-modal.vue` (headless/ComfyUI generation deprecated parity, no daemon verb, consistent with v6 artistry drops); R-043 DROP `packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-screen.vue` FILE ONLY (no `ONBOARDING_V3_STEPS` entry; 6 screenWatcher draft fields + `setSensory`/`setScreen` setters RETAINED, live in sensory/proactive surfaces); Q1 correction `packages/stage-layouts/src/layouts/plain.vue` stays BLOCKED live-consumers (7 tamagotchi YAML route blocks resolve via `layoutsDirs` basename; closureI definePageMeta-only search missed them). Header pin/`rulings_head` line above untouched (R-041 pin predates R-042/R-043).
- `55454ee8` feat(parity): purge batch v13 — deprecated art modals + unwired step — 3 deletions struck from lane Owned lists (verified `git show --name-status --diff-filter=D 55454ee8` = exactly these 3, all misc-purge Owned, no mismatch): `packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/art-preview-modal.vue` + `comfyui-workflow-modal.vue` (R-042) + `packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-screen.vue` (R-043, file only; draft fields/setters retained on disk). Supersedes the v3-art-modal/step-screen BLOCKED hold above (the `plain.vue` HELD + `IndicatorMicVolume.vue`/`MicroAppCatalog.vue` BLOCKED holds on that line stand). Gates: stage-ui typecheck 6 pre-existing only. Pins/blob lines above untouched.
- `f5435edd` feat(parity): daemon STT one-shot leg — 2 paths (`packages/stage-ui/src/stores/providers/whisper-local/index.ts` + `index.test.ts` new): whisper-local provider gains a daemon-first leg onto existing `stt.transcribe` (whole-buffer WAV/PCM16 one-shot), local Whisper worker retained as fallback. No new verb (by design). File stays in providers-purge Owned. Gates: scoped vitest 27 green; stage-ui typecheck 6 pre-existing only.
- `bbeedc39` feat(parity): daemon transport in speech host path — 1 path (`packages/stage-ui/src/components/scenes/ControlStripHost.vue` only, +32/−5): live chat TTS host routes synthesis through the daemon-speech helper landed in `60e61d4d` (helper-integration verified post-landing; host edited against the specified contract while helper was in flight, re-verified once stable). No new verb. Gates: host + helper tests pass; stage-ui typecheck 6 pre-existing only.
- `60e61d4d` feat(parity): daemon speech transport seam — 5 paths (`packages/stage-ui/src/composables/daemon-rpc.ts` timeout/signal, `daemon-speech.ts` new + `daemon-speech.test.ts` new, `packages/stage-ui/src/stores/modules/speech.ts` `speech()` daemon branch + `speech-daemon.test.ts` new). Speech seam now END-TO-END: transport (`60e61d4d`) + host (`bbeedc39`) + STT one-shot (`f5435edd`) all landed, 0 new verbs — by design (existing `speech.synthesize`/`stt.transcribe`). Reclassification (supersedes the partial-coverage framing of `speech.ts` in the Wave-7 remap totals + `c435107e` hold above): `speech.ts` + ~33 BLOCKED-B files move from "partial coverage" to EVALUABLE — NOT deletable yet, per-file verify-by-read still required before any strike; remote/OpenAI-compatible family ~15 deletion-eligible pending those walks; local-WASM ~12 stay BLOCKED by design; `speech.ts` retained as thin client. Gates: 13 new tests, scoped suites 59/59 green; stage-ui typecheck 6 pre-existing only. Pins/blob lines above untouched.
- `3493a825` feat(parity): provider repoint slice — elevenlabs native extra/SSML forwarding in `daemon-speech.ts` scoped block + header refresh (LANDED); MiniMax daemon-first with SSE fallback, no tradeoff lost (LANDED); item 1 HELD — snapshot load-bearing at landing. Coordinator ruling: item 1 CLOSED — bundled elevenlabs snapshot stays as permanent offline baseline (daemon `providers.models` has no elevenlabs leg and remote discovery is the wrong source for an offline fallback; revisit only if daemon gains a static catalog verb). closureJ verdicts summary: 14 remote-family walked → 0 READY / 3 repointed-or-held (list-models HELD-closed, native LANDED, minimax LANDED) / 11 BLOCKED with named gaps (mixed registries, aliyun token/secret + streaming, remote STT no verb, voice-listing ∅, converters feed live sync registry, web-speech by design, WASM local by design, whisper-local stays thin client). No Owned strikes (no deletions). Pins/blob lines above untouched.
- `021f4c0b` feat(parity): providers registry picker — 4 paths (`providers_engine.dart` + `providers_screen.dart` + 2 tests, verified `git show --stat 021f4c0b`): `providersRegistry()` wrapper (`ProviderRegistry`/`ProviderRegistryEntry`/`ProviderCredentialField`, V-08, untyped `Value` merged array, absent fields stay null/empty) + on-demand Browse definitions picker replacing the hardcoded 5-kind dropdown (no boot fetch; chat rows only — speech/transcription rows correctly excluded; a pick prefills id/baseUrl and sets the save kind, credential fields surface as a hint). Tests: registry picker on-demand fetch, chat-only filtering, form prefill, sanitized error + recovery; kind-selection tests drive the picker. Gates (per landing): 27 green, analyze 0 errors. No Owned strikes (Flutter feature files, not purge census targets). Post-commit inspection: `git status`/`git diff` on `providers_engine.dart` empty at ledger time — no accidental edit, format drift, or other-agent touch outstanding; nothing to restore (worker clean-tree claim holds), `git diff --stat`/`git diff` hunks: empty.
- HOLD purge batch v14 (NO commit landed): R-036 verified in escrow; 17/18 files probe-clean; ROOT LIVES via named barrel chain `apps/stage-tamagotchi/src/renderer/pages/onboarding.vue:3,34` (`import { OnboardingV2 } from '@proj-anima/stage-ui/components'`, `<OnboardingV2 @close="handleCloseV2" />`) → whole tree deferred to terminal tamagotchi wave R-031. Re-dispatch correction: `onboarding/index.ts` strip is lines 1+3 only (`export OnboardingDialog` + `export * from './v2'`); barrel file itself stays (lines 2+4: types + v3 exports remain). Coordinator decision: NO tam-shell edits in purge lanes; v14 re-rides the terminal tamagotchi wave (R-031) — no file struck from Owned, no strip applied here.
- `b5dde2f0` feat(parity): hearing recording leg daemon-first — 2 paths (verified `git show --name-status b5dde2f0c3`): `packages/stage-ui/src/stores/modules/hearing-speech-input-pipeline.ts` modified + `hearing-pipeline-daemon.test.ts` new. Whisper-local gated, live path untouched. Gates (per landing): 3 new + 4/6 neighbor green. NOT-MINE pre-existing (flagged for later): `modules/index.test.ts` 1 failure + barrel `buildPersonaPrompt`/`joinPersonaPrompt` leak. File stays in speech-purge Owned (`hearing-speech-input-pipeline.ts`); no strike.
- `a6da2920` feat(parity): text-journal tool daemon-direct — 2 paths (verified `git show --name-status a6da29204c`): `packages/stage-ui/src/stores/modules/tools/text-journal.ts` + `text-journal.test.ts`. Dispatch shape unchanged. Gates (per landing): 17/17 green.
- `66097115` fix(parity): repoint text-journal chat test mocks — 1 path (verified `git show --name-status 66097115b6`): `packages/stage-ui/src/stores/chat/text-journal-tool.test.ts`. Neighbor mock repoint for the daemon-direct tool. Gates (per landing): 34/34 both suites.
- B3 probe outcome (corrected identity): `memory-text-journal` needs-more (persist/vector/moment-generation gaps); `memory-short-term` needs-more (STMM scoping + `searchBlocks`/`summarizeBucket`); text-journal repointable-now DONE (`a6da2920` + `66097115` above). Queue pending (NOT minted): STMM scoping ruling with sessions migration (R-046 bundle) — recorded pending only, no escrow ruling minted here.
- `235414af` feat(parity): sticker metadata wire ext — 3 paths (verified `git show --stat 235414af`): `crates/anima-channel/src/wire.rs` (`StickerInfo` + `StickerPutRequest` each gain optional `label`/`character_id`/`mime_type`, `serde(default, skip_serializing_if = "Option::is_none")`, + serde test `sticker_metadata_is_optional_and_omitted_when_none`), `crates/anima-daemon/src/core.rs` (`stickers.put` echoes the new fields in `StickerInfo`; `stickers.list` still returns `None` for all three — wire-only, no persistence), generated `packages/server-shared/src/types/generated/anima-channel.ts` regen in-commit. Gates (per landing): cargo check clean (2 pre-existing warnings), export-check ok, channel tests pass.
- `c6d54cfaa1` feat(parity): sticker stage overlay — 4 paths (verified `git show --stat c6d54cfaa1`, +875/−0): `apps/flutter/lib/features/stickers/sticker_placement.dart` (ephemeral `StickerPlacement` model), `sticker_overlay.dart` (`Positioned` overlay stack; spawn via daemon `stickers.list`/`get`, drag, 2s expiry sweep mirroring TS `stickers.ts:571`), `stage_screen.dart` hookup, `apps/flutter/test/sticker_overlay_test.dart` (8 widget/unit tests). Gates (per landing): 8 new + 70 adjacent green, analyze 0 errors.
- `e10b4824` feat(parity): stickers store daemon-backed — 2 paths (verified `git show --stat e10b4824`): `packages/stage-ui/src/stores/stickers.ts` (local IndexedDB/localStorage writes stay authoritative; daemon `stickers.put`/`delete` best-effort mirror when `hasDaemon()` — add/update incl. replaced bytes + label-only edits via stored blob (no blob → local-only), rename puts under new id + deletes old daemon row; `getStickerUrl` falls through builtin → objectUrlCache → card dataUrl → localforage → daemon `stickers.get`, caching object URL without writing bytes back to IndexedDB; placements/ephemeral-expiry untouched) + `stickers.test.ts` (daemon-rpc in-memory seam + 8 daemon-mirror cases). Gates (per landing): `stickers.test.ts` 22 passed, `context-providers.test.ts` 13 passed (untouched provider), stage-ui typecheck 6 pre-existing only (none in touched files).
- `e10b4824` HELDs (not faked, supersede the prior B2-open line): list-metadata ends HELD — daemon `stickers.list` still returns `None` for `label`/`character_id`/`mime_type` (`core.rs` `stickers_list`; `put` echoes but does not persist), so local `libraryMetadata` remains source for labels + `currentLibrary` character filtering; context provider (`stores/chat/context-providers/stickers.ts`) HELD — `createStickersContext` is sync and reads `currentLibrary` labels, `stickers.list` rows carry only `name` (label=None) with no `characterId` to filter by, so a daemon grounding swap needs an async caller change plus the store lane — left untouched. Mount report: `sticker-stack.vue` still mounted at `RendererStage.vue:565` (`<StickerStack />`) via `scenarios/stickers/index.ts` barrel; `sticker-widget.vue` mounted only inside `sticker-stack.vue:14` — neither unmounted-dead in Vue, so the Flutter overlay does not retire them yet. `airi-card` import unpack (`stores/modules/airi-card.ts:611-627`, read-only) already routes through `stickersStore.addSticker(blob, label, newCardId, stickerMeta.id)` — inherits the daemon mirror with no `airi-card` edit needed.
- Wire-only boundary accepted this wave: metadata fields exist on the wire + echo on `put`, but are not persisted or listed back — no fake authority claimed on either client. QUEUED daemon store lane (stickers table migration + `label`/`character_id`/`mime_type` columns + `put` signature persisting those fields instead of echo-only) to unblock list-metadata + context provider; until it lands, HOLDs stand (`packages/stage-ui/src/stores/stickers.ts` + `sticker-stack.vue` + `sticker-widget.vue` stay in Owned — placement rendering now has a Flutter leg, bg-removal cutout gap unchanged, no strike). Placement verbs explicitly NOT added (ephemeral client state, R-017 precedent — placements live client-side only).
- `0e527232` feat(parity): display catalog descriptor ext — 2 paths (verified `git show --stat 0e527232`): `crates/anima-channel/src/wire.rs` (`CatalogDescriptor` gains 9 additive optional metadata fields with `serde(default, skip_serializing_if = "Option::is_none")` — `previewImage`, `tags`, `groups`, `nsfw`, `externalCatalogId`, `expressionCapabilities`/`motionCapabilities`/`outfits` (verbatim `Vec<Value>`, specta `Unknown`), `vfxMappings` (verbatim `Value`); old payloads omit the new keys, legacy payloads deserialize with all-`None` (serde test `catalog_descriptor_metadata_is_optional_and_omitted_when_none` pins bare/legacy/full round-trip); `Eq` dropped from `CatalogDescriptor`/`DisplayModelListReply` because the `Value` payloads are not `Eq` — compile-forced, matching sibling `Value`-bearing structs), generated `packages/server-shared/src/types/generated/anima-channel.ts` regen in-commit. Daemon `resolve`/`list` already pass through `StageModelSettings.catalog`, so no daemon logic change. Gates (per landing): cargo check clean (2 pre-existing warnings), export-check ok, channel tests pass incl. the new serde test; the 2 daemon `display_model` tests (`gateway_contract_tests.rs` stage-model/resolve + `display_model_execution_tests.rs` golden execution) guard the passthrough and ran as gates for this arc. NOTE all-9-unsourced: daemon `resolve`/`list` pass the catalog through verbatim — nothing sources/populates the 9 new fields daemon-side yet; they flow only when the TS mirror (next entry) writes them.
- `44cdae82` feat(parity): display catalog daemon mirror — 2 paths (verified `git show --stat 44cdae82`, +683/0): `packages/stage-ui/src/stores/display-models.ts` (+313: daemon-first mirror, R-019 binaries stay client-side) + `packages/stage-ui/src/stores/display-models.daemon.test.ts` (+370 new). READ daemon-first via `display-model.list`/`display-model.resolve`: merge by id, present daemon fields win incl. `false`/`[]` (`nsfw:false`, empty arrays pass the `!== undefined && !== null` presence test), `None`/omitted never clobbers richer local rows, local binary leg (`File`/`url`/`type`) preserved (a local `file` row keeps its `File`; a `url` row keeps daemon url when present else local), daemon-only rows appended (`daemonRowToDisplayModel`, no binary leg). WRITE side: every metadata persist (add, caps extraction, rename/meta/tags/caps update, preview regen) calls `mirrorCatalogToDaemon` after the local write, mirroring the full descriptor (core + 9 optional fields, `JSON.parse(JSON.stringify(...))` clone) via gated `settings.set {section:'stage-model', settings:{catalog}}` — PATCH semantics keep `modelId`; catalog-only patch, presets (`preset-*`) excluded, seeded from the daemon catalog (`fetchDaemonCatalog` first) so daemon-only rows survive; failure local-only (caught + logged, never fails the local write — stickers `e10b4824` precedent; daemon-down/unsigned/stage-web → local-only). Exports `refreshDaemonCatalog` + `mirrorCatalogToDaemon` for the stage-model bridge refresh. Gates (per landing): `display-models.daemon.test.ts` 8/8 green, `settings/stage-model.test.ts` 5/5 green, stage-ui typecheck 6 pre-existing only (none in touched files). ASI gotcha noted for future lanes: one added call site kept a stray semicolon (`await mirrorCatalogToDaemon(displayModels.value);` in the caps-extraction path after the `}`-closed block) against the file's no-semicolon style — harmless (ASI), do not copy.
- KNOWN WART (B1 display arc, `44cdae82`): deletes are NOT mirrored to the daemon — `removeDisplayModel` removes localforage + local row and marks `local:sync-metadata/deleted-models/<id>` for sync propagation, but never calls `mirrorCatalogToDaemon`; worse, `mirrorCatalogToDaemon` seeds from the daemon catalog (`fetchDaemonCatalog` by-id map) so a locally-deleted model can resurrect on the next daemon-first read/refresh (daemon-only row re-appended). FUTURE LANE must propagate deletes or tombstones (mirror after delete, or seed-exclusion tombstone set honoured on read) BEFORE any consumer treats the daemon catalog as authoritative. Until then `display-models.ts` stays in Owned (display-model-purge, no strike — binary half retained per R-019; metadata mirror landed, binary leg + consumers not yet repointed). No verdict flips claimed for the display arc.
- `5071a5a6` docs(parity): escrow R-047..R-049 — 1 file (`docs/autonomous-parity/wave5-evidence/rulings.jsonl`, +3 rulings): R-047 (verb-scope, `stmm.list/upsert/rebuild` + summaries store `crates/anima-store/src/lib.rs:128-135`) — add nullable `character_id`/`universe_id` to summaries (store migration v11, journal-v8 pattern); `stmm.*` accept optional scope (null = legacy/global, readable by all); rebuild buckets per character+universe from session metadata; keep TS merge-by-id heal until scoped rows round-trip in tests; until implemented `memory-short-term.ts` stays BLOCKED and its local cache must not be deleted. R-048 (context-providers, `stores/chat/context-providers/{expressions,scenes,datetime,eternal-record}.ts`) — expressions provider DROPPED (live renderer state, impossible daemon-side, no Flutter parity; R-017 ephemeral precedent); scenes provider stays TS until a `chat.send` client-hint field exists (persona precedent `gateway.rs:1594`), then hint-or-DROP; datetime + eternal-record migrate daemon-side (S4). R-049 (defer, `stores/modules/live-session.ts` + `gemini-live-seams.ts`, V-28 `live_session.*`) — DEFER live-session port-or-build (open product call; Gemini Bidi relay XL net-new); both stay BLOCKED, no code; shell-death moots the Discord IPC leg either way.
- `bb6f6371` feat(parity): sessions.create verb — 5 paths (verified `git show --stat bb6f6371`, +223/0): `crates/anima-channel/src/wire.rs` +40 (typed `SessionCreateRequest`/`SessionCreateReply` DTOs), `crates/anima-daemon/src/core.rs` +34 (`session_create`), `crates/anima-daemon/src/gateway.rs` +58 (gated `sessions.create` handler: optional title/character/universe/metadata stamped into the new session's metadata object — stamps win over caller-supplied keys, title/ids trimmed, blank title falls back to `New chat`, universe bound ≤128 chars same as `set_session_universe`, non-object metadata rejected), `gateway_contract_tests.rs` +57, generated `anima-channel.ts` +34 regen in-commit. Ruling carried by the arc: `sessions.import` is NOT-covering for metadata-stamped creation (import is id-preserving body transport, not create — create/fork mint daemon ids with no id override; bodies cross only via import). Gates (per landing): 28 `sessions_*` + 25 channel tests.
- `e980edb4` feat(parity): session store daemon mirror — 4 paths (verified `git show --stat e980edb4`, +1188/−1): `packages/stage-ui/src/composables/daemon-sessions.ts` new (+331, wraps `sessions.create/list/export/import/delete/fork/activate/universe.set/auto_title` via `daemonRequest`/`hasDaemon` with the daemon-speech gating shape — unavailable throws, abort discards, reply normalized, transport + `hasDaemon` injectable for tests) + `daemon-sessions.test.ts` (+201, 17 tests); `packages/stage-ui/src/stores/chat/session-store.ts` (+272, best-effort mirror: local IndexedDB stays authoritative, daemon-down/unsigned = local-only, failures caught+logged, never fail local — create after local write with title/characterId/universeId + `localSessionId` stamp; body import after `persistSession` and per imported session; fork via import(source)→fork(atIndex)→import(local fork body); delete after local delete; `universe.set` after `migrateSessionUniverse` meta write; activate hint (import-then-activate) from `setActiveSession`/`createSession` — daemon global active is a hint only, per-character index stays TS-owned) + `session-store.daemon.test.ts` (+385, 10 tests). ID RULE (load-bearing): `sessions.create`/`fork` mint daemon ids with no id override, so those daemon rows are bookkeeping only (`localSessionId` stamp); bodies cross only via `sessions.import`, which preserves ids (daemon JSONL is lossy: text content only, inline images already stripped locally). LIST MERGE on ensure/loadIndex: `sessions.list` (limit 200) merged by id with local meta winning; daemon-only rows adopted into their metadata character bucket (index-only, lazy body); `refreshDaemonSessions` + `autoTitleSession` (import-then-`auto_title`, applies daemon title locally) exported. Gates (per landing): 27/27 new green (17 daemon-sessions + 10 session-store.daemon) + 114 consumer tests green across 7 files (incl. generation-invalidation/lifecycle-contracts/sandbox/use-data-maintenance/session-message-merge); stage-ui typecheck 6 pre-existing only (none in touched files).
- S1 sessions arc (above 3 commits, `7514770f`..`e980edb4`): S1 makes S2/S3/echo-window possible (sessions spine + local-authoritative mirror landed; R-046 echo-window unblocked in principle, still needs its own slice). 0 deletions (honest per precedent — no file struck from Owned, no verdict flips claimed). Next slices: S2 (chat send daemon-direct) then S3/S4 per design. `packages/stage-ui/src/stores/chat/session-store.ts` stays in Owned (sessions-purge, no strike — local-authoritative mirror, consumers not yet repointed).
- `3dc31ee0` feat(parity): chat send daemon-direct — 4 paths (verified `git show --stat 3dc31ee0`, +1101/−2): `packages/stage-ui/src/composables/daemon-chat.ts` new (+409, per-turn socket seam: auth → `event.subscribe` `token.delta` → `chat.send`; pre-ack deltas buffered by messageId, done resolves on terminal delta `complete`/`cancelled`/`error`, `cancel()` fires `chat.cancel` and never throws; absent-daemon/unsigned/abort throw before any socket) + `daemon-chat.test.ts` new (+271); `packages/stage-ui/src/stores/chat.ts` `performSend` routes eligible turns (`hasDaemon`, no tools/VLM/cognition/`triggerOnly`, image attachments ≤4) through the seam with card persona as declared sections via `buildPersonaPrompt` (no `system`/`a2ui` keys); `token.delta` feeds the existing parser/hooks/persist pipeline identically to local text-delta; pre-ack failure falls back to local send (no double-send), post-ack failure is a normal turn error; `stopCurrentGeneration` + HMR dispose fire `chat.cancel` for daemon turns; store API unchanged for 24 consumers; nothing deleted (stream-store/session-message-merge/composer-draft-bridge/constants/intrusion-staging untouched) + `chat-daemon.test.ts` new (+320). Gates (per landing): 9+4 new, 97/97 across 11 chat suites, stage-ui typecheck 6 pre-existing only (full workspace — the advisory's cross-caller concern is covered by construction). ORDERING NOTE: subscribe+send both fire in `onopen`; correctness is gateway frame-order dependent; two-line fix documented in `daemon-chat.ts` if strict ordering is ever required. Next: S3 (STMM scoping lane, R-047) then S4 (context cutover, 8 deletions); `chat.ts` stays in Owned (no strike).
- `bfa4e4c2` feat(parity): STMM scoping + echo wiring — 11 paths (verified `git show --stat bfa4e4c2`, +593/−85; incl. 3 compile-forced): store migration v11 nullable scope cols on summaries, scoped list/upsert/rebuild/today/yesterday, echo wired into recent-topics. Gates (per landing): store 41+4 / channel 198 / core 295 / ownership 15 / bin 253 serial green. Ledger note: parallel `chat_send` flake (pre-existing race) + `settings_registry` stale-keys failure (pre-existing), both untouched by this slice.
- `3bdfab41af` feat(parity): STMM scoped pass-through — 4 paths (verified `git show --stat 3bdfab41af`, +233/−37): scope threading both spellings (`characterId`/`character_id` in, snake_case out), `'global'` sentinel omitted → NULL scope, per-block stamping on upsert, row-scope normalization (`DaemonSummary` carries row scope, `toShortTermMemoryBlock` adopts it, overrides still win), cache + merge-by-id heal retained per R-047, `searchBlocks`/`summarizeBucket` untouched. Gates (per landing): 38/38 tests; typecheck 6-pre-existing only.
- S3 STMM scoping arc (above 2 commits): R-047 implemented END-TO-END (store→daemon→TS); local STMM cache deletion still gated on scoped round-trip parity tests in production use (cache + heal retained); `memory-short-term.ts` stays in Owned (no strike). Next: S4 (context cutover — datetime + eternal daemon-side, expressions DROP execution, scenes hint-pending, 8 deletions).
- `b37bbe6e` feat(parity): daemon datetime + eternal blocks — 1 path (verified `git show --stat b37bbe6e`, +197/−47: `crates/anima-core/src/chat.rs` only; no deletions, no gateway plumbing): `build_system_prompt` gains an unconditional datetime block (TS `createDatetimeContext` mirror, ISO + UTC locale halves) after A2UI, before grounding; eternal-record block from the active card `AiriEternalRecord` via the grounding LifetimeMemory formatter, inside grounding after STMM. Ordering persona → A2UI → datetime → grounding pinned (persona → A2UI → grounding preserved); behavior change: ordinary turns now always carry a system prompt (TS parity). Gates (per landing): 298 core tests, pinned gateway tests green; eternal present/empty + datetime formatting tests, 4 shape tests updated (None → datetime-only). No Owned strike (daemon-side only).
- `90b65298` feat(parity): drop expressions context provider (R-048) — 4 paths (verified `git show --stat 90b65298`, +1/−104): delete `packages/stage-ui/src/stores/chat/context-providers/expressions.ts` (sole-end removal + barrel line + test block/mocks co-delete R-001/R-032), remove the `chat.ts` expressions call site + import. 1 Owned strike (sessions-purge, struck above): `packages/stage-ui/src/stores/chat/context-providers/expressions.ts` — verified `git diff --diff-filter=D --name-only 90b65298^ 90b65298` = exactly this 1 path, no mismatch. datetime/eternal-record/scenes/context-store/grounding-assembler HELD in that commit with live ends (chat.ts:591/616 still calling TS providers pre-branch, scenes on the missing `chat.send` hint field, index barrel on survivors, context-store on 7 prod consumers, grounding-assembler on the local fallback chat.ts:772-877 + preflight). stickers wiring untouched. Gates (per landing): stage-ui typecheck 6 pre-existing only (runtime/models Ref x3, models.test implicit-any x3 — untouched); context-providers + grounding-assembler + chat-daemon + daemon-chat suites 40/40.
- `46042852` feat(parity): gate provider calls, drop datetime+eternal — 6 paths (verified `git show --stat 46042852`, +120/−81): chat.ts gates datetime/eternal ingest to non-daemon turns only — full `daemonTurnEligibleNow` predicate evaluated pre-VLM (hasDaemon alone would skip local fallback turns for tools/VLM/cognition/triggerOnly); builders inlined; pre-ack-failure re-ingest exactly-once; daemon payload carries only text/persona/attachments so the blocks cannot double-include (the b37bbe6e daemon-side halves). scenes/stickers untouched. 2 Owned strikes (sessions-purge, struck above): `packages/stage-ui/src/stores/chat/context-providers/datetime.ts` + `eternal-record.ts` — verified `git diff --diff-filter=D --name-only 46042852^ 46042852` = exactly these 2 paths, no mismatch. Co-deletes (never census targets, absent from Owned, not struck): context-providers.test.ts −9 lines (blocks only) + chat-daemon.test.ts +6. Gates (per landing): 39/39 suites; prompt-hierarchy 4/5 with the pre-existing expressions failure noted as expected fallout of the R-048 DROP, out of scope.
- S4 arc (above 3 commits b37bbe6e/90b65298/46042852): 3 Owned strikes (expressions, datetime, eternal-record — git diff --diff-filter=D across the two deletion commits = exactly these 3 paths, no mismatch: 90b65298 → expressions.ts; 46042852 → datetime.ts + eternal-record.ts; b37bbe6e deletes nothing). HOLDs stay in Owned (sessions-purge): `packages/stage-ui/src/stores/chat/context-providers/scenes.ts` BLOCKED — named end createScenesContext still called from chat.ts in the local-fallback path, no chat.send hint field exists to carry it daemon-side (R-048 hint-pending); `packages/stage-ui/src/stores/chat/context-store.ts` BLOCKED — named ends useChatContextStore in chat.ts, nap-chat.ts, proactivity.ts, mods/api/context-bridge.ts, modules/live-session.ts, chat/maintenance.ts (+ dynamic import in memory-text-journal.ts); `packages/stage-ui/src/stores/chat/grounding-assembler.ts` BLOCKED — named end: local-fallback assembly in chat.ts (grounding imports exercised on every non-daemon turn) + preflight. `packages/stage-ui/src/stores/chat/context-providers/index.ts` stays in Owned (survivors scenes/stickers remain — barrel not emptied). chat.ts stays in Owned (sessions-purge — sole-end carrier for the gated providers + local fallback). Next: S5 (echo custody) then S6-ruling.
- `18472638` feat(parity): echo chips daemon mirror — 3 paths (verified `git show --stat 18472638`): `packages/stage-ui/src/composables/daemon-memory.ts` (echo helpers `listDaemonEchoChips`/`upsertDaemonEchoChip(s)`/`deleteDaemonEchoChip` + `toEchoChip`, `echo.*` verbs, opaque `chip_json`), `packages/stage-ui/src/stores/echo-chips.ts` (best-effort mirror after IndexedDB persist — upsert changed, delete removed; load-heal merges daemon rows by id with local wins; daemon-down keeps local-only; generation window source unchanged (`chatSessionsRepo`)), `packages/stage-ui/src/stores/echo-chips.test.ts` (+3 mirror cases). Gates (per landing): 41/41 tests; typecheck 6-pre-existing only; pre-existing full-suite reds `modules/index.test.ts` + `amazon-bedrock` timeout are NOT-MINE (untouched by this slice).
- `3617c5ff` feat(parity): echo wrappers + chip surface — 4 paths (verified `git show --stat 3617c5ff`): `apps/flutter/lib/daemon_client/daemon_client.dart` (`EchoChipInfo` + `echoUpsert`/`echoList`/`echoDelete` wrappers matching gateway `echo.*` wire shapes `id`/`character_id`/`chip_json`, `ok` bool, `chips` array), `apps/flutter/lib/features/memory/memory_screen.dart` (Echo chips section: list for scope character, manual create `{content,type}` payload with mood/flavor/journal_candidate, confirmed delete via `echo.delete`), `daemon_client_test.dart` + `memory_screen_test.dart` (wire-shape + list/create/delete round-trip). Gates (per landing): 42 tests; analyze 0 errors; format churn stripped.
- S5 echo arc (above 2 commits `18472638`/`3617c5ff`): R-005 flips for `echo.*` — wrapper + feature caller now exist (Flutter `echoUpsert`/`echoList`/`echoDelete` + memory-screen chip section; were wrapper-less/feature=0 under R-046). Generation stays TS until daemon rows trustworthy — generation window unchanged (`chatSessionsRepo`), window switch queued, not this wave. R-046 stays open (closes on generation switch + `echo-chips.ts` deletion-readiness). `packages/stage-ui/src/stores/echo-chips.ts` stays in Owned (misc-purge, no strike — local-authoritative mirror + generation consumer not yet switched). Next S6-ruling: live-session already R-049 DEFERRED — S6 recorded as closed by R-049, no build.
- `df4f2fe3` feat(parity): sticker metadata persistence — 3 paths (verified `git show --stat df4f2fe3`, +203/−16): `crates/anima-store/src/lib.rs` store v12 nullable `label`/`character_id`/`mime_type` cols on `stickers` (guarded pragma check, legacy rows NULL = global, `StoredSticker` serde omits `None`), `StickerRepo::put` persists the three fields (list/get return them), `crates/anima-daemon/src/core.rs` `stickers.put` persists via repo + returns stored fields and `stickers.list` returns stored fields instead of `None` (put/list/get wired, supersedes the `235414af` wire-only echo + `e10b4824` list-metadata HOLD above), `crates/anima-store/tests/journal_scoping.rs` version pin 11→12 only (Sacred Journal untouched — no journal write path changed). Tests (per landing): 43+4 store + 1 core (`stickers_put_persists_metadata_and_list_returns_it`, `sticker_metadata_round_trips_and_survives_reopen`, `migration_v12_sticker_columns_default_legacy_rows_to_null`). fmt-debt note: scoped `rustfmt --edition 2024 --check` on the touched `.rs` files is red on pre-existing formatting (e.g. `lib.rs:17` import order) — noted, not reformatted in this commit (no workspace fmt).
- `bfaaf2c7` feat(parity): stickers list daemon-backed — 5 paths (verified `git show --stat bfaaf2c7`, +192/−10): `packages/stage-ui/src/stores/stickers.ts` (`fetchStickerListFromDaemon` + `refreshDaemonLibrary`: fetch/refresh merge `stickers.list` rows into `libraryMetadata` by id, local wins on clash, daemon-only rows adopted with persisted label/characterId/mimeType, local rows never removed/overwritten, shared in-flight promise, kicked once at store creation, never throws — daemon miss = local-only fallback), `packages/stage-ui/src/stores/chat/context-providers/stickers.ts` now async-done (`createStickersContext` async, awaits `refreshDaemonLibrary` before reading `currentLibrary` — supersedes the `e10b4824` async-caller HOLD above), `packages/stage-ui/src/stores/chat.ts` 1-line call-site (`await createStickersContext()` inside async `performSend`), `stickers.test.ts` +4 daemon-list cases (adopt/clash/failure/no-daemon) + `context-providers.test.ts` async updates. Gates (per landing): 35/35 tests; stage-ui typecheck 6-pre-existing only; prompt-hierarchy c1 is a pre-existing red NOT-MINE (untouched by this slice).
- Sticker persistence arc (above 2 commits `df4f2fe3`/`bfaaf2c7`, supersedes the B2 HELD lines at `e10b4824`): sticker metadata ends fully daemon-backed — put persists (v12), list returns persisted label/character_id/mime_type, TS `refreshDaemonLibrary` merges daemon-only rows local-wins, context provider awaits the refresh. `packages/stage-ui/src/stores/stickers.ts` stays in Owned (settings-purge, no strike — placements + binary bytes stay local per R-017/R-019, local IndexedDB stays authoritative fallback). `packages/stage-ui/src/stores/chat/context-providers/stickers.ts` now async-done (no strike claimed — thin TS provider awaiting the daemon-first refresh before reading the library). Queued, still open: display delete-propagation (B1 wart above — deletes not mirrored, locally-deleted models can resurrect; not addressed by this arc).
- `b319373b` fix(parity): propagate display deletes to daemon catalog — 2 paths (verified `git show --stat b319373b`, +124/0): `packages/stage-ui/src/stores/display-models.ts` (+30: `removeFromDaemonCatalog(id)` — re-reads daemon catalog via `fetchDaemonCatalog`, omits the id, writes the remainder back catalog-only via gated `settings.set {section:'stage-model', settings:{catalog}}` so the PATCH preserves `modelId`; row absence is the delete and the merge rule is untouched (`None` never deletes); `preset-*` rows are client-only fillers never daemon-owned, unknown id / no daemon (`stage-web`) = local-only, never throws so a daemon failure never fails the local delete) wired into both leaf deletes (`removeDisplayModel`, `removeLocalCopy`); reset/prune inherit via those leaves; best-effort local-only on daemon-down, `display-models.daemon.test.ts` (+94, 4 cases: both leaves propagate with no resurrection on the next daemon seed, catalog-only patch shape, daemon-down delete stays local-only, `stage-web` skips the RPC plane entirely). Gates (per landing): 12/12 tests; typecheck 6-pre-existing only.
- KNOWN WART CLOSED (B1 display arc, supersedes the wart at `44cdae82` above): deletes now propagate to the daemon catalog by list-omit-set, so the daemon catalog may now be treated as authoritative for rows (binaries still client-side per R-019); `packages/stage-ui/src/stores/display-models.ts` stays in Owned (display-model-purge, no strike — binary half retained per R-019). Sync-engine tombstones (`local:sync-metadata/deleted-models/<id>`) are a different class and remain out of scope, untouched by this commit.
- `819d1263` feat(parity): vendor web layouts local — 3 paths (verified `git show --stat 819d1263`, +48/0): `apps/stage-web/src/layouts/{plain,stage,default}.vue` vendored from `packages/stage-layouts` byte-identical except `default.vue` HeaderLink import retargeted to the `@proj-anima/stage-layouts/components/Layouts/HeaderLink.vue` package export. No config edit: `layoutsDirs` already lists local `src/layouts` first (`vite.config.ts:179`), so local wins over shared per vite-plugin-vue-layouts first-dir-wins (tamagotchi precedent). Gates (per landing): typecheck pre-existing-fail with zero errors in the new files; build env-blocked on the pre-existing chain; no layout-not-found. `layout:settings` pre-existing gap noted as NOT in scope (no settings layout vendored, gap predates this slice). Blocker 3 CLOSED for web; the shared trio in `packages/stage-layouts/src/layouts/` stays live for tamagotchi plain until T3 — no strike claimed here.
- R-052 fully executed — (1) `18a88253` `chat.send triggerOnly` verb half: 6 paths (verified `git show --stat 18a88253`, +150/−22: wire `trigger_only` snake/camel + serde default/skip, gateway empty-content exemption + no-provider branch, core user-row insert skip, specta regen incl. golden fixtures); gates: 124+39+6+299 and 254 bins incl. pinned camel-case + golden-trace + rejects-empty + new accepts-empty; `settings_registry_rejects_stale_section_names` lib failure NOT-MINE, file untouched. (2) `cc0c2478` MCP-only turns daemon-routed: 4 paths (+201/−10, `daemon-chat.ts` + test, `chat.ts`, `tool-bridge-runtime.test.ts`): `isMcpOnlyTools` (MCP meta-tools + `server::tool`; builtin/mixed/unnamed/empty veto), predicate `(!effectiveTools || mcpOnlyTools)`; seam carried `triggerOnly` plumbing too; gates 21/21 + chat family 213 (`prompt-hierarchy-invariants` c1 pre-existing-on-clean-HEAD). (3) `18727083` triggerOnly routing tests only: 1 path (`chat-daemon.test.ts`, +72 regenerate + first-greeting; 18/18, typecheck 6-pre-existing; no duplication, no DEBUG lines, stash empty). Shared-worktree overlap resolved by discard-on-overlap (coordinator verify-by-read both commits). R-052 PORTs complete — regenerate/retry, autonomous speech, nap-chat, first-greeting, MCP-only tools now daemon-eligible; VLM/cognition/oversized stay local-only per DROP in R-052.
- `a243f4fc` feat(parity): chat.send sceneHint — 12 paths (verified `git show --stat a243f4fc`, +233/−12): R-048 scenes resolved HINT (not DROP — serializable persisted-background text, unlike ephemeral expressions). Wire `sceneHint?: string|null` camelCase serde default/skip, byte-identical-when-absent; core `format_scene_hint_block` verbatim 2500-cap tail after grounding; gateway 2-line thread; specta regen in-commit; golden fixtures `--check` ok; TS `readSceneText`/`createScenesHint` shared, local ingest gated `!daemonTurnEligibleNow`, hint passed on daemon turns with pre-ack re-ingest exactly-once (S4 pattern), daemon-chat seam amended-scope 2 lines toolsEnabled precedent. Gates (per landing): cargo check clean (2 pre-existing warnings), channel+core suites ok incl. new hint test, gateway_contract 45 ok, typecheck 6-pre-existing, TS 29/29 (context-providers + daemon-chat + chat-daemon). S4 remainder now = `context-store.ts` + `grounding-assembler.ts` (local-fallback-only) + stickers provider (settings-owned, async-done); R-048 hint-pending CLOSED. `packages/stage-ui/src/stores/chat/context-providers/scenes.ts` stays in Owned (sessions-purge, no strike — thin shared hint builder retained client-side; local ingest remains the non-daemon fallback).
- `560c0f9fa7` feat(parity): providers S-slice pure-read repoint — 5 paths (verified `git show --stat 560c0f9fa7`, +166/−5): `converters.ts` gains `convertRegistryRowToMetadata` + `applyDaemonRegistryFeed` overlaying daemon `providers.registry` rows onto the sync registry by id (daemon-wins name/category, local factory/caps kept, daemon-only ids skipped — picker-only, daemon-down returns local untouched) + new `converters.registry.test.ts`; `registry/index.ts` kicks the async daemon-first overlay after sync compose (in-place refresh; stage-web/daemon-down = sync surface); v3 `provider-picker-grid.vue` `ProviderMetadata` type-only repoint `stores/providers` -> `stores/providers/types` (zero runtime change); v3 `step-tools.vue` airi-audio-server baseUrl read daemon-first via the `providers.get_instance` seam, local `getProviderConfig` fallback, daemon miss never fails the toggle. Census: slice 93 distinct non-tam -> 92 at HEAD (`FieldAiGeneratorModal.vue` dropped post-blob); all 92 re-verified importing at HEAD; +3 post-blob (`foundry.vue`, ming3 adapter/worker — L group, held). HELD with paths: `getProviderConfig`/apiKey consumers (`llm.ts:367`, `onboarding.ts:48-56`, `live-session.ts` creds, `use-local-voice-clone.ts` secret leg) — daemon rows are secret-redacted by design, local stays authoritative and already daemon-hydrated via instance-store; `getProviderInstance` ends (`step-finale:304`, `step-thinking:104/346/435`, quick-start/quick-start writes, `step-speech`/`step-consciousness`/`fetchModels`) materialize live clients; `configuredProviders` readers (`EmotionCalibrationStudio:912`, `use-inference-preload`) need configured-state semantics the registry verb does not carry; `SettingsSearchBar`/`BrainModelFavoriteModal`/`VoiceInputHoverCard`/companion metadata reads inherit the overlay via the registry feed in lane 2 (below). Gates (per landing): providers suite 28 files / 248 tests green; typecheck 6-pre-existing only. No Owned strike — pure-read repoint, files stay.
- `b862548e` docs(parity): escrow R-053 registry doctrine — 1 path (verified `git show --stat b862548e`: `rulings.jsonl` +1): `providers.registry` rows stay definition-only BY DESIGN — no configured bit, no secrets (Discord token-safe precedent); secret/config/instance/write ends (`getProviderConfig`/apiKey/consciousness creds/voice-clone secret, `getProviderInstance` materializers ~45 ends, onboarding `providers[]` writes + `markProviderAdded` + `fetchModels`) stay on local hydrate PERMANENTLY, not a repoint backlog; `getProviderInstance` materializers stay local until terminal instance-cache retirement. Chain closes at metadata-row repoints (lane-1 overlay + lane-2 cluster-(a) ends) + airi-card tabs at T3 (R-050) + shells last + `providers.ts` dies last.
- `ce32514a71` feat(parity): providers metadata-row ends — 3 paths (verified `git show --stat ce32514a71`, +46/−3): REAL FIX — lane 1 discarded the merged copy (`void applyDaemonRegistryFeed(...).catch(...)` with no write-back) so no reader ever saw daemon rows; `registry/index.ts` now writes the overlay result back into the same `resolvedMetadata` record (daemon-down leaves sync rows untouched, daemon wins name/category, local factory/caps kept, daemon-only ids skipped). `converters.ts`: `convertRegistryRowToMetadata` maps daemon deployment/pricing only when closed-enum valid (no new registry fields per R-053; unknown dropped, local kept), overlay applies when present. Cluster-(a) ends repointed via the overlaid record, no per-end edits: `SettingsSearchBar` `allProvidersMetadata`, `VoiceInputHoverCard` `getProviderMetadata` label, `companion.ts:593` deployment/pricing gate (fail-closed narrowing unchanged). `BrainModelFavoriteModal` write path HELD — its `getModelsForProvider` read is runtime-cache-only and the neighboring `loadModelsForProvider`/`fetchModels` write/config path stays local per R-053 (daemon-first models leg already in `runtime/models.ts`), not expanded; daemon rows carry neither deployment nor pricing today, so local values win and no fields were invented. Gates (per landing): 6 files / 66 tests green (converters.registry + registry/index + metadata-contract + runtime/models + companion + nap-chat); typecheck 6-pre-existing only.
- Providers chain CLOSED (above 3 commits `560c0f9fa7`/`b862548e`/`ce32514a71`): metadata-row ends daemon-first via the overlaid record; secret/config/instance/write ends local permanently under R-053. Remaining exceptions only: T3 tabs (R-050) + shells last + `providers.ts` dies last, L/XL product calls, and shelved list-models. Lesson (lane-1 discard): an unawaited `void async` merged copy is a silent no-op — always wire the result back into the shared record, or test the reader (not just the merge function).
- `debce14186` feat(parity)!: terminal T1 onboarding V2 drop — 21 paths (+0/−5730, verified `git show --stat debce14186`): 20 deletions + 1 barrel strip. 16 census strikes from lane Owned lists (verified `git show --name-status --diff-filter=D debce14186`): speech-purge 2 (`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/steps/step-1-hearing.vue`, `step-6-speech.vue`), misc-purge 14 (`onboarding-dialog.vue`, `step-start-choice.vue` co-delete — sole importer dying `onboarding-v2.vue:8`, v2 components ×4 (`companion-bubble.vue`, `lock-key-picker.vue`, `provider-picker-grid.vue`, `stt-test-box.vue`), `onboarding-v2.vue`, v2 steps ×7 (`step-0-welcome.vue`, `step-2-consciousness.vue`, `step-3-user-profile.vue`, `step-4-persona.vue`, `step-5-vessel.vue`, `step-7-calibration.vue`, `step-cloud-restore.vue`)). 4 further deletions never census targets (mismatch noted, not struck): `apps/stage-tamagotchi/src/renderer/pages/onboarding.vue` (63 lines, sole live root — R-031 terminal begins here), `v2/draft-store.ts`, `v2/gate.ts`, `v2/index.ts` (barrel). R-036 drop executed (18 files = onboarding-dialog + v2 tree: orchestrator, draft-store, gate, barrel, 4 components, 9 steps); supersedes the v9/v10 tam-only HOLDs, the v11 post-state line, and the v14 no-commit HOLD above (root now dead). Strip: `onboarding/index.ts` lines 1+3 (`OnboardingDialog` + `export * from './v2'`); lines 2+4 survive (types + v3); `dialogs/index.ts:6` unchanged. Probe at `a2e08e70`: zero live ends outside tam page chain + onboarding-dialog (sole live root); dynamic-import hit is tam `windows/onboarding` main module (untouched, loads `/onboarding-v3`); no package-alias, template-tag, storage-key, or YAML-route ends. STAYS verified: `types.ts`, `step-provider-configuration.vue` (live via v3 `step-hearing.vue:20`), whole v3 tree, `onboarding-v3.vue` page, `stores/onboarding.ts` — none struck. Gates (per landing): stage-ui typecheck 6 pre-existing only, zero in touched files; tam `tsc` direct-run 8 pre-existing module-resolution only, zero naming touched files; post-delete grep zero `OnboardingV2|OnboardingDialog|onboarding/v2` in apps+packages; diff-check clean. TERMINAL WAVE OPENED (T1 done): next T2 (5 tam-scope stores + 2 co-tests + `App.vue`/`InteractiveArea` strips).
- `ea785594` feat(parity)!: terminal T2 tam-scope stores — 11 paths (+11/−905, verified `git show --stat ea785594`): 7 deletes, 4 strips. 5 census strikes from lane Owned lists (verified `git show --name-status --diff-filter=D ea785594`): sessions-purge 2 (`packages/stage-ui/src/stores/chat/maintenance.ts`, `chat/salience.ts` — tam-scope per Wave-5 census), misc-purge 3 (`stores/backup.ts`, `stores/devtools/plugin-host-debug.ts`, `stores/plugin-host-capabilities.ts` — census tam-scope 3). 2 co-test deletions never census targets (mismatch noted, not struck): `stores/backup.test.ts`, `stores/plugin-host-capabilities.test.ts`. Strips: tam `App.vue` (backup/plugin inspector/provider-list handler/publish gate/auto-backup + orphaned electronPlugin imports + plugin invoke bindings swept as dead-with-store; context + Discord auto-start restored after typecheck caught collateral), tam `InteractiveArea.vue` (imports + salience badge); prompt-suite mock strips (`prompt-contracts.test.ts`, `prompt-hierarchy-invariants.test.ts` — c1 R-048 RED unchanged, no-wider kept). DEVIATION (accepted): maintenance's five atoms inlined as local `cleanupMessages()` in `InteractiveArea.vue`, preserving trash-clear semantics until tam dies T3-5a — behavior preserved, dies with tree. Gates (per landing): stage-ui typecheck 6 pre-existing only, zero in touched files; tam `typecheck:web` zero naming touched files; prompt suites 1/20 identical (c1 R-048 RED unchanged, no-wider kept); post-delete grep zero; diff-check clean. TERMINAL T2 DONE: next T3-1a (session-store body-read leg + awaited mirror).
- `8687dcd3` feat(parity)!: terminal T3-1a session body-read leg — 4 paths (+238/−12, verified `git show --stat 8687dcd3`, `git show --name-status 8687dcd3`): `daemon-sessions.ts` (+71: `parseDaemonSessionJsonl`, the inverse of the write shape — text messages only), `daemon-sessions.test.ts` (+48, 20 tests), `session-store.ts` (+65/−12: body-read leg + awaited mirror), `session-store.daemon.test.ts` (+66, 12 tests). Body-read leg: `loadSession` IDB-miss fetches `sessions.export` for adopted daemon-only rows, parses JSONL, hydrates the IDB cache, then falls through to the normal stored path; local index meta wins for title/character/universe, export supplies text messages only; export-fail keeps index-only (no throw). Awaited mirror: `persistSession` runs IDB save + `sessions.import` inside one `enqueuePersist` task, so the import is ordered and awaited before persist resolves; crash-loss window stated in code (IDB already authoritative, re-mirrors next persist; daemon import LWW/no-op); failures never fail local. `reconstructIndexFromIndexedDB` untouched; custody UNCHANGED (IDB authoritative). Flip prerequisites 1 (read leg) + 6 (ordering) CLOSED; fidelity/id-mint/user-scope/active-index stay local by plan. No Owned strike: `packages/stage-ui/src/stores/chat/session-store.ts` stays in Owned (sessions-purge). Gates (per landing): 119/119 (20 + 12 + 87 consumers) green across 7 files; stage-ui typecheck 6-pre-existing only. TERMINAL T3-1a DONE: next T3-1b flip.
- `8b0657cb` feat(parity)!: terminal T3-1b session custody flip — 2 paths (+175/−45, verified `git show --stat 8b0657cb`): `session-store.ts` (+127/−45ish), `session-store.daemon.test.ts` (+93). Custody FLIPPED: behind `hasDaemon()`, daemon import/delete/universe awaited FIRST inside `enqueuePersist` (create, persist, unopened rename, delete, `importSessions`, migrate) and IDB follows as read cache + degraded-mode write; daemon-down/unsigned/stage-web and import failures degrade to cache-only writes and unmark the session for daemon-first retry; `mirrorBodyToDaemon` now returns success. Per-character active index stays TS-owned (daemon activate = global hint only); local nanoid canonical (crosses only via `sessions.import`, daemon ids never adopted); user scoping retired in code (`index.userId` = repo key/tombstone stamp only, not a multi-user boundary). HOLD: `reconstructIndexFromIndexedDB` retained (covers degraded IDB-only orphans the daemon cannot see; retire once degraded writes replay) — documented in code. No Owned strike: `session-store.ts` stays in Owned (sessions-purge). Gates: 69/69 (20 + 17 + 12 + 3 + 5 + 5 + 7) green across 7 files; stage-ui typecheck 6-pre-existing only, zero in touched files; `chat-session.ts` unchanged. Custody FLIPPED (write authority daemon; fidelity stays IDB cache by design). TERMINAL T3-1b DONE: next T3-2a classification + stickers ingest gate.
- `33b7f766` feat(parity)!: terminal T3-2a stickers ingest gate — 2 paths (+55/−1, verified `git show --stat 33b7f766`): `packages/stage-ui/src/stores/chat.ts` (+24/−1), `packages/stage-ui/src/stores/chat-daemon.test.ts` (+32). Ingest gated behind `!daemonTurnEligibleNow` (S4 pattern): daemon payload carries no sticker context server-side, so local ingest on daemon turns only leaks a stale snapshot into ambient reads and double-includes on pre-ack fallback; provider call still runs every turn, preserving the `refreshDaemonLibrary` daemon-first adoption side effect feeding `spawnSticker` resolution (must not starve; only ingest gated); pre-ack fallback re-ingests the captured envelope exactly once (`ReplaceSelf` on the stickers contextId, idempotent) before composing `newMessages`; non-daemon turns unchanged. Gates: 17/17 targeted (`chat-daemon.test.ts` + `context-providers.test.ts`), chat family 219 passed + 1 pre-existing c1 identical at baseline worktree, stage-ui typecheck 6-pre-existing only (zero in touched files). No Owned strike: `chat.ts` stays in Owned (sessions-purge); `stores/chat/context-providers/stickers.ts` stays in Owned (settings-purge) until T3-2b. TERMINAL T3-2a DONE: T3-2b remains T-final-gated (R-052 DROP classes: context-store + grounding-assembler); next T3-3 stickers render unmount.
  Classification (verbatim from `agent://wave15-t32a`):

  Context-store (`stores/chat/context-store.ts`) consumers:

  | Class | Consumer | Reads |
  |---|---|---|
  | chat-send | `chat.ts:1365` (newMessages compose), `:1894` (fallback compose) | snapshot into prompt |
  | chat-send (observe) | `chat.ts:500` | hook context only |
  | ambient | `use-producer.ts:193`, `proactivity.ts:648`, `memory-text-journal.ts:1583` | snapshot into autonomous LLM prompts |
  | ambient (observe) | `proactivity.ts:789`, `nap-chat.ts:430`, `live-session.ts:414` | hook context only |
  | ambient producer | `mods/api/context-bridge.ts:116,132,175` | BroadcastChannel ingest |
  | reset-only | `InteractiveArea.vue:73` (tam) | dies with tam tree T3-5a; `chat/maintenance.ts` already deleted by T2 |

  Grounding-assembler consumers: `chat.ts` only in prod (STMM/lifetime/semantic-RAG/recent-topics/director-scratchpad/env/VLM splice, local path only) + `use-preflight-grounding.ts:319` (semantic block) — grep finds **zero callers** of `usePreFlightGrounding` in `packages;apps` at HEAD, so that composable is an orphan today (its T3-2b conditional is satisfied early). Co-test `grounding-assembler.test.ts` rides with it.

  Provider fates:
  - `scenes.ts`: `createScenesHint` = live daemon leg (`chat.send` sceneHint), rides T-final with the payload. `createScenesContext` = local-only, gated, dies T3-2b. Barrel survives while the hint lives.
  - `stickers.ts` (context-providers): envelope gated now; no daemon carrier exists. Dies T3-2b. The `stickers.ts` store Stays (daemon CRUD per T3-3).
- `d979f919` feat(parity)!: terminal T3-3 stickers render unmount — 5 paths (−164, verified `git show --stat d979f919`): 3 deletions struck from lane Owned lists (misc-purge 2: `packages/stage-ui/src/components/scenarios/stickers/sticker-stack.vue` + `sticker-widget.vue`; verified `git show --name-status --diff-filter=D d979f919` = exactly these 3 + `scenarios/stickers/index.ts` barrel, never a census target — mismatch noted, not struck); adjuncts: scenarios barrel strip (`scenarios/index.ts`, required — barrel would dangle) + `RendererStage.vue` import/mount removal (sole mount). `packages/stage-ui/src/stores/stickers.ts` STAYS in Owned (settings-purge, no strike — daemon CRUD + refresh leg). Placements ephemeral R-017, nothing added; supersedes the `sticker-stack`/`sticker-widget` HOLDs above (placement rendering now has the Flutter leg; bg-removal cutout gap unchanged does not block the render unmount). Gates: stage-ui typecheck 6-pre-existing only, zero in touched files; stickers + context-providers suites 37 tests green (plan's 22+13 = 35, suites grew past plan); post-delete grep zero TS/Vue (`StickerStack`/`sticker-stack`/`sticker-widget` — Flutter comment + card-tab prop residuals noted, the latter dies T3-4a). Next T3-4a (foundry/guided + tab set + model-selector cluster; sequencing note: plan assumes after T3-5a tam death OR tray strip rides — execution decides). Pins/blob lines above untouched.
- `a62ad139` feat(parity)!: terminal T3-4a R-050 foundry/guided drop — 47 files (+1/−25,510, verified `git show --stat a62ad139`): 40 deletions + 7 modifies. Census strikes 33 from lane Owned lists (settings-purge 29: `airi-card/components/{AutoVoiceConfigModal,ConceptBuilderModal,CustomCharacterModal,ImageTagExtractorModal,VoiceCreatorModal}.vue`, tab set (`CardCreationTab{Acting,Cognition,Generation,Identity,Modules,Proactivity,Tools}.vue` + `ProductionStudioTab.vue` + acting ×6 + `CardStickerAddModal.vue` + cognition ×5), `foundry.vue` + `guided.vue`, `models/explore.vue` + `models/components/DiscoverCarousel.vue`; misc-purge 4: model-selector cluster `Live2DReportModal.vue`/`ModelSelectorCarousel.vue`/`model-selector-dialog.vue`/`model-selector.vue`); verified `git show --name-status --diff-filter=D a62ad139` = those 33 + 7 non-census deletions (`generation-thinking-presets.ts` + test, `useActingCapabilities.ts`, page `foundry-presets.ts` shim, model-selector `index.ts` barrel, `libs/inference/foundry-presets.ts` + test — noted, not struck). DROP decision: tab set unmounted orphans. Modifies: tray animadex strip (coordinator-carried, supersedes plan's T3-5a assumption), devtools live2d/stage-vfx `ModelSelectorDialog` strips (pages stay), `dialogs/index.ts` + `inference/index.ts` barrel strips, settings-catalog `models-explore` node removal + test fixture repoint. HELD per coordinator Option B (stay in Owned): `stores/animadex-wizard.ts` + `stores/index.ts` line-3 strip die at T3-5a (live tam ends `chat_rehearsal.vue` + `chat_studio.vue`); `step-persona.vue` untouched (full carousel, not draft-local-replaceable as plan assumed); `CardImportWizard.vue` stays (live v3 end). Residue: `use-card-export.ts` zero-importer + README prose. Follow-up `d95903127d` fix(parity): strip rwkv archetype fallback post R-050 — 1 path (`stores/providers/web-rwkv/index.ts`, +2/−8): `PRESETS` import + archetype else-if stripped (coordinator ruling — restore rejected: 1,082 lines for one else-if; card `conditioningTurns` path kept). Gates: settings-catalog 35/35, stage-pages pre-existing-only, tam node 8-pre-existing + web zero in devtools, code sweep zero dangling refs; follow-up restores typecheck to 6-pre-existing. TERMINAL T3-4a DONE — next T3-5a (tam death; held ends above die there); no push
- `f7c7bdea1a` feat(parity)!: terminal T3-4b R-051 artistry drop — 26 files (+83/−2,231, verified `git show --stat f7c7bdea1a`): 6 deletions (artistry trio + co-tests, 1,561 lines) + 20 modifies. Census strikes 3 from lane Owned lists (misc-purge: `packages/stage-ui/src/stores/modules/artistry.ts`, `artistry-autonomous.ts`, `artistry-template.ts`; 3 co-tests `artistry{,-autonomous,-template}.test.ts` non-census, noted not struck) + `packages/stage-ui/src/stores/index.ts` barrel strip. 14 non-tam strips, all trivial: chat hooks (`chat.ts`), composer imagine noop (`use-chat-composer.ts`), modules-list `configured:false` (`use-modules-list.ts`), JournalPreview note tab (`JournalPreviewModal.vue`), history director-notes merge + bubble branch (`history.vue`), DirectorMonitorView empty-state, ControlStripHost 5 sites CRLF-preserved, Hacker shells (`HackerStudioShell.vue`/`HackerPanel.vue`) converted to local refs (stage-shared SAI seam imports byte-identical), GlobalFacultiesMatrix pollinations/comfyui defaults, airi-card `artistryConfigured:false`, discord imagine/caption drops (`discord.ts`), live-session hooks. 6 tam strips, all trivial, NO HOLDS: tam `InteractiveArea.vue` (archive+imagine+scratchpad), `chat_rehearsal.vue` (activateConcept), `actor.vue` (processing watch), `image-journal.ts`/`widgets.ts` gate const inlined + empty config (+ `image-journal.test.ts` mock strip). RETAINED untouched: `packages/stage-shared/src/artistry.ts` SAI seam. Gates: stage-ui typecheck 6-pre-existing only, stage-pages pre-existing-only, chat+modules suites 2-RED unchanged baseline-verified (`prompt-hierarchy-invariants` c1 + modules barrel leak `buildPersonaPrompt`/`joinPersonaPrompt`), tam tool tests 18/18, post-delete grep zero `stores/modules/artistry` imports. TERMINAL T3-4b DONE — next T3-5a (tam tree death; held animadex ends die there); no push
- `7c945b5d` feat(parity)!: terminal T3-5a tam tree death — 273 paths (+0/−56,494, verified `git show 7c945b5d` header+stats, parent `2039fba`): `apps/stage-tamagotchi/**` deleted (313 tracked files; `git ls-files apps/stage-tamagotchi` = 0). Config strips (would-dangle only): root `package.json` tam scripts (5: `dev:tamagotchi`, `build:tamagotchi`, `build:linux`, `build:deb`, `build:rpm`), `ci.yml` `stage-tamagotchi` matrix entry + Hutch comment, `ci-linux-window-smoke.yml` + `release-linux-desktop.yml` deleted (tam-only), `ci-cross-wan-p2p.yml` tam P2P step stripped (in-process job now checkout/install only); `pnpm-workspace.yaml` untouched (glob `apps/**`, no named entry). 45 follow-up one-file binary commits `609cff91` + `eee4a6a1…d951d82f` (commit-namespace `take()` whole-file binary refusal — recorded honestly, no squash; icons/tray png/tutorial mp4s/mmd .vmds/vrma/dating-sim pngs/typecheck dumps/macos helper). HELD: `packages/stage-ui/src/stores/animadex-wizard.ts` + `stores/index.ts:3` NOT deleted — re-probe found live v3 ends (`step-persona.vue` catalog UI + `custom-characters.ts` type import/adapter); T3-4a hold assumption (tam-only ends) was incomplete; strip-or-relocate rides T-final. T-final residue (verbatim from `agent://wave15-t35a`): animadex-wizard + custom-characters hold; `turbo.json:7` CRLF comment naming stage-tamagotchi (prose only, CRLF-aware reword at T-final); `packages/i18n/src/locales/*/tamagotchi/` sources (untracked, bundle machinery out of plan scope); dormant scripts (`gen-manifest`, `publish-*`, `migrate-user-data`, `rescue_backgrounds`, `audit_backup_sync`, `monitor-airi-memory.py`, `upstream-tracker.mjs`); `packages/stage-ui/src/stores/markdown-stress.ts` zero-importer; plugin-protocol StageTamagotchi source ids; tam-era strings in stage-ui comments/tests. Gates: stage-ui typecheck 6-pre-existing only (models Ref ×3 + models.test any ×3, zero touched-file errors), stage-pages pre-existing-only, `git diff --check` clean, post-delete grep `stage-tamagotchi` in tracked config zero. R-031 executed; next T3-5b web decision (feature-parity gate) then T3-7; no push
- `d951d82f` (probe HEAD) terminal T3-5b: STAYS-REFERENCE — DELETE-CONDITIONS-NOT-MET (zero code edits in probe, `agent://wave15-t35b`): checklist `:11-13` gate ("renderer feature surface is never reduced") unmet. Decisive gap rows: `:50`/`:88` native rendering non-Linux/Live2D/Spine-MMD, `:59` dating-sim, `:60` browser model customizer, `:61` control-strip daemon dispatch (`airi-84fo`), `:65` settings editors (stage-model/stage-window/positioning/spine/mmd/live2d), `:62` live mic STT/VAD + filler playback, `:55` chat attachments. Web is now the sole verified Vue host (tam deleted at T3-5a) and routes `stage-pages` too (`vite.config.ts:169-172` routesFolder web `src/pages` + `packages/stage-pages/src/pages`); deleting web orphans `stage-pages` + `stage-ui` settings/customizer/dating-sim reference UI. Census (`apps/stage-web/**` at `d951d82f`): 60 tracked files, 9,399 lines (named text core 1,340 lines; rest public assets + deploy configs); zero imports from stage-web elsewhere. T-final gate list (verbatim from probe, 11 capability gaps): native rendering on non-Linux hosts + Live2D channel + Spine/MMD frame coverage (`:50,:88`); dating-sim consumer (`:59`); browser model customizer (`:60`); control-strip daemon dispatch, `airi-84fo` (`:61`); settings editors for stage-model/stage-window/positioning/spine/mmd/live2d (`:65`); live mic STT/VAD + filler playback (`:62`, also `:77`); chat attachment sender + VLM hop (`:55`); session fork/activate/universe Flutter consumers + artifact retagging (`:56`); per-file resource-loading progress (`:29`); companion module sections still raw-JSON for opaque blobs (`:38`). Excluded: server-channel module lane (`:89`) — checklist marks it "a gated trust surface, not a port target", so reference loss on web death, not a parity gate. Consequences: web joins the Stays list (no Owned strike, no deletion); T3-7 proceeds WITH its `vite.config.ts:180` shared-layouts strip; web death re-gates at T-final on the parity list closing. Next T3-7; no push
- `1a10dcb5` feat(parity)!: terminal T3-7 layouts trio — 4 paths (−49, verified `git show 1a10dcb50a`): 3 deletions struck from lane Owned lists (misc-purge: `packages/stage-layouts/src/layouts/{default,plain,stage}.vue` — shared layouts trio) + `apps/stage-web/vite.config.ts` shared `layoutsDirs` entry strip (vendored `apps/stage-web/src/layouts/*` sole source, landed `819d1263`). `packages/stage-layouts` package STAYS (vendored `default.vue` imports `HeaderLink` via package exports). Probe: no live end outside web (tam tree dead at T3-5a). A/B build proof: pre-existing `README.md`/plugin env failure identical pre/post, no layout-not-found — honest env-blocked, not a HOLD. Gates: web typecheck 3-pre-existing identical, stage-ui 6-pre-existing identical, zero in touched files.
- T3 SEQUENCE COMPLETE: T1 `debce14186` → T2 `ea785594` → T3-1a `8687dcd3` / T3-1b `8b0657cb` → T3-2a `33b7f766` → T3-3 `d979f919` → T3-4a `a62ad139` / T3-4b `f7c7bdea1a` (+ rwkv strip `d9590312`) → T3-5a `7c945b5d` (+ 45 follow-ups to `d951d82f`) → T3-5b STAYS-REFERENCE `486204be` → T3-7 `1a10dcb5` all landed; SHA chain back to `a2e08e70` (T1 probe HEAD).
- Remaining program = T-final (product-gated): T3-2b local-path retirement (R-052 classes), T3-6 live-session (R-049), `providers.ts` chain (R-053 last), settings stores, animadex-wizard hold, web death gated on the 11-item parity list, chat-sessions.repo fidelity gate. No push
- `4872c9dc` chore(parity): T-final strip tam residue — 1 path `turbo.json` (+3/−3, verified `git show --stat 4872c9dc`): dead `stage-tamagotchi` consumer stripped from the NOTICE comment (tam gone at HEAD `171e960e`, no live consumer outside the generator); CRLF preserved, `git -c core.whitespace=cr-at-eol diff --check` clean. i18n + root-scripts legs initially HELD: i18n hard-reads + live `settings-catalog.ts` sys-window-shortcuts consumer; root scripts proven already clean (zero `stage-tamagotchi` refs in `package.json`; `release:win`/`release:mac` targets referenced by tests/publisher, not provably dead) — i18n leg landed at `b0c19ae1` below, root scripts closed no-op here.
- `b166853b` refactor(parity): T-final animadex wizard strip-or-relocate — 5 paths (verified `git show --name-status b166853b`): 335-line `packages/stage-ui/src/stores/animadex-wizard.ts` DELETED (struck from misc-purge Owned above) + `stores/index.ts` re-export strip; minimal catalog store relocated to `packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/stores/useAnimadexCatalog.ts` (existing v3 `stores/` convention beside `useOnboardingV3Draft.ts`); live ends repointed (`v3/steps/step-persona.vue` `characters`/`copyrights`/`loadCatalog`/`getCharacterThumbUrl`; `custom-characters.ts` `CharacterItem` type/adapter via the relocated store — that consumer itself deleted next at `506d52e7`); 24 unused exports stripped, grep-proven zero code consumers. animadex-wizard hold (T3-4a/T3-5a HELD lines above) RESOLVED. Gates (per landing): stage-ui typecheck 6-baseline only.
- `506d52e7` refactor(parity): T-final drop custom-characters store — 2 paths (verified `git show --name-status 506d52e7`): `packages/stage-ui/src/stores/custom-characters.ts` DELETED (79 lines, struck from settings-purge Owned above) + `stores/index.ts` barrel line strip. Fresh zero-consumer probe clean: symbols (`useCustomCharactersStore`, `CustomCharacterEntry`, `addCustomCharacter`, `updateCustomCharacter`, `deleteCustomCharacter`, `cloneCustomCharacter`, `customEntries`, `asCharacterItems`), path string, and dynamic/string-built import patterns — grep over apps+packages (incl. tests) found only the file itself + the barrel re-export. Gates (per landing): stage-ui typecheck exactly 6 pre-existing, `git diff --check` clean, post-delete grep zero.
- `b0c19ae1` chore(parity): T-final drop tamagotchi i18n namespace — 50 files/10 locales deleted: `packages/i18n/src/locales/*/tamagotchi/**` (`settings.yaml`, `stage.yaml`, `electron/tray.yaml` + index.ts ×2 per locale); `scripts/bundle-i18n.js` hard-reads stripped, locale `index.ts` imports stripped; dead `sys-window-shortcuts` catalog node removed from `settings-catalog.ts` (`desktopOnly`+electron-gated — `isStageTamagotchi()` set by no surviving surface, no `/settings/system/window-shortcuts` page, Flutter catalog has no such node); `shell.yaml` `notice.fadeOnHover.previewNote` emptied (stale tam prose, key has no consumer) — manager reflow proven value-identical by flatten-compare (1024 keys/locale, only `previewNote` changed to `""`). Gates (per landing): i18n typecheck + build clean (bundle emits no tamagotchi key), i18n test 5/6 (1 pre-existing HEAD failure `locales.test.ts:136` pins Flutter catalog 31 vs actual 39 — owner's, untouched), stage-ui typecheck 6-baseline, post-change grep zero tamagotchi in `packages/i18n/src` + `bundle-i18n.js` + `settings-catalog.ts`.
- T-final un-gated batch CLOSED (4 commits from `171e960e`: `4872c9dc` → `b166853b` → `506d52e7` → `b0c19ae1`): turbo tam comment, animadex-wizard hold, custom-characters store, and tamagotchi i18n namespace all landed; 2 census Owned strikes (misc-purge `animadex-wizard.ts`, settings-purge `custom-characters.ts`). T-final residue from T3-5a (turbo comment, i18n tamagotchi sources, dormant scripts) cleared; `pnpm-workspace.yaml` untouched (glob `apps/**`, no named entry).
- Remaining program = T-final (product-gated, supersedes the line above and the round-1 T-final remainder): T3-6 live-session (R-049, probe dispatched), chat-sessions.repo fidelity gate (probe dispatched), providers held shells (R-053 chain; `providers.ts` last), settings stores, web death gated on the 11-item parity list. Owner notes unchanged: `locales.test.ts:136` pin (31 vs actual 39, pre-existing at HEAD, untouched by `b0c19ae1`); `markdown-stress.ts` zero-importer earlier residue stays BLOCKED in Owned (misc-purge, R-017 — no DROP ruling). No push
- `a82ddd36` refactor(parity): T-final providers shells (R-053) — 10 files/529 deletions (verified `git show --name-status --diff-filter=D a82ddd36` = exactly these 10): DELETED `packages/stage-pages/src/pages/settings/providers/free-hub/helpers.ts` + `helpers.test.ts` (R-001 co-delete; sole prod consumer `free-hub/index.vue` deleted in purge v3 `eef695fd`, grep-proven zero `resolveProviderId` outside the pair), `packages/stage-pages/src/pages/settings/providers/motion/index.vue` (settings-purge, struck from Owned above; redirect stub, no importers), `packages/stage-pages/src/pages/settings/providers/transcription/scratch*.json` ×7 (scratch, scratch_payload, scratch2_payload/response, scratch3_payload/response, scratch_examples — zero importers, dead dev fixtures). HELD 18 shells with live secret/config/instance/test ends, one line per family: system1 ×2 (`system1/[providerId].vue` apiKey/validation/getProviderInstanceConfig; `system1/laya-local.vue` getProviderConfig/providers[] writes/downloadLayaModel), cloud/local-fs (`validatePath`/`activeProvider`, sync-engine R-039 deferred), motion/flowmdm (`generateMotion`/`saveResultToLibrary`/`downloadResultToDisk`), stage-ui providers — `speech-provider-settings.vue` (apiKey/providers[] writes), `transcription-provider-settings.vue` (apiKey write), `provider-instances-section.vue` (add/remove/setPrimary instance), `provider-model-browser.vue` (fetchModelsForProvider/config writes), `provider-api-key-input.vue` + `provider-base-url-input.vue` + `provider-validation-alerts.vue` (secret-entry/config-write/connection-test ends), `speech-playground-openai-compatible.vue` + `speech-streaming-playground.vue` (`props.generateSpeech` live TTS test ends, parents held), `selective-sync-panel.vue` (BYOS execute/remote catalog, sole consumer `modules/cloud-sync.vue`), `{provider-settings-layout,provider-settings-container,provider-basic-settings,provider-advanced-settings}.vue` (presentational shells consumed by held shells above). `packages/stage-ui/src/stores/providers.ts` untouched (dies last, R-053). Gates (per landing): stage-ui typecheck 6 baseline + 1 concurrent-lane `chat.ts` TS2339 (foreign to this commit), zero in touched files; stage-pages pre-existing only; `git diff --check` clean.
- `1403b897` feat(parity)!: terminal T-final T3-2b local-path retirement (R-052) — 17 paths, +163/−1337 (verified `git show --stat 1403b897`; `git show --name-status --diff-filter=D 1403b897` = 5 deletes): DELETED `packages/stage-ui/src/stores/chat/context-store.ts` (sessions-purge, struck) + `packages/stage-ui/src/stores/chat/grounding-assembler.ts` + `grounding-assembler.test.ts` (sessions-purge, struck; formatters/budget inlined verbatim at the `chat.ts` splice, 7000/2500 unchanged), `packages/stage-ui/src/stores/chat/context-providers/stickers.ts` (settings-purge, struck; context wrapper removed — `refreshDaemonLibrary` preserved at the non-context `chat.ts` call site, every turn, label block composed directly), `packages/stage-ui/src/composables/use-preflight-grounding.ts` (zero callers, grep-proven; non-census, noted not struck). `packages/stage-ui/src/stores/chat/context-providers/scenes.ts` STRIPPED to hint-only (`createScenesHint` live via `chat.send` sceneHint; `createScenesContext` removed; barrel hint-only; stays in Owned, sessions-purge, no strike). Ambient snapshot blocks dropped (producer/proactivity/memory-text-journal), bridge ingest removed (broadcast relay kept), observe paths `contexts:{}` (nap-chat/proactivity/live-session). `packages/stage-ui/src/stores/stickers.ts` untouched, stays in Owned (settings-purge). Gates (per landing): stage-ui typecheck 6-pre-existing, zero in touched files; chat family 194 passed + 1 pre-existing c1; targeted prompt/context/daemon/stickers 58 passed + same c1; ambient suites 218 passed; c1 verified identical at baseline (54+1c1 pre-edit).
- T-final round 2 CLOSED (2 commits from `14394e18`: `a82ddd36` → `1403b897`): 4 census Owned strikes (settings-purge: `providers/motion/index.vue`, `chat/context-providers/stickers.ts`; sessions-purge: `chat/context-store.ts`, `chat/grounding-assembler.ts`) + 11 non-census deletions (free-hub helpers pair + 7 transcription scratch JSON + `grounding-assembler.test.ts` + `use-preflight-grounding.ts`, noted not struck). Remaining program = T-final (product-gated, supersedes the remainder lines above): T3-6 live-session (R-049, probe dispatched), chat-sessions.repo fidelity gate (probe dispatched), providers held shells (R-053 chain; `providers.ts` last), settings stores, web death gated on the 11-item parity list. No push
- T3-6 probe (STAYS-DEFERRED, zero code edits in probe; ledger `e9edf65d`): `live-session.ts` 1,064 ln + `gemini-live-seams.ts` 432 ln; 11 prod importers, all stage-ui/reachable via stage-web; daemon family `live_session.*` absent (zero hits `crates/gateway.rs` — no stub, so no daemon leg to repoint at); R-049 XL + R-023 three-leg precondition unmet. ~116 ln deletable now (probe-time measure; the partial strip below removed 139).
- `d8e156b5` refactor(parity): T-final T3-6 partial strip — 1 file −139 (Discord/electron IPC leg + queue tail, dead re-export line, `cycleVoice`/`tokenDetails`/`estimatedCost`). `recordInferenceUsage` + Bidi leg + toggle surface kept. Gates: 6-baseline typecheck, hearing+seams suites 52 passed, grep zero. Cosmetic note: two empty comment lines remain at the old gemini-audio-end site (next live-session touch). `live-session.ts` STAYS in Owned (sessions-purge, no strike).
- Fidelity probe (GATE-HELD, zero code edits; ledger `e9edf65d`): `chat-sessions.repo.ts` 69 ln, all 5 exports live (`getIndex`/`saveIndex`/`getSession`/`saveSession`/`deleteSession` — 8+ direct IDB consumers outside session-store); daemon JSONL leg covers daemon-known text-only sessions only; degraded IDB-only + structured-field loss named. Repo + reconstruct KEPT pending repo-deletion item-2 work (see remaining below).
- `9bffafe9` feat(parity): degraded replay sweep — `replayDegradedSessionsOnInit` in merge tail, index-known degraded sessions re-imported via `mirrorBodyToDaemon` (LWW), sequential fail-soft, `hasDaemon` web no-op; HOLD comment rewritten; reconstruct+repo KEPT (lost-index residual proof). Gates: tests +4 (21/21 session-store.daemon), daemon-sessions 20/20, daemon-rpc 16/16, c1 baseline-identical. No census strike (`chat-sessions.repo.ts` stays in Owned).
- T-final probes + partials round from ledger `e9edf65d` CLOSED (T3-6 probe + `d8e156b5` partial strip; fidelity probe + `9bffafe9` degraded replay sweep): no census Owned strikes. Remaining T-final (product-gated, supersedes the remainder line above): repo-deletion item-2 work (lost-index guarantee or daemon scan; structured-field fidelity; 8 consumer hydrate legs; stage-web story), T3-6 full (R-049 relay-vs-drop product call), providers held shells (R-053), settings stores, web death (11-item parity gate). No push
- `7e607f89` refactor(parity): T-final drop zero-consumer provider shells — 5 paths, −711 net (verified `git show --name-status --diff-filter=D 7e607f89` = exactly 4 deletions; `git show --stat 7e607f89` = 5 files/711 deletions): DELETED 4 zero-consumer shells struck from Owned above — speech-purge 2 (`packages/stage-ui/src/components/scenarios/providers/speech-playground-openai-compatible.vue` 191 ln chain, `speech-streaming-playground.vue` 165 ln chain — playground exposed only via empty slot in parent, auto-used sibling template tag only) + settings-purge 2 (`speech-provider-settings.vue` 211 ln, `transcription-provider-settings.vue` 140 ln; sole end was the `scenarios/providers/index.ts` barrel re-export, no route/settings-catalog registration, no tests) — plus the 4 barrel lines stripped in `scenarios/providers/index.ts`. HELD 10 shells with live stage-pages consumers (routed pages untouched per lane scope): provider-advanced-settings, provider-api-key-input, provider-base-url-input, provider-basic-settings, provider-instances-section, provider-model-browser, provider-settings-container, provider-settings-layout, provider-validation-alerts (all consumed by `system1/[providerId].vue` imports :2-12, tags :75-133; layout/container also `laya-local.vue:3-4`) + `selective-sync-panel` (R-039 live consumer `modules/cloud-sync.vue:2,573`). Gates (per landing): stage-ui typecheck exactly 6 pre-existing baseline, zero in touched files; stage-pages typecheck pre-existing only; `git diff --check` clean; post-delete grep zero PascalCase/path hits.
- `bc686543` feat(parity): T-final guarantee session index before body write (fidelity lost-index guarantee, 2a) — 2 paths, +155/−27 (verified `git show --stat bc686543`): `persistSession`/`createSession`/renameSession-unopened/`migrateSessionUniverse` now `await persistIndex` BEFORE the body write (skip-body fail-soft on index failure: persist logs + returns keeping in-memory meta/index, create returns its id without body, rename returns false, migrate skips body), closing the window where a crash between body write and index persist orphaned a new body; resurrection guard — `persistSession` body task skips the write when `sessionMetas[sessionId]` is undefined at run time (deleted-only check; identity check tried and reverted — it wrongly skipped the newer meta a racing rename installs); HOLD comment rewritten with the new-write guarantee plus the 4 residuals (legacy lost-index orphan scan until every-surface coverage, structured-field JSONL fidelity, 8 direct IDB consumers, stage-web sole-store story); `importSessions`+hydrate leg dispositioned unchanged. Gates (per landing): session-store.daemon 23/23 (+2: degraded create persists index before body, saveIndex rejection skips saveSession), daemon-sessions 20/20, daemon-rpc 16/16 (59/59), prompt-hierarchy c1 baseline-identical; stage-ui typecheck 6 pre-existing only. No census strike (`session-store.ts` + `chat-sessions.repo.ts` stay in Owned — residuals + reconstruct/legacy scan kept).
- `ed194d7f` feat(parity): T-final daemon live_session relay leg-1 (R-049 relay) — 11 paths, +767/−9 (verified `git show --stat ed194d7f`): daemon leg of the relay-vs-direct call landed first. Verbs `live_session.connect`/`send`/`close` (allowActions-gated; client-supplied `apiKey`/`api_key` rejected; daemon-held `google-generative-ai` key via `google_live_api_key` ProviderRepo read, absent/blank = typed error, key never echoed, upstream errors scrubbed); `LiveRelayRegistry` (`live_relay.rs`, cap 8 sessions, 15m idle TTL swept on mutating calls, reader task → `live_session.frame` events, connection-agnostic keying by client sessionId — gateway handlers carry no connection id); wire DTOs in `anima-channel` + specta export regenerated in-commit (`--check` ok, protocol stays `airi-channel/1`); `tokio-tungstenite 0.24` added to anima-daemon (existing workspace line already pinned by anima-stt, one-line lock edge, no new major). Gates (per landing): cargo check clean except 2 baseline warnings; 3 gateway verb tests + 4 live_relay tests pass (blank-key connect, send-before-connect, idempotent close, key scrub; live Google not tested); 1 pre-existing `settings_registry_rejects_stale_section_names` failure identical at HEAD, untouched. No census strike (`live-session.ts` stays in Owned, sessions-purge — client legs remain: TS live-session repoint removes the renderer key, Flutter later).
- `bb123d54` fix(parity): scrub_key cursor scan in live relay — 1 path, +11/−2 (verified `git show --stat bb123d54`): first-cut `scrub_key` re-scanned from string start after redacting `key=...` to `key=***`, and the marker survives its own redaction, so it looped forever (caught by hang, `scrub_key_hides_url_query_credentials` >60s); fix advances a cursor past each replacement, mirroring `core::sanitize_provider_error`. Gates (per landing): live_relay tests 4/4 passed.
- T-final round 3 CLOSED (4 commits from `c7d6e4ac`: `7e607f89` → `bc686543` → `ed194d7f` → `bb123d54`): 4 census Owned strikes (speech-purge: `speech-playground-openai-compatible.vue`, `speech-streaming-playground.vue`; settings-purge: `speech-provider-settings.vue`, `transcription-provider-settings.vue`). Remaining T-final (product-gated, supersedes the remainder line above): client legs for relay (TS live-session repoint removes renderer key; Flutter later), fidelity residuals (legacy orphan scan until every-surface coverage, structured-field JSONL fidelity, 8 direct IDB consumers, stage-web sole-store), providers held shells (R-053; `providers.ts` dies last), settings stores, web death (11-item parity gate). No push
- `1207a243` feat(parity): T-final T3-6 leg-2 TS client (live-session daemon-preferred path) — live-session daemon-preferred path (auth→subscribe→connect, setup verbatim, `live_session.frame`→shared `handleLiveFrame`, sendText/audio/end via `live_session.send`, close idempotent), fresh sessionId per start, 20s fail-soft deadline; direct-WSS fallback byte-identical (stage-web pinned by test); renderer Google key read now fallback-only. Gates (per landing): live-session-daemon 4/4 (new), seams 45/45, daemon-chat 12/12, hearing 7/7, typecheck 6-baseline. `live-session.ts` STAYS in Owned (sessions-purge, no strike — Flutter leg + fallback remain).
- `490d9841` feat(parity): fidelity structured JSONL — `sessionToDaemonJsonl` moved to `daemon-sessions.ts`; structured fields ride daemon row opaque metadata (zero Rust — probe-proven `StoredMessage` metadata pass-through); parse surfaces `.structured`; `daemonToChatMessage` restores fields + array content; `loadSession` hydrate field-identical (crash-window test); legacy rows compat. Oversized inline data: images sanitizer-stripped both writes (binaries client-side, unchanged). Gates (per landing): daemon-sessions 23/23, session-store.daemon 24/24, typecheck 6-baseline, c1 baseline. `chat-sessions.repo.ts` STAYS in Owned (no strike — hydrate legs / orphan scan remain).
- T-final round 4 CLOSED (2 commits from `39ddb33b`: `1207a243` → `490d9841`): no census Owned strikes. Remaining T-final (product-gated, supersedes the remainder line above): relay Flutter client leg (queued), fidelity residuals (legacy orphan scan until every-surface coverage incl. stage-web story; 8 direct IDB consumers hydrate legs — repo stays until those land), providers held shells (R-053; `providers.ts` dies last), settings stores, web death (11-item parity gate). No push
- `f3917527` feat(flutter): leg-3 relay client — `LiveSessionRelayClient` (subscribe→connect minted sessionId + verbatim setup, sessionId-filtered frames stream, inlineData PCM16 24kHz decode stream, send/close/unsubscribe, fail-soft unavailable states, Dart `buildLiveSetupMessage` mirrors TS incl. mandatory AUDIO) + `EventTopic.liveSessionFrame`. Client-only honestly: no Flutter live-session UI/mic exists (`NoopMicInput` seam), `PcmPlayer` stop-on-play clips streaming, so UI/mic/gapless-playback wiring queued — no fabricated UI. Gates (per landing): flutter test 78 passed (12 new), analyze 0 errors/221 baseline issues. No census strike (Flutter client leg, non-census).
- `d2836c1a` feat(parity): fidelity item-2c hydrate legs — shared `getChatSessionRecordWithHydrate` (IDB-first, `loadSession` hydrate then re-read, direct export+cache fallback, never throws) in `daemon-sessions.ts`. HYDRATED 9 content-read sites (echo-chips, entity-ledger, memory-lifetime ×2, memory-short-term, memory-text-journal ×2, proactivity, `ChatSessionModal`, use-data-maintenance ×3). HELD 4 local-storage-truth sites in use-data-maintenance (import exists-check, orphan re-key rewrite, byte-size, scrub-media) — repo stays until those semantics change; they are local-truth by design. Tests +4 helper (hit untouched, miss→loadSession, miss→direct export+cache, failure→null); 9 suites/123 tests green; typecheck 6-baseline. `chat-sessions.repo.ts` STAYS in Owned (no strike — held local-truth sites + orphan enumeration remain).
- T-final round 5 CLOSED (2 commits from `07efa7e5`: `f3917527` → `d2836c1a`): no census Owned strikes. Remaining T-final (product-gated, supersedes the remainder line above): repo deletion blocked only by held local-truth sites semantics + legacy orphan scan (stage-web story) + `getIndex` enumeration reads; Flutter UI/mic/playback wiring (queued follow-ups, needs product surface); providers held shells (R-053; `providers.ts` dies last); settings stores; web death (11-item parity gate). No push
- Fidelity probe (`wave21-fidelity-probe`, zero code edits; DELETE-CONDITIONS-NOT-MET for `chat-sessions.repo`): residuals R1 session-store IDB-cache + replay body source, R2 orphan restamp no-verb, R3 sites 3+4, R4 9 `getIndex` reads, R5 legacy orphan scan + stage-web story, R6 nuke/export gaps.
- Providers/settings census (`wave21-providers-probe`, zero code edits): 8 REPOINT / 6 HOLD shells; `providers.ts` 67 prod importers with death sequence ①-⑦; settings stores all daemon-bridged.
- `5b15a98b` docs(parity): escrow R-054..R-059 — 1 file (`docs/autonomous-parity/wave5-evidence/rulings.jsonl`, +6 rulings): R-054 dead-surface DROP, R-055 `character.set` BUILD, R-056 repoint preconditions APPROVED, R-057 laya DEFER-confirm terminal-drop, R-058 BYOS HOLD pair, R-059 flowmdm engine drop (page HOLD); also carried R-039 confirm + R-038 executed.
- `2f3e591f` feat(parity): T-final `getIndex` repoints + nuke/export fixes — 10 paths (verified `git show --stat 2f3e591f`, +172/−25): `getChatSessionIndex` helper in `daemon-sessions.ts` + 8 consumers repointed (`session-store:319` held store-internal), nuke daemon-delete, `exportSessions` hydrate. Gates (per landing): 233 tests.
- `313d386e` refactor(parity): drop dead maintenance surfaces (R-054) — 2 paths (verified `git show --stat 313d386e`, +1/−349): `calculateChatSessionsByteSize` + `scrubAndResolveSessionMedia` + `ScrubReport` + `dataUrlToBlob` + tests dropped from `use-data-maintenance.ts` (the round-5 held local-truth sites, dead per R-054). Gates (per landing): 9/9. No file deletion (functions inside a staying file), no census strike.
- `4cb064db` feat(parity): `sessions.character.set` verb (R-055) — 2 paths (verified `git show --stat 4cb064db`, +269/0): gated Rust verb in `gateway.rs`, raw-`Value` payload with no specta type (by design — untyped metadata slot), 5 contract tests in `gateway_contract_tests.rs`. No census strike (daemon-side only).
- `122ede4a` refactor(parity): execute R-038 flowmdm engine drop (R-059) — 15 paths (verified `git show --stat 122ede4a`, +17/−4574): `utils/flowmdm/` 12 files (engine + co-tests) + prewarm UI gone; `text-to-motion.ts` procedural-only, legacy mode coerces. `packages/stage-pages/src/pages/settings/providers/motion/flowmdm.vue` page STAYS in Owned (settings-purge, HOLD per R-059 — no strike; utils were never census targets).
- `fb647859` feat(parity): `character.set` TS leg + orphan restamp repoint (R-055) — 4 paths (verified `git show --stat fb647859`, +102/−1): `setDaemonSessionCharacter` in `daemon-sessions.ts`, orphan restamp in `use-data-maintenance.ts` is now daemon-first (closes fidelity R2 no-verb residual). Gates (per landing): 44/44 tests. Stash audit clean (list empty; call policy-blocked, nothing stashed) — the worker's banned `git stash -q` attempt was policy-blocked pre-execution and hunks were verified clean by coordinator. No census strike (`chat-sessions.repo.ts` + session-store stay in Owned).
- T-final round 6 CLOSED (6 commits from `a31b742a`: `5b15a98b` → `2f3e591f` → `313d386e` → `4cb064db` → `122ede4a` → `fb647859`): no census Owned strikes. Remaining T-final (product-gated, supersedes the remainder line above): repo deletion (R1+R5 — session-store IDB cache leg + replay body source + legacy orphan scan + stage-web story; site-1 import repoint: paginated scan + store import path, from fidelity plan step 2), providers repoint cluster execution rides web-death gate (R-056: card-write + favorites as checklist lines, probe-only validation accepted; `providers.ts` ⑤⑥⑦), laya terminal-drop pre-commit (R-057), BYOS HOLD pair (R-058), flowmdm page HOLD (R-059), settings stores behind unified+web gates. No push
- `19ffc043` docs(parity): repo-plan probe verdict MET-AFTER-STEPS (file) / NOT-MET (cache+scan retirement) — coordinator-verified from `19ffc043`; zero code edits.
- `e8813e4a` feat(parity): repo deletion step-1 site-1 import repoint — full-cursor scan exists-check, daemon-first write, IDB fallback; gates 14/14.
- `18160980` feat(parity): repo deletion steps 1-2 inline — `chat-sessions-storage.ts` new, all prod sites + 12 suites repointed; gates 170 tests. Note: first inline lane died twice on stream timeouts; fresh lane finished the partial work.
- `bea112d5` refactor(parity): repo deletion step 4 — `chat-sessions.repo.ts` DELETED (69 lines), data-catalog retargeted, grep-zero source; gates 170/170. Terminal state for the repo file per R-060.
- `17b35111` test(parity): repo deletion step 5 — R5 migration proof tests (lost-index orphan migrates; meta-null escape documented); gates 26/26.
- `R-060` escrow (product-gate): option (A) STAYS-REFERENCE adopted as standing state — stage-web remains Vue reference host under T3-5b web-death gate (11-item parity list); storage-direct cache, reconstruct scan, and replay sweep permanent until web death. Retirement requires option B (web export->import sweep with count parity, full-cursor list) or C (web-dials-daemon wss/token approval) at the web-death gate — neither authorized now. Step-5 proof covers daemon-surface migration; web half remains manual runbook. Closes fidelity residuals R1/R5 at file level.
- T-final round 7 CLOSED (6 commits from `19ffc043`: `19ffc043` → `e8813e4a` → `18160980` → `bea112d5` → `17b35111` → `R-060` escrow): `chat-sessions.repo.ts` deleted (no census Owned strike — file was previously struck/consumed inline; repo deletion steps 1-5 complete). Remaining T-final (web-death gate, supersedes the remainder line above): web-death gate items (incl. R-056 card-write/favorites checklist lines, settings editors, providers repoint cluster execution, laya terminal-drop R-057, flowmdm page HOLD, BYOS pair R-058), `providers.ts` ⑤⑥⑦, settings stores behind unified store, Flutter UI/mic/playback wiring for live relay. No push
- `c82a29e2` refactor(parity): provider type-only repoints → types module (from `fe50ffbb`) — 6 files, 5 symbols; dead 8-symbol barrel block removed from `providers.ts`. NOTE: re-exports were technically public via `./stores/*` exports map; zero in-repo consumers, typecheck clean — recorded as accepted R-053-trajectory surface trim.
- Flutter probe (`wave23-flutter-ui-probe`): verdict NEEDS-CALL voice / BUILDABLE text slice (zero mic capture: `NoopMicInput` only, no RECORD_AUDIO, pubspec no `record`).
- `35bbf924` feat(flutter): slice A live relay text — `PcmPlayer` additive queue, `LiveSessionController` (text payload, transcript parse, turnComplete clearQueue, fail-soft), playground "Live relay (text)" section, audio builders ready/no mic; 27 tests (3 new files + 12 client regression); analyze 0 errors. First slice-A turn died on model error pre-edit; relaunch completed. No census strike (Flutter-side, non-census).
- `R-061`/`R-062` escrow (round 8): R-061 product-call-pending (voice deps + parity-home calls open; slice A text-only stands, no mic button faked); R-062 repoint-preconditions-record (R-056 execution rides web-death gate, card-write/favorites explicit lines, probe-only validation accepted; record only, no code change in round 8).
- T-final round 8 CLOSED (from `fe50ffbb`: `c82a29e2` provider type-only repoints + `35bbf924` slice A + `R-061`/`R-062` escrow): no census Owned strikes. Remaining T-final (supersedes the remainder line above): voice slice B (R-061 calls), web-death gate cluster (R-056 execution + card-write/favorites lines, laya R-057, BYOS R-058, flowmdm page HOLD), `providers.ts` ⑤⑥⑦ (materializers/configured readers/writes per R-053 stay local until terminal instance-cache retirement), settings stores behind unified+web. No push
- `3908db64` card-write (from `ea20ba10`): provider-model-browser Save+Activate card `modules.consciousness` write mirrored in Flutter; containment found via cards.get/update; HEAD-red dropdown test repaired by label pick after HEAD-copy baseline — no stash; favorites HELD.
- Voice lane: turn 1 died pre-edit on model error (clean tree), resumed once per partial-work-lane-recovery, completed.
- `52155724` slice B: record 6.2.1, RecordMicInput (permission fail-soft + reason probe), controller mic forwarding + stream-end-on-stop ordering, playground "voice + text" section honest denied state, Android/macOS/iOS/linux/windows permission surface; 36 tests green, analyze 0 errors. Device smoke (real mic grant → daemon receives audio/pcm;rate=16000) still queued for a human run — unit/widget evidence only.
- `R-063`/`R-064` escrow (round 9): R-063 dep-approved (R-061 record-plugin call APPROVED under user standing directive; `record ^6.0.0` resolved 6.2.1 direct dep, RECORD_AUDIO + platform mic descriptions, RecordMicInput 16kHz PCM16 fail-soft; parity-home remains playground, control-strip gemini-session/chat-mirroring = airi-84fo separate gate; supersedes R-061 pending half); R-064 repoint-executed (R-056 card-write line closed — `modules.consciousness` write mirrored in Flutter `_writeActiveCardConsciousness`, fail-soft after settings.set; favorites write stays HELD, TS localStorage-only, no daemon verb, no Flutter surface; probe-only validation accepted per R-056).
- T-final round 9 CLOSED (from `ea20ba10`: `3908db64` card-write + `52155724` slice B + `R-063`/`R-064` escrow): no census Owned strikes. Remaining T-final (supersedes the remainder line above): web-death gate cluster execution (R-056 repoint deletions incl. probe-only validation drop at deletion time, laya R-057 terminal-drop, BYOS R-058, flowmdm page), providers.ts ⑤⑥⑦, settings stores behind unified+web, device smoke for slice B, favorites ruling (new surface or drop), control-strip gemini-session parity home (airi-84fo). No push
- T-final round 10 probes (coordinator-verified; from round 9 close): ⑤⑥ census (`agent://wave25-providers56`) + favorites BUILDABLE-NOW (`agent://wave25-favorites`); ③ model-fetch and ④ writes already daemon-first/mirrored per probe.
- `a5da1b7c` round-10 ⑤⑥ residuals (chat half + providers half): chat provider materialization deferred past daemon eligibility; ⑥ configured seeding list+validate shape — verdict-less `isConfigured` filled only at hydrate, validated-OR-listed semantics preserved, no boot probe. Advisory note: a cross-model advisory suggested HOLD on ⑥ semantics; coordinator steered config-seed to the fill-unset-preserving bound instead — seeding landed under preserved semantics, no selector change. SHARED-INDEX SWEEP: `a5da1b7c` (titled chat-defer) also swept the peer-staged ⑥-seed providers set (+353/-19 total across 7 files) because parallel lanes share one git index; both workers disclosed it; contents coordinator-verified by read (fill-unset only, no double-land, no peer instance-delete hunks inside); accepted under mixed-commit precedent — message/content mismatch recorded in ledger round 10.
- `4d6e71c9` per-instance provider delete forwarded to daemon (both halves) — RECORDED CAVEAT: daemon `providers` PK is family-only, so scoped delete no-ops unless stored `instance_id` matches; multi-row-per-family daemon storage is a separate schema change, explicitly out of scope. Gates (per landing): 2 Rust tests, 6 TS tests, typecheck 6-baseline.
- `aacbe147` favorites parity: daemon `model-favorites` typed settings section (voices precedent, opaque records) + Flutter providers-screen explicit-save CRUD with dual-form tombstones; no auto-seed, no silent upsert, no BrainModelPicker clone; TS localStorage favorites do not migrate (manual re-save). Gates (per landing): cargo lib 84, registry pin 30 now PASSING — pre-existing 29-vs-26 red closed as side effect; flutter 40+20 tests, analyze 0 errors.
- `R-065`/`R-066` escrow (round 10): R-065 repoint-executed (⑤⑥ residuals above; ⑤ full verb-build NEEDS-CALL stays HOLD-R053), R-066 repoint-executed (favorites landed `aacbe147`; send-path `serverWebSearch` honouring on `chat.send` remains its own open probe, favorite `options` application stays inert as in TS).
- T-final round 10 CLOSED (commits: `a5da1b7c` + `4d6e71c9` + `aacbe147` + `R-065`/`R-066` escrow): no census Owned strikes. Remaining T-final (supersedes the remainder line above): ⑤ verb-build NEEDS-CALL (llm.complete/transcription/vision/system1 generation legs — product call), web-death gate cluster (R-056 deletions, laya R-057, BYOS R-058, flowmdm page), `providers.ts` dies last, settings stores behind unified+web, favorites send-path probe, slice-B device smoke, control-strip `airi-84fo`. No push
