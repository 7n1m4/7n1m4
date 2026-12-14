# AI Producer Subsystem & Intimacy Engine — RETIRED (wave58)

> **RETIRED (wave58, 2026-12-14):** the Producer Lite/Producer+ Whisperbox UI and its intimacy engine lived in the deleted Vue/TS tree; no producer/intimacy surface exists in the live Flutter app (`apps/flutter/lib/features/` — `producer` matches are chat-feed plumbing only) or the Rust daemon. Dating-sim state, where present, is the Flutter `dating_sim` feature over daemon state. Body below retained as history only.

![AI Producer Directives in Live Chat](/showcase/producer-directives-live-chat.avif)

The **AI Producer Subsystem** is a dual-track cognitive director that transforms passive chatting into dynamic, interactive storytelling. Acting as an intelligent backstage prompter, it generates context-aware user suggestions, branching choices, and emotional directives in real time.

---

## Producer Lite: Instant Stateless Suggestions

![Producer Directives in Live Chat](/showcase/producer-directives-live-chat.avif)

Operating with zero configuration or complex database setup, **Producer Lite** works immediately on any character session:
- **Quick-Suggest Magic Wand**: Analyzes the latest turns and suggests three contextual replies matching your conversational persona.
- **Stage Suggestions**: Interactive suggestions can float directly on the Actor Stage alongside the character for immersive, hands-free interaction.
- **Sequential TTS Playback**: Audition multiple suggested dialogue paths aloud before choosing which line to speak.

---

## Producer+ & The Intimacy Engine

![Producer Prompt & Configuration Modal](/showcase/producer-prompt-modal.avif)

For rich roleplay and visual novel scenarios, **Producer+** orchestrates branching narratives tied to relationship dynamics:
- **Intimacy & Tension Tracking**: Dynamically computes `intimacyChange`, `tensionChange`, and character `moodState` based on conversational choices.
- **Dating Sim Presets**: Amagami-style turn pacing, storyline goals, and branching encounter paths.
- **Producer Directives**: Allows users to whisper hidden narrative instructions to the character mid-conversation without breaking immersion.

---

## Key Capabilities

- **Producer Lite**: Lightweight, zero-config suggestions generated purely from local conversation context.
- **Stage WhisperDock**: Floating vocal suggestions and controls rendered on the transparent actor stage.
- **Intimacy & Tension Variables**: Dynamic numerical tracking of relationship milestones.
- **Branching Encounter Presets**: Integrated Dating Sim storyline goals and scenario conditions.
- **Cache-Aligned Prompting**: Optimized prompt structures maximizing LLM KV-cache reuse.
- **Producer Directives**: Backstage whisper directives steering character actions in real time.
