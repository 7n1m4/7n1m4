# Project Specialized Skills: Authoring Rules and Catalog

Skills under `.agents/skills/<skill-name>/SKILL.md` provide domain procedures, source anchors, pitfalls, and verification. Use [Rosetta Stone](./rosetta-stone.md) to locate a subsystem and this catalog to select its guide.

## 1. Authoring and semantic routing

### Description contract

Descriptions are routing metadata. Write compact task verbs, domain nouns, concrete failure symptoms, and identifiers users actually mention. Fragments and omitted articles are fine when meaning survives. Preserve negation, ownership, and technical names. Do not invent abbreviations or mangle grammar when it saves nothing.

- Name the skill's owned task first. Add distinguishing technologies only when they help selection.
- Add a short exclusion or peer redirect for a real overlapping scope. Avoid listing every neighbor.
- Remove generic phrases such as “comprehensive guidelines,” “use when working with,” and repeated claims of expertise. No mandatory opening formula.
- Aim for roughly 20–50 words where useful, not a minimum or a fixed compression quota. Keep necessary discriminators even when longer.
- Use valid YAML and folded `description: >-` for descriptions containing colons or multiple lines. Match `name` to the directory.
- Keep body procedures and path inventories out of the description unless a path is itself a useful query term.

Example:

```yaml
---
name: airi-speech-runtime
description: >-
  Trace Flutter speech intent priority, playback order, interruption, replacement
  and cancellation through the local PCM player. Use airi-audio-pipeline for
  synthesis and airi-conversational-pacing for thinking phrases.
---
```

Harnesses differ in discovery, semantic matching, and loading. A description supports selection; it does not guarantee automatic loading or a particular tool such as `view_file`.

### Body contract

1. Inspect current source and relevant docs before authoring. Record exact repository-relative paths and stable symbol anchors; avoid line numbers as the only locator.
2. Define owned behavior and overlap boundaries. Link peers for their procedures instead of duplicating them.
3. Explain load-bearing invariants: identity/scope, ordering, persistence, cancellation, failure handling, or resource cleanup where relevant. Include observed pitfalls, not generic warnings.
4. Distinguish implemented behavior from proposals, historical failure logs, and planned UI. When they disagree, source wins; document the mismatch rather than prescribing obsolete behavior.
5. Give task-relevant verification with real existing commands/tests and observable outcomes. Every code-owning domain skill's Verification section MUST lead with Red→Green TDD first (failing scoped test → minimal fix → green), cite real verified domain test commands/anchors, and link `airi-code-testing-hygiene` (for the diff-coverage/floor ratchet) instead of duplicating boilerplate. Do not claim runtime behavior was tested by validating Markdown.
6. Keep entry points concise. For dense surfaces, add task-specific `references/*.md` and a selector table; load only relevant references. Link references directly from SKILL.md.
7. Create another discoverable skill only for an independently useful query scope. File length alone does not justify competing top-level skills.
8. Follow repository AGENTS.md and existing user authorization. Do not manufacture extra approval steps or mandatory delegation in skill instructions.

### Review before publishing

- Validate frontmatter, directory/name agreement, local reference links, and referenced source paths.
- Compare neighboring descriptions against realistic queries, including ambiguous and negative cases. Record expected ownership; do not report a model-routing benchmark unless actually run.
- Verify the body supports its description. An excluded task must not remain a primary SOP inside the skill.
- Update this catalog and the relevant Rosetta entry when adding/renaming skills. The directories are the authoritative inventory; keep the catalog one-to-one.
- Review the diff for unrelated behavioral prescriptions and stale duplicated procedures.

## 2. Choosing a guide

The Rust daemon owns application state and business logic. Flutter provides the desktop and mobile UI. Start with the symptom, then follow the first point where the observed result diverges from the expected one. For a wire issue, distinguish connection setup, a single request and reply, and subsequent event delivery.

