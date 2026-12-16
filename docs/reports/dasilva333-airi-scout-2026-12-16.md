# `dasilva333/airi` scout — 2026-12-16

Read-only reference research for Anima's Rust-daemon + Flutter engineering wave. No application code, git configuration, commits, builds, or tests were changed/run. All GitHub inspection used **`gh api` only**; local inspection used the existing integration audit and live source. Excluded systems are inventoried only in the **Retired / Intentionally Excluded** table below and are not port candidates.

## Snapshot, provenance, and confidence

| Item | Observed result |
|---|---|
| Fork | [`dasilva333/airi`](https://github.com/dasilva333/airi), public, MIT, not archived; GitHub identifies `moeru-ai/airi` as parent/source |
| Default branch | `main`, **`33825324aa8705f5040da035ae57c33a32b90919`**, pushed 2026-12-15 17:06:21 UTC |
| Comparison snapshot | `moeru-ai/airi:main`, **`be16cb8ef013d887d34982732fb15bf41672a80f`**; previous local audit used `d01230b`, so these are different pinned observations |
| Branches / recent history | 36 branch heads enumerated; latest 50 commits inspected. Branch inventory and commit summaries are in the JSON cache |
| Recursive trees | Fork: 7,726 entries / 6,369 blobs; comparison: 8,466 entries / 6,898 blobs; **neither response truncated** |
| Same-path blob comparison | 4,728 fork-only paths, 948 changed blobs, 693 identical blobs; 5,257 comparison-only paths |
| Actual fork sources opened | 58 files, through `repos/dasilva333/airi/contents/<path>?ref=<pinned SHA>` |
| GitHub compare | Both `repos/moeru-ai/airi/compare/main...dasilva333:main` and the reverse-repository, SHA-pinned comparison returned **HTTP 404: “No common ancestor”** |
| Deliverable cache | `/home/vi/.cache/7n1m4/trackb-w1/dasilva333-scout.json` |

**These are snapshot deltas, not an ahead/behind count or an attributable commit range.** A path absent from today's `moeru-ai` tree may have been moved, deleted, or independently rewritten there; it is not proof that the fork invented the feature. The cache preserves complete same-path blob inventories, branch heads, recent commit summaries, and source hashes so future scouts can distinguish actual changes from renamed packages. Large fork-only directories include checked-in PostgreSQL data, assets, experiments, and documentation; they are not thousands of user-facing features.

The fork's `README.md:58-106` and `docs/project-major-features-added.md` provide a useful feature index but sometimes overstate current upstream differences or runtime completeness. The concrete implementations below take precedence. Local status is based on live source plus `docs/reports/upstream-integration-audit-2026-12-16.md`, including its **A1–A19 resolved** and Wave-4 corrections, not just that document's older issue descriptions. Research is not a runtime certification.

## Executive findings

1. **B1–B4 have real fork reference code.** The useful sources are renderer-specific lip-sync, `pipelines-audio`, native-format animation managers, and `composables/queues.ts` plus `llm-marker-parser.ts`.
2. **Tachie is not in this fork.** The complete fork tree has **zero `tachie` or `sprite` paths**; its own `README.md:74` marks Tachie unavailable. Current `moeru-ai/airi` contains `packages/stage-ui-tachie`. Do not invent a fork Tachie specification.
3. **Some A20 “upstream consumers” are themselves incomplete.** The fork's saved `vfxMappings` are not used by `ThreeScene.vue`, which reads `DEFAULT_VFX_MAPPINGS`; `defaultEnabled` is declared/saved but not consumed by the inspected outfit runtime. `VisionSettings.contextWindow` is also not read by its chat-routing implementation. Port the working behavior, not the misleading controls.
4. **Dynamic hue is a 10-second CSS hue cycle**, not mood analysis, a clock-of-day palette, or Material seed extraction.
5. **Onboarding finish is broader than the local implementation but is not an atomic reference.** It writes several stores independently, catches many errors, creates/activates the card and initial conversation, then marks completion. Preserve Anima's stronger daemon-owned transaction rather than copying that sequence.

## Section A — Non-Cloudflare features / fixes and local disposition

Legend: **Ported** = working equivalent substrate/caller, not identical UI; **Partial** = persisted/model/core subset or missing runtime seam; **Missing** = no equivalent production path found in the live source/audit; **Excluded** = architectural retirement rather than backlog. Broader rows below are feature-family triage, not a claim that every fork experimental module is production-reachable.

### A1. Already ported or substantially represented

| Fork feature family / reference | Current Rust + Flutter counterpart | Disposition |
|---|---|---|
| Portable cards, typed extensions, metadata; `stores/modules/airi-card.ts`, `types/card.schema.ts`, `packages/ccc` | `crates/anima-core/src/cards.rs`, daemon `cards.*`, Flutter `features/cards/cards_screen.dart` | **Ported core**; JSON/PNG import and CRUD exist. Do not call export/download, bundled assets, or every editor tab full parity |
| Provider accounts, direct provider/model selection, per-card generation, tool allowlists; `stores/providers.ts`, `stores/modules/airi-card.ts` | `anima-llm`, `anima-store`, `anima-daemon/src/core.rs`, `anima-core/src/chat.rs`, Flutter providers/cards | **Ported core**; earlier multi-instance/tool-gating defects are resolved in the local audit. Engine rows do not prove local execution support |
| Sessions, universes, journal, STMM, echo-chip CRUD, scoped retrieval; `stores/chat/session-store.ts`, `memory-short-term.ts`, `memory-text-journal.ts`, `echo-chips.ts` | `anima-store`, `anima-core/src/memory/`, daemon verbs, Flutter memory/chat screens | **Ported core**; lifetime synthesis/entity-ledger/dream automation and the fork's complete ranking/UI behavior are not established by this |
| MCP tools and management; `stores/mcp-tool-bridge.ts`, `services/mcp/` | `anima-mcp`, daemon `mcp.*`, Flutter `mcp_config_screen.dart` | **Ported core**; secret resolution, headers/cwd, Add/Delete, action gate, and chat admission are resolved locally. Curated one-click installers are a separate missing UI capability |
| Gemini Live and streaming transcription; `stores/modules/live-session.ts`, hearing stores | daemon `live_relay.rs`, `stt_session.rs`, Flutter relay/STT controllers | **Ported equivalents**, with different device ownership; daemon synthesizes/transcribes, Flutter captures/plays |
| Speech intents, UST, voice-profile data, thinking fillers; `stores/speech-runtime.ts`, pacing libraries | Flutter `speech_intent_queue.dart`, `ust_transform.dart`, pacing controllers; `anima-speech` | **Ported subset**; intent cancellation exists, but not the fork's incremental text/audio scheduling or complete DSP studio |
| Scenes, captions, control-strip configuration, model metadata editors | Flutter stage/caption/scene/model-customizer screens and daemon settings/cards | **Ported UI/storage subset**; live metadata/precision speech timing remain A20/B-series work |
| Desktop awareness/proactivity inputs | `anima-a11y`, daemon `screen.rs`/awareness observers and heartbeat/prompt code | **Partial equivalent**, not the fork's four-phase image-attention pipeline. AT-SPI metadata and image analysis must remain distinct |

### A2. Partially ported / missing non-retired capabilities

| Feature / exact fork source family | Status and concrete missing local behavior | Recommendation |
|---|---|---|
| Five-vowel visemes — `stage-ui-three/src/composables/vrm/lip-sync.ts`, MMD equivalent | **Partial:** local `vrm/lipsync.rs` and native MMD drive one `aa`/`あ` weight only | **B1:** real vowel analysis + five bounded weights, synchronized to played PCM; specification below |
| Sentence streaming, concurrent synthesis, ordered playback — `pipelines-audio/src/processors/tts-chunker.ts`, `speech-pipeline.ts` | **Missing:** `apps/flutter/lib/main.dart:216-295` accumulates the whole turn before opening speech | **B2:** incremental literal/special stream; bounded synth workers; ordered device queue and abort/generation ownership |
| Named motions, imported `.vrma`, one-shot return-to-idle — VRM component, MMD/Spine managers | **Missing:** local backend/channel has no named-motion operation; native motion/vfx cues currently record metadata rather than play a clip | **B3:** renderer registry + explicit motion API, crossfade, cancellation and finish behavior; no facial-morph fallback |
| Full ACT JSON/short forms, actor switches, delays, stickers — `composables/queues.ts`, `llm-marker-parser.ts` | **Partial:** local `events.rs` handles bounded short-form emotion/motion/vfx; display stripping exists but is not dispatch | **B4:** daemon parsing/authorization + ordered client playback dispatch; preserve raw transcript |
| Saved outfits/capability labels/VFX — customizer, `model-capabilities.ts`, `airi-card.ts`, `ThreeScene.vue` | **Partial:** local metadata editor has no renderer readers; fork also has specific inert fields | **A20:** two outfit mechanisms, label/raw-key resolver, usable policy, explicit native mesh/expression operations; see B6 |
| VLM direct/forward routing + witness — `stores/modules/vision.ts`, `stores/chat.ts`, vision orchestrator | **Partial:** local settings round-trip but normal image handling and `vision.describe` ignore the section | **A20:** daemon consumes provider/model/strategy/prompts/options; retain existing image/timeout/trust bounds. No automatic screen-image collection implied |
| Dating preferences / runtime — `stores/dating-sim.ts`, `DatingSimOverlay.vue` | **Partial:** Rust evaluator/narrative and Flutter play screen exist; settings are not consumed | **A20:** daemon owns rule/timer/context/mode behavior; Flutter owns presentation toggles. Do not port inert fork booleans as invented mechanics |
| Dynamic hue and locale — `stores/settings/theme.ts`, `general.ts`, app roots | **Partial:** local static seed and EN-only root; saved hueDynamic/language do nothing at runtime | Implement hue locally in Flutter without persisting animation ticks. Locale needs real ARBs or an honest EN-only surface; see B6 |
| Onboarding V3 complete finish — `useStarterCardCommit.ts` | **Partial:** local starter commit uses names/provider/model/card and completion flags, dropping voice/vision/hearing/pacing settings | Extend the single daemon transaction to the chosen non-retired settings/card fields, rather than add client-sequenced writes |
| Multi-actor/concept presentation — `airi-card.ts`, `ControlStripHost.vue` | **Partial:** local cue actor filtering exists; no speech-timed model/voice switch for `<|ACTOR:id|>` or concept stack | Reuse B2/B4 timing and card ownership; do not make the UI a competing state writer |
| Audio Studio effects; local MOSS/Pocket/Ming engines — `composables/audio/audio-effects.ts`, inference adapters | **Partial/Missing:** local UST/profile storage is not reverb/EQ/pitch DSP; `anima-speech/src/config.rs` explicitly marks these three embedded engines unsupported | Native engine work is separate from provider admission; no web worker/ONNX-WebGPU transplant or fabricated audio |
| Text-to-motion/FlowMDM, motion choreography, beat synchronization — `stores/modules/text-to-motion.ts`, `packages/motion-choreography`, `stage-shared/src/beat-sync` | **Missing:** no local generator/choreography consumer found; card fields and onboarding copy are not engines | Design-needed, after B3. Treat bundled motion assets and model weights as separate license/provenance decisions |
| Custom motion palettes, random idle cycles, pointer gaze, tactile interaction, orbit, advanced lighting/VFX | **Missing/Partial:** local continuous idle/blink and transforms do not expose these APIs | Select individually on demand; preserve existing renderer availability/license gates |
| AnimaDex/WD14 collection tagging, AI field generation, comprehensive model selector | **Partial/Missing:** local card wizard/model list is not dataset-guided creation, local tag inference, batch curation, or arbitrary field generation | Optional product work; validate a production caller before porting experimental assets/adapters |
| Lifetime consolidation, entity ledger, dream/reflective automation, neural/Nan0 packages | **Missing/Partial:** local memory pillars and lifetime prompt formatting are not these engines | Source-present candidates only; no blanket “unported engine” certification. Trace an actual consumer before adoption |
| Producer Lite/Producer+, multi-bubble cadence, sentence highlights, studio monitor/world bible | **Partial/Missing:** local suggestions/chat shell/captions cover only subsets | Separate useful behavior from old window/layout implementation; source-range/highlight contracts can reuse B2 |
| Texture/atlas editing, skin/wardrobe discovery, export of edited models | **Missing:** current customizer edits supplied metadata, not model binaries or textures | Independent native-asset feature; requires format-specific validation and license-preserving exports |
| Additional import formats, DSP/chemistry/math verbalizers, plugin host ecosystem | **Missing/Partial** per existing local audit; not made present by MCP/ACP | Defer unless a current workflow requires them; reuse existing daemon ownership and wire goldens |

### A3. Recent fork fixes worth distinguishing from new features

The recent-commit cache records exact SHA/date/messages. These are **reference candidates, not unverified claims of local regressions**:

- `3a180253` — stabilize ZIP expression names and remove a dead channel-gateway. Inspect only format normalization relevant to native import; no retired gateway revival.
- `5cbda040` — project MCP image blocks into image URL content parts. Relevant to multimodal tool results; not proof that Anima's current tool-content projection is broken.
- `2c763d3c` — avoid MCP redispatch after tool failure. Relevant regression scenario for the daemon tool loop.
- `4d536af8` — return an empty voice list when OpenRouter models lack `supported_voices`, allowing free-form voice IDs. Relevant UI/catalog semantics, independent of engine implementation.
- `78aa268d` — deduplicate missing-key reports and wire main-process i18n. The locale semantics transfer; Electron process hooks do not.
- `3bd20229`, `4bed06b3`, `395f313e`, `4ead5606` — attention phases, Pocket/MOSS segment streaming, and beat-sync UI/clip integration. These expand optional non-retired runtime families; they are not all covered by the older `moeru-ai` audit.
- Recent updater cancellation, Vite security/dev-bind, asar native-sensor resolution, and Vue teardown fixes are host-specific. Apply the security/lifecycle principle only where there is an analogous Rust/Flutter path, not the JavaScript patch itself.

## Section B — Exact fork reference specs for the active wave

All links below pin the fork snapshot `33825324aa8705f5040da035ae57c33a32b90919`. Paths are relative to **`dasilva333/airi`**, not locally present JavaScript packages.

### B1. Viseme lip-sync: analyzer, projection, caps, smoothing

Sources: [VRM `lip-sync.ts:13-126`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/stage-ui-three/src/composables/vrm/lip-sync.ts#L13-L126), [MMD `lip-sync.ts:23-147`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/stage-ui-mmd/src/composables/mmd/lip-sync.ts#L23-L147), `packages/stage-ui-mmd/src/constants/morphs.ts:38-43`, `packages/model-driver-lipsync/src/live2d/index.ts:71-155`.

- **Analyzer:** `createWLipSyncNode(audioContext, profile)` is a `wlipsync` AudioWorklet, not an RMS-to-vowel heuristic. The fork stores calibration data in `packages/stage-ui-three/src/assets/lip-sync-profile.json`, the MMD asset, and `packages/model-driver-lipsync/src/shared/wlipsync/profile.json`. Opened VRM/shared profiles specify **16,000 Hz**, **1,024 samples**, **12 MFCC coefficients**, `mfccDataCount:12`, **30 mel-filterbank channels**, `useStandardization:false`, `compareMethod:2`, and 12 named calibration entries. The embedded `jsonPath` is historical author metadata, not a runtime dependency.
- **Raw alphabet:** `A,E,I,O,U,S`; project to five vowels by `S → I`. For each vowel take the **maximum**, not sum, of contributing `rawWeight × amp`, where `amp = min(volume × 0.9, 1)^0.7`.
- **Top-two gate:** iterate `A,E,I,O,U`, selecting strongest and runner-up with strict `>` comparisons. Other targets are zero. Winner target is `min(0.7, winnerValue)`; runner is `min(0.35, runnerValue × 0.6)`.
- **Silence:** `amp < 0.04` OR strongest projected weight `< 0.05`; update `lastActiveAt` only for non-silent samples. If more than **160 ms** since activity, force zero targets.
- **Frame smoothing:** for each vowel, `alpha = 1 − exp(−rate × dtSeconds)`, with **attack 50/s**, **release 30/s**; `state += (target − state) × alpha`. Output is **zero if state ≤0.01, otherwise state ×0.7**. Thus the steady-state output winner is capped at **0.49**, runner **0.245**; do not accidentally omit the final gain or apply it twice.
- **VRM mapping:** `A→aa`, `E→ee`, `I→ih`, `O→oh`, `U→ou`.
- **MMD mapping:** `A→vowelA (あ/a/A)`, `I→vowelI (い/i/I)`, `U→vowelU (う/u/U)`, `E→vowelE (え/e/E)`, `O→vowelO (お/o/O)`. The source requires updating after the VMD helper so live mouth weights win over VMD mouth keys.
- **Live2D is different:** per-vowel cap 0.7 with the same amplitude curve, mouth-open = maximum vowel, raw update interval **40 ms**, linear elapsed/window smoothing **120 ms**. It is not the VRM top-two algorithm.

**Native adaptation:** keep calibration/analyzer and smoothing as separate components; five arbitrary values fabricated from RMS are not parity. Feed from the audio actually being played, preserve generation/actor/sequence ownership, and close/reset the mouth on cancel/end. Local anchors: `crates/anima-render/src/vrm/lipsync.rs`, `vrm_native/mod.rs:352-358`, `mmd_native/mod.rs:1613-1625`, Flutter `speech/` PCM tap/controller, `features/stage/model_backend.dart`. A five-weight frame needs an explicit Dart→channel→C ABI→Rust contract change, not reuse of the single-float setter under a new meaning.

### B2. Streaming sentence-chunked TTS

Sources: [`packages/pipelines-audio/src/processors/tts-chunker.ts`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/pipelines-audio/src/processors/tts-chunker.ts), [`speech-pipeline.ts`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/pipelines-audio/src/speech-pipeline.ts), `processors/lead-coordinator.ts`, `managers/playback-manager.ts`, and `packages/stage-ui/src/components/scenes/ControlStripHost.vue:1596-1757,2113-2200`.

**Boundary rules (`tts-chunker.ts:9-18,62-296`):**

- Input is a streaming grapheme iterator (`clustr.readGraphemeClusters`); word counting uses `Intl.Segmenter(undefined,{granularity:'word'})` and `isWordLike`, not ASCII whitespace. Defaults: **`boost=1`, `minimumWords=4`, `maximumWords=40`**.
- Hard punctuation: **`.。?？!！…⋯～~` plus LF, tab, CR**. Soft: **`,，、–—:：;；《》「」`**. CRLF is normalized to LF for boundary decisions, while original source offsets retain two UTF-16 units.
- A hard/flush boundary emits the accumulated non-empty speakable chunk. Soft punctuation may emit only while `yieldCount < boost` and words ≥4. Subsequent chunks wait for hard punctuation or a limit cut.
- Decimal/thousands punctuation between digits is retained (`3.14`, `1,000`). Three successive periods may normalize to `…`; raw offsets still account for three periods. This is not a complete abbreviation/URL tokenizer.
- Emergency limit logic is checked **at punctuation**, not every word: if an existing chunk has >4 words and adding the pending buffer would exceed 40, yield the existing chunk first; preserve the pending buffer and its punctuation once. A long punctuation-free sentence can exceed 40 words. Do not describe 40 as a hard maximum.
- Internal flush sentinel **U+200B**; ordered-special sentinel **U+2063**. A special flushes preceding literal text, then emits an empty special at that exact boundary. Sentinels add no source offset. End-of-stream flushes remaining text.
- Chunks carry `[start,end)` offsets in the **literal-only input's UTF-16 coordinates**, trimmed to the original text span. Normalized/UST text must not be used to index persisted raw text.
- Speakability checks reject punctuation-only chunks. The emitter additionally requires `Intl.Segmenter` word-like content; despite the first check's emoji-inclusive comment, emoji-only chunks can be dropped by that second check. Preserve intended user-visible behavior explicitly rather than copy contradictory comments.

**Handoff and execution:**

- `createTtsSegmentStream` turns literal/special/flush tokens into segments with stream/intent/segment IDs, actor ID, source offsets, and timestamp. `<|ACTOR:...|>` updates the actor for subsequent segments.
- `speech-pipeline.ts:151-171` permits **five concurrent TTS requests**, not four. A promise chain keeps segment scheduling in input order even when synthesis completes out of order. Optional `ttsStream` yields PCM/audio pieces before a segment finishes; buffered pieces may be concatenated before device scheduling.
- Special segments call the TTS hook for prefetch/voice side effects and schedule a **no-audio playback item** in order. `ControlStripHost.vue:1809-1821` dispatches the special at playback end; parser-level actor observation must not prematurely change the visible model. Its source comment at `:741-743` warns against reprocessing raw messages and dispatching every marker twice.
- Optional lead coordinator: first slice immediately; later batching flushes on lead <**1.5 s**, **3 sentences**, **45 words**, special/actor boundary, or stream end; checks lead every **150 ms**. CJK concatenation inserts no separator after Japanese/CJK characters; other joins insert one space. This transform is conditional, not a universally active chunker rule.
- Intent defaults to queue; pending order is priority-descending then creation-time-ascending. Replace cancels active; interrupt preempts only at ≥active priority. Cancel aborts synthesis, closes its token stream, and stops playback by intent. Stop-all aborts every intent, clears pending, and stops all device playback. Host additionally stops on new message, generation stop, and session switch.
- Playback manager defaults to one voice and queued overflow, with optional reject/steal-oldest/steal-lowest-priority policies and owner caps. These are distinct from synthesis concurrency.

**Adaptation:** Flutter should receive/segment deltas before terminal, but keep Rust as synthesis/provider authority and Flutter as playback owner. Reuse the existing abort/generation fixes; don't copy upstream's unguarded active-intent cleanup or duplicate-ID map semantics. A minimal correct port needs tested split-grapheme/marker boundaries, CJK punctuation, decimals/ellipsis, no duplicated punctuation, out-of-order synth completion, special ordering, cancel during synth/device playback, and session isolation. No new web worker, browser bus, or second persisted settings owner is needed.

### B3. Named motion, crossfade, and `.vrma`

Sources: [`stage-ui-three/src/composables/vrm/loader.ts:11-23`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/stage-ui-three/src/composables/vrm/loader.ts#L11-L23), [`animation.ts:18-88`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/stage-ui-three/src/composables/vrm/animation.ts#L18-L88), [`components/Model/VRMModel.vue:296-549`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/stage-ui-three/src/components/Model/VRMModel.vue#L296-L549), MMD/Spine `composables/*/animation-manager.ts`, `packages/motion-driver-magic/src/crossfade.ts`.

- **Loader/retargeting:** singleton Three `GLTFLoader`, registers both `VRMLoaderPlugin` and `VRMAnimationLoaderPlugin`; load `.vrma`, take `gltf.userData.vrmAnimations[0]`, then `createVRMAnimationClip(animation,vrm)`. The fork delegates VRMA extension decoding/retargeting to `@pixiv/three-vrm-animation`; it does **not** contain a native retargeting implementation to copy.
- **Hip anchoring:** locate normalized hips `.position` vector track; subtract first animated hips minus the model's initial hip world position from **every vector position track**. Cache the resulting clip by URL.
- **Expression ownership:** VRM playback filters clip tracks whose names contain `blendShapes` or `expressions` before caching/playing. Mouth/emotion/blink are separate live owners. VRMA can encode expressions, but this renderer intentionally discards those tracks for body playback.
- **Idle/cycle:** base idle is `LoopRepeat`; a cycle of one clip repeats; multiple idle clips play `LoopOnce`, clamp at finish, advance outside the mixer callback stack. Base/cycle crossfade **0.8 s**, `crossFadeFrom(previous,0.8,true)`; the `true` enables Three's warp behavior.
- **Named transient:** resolve key through custom animation catalog; `custom-vrma:<id>` is an accepted identifier. Loop is `options.loop ?? key.includes('#loop')`; strip `#loop` before lookup. Default fade **0.5 s**, overrideable; `timeScale` defaults to 1. One-shots clamp, then return to idle/cycle on their own finish. `stop`/`__STOP__`/empty key fades active motion **0.3 s** and restores base.
- **MMD:** `registerClip(name,clip)` registry; `playAction(name,{loop:false,crossfade:0.4})`; reset weight 1, fade in new/fade out previous, one-shot finish returns to idle. Idle/cycle setters use the same **0.4 s** default. Unknown name returns false. Local PMX/VMD parsing is useful substrate; its current companion-idle loop is not named-motion parity. The fork's physics setup is not part of this port.
- **Spine:** idle loops on track 0, one-shot emotion/motion on track 1, then clear track 1 to an empty animation using configured `mixDuration`. Resolver tries exact, case-insensitive exact, contains, then reverse-contains. Do not confuse this intentional track layering with VRM's replacement mixer.
- **Separate procedural crossfade:** `motion-driver-magic/src/crossfade.ts` takes a **frame count**, not seconds. Require equal sample rate/frame width; round/clamp frameCount ≥0; both generators advance through the blend; `w=t²(3−2t)` and componentwise lerp, target state retained. This smoothstep utility is **not** the Three/MMD clip fade curve or a global duration standard.
- **Authoring schema:** `packages/stage-ui/src/utils/vrmaSchema.ts` / `vrmaBuilder.ts`: `{name,duration,loop,tracks:{bone:[{t,r:[EulerDegreesX,Y,Z]}]},hips?:[{t,p:[x,y,z]}],expressions?:{preset:[{t,w}]}}`. Builder emits glTF 2 GLB with `VRMC_vrm_animation` specVersion `1.0`, humanoid bone-node map, LINEAR rotation quaternion/hips translation samplers, and expression-preset node translations `[clamp(w,0,1),0,0]`. That builder's output is separate from the renderer's expression-track filtering.

**Native adaptation:** add a named-motion seam through `ModelBackend` → method channel → plugin → C ABI → Rust renderer, with registry/format errors and explicit loop/fade/timeScale. Use shortest-path quaternion interpolation for skeleton rotations and explicit ownership masks for mouth/blink/emotion. Maintain separate idle/performance state rather than drive motion names through `setEmotion`. Local anchors: `model_backend.dart`, `method_channel_backend.dart`, `model_stage_runtime.dart`, native VRM/MMD drivers; current `set_emotion` methods deliberately do not animate motion/vfx.

### B4. Full actual ACT grammar and dispatch

Sources: [`packages/stage-ui/src/composables/llm-marker-parser.ts:78-205`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/stage-ui/src/composables/llm-marker-parser.ts#L78-L205), [`queues.ts:12-287`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/stage-ui/src/composables/queues.ts#L12-L287), `components/scenes/ControlStripHost.vue:375-590,918-940,1809-1821`.

**There is no `llm-streaming-control/.../parsers/act.ts` package in this fork tree.** Its executable grammar is:

| Family | Accepted syntax and behavior |
|---|---|
| ACT envelope | Case-insensitive `<\|ACT ...\|>` or `<\|ACT:...\|>`; legacy plain `>` accepted; tokenizer also normalizes `\|}`. Parse full JSON, then brace-wrapped JSON, then a short key/value fallback |
| Emotion JSON | `<\|ACT:{"emotion":{"name":"happy","intensity":0.8,"duration":3},"duration":4}\|>`; object duration overrides global; string emotion gives intensity 1. Canonical emotion names lowercased; custom names retain case for filenames |
| Motion / VFX JSON | `{"motion":"peace_sign","vfx":"magic","duration":4}`; `aura` aliases `vfx`; each becomes a kind-tagged payload; duplicate names suppressed. Duration seconds are number or parseable nonnegative string |
| Short form | `<\|ACT:emotion="happy",motion="wave",intensity="0.8",duration="3"\|>`; regex accepts `:` or `=`, quoted/unquoted values. Intensity defaults to 1 and clamps 0..1; short-form intensity applies to parsed tags |
| Pause | `<\|DELAY:0.5\|>` / legacy `>`; values **<50 mean seconds**, values **≥50 mean milliseconds**, cap **10,000 ms**, nonpositive→0. Delays are a separate marker, not an ACT `pause` field |
| Actor | `<\|ACTOR:hero_1\|>` / legacy `>`; identifier `[\w-]+`. Parser tracks identity; model/voice activation occurs at the ordered audio boundary, not as soon as streamed text arrives |
| Sticker | `<\|STICKER:{"id":"x","surface":"both","weight":0.5,"pos":"center"}\|>` or bare/key-value attributes; defaults surface `chat`, weight `0.5`, position `random`; weight clamps **0.1..1**, positions `topLeft/topRight/bottomLeft/bottomRight/random/center` |
| Outfit / camera / chained `call` / arbitrary ACT keys | **Not dispatched by this parser.** The extracted ACT categories are only `emotion`, `motion`, `vfx`/`aura`. Outfit operations are separate UI/store APIs. Camera/render controls are separate systems. A JSON `call` chain must not be advertised as supported from this fork |

Tokenizer carries split tag openers/closers and avoids splitting UTF-16 surrogate pairs. It recognizes escaped open `<{'|'}>`-style source delimiters via its exact constants (`ESCAPED_TAG_OPEN="<{'|'}"`, `ESCAPED_TAG_CLOSE="{'|'}>"`), separates literal and special streams, and forwards an unfinished final marker as a special rather than literal speech. Display-only `response-categoriser.ts:153-158` strips markers; raw transcript is retained for future model context.

Dispatch serializes delay/emotion/actor/sticker events. VRM checks named animation options first, otherwise explicit motion may invoke the optional motion-generation feature; expression fallback is not a universal kind-safe specification. Live2D uses expression/motion mappings; Spine supports variant/skin selection and one-shot animation; MMD resolves VMD names then morph mappings. These host-specific fallbacks are not a reason to reintroduce local motion→face bugs.

**Rate limits:** `queues.ts` and the inspected `emotionsQueue` have no generic ACT cooldown or token-per-second limiter. Delay cap is the 10 s safety limit. `vrm/expression.ts:125-140` has a **5 s log-dedup window**, not an execution throttle. Autonomous cue generation and vision attention have their own policies; do not mislabel them an ACT grammar limit.

**Local delta:** `crates/anima-daemon/src/events.rs:29,96-193` has a 256-byte incomplete-marker tail, identifier-shaped ≤32-byte tags, short-form-only parse, default intensity **0.7**, duration ≤60 s, and actor field routing. Flutter `chat_message_display.dart` strips for display only. Keep the existing bounded parser/authorization discipline when extending grammar; preserve duration/session fields across the cue wire and schedule stage effects with speech, rather than publish every action immediately at inference time. Never turn marker JSON into unrestricted tool execution.

### B5. Tachie 2D sprite stage — no fork implementation

**Verified absent at the pinned fork SHA:** no `packages/stage-ui-tachie`, no Tachie/sprite source paths, no Tachie renderer enum. `dasilva333/airi/README.md:74` explicitly compares its lack of Tachie with `moeru-ai/airi`.

Consequently there is **no fork asset schema, expression/outfit/layer-sprite structure, breathing/bob/blink/lip-sync algorithm, or positioning contract to extract**. Current `moeru-ai/airi` has `packages/stage-ui-tachie/src/components/scenes/tachie/{canvas,model}.vue`, its store, and archive utilities; these are comparison-tree paths, **not fork specifications inspected for this report**. If B5 remains authorized, use a separately pinned `moeru-ai` source inspection/design; do not infer all requested animations from the word “Tachie”. Local `ModelKind` in `apps/flutter/lib/ui/model_stage.dart:25-31` likewise has only none/VRM/Live2D/MMD/Spine.

### B6. A20 exact settings and metadata consumers

#### Saved outfits, usable/labels, and VFX keyword bindings

Sources: `packages/stage-ui/src/libs/character/model-capabilities.ts:3-107`, `expression-noise-gate.ts`, [`stores/modules/airi-card.ts:123-131,1761-1806`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/stage-ui/src/stores/modules/airi-card.ts#L1761-L1806), `components/scenarios/settings/model-settings/ModelCustomizer.vue:232-253,308-321,634-690,793-843`, `packages/stage-ui-three/src/components/ThreeScene.vue:261-294`.

- **Capability row:** `{rawKey:string,label:string,usable:boolean}`. Builders deduplicate/sort keys; expression classification filters low-level ARKit, viseme, eye/blink, neutral and wardrobe noise; motions default usable. Customizer filtering/counts use `usable`; labels map raw keys to human/model names. `airi-card.ts:1133-1138` projects renamed expressions to runtime maps; `ControlStripHost.vue:437-478` resolves motion labels. **Usable is not a universal renderer execution deny gate in these consumers.** Define its local authoring/allowlist meaning explicitly.
- **Two outfit mechanisms share a schema:** `{id,name,icon?,tag?,meshes?:string[],type?:'base'|'overlay',expressions?:Record<string,number>,defaultEnabled?:boolean}`. Model-level mesh slots are capped at **8**, require name + selected meshes, persist `defaultEnabled:true`, and preview by hiding/showing named meshes via `modelStore.setMeshesVisibility`. Card-level `applyOutfit` changes expression weights: overlays toggle off when every weight differs by <**0.05** from target; bases clear other base outfits' expression channels then apply selected weights. Do not collapse mesh visibility and expression outfits into one bool.
- **`defaultEnabled` caveat:** present in interface, presets, saved slot builder and schema, but no reader found in the inspected executable application path; the card outfit application does not consult it. It is not proof of automatic initial outfit restoration. Anima must deliberately implement the desired initial-state contract or label it metadata-only.
- **VFX defaults:** fire=`angry,anger,rage,furious,fire,burn`; electric=`excited,focused,spark,electric,shocked,energetic`; magic=`magic,mystic,arcane,wonder,spell,curious,think`; verdant=`peaceful,calm,verdant,nature,healed,relax`.
- Customizer adds trimmed lowercase deduplicated keywords and persists `vfxMappings`. **But `ThreeScene.vue:272-274` loops over the constant `DEFAULT_VFX_MAPPINGS`, not the saved model mappings.** Matching is exact lowercased keyword equality and first match; direct archetype names trigger immediately. Default aura duration **4 s**; explicit VFX events may supply duration. This is a fork bug/gap, not a ready consumer to transplant. Shader/material implementation is not a native renderer substitute.

**Local A20:** Flutter `model_customizer_screen.dart` and Rust settings/cards preserve these fields, but `features/stage`/native drivers do not consume them. Implement active model/card resolution, label→raw key translation, initial outfit application, mesh/expression updates, and saved VFX mapping resolution before claiming runtime parity. Keep unsupported shader effects visibly unsupported rather than accepting a cue and recording it silently.

#### `theme.hueDynamic`

Sources: [`stores/settings/theme.ts:5-53`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/stage-ui/src/stores/settings/theme.ts#L5-L53), `apps/stage-web/src/App.vue:87-100,223-242`, `apps/stage-tamagotchi/src/renderer/App.vue:571-584,728-747`.

Static hue default **220.44°**, chroma multiplier **1**, clamped **0..2** by its setter. `getHueFrom(color)` uses Culori's **OKLCH** converter. Effective chroma is `(0.18 + cos(hue×π/180)×0.04)×multiplier`. App watchers set CSS variables `--chromatic-hue`, `--chromatic-chroma-multiplier`, `--chromatic-chroma`. Selecting a static color disables dynamic mode; selected-swatch tolerance is <1.5° or >358.5° wraparound.

Dynamic mode toggles root class `dynamic-hue`; a registered numeric CSS custom property animates **0→360 linearly every 10 seconds forever**. This is UI animation, **not mood-driven, not wall-clock/time-of-day, and not Material seed extraction**. The static chroma watcher does not itself recalculate on every CSS animation tick. Local `apps/flutter/lib/theme/app_theme.dart:24-52` instead feeds an HSL approximation into `ColorScheme.fromSeed` and ignores the saved dynamic flag. Adapt with a lifecycle/reduced-motion-aware Flutter animation and a defined seed conversion; never persist hue on every frame or add a daemon timer for UI color.

#### `general.language`

Sources: `stores/settings/general.ts:7-64`, `apps/stage-web/src/App.vue:80-84`, `apps/stage-tamagotchi/src/renderer/App.vue:216-223`.

Read `settings/language`, else browser language, then remap: `zh/zh-CN→zh-Hans`, `zh-TW/zh-HK→zh-Hant`; en-US/GB/AU→en; es-ES/MX/AR→es; ru-RU→ru; fr-FR→fr; ja-JP→ja; supported bare tags preserved. Reject unsupported tags by falling back to **en**. Mount initializes the persisted store; reactive language change updates Vue i18n, document `lang`, and desktop main-process locale via IPC.

Local `apps/flutter/lib/app.dart:158` hardcodes supported locales to EN and does not consume `general.language`; only `app_en.arb` exists. A settings reader cannot create translations. Preserve the current EN-only product decision unless explicitly reopened, or ship actual ARBs/generated delegates plus BCP-47 resolution before offering other locales.

#### `VisionSettings` — real consumers and inert field

Sources: `stores/modules/vision.ts:20-42,126-195`; `stores/chat.ts:529-611,722-743,1888-1891`; `stores/modules/vision/orchestrator.ts:481-558`.

| Field | Actual fork runtime |
|---|---|
| `strategy` (`direct` default / `forward`) | Image attachments + selected provider/model trigger dedicated VLM routing |
| `activeProvider`, `activeModel` | Resolve the actual vision provider/model independently of consciousness; used by chat and external VLM attention tier |
| `activeAdvanced` (`{}`) | VLM request overrides; external attention tier can use faculty defaults first |
| `promptShim` / fork store `promptShimDirect` | Added to direct VLM user input; direct mode replaces chat provider/model and disables tools |
| `promptShimForward` | First VLM hop describes images; response becomes text grounding for ordinary LLM. Images removed before second hop, including on error, avoiding duplicate direct inference |
| `contextWindow` (`1`) | **Stored but not read by the inspected chat runtime**; forward hop instead takes last **6 non-system messages** plus system and current image message. Do not claim a working image-count setting |
| `witnessEnabled` (`false`), `witnessPrompt` | Guard proactive screenshot ingestion; actual snapshot **640×360**, not OCR-grade capture |
| `respectSchedule` (`true`) | Non-forced capture checks active card heartbeat start/end schedule |

Witness background throttle is **2 minutes minus a 10-second drift allowance**; force/manual path still has **15 s** debounce and bypasses schedule. The broader orchestrator has a separate **3 unsolicited promotions/hour** and **60 s hysteresis cooldown**; these are not `VisionSettings` fields or ACT throttles. Local `crates/anima-core/src/settings.rs:1525-1587` mirrors all ten fields, while `gateway.rs` `vision.describe` and chat attachment description currently use other provider/prompt resolution. Implement daemon readers with explicit opt-in image capture boundaries; keep AT-SPI text metadata independent.

#### `DatingSimSettings` — working and inert controls

Sources: [`stores/dating-sim.ts:51-63,111-127,168-190,359-372`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/stage-ui/src/stores/dating-sim.ts#L51-L63), `components/scenes/DatingSimOverlay.vue:82-90,110-113,325,362,430`.

| Fields/defaults | Actual consumer |
|---|---|
| `intimacyGating:true`, `branchingChoices:true` | Declared/editor-facing; no enforcing runtime consumer found in the inspected store/overlay. Do not invent gating/branch mechanics from the names |
| `autoTicks:true`, `lightningRounds:false` | Countdown decremented by animation-frame elapsed seconds only when both true and Timer>0; timeout clears choices and sets subtitle `...` |
| `inlineCaption:true` | Overlay dialogue visibility and bottom offset (280px with active dialogue/caption, otherwise 40px) |
| `contextDepth:6` | Last N user/assistant messages passed to choice generation |
| `gameMode:'goal_driven'` | Goal-driven vs open-ended initial choices, HUD, action costs and encounter selection |
| `showChoiceWeights:false` | Choice score annotations only |
| `maxScore:15`, `maxTurns:18` | Goal-driven game-over if positive score≥cap, negative score≥cap, or turns≥cap |
| `sceneryRoute:'inherit'` | Resolve from card artistry spawn mode; `bg→background`; explicit `bg_widget` falls back to background when autonomous image generation is off |

Only six are localStorage-backed in this store: context depth, mode, weight visibility, score cap, turn cap, scenery route; the first five controls are ordinary refs. Local Rust persists all eleven, but gateway narrative resolution and Flutter screen do not consume them (`settings.rs:2155-2210`, gateway `dating_sim.generate_narrative`). Port deterministic mechanics to Rust, render-only toggles to Flutter, and retain current character/universe ownership and bounded narrative context. Retired image/window behavior is not required to make basic dating preferences honest.

#### Onboarding V3 finish: exactly what is written

Sources: [`useStarterCardCommit.ts:618-905`](https://github.com/dasilva333/airi/blob/33825324aa8705f5040da035ae57c33a32b90919/packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/composables/useStarterCardCommit.ts#L618-L905), `steps/step-finale.vue:571-600`, `quick-start.vue:1069-1152`, `steps/step-appearance.vue:17-50,285,309`.

This fork has Pinia/localStorage stores, **not** Anima daemon section writes. Corresponding local sections are:

| Finish mutation | Target in Anima terms |
|---|---|
| Persist nonempty user name/description/prompt | `user-profile` |
| Save named voice profile with provider/model/voice, pitch/rate, effects defaults and UST rules; select virtual profile provider/model/ID when speech module enabled | `speech` plus card `voice_profiles` and `modules.speech` |
| Vision module enabled: provider/model/strategy/direct shim/forward shim | `vision` |
| Hearing module enabled: selected transcription provider/model | `hearing` |
| Curated expression mappings: merge labels by rawKey, set usable true, add missing rows | Active `stage-model.catalog` row |
| Compile character, per-card consciousness/provider/model, modules, cue allowlist, acting/pacing, heartbeats and tool directives | Card document, **not** a global consciousness/pacing settings write |
| Add card; activate card; disable stage for no-model archetype; seed initial session/system/greeting with raw markers retained | Cards/active-card selection/stage-model + sessions/messages |
| Mark setup complete | `onboarding` completion flags |

Additional non-port finish behavior is listed only in the exclusion table. **Language, dark mode and accent selection are written immediately by `step-appearance.vue`; they are not replayed by the finish function.** Pacing preset is compiled into card `airi.acting.pacing`: enabled when speech enabled and preset≠disabled; snappy→`snappy`, deep→`deep_cot`, otherwise balanced; dynamic asides/semantic extractor depend on tier-2 toggle. It is not copied wholesale to global speech settings.

The fork comments call this atomic, but the function performs separate store writes with warning-only catches, followed by card/session/completion changes. Anima's `apps/flutter/lib/features/onboarding/use_starter_card_commit.dart:53-74` and daemon `onboarding_commit_starter` already provide stronger card+flags atomicity; extend that single daemon operation and transaction to the chosen settings/profile/activation/session writes instead of regressing it into a client-side best-effort sequence.

## Retired / Intentionally Excluded

**Nothing in this table is recommended for porting.** It is an exclusion inventory, not deferred work.

| Retired/excluded area found in fork | Exact paths / evidence | Disposition |
|---|---|---|
| Cloudflare edge Worker deployment, inference and KV memory | `apps/stage-edge/{wrangler.json.example,src/index.ts,src/deployer/,src/inference/llm.ts,src/memory/kv.ts}`, `scripts/inspect-kv.ts` | Explicitly excluded; do not port Worker/KV runtime or deployment |
| Durable Object Discord and embassy hosts | `apps/stage-edge-discord-do/{wrangler.json,src/discord-host-do.ts}`, `apps/stage-edge/src/{discord/discord-host-do.ts,embassy/embassy-do.ts}` | Explicitly excluded; no remote host or DO substitute |
| Edge updater Worker / KV metrics | `apps/stage-edge-updates/{wrangler.json,src/index.ts}`; recent `b5417198` | Explicitly excluded, including updater storage/metrics infrastructure |
| Cloudflare account/auth, Workers AI, CORS Worker | `packages/stage-ui/src/stores/modules/{cloudflare.ts,cloudflare-auth.ts,cors-proxy-worker-script.ts}`; fork README provider list | Explicitly excluded. Do not recommend retaining provider integrations just because they are not storage |
| R2/S3/BYOS backup and remote settings/card/provider sync | `packages/stage-ui/src/stores/{backup.ts,sync-engine.ts,sync-engine-merge.ts,sync-lease.ts,sync-tombstones.ts}`, `packages/stage-pages/src/pages/settings/modules/cloud-sync.vue`, `docs/project-byos-cloud-sync.md` | Explicitly retired under local §0; no tombstone/outbox/lease sync port or replacement |
| Remote identity/restore and onboarding sync enrollment | `useStarterCardCommit.ts:26,33,774-788,883-895`; fork major-feature index onboarding restore entries | Excluded from finish-commit scope and recommendations; only local profiles/settings/card/session behavior is relevant |
| Worker deployment configs / hosted web frontend plumbing | `apps/stage-web/wrangler.toml`, deployment workflows/configuration | Excluded alongside retired web renderer; no D1/R2/KV/Worker infrastructure requirement may enter native wave |
| D1 specifically | No path-name proof of a dedicated D1 package; no D1 implementation was opened or certified | Excluded regardless of presence. Do not infer runtime use merely from the platform family |
| Vue/WebGL/Electron/Capacitor host machinery | `apps/stage-web`, `stage-tamagotchi`, `stage-pocket`, browser workers/OPFS/BroadcastChannel | Renderer/host implementation intentionally retired locally. Useful pure algorithms must be re-expressed in Rust/Flutter, not restore the stack |
| Live2D DSL interpreter and bundled proprietary runtime assumptions | `packages/live2d-runtime`, Live2D interpreter paths and gimmick/choice integrations | Local DSL retirement and user-fetched Cubism Core gate remain. No automatic Core download/bundling |
| Artistry image-generation/director/window widgets, Discord bot runtime, MMD Ammo physics | Fork artistry/producer UI, Discord host integration, MMD helper physics | Existing local retirements/non-goals; not new parity regressions. Do not revive as side effects of outfit, dating, ACT, or motion ports |

## Concrete engineering handoff

1. **B1:** real analyzer + five-vowel contract + native maps; deterministic cap/silence/smoothing and cancel-close cases. Runtime ownership stays split: Rust state/synthesis, Flutter played-audio timing.
2. **B2:** replace terminal-only accumulation with incremental speech segments, preserve literal-source offsets, add bounded concurrent synthesis and ordered playback. Keep abort/generation identity guards that already fixed local races.
3. **B3:** add named-motion registry/API and format-aware fade/idle restoration, then `.vrma` loading. Do not substitute procedural smoothstep for clip fades or import the fork's physics host.
4. **B4:** parse the actual fork grammar, whitelist recognized actions, dispatch by ordered playback boundaries, preserve raw transcript and avoid double dispatch. Outfit/camera/chained-call semantics require an explicit new contract, not a claimed upstream port.
5. **A20:** implement the truthful runtime readers above; saved VFX overrides/default outfit behavior need deliberate fixes because the fork does not finish those paths either. Extend onboarding atomically and separate locale product policy from a settings-reader change.
6. **B5:** no fork lane to dispatch. Use separately authorized/pinned `moeru-ai` Tachie research if wanted.

**Verification performed:** read-only GitHub metadata/branches/recent commits, two failed compare attempts with recorded errors, complete recursive-tree blob comparison, 58 actual fork source reads, local source/audit cross-reference. **Not performed:** application tests, builds, lint/format, device/visual/audio verification, branch merges, runtime execution, or application edits. Suggested regression scenarios above are handoff specifications, not passing test claims. Upstream MIT attribution and any asset/model-specific licenses must accompany any later authorized port.
