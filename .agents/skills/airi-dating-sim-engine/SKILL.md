---
name: airi-dating-sim-engine
description: >-
  Implement/debug dating-sim evaluation, choices, mood/intimacy, storylines,
  narrative generation, persisted state and Flutter dating screen. Prompt
  composition uses airi-prompt-builder-engine; settings use airi-settings.
---

# Dating Sim Engine (Rust daemon + Flutter UI)

Daemon owns state, evaluation, and narrative generation. Flutter only renders daemon replies and persists fail-soft.

## Ownership map

| Concern | Exact source |
|---|---|
| Pure metrics, mood, timer | `crates/anima-core/src/dating_sim.rs`: `Variables`, `Variable`, `MoodState`, `DatingSim::{enable,disable,toggle,reset}`, `Variables::{get,set,mood}`. (`apply_delta`, `tick_timer`, and `TimerOutcome` retired; evaluation applies and clamps deltas inline in `evaluate_parameters`.) |
| LLM payload parsing/evaluation | `crates/anima-core/src/dating_sim_choices.rs`: `extract_json_object`, `parse_choices`, `evaluate_parameters`, `narrative_prompt`, `parse_narrative`, `LiveChoice`, `ParameterOutcome`, `NarrativeOutcome` |
| Storyline presets/scripts | `crates/anima-core/src/storylines.rs`: `StorylinePreset`, `storyline_preset`, `ScriptCue`, `evaluate_condition`, `execute_assignment`, `execute_script` |
| Persisted per-character state | `crates/anima-core/src/dating_sim.rs`: `DatingSimService` over `anima_store::DatingSimStateRepo` (`dating_sim_state` table, opaque `state_json`) |
| Daemon verbs | `crates/anima-daemon/src/gateway.rs`: `dating_sim.get`, `dating_sim.set` (gated), `dating_sim.evaluate`, `dating_sim.generate_narrative` (gated) |
| Wire types | `crates/anima-channel/src/wire.rs`: `dating_sim_premise`, `dating_sim_appearances`, `dating_sim_scene`; `DatingSimGenerateNarrativeRequest` / reply |
| Flutter UI | `apps/flutter/lib/features/dating_sim/dating_screen.dart`: `DatingScreen`, `boundedDatingContext` |
| Flutter client | `apps/flutter/lib/daemon_client/daemon_client.dart`: `datingSimGet`, `datingSimSet`, `datingSimEvaluate`, narrative call |
| Settings values | `crates/anima-core/src/settings.rs`: `DatingSimSettings` (`settings/dating-sim`, the validation/normalization authority). The former Flutter `dating_sim_values.dart` (`validateDatingSim`/`normalizeDatingSim`) retired in w7378 D1 — do not look for a Dart twin. |

## Invariants

- `Variables::default` is exact: intimacy `0`, tension `50`, action_points `5`, time_of_day `12`, timer/scores/turns `0`. `get`/`set` never clamp; evaluator clamps intimacy/tension to `0..=100` after applying deltas (`evaluate_parameters`).
- Mood (`Variables::mood`, strict): `Max` iff intimacy>80 and tension>80; else `High` iff tension>60; `Low` iff tension<30; else `Normal`. Boundary: intimacy=80, tension=81 is `High` (not `Max`, because intimacy is not >80).
- `DatingSim::disable` resets metrics and clears `enabled`; `enable` does not reset. There is no live countdown tick: the former timer tick retired, and the `Timer` variable is a plain metric set via `Variables::set`.
- Saved metadata != active playback: `dating_sim.get`/`dating_sim.set` persist opaque `state_json` per `character_id` in the daemon store. `_load` rehydrates `characterId`, `universeId`, `mood`, `intimacy`, `transcript`, `subtitle`, `choices` (unreadable state renders empty, fail-soft). `_persist` writes JSON with `characterId`/`universeId`/`mood`/`intimacy` only when non-null, plus always `transcript`, `subtitle`, `choices`; it is awaited after every `_choose` attempt, including a failed `datingSimGenerateNarrative`. A persist failure is swallowed (`on Object`) and never blocks or re-renders the turn; the already-rendered `_subtitle`/`_choices` stay, and on narrative error `_unavailable` shows `Narrative unavailable: ...` and hides choice buttons. Settings (`DatingSimSettings`) are separate persisted preferences, not game progress.
- `dating_sim.evaluate` is pure text-in/metrics-out: first `{`..last `}` JSON, missing/non-numeric deltas leave values untouched, magnitude beyond the prompt's suggested -20..20 is accepted then clamped.
- `dating_sim.generate_narrative`: daemon resolves provider from `chat-provider` settings / `resolve_provider`; client credentials (`apiKey`, `api_key`, `baseUrl`, `base_url`) are rejected. Context must be non-empty and <=8 KiB (screen: `boundedDatingContext`, tail kept). Reply caps: subtitle 4 KiB, choice 512 B, max 4 choices; empty subtitle/choices fail validation without echoing raw model text.
- Chat prompt: when a storyline is active, wire `dating_sim_premise`/`dating_sim_appearances`/`dating_sim_scene` replace the card scenario section (see `airi-prompt-builder-engine`); do not reintroduce a Flutter-side scenario override.

## Symptoms -> actions

1. Mood/score wrong at boundary -> check strict comparisons in `Variables::mood` and clamping only in `evaluate_parameters`; do not clamp in `set`.
2. Choices missing/empty -> `parse_narrative`/`parse_choices`: `topics.slice(0,4)` semantics, string topics get zero weights, ids `t{index}`; empty subtitle or no choices is an error shown as unavailable, never invented content.
3. State lost on restart -> confirm `datingSimSet` succeeded and `character_id` matches `dating_sim.get`; screen persistence is fail-soft, so a failed write silently keeps only local transcript.
4. Narrative 401/empty -> provider resolution in gateway, not client headers; credentials on the wire are rejected by design.
5. Settings rejected -> daemon `DatingSimSettings` validation fails closed on present invalid fields, fills absent keys with defaults, and preserves unknown keys; there is no Flutter validator to fix.

## Verification

**Red→Green (required):** any bug fix or behavior change starts with the smallest failing scoped test below (`cargo test -p anima-core --lib dating_sim --locked` shows red → minimal fix → re-run shows green). Full contract: [airi-code-testing-hygiene](../airi-code-testing-hygiene/SKILL.md); Dart changes must also clear the diff-coverage ratchet (`scripts/check-diff-coverage.py`, `.github/coverage-floor.json`).

```bash
cargo test -p anima-core --lib dating_sim --locked
```

Run from repo root; expect dating_sim/dating_sim_choices unit tests (mood boundaries, defaults, evaluator clamping) to pass. (The former standalone `storylines` filter retired with that module; storyline coverage lives in the dating_sim tests.)

```bash
flutter test test/dating_screen_test.dart test/e2e_dating_sim_evaluate_test.dart
```

Run from `apps/flutter`; expect `DatingScreen` render/load and `dating_sim.evaluate` roundtrip over `ScriptedTransport` to pass with no socket/daemon.

## Peers

- Prompt assembly/grounding: `airi-prompt-builder-engine`
- Settings sections/catalog: `airi-settings`
