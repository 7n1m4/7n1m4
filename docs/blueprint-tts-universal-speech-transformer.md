# Universal Speech Transformer — Architecture

Architecture-level pointer. The capability is the UST middleware that cleans and normalizes
text before any TTS dispatch so roleplay markup, emoji and kaomoji are not vocalized by
standard cloud providers.

Source of truth now lives in the Flutter port [`apps/flutter/lib/speech/ust_transform.dart`](../apps/flutter/lib/speech/ust_transform.dart) (vendor-neutral UST applied before TTS; port of the deleted `applyUSTTransformations` in `packages/stage-ui/src/stores/modules/speech.ts`). The former code-colocated README was deleted with `packages/stage-ui`.

Historical status: implemented (UST V2/V3 rule set) with per-profile settings and a
playground preview.

## Relevant Skills

- [[airi-audio-pipeline]]
