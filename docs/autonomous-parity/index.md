# Autonomous parity loop wiki — SUPERSEDED (2026-12-06)

> [!WARNING]
> **Superseded.** This wiki is retained as a dated historical record only. The
> autonomous scan → improve → verify loop it describes is no longer the tracking
> mechanism: parity state lives in
> [`docs/feature-parity-checklist.md`](../feature-parity-checklist.md) (per-capability
> Flutter status), the ranked gaps live in
> [`docs/reports/port-audit-2026-12-06.md`](../reports/port-audit-2026-12-06.md),
> and durable execution state lives in the wave log. The last dated entry in
> `parity-loop-log.md` is 2026-11-27; nothing after that was recorded here.
> Do not cite this wiki as current status, and do not add new rounds to it.

## Decisions and goals

- [Parity loop charter](./parity-loop-charter.md) — the standing scan → improve → verify loop, scope, and guardrails (historical).

## Subsystem notes

- [Rust daemon ↔ Flutter ↔ Vue parity surfaces](./parity-surfaces.md) — the surfaces checked each scan and where the behaviour reference lives (historical).

## Session logs

- [Parity loop log](./parity-loop-log.md) — dated, commit-cited rounds and their outcomes; ends 2026-11-27.
