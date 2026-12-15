---
name: airi-onboarding-v3
description: >-
  Build/debug first-run onboarding V3: trace step rules, archetype module pruning, draft store, quick-start provider/voice/pacing selection, and starter card atomic commit; card format uses airi-card-schema.
---

# AIRI Onboarding V3

Rust daemon owns persistence; Flutter is the sole UI and the sole home of the quick-start rules. Keep step order and commit ordering in the Dart wizard.

## Owners

- `apps/flutter/lib/features/onboarding/onboarding_rules.dart`: sole truth for the frozen pure quick-start rules (`starterCompanions`, `starterCompanion`, `normalizeSpeechProviderId`, `companionVoice`, `initialLlmProvider`, `pacingForTtftMs`, `StarterCompanion`, `PacingPreset`). Owns no store, daemon verb, wire type, or UI state. The former Rust mirror `crates/anima-core/src/onboarding_rules.rs` (`STARTER_COMPANIONS`, `starter_companion`, `companion_voice`, `initial_llm_provider`, `pacing_for_ttft_ms`, core `normalize_speech_provider_id`) retired in w7409; the daemon's own live `normalize_speech_provider_id` in `crates/anima-daemon/src/core.rs` is a different copy and stays live.
- `crates/anima-core/src/settings.rs`: `onboarding_module_preset` archetype bundles the Flutter preset mirrors.
- `apps/flutter/lib/features/onboarding/step_defs.dart`: `OnboardingStepId`, `onboardingStepDefs`, `activeOnboardingSteps`. Canonical order: `welcome, triage, appearance, experience, profile, vessel, consciousness, persona, hearing, speech, thinking, emotions, vision, screen, proactivity, artistry, memory, tools, finale` (19 ids).
- `apps/flutter/lib/features/onboarding/draft_store.dart`: `OnboardingDraft`, `OnboardingDraftStore`, `onboardingModulePreset`, `onboardingModuleKeys`.
- `apps/flutter/lib/features/onboarding/onboarding_flow.dart` and `first_run_gate.dart`: wizard shell and whether first-run still shows.
- `apps/flutter/lib/features/onboarding/use_starter_card_commit.dart`: `StarterCardCommit`, `buildDocument`, `commit`.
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
- `OnboardingDraftStore.load` returns a factory `OnboardingDraft` when `settingsGet` throws (unreachable/unreadable section) and writes nothing back; `save`/`markCompleted` propagate RPC errors to the caller.

## Starter card commit (sequential, not transactional)

`StarterCardCommit.commit()` is the invariant, in this order:

1. Resolve `starter` (catalog fallback) and `companionName` (trimmed draft name, else starter name).
2. `buildDocument()` calls `buildStarterCardDocument` with draft `llmProvider ?? 'openai'` and `llmModel ?? 'default'`.
3. `DaemonClient.cardsCreate` (`cards.create`) creates the persona, vessel binding, and Turn 0 greeting document first.
4. Only on success, `OnboardingDraftStore.markCompleted()` writes `onboarding/v3-completed` (and `onboarding/v3-skipped: false`) in a second, flags-only `settings.set`.

There is no transaction or rollback across the two RPCs. If `cards.create` fails, no completion flag is written and the wizard reopens next launch. If `cards.create` succeeds but the second `settings.set` in `markCompleted` fails, the real created card stays in the daemon while `onboarding/v3-completed` remains unset — the wizard reopens over an already-created companion, and a retry creates another card. `onboarding/v3-skipped` is the explicit setup-later dismissal and is not completion. Card document/format bugs belong to [`airi-card-schema`](../airi-card-schema/SKILL.md) (`.agents/skills/airi-card-schema/SKILL.md`); library/import UI belongs to [`airi-card-manager-hub`](../airi-card-manager-hub/SKILL.md) (`.agents/skills/airi-card-manager-hub/SKILL.md`).

## Symptom map

- Wizard reopens after finishing: check which RPC failed — `cards.create` failure leaves flags untouched (no card); `markCompleted` `settings.set` failure after a successful `cards.create` leaves the created card behind with completion unset (no rollback; retry duplicates). Also confirm `save` did not overwrite flags: it sends only `onboarding/v3-draft`.
- A step appears/disappears unexpectedly: compare `OnboardingStepDef.moduleKey`, the archetype preset, and any persisted `modules` overlay; check `hasNoVessel` for `vessel`.
- Wrong voice after engine switch: normalization order or the Moss-to-Pocket fallback was bypassed.
- Wrong initial provider: precedence above was reordered, or an empty `available_providers[0]` was treated as a provider id / skipped to a later entry instead of falling back to `openai`.
- Pacing preset off by one step: TTFT boundary treated as exclusive; 800/2500 ms are balanced.

## Verify

From `apps/flutter`: `flutter test test/onboarding_rules_parity_test.dart` pins the Dart rules for catalog order, fallback, voice pins, provider precedence, and TTFT boundaries. The former Rust `onboarding_rules` mirror tests retired with the Rust copy in w7409. These are pure-rule tests: they do not prove daemon commit ordering or wizard rendering.