- [Startup, daemon connections and tools](#startup-daemon-connections-and-tools)
- [Chat, prompts and providers](#chat-prompts-and-providers)
- [Local data, sessions and memory](#local-data-sessions-and-memory)
- [First run, cards and characters](#first-run-cards-and-characters)
- [Stage, speech and sensing](#stage-speech-and-sensing)
- [Settings, interface and engineering](#settings-interface-and-engineering)

For an identifier from an older design or a deleted web client, see [Retired topics](#retired-topics). For ambiguous symptoms, see [routing examples](#routing-examples).

## 3. Domain skill catalog

Flutter library paths below are relative to `apps/flutter/lib/`. Other paths start at the repository root. A bare filename alongside a path shares its directory.

### Startup, daemon connections and tools

| Guide | When to use it and where to start |
| --- | --- |
| [airi-app-entry-wiring](../.agents/skills/airi-app-entry-wiring/SKILL.md) | Trace startup from `crates/anima-daemon/src/main.rs` and `apps/flutter/lib/main.dart` to `navigation/navigation_shell.dart`. Start here when the app never reaches the expected screen. |
| [airi-gateway-websocket-protocol](../.agents/skills/airi-gateway-websocket-protocol/SKILL.md) | Diagnose connection setup and session failures in `crates/anima-channel/src/server.rs`, `session.rs` and `ws.rs`. Once connected, follow the action or subscription below. |
| [airi-daemon-rpc](../.agents/skills/airi-daemon-rpc/SKILL.md) | Change a request, reply or error across `crates/anima-channel/src/wire.rs`, `crates/anima-daemon/src/gateway.rs` and `daemon_client/rpc.dart` (`RpcRequest.toJson`). Check both sides against the shared wire fixtures. |
| [airi-daemon-events](../.agents/skills/airi-daemon-events/SKILL.md) | Trace `event.subscribe`, `EventBus` and bounded per-connection `EventLane` queues in `crates/anima-channel/src/event_bus.rs` through `crates/anima-daemon/src/events.rs` to `features/chat/chat_screen.dart` token handling. |
| [airi-acp-integration](../.agents/skills/airi-acp-integration/SKILL.md) | Handle agent sessions and pending permission decisions in `crates/anima-acp/src/client.rs`, `permission.rs` and `features/modules/acp_status_screen.dart`. |
| [airi-mcp-integration](../.agents/skills/airi-mcp-integration/SKILL.md) | Configure external tool servers and trace discovery or calls in `crates/anima-mcp/src/registry.rs` and `features/modules/mcp_config_screen.dart`. Check chat exposure separately. |
| [airi-tool-registry-builtin-tools](../.agents/skills/airi-tool-registry-builtin-tools/SKILL.md) | Trace tool registration and execution in `crates/anima-core/src/tool_bridge.rs`. Check the calling surface before assuming a listed tool is available there. |
| [airi-discord-integration](../.agents/skills/airi-discord-integration/SKILL.md) | Debug the Discord stub surface: daemon `discord.*` flag verbs, `settings/discord`, and `features/modules/discord_settings_patch.dart` / modules editor. The former `anima-discord` crate engine is retired; a saved setting alone cannot establish delivery. |

### Chat, prompts and providers

| Guide | When to use it and where to start |
| --- | --- |
| [airi-desktop-chatbox](../.agents/skills/airi-desktop-chatbox/SKILL.md) | Edit Flutter chat navigation, drafts, message rendering or scrolling in `features/chat/chat_composer_controller.dart` and `features/chat/chat_screen.dart`. Use the guide’s focused references for each surface. |
| [airi-interaction-pipelines](../.agents/skills/airi-interaction-pipelines/SKILL.md) | Follow a turn from typed or transcribed input through `crates/anima-core/src/chat.rs` to `features/chat/chat_screen.dart` (`_acceptTokenFrame` dedup; the former feed/`chat_transport.dart` seam retired). Start here for reconnects or Stop across layers. |
| [airi-prompt-builder-engine](../.agents/skills/airi-prompt-builder-engine/SKILL.md) | Inspect system context, ordering and truncation in `crates/anima-core/src/chat.rs` and `grounding.rs` (`assemble`, `GroundingBudget`). Use retrieval for missing search candidates. |
| [airi-llm-dispatch-gateway](../.agents/skills/airi-llm-dispatch-gateway/SKILL.md) | Trace provider request serialization, streaming responses and tool calls in `crates/anima-llm/src/` and `crates/anima-core/src/chat.rs` after prompt assembly. |
| [airi-local-inference-engines](../.agents/skills/airi-local-inference-engines/SKILL.md) | Check native model loading and execution in `crates/anima-local-llm/`, `crates/anima-stt/`, `crates/anima-speech/` and Flutter `speech/`. Verify the selected engine on the target platform. |
| [airi-provider-core-registry](../.agents/skills/airi-provider-core-registry/SKILL.md) | Compare backend definitions in `crates/anima-core/src/providers.rs` with `crates/anima-llm/src/registry.rs` and `crates/anima-daemon/src/provider_validation.rs`. Confirm each capability against a client. |
| [airi-provider-store-instances](../.agents/skills/airi-provider-store-instances/SKILL.md) | Trace saved provider identities, selection and configuration in `crates/anima-core/src/providers.rs`, `settings.rs` and `features/providers/providers_engine.dart`. |
| [airi-provider-ui-pages](../.agents/skills/airi-provider-ui-pages/SKILL.md) | Fix account forms, pickers and connection feedback in `features/providers/providers_screen.dart` and `features/settings/audio_llm_settings_screen.dart`. Follow persisted selection in the instance guide. |

### Local data, sessions and memory

| Guide | When to use it and where to start |
| --- | --- |
| [airi-data-persistence](../.agents/skills/airi-data-persistence/SKILL.md) | Locate durable records and read/write boundaries in `crates/anima-store/src/lib.rs` and `crates/anima-daemon/src/core.rs`. Use the vault guide for moving a backup. |
| [airi-binary-safety](../.agents/skills/airi-binary-safety/SKILL.md) | Trace asset bytes across `crates/anima-core/src/vault.rs` and `features/stage/model_asset_resolver.dart` when an import or load loses data. (The former channel `asset.rs` DTOs retired in w7380 Ra.) |
| [airi-vault-backup](../.agents/skills/airi-vault-backup/SKILL.md) | Follow local export selection and restore through `features/data/data_screen.dart`, `features/data/daemon_vault_ports.dart` and `crates/anima-core/src/vault.rs`. Remote sync is outside this flow. |
| [airi-memory-systems](../.agents/skills/airi-memory-systems/SKILL.md) | Start with `crates/anima-core/src/sessions.rs`, `grounding.rs` and `crates/anima-core/src/memory/` when the record type, scope or route into the prompt is unclear. |
| [airi-memory-chat-sessions](../.agents/skills/airi-memory-chat-sessions/SKILL.md) | Trace conversation identity, history and session changes between `crates/anima-core/src/sessions.rs` and `features/sessions/sessions_screen.dart`. |
| [airi-memory-text-journal](../.agents/skills/airi-memory-text-journal/SKILL.md) | Check scoped entry writes, reads and explicit deletion in `crates/anima-core/src/memory/journal.rs` and `crates/anima-daemon/src/gateway.rs`. |
| [airi-memory-short-term](../.agents/skills/airi-memory-short-term/SKILL.md) | Investigate daily short-term memory records and upserts in `crates/anima-core/src/memory/short_term.rs` and `crates/anima-channel/tests/interaction_stmm_trace.rs`. |
| [airi-memory-echo-chips](../.agents/skills/airi-memory-echo-chips/SKILL.md) | Trace chip records and display from `crates/anima-core/src/memory/echo.rs` to `features/memory/memory_screen.dart`. Check for a producer before assuming automatic synthesis. |
| [airi-memory-event-log](../.agents/skills/airi-memory-event-log/SKILL.md) | Investigate recorded activity, append and clear in `crates/anima-core/src/event_log.rs`. Use daemon events for live subscription delivery. |
| [airi-memory-retrieval-engine](../.agents/skills/airi-memory-retrieval-engine/SKILL.md) | Diagnose missing or misranked results in `crates/anima-core/src/memory/retrieval.rs` and `embedding.rs`. Inspect grounding separately if the result was returned. |
| [airi-memory-ui-pages](../.agents/skills/airi-memory-ui-pages/SKILL.md) | Fix memory lists, scope controls and signal settings in `features/memory/memory_screen.dart` and `features/settings/memory_signals_screen.dart`. Use the record-specific guide for stored values. |

### First run, cards and characters

| Guide | When to use it and where to start |
| --- | --- |
| [airi-onboarding-v3](../.agents/skills/airi-onboarding-v3/SKILL.md) | Trace `features/onboarding/first_run_gate.dart`, draft state and starter-card commit against `features/onboarding/onboarding_rules.dart` (the former Rust mirror in `crates/anima-core/src/onboarding_rules.rs` retired in w7409). |
| [airi-card-manager-hub](../.agents/skills/airi-card-manager-hub/SKILL.md) | Investigate library selection, file import and metadata display in `features/cards/cards_screen.dart`. Use the schema guide for interchange failures. |
| [airi-card-editor-wizard](../.agents/skills/airi-card-editor-wizard/SKILL.md) | Trace editable fields and save behavior from `features/cards/cards_screen.dart` to `crates/anima-core/src/cards.rs`. The guide covers the current editor without assuming the former wizard layout. |
| [airi-card-schema](../.agents/skills/airi-card-schema/SKILL.md) | Inspect card payloads, import/export and field preservation in `crates/anima-core/src/cards.rs` and `crates/anima-channel/src/wire.rs`. |
| [airi-modular-outfits-system](../.agents/skills/airi-modular-outfits-system/SKILL.md) | Trace `cards.outfits.set` from `daemon_client/daemon_client.dart` to `crates/anima-daemon/src/gateway.rs`. Check visible costume changes separately from saved outfit data. |
| [airi-model-customizer](../.agents/skills/airi-model-customizer/SKILL.md) | Edit model choices, exploration and favorites in `features/models/model_customizer_screen.dart` and `features/models/model_explore_screen.dart`. Stage controls have a separate guide. |
| [airi-character-rendering](../.agents/skills/airi-character-rendering/SKILL.md) | Trace model loading and drawing through `features/stage/model_asset_resolver.dart`, `crates/anima-render/` and `crates/anima-mmd/`. Check the platform backend for VRM, Spine or MMD support. |
| [airi-live2d-dsl-interpreter](../.agents/skills/airi-live2d-dsl-interpreter/SKILL.md) | Historical pointer only: Live2D DSL engine retired w7387 (renderer remains a license-gated stub); no live interpreter state to investigate. |
| [airi-acting-cue-act-tokens](../.agents/skills/airi-acting-cue-act-tokens/SKILL.md) | Separate display cleanup in `features/chat/chat_message_display.dart` (`stripMarkers`) from expression handling in `features/stage/model_expression.dart`. Stripping ACTOR or DELAY does not establish execution. |
| [airi-dating-sim-engine](../.agents/skills/airi-dating-sim-engine/SKILL.md) | Follow choices, evaluation and story state from `features/dating_sim/dating_screen.dart` to `crates/anima-core/src/dating_sim.rs` and `dating_sim_choices.rs`. |

### Stage, speech and sensing

| Guide | When to use it and where to start |
| --- | --- |
| [airi-stage-ui-surfaces](../.agents/skills/airi-stage-ui-surfaces/SKILL.md) | Trace shell layout, stage overlays and their placement in `navigation/navigation_shell.dart`, `features/stage/stage_screen.dart` and `features/stage/stage_overlays.dart`. |
| [airi-controlstrip-customizer](../.agents/skills/airi-controlstrip-customizer/SKILL.md) | Fix in-stage controls and their state in `features/stage/stage_control_strip.dart` and `stage_control_strip_state.dart`. The old floating customizer window is retired. |
| [airi-scenes-backgrounds](../.agents/skills/airi-scenes-backgrounds/SKILL.md) | Trace scene selection and background display in `features/stage/stage_scene_manager.dart` and `stage_background.dart`. |
| [airi-caption-subsystem](../.agents/skills/airi-caption-subsystem/SKILL.md) | Check caption preferences and rendering in `features/settings/captions_values.dart` and `features/stage/stage_caption_overlay.dart`. For missing playback, follow speech separately. |
| [airi-audio-pipeline](../.agents/skills/airi-audio-pipeline/SKILL.md) | Diagnose transcription, synthesis or PCM audio across `features/speech/stt_session_controller.dart`, `crates/anima-stt/` and `crates/anima-speech/`. |
| [airi-speech-runtime](../.agents/skills/airi-speech-runtime/SKILL.md) | Trace local priority, interruption, replacement and cancellation in `speech/speech_intent_queue.dart` (`IntentBehavior`) and `speech/pcm_player.dart`. |
| [airi-conversational-pacing](../.agents/skills/airi-conversational-pacing/SKILL.md) | Inspect when a filler starts or yields to the reply in `features/speech/pacing_decisions.dart` and `features/speech/turn_pacing_controller.dart` (the Rust pacing core retired). |
| [airi-gemini-live-api](../.agents/skills/airi-gemini-live-api/SKILL.md) | Follow bidirectional Live session traffic in `daemon_client/live_session_client.dart` and `crates/anima-daemon/src/live_relay.rs`. Use LLM dispatch for ordinary completion streams. |
| [airi-attention-ecology-vision](../.agents/skills/airi-attention-ecology-vision/SKILL.md) | Trace AT-SPI focus metadata in `crates/anima-daemon/src/screen.rs`. Screen awareness starts armed when AT-SPI is reachable. For one-shot image descriptions, follow `vision.describe` in `gateway.rs`. |
| [airi-proactivity-sensory-telemetry](../.agents/skills/airi-proactivity-sensory-telemetry/SKILL.md) | Trace observations and presence inputs through `crates/anima-daemon/src/observe/`, `crates/anima-daemon/src/wake_facts.rs` and `features/stage/presence_event_state.dart`. |
| [airi-desktop-lifecycle-power-throttling](../.agents/skills/airi-desktop-lifecycle-power-throttling/SKILL.md) | Investigate wake facts and visible resource status in `crates/anima-daemon/src/wake_facts.rs` and `features/stage/resource_status_island.dart`. The former desktop window throttling policy is retired. |

### Settings, interface and engineering

| Guide | When to use it and where to start |
| --- | --- |
| [airi-settings](../.agents/skills/airi-settings/SKILL.md) | Trace searchable settings from `features/settings/settings_catalog.dart` and `settings_search.dart` to `crates/anima-core/src/settings.rs` and the gateway. Check that changes survive reload. |
| [airi-ui-design-conventions](../.agents/skills/airi-ui-design-conventions/SKILL.md) | Choose shared Flutter controls, theme roles and palettes in `theme/app_theme.dart` and `ui/`. |
| [airi-i18n-localization](../.agents/skills/airi-i18n-localization/SKILL.md) | Locate Flutter strings in `l10n/app_en.arb` and `l10n/app_localizations*.dart`. Onboarding also has `features/onboarding/onboarding_strings*.dart`. |
| [airi-code-testing-hygiene](../.agents/skills/airi-code-testing-hygiene/SKILL.md) | Design a regression case at the relevant Rust or Flutter boundary. For wire changes, compare `crates/anima-channel/tests/` with `apps/flutter/test/`. |
| [airi-codebase-verification](../.agents/skills/airi-codebase-verification/SKILL.md) | Select affected checks from `.github/workflows/ci.yml`, `.github/workflows/ci-wire-conformance.yml` and `docs/project-testing-parity.md`. |
| [airi-infra-library-references](../.agents/skills/airi-infra-library-references/SKILL.md) | Resolve workspace dependencies and tooling from `Cargo.toml` and `apps/flutter/pubspec.yaml`. Use the guide’s prose reference for documentation style. |
| [airi-docs-site-maintenance](../.agents/skills/airi-docs-site-maintenance/SKILL.md) | Choose between engineering material in `docs/` and user instructions in `docs/content/en/` using `docs/README.md`. No in-app Markdown viewer is assumed. |
| [airi-release-packaging-deploy](../.agents/skills/airi-release-packaging-deploy/SKILL.md) | Trace mobile artifacts in `.github/workflows/release-flutter-mobile.yml` and local daemon service installation in `crates/anima-daemon/examples/install-user-services.rs`. |
| [airi-roadmap-upstream-research](../.agents/skills/airi-roadmap-upstream-research/SKILL.md) | Compare `ARCHITECTURE.md` and `docs/feature-parity-checklist.md` with production callers to separate proposed work from shipped behavior. Follow repository authorization rules for upstream research. |

## Retired topics

These identifiers remain searchable for readers of older documents. The guides named in the right column cover the surviving behavior. A setting, provider name or serialized field alone cannot establish an executable feature.

| Retired skill ID | Current route and limits |
| --- | --- |
| `airi-animadex-wizard` | Use `airi-card-editor-wizard` for manual editing or `airi-onboarding-v3` for starter cards. No AnimaDex cast synthesis was found. |
| `airi-artistry-comfyui-widgets` | `airi-card-schema` covers retained artistry fields. No autonomous image generation loop was found. |
| `airi-broadcast-channels` | `airi-daemon-events` covers server subscriptions and Flutter consumers. The browser channel is retired. |
| `airi-byos-cloud-sync` | `airi-vault-backup` covers local export and restore. No BYOS reconciliation engine was found. |
| `airi-cloud-relay-infrastructure` | `airi-gateway-websocket-protocol` covers direct connections. Cloudflare provider names do not imply a deployed Worker relay. |
| `airi-comfyui-provider-bridge` | No ComfyUI execution backend was found. See `airi-card-schema` for imported fields and `airi-onboarding-v3` for setup text. |
| `airi-director-orchestration` | `airi-prompt-builder-engine` covers scratchpad context and `airi-settings` covers preferences. No autonomous Director or Production Studio was found. |
| `airi-generative-motion-vrma` | `airi-character-rendering` covers playback such as MMD VMD. No VRMA naming in the tree provides a motion generator (the former channel `asset.rs` retired in w7380 Ra). |
| `airi-ipc-eventa` | Use `airi-daemon-rpc` for gateway actions and `airi-character-rendering` for the native renderer channel. Eventa IPC is retired. |
| `airi-jev-decision-engine` | `airi-provider-core-registry` covers the TypeSafe AI listing. No dedicated Jev classifier was found. |
| `airi-memory-consolidation-dreaming` | Use `airi-memory-text-journal` for records and `airi-prompt-builder-engine` for compaction. No autonomous dreaming worker was found. |
| `airi-memory-image-journal` | A composer tool name survives. No dedicated image journal service was found. Use `airi-scenes-backgrounds` for stage images or `airi-memory-text-journal` for text. |
| `airi-memory-lifetime` | `airi-prompt-builder-engine` covers lifetime text consumed by chat and grounding. No artifact generation pipeline was found. |
| `airi-memory-provisioning` | No lifetime build checkpoint or resume implementation was found. `airi-memory-systems` maps the available stores. |
| `airi-model-preview-caching` | `airi-character-rendering` covers resolving model assets. No thumbnail generation or preview cache was found. |
| `airi-onboarding-v2` | `airi-onboarding-v3` covers the current first-run gate and flow. V2 is retired. |
| `airi-prefix-cache-alignment` | Follow prompt ordering in `airi-prompt-builder-engine` and serialization in `airi-llm-dispatch-gateway`. No dedicated prefix cache controls were found. |
| `airi-rwkv-webgpu-engine` | `airi-local-inference-engines` covers native engines. RWKV labels survive without a WebGPU runtime. |
| `airi-vrm-vhack-studio` | Use `airi-model-customizer` for model settings and `airi-character-rendering` for VRM display. No V-HACK asset editor was found. |

## 4. Inventory and routing review

The catalog lists **57 active guides**, one per discoverable `SKILL.md`. Supporting references belong to their parent guides. Retired identifiers and the workflow below are excluded.

### Routing examples

These are expected routing decisions for review. They do not measure harness accuracy.

| Report | Start with | Follow the evidence |
| --- | --- | --- |
| “Chat accepted the request, but I see no tokens after reconnecting.” | `airi-daemon-events` | Check subscription delivery. If deltas arrive, inspect the cursor in `airi-interaction-pipelines`. |
| “Stop ends the text stream but speech keeps playing.” | `airi-interaction-pipelines` | Trace cancellation to the queue. If it arrived, check intent and PCM cleanup in `airi-speech-runtime`. |
| “A thinking phrase talks over the first reply.” | `airi-conversational-pacing` | Check the handoff decision before investigating playback order in `airi-speech-runtime`. |
| “The provider picker forgets my second account after restart.” | `airi-provider-store-instances` | If the correct identity reloads, check the selection widget in `airi-provider-ui-pages`. |
| “Search finds the journal entry, but the assistant never sees it.” | `airi-prompt-builder-engine` | Check the assembled context and budget. Use `airi-memory-retrieval-engine` if the chat query returned different candidates. |
| “The outfit is saved, but the avatar looks unchanged.” | `airi-modular-outfits-system` | Confirm which card data changed, then trace whether the active backend consumes it in `airi-character-rendering`. |
| “The MCP server lists a tool that chat never offers.” | `airi-tool-registry-builtin-tools` | Check the chat registration path. Use `airi-mcp-integration` if discovery itself fails. |

---

## 5. Ratchet evaluation workflow

Procedures for building a trusted eval around one LLM flow and hill-climbing it. This is a workflow, not a discoverable skill: it has no `.agents/skills/` entry and is not counted in the §4 inventory.

### When to use

- A prompt, skill/instruction file, tool description, model choice, or agent harness needs to get measurably better and "looks better in a few tries" is not evidence.
- An existing eval should be reused rather than rebuilt: keep its cases, grader, and runner, and add only a thin adapter to the layout below.
- Not for ordinary bug fixing (use `airi-code-testing-hygiene`), for choosing verification commands (`airi-codebase-verification`), or for one-off prompt wording opinions.

### Hard rules

- The host owns truth: approvals (content-hashed), the frozen split, completeness, held-out isolation, and keep/revert. Never hand-edit `.omp/ratchet/<flow>/_state.json`; apply gate verdicts exactly as returned.
- The only number that counts is the **test-split delta vs baseline**. Train movement is process, not result.
- Read scores only. Train transcripts go to a fresh analyzer; test transcripts never exist outside the runner.
- One idea per round. Describe the failing behavior; never paste case content into the tuned surface (that is the surface under test).
- Cases carry positives *and* no-op negatives (should-fire and should-not-fire). Pick cases because a human can say why they are hard, never because today's model fails them, and never use a compared model's output as gold.
- Prefer the cheapest deterministic grader that measures the property (programmatic check → blind pairwise judge → pointwise rubric of checkable claims → human spot-check). Judge model ≠ model under test; ground truth must be unreachable from the prompt, tools, and sandbox.
- Runner contract: `results.jsonl` (one row per case × rep) and `errors.jsonl` with a failure class — never a zero row for an infra failure — plus `traces/` for train ids only. Resume idempotent on (case, rep), hard per-case wall-clock ceiling, jittered backoff, strict scoring, fresh state per trial.
- Headless (no `ask`): never build and never approve. Continue only a flow whose approvals are all `current`; otherwise stop and say an interactive session is required.

### Build order

1. Grill once: flow and real entry point, input source (production transcripts > tickets > user-written > synthesis anchored on real examples), goal, the `change` surface, off-limits, stop rule.
2. Cases (15–100) → `init(cases, harness, change, off_limits, command)` → `approve("inputs")`.
3. Grader + runner, then pilot 3–5 cases and read one full row; pre-flight an oracle (~100%), a null (~0%), a determinism re-grade, and an induced API error landing in `errors.jsonl` → `approve("grader")`.
4. `split(...)` stratified by tag, `plan(goal, reps, stop, command)`; check the noise floor (`≈ 1/sqrt(n_test · reps)`) against the smallest gain worth acting on → `approve("plan")` (last stop).
5. `check("baseline")` → run → `gate("baseline")`; heed near-ceiling, train/test mismatch, and infra warnings.
6. Climb unattended: `train(prev)` → one fresh analyzer returns a single unified diff → de-fluff and edit only `change` paths → `check("vN")` → run → `gate("vN")`. Verdicts: `keep` build on it, `revert` reverse-apply the patch, `rerun` resume errored slots or append reps, `plateau` categorize causes (`artifact_gap` / `grader` / `harness` / `structural` / `variance`) instead of grinding, `done` report.
7. Report at the best round: status table, test delta with intervals (within noise → recommend not merging), `[REQUIRED]` vs `[TUNE]` tags, before/after train pairs, untried levers.

### Optimizing engineering skills

- Generalize failure modes: avoid case-specific names, strings, or IDs in `change_paths`; make edits broad enough to fix the class, not the instance.
- Respect no-op cases: run pre-edit path/caller checks before mutating, and verify should-not-fire cases still pass.
- One hypothesis per round: describe the failing behavior and change only the minimal surface needed to test it.
- Prune bloat or flat scores only if the change is simpler; do not trade clarity for marginal movement.
- Diagnose grader breakdown before mutating: check scope, false positives, missed requirements, and ordering before touching the skill surface.

Changing the grader, reps, or price overrides mid-loop invalidates approvals by design — re-approve through the dialog. Changing cases after the baseline cannot be re-approved into the same flow: start a new flow.

### Orchestration

The parent owns approvals, gates, and Beads; workers own disjoint preparation slices (case authoring, runner, grader) with non-overlapping paths, since `change` paths may not overlap `cases`/`harness`. Workers never run builds, linters, or the eval itself; the parent gates each round and reports one status line per round. A `reviewer` pass over a round diff is a worker slice, not a gate.

### Global skill

The full procedure, API, and stall taxonomy live in the global managed skill `ratchet-workflow` (`help://eval/ratchet` in omp). Read it before the first round; this section only records the project's binding rules and where the flow directory lives.
