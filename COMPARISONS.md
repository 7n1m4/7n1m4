# Desktop AI Companions Landscape (2026)
## An Evidence-Backed Architectural Comparison Across 11 Open & Community Runtimes

> **Maintainer Affiliation & Disclosure:**
> This comparison is authored and maintained by the creator of the `dasilva333/airi` fork. It was born out of frustration with superficial marketing checklists (e.g. *"Supports VRM: Yes/No"* or *"Has Memory: Yes/No"*) that conceal fundamental architectural differences—such as whether speech synthesis runs in-process on WebGPU versus requiring an external background server daemon, or whether memory is a flat sliding context window versus a structured temporal hierarchy.
>
> All assessments are anchored in commit-pinned primary source code, local repository checkouts, and runtime logs audited as of **September 2026**. This is a living comparison: **corrections, clarifications, and pull requests from users and maintainers of all featured projects are actively welcomed.**
>
> **Correction (2026-12-16, HEAD `582facb5`):** the "this fork" rows in the panels below were corrected against current source. `crates/anima-speech/src/config.rs` (`TTS_PROVIDER_DEFS`) defines **26** TTS providers: 20 `Ported`, 2 `Partial` (Kokoro local, AWS Polly), and 4 `Unsupported` (virtual-audio-studio, moss-nano-local, pocket-tts-local, ming3-local). Pocket/MOSS are therefore **not** shipped in-process cloning engines, BYOS sync is design-in-progress (see §3, Upstream AIRI), Live2D rendering is a license-gated stub, and there is no Text-to-VRMA diffusion or V-HACK code in the tree. Rows for other projects are unchanged.

---

## 1. Quick Legend & Evaluation Boundaries

- **`✅` Built-in / In-Engine**: Fully integrated into the companion runtime without requiring external server daemons, separate process orchestrators, or third-party paid cloud proxies.
- **`◐` External Service / Cloud / Filter**: Functional capability is present, but relies on an external background service (e.g. local Python HTTP/FastAPI server), third-party cloud API, or secondary conversion filter.
- **`❌` None / Unsupported**: Capability is not implemented, relies on static fixed models without adaptation, or is outside the project's architectural scope.
- **`?` Unverified**: Candidate feature claimed or documented but not independently verified in inspected source checkouts.

---

## 2. The Landscape at a Glance (3 Transposed Panels)

### Panel 1: Voice, Speech & Local Execution

*How does the companion handle speech synthesis, duplex conversation, and local execution?*

