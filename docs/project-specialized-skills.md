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
  Trace Rune speech intent priority, playback order, interruption, replacement
  and cancellation through the Rust runtime. Use airi-audio-pipeline for
  synthesis and airi-conversational-pacing for thinking phrases.
---
```

Harnesses differ in discovery, semantic matching, and loading. A description supports selection; it does not guarantee automatic loading or a particular tool such as `view_file`.

### Body contract

1. Inspect current source and relevant docs before authoring. Record exact repository-relative paths and stable symbol anchors; avoid line numbers as the only locator.
2. Define owned behavior and overlap boundaries. Link peers for their procedures instead of duplicating them.
3. Explain load-bearing invariants: identity/scope, ordering, persistence, cancellation, failure handling, or resource cleanup where relevant. Include observed pitfalls, not generic warnings.
4. Distinguish implemented behavior from proposals, historical failure logs, and planned UI. When they disagree, source wins; document the mismatch rather than prescribing obsolete behavior.
5. Give the coordinator real scoped test targets, failure cases and observable outcomes. Use `airi-code-testing-hygiene` for semantic assertions. Do not claim runtime behavior was tested by validating Markdown, or live end-to-end behavior by rendering an offscreen fixture.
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

Start from the user-visible symptom. Follow the Rune action in `apps/anima/src/` through the typed service in `crates/anima-runtime/src/` to its domain owner. [Architecture](../ARCHITECTURE.md) defines the target. A historical Flutter or daemon path explains the original behavior, not where new code belongs. For every single-case slice from `docs/rune-test-parity.jsonl`, follow `anima-single-case-parity-reconciliation` end to end alongside the domain guide.

The [peer protocol](../AGENTS.md#11-peer-led-execution) governs ownership, direct communication and voting. The coordinator runs the [targeted checks and Rune PNG workflow](./agents/hillclimb-runbook.md). A command in a domain guide is a suggestion for that coordinator, not delegation of execution.

## 3. Domain skill catalog

### Startup, local ownership and lifecycle

- [airi-app-entry-wiring](../.agents/skills/airi-app-entry-wiring/SKILL.md) — Run the preview and follow initialization in `apps/anima/src/lib.rs`.
- [airi-daemon-events](../.agents/skills/airi-daemon-events/SKILL.md) — Trace runtime invalidations to `shell.rs`; distinguish history from notifications.
- [airi-gateway-websocket-protocol](../.agents/skills/airi-gateway-websocket-protocol/SKILL.md) — Separate legacy WebSocket trust gates and pairing from retained daemon RPC actions. Trace the latter to a typed `RuntimeHandle` method and Rune control.
- [airi-desktop-lifecycle-power-throttling](../.agents/skills/airi-desktop-lifecycle-power-throttling/SKILL.md) — Follow window visibility, suspend, flush and shutdown.

### Chat, messages and sessions

- [airi-desktop-chatbox](../.agents/skills/airi-desktop-chatbox/SKILL.md) — Inspect composer state and transcript rendering in `apps/anima/src/chat/`.
- [airi-interaction-pipelines](../.agents/skills/airi-interaction-pipelines/SKILL.md) — Trace send, cancellation and input ownership through runtime `chat.rs`.
- [airi-acting-cue-act-tokens](../.agents/skills/airi-acting-cue-act-tokens/SKILL.md) — Separate display cleanup from acting cue parsing.
- [airi-binary-safety](../.agents/skills/airi-binary-safety/SKILL.md) — Trace image bytes and media limits across the picker, domain and persistence.
- [airi-memory-chat-sessions](../.agents/skills/airi-memory-chat-sessions/SKILL.md) — Follow activation, history, forking and deletion in runtime `sessions.rs`.

### Voice and inference

- [airi-audio-pipeline](../.agents/skills/airi-audio-pipeline/SKILL.md) — Trace capture, transcription and playback from `voice.rs` to the engines.
- [airi-speech-runtime](../.agents/skills/airi-speech-runtime/SKILL.md) — Follow queue priority, cancellation and played samples.
- [airi-conversational-pacing](../.agents/skills/airi-conversational-pacing/SKILL.md) — Distinguish a saved timing preference from an active playback scheduler.
- [airi-local-inference-engines](../.agents/skills/airi-local-inference-engines/SKILL.md) — Check local engine selection, feature gates and model readiness.

### Stage and rendering

- [airi-character-rendering](../.agents/skills/airi-character-rendering/SKILL.md) — Trace native workers, textures, portraits, Spine motion, reply lip sync, Live2D Cubism availability and the retired DSL boundary.
- [airi-stage-ui-surfaces](../.agents/skills/airi-stage-ui-surfaces/SKILL.md) — Follow stage composition, sticker placement, cue overlays, visibility and PNG readiness.
- [airi-scenes-backgrounds](../.agents/skills/airi-scenes-backgrounds/SKILL.md) — Trace tint and image selection through runtime `scenes.rs`.
- [airi-controlstrip-customizer](../.agents/skills/airi-controlstrip-customizer/SKILL.md) — Edit dock order and visibility, then verify the saved actions on stage.
- [airi-caption-subsystem](../.agents/skills/airi-caption-subsystem/SKILL.md) — Trace reply ownership, VRM head tracking, fixed fallback and highlighting from consumed speech.
- [airi-model-customizer](../.agents/skills/airi-model-customizer/SKILL.md) — Edit catalog labels, outfit slots and effects without changing the selected character.

### First run, cards and story

- [airi-onboarding-v3](../.agents/skills/airi-onboarding-v3/SKILL.md) — Follow draft normalization, setup and typed commits in both `onboarding.rs` modules.
- [airi-card-manager-hub](../.agents/skills/airi-card-manager-hub/SKILL.md) — Trace selection, import, export and metadata through `library.rs`.
- [airi-card-editor-wizard](../.agents/skills/airi-card-editor-wizard/SKILL.md) — Inspect raw versus form edits, validation and stale Library saves.
- [airi-card-schema](../.agents/skills/airi-card-schema/SKILL.md) — Check card formats, PNG import, collision renames, opaque number preservation and guarded writes.
- [airi-modular-outfits-system](../.agents/skills/airi-modular-outfits-system/SKILL.md) — Trace `select_outfit_document` separately on the draft and saved card, not the model catalog.
- [airi-dating-sim-engine](../.agents/skills/airi-dating-sim-engine/SKILL.md) — Follow choices, progression and durable outcomes in `story.rs`.

### Memory and grounding

- [airi-memory-systems](../.agents/skills/airi-memory-systems/SKILL.md) — Locate the authoritative owner for each scoped record.
- [airi-memory-text-journal](../.agents/skills/airi-memory-text-journal/SKILL.md) — Check immutable journal entries, scope and deletion.
- [airi-memory-short-term](../.agents/skills/airi-memory-short-term/SKILL.md) — Trace summary windows, updates and injection.
- [airi-memory-echo-chips](../.agents/skills/airi-memory-echo-chips/SKILL.md) — Verify explicit chip creation and scoped reads.
- [airi-memory-retrieval-engine](../.agents/skills/airi-memory-retrieval-engine/SKILL.md) — Distinguish missing retrieval engines from genuinely empty hits.
- [airi-memory-event-log](../.agents/skills/airi-memory-event-log/SKILL.md) — Trace Story's profile-wide history and confirmed clear separately from live invalidations.
- [airi-memory-ui-pages](../.agents/skills/airi-memory-ui-pages/SKILL.md) — Inspect draft ownership and stale responses in `apps/anima/src/memory.rs`.
- [airi-prompt-builder-engine](../.agents/skills/airi-prompt-builder-engine/SKILL.md) — Check actual context, grounding and budgeting before model dispatch.

### Providers, model selection and tools

- [airi-provider-core-registry](../.agents/skills/airi-provider-core-registry/SKILL.md) — Distinguish supported OpenAI-compatible routes and local engines from catalog metadata and retired adapters.
- [airi-provider-store-instances](../.agents/skills/airi-provider-store-instances/SKILL.md) — Check account identity, redacted projections and persistent selection.
- [airi-provider-ui-pages](../.agents/skills/airi-provider-ui-pages/SKILL.md) — Trace account forms, discovery and validation feedback in Rune.
- [airi-llm-dispatch-gateway](../.agents/skills/airi-llm-dispatch-gateway/SKILL.md) — Follow a request into `anima-llm`; distinguish streaming from one-shot calls.
- [airi-tool-registry-builtin-tools](../.agents/skills/airi-tool-registry-builtin-tools/SKILL.md) — Check chat exposure, permission gates and execution of tools.

### External integrations and device input

- [airi-acp-integration](../.agents/skills/airi-acp-integration/SKILL.md) — Follow agent sessions and permission decisions through runtime `integrations.rs`.
- [airi-mcp-integration](../.agents/skills/airi-mcp-integration/SKILL.md) — Trace external tool configuration, discovery and permission boundaries.
- [airi-discord-integration](../.agents/skills/airi-discord-integration/SKILL.md) — Separate Discord preferences from a functioning connection.
- [airi-attention-ecology-vision](../.agents/skills/airi-attention-ecology-vision/SKILL.md) — Distinguish explicit image analysis from background screen observation.
- [airi-proactivity-sensory-telemetry](../.agents/skills/airi-proactivity-sensory-telemetry/SKILL.md) — Check observer availability and opt-in behavior, not just saved switches.

### Preferences, UI and documentation

- [airi-settings](../.agents/skills/airi-settings/SKILL.md) — Follow edits from Rune `settings.rs` to persisted sections.
- [airi-ui-design-conventions](../.agents/skills/airi-ui-design-conventions/SKILL.md) — Use the Rune theme, adaptive layouts, accessibility and PNG review.
- [airi-i18n-localization](../.agents/skills/airi-i18n-localization/SKILL.md) — Separate translated strings and actual locale selection from saved preferences.
- [airi-docs-site-maintenance](../.agents/skills/airi-docs-site-maintenance/SKILL.md) — Maintain engineering guides, external docs and the bundled About notices.

### Persistence, distribution and verification

- [airi-data-persistence](../.agents/skills/airi-data-persistence/SKILL.md) — Trace profile ownership, migrations and SQLite repositories.
- [airi-vault-backup](../.agents/skills/airi-vault-backup/SKILL.md) — Follow local manual transfer and scrub behavior through `transfer.rs`.
- [airi-infra-library-references](../.agents/skills/airi-infra-library-references/SKILL.md) — Check pinned workspace dependencies, features and source references.
- [airi-release-packaging-deploy](../.agents/skills/airi-release-packaging-deploy/SKILL.md) — Distinguish host builds from verified platform packages.
- [airi-roadmap-upstream-research](../.agents/skills/airi-roadmap-upstream-research/SKILL.md) — Compare approved plans with reachable actions before reporting progress.
- [anima-single-case-parity-reconciliation](../.agents/skills/anima-single-case-parity-reconciliation/SKILL.md) — Carry one pending ledger case through its witness, PORTED/CHANGED decision, coordinator gates, metadata, independent combined review and authorized selective local commit.
- [airi-code-testing-hygiene](../.agents/skills/airi-code-testing-hygiene/SKILL.md) — Design meaningful isolated Rust tests from retained behavior.
- [airi-codebase-verification](../.agents/skills/airi-codebase-verification/SKILL.md) — Choose targeted coordinator checks and reconcile the exact evidence.

## Retired topics

These identifiers remain searchable for readers of older documents. The guides named in the right column cover the surviving behavior. A setting, provider name or serialized field alone cannot establish an executable feature.

| Retired skill ID | Current route and limits |
| --- | --- |
| `airi-animadex-wizard` | Use `airi-card-editor-wizard` for manual editing or `airi-onboarding-v3` for starter cards. No AnimaDex cast synthesis was found. |
| `airi-artistry-comfyui-widgets` | `airi-card-schema` covers retained artistry fields. No autonomous image generation loop was found. |
| `airi-broadcast-channels` | `airi-daemon-events` distinguishes runtime notifications from historical subscriptions. The browser channel is retired. |
| `airi-byos-cloud-sync` | `airi-vault-backup` covers local export and restore. No BYOS reconciliation engine was found. |
| `airi-cloud-relay-infrastructure` | `airi-gateway-websocket-protocol` covers the old connection model. No replacement relay is part of the Rust app. |
| `airi-comfyui-provider-bridge` | No ComfyUI execution backend was found. See `airi-card-schema` for imported fields and `airi-onboarding-v3` for setup text. |
| `airi-daemon-rpc` | `airi-gateway-websocket-protocol` covers RPC migration, admission, consent, cancellation and safe errors. `airi-daemon-events` owns typed invalidations. |
| `airi-director-orchestration` | `airi-prompt-builder-engine` covers scratchpad context and `airi-settings` covers preferences. No autonomous Director or Production Studio was found. |
| `airi-gemini-live-api` | Gemini Live is retired. Use `airi-audio-pipeline` for dictation and `airi-speech-runtime` for spoken replies. Neither is a two-way call. |
| `airi-generative-motion-vrma` | `airi-character-rendering` covers playback such as MMD VMD. No VRMA naming in the tree provides a motion generator (the former channel `asset.rs` retired in w7380 Ra). |
| `airi-ipc-eventa` | Use `airi-gateway-websocket-protocol` to trace a former action to Rust or `airi-character-rendering` for in-process drawing. Eventa IPC is retired. |
| `airi-jev-decision-engine` | See `airi-provider-core-registry` for supported inference routes. No dedicated Jev classifier was found. |
| `airi-live2d-dsl-interpreter` | `airi-character-rendering` preserves the former VM and `change_cos` history. The licensed native backend does not execute DSL commands. |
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

The catalog lists **55 active guides**, one per discoverable `SKILL.md`. Supporting references belong to their parent guides. Retired identifiers and the workflow below are excluded.

### Routing examples

These are expected routing decisions for review. They do not measure harness accuracy.

| Report | Start with | Follow the evidence |
| --- | --- | --- |
| “Continue one pending Flutter-to-Rune parity case.” | `anima-single-case-parity-reconciliation` | Follow the selected ledger case end to end with its domain guide; retain coordinator-only gates and separate commit authorization. |
| “Where does this daemon RPC land in Rune?” | `airi-gateway-websocket-protocol` | Recover the action and permission checks, then follow the owning feature. Route local profile lock failures to `airi-app-entry-wiring`. |
| “Does a Live2D `change_cos` command load a new model?” | `airi-character-rendering` | Distinguish retired host callbacks from native loading and the Cubism Core gate. |
| “Chat accepted the turn, but the transcript stopped updating.” | `airi-daemon-events` | Check subscription and snapshot reconciliation, then follow the active turn in `airi-interaction-pipelines`. |
| “Stop ends the text stream but speech keeps playing.” | `airi-interaction-pipelines` | Trace cancellation to the queue. If it arrived, check intent and PCM cleanup in `airi-speech-runtime`. |
| “A thinking phrase talks over the first reply.” | `airi-conversational-pacing` | Check the handoff decision before investigating playback order in `airi-speech-runtime`. |
| “The provider picker forgets my second account after restart.” | `airi-provider-store-instances` | If the correct identity reloads, check the selection widget in `airi-provider-ui-pages`. |
| “Search finds the journal entry, but the assistant never sees it.” | `airi-prompt-builder-engine` | Check the assembled context and budget. Use `airi-memory-retrieval-engine` if the chat query returned different candidates. |
| “A vendor ID changed after a card save.” | `airi-card-schema` | Compare raw number tokens, then distinguish a form rewrite in `airi-card-editor-wizard` from the targeted patch in `airi-modular-outfits-system`. |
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

Follow the [peer protocol](../AGENTS.md#11-peer-led-execution). The coordinator runs gates; workers own disjoint preparation slices (case authoring, runner, grader). Keep `change` paths separate from `cases` and `harness`. Review informs decisions but cannot replace execution or the user's approval.

### Global skill

The full procedure, API, and stall taxonomy live in the global managed skill `ratchet-workflow` (`help://eval/ratchet` in omp). Read it before the first round; this section only records the project's binding rules and where the flow directory lives.
