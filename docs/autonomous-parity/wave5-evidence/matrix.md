# Wave-5 Matrix — FLATTENED mode (6 read-only mapping lanes)

> Built 2026-12-10 by `wave5-evidence` (Phase-0 single agent, coordinator-spawned,
> before any lane spawns). HEAD `a2e8aae6fd10ea1f8a04fb73c2b321f6136b1335` (`git rev-parse HEAD`).
> Tree modifications: none outside `docs/autonomous-parity/wave5-evidence/` (builder isolation).
>
> **Mode: FLATTENED** (AGENTS.md §11.10 reading for this wave): the coordinator is the
> **sole spawner** and sole committer; lane leads (if any) are validators/aggregators
> only — they spawn nobody and edit no lane-owned file. Workers report to the
> coordinator directly (single-channel final output, §11.7 handoff JSON gate applies).
> All six lanes below are **read-only mapping lanes** (lane_type: mapping/audit):
> no application-code edits in Wave-5 mapping; verdicts only.
>
> `rulings_head: R-026@a462e8618359`
> (first 12 hex of sha256 of `rulings.jsonl`; full sha256
> `a462e8618359ca025e54523ebb125a5d222bb59eb3103cc9a7ab17fc9090d61a` — byte-identical copy of
> `docs/autonomous-parity/wave3-evidence/rulings.jsonl`; 27 lines:
> R-001..R-015 + R-010a + R-016..R-026, each exactly once. Escrow:
> `docs/autonomous-parity/wave5-evidence/rulings.jsonl`.
>
> Frozen blob (read-only evidence, pins HEAD above):
> `docs/autonomous-parity/wave5-evidence/frozen-evidence.json`
> sha256 `5f41e736a492f0523da28e6c6f4037b83895ef092e69fc1281bdf07204aa46d4`
> (+ `.sha256` sidecar, verified with `sha256sum --check` from this dir). Builder:
> `docs/autonomous-parity/wave5-evidence/wave5-build-evidence.py`
> (adapted from wave4 builder; verb/flutter/importer sections reused verbatim,
> scope widened, allowlist source moved to `core.rs`). Gate record: `gate.json`
> in this dir. Slices: `docs/autonomous-parity/wave5-evidence/slices/*.json`
> (one per target file).

## Scope & census (full purge-candidate universe)

- **Targets: 770** = 165 non-test TS stores under
  `packages/stage-ui/src/stores/**` + 605 Vue SFCs under `apps/`+`packages/` excluding
  `apps/stage-tamagotchi/**` (reference-only: inside the 2,404-file importer
  universe, 0 targets; its prod importer edges into targets are recorded in
  each slice `importers` list). Census gate: resolver keys == targets ==
  slices = 770/770/770 (N/N).
- **Verbs: 85 registered, 0 not-implemented** at HEAD. Wave-4 D1/D2
  verbs are implemented: `acp.list_agents` (gateway.rs:3873) + the full
  `providers.*` spine — `providers.get_instance` (:990), `providers.validate`
  (:1010), `providers.voices` (:1024), `providers.capabilities` (:1039),
  `providers.load_model` (:1054), `providers.dispose_instance` (:1073),
  `providers.voice_designs.list` (:1092), `.save` (:1107), `.delete` (:1132),
  `providers.catalog` (:1155), `providers.registry` (:1165) — plus existing
  `providers.list/save/delete/models`. V-06/V-07 (speech/stt streaming) remain
  specced, not implemented as new verbs; `speech.synthesize` (:4072) allowlist
  is 25 ids from `crates/anima-daemon/src/core.rs` `SPEECH_SYNTHESIZE_ALLOWED`
  (builder reads core.rs; gateway inline const no longer exists).
- **`display-model.list` still missing** (no such verb in the registry);
  `display-model.resolve` (:1265) is implemented. R-019 merge scope stands.
- **Flutter callers (blob `verb_summary`):** `providers.get_instance` class
  `feature` (feat2 via `providers_engine.dart` post-4b; wrapper+feature legs
  landed — daemon spine now has a Flutter client leg via providers_engine.dart);
  `display-model.resolve` class `feature` (feature=1, wrapper-method
  `displayModelResolve`); `speech.synthesize`/`stt.transcribe` still
  **wrapper-only** (feature=0, R-005 applies); `acp.list_agents` implemented
  (see blob `wave5_verbs` for per-verb callers).
- **Settings inventory:** 25 sections in blob `settings_sections` (daemon
  `core.rs` + Flutter hits).
- **Lane partition (mechanical, disjoint, exhaustive):** providers-purge 39, speech-purge 26, display-model-purge 1, settings-purge 233, sessions-purge 25, misc-purge 446 = 770. Partition rule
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
`apps/stage-web/src/components/AudioWaveform.vue`
`apps/stage-web/src/pages/devtools/audio-record.vue`
`packages/stage-layouts/src/components/Layouts/MobileWhisperSheet.vue`
`packages/stage-ui/src/components/gadgets/audio-spectrum-visualizer.vue`
`packages/stage-ui/src/components/gadgets/audio-spectrum.story.vue`
`packages/stage-ui/src/components/gadgets/audio-spectrum.vue`
`packages/stage-ui/src/components/scenarios/chat/WhisperComposerBar.vue`
`packages/stage-ui/src/components/scenarios/chat/WhisperDock.vue`
`packages/stage-ui/src/components/scenarios/dialogs/audio-input/hearing-config-dialog.vue`
`packages/stage-ui/src/components/scenarios/dialogs/audio-input/hearing-config.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/steps/step-1-hearing.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/steps/step-6-speech.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-hearing.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-speech.vue`
`packages/stage-ui/src/components/scenarios/providers/speech-playground-openai-compatible.vue`
`packages/stage-ui/src/components/scenarios/providers/speech-playground.vue`
`packages/stage-ui/src/components/scenarios/providers/speech-streaming-playground.vue`
`packages/stage-ui/src/components/scenes/CaptionPanel.vue`
`packages/stage-ui/src/components/scenes/HeadTetheredCaption.vue`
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
`apps/stage-web/src/pages/settings/characters/components/CharacterDialog.vue`
`apps/stage-web/src/pages/settings/characters/components/CharacterItem.vue`
`apps/stage-web/src/pages/settings/system/developer.vue`
`packages/stage-layouts/src/components/Layouts/SettingsMasterDetail/SettingsBreadcrumbHeader.vue`
`packages/stage-layouts/src/components/Layouts/SettingsMasterDetail/SettingsSidebarNav.vue`
`packages/stage-pages/src/composables/settings-topology/components/AstrolabeCanopy.vue`
`packages/stage-pages/src/composables/settings-topology/components/FullPageSettingsEngine.vue`
`packages/stage-pages/src/composables/settings-topology/components/KineticOrbitalMechanism.vue`
`packages/stage-pages/src/composables/settings-topology/components/QuantizedGeometryKey.vue`
`packages/stage-pages/src/composables/settings-topology/components/QuantizedMomentumMechanism.vue`
`packages/stage-pages/src/composables/settings-topology/components/QuantizedOdometerMechanism.vue`
`packages/stage-pages/src/composables/settings-topology/components/SettingsDynamicClusterList.vue`
`packages/stage-pages/src/composables/settings-topology/components/SettingsHeaderCombined.vue`
`packages/stage-pages/src/composables/settings-topology/components/SettingsHeaderOrbital.vue`
`packages/stage-pages/src/composables/settings-topology/components/SettingsHeaderTrack.vue`
`packages/stage-pages/src/composables/settings-topology/components/SettingsRecallOverlay.vue`
`packages/stage-pages/src/composables/settings-topology/components/StaticTopologyNodeStudy.vue`
`packages/stage-pages/src/composables/settings-topology/components/TopologySvgScene.vue`
`packages/stage-pages/src/composables/settings-topology/components/TransmissionWaveMechanism.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/AutoVoiceConfigModal.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/CardDetailDialog.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/CardEditorForm.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/CardExportDialog.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/CardImportWizard.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/CardListItem.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/ConceptBuilderModal.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/CreateModeSelectorDialog.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/CustomCharacterModal.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/DeleteCardDialog.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/FieldAiGeneratorModal.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/ImageTagExtractorModal.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/SyncCardDialog.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/TabLoadingPlaceholder.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/VoiceCreatorModal.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/CardCreationTabActing.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/CardCreationTabCognition.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/CardCreationTabGeneration.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/CardCreationTabIdentity.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/CardCreationTabModules.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/CardCreationTabProactivity.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/CardCreationTabTools.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/ProductionStudioTab.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/acting/ActingSubTabCues.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/acting/ActingSubTabIdling.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/acting/ActingSubTabPacingPlayground.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/acting/ActingSubTabStickers.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/acting/ActingSubTabThinking.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/acting/ActingSubTabVoice.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/acting/components/CardStickerAddModal.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/cognition/CognitionSubTabAffect.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/cognition/CognitionSubTabMemory.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/cognition/CognitionSubTabPlayground.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/cognition/CognitionSubTabRouting.vue`
`packages/stage-pages/src/pages/settings/airi-card/components/tabs/cognition/CognitionSubTabTriggers.vue`
`packages/stage-pages/src/pages/settings/airi-card/foundry.vue`
`packages/stage-pages/src/pages/settings/airi-card/guided.vue`
`packages/stage-pages/src/pages/settings/airi-card/import-hub.vue`
`packages/stage-pages/src/pages/settings/components/SettingsQuickAccess.vue`
`packages/stage-pages/src/pages/settings/components/SettingsSearchBar.vue`
`packages/stage-pages/src/pages/settings/components/SettingsUpdateBanner.vue`
`packages/stage-pages/src/pages/settings/data/components/ExportVaultModal.vue`
`packages/stage-pages/src/pages/settings/data/components/ImportVaultModal.vue`
`packages/stage-pages/src/pages/settings/data/components/ScrubHistoryModal.vue`
`packages/stage-pages/src/pages/settings/dating-sim.vue`
`packages/stage-pages/src/pages/settings/index.vue`
`packages/stage-pages/src/pages/settings/models/components/DiscoverCarousel.vue`
`packages/stage-pages/src/pages/settings/models/components/ModelSettingsSkeleton.vue`
`packages/stage-pages/src/pages/settings/models/emotions.vue`
`packages/stage-pages/src/pages/settings/models/explore.vue`
`packages/stage-pages/src/pages/settings/modules/agentic-os.vue`
`packages/stage-pages/src/pages/settings/modules/beat-sync.vue`
`packages/stage-pages/src/pages/settings/modules/cloud-sync.vue`
`packages/stage-pages/src/pages/settings/modules/components/EntityDetailModal.vue`
`packages/stage-pages/src/pages/settings/modules/components/GlobalFacultiesMatrix.vue`
`packages/stage-pages/src/pages/settings/modules/components/LifetimeHistoryModal.vue`
`packages/stage-pages/src/pages/settings/modules/components/LifetimeMemoryView.vue`
`packages/stage-pages/src/pages/settings/modules/components/LifetimeProvisioningModal.vue`
`packages/stage-pages/src/pages/settings/modules/components/McpConnectionTestPanel.vue`
`packages/stage-pages/src/pages/settings/modules/gaming-factorio.vue`
`packages/stage-pages/src/pages/settings/modules/libp2p.vue`
`packages/stage-pages/src/pages/settings/modules/memory-lifetime.vue`
`packages/stage-pages/src/pages/settings/modules/memory-short-term.vue`
`packages/stage-pages/src/pages/settings/modules/messaging-friends.vue`
`packages/stage-pages/src/pages/settings/modules/system-one.vue`
`packages/stage-pages/src/pages/settings/modules/text-to-motion.vue`
`packages/stage-pages/src/pages/settings/modules/x.vue`
`packages/stage-pages/src/pages/settings/providers/artistry/comfyui.vue`
`packages/stage-pages/src/pages/settings/providers/artistry/index.vue`
`packages/stage-pages/src/pages/settings/providers/artistry/nanobanana.vue`
`packages/stage-pages/src/pages/settings/providers/artistry/pollinations.vue`
`packages/stage-pages/src/pages/settings/providers/artistry/replicate.vue`
`packages/stage-pages/src/pages/settings/providers/cloud/local-fs.vue`
`packages/stage-pages/src/pages/settings/providers/motion/flowmdm.vue`
`packages/stage-pages/src/pages/settings/providers/motion/index.vue`
`packages/stage-pages/src/pages/settings/providers/speech/app-local-audio-speech.vue`
`packages/stage-pages/src/pages/settings/providers/system1/[providerId].vue`
`packages/stage-pages/src/pages/settings/providers/system1/laya-local.vue`
`packages/stage-pages/src/pages/settings/providers/transcription/browser-web-speech-api.vue`
`packages/stage-pages/src/pages/settings/providers/vision/index.vue`
`packages/stage-pages/src/pages/v2/settings.vue`
`packages/stage-pages/src/pages/v2/settings/index.vue`
`packages/stage-ui/src/components/modules/GamingModuleSettings.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-advanced-settings.story.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-advanced-settings.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-basic-settings.story.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-basic-settings.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-settings-container.story.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-settings-container.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-settings-layout.story.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-settings-layout.vue`
`packages/stage-ui/src/components/scenarios/providers/speech-provider-settings.vue`
`packages/stage-ui/src/components/scenarios/providers/transcription-provider-settings.vue`
`packages/stage-ui/src/components/scenarios/settings/ModelCacheManager.vue`
`packages/stage-ui/src/components/scenarios/settings/StageControlEditor.vue`
`packages/stage-ui/src/components/scenarios/settings/bar.vue`
`packages/stage-ui/src/components/scenarios/settings/button-bar.vue`
`packages/stage-ui/src/components/scenarios/settings/check-bar.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/ModelCustomizer.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/audio-studio.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/components/ModelCustomizerSkeleton.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/components/ModelPromptGeneratorModal.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/components/ModelSceneSettings.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/components/WardrobeMeshTreeNode.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/hacker-studio/HackerStudioShell.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/index.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/live2d.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/mmd.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/spine.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/vrm-expressions.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/vrm-vhack/HackerPanel.vue`
`packages/stage-ui/src/components/scenarios/settings/model-settings/vrm.vue`
`packages/stage-ui/src/components/widgets/SettingsSearchBar.vue`
`packages/stage-ui/src/components/widgets/SettingsThemeHeaderWidget.vue`
`packages/stage-ui/src/features/motions/live2d/components/magic-settings.vue`
`packages/stage-ui/src/stores/background.ts`
`packages/stage-ui/src/stores/chat/context-providers/stickers.ts`
`packages/stage-ui/src/stores/custom-characters.ts`
`packages/stage-ui/src/stores/faculty-defaults.ts`
`packages/stage-ui/src/stores/modules/twitter.ts`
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
`packages/stage-ui/src/stores/chat/context-providers/datetime.ts`
`packages/stage-ui/src/stores/chat/context-providers/eternal-record.ts`
`packages/stage-ui/src/stores/chat/context-providers/expressions.ts`
`packages/stage-ui/src/stores/chat/context-providers/index.ts`
`packages/stage-ui/src/stores/chat/context-providers/scenes.ts`
`packages/stage-ui/src/stores/chat/context-store.ts`
`packages/stage-ui/src/stores/chat/error-formatter.ts`
`packages/stage-ui/src/stores/chat/grounding-assembler.ts`
`packages/stage-ui/src/stores/chat/hooks.ts`
`packages/stage-ui/src/stores/chat/input-bridge.ts`
`packages/stage-ui/src/stores/chat/intrusion-staging.ts`
`packages/stage-ui/src/stores/chat/intrusions.ts`
`packages/stage-ui/src/stores/chat/maintenance.ts`
`packages/stage-ui/src/stores/chat/message-sanitizer.ts`
`packages/stage-ui/src/stores/chat/recent-topics.ts`
`packages/stage-ui/src/stores/chat/salience.ts`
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
`apps/stage-web/src/components/DataGui/DualEndRange.vue`
`apps/stage-web/src/components/Devtools/PerformanceOverlay.vue`
`apps/stage-web/src/components/IconAnimation.vue`
`apps/stage-web/src/pages/[...all].vue`
`apps/stage-web/src/pages/devtools/background-gradient-blending.vue`
`apps/stage-web/src/pages/devtools/background-removal.vue`
`apps/stage-web/src/pages/devtools/gesture-circle.vue`
`apps/stage-web/src/pages/devtools/live2d.vue`
`apps/stage-web/src/pages/devtools/model-driver-mediapipe.vue`
`apps/stage-web/src/pages/devtools/performance-playground.vue`
`apps/stage-web/src/pages/devtools/performance-visualizer.vue`
`apps/stage-web/src/pages/devtools/polaroid.vue`
`apps/stage-web/src/pages/devtools/use-magic-keys.vue`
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
`packages/stage-layouts/src/components/Layouts/InteractiveArea/Actions/About.vue`
`packages/stage-layouts/src/components/Layouts/MobileHeader.vue`
`packages/stage-layouts/src/components/Layouts/MobileHeaderLink.vue`
`packages/stage-layouts/src/components/Layouts/MobileInteractiveArea.vue`
`packages/stage-layouts/src/components/Layouts/MobileSessionSwitcherPopover.vue`
`packages/stage-layouts/src/components/Layouts/MobileUtilityPopover.vue`
`packages/stage-layouts/src/components/Layouts/ViewControls/Inputs.vue`
`packages/stage-layouts/src/components/Widgets/ChatArea.vue`
`packages/stage-layouts/src/components/Widgets/ChatContainer.vue`
`packages/stage-layouts/src/components/Widgets/IndicatorMicVolume.vue`
`packages/stage-layouts/src/layouts/default.vue`
`packages/stage-layouts/src/layouts/home.vue`
`packages/stage-layouts/src/layouts/plain.vue`
`packages/stage-layouts/src/layouts/stage.vue`
`packages/stage-pages/src/pages/devtools/beat-sync.vue`
`packages/stage-pages/src/pages/devtools/context-flow/components/context-flow-actions.vue`
`packages/stage-pages/src/pages/devtools/context-flow/components/context-flow-entry-card.vue`
`packages/stage-pages/src/pages/devtools/context-flow/components/context-flow-filters.vue`
`packages/stage-pages/src/pages/devtools/context-flow/components/context-flow-preview.vue`
`packages/stage-pages/src/pages/devtools/context-flow/components/context-flow-spark-notify.vue`
`packages/stage-pages/src/pages/devtools/context-flow/components/context-flow-stream.vue`
`packages/stage-pages/src/pages/devtools/context-flow/index.vue`
`packages/stage-pages/src/pages/devtools/core-ai-lab.vue`
`packages/stage-pages/src/pages/devtools/image.vue`
`packages/stage-pages/src/pages/devtools/markdown-stress.vue`
`packages/stage-pages/src/pages/devtools/orbital-navigation.vue`
`packages/stage-pages/src/pages/devtools/plugin-host.vue`
`packages/stage-pages/src/pages/devtools/providers-transcription-realtime-aliyun-nls.vue`
`packages/stage-pages/src/pages/devtools/vibrant.vue`
`packages/stage-pages/src/pages/devtools/websocket-inspector.vue`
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
`packages/stage-ui/src/components/animations/Replayable.vue`
`packages/stage-ui/src/components/data-pane/color-picker.vue`
`packages/stage-ui/src/components/data-pane/container.vue`
`packages/stage-ui/src/components/data-pane/index.story.vue`
`packages/stage-ui/src/components/data-pane/pane.vue`
`packages/stage-ui/src/components/data-pane/property-color.vue`
`packages/stage-ui/src/components/data-pane/property-number.story.vue`
`packages/stage-ui/src/components/data-pane/property-number.vue`
`packages/stage-ui/src/components/data-pane/property-point.vue`
`packages/stage-ui/src/components/data-pane/property-select.vue`
`packages/stage-ui/src/components/form/checkbox/checkbox.story.vue`
`packages/stage-ui/src/components/form/field/field-checkbox.story.vue`
`packages/stage-ui/src/components/form/field/field-input.story.vue`
`packages/stage-ui/src/components/form/field/field-key-values.story.vue`
`packages/stage-ui/src/components/form/field/field-range.story.vue`
`packages/stage-ui/src/components/form/input/input-file.story.vue`
`packages/stage-ui/src/components/form/input/input-key-value.story.vue`
`packages/stage-ui/src/components/form/input/input.story.vue`
`packages/stage-ui/src/components/form/range/color-hue-range.story.vue`
`packages/stage-ui/src/components/form/range/range.story.vue`
`packages/stage-ui/src/components/form/range/round-range.story.vue`
`packages/stage-ui/src/components/form/select/select.story.vue`
`packages/stage-ui/src/components/form/textarea/basic.story.vue`
`packages/stage-ui/src/components/form/textarea/textarea.story.vue`
`packages/stage-ui/src/components/gadgets/chat-bubble-minimalism.story.vue`
`packages/stage-ui/src/components/gadgets/chat-bubble-minimalism.vue`
`packages/stage-ui/src/components/gadgets/level-meter.story.vue`
`packages/stage-ui/src/components/gadgets/level-meter.vue`
`packages/stage-ui/src/components/gadgets/test-dummy-marker-flat.vue`
`packages/stage-ui/src/components/gadgets/test-dummy-marker.story.vue`
`packages/stage-ui/src/components/gadgets/test-dummy-marker.vue`
`packages/stage-ui/src/components/gadgets/threshold-meter.story.vue`
`packages/stage-ui/src/components/gadgets/threshold-meter.vue`
`packages/stage-ui/src/components/gadgets/time-series-chart.story.vue`
`packages/stage-ui/src/components/gadgets/time-series-chart.vue`
`packages/stage-ui/src/components/graphics/volumed.story.vue`
`packages/stage-ui/src/components/graphics/volumed.vue`
`packages/stage-ui/src/components/layouts/backgrounds/background-gradient-overlay.vue`
`packages/stage-ui/src/components/layouts/callout.story.vue`
`packages/stage-ui/src/components/layouts/page-header.vue`
`packages/stage-ui/src/components/layouts/ripple-grid/index.story.vue`
`packages/stage-ui/src/components/layouts/ripple-grid/index.vue`
`packages/stage-ui/src/components/layouts/section.story.vue`
`packages/stage-ui/src/components/layouts/section.vue`
`packages/stage-ui/src/components/layouts/splitpanes/pane-area.vue`
`packages/stage-ui/src/components/markdown/markdown-renderer.story.vue`
`packages/stage-ui/src/components/markdown/markdown-renderer.vue`
`packages/stage-ui/src/components/menu/character-card.story.vue`
`packages/stage-ui/src/components/menu/character-card.vue`
`packages/stage-ui/src/components/menu/icon-item.story.vue`
`packages/stage-ui/src/components/menu/icon-item.vue`
`packages/stage-ui/src/components/menu/icon-status-item.story.vue`
`packages/stage-ui/src/components/menu/icon-status-item.vue`
`packages/stage-ui/src/components/menu/radio-card-detail.story.vue`
`packages/stage-ui/src/components/menu/radio-card-detail.vue`
`packages/stage-ui/src/components/menu/radio-card-many-select.vue`
`packages/stage-ui/src/components/menu/radio-card-simple.story.vue`
`packages/stage-ui/src/components/menu/radio-card-simple.vue`
`packages/stage-ui/src/components/menu/voice-card-many-select.story.vue`
`packages/stage-ui/src/components/menu/voice-card-many-select.vue`
`packages/stage-ui/src/components/menu/voice-card.story.vue`
`packages/stage-ui/src/components/menu/voice-card.vue`
`packages/stage-ui/src/components/misc/CharacterAvatar.vue`
`packages/stage-ui/src/components/misc/ProcessLifecycleCard.vue`
`packages/stage-ui/src/components/misc/alert.vue`
`packages/stage-ui/src/components/misc/button.story.vue`
`packages/stage-ui/src/components/misc/ccreen.story.vue`
`packages/stage-ui/src/components/misc/double-check-button.story.vue`
`packages/stage-ui/src/components/misc/error-container.vue`
`packages/stage-ui/src/components/misc/profile-switcher-popover.vue`
`packages/stage-ui/src/components/misc/progress.story.vue`
`packages/stage-ui/src/components/misc/select-tab.story.vue`
`packages/stage-ui/src/components/misc/skeleton.story.vue`
`packages/stage-ui/src/components/misc/steppers/steppers.story.vue`
`packages/stage-ui/src/components/misc/steppers/steppers.vue`
`packages/stage-ui/src/components/misc/steps/steps.story.vue`
`packages/stage-ui/src/components/misc/wip.vue`
`packages/stage-ui/src/components/modules/GamingFactorio.vue`
`packages/stage-ui/src/components/modules/MessagingDiscord.vue`
`packages/stage-ui/src/components/modules/MessagingFriends.vue`
`packages/stage-ui/src/components/modules/X.vue`
`packages/stage-ui/src/components/physics/cursor-floating.story.vue`
`packages/stage-ui/src/components/physics/cursor-floating.vue`
`packages/stage-ui/src/components/physics/cursor-momentum.story.vue`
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
`packages/stage-ui/src/components/scenarios/chat/ChatDashboardCard.vue`
`packages/stage-ui/src/components/scenarios/chat/ChatGroundingPopover.vue`
`packages/stage-ui/src/components/scenarios/chat/ChatImagesPopover.vue`
`packages/stage-ui/src/components/scenarios/chat/ChatMemoryPopover.vue`
`packages/stage-ui/src/components/scenarios/chat/ChatSessionModal.vue`
`packages/stage-ui/src/components/scenarios/chat/ChatWorkspaceTerminalPanel.vue`
`packages/stage-ui/src/components/scenarios/chat/ChatWorkspaceWidgetsPanel.vue`
`packages/stage-ui/src/components/scenarios/chat/DirectorNoteBubble.vue`
`packages/stage-ui/src/components/scenarios/chat/JournalMomentModal.vue`
`packages/stage-ui/src/components/scenarios/chat/JournalPreviewModal.vue`
`packages/stage-ui/src/components/scenarios/chat/MusicTrackPreview.vue`
`packages/stage-ui/src/components/scenarios/chat/ProducerChoiceBubble.vue`
`packages/stage-ui/src/components/scenarios/chat/ProducerGuidanceModal.vue`
`packages/stage-ui/src/components/scenarios/chat/ProviderSetupNudge.vue`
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
`packages/stage-ui/src/components/scenarios/dialogs/about.vue`
`packages/stage-ui/src/components/scenarios/dialogs/about/about-dialog.vue`
`packages/stage-ui/src/components/scenarios/dialogs/background-picker/background-picker-dialog.vue`
`packages/stage-ui/src/components/scenarios/dialogs/background-picker/background-picker.vue`
`packages/stage-ui/src/components/scenarios/dialogs/cloudflare/CloudflareConnectDialog.vue`
`packages/stage-ui/src/components/scenarios/dialogs/download/GetNativeAppDialog.vue`
`packages/stage-ui/src/components/scenarios/dialogs/lifetime-memory/LifetimeProvisioningModal.vue`
`packages/stage-ui/src/components/scenarios/dialogs/model-assignment/model-assignment-modal.vue`
`packages/stage-ui/src/components/scenarios/dialogs/model-selector/Live2DReportModal.vue`
`packages/stage-ui/src/components/scenarios/dialogs/model-selector/ModelSelectorCarousel.vue`
`packages/stage-ui/src/components/scenarios/dialogs/model-selector/model-selector-dialog.vue`
`packages/stage-ui/src/components/scenarios/dialogs/model-selector/model-selector.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/onboarding-dialog.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/step-provider-configuration.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/step-start-choice.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/components/companion-bubble.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/components/lock-key-picker.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/components/provider-picker-grid.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/components/stt-test-box.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/onboarding-v2.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/steps/step-0-welcome.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/steps/step-2-consciousness.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/steps/step-3-user-profile.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/steps/step-4-persona.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/steps/step-5-vessel.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/steps/step-7-calibration.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v2/steps/step-cloud-restore.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/art-preview-modal.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/assistant-bubble.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/comfyui-workflow-modal.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/components/companion-bubble.vue`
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
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-screen.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-sensory.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-thinking.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-tools.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-triage.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-vessel.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-vision.vue`
`packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/steps/step-welcome.vue`
`packages/stage-ui/src/components/scenarios/dialogs/stage-background-picker/StageBackgroundDialogPicker.vue`
`packages/stage-ui/src/components/scenarios/dialogs/stage-background-picker/StageBackgroundPicker.vue`
`packages/stage-ui/src/components/scenarios/dialogs/validation-details/provider-validation-details-dialog.vue`
`packages/stage-ui/src/components/scenarios/layout/ControlStrip.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-account-id-input.story.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-account-id-input.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-api-key-input.story.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-api-key-input.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-base-url-input.story.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-base-url-input.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-danger-zone.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-instances-section.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-model-browser.vue`
`packages/stage-ui/src/components/scenarios/providers/provider-validation-alerts.vue`
`packages/stage-ui/src/components/scenarios/providers/selective-sync-panel.vue`
`packages/stage-ui/src/components/scenarios/providers/transcription-playground.vue`
`packages/stage-ui/src/components/scenarios/stickers/sticker-manager.vue`
`packages/stage-ui/src/components/scenarios/stickers/sticker-stack.vue`
`packages/stage-ui/src/components/scenarios/stickers/sticker-upload-dialog.vue`
`packages/stage-ui/src/components/scenarios/stickers/sticker-widget.vue`
`packages/stage-ui/src/components/scenarios/toasters/toaster-pwa-update-ready.story.vue`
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
`packages/stage-ui/src/components/widgets/PoppingSubtitles.web.story.vue`
`packages/stage-ui/src/components/widgets/PoppingSubtitles.web.vue`
`packages/stage-ui/src/components/widgets/poppin-text/PoppinText.web.story.vue`
`packages/stage-ui/src/components/widgets/poppin-text/PoppinText.web.vue`
`packages/stage-ui/src/stores/agentic-intentions.ts`
`packages/stage-ui/src/stores/agentic.ts`
`packages/stage-ui/src/stores/ai/models/vad.ts`
`packages/stage-ui/src/stores/analytics/index.ts`
`packages/stage-ui/src/stores/animadex-wizard.ts`
`packages/stage-ui/src/stores/backup.ts`
`packages/stage-ui/src/stores/character/index.ts`
`packages/stage-ui/src/stores/character/notebook.ts`
`packages/stage-ui/src/stores/character/orchestrator/agents/event-handler-spark-notify/index.ts`
`packages/stage-ui/src/stores/character/orchestrator/index.ts`
`packages/stage-ui/src/stores/character/orchestrator/store.ts`
`packages/stage-ui/src/stores/characters.ts`
`packages/stage-ui/src/stores/companion.ts`
`packages/stage-ui/src/stores/configurator.ts`
`packages/stage-ui/src/stores/dating-sim.ts`
`packages/stage-ui/src/stores/devtools/plugin-host-debug.ts`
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
`packages/stage-ui/src/stores/modules/artistry-autonomous.ts`
`packages/stage-ui/src/stores/modules/artistry-template.ts`
`packages/stage-ui/src/stores/modules/artistry.ts`
`packages/stage-ui/src/stores/modules/cloudflare-auth.ts`
`packages/stage-ui/src/stores/modules/cloudflare.ts`
`packages/stage-ui/src/stores/modules/consciousness.ts`
`packages/stage-ui/src/stores/modules/cors-proxy-worker-script.ts`
`packages/stage-ui/src/stores/modules/discord-outbound.ts`
`packages/stage-ui/src/stores/modules/discord.ts`
`packages/stage-ui/src/stores/modules/gaming-factorio.ts`
`packages/stage-ui/src/stores/modules/gaming-module-factory.ts`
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
`packages/stage-ui/src/stores/plugin-host-capabilities.ts`
`packages/stage-ui/src/stores/presence.ts`
`packages/stage-ui/src/stores/proactivity-telemetry.ts`
`packages/stage-ui/src/stores/proactivity.ts`
`packages/stage-ui/src/stores/stage-widgets.ts`
`packages/stage-ui/src/stores/sync-engine-merge.ts`
`packages/stage-ui/src/stores/sync-engine.ts`
`packages/stage-ui/src/stores/sync-lease.ts`
`packages/stage-ui/src/stores/sync-tombstones.ts`
`packages/stage-ui/src/stores/vhack.ts`
`packages/stage-ui/stories/components/CharacterCardColorControls.vue`
`packages/stage-ui/stories/components/ColorPickerControl.vue`
`packages/stage-ui/stories/components/Colors.story.vue`
`packages/stage-ui/stories/components/ThemeColorsHueControl.vue`
`packages/stage-ui/stories/components/TypographyMono.story.vue`
`packages/stage-ui/stories/components/TypographySans.story.vue`
`packages/ui-loading-screens/playground/src/App.vue`
`packages/ui-loading-screens/playground/src/pages/index.vue`
`packages/ui-loading-screens/playground/src/pages/scifi-circle.vue`
`packages/ui-loading-screens/src/components/LoadingLogoWithBar.vue`
`packages/ui-loading-screens/src/components/LoadingSciFiCircle/CRT.vue`
`packages/ui-loading-screens/src/components/LoadingSciFiCircle/CRTLine.vue`
`packages/ui-loading-screens/src/components/LoadingSciFiCircle/index.vue`
`packages/ui-transitions/playground/src/App.vue`
`packages/ui-transitions/playground/src/components/Buttons.vue`
`packages/ui-transitions/playground/src/pages/index.vue`
`packages/ui-transitions/playground/src/pages/transition-2.vue`
`packages/ui-transitions/playground/src/pages/transition-3.vue`
`packages/ui-transitions/playground/src/pages/transition-4.vue`
`packages/ui-transitions/playground/src/pages/transition-5.vue`
`packages/ui-transitions/playground/src/pages/transition-6.vue`
`packages/ui-transitions/playground/src/pages/transition-7.vue`
`packages/ui-transitions/src/components/ArrowTransition.vue`
`packages/ui-transitions/src/components/BubbleWaveOutTransition.vue`
`packages/ui-transitions/src/components/FantasyFallTransition.vue`
`packages/ui-transitions/src/components/MultipleBlocksRevealTransition.vue`
`packages/ui-transitions/src/components/RectanglesRotateTransition.vue`
`packages/ui-transitions/src/components/SlideTransition.vue`
`packages/ui-transitions/src/components/SlopeSlideTransition.vue`
`packages/ui-transitions/src/components/StageTransitionGroup.vue`
`packages/ui/src/components/animations/animated-height.vue`
`packages/ui/src/components/animations/transition-bidirectional.vue`
`packages/ui/src/components/animations/transition-horizontal.vue`
`packages/ui/src/components/animations/transition-vertical.vue`
`packages/ui/src/components/form/checkbox/checkbox.vue`
`packages/ui/src/components/form/combobox/combobox.vue`
`packages/ui/src/components/form/content-editable/basic-content-editable.vue`
`packages/ui/src/components/form/field/FieldWithEndcap.vue`
`packages/ui/src/components/form/field/field-checkbox.vue`
`packages/ui/src/components/form/field/field-input.vue`
`packages/ui/src/components/form/field/field-key-values.vue`
`packages/ui/src/components/form/field/field-range.vue`
`packages/ui/src/components/form/field/field-select.vue`
`packages/ui/src/components/form/field/field-text-area.vue`
`packages/ui/src/components/form/field/field-values.vue`
`packages/ui/src/components/form/input/basic-input-file.vue`
`packages/ui/src/components/form/input/input-file.vue`
`packages/ui/src/components/form/input/input-key-value.vue`
`packages/ui/src/components/form/input/input.vue`
`packages/ui/src/components/form/radio/radio.vue`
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
`packages/ui/src/components/layouts/skeleton.vue`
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
- Lane rows are pairwise disjoint and exhaustive over the 770-target census
  (union check at spawn: `set(union) == set(blob targets)`, no overlaps).
- misc-purge (446) and settings-purge (233) are large: coordinator should
  split each into ≤40-file worker slices (2–4 files/worker per §11.10 sizing)
  at spawn without changing lane ownership.
- Frozen blob HEAD must equal spawn-time HEAD; a HEAD move touching evidence
  surfaces invalidates the freeze — builder re-runs, new hash = new matrix
  version (§11.11).

## Verification gate (all pass, this build)

1. `providers.get_instance` implemented:true (gateway.rs:990) + full spine
   implemented; `acp.list_agents` implemented:true (gateway.rs:3873);
   0 not-implemented verbs of 85. ✓ (blob `fixtures`)
2. `display-model.list` still missing from the registry. ✓
3. `speech.synthesize` allowlist = 25 ids from core.rs
   `SPEECH_SYNTHESIZE_ALLOWED`. ✓
4. Blob sha256 == sidecar: `5f41e736a492f0523da28e6c6f4037b83895ef092e69fc1281bdf07204aa46d4` (`sha256sum --check` OK). ✓
5. Census: importer keys == targets == slices = 770/770/770;
   blob `git_sha` == `a2e8aae6fd10ea1f8a04fb73c2b321f6136b1335`. ✓
6. Rulings copy 27/27 valid JSON, ids R-001..R-026 exactly once (+R-010a),
   sha256 `a462e8618359ca025e54523ebb125a5d222bb59eb3103cc9a7ab17fc9090d61a` byte-identical to wave3. ✓
7. No repo edits outside `docs/autonomous-parity/wave5-evidence/`. ✓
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
