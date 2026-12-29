---
name: airi-onboarding-v3
description: >-
  Trace Rune first-run setup, Quick Start, guided module and vessel choices,
  saved drafts, provider, voice and pacing defaults, Setup Later and the
  atomic local starter-card commit. Diagnose restart and retry behavior.
---

# First-run companion setup

`apps/anima/src/onboarding.rs` owns the step order, navigation and saves.
`apps/anima/src/onboarding/pages.rs` renders the choices and review page.
`onboarding/guidance.rs` contains shortcuts for those same fields. Reopening
setup must refresh inherited profile text without replacing authored blanks.
`crates/anima-runtime/src/onboarding.rs` owns `onboarding_state`,
`skip_onboarding` and `commit_starter`. Use these typed local calls and follow
[AGENTS.md](../../../AGENTS.md). `apps/flutter/lib/features/onboarding/` is
historical comparison material, not a client to invoke.

## Follow the user's choices

- `OnboardingSettings` and `onboarding_module_preset` in
  `crates/anima-core/src/settings.rs` normalize defaults, legacy archetypes and
  module overlays and scrub credentials. Don't log a draft. Completion takes
  precedence over an explicit skip. A draft or existing card alone doesn't
  bypass setup; a storage error is not a fresh profile.
- `Setup::visible` filters the 19 steps by module and omits Vessel for Quiet.
  `path` narrows Quick Start further. Use step IDs, not indices; a restored
  hidden step returns to Experience. The wizard saves edits before advancing,
  skipping or launching. Trace `save_onboarding_draft` in the runtime's
  `settings.rs`: missing fields inherit defaults for display, but do not
  overwrite existing profile data. An edited field can be deliberately cleared
  or set to the displayed default. Preserve that distinction across restart.
  `Setup Later` persists dismissal, not completion, and creates no card. Back
  from a Settings visit must not write another dismissal.
- The `onboarding/starters.rs` catalog is ReLU (`default`), Dr. Aria (`aria`), Lupin
  (`lupin`). Legacy `relu` and unknown IDs resolve to ReLU. Blank names use
  the starter name. Preview and Launch must use the same nonblank opening.
  A whitespace-only template gets a neutral greeting, not a missing card.
  An absent vessel follows the starter; an explicit empty
  selection or Quiet means no body. Picking a fixed starter model by name
  pins its ID even when changing persona; it does not install the model.
  Choosing a catalog row in `onboarding/vessel.rs` also pins its revision.
  A renamed or replaced descriptor requires a fresh choice, not a silent
  switch to another row. Discovery, filter changes and review are read-only.
  Preserve both `modules.displayModelId`
  and `active_state.displayModelId` in the [card](../airi-card-schema/SKILL.md).
- Import is a separate, explicit library write. Desktop paths stay local;
  provider documents are copied into the profile. An available file is not
  proof a renderer can load it. Resetting the draft does not delete the import.
  An unsupported file such as FBX must leave the reviewed selection alone.
  Distinguish a format icon from availability or permission to ship the file.
  Recheck routing, interests and the reviewed model on Launch.
- Clearing a provider or model control removes its draft override. Match exact
  account IDs, never engine names embedded in custom IDs. In
  `onboarding/selection.rs`, distinguish an explicit `llmProvider` in a restored
  draft from `initial_provider` choosing for a fresh setup. An old selection
  does not authorize a different provider. Check [adapter support](../airi-provider-core-registry/SKILL.md)
  separately for chat, hearing and speech. Keep credentials in provider settings.
- `stage_preferences` maps the old Kokoro `q4` and Whisper
  `onnx-community/whisper-tiny` factory hints to native defaults, not file
  paths. `crates/anima-runtime/src/engines.rs` resolves configured assets.
  On restore, prefer a nonblank `ttsProvider`, then the old `speechProvider`,
  before applying factory defaults. A virtual voice ID names a local profile.
  Switching to a direct provider must clear that ID and the incompatible model,
  including when Launch would otherwise inherit a saved virtual voice. A voice
  entered after switching overrides the starter. OpenAI STT uses
  `openai-audio-transcription`. Pocket and Moss preferences do not imply playback.
  Disabled speech turns off
  automatic playback; setup must not force it back on.
- The Thinking step accepts a known first-token delay. Applying its suggestion
  selects Snappy below 800 ms, Balanced at 800–2500 ms inclusive, or Deep
  above that range. Nothing times a request or contacts a provider. The
  saved `pacingPreset` maps `deep` to `deep_cot`, `snappy` to itself and
  other presets to balanced. Thinking gates `acting.pacing.enabled`.
- The hearing step explains processing location. Keep local files and the optional
  managed Whisper choice distinct. Follow `onboarding/downloads.rs` for file
  verification, cancellation and retry. Check the engine separately. Use in-app
  microphone controls, not lock keys. On the analysis step, downloading Moondream
  is not a capture grant or evidence of working inference.
- Screen interest is a preference, not permission. Follow `onboarding/awareness.rs`
  and [sensory consent](../airi-proactivity-sensory-telemetry/SKILL.md). **Allow listing**
  can share metadata including titles for all Wayland windows, even after the
  user picks a source. Only **Start** begins the temporary app-label preview.
  Pause, leaving the step or a reported hide ends access. Returning to setup
  must not restore a listing, selection or active label, even after a failed save.
- Check `onboarding/tools.rs` for saved account and server status. Enabled
  servers are not running tools.
  A discovered count describes the current running sessions only. Refreshing
  setup must not start a server, discover tools or authorize their execution.
  Testing listening or playing a sample is a separate action on the relevant
  step. Cancel that work on a change, navigation, hiding or shutdown.
  Launch alone must not start the microphone, run tools or download models.

## Check durability, not just navigation

`commit_starter` validates and stages preferences, then inserts the trusted
CCv3 card, active selection, provider choices and completion flags together in
one SQLite transaction. Publish changes only after commit. A rejected write
must retain the wizard for retry with no orphan card. Repeated launches return
the existing active ID; missing active state is an error, not permission to
recreate a companion.

Focused coordinator checks:

```sh
cargo test --locked -p anima-app --features ui-test --test onboarding --test onboarding_flow --test first_run --test onboarding-legacy-f
cargo test --locked -p anima-runtime --test onboarding --test onboarding_drafts --test onboarding_selection --test starter_catalog
```

Inspect reopened card identity, voice, model hints, pacing and settings after
both a successful launch and a failed write followed by retry.
