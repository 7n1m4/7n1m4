/**
 * Captures DSL entries from a raw Live2D manifest (`FileReferences.Motions`)
 * as headless `DslMotionGroup[]`.
 *
 * Vendored from the deleted `packages/stage-ui-live2d/src/runtime/dsl-capture.ts`
 * (web-death C3, `f40c2d277`): the renderer dropped motion entries without a
 * `File`/`file` during its ZipLoader sanitize step, and those exact entries
 * carry the DSL's `VarFloats` / `Choices` / `change_cos` payloads. This module
 * reads the same raw manifest object so the engine sees everything the
 * renderer discarded (plus renderable entries, which can carry DSL fields too).
 */

import type { DslEntry, DslMotionGroup } from './types'

/**
 * Convert one manifest motion entry into a `DslEntry`. Manifest keys are preserved
 * verbatim (PascalCase) since the runtime's DslEntry is structurally identical.
 * Returns undefined for `null`/non-object entries only — empty objects are kept as
 * pass-through entries (they still may define `NextMtn` via the group chain).
 */
function toDslEntry(raw: unknown): DslEntry | undefined {
  if (raw == null || typeof raw !== 'object')
    return undefined
  // The manifest shape already matches DslEntry (PascalCase keys + index signature).
  // Spread to detach from the renderer's mutable settings object.
  return { ...(raw as DslEntry) }
}

/**
 * Build DSL motion groups from a manifest's `motions` map.
 * `motions` is `{ [groupName]: entry[] }`. Order within a group is preserved (entries
 * are positional — `Next:idx` selects by index).
 */
export function captureDslGroups(motions: unknown): DslMotionGroup[] {
  if (motions == null || typeof motions !== 'object')
    return []

  const groups: DslMotionGroup[] = []
  for (const [name, entries] of Object.entries(motions as Record<string, unknown>)) {
    if (!Array.isArray(entries))
      continue
    const dslEntries = entries
      .map(toDslEntry)
      .filter((e): e is DslEntry => e !== undefined)
    groups.push({ name, entries: dslEntries })
  }
  return groups
}

/** Whether a group list carries any DSL payload beyond plain renderable motions. */
export function hasDslPayload(groups: readonly DslMotionGroup[]): boolean {
  return groups.some(g => g.entries.some(e =>
    e.VarFloats !== undefined
    || e.Choices !== undefined
    || e.Command !== undefined
    || e.PostCommand !== undefined
    || e.NextMtn !== undefined
    || e.Intimacy !== undefined
    || e.TimeLimit !== undefined,
  ))
}