| Companion Application | Interrupt Spoken Replies (Barge-in) | Zero-Shot Voice Conditioning | In-Process Offline TTS | Conversational Turn Pacing & Fillers | Speech Integrations (Normalized) | Target-Voice Deployment Scope |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| **AITuberKit** | ◐ WebSocket event abort | ◐ External Server / Cloud | ❌ | ❌ | **10** (VOICEVOX, Aivis, Style-Bert, GSVI, ElevenLabs, OpenAI, Azure, Google, Cartesia) | Local Server Daemon + Cloud API |
| **Amica** | ✅ Silero VAD with abort | ◐ Cloud API Only (ElevenLabs) | ❌ | ❌ | **6 (+1 RVC)** (ElevenLabs, OpenAI, Coqui, Piper, Kokoro, SpeechT5 + RVC filter) | Cloud API + Local Conversion Filter |
| **dasilva333/airi** (This Fork) | ✅ Silero VAD + token flush | ❌ Pocket/MOSS catalogued `Unsupported` in `TTS_PROVIDER_DEFS`; no in-process reference cloning ships | ◐ Kokoro local is `Partial` (in-process ONNX); Pocket/MOSS/Ming3/Virtual Audio Studio are `Unsupported`; remaining engines are server/cloud HTTP providers | ✅ Thinking fillers & asides | **26 defs** (20 Ported, 2 Partial, 4 Unsupported per `crates/anima-speech/src/config.rs`) | Rust daemon + Flutter client; local ONNX (Partial) + local-server + cloud API providers |
| **Komorebi** | ◐ Sequential turn queue | ❌ (Fixed Models) | ❌ | ❌ | **2** (Piper ONNX offline, GPT-SoVITS HTTP client) | Local In-Process Engine (Fixed) |
| **NekoGPT** | ◐ Sequential turn queue | ◐ External Server / Cloud | ❌ | ❌ | **10** (Piper, Kokoro, S2Cpp, OmniVoice, Fish, ElevenLabs, Fish Cloud, Azure, Google, Web Speech) | Local Server Daemon + Cloud API |
| **Open-LLM-VTuber** | ◐ WebSocket VAD interrupt | ◐ External Server / Cloud | ❌ | ❌ | **19** (Azure, Bark, Edge, pyttsx3, CosyVoice 1/2, Melo, XTTS, GPT-SoVITS, Coqui, Fish, MiniMax, Piper, etc.) | Local Server Daemon + Cloud API |
| **Project N.E.K.O.** | ◐ Async break | ◐ External Server / Cloud | ❌ | ❌ | **11** (GPT-SoVITS v3, vLLM-Omni, MiniMax, ElevenLabs, CosyVoice, MIMO, Doubao, Gemini, Grok, StepFun) | Local Server Daemon + Cloud API |
| **Soul of Waifu** | ◐ Python VAD thread | ❌ (Requires RVC Filter) | ❌ | ❌ | **2 (+1 RVC)** (Edge-TTS, Coqui TTS + RVC v2 post-processing filter) | Local Conversion Filter + Cloud TTS |
| **Upstream AIRI** | ✅ Real-time VAD interrupt | ❌ (Fixed Models) | ✅ Kokoro-WebGPU | ❌ | **14** (Web Speech, Kokoro, OpenAI, ElevenLabs, Azure, VOICEVOX, Aivis, Gemini, Apple Speech, Aliyun NLS, etc.) | In-Process WebGPU (Fixed) + Cloud |
| **Utsuwa** | ❌ (Push-to-talk default) | ◐ External Server (OmniVoice) | ❌ | ❌ | **4** (ElevenLabs, OpenAI TTS, local-tts localhost HTTP, OmniVoice local proxy) | Local Server Daemon + Cloud API |
| **VPet** | ❌ (Batch audio playback) | ❌ (Fixed SAPI Models) | ❌ | ❌ | **2 (+RVC Plugins)** (Windows SAPI, Edge-TTS + community modded plugins) | Native OS Engine + Modded Plugins |

---

### Panel 2: Memory Systems, Autonomy & Agency

*How does the companion remember past interactions, perceive the user, and act autonomously?*

