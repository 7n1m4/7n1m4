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
name: anima-voice-pipeline
description: >-
  Trace Rune speech intent priority, playback order, interruption, replacement
  and cancellation through the Rust runtime. Use anima-voice-pipeline for
  synthesis and anima-conversational-pacing for thinking phrases.
---
```

Harnesses differ in discovery, semantic matching, and loading. A description supports selection; it does not guarantee automatic loading or a particular tool such as `view_file`.

### Body contract

1. Inspect current source and relevant docs before authoring. Record exact repository-relative paths and stable symbol anchors; avoid line numbers as the only locator.
2. Define owned behavior and overlap boundaries. Link peers for their procedures instead of duplicating them.
3. Explain load-bearing invariants: identity/scope, ordering, persistence, cancellation, failure handling, or resource cleanup where relevant. Include observed pitfalls, not generic warnings.
4. Distinguish implemented behavior from proposals, historical failure logs, and planned UI. When they disagree, source wins; document the mismatch rather than prescribing obsolete behavior.
5. Give the coordinator real scoped test targets, failure cases and observable outcomes. Use `anima-code-testing-hygiene` for semantic assertions. Do not claim runtime behavior was tested by validating Markdown, or live end-to-end behavior by rendering an offscreen fixture.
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

Start from the user-visible symptom. Follow the Rune action in `apps/anima/src/` through the typed service in `crates/anima-runtime/src/` to its domain owner. [Architecture](../AGENTS.md#12-repository-and-dependency-direction) defines the target. A historical Flutter or daemon path explains the original behavior, not where new code belongs. For every single-case slice from `docs/rune-test-parity.jsonl`, follow `anima-wave-parity` end to end alongside the domain guide.

The [direct delegation protocol](../AGENTS.md#11-direct-delegation) governs ownership and direct communication. The coordinator runs the [targeted checks and Rune PNG workflow](../.agents/skills/anima-wave-parity/SKILL.md). A command in a domain guide is a suggestion for that coordinator, not delegation of execution.

## 3. Domain skill catalog

### Startup, local ownership and lifecycle

- [anima-app-entry-wiring](../.agents/skills/anima-app-entry-wiring/SKILL.md) — Run the preview and follow initialization in `apps/anima/src/lib.rs`.
- [anima-daemon-events](../.agents/skills/anima-daemon-events/SKILL.md) — Trace runtime invalidations to `shell.rs`; distinguish history from notifications.
- [anima-gateway-websocket-protocol](../.agents/skills/anima-gateway-websocket-protocol/SKILL.md) — Separate legacy WebSocket trust gates and pairing from retained daemon RPC actions. Trace the latter to a typed `RuntimeHandle` method and Rune control.
- [anima-desktop-lifecycle-power-throttling](../.agents/skills/anima-desktop-lifecycle-power-throttling/SKILL.md) — Follow window visibility, suspend, flush and shutdown.

### Chat, messages and sessions

- [anima-chat-pipeline](../.agents/skills/anima-chat-pipeline/SKILL.md) — Trace the Rune chat workspace, turn admission, cancellation, snapshots, ACT markers and stage routing.
- [anima-binary-safety](../.agents/skills/anima-binary-safety/SKILL.md) — Trace image bytes and media limits across the picker, domain and persistence.
- [anima-memory-chat-sessions](../.agents/skills/anima-memory-chat-sessions/SKILL.md) — Follow activation, history, forking and deletion in runtime `sessions.rs`.

### Voice and inference

- [anima-voice-pipeline](../.agents/skills/anima-voice-pipeline/SKILL.md) — Trace capture, dictation, transcription, synthesis, playback, priority, cancellation and lip sync from `voice.rs` into the single queue.
- [anima-conversational-pacing](../.agents/skills/anima-conversational-pacing/SKILL.md) — Distinguish a saved timing preference from an active playback scheduler.
- [anima-local-inference-engines](../.agents/skills/anima-local-inference-engines/SKILL.md) — Check local engine selection, feature gates and model readiness.
- [anima-caption-subsystem](../.agents/skills/anima-caption-subsystem/SKILL.md) — Trace reply ownership, VRM head tracking, fixed fallback and highlighting from consumed speech.

### Stage and rendering

- [anima-stage-rendering](../.agents/skills/anima-stage-rendering/SKILL.md) — Trace stage composition, stickers, cue overlays, visibility, offscreen PNG readiness, native workers, textures, portraits, VRM and Inochi2D avatars, lip sync and Tachie layers.
- [anima-scenes-backgrounds](../.agents/skills/anima-scenes-backgrounds/SKILL.md) — Trace tint and image selection through runtime `scenes.rs`.
- [anima-controlstrip-customizer](../.agents/skills/anima-controlstrip-customizer/SKILL.md) — Edit dock order and visibility, then verify the saved actions on stage.
- [anima-model-customizer](../.agents/skills/anima-model-customizer/SKILL.md) — Edit catalog labels, outfit slots and effects without changing the selected character.

### First run, cards and story

- [anima-onboarding-v3](../.agents/skills/anima-onboarding-v3/SKILL.md) — Follow draft normalization, setup and typed commits in both `onboarding.rs` modules.
- [anima-card-manager-hub](../.agents/skills/anima-card-manager-hub/SKILL.md) — Trace selection, import, export and metadata through `library.rs`.
- [anima-card-schema-editor](../.agents/skills/anima-card-schema-editor/SKILL.md) — Check card formats, PNG import, collision renames, opaque numbers, raw versus form edits, validation and stale Library saves.
- [anima-modular-outfits-system](../.agents/skills/anima-modular-outfits-system/SKILL.md) — Trace `select_outfit_document` separately on the draft and saved card, not the model catalog.
- [anima-dating-sim-engine](../.agents/skills/anima-dating-sim-engine/SKILL.md) — Follow choices, progression and durable outcomes in `story.rs`.

### Memory and grounding

- [anima-memory-core](../.agents/skills/anima-memory-core/SKILL.md) — Map native memory ownership and build the Rune Memory page across journal, echo chips, scope modes and cancellation.
- [anima-memory-grounding](../.agents/skills/anima-memory-grounding/SKILL.md) — Trace summary windows, Legacy daily actions, typed retrieval and the separate chat grounding path.
- [anima-memory-event-log](../.agents/skills/anima-memory-event-log/SKILL.md) — Trace Story's profile-wide history and confirmed clear separately from live invalidations.
- [anima-prompt-builder-engine](../.agents/skills/anima-prompt-builder-engine/SKILL.md) — Check actual context, grounding and budgeting before model dispatch.

### Providers, model selection and tools

- [anima-provider-system](../.agents/skills/anima-provider-system/SKILL.md) — Trace the provider catalog, profile-local accounts, credentials, selection, discovery and validation feedback in Rune.
- [anima-llm-dispatch-tools](../.agents/skills/anima-llm-dispatch-tools/SKILL.md) — Follow a request into `anima-llm` and check chat tool exposure, permission gates and execution.

### External integrations and device input

- [anima-mcp-acp-integration](../.agents/skills/anima-mcp-acp-integration/SKILL.md) — Follow MCP server configuration and ACP agent sessions, consent and permission decisions through runtime `integrations.rs`.
- [anima-discord-integration](../.agents/skills/anima-discord-integration/SKILL.md) — Separate Discord preferences from a functioning connection.
- [anima-vision-sensory](../.agents/skills/anima-vision-sensory/SKILL.md) — Distinguish explicit image analysis from opt-in background observation and telemetry.

### Preferences, UI and documentation

- [anima-settings-ui](../.agents/skills/anima-settings-ui/SKILL.md) — Follow Rune settings edits, theme and adaptive layouts, accessibility and interface localization.
- [anima-docs-site-maintenance](../.agents/skills/anima-docs-site-maintenance/SKILL.md) — Maintain engineering guides, external docs and the bundled About notices.

### Persistence, distribution and verification

- [anima-data-persistence](../.agents/skills/anima-data-persistence/SKILL.md) — Trace profile ownership, migrations, SQLite repositories and manual JSONL/ZIP transfer.
- [anima-infra-roadmap](../.agents/skills/anima-infra-roadmap/SKILL.md) — Check pinned workspace dependencies, features, source references and upstream comparison scope.
- [anima-release-packaging-deploy](../.agents/skills/anima-release-packaging-deploy/SKILL.md) — Distinguish host builds from verified platform packages.
- [anima-wave-parity](../.agents/skills/anima-wave-parity/SKILL.md) — Run the 5-phase wave cycle, carry one ledger case to PORTED/CHANGED, and consult known environment failures.
- [anima-code-testing-hygiene](../.agents/skills/anima-code-testing-hygiene/SKILL.md) — Design meaningful isolated Rust tests from retained behavior.
- [anima-codebase-verification](../.agents/skills/anima-codebase-verification/SKILL.md) — Choose targeted coordinator checks and reconcile the exact evidence.

## Retired topics

These identifiers remain searchable for readers of older documents. The guides named in the right column cover the surviving behavior. A setting, provider name or serialized field alone cannot establish an executable feature.

| Retired skill ID | Current route and limits |
| --- | --- |
| `airi-animadex-wizard` | Use `anima-card-schema-editor` for manual editing or `anima-onboarding-v3` for starter cards. No AnimaDex cast synthesis was found. |
| `airi-artistry-comfyui-widgets` | `anima-card-schema-editor` covers retained artistry fields. No autonomous image generation loop was found. |
| `airi-broadcast-channels` | `anima-daemon-events` distinguishes runtime notifications from historical subscriptions. The browser channel is retired. |
| `airi-byos-cloud-sync` | `anima-data-persistence` covers local export and restore. No BYOS reconciliation engine was found. |
| `airi-cloud-relay-infrastructure` | `anima-gateway-websocket-protocol` covers the old connection model. No replacement relay is part of the Rust app. |
| `airi-comfyui-provider-bridge` | No ComfyUI execution backend was found. See `anima-card-schema-editor` for imported fields and `anima-onboarding-v3` for setup text. |
| `airi-daemon-rpc` | `anima-gateway-websocket-protocol` covers RPC migration, admission, consent, cancellation and safe errors. `anima-daemon-events` owns typed invalidations. |
| `airi-director-orchestration` | `anima-prompt-builder-engine` covers scratchpad context and `anima-settings-ui` covers preferences. No autonomous Director or Production Studio was found. |
| `airi-gemini-live-api` | Gemini Live is retired. Use `anima-voice-pipeline` for dictation and `anima-voice-pipeline` for spoken replies. Neither is a two-way call. |
| `airi-generative-motion-vrma` | `anima-stage-rendering` covers VRM motion playback. No VRMA naming in the tree provides a motion generator (the former channel `asset.rs` retired in w7380 Ra); MMD/VMD playback is gone with the MMD backend. |
| `airi-ipc-eventa` | Use `anima-gateway-websocket-protocol` to trace a former action to Rust or `anima-stage-rendering` for in-process drawing. Eventa IPC is retired. |
| `airi-jev-decision-engine` | See `anima-provider-system` for supported inference routes. No dedicated Jev classifier was found. |
| `airi-live2d-dsl-interpreter` | `anima-stage-rendering` preserves the former VM and `change_cos` history. Live2D itself is purged; see [Open Avatar Stage](./design-vrm-only-build.md) for the current formats. |
| `airi-memory-consolidation-dreaming` | Use `anima-memory-core` for records and `anima-prompt-builder-engine` for compaction. No autonomous dreaming worker was found. |
| `airi-memory-image-journal` | A composer tool name survives. No dedicated image journal service was found. Use `anima-scenes-backgrounds` for stage images or `anima-memory-core` for text. |
| `airi-memory-lifetime` | `anima-prompt-builder-engine` covers lifetime text consumed by chat and grounding. No artifact generation pipeline was found. |
| `airi-memory-provisioning` | No lifetime build checkpoint or resume implementation was found. `anima-memory-core` maps the available stores. |
| `airi-model-preview-caching` | `anima-stage-rendering` covers resolving model assets. No thumbnail generation or preview cache was found. |
| `airi-onboarding-v2` | `anima-onboarding-v3` covers the current first-run gate and flow. V2 is retired. |
| `airi-prefix-cache-alignment` | Follow prompt ordering in `anima-prompt-builder-engine` and serialization in `anima-llm-dispatch-tools`. No dedicated prefix cache controls were found. |
| `airi-rwkv-webgpu-engine` | `anima-local-inference-engines` covers native engines. RWKV labels survive without a WebGPU runtime. |
| `airi-vrm-vhack-studio` | Use `anima-model-customizer` for model settings and `anima-stage-rendering` for VRM display. No V-HACK asset editor was found. |

## 4. Inventory and routing review

The catalog lists **37 active guides**, one per discoverable `SKILL.md`. Supporting references belong to their parent guides. Retired identifiers and the workflow below are excluded.

### Routing examples

These are expected routing decisions for review. They do not measure harness accuracy.

| Report | Start with | Follow the evidence |
| --- | --- | --- |
| “Continue one pending Flutter-to-Rune parity case.” | `anima-wave-parity` | Follow the selected ledger case end to end with its domain guide; retain coordinator-only gates and separate commit authorization. |
| “Where does this daemon RPC land in Rune?” | `anima-gateway-websocket-protocol` | Recover the action and permission checks, then follow the owning feature. Route local profile lock failures to `anima-app-entry-wiring`. |
| “Does a Live2D `change_cos` command load a new model?” | `anima-stage-rendering` | Distinguish retired host callbacks from the purged Live2D backend; VRM, Inochi2D and Tachie are the current formats. |
| “Chat accepted the turn, but the transcript stopped updating.” | `anima-daemon-events` | Check subscription and snapshot reconciliation, then follow the active turn in `anima-chat-pipeline`. |
| “Stop ends the text stream but speech keeps playing.” | `anima-chat-pipeline` | Trace cancellation to the queue. If it arrived, check intent and PCM cleanup in `anima-voice-pipeline`. |
| “A thinking phrase talks over the first reply.” | `anima-conversational-pacing` | Check the handoff decision before investigating playback order in `anima-voice-pipeline`. |
| “The provider picker forgets my second account after restart.” | `anima-provider-system` | If the correct identity reloads, check the selection widget in `anima-provider-system`. |
| “Search finds the journal entry, but the assistant never sees it.” | `anima-prompt-builder-engine` | Check the assembled context and budget. Use `anima-memory-grounding` if the chat query returned different candidates. |
| “A vendor ID changed after a card save.” | `anima-card-schema-editor` | Compare raw number tokens, then distinguish a form rewrite in `anima-card-schema-editor` from the targeted patch in `anima-modular-outfits-system`. |
| “The outfit is saved, but the avatar looks unchanged.” | `anima-modular-outfits-system` | Confirm which card data changed, then trace whether the active backend consumes it in `anima-stage-rendering`. |
| “The MCP server lists a tool that chat never offers.” | `anima-llm-dispatch-tools` | Check the chat registration path. Use `anima-mcp-acp-integration` if discovery itself fails. |

---

## 5. Ratchet evaluation workflow

Procedures for building a trusted eval around one LLM flow and hill-climbing it. This is a workflow, not a discoverable skill: it has no `.agents/skills/` entry and is not counted in the §4 inventory.

### When to use

- A prompt, skill/instruction file, tool description, model choice, or agent harness needs to get measurably better and "looks better in a few tries" is not evidence.
- An existing eval should be reused rather than rebuilt: keep its cases, grader, and runner, and add only a thin adapter to the layout below.
- Not for ordinary bug fixing (use `anima-code-testing-hygiene`), for choosing verification commands (`anima-codebase-verification`), or for one-off prompt wording opinions.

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

Follow the [direct delegation protocol](../AGENTS.md#11-direct-delegation). The coordinator runs gates; workers own disjoint preparation slices (case authoring, runner, grader). Keep `change` paths separate from `cases` and `harness`. Review informs decisions but cannot replace execution or the user's approval.

### Global skill

The full procedure, API, and stall taxonomy live in the global managed skill `ratchet-workflow` (`help://eval/ratchet` in omp). Read it before the first round; this section only records the project's binding rules and where the flow directory lives.
