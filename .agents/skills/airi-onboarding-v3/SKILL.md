---
name: airi-onboarding-v3
description: >-
  Build/debug first-run onboarding V3: trace step rules, archetype module pruning, draft store, quick-start provider/voice/pacing selection, and starter card atomic commit; card format uses airi-card-schema.
---

# AIRI Onboarding V3

Rust daemon owns persistence; Flutter is the sole UI and the sole home of the quick-start rules. Keep step order in the Dart wizard; the starter commit is a single atomic daemon verb (see below), not a client-sequenced pair of writes.

## Owners

- `apps/flutter/lib/features/onboarding/onboarding_rules.dart`: sole truth for the frozen pure quick-start rules (`starterCompanions`, `starterCompanion`, `normalizeSpeechProviderId`, `companionVoice`, `initialLlmProvider`, `pacingForTtftMs`, `StarterCompanion`, `PacingPreset`). Owns no store, daemon verb, wire type, or UI state. The former Rust mirror `crates/anima-core/src/onboarding_rules.rs` (`STARTER_COMPANIONS`, `starter_companion`, `companion_voice`, `initial_llm_provider`, `pacing_for_ttft_ms`, core `normalize_speech_provider_id`) retired in w7409; the daemon's own live `normalize_speech_provider_id` in `crates/anima-daemon/src/core.rs` is a different copy and stays live.
- `crates/anima-core/src/settings.rs`: `onboarding_module_preset` archetype bundles the Flutter preset mirrors.
- `apps/flutter/lib/features/onboarding/step_defs.dart`: `OnboardingStepId`, `onboardingStepDefs`, `activeOnboardingSteps`. Canonical order: `welcome, triage, appearance, experience, profile, vessel, consciousness, persona, hearing, speech, thinking, emotions, vision, screen, proactivity, artistry, memory, tools, finale` (19 ids).
- `apps/flutter/lib/features/onboarding/draft_store.dart`: `OnboardingDraft`, `OnboardingDraftStore`, `onboardingModulePreset`, `onboardingModuleKeys`.
- `apps/flutter/lib/features/onboarding/onboarding_flow.dart` and `first_run_gate.dart`: wizard shell and whether first-run still shows.
- `apps/flutter/lib/features/onboarding/use_starter_card_commit.dart`: `StarterCardCommit`, `buildDocument`, `commit` (calls only the gated daemon verb `onboarding.commit_starter`).
- `apps/flutter/lib/features/onboarding/starter_cards.dart`: starter catalog and `buildStarterCardDocument`, built on `onboarding_rules.dart` above.
- `apps/flutter/lib/features/onboarding/steps/onboarding_step_view.dart`: step rendering.

## Step rules

1. Never hardcode numeric step indices. Traverse `activeOnboardingSteps(modules, hasNoVessel: ...)`: drop a step when its `moduleKey` is off in the draft, and drop `vessel` when the archetype binds no body. Always-show steps have a null `moduleKey`.
2. `onboardingModuleKeys` covers `hearing, speech, thinking, emotions, memory, vision, screen, proactivity, artistry, tools`; note `screen` is separate from `vision` and from `proactivity`.
3. Archetype presets (`casual` default for unknown ids, plus `quiet`, `muse`, `copilot`, `roommate`, `swiss-army`/`performer`): seed `OnboardingDraft.modules` from `onboardingModulePreset`, then overlay any persisted `modules`. A stale persisted bundle can hide the preset change; check both layers.
4. Starter lookup: unknown `personaCardId` falls back to the catalog head (`starterCompanions.first` / `starterCompanions[0]`, ReLU) in `onboarding_rules.dart`. Do not invent a default companion elsewhere.
5. Provider choice (`initialLlmProvider` in `onboarding_rules.dart`): explicit non-empty draft provider wins; otherwise native platforms take `apple-core-ai`; then any registered `web-llm`/`webllm` returns `web-llm`; then registered `kilo` returns `kilo`; then `availableProviders[0]` only when non-empty; otherwise (missing list or empty first entry) `openai`. An empty first entry does not fall through to entry 1 — it goes straight to `openai`.
6. Voice choice (`companionVoice` in `onboarding_rules.dart`): normalize the engine first (`normalizeSpeechProviderId`, Kokoro then Pocket then Moss, unknown ids unchanged). Pocket uses `pocketTtsVoice`; Moss uses `mossNanoVoice` falling back to `pocketTtsVoice`; everything else uses `kokoroVoice`.
7. Pacing (`pacingForTtftMs` in `onboarding_rules.dart`): `<800` ms snappy, `800..=2500` balanced, `>2500` deep. Boundary values 800 and 2500 are balanced.

## Draft vs committed state