| Companion Application | Interactive Memory Studio UI | Temporal Memory Depth | Autonomous Heartbeats | Continuous Screen Vision | Desktop Tool Automation | Data Sovereignty / Cloud Sync |
| :--- | :---: | :--- | :---: | :---: | :---: | :--- |
| **AITuberKit** | ❌ (External Dify UI) | Flat context window / external Dify | ◐ Random chatter loop | ❌ | ❌ Single turn | User-managed local browser storage |
| **Amica** | ❌ (Browser storage inspector) | Flat sliding context window | ◐ Idle secondary gesture timer | ❌ (Manual webcam) | ❌ Single turn | User-managed IndexedDB storage |
| **dasilva333/airi** (This Fork) | ✅ Dedicated 4-Quadrant Hub | 4-Tier Hierarchy (STMM + LTMM + Lifetime + Echoes) | ✅ Ambient proactivity (`NO_REPLY`, nan0 heartbeat) | ✅ Cascaded Salience Gating (OCR/VLM) | ✅ Bounded Tool Loop (maxSteps: 10) + text_journal & MCP | Local daemon SQLite; BYOS user-cloud sync is design-in-progress, not shipped (see §3) |
| **Komorebi** | ❌ | Single-tier SQLite FTS5 store | ◐ `proactive.rs` topic initiator | ✅ `xcap` window/desktop capture | ✅ Rust `tool_loop.rs` + `enigo` automation | 100% Local SQLite files |
| **NekoGPT** | ❌ | 2-Phase SQLite cache with worker sync | ❌ | ❌ | ✅ 4-Step bounded tool loop | Local SQLite databases |
| **Open-LLM-VTuber** | ❌ | Letta (MemGPT) archival daemon | ❌ | ◐ BrowserBase automated browsing | ◐ Supported (Subject to schema bugs) | Local SQLite / Letta daemon state |
| **Project N.E.K.O.** | ✅ Web `/memory` CRUD Table | 5-Layer Cognitive Model (Working, Recent, Facts, etc.) | ◐ Timer-based proactive interrupt | ✅ Desktop screen capture + OCR/VLM | ✅ ZeroMQ agent daemon + computer use | Local SQLite databases (`time_indexed.db`) |
| **Soul of Waifu** | ❌ | Single-tier ChromaDB vector store | ❌ | ❌ | ❌ Single turn | Local ChromaDB vector storage |
| **Upstream AIRI** | ❌ | In-progress daily summaries | ◐ Post-turn AA / Timer | ❌ | ✅ Computer-use MCP service | Account-based cloud sync (remote DB replica) |
| **Utsuwa** | ❌ | Single-tier local vector store | ❌ | ❌ | ❌ Single turn | Manual JSON file import / export |
| **VPet** | ❌ (Save file editing) | Rolling JSON / Tamagotchi state (.lps) | ◐ Tamagotchi hunger/stat alerts | ❌ | ❌ Single turn | Steam Cloud save sync |

---

### Panel 3: Embodiment, Avatars & Modding Ecosystem

*What avatar technologies, visual modifications, and distribution models are supported?*

| Companion Application | Supported Avatar Formats | Dynamic Mid-Stream Actor Switching | Procedural Motion Generation | In-App Texture / Wardrobe Surgery | Primary Distribution & Licensing |
| :--- | :--- | :---: | :---: | :---: | :--- |
| **AITuberKit** | VRM 0.0/1.0, Live2D, MotionPNGTuber | ❌ | ❌ | ❌ | Next.js Web / Custom Source-Available (v2.0+) |
| **Amica** | 3D VRM (0.0 / 1.0) | ❌ | ❌ | ❌ | MIT Open Source · Web / Tauri |
| **Anima** (this fork of `dasilva333/airi`) | VRM 0.0/1.0, Spine 2D, MMD (native, Linux host); Live2D license-gated stub (`docs/design-live2d-legal-gate.md`) | ✅ (`<\|ACTOR\|>` tokens) | ❌ No Text-to-VRMA / text2vrma code in tree; pre-baked VRMA playback only | ❌ No V-HACK texture editor in tree; outfit/model metadata editing only | MIT (Anima code) · Rust daemon (`crates/anima-daemon`) + Flutter desktop/mobile |
| **Komorebi** | Live2D Cubism | ❌ | ❌ | ❌ | Open Source · Tauri 2 / Rust Desktop |
| **NekoGPT** | Live2D Cubism | ❌ | ❌ | ❌ | Commercial Steam Product (`Shinobu`) |
| **Open-LLM-VTuber** | Live2D, VRM | ❌ | ❌ | ❌ | MIT Open Source · Python Backend + Web/Desktop Client |
| **Project N.E.K.O.** | VRM, Live2D, MMD | ❌ | ❌ | ❌ | Free-to-Play Steam Product + Python Core |
| **Soul of Waifu** | Live2D, VRM | ❌ | ❌ | ❌ | Open Source · Bundled RAR Release |
| **Upstream AIRI** | VRM 0.0/1.0, Live2D, Spine, MMD, Tachie / PNGTuber, Godot VRM 0.x | ❌ | ❌ | ❌ | MIT Open Source · Electron Desktop / Web |
| **Utsuwa** | 3D VRM (0.0 / 1.0) | ❌ | ❌ | ❌ | GNU AGPL-3.0 · Tauri Desktop / Web |
| **VPet** | Win32 Sprites, GIF, Spine | ❌ | ❌ | ❌ | Open Source · Steam Workshop Ecosystem |

