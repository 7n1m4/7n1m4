# Caption Widget & Overlay System — Architecture

> **Current paths:** Rune uses `apps/anima/src/stage/captions.rs`. Flutter retains `apps/flutter/lib/legacy/captions/stage_caption_overlay.dart`. The Electron caption window + BroadcastChannel Sentence-Sync design below was deleted (web-death C1-C3, 2026-12-13) and survives as the historical record.

Architecture-level pointer. The capability is AIRI's subtitle/caption overlay: an Electron
caption window plus a shared typography panel, driven by the Sentence Sync
BroadcastChannel protocol that animates subtitle segments in lock-step with TTS playback.

Source of truth for the file map, settings/docking/theme behavior (v4+), the
`airi-caption-overlay` channel and `CaptionSegment` schema, the Sentence Sync protocol and
client integration rules now lives in
`packages/stage-ui/src/components/scenes/README.md` §1–3.

Historical status: implemented and in use; the head-tethered in-scene plank is covered
separately in `docs/design-head-tethered-captions.md`.

## Relevant Skills

- [[airi-caption-subsystem]]