- The draft is a persisted settings blob: `OnboardingDraftStore.save` PATCHes `onboarding/v3-draft` inside the daemon `onboarding` settings section (`crates/anima-daemon/src/core.rs` recursive merge), sending only the draft key so sibling flags survive. Treat it as wizard input data; do not infer committed card/session state from its presence.
- `OnboardingDraftStore.load` returns a factory `OnboardingDraft` when `settingsGet` throws (unreachable/unreadable section) and writes nothing back; `save` and `markSkipped` propagate RPC errors to the caller. There is no `markCompleted`: completion is written only by the daemon's `onboarding.commit_starter` verb.

## Starter card commit (atomic daemon verb)

`StarterCardCommit.commit()` is the invariant:

1. Resolve `starter` (catalog fallback) and `companionName` (trimmed draft name, else starter name).
2. `buildDocument()` calls `buildStarterCardDocument` with draft `llmProvider ?? 'openai'` and `llmModel ?? 'default'`.
3. `commit()` calls `DaemonClient.onboardingCommitStarter` — the gated daemon verb `onboarding.commit_starter` — with only the companion name and that document. It is the sole daemon write of the commit: no `cards.create`, no `settings.set` fallback.
4. Daemon-side, `CoreService::onboarding_commit_starter` (`crates/anima-daemon/src/core.rs`) merges a flags-only PATCH (`onboarding/v3-completed: true`, `onboarding/v3-skipped: false`) through the same `merged_section` + typed-validation path as `settings.set`, preserving the draft, module toggles and stored unknown keys. The store then lands the card insert and the settings upsert in one SQLite transaction (`create_card_and_set_setting` in `crates/anima-store/src/lib.rs`), and `settings.changed` is emitted only after that transaction commits.

Any failure before or inside that transaction rolls back both writes: no orphan card and no completion flag without its card, so a failed commit simply reopens the wizard next launch and a retry is safe. The former client-sequenced pair (`cards.create`, then `OnboardingDraftStore.markCompleted()` in a second flags-only `settings.set`) is retired, and `markCompleted` is removed. `onboarding/v3-skipped` written by `OnboardingDraftStore.markSkipped()` remains the explicit setup-later dismissal and is not completion. Card document/format bugs belong to [`airi-card-schema`](../airi-card-schema/SKILL.md) (`.agents/skills/airi-card-schema/SKILL.md`); library/import UI belongs to [`airi-card-manager-hub`](../airi-card-manager-hub/SKILL.md) (`.agents/skills/airi-card-manager-hub/SKILL.md`).

## Symptom map

- Wizard reopens after finishing: the single `onboarding.commit_starter` call failed (validation, transport, or store) — the transaction rolled back, so neither the card nor the completion flag exists and a retry cannot duplicate an orphan. Also confirm `save` did not overwrite flags: it sends only `onboarding/v3-draft`.
- A step appears/disappears unexpectedly: compare `OnboardingStepDef.moduleKey`, the archetype preset, and any persisted `modules` overlay; check `hasNoVessel` for `vessel`.
- Wrong voice after engine switch: normalization order or the Moss-to-Pocket fallback was bypassed.
- Wrong initial provider: precedence above was reordered, or an empty `available_providers[0]` was treated as a provider id / skipped to a later entry instead of falling back to `openai`.
- Pacing preset off by one step: TTFT boundary treated as exclusive; 800/2500 ms are balanced.

## Verify

**Red→Green TDD:** Start any bug fix or behavior change here with the smallest failing scoped test below (`red_cmd` → minimal fix → `green_cmd`). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart coverage/diff-coverage ratchet: `scripts/check-diff-coverage.py`, `.github/coverage-floor.json`.
TDD anchors: `apps/flutter/test/tdd/w299_onboarding_rules_tdd_test.dart`, `apps/flutter/test/tdd/w191_onboarding_flow_tdd_test.dart`, `apps/flutter/test/tdd/w192_onboarding_step_view_tdd_test.dart`.

From `apps/flutter`: `flutter test test/onboarding_rules_parity_test.dart` pins the Dart rules for catalog order, fallback, voice pins, provider precedence, and TTFT boundaries. The former Rust `onboarding_rules` mirror tests retired with the Rust copy in w7409. These are pure-rule tests: they do not prove the starter commit or wizard rendering — `flutter test test/onboarding_starter_commit_test.dart` covers the Dart side (exactly one `onboarding.commit_starter` write, and a failed commit makes no second write attempt), and daemon atomicity is pinned by the `onboarding_commit_starter_*` tests in `crates/anima-daemon/src/core.rs` and `crates/anima-daemon/src/gateway.rs` (card + flags together, draft preserved, rollback on failure).