---

## 3. Contender Strengths & Architectural Trade-offs

Every companion in this ecosystem was built to solve a specific problem. Understanding their design goals helps you pick the right tool for your setup:

### 🐾 VPet (Virtual Pet Simulator)
- **Where it shines:** Unrivaled desktop presence and physics simulation. VPet features true Win32 desktop window physics—gravity, collision, climbing, throwing, and active pet state/hunger simulation. Its Steam Workshop modding community is the largest in the desktop companion space with thousands of user-created sprites and animations.
- **Architectural trade-off:** LLM conversational intelligence and speech are community plugin wrappers layered onto a classic 2D sprite engine, rather than an integrated multimodal cognitive loop.
- **How Anima Approaches This:** VPet delivers classic 2D desktop pet physics; Anima provides an in-app AI character creator that synthesizes custom companion personalities, voice bindings, and story prompts.

### 🦀 Komorebi (Interactive Assistant)
- **Where it shines:** Native Rust efficiency, instant boot times, and minimal memory footprint. Built on Tauri 2, it runs completely offline using local Piper ONNX and llama.cpp. It is the only companion with a local training engine that adapts character personality LoRAs directly from user response feedback.
- **Architectural trade-off:** Embodiment is strictly limited to 2D Live2D avatars, and its tool execution and voice pipelines rely on sequential, single-threaded processing loops.
- **How Anima Approaches This:** Komorebi achieves offline execution by bundling Piper ONNX; Anima's local story is narrower than earlier drafts claimed: Kokoro local is a **Partial** in-process ONNX engine in the Rust daemon, while Pocket-TTS and MOSS are catalogued `Unsupported` in `TTS_PROVIDER_DEFS` and the deleted WebGPU/WASM engines (waves 55–58) no longer ship. Native embodiment covers VRM, Spine, and MMD on Linux; Live2D rendering is a license-gated stub.

### 🎭 Project N.E.K.O.
- **Where it shines:** Desktop OS task automation and database transparency. Features an active web-based CRUD table for direct inspection, search, and deletion of live SQLite memory rows, alongside an agent server for real-time computer use and desktop screen perception.
- **Architectural trade-off:** Requires coordinating a multi-process stack (Steam client, Python environment, background brokers, and local GPT-SoVITS daemons), with voice conditioning dependent on external server processes.
- **How Anima Approaches This:** While N.E.K.O. provides a web table over raw SQLite rows, Anima provides **4 dedicated CRUD management hubs** across each temporal tier (Daily Summaries, Sacred Journal, Lifetime Artifacts, Echoes) with live reactive token telemetry. For desktop perception, Anima deploys a **Cascaded Salience Gate** (lightweight OCR vs. Moondream2 VLM caching) to sample frames only on meaningful display changes rather than continuous raw frame ingestion, backed by a bounded tool-calling loop (`maxSteps: 10`) featuring native `text_journal` semantic RAG, toggleable `image_journal` context management, and per-character MCP tool visibility scoping.

### 🎙️ Open-LLM-VTuber
- **Where it shines:** Unmatched speech-provider breadth. Integrates 19 distinct individual synthesis engines (spanning CosyVoice, MeloTTS, Sherpa-ONNX, XTTS-v2, and Cartesia), making it the premier multi-engine voice testbed for VTuber streaming setups.
- **Architectural trade-off:** Operates as a split-architecture client/server system (Python backend requiring conda/venv environments + separate web/desktop frontend) rather than an integrated standalone companion application.
- **How Anima Approaches This:** Open-LLM-VTuber is a specialized backend voice and streaming router; Anima is an all-in-one standalone companion runtime that pairs 26 catalogued TTS definitions (20 Ported, 2 Partial, 4 Unsupported — Pocket/MOSS cloning engines are Unsupported, not shipped) with conversational turn pacing (thinking fillers and subconscious asides), and dynamic actor voice switching mid-dialogue.

### 🌐 Amica
- **Where it shines:** Clean, focused 3D VRM presentation with zero installation. Amica runs effortlessly in modern web browsers, rendering 3D VRMs with smooth blendshapes, look-at camera tracking, and client-side Silero VAD voice interruption.
- **Architectural trade-off:** Memory is limited to a flat sliding context window, and local speech generation requires configuring external local server daemons or secondary RVC post-processing hops.
- **How Anima Approaches This:** Both projects offer zero-install web runtimes, but Amica deliberately focuses on a streamlined, single-screen avatar chat interface; Anima expands into a complete companion operating environment with multi-tier temporal memory, in-process WebGPU speech synthesis, in-app texture editing, and desktop overlay stages.

### 🛡️ NekoGPT
- **Where it shines:** Industrial-grade concurrency and strict contract boundaries. NekoGPT isolates SQLite database transactions, archive compression, and audio streaming into dedicated background worker threads, preventing event-loop blocking and UI stutter during heavy tasks.
- **Architectural trade-off:** Distributed primarily as a commercial Steam product, focusing on curated 2D Live2D characters rather than user-imported 3D VRM pipelines or open customization.
- **How Anima Approaches This:** NekoGPT prioritizes rock-solid worker thread isolation and commercial stability for curated 2D visual novel-style characters; Anima provides an open, hackable runtime with extensive 3D/2D model custody, procedural motion diffusion, and user-owned cloud synchronization.

### 🍵 Utsuwa
- **Where it shines:** Polished, low-friction desktop installation. Utsuwa offers one of the simplest setup experiences for 3D VRM companions, pairing a clean transparent desktop overlay with a built-in local embedding indexer for conversational memory.
- **Architectural trade-off:** Relies on push-to-talk by default rather than continuous duplex interruption, and voice cloning requires setting up an external HTTP voice daemon.
- **How Anima Approaches This:** Utsuwa focuses on minimal setup; Anima provides a **streamlined onboarding flow** with an automated **2-phase model analysis engine** that reads the imported VRM's blendshape tree, classifies facial expressions, and synthesizes model-tailored acting prompts automatically—delivering deeper avatar custody with zero manual bone or slider mapping.

### 📺 AITuberKit
- **Where it shines:** Built specifically for live streaming and content creation. Features native YouTube live chat scraping, superchat trigger handling, and deep integration with the Japanese speech synthesis ecosystem (VOICEVOX, AivisSpeech, Style-Bert-VITS2).
- **Architectural trade-off:** Recent v2.0+ licensing shifts impose custom commercial restrictions, and long-term memory requires external orchestration through Dify or third-party RAG services.
- **How Anima Approaches This:** AITuberKit is tailored for audience-facing YouTube broadcasting and stream monetization; Anima is designed for 1-on-1 private companion presence, featuring 4-tier local temporal memory, offline WebGPU execution, and permissive open-source licensing (MIT).

### 🌸 Soul of Waifu
- **Where it shines:** Turnkey bundled neural voice conversion. Ships with an integrated RVC v2 pipeline, allowing users to apply custom voice timbre transfer across diverse models without manual audio routing.
- **Architectural trade-off:** Conversational flow is limited to single-turn request loops, and voice customization relies on post-processing audio conversion passes that add latency rather than direct speech parameter control.
- **How Anima Approaches This:** Soul of Waifu uses an external RVC model to resynthesize voice timbre; Anima integrates an in-engine **Audio Effects Studio** that applies real-time modular presets—Cathedral reverberation, Robotic droid comb filtering, ASMR warmth, Retro radio filters, stereo spatial panning, and playback speed/pitch tuning across *all* integrated speech providers—paired with hot-reloaded phonetic string substitution for names and jargon.

### 🌱 Upstream AIRI (`moeru-ai/airi`)
- **Where it shines:** Turnkey commercial setup convenience, diverse embodiment (VRM, Live2D, Spine, MMD, Tachie / PNGTuber, Godot VRM 0.x sidecar), and computer-use MCP automation. Users can enter a payment card via Stripe to access pre-configured hosted cloud models, bypassing the friction of sourcing API keys.
- **Architectural trade-off:** Steers toward a centralized hosted subscription model with prepaid credit proxies and account-based cloud sync, moving away from offline-first local custody toward hosted infrastructure.
- **How Anima Approaches This:** Upstream optimizes for commercial cloud convenience; this fork optimizes for **user-first sovereignty and local execution with portable profiles**. Anima provides support for all 5 senses as local, offline-capable models, paired with:
  - **Live Free-Tier Catalog**: Built-in catalog with quick-add providers, inline connection testing, and model discovery without cloud subscriptions.
  - **Daemon + Flutter runtime**: Build from source with `cargo run -p anima-daemon` and `flutter run` in `apps/flutter` (the deleted Electron/Electrobun installers and root launchers are historical).
  - **BYOS Sovereignty**: Zero online accounts; user-owned storage sync remains a daemon/Flutter design in progress, not a shipped operator service.

### 💫 Anima (`dasilva333/airi`)
- **Where it shines:** Deep multimodal integration, user-first custody, and zero-friction accessibility. The fork's historical WebGPU/WASM speech engines were deleted with the JS toolchain (waves 55–58); the live runtime is the Rust daemon (`crates/anima-daemon`) with the Flutter renderer (`apps/flutter`), daemon-owned memory (`text_journal` semantic RAG + lifetime artifacts + echoes), context-toggleable `image_journal` (preventing prompt pollution), per-character MCP tool scoping, and an Autonomous Visual Director (image generation deprecated/disabled).
- **Trade-off:** The sheer breadth of the runtime creates a steeper initial learning curve and higher configuration surface than single-purpose desktop pets or web-only viewers.

---

## 4. Key Architectural Lessons & Takeaways

1. **"Supports Voice" is Not a Binary Checkbox:**
   - There is a vast difference between:
     - **In-Process WebGPU/WASM TTS** (zero Python, zero external daemons, executes entirely within the client application).
     - **Local Server Daemons** (requires running Python FastAPI / PyTorch servers on separate ports).
     - **Audio-to-Audio Timbre Conversion (RVC)** (an optional secondary vocoding filter that alters pitch and timbre after TTS completes).
2. **"Supports VRM / Live2D" Goes Far Beyond File Loading:**
   - Evaluating avatar support purely on whether a `.vrm` or `.model3.json` loads misses what the companion actually *does* with that body:
     - **Viewport Looping vs. Reactive Agency:** A static transparent window playing looped idle animations differs vastly from dynamic blendshape emotion parsing, tactile touch reactions, and head-following physics.
     - **Fixed Clips vs. Generative Motion:** Pre-baked animation playback limits expression; runtime procedural motion generation (Text-to-VRMA) allows companions to synthesize novel physical actions on the fly.
     - **In-App Custody vs. External DCC Dependency:** Whether users can toggle wardrobes, switch actors mid-dialogue, or modify textures in-engine directly, versus needing external Blender or Unity pipelines for basic changes.
3. **"Duplex Voice" Requires Software Barge-In:**
   - Desktop companions using Silero VAD achieve software-driven barge-in interruption by cutting audio output buffers and aborting LLM token streams. No desktop companion currently implements hardware acoustic echo cancellation (AEC); quiet environments or headset audio remain essential.
4. **Memory Depth is About Temporal Hierarchy:**
   - Raw vector search over a flat chat log inevitably causes context bloat and contradictory recall. Meaningful continuity requires segmenting short-term daily episodic rollups (STMM), immutable narrative journals (LTMM), and lifetime relational bonds.

---

## 5. How to Contribute Corrections

If you are a user or maintainer of any featured companion and notice:
- A new version or release that introduces in-process speech or updated memory models
- An unlisted speech provider adapter or audio engine
- A discrepancy in how your architecture is classified

Please open an issue or pull request referencing the relevant source files. We will gladly review the code, verify the behavior, and update both this guide and the underlying forensic dossier.
