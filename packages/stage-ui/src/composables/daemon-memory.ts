import type { EchoChip } from '../types/echo-chip'
import type { ShortTermMemoryBlock } from '../types/short-term-memory'
import type { TextJournalEntry, TextJournalEntrySource, TextJournalEntryType } from '../types/text-journal'

import { estimateTokens } from '@proj-anima/stage-shared'

import { LOCAL_USER_ID } from '../local-user'
import { daemonRequest, hasDaemon } from './daemon-rpc'

/**
 * Daemon-backed memory reads and writes.
 *
 * The daemon's SQLite store owns short-term summaries (`stmm.*`), the
 * append-only text journal (`journal.*`) and the retrieval availability flag
 * (`retrieval.status`) — see `crates/anima-daemon/src/gateway.rs`. This module
 * is the renderer seam for those verbs: it puts the right frame on the wire and
 * normalizes the daemon's snake_case rows into the `ShortTermMemoryBlock` /
 * `TextJournalEntry` shapes the Vue stores already use.
 *
 * Deliberately stateless: no caching and no localStorage fallback. Callers keep
 * their IndexedDB/localStorage copy as the cache and decide what to do when the
 * daemon is absent; transport errors propagate.
 */

/** One `summaries` row as `stmm.list` serializes it (snake_case, straight from the store). */
export interface DaemonSummary {
  id: string
  /** Local calendar day key, `YYYY-MM-DD`. */
  day: string
  /** Markdown summary body. */
  content: string
  /** Sessions distilled into this block. */
  sourceSessionIds: string[]
  /** Estimated token count of `content`. */
  tokenEstimate: number
  /** Created timestamp, ms since epoch. */
  createdAt: number
  /** Scope columns (daemon may send snake_case or camelCase); absent on legacy/global rows. */
  characterId?: string
  character_id?: string
  universeId?: string
  universe_id?: string
}

/** One `journal_entries` row as `journal.search` serializes it. */
export interface DaemonJournalEntry {
  id: string
  /** `note` | `dream` | `milestone` | `summary`. */
  kind: string
  content: string
  createdAt: number
  updatedAt: number
  /** Scope columns (daemon may send snake_case or camelCase). */
  characterId?: string
  character_id?: string
  universeId?: string
  universe_id?: string
}

/** `data` payload of a `stmm.list` reply. */
interface StmmListReply {
  summaries?: unknown
}

/** `data` payload of a `stmm.rebuild` reply. */
interface StmmRebuildReply {
  created?: unknown
  updated?: unknown
  skipped?: unknown
  pruned?: unknown
  ok?: unknown
}

/** `data` payload of a `journal.append` reply. */
interface JournalAppendReply {
  id?: unknown
}

/** `data` payload of a `journal.search` reply. */
interface JournalSearchReply {
  entries?: unknown
  truncated?: unknown
}

/** `data` payload of a `retrieval.status` reply. */
interface RetrievalStatusReply {
  available?: unknown
}

/** Journal kinds the daemon accepts; anything else is stored as `note`. */
const DAEMON_JOURNAL_KINDS: Record<string, true> = { note: true, dream: true, milestone: true, summary: true }

function asRecord(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' ? value as Record<string, unknown> : {}
}

/** Millisecond timestamps only; anything else falls back to `fallback`. */
function asTimestamp(value: unknown, fallback: number): number {
  if (typeof value === 'number' && Number.isFinite(value))
    return value
  if (typeof value === 'string') {
    const parsed = Number(value)
    if (Number.isFinite(parsed))
      return parsed
  }
  return fallback
}

function asStringArray(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : []
}

/** Optional STMM scope filter (R-047); either spelling is accepted on the wire. */
export interface DaemonStmmScope {
  characterId?: string
  character_id?: string
  universeId?: string
  universe_id?: string
}

/**
 * Add the optional scope to an `stmm.*` payload. The gateway accepts both
 * `character_id`/`characterId` and `universe_id`/`universeId`; snake_case goes
 * on the wire like the journal helpers. `'global'` is the store's sentinel for
 * the unscoped universe bucket and is omitted: daemon-side an absent filter
 * matches the NULL-scope (legacy/global) rows and unstamped sessions.
 */
function addStmmScope(payload: Record<string, unknown>, scope?: DaemonStmmScope): void {
  const characterId = (scope?.characterId ?? scope?.character_id ?? '').trim()
  if (characterId)
    payload.character_id = characterId
  const universeId = (scope?.universeId ?? scope?.universe_id ?? '').trim()
  if (universeId && universeId !== 'global')
    payload.universe_id = universeId
}

/** Normalize one `stmm.list` row, tolerating both snake_case and camelCase keys. */
function normalizeSummary(value: unknown): DaemonSummary {
  const row = asRecord(value)
  const characterId = typeof (row.character_id ?? row.characterId) === 'string' ? (row.character_id ?? row.characterId) as string : undefined
  const universeId = typeof (row.universe_id ?? row.universeId) === 'string' ? (row.universe_id ?? row.universeId) as string : undefined
  return {
    id: typeof row.id === 'string' ? row.id : '',
    day: typeof row.day === 'string' ? row.day : typeof row.date === 'string' ? row.date : '',
    content: typeof row.content === 'string' ? row.content : typeof row.summary === 'string' ? row.summary : '',
    sourceSessionIds: asStringArray(row.source_session_ids ?? row.sourceSessionIds),
    tokenEstimate: typeof row.token_estimate === 'number' && Number.isFinite(row.token_estimate) ? row.token_estimate : typeof row.tokenEstimate === 'number' && Number.isFinite(row.tokenEstimate) ? row.tokenEstimate : 0,
    createdAt: asTimestamp(row.created_at ?? row.createdAt, Date.now()),
    characterId,
    character_id: characterId,
    universeId,
    universe_id: universeId,
  }
}

/** Normalize one `journal.search` row. */
function normalizeJournalEntry(value: unknown): DaemonJournalEntry {
  const row = asRecord(value)
  const createdAt = asTimestamp(row.created_at ?? row.createdAt, Date.now())
  const characterId = typeof (row.character_id ?? row.characterId) === 'string' ? (row.character_id ?? row.characterId) as string : undefined
  const universeId = typeof (row.universe_id ?? row.universeId) === 'string' ? (row.universe_id ?? row.universeId) as string : undefined
  return {
    id: typeof row.id === 'string' ? row.id : '',
    kind: (typeof row.kind === 'string' ? row.kind : 'note') || 'note',
    content: typeof row.content === 'string' ? row.content : '',
    createdAt,
    // Append-only rows are never mutated; `updated_at` is stored equal to
    // `created_at`, so a missing column means "never updated".
    updatedAt: asTimestamp(row.updated_at ?? row.updatedAt, createdAt),
    characterId,
    character_id: characterId,
    universeId,
    universe_id: universeId,
  }
}

/**
 * Whether this stage ever talks to a daemon. Stage-web (no daemon) returns
 * false; the caller falls back to its local memory cache.
 */
export function hasDaemonMemory(): boolean {
  return hasDaemon()
}

/** Read the most recent daily summary blocks, newest first. An absent scope reads every row (legacy/global included). */
export async function listDaemonSummaries(limit?: number, scope?: DaemonStmmScope): Promise<DaemonSummary[]> {
  const payload: Record<string, unknown> = {}
  if (limit !== undefined)
    payload.limit = limit
  addStmmScope(payload, scope)

  const reply = await daemonRequest<StmmListReply>('stmm.list', payload)
  const summaries = asRecord(reply).summaries
  if (!Array.isArray(summaries))
    return []

  return summaries.map(normalizeSummary)
}

/** Prune stale summary blocks; the daemon owns the rebuild policy. The optional scope buckets sessions per character/universe (R-047). */
export async function rebuildDaemonShortTermMemory(
  options?: string | { providerId?: string, provider_id?: string, model?: string, characterId?: string, character_id?: string, universeId?: string, universe_id?: string },
  modelArg?: string,
): Promise<{ ok: boolean, created: number, updated: number, skipped: number, pruned: number }> {
  const opts = typeof options === 'string' ? { providerId: options } : (options ?? {})
  const providerId = (opts.providerId ?? opts.provider_id ?? '').trim()
  const model = (modelArg ?? opts.model ?? '').trim()
  const payload: Record<string, unknown> = {}
  if (providerId)
    payload.provider_id = providerId
  if (model)
    payload.model = model
  addStmmScope(payload, opts)
  const reply = asRecord(await daemonRequest<StmmRebuildReply>('stmm.rebuild', payload))
  const asCount = (value: unknown) => (typeof value === 'number' && Number.isFinite(value) ? value : 0)
  return {
    ok: reply.ok === true || (reply.created !== undefined || reply.updated !== undefined || reply.skipped !== undefined || reply.pruned !== undefined),
    created: asCount(reply.created),
    updated: asCount(reply.updated),
    skipped: asCount(reply.skipped),
    pruned: asCount(reply.pruned),
  }
}

/** `data` payload of a `stmm.upsert` reply. */
interface StmmUpsertReply {
  upserted?: unknown
}

/** Daemon cap on blocks per `stmm.upsert` call (`STMM_UPSERT_MAX_BLOCKS`). */
const STMM_UPSERT_CHUNK_SIZE = 100

/** One `stmm.upsert` block, in the daemon's wire shape. */
interface DaemonSummaryUpsertBlock {
  id: string
  day: string
  content: string
  tokenEstimate: number
  sourceSessionIds: string[]
  createdAt: number
  /** Owning character (R-047); omitted = legacy/global row. */
  characterId?: string
  /** Owning universe (R-047); omitted = legacy/global row. */
  universeId?: string
}

/**
 * Persist store blocks through the daemon-owned summary store.
 *
 * Each block stamps its character/universe scope (R-047) so scoped
 * `stmm.list` reads round-trip without the local cache; the store's
 * `'global'` universe sentinel is omitted (NULL = global row). Blocks are
 * sent in chunks of {@link STMM_UPSERT_CHUNK_SIZE} because the daemon
 * rejects larger batches, and an empty batch is never sent.
 */
export async function upsertDaemonSummaries(blocks: ShortTermMemoryBlock[]): Promise<number> {
  let upserted = 0

  for (let offset = 0; offset < blocks.length; offset += STMM_UPSERT_CHUNK_SIZE) {
    const chunk: DaemonSummaryUpsertBlock[] = blocks.slice(offset, offset + STMM_UPSERT_CHUNK_SIZE).map((block) => {
      const wire: DaemonSummaryUpsertBlock = {
        id: block.id,
        day: block.date,
        content: block.summary,
        tokenEstimate: block.estimatedTokens,
        sourceSessionIds: block.sessionId ? [block.sessionId] : [],
        createdAt: block.createdAt,
      }
      const characterId = block.characterId?.trim()
      if (characterId)
        wire.characterId = characterId
      const universeId = block.universeId?.trim()
      if (universeId && universeId !== 'global')
        wire.universeId = universeId
      return wire
    })
    const reply = asRecord(await daemonRequest<StmmUpsertReply>('stmm.upsert', { blocks: chunk }))
    if (typeof reply.upserted === 'number' && Number.isFinite(reply.upserted))
      upserted += reply.upserted
  }

  return upserted
}

/** Append one journal entry and return its new id (empty when the daemon omits it). */
export async function appendDaemonJournalEntry(
  content: string,
  kindOrOptions: string | { kind?: string, embedding?: number[], queryEmbedding?: number[], characterId?: string, character_id?: string, universeId?: string, universe_id?: string } = 'note',
  embedding?: number[],
  characterIdOrOptions?: string | { characterId?: string, character_id?: string, universeId?: string, universe_id?: string },
  universeId?: string,
): Promise<string> {
  let kind = 'note'
  let resolvedEmbedding: number[] | undefined
  if (typeof kindOrOptions === 'string') {
    kind = kindOrOptions
    resolvedEmbedding = embedding
  }
  else if (kindOrOptions && typeof kindOrOptions === 'object') {
    kind = typeof kindOrOptions.kind === 'string' ? kindOrOptions.kind : 'note'
    resolvedEmbedding = kindOrOptions.embedding ?? kindOrOptions.queryEmbedding
  }

  // Resolve scope: allow positional (characterId, universeId) or option bags.
  let resolvedCharacterId: string | undefined
  let resolvedUniverseId: string | undefined
  if (typeof characterIdOrOptions === 'string') {
    resolvedCharacterId = characterIdOrOptions
    resolvedUniverseId = universeId
  }
  else if (characterIdOrOptions && typeof characterIdOrOptions === 'object') {
    resolvedCharacterId = characterIdOrOptions.characterId ?? characterIdOrOptions.character_id
    resolvedUniverseId = characterIdOrOptions.universeId ?? characterIdOrOptions.universe_id
  }
  if (kindOrOptions && typeof kindOrOptions === 'object') {
    resolvedCharacterId = resolvedCharacterId ?? kindOrOptions.characterId ?? kindOrOptions.character_id
    resolvedUniverseId = resolvedUniverseId ?? kindOrOptions.universeId ?? kindOrOptions.universe_id
  }

  const payload: Record<string, unknown> = {
    content,
    kind: DAEMON_JOURNAL_KINDS[kind] ? kind : 'note',
  }
  if (Array.isArray(resolvedEmbedding) && resolvedEmbedding.length > 0)
    payload.embedding = resolvedEmbedding
  if (resolvedCharacterId)
    payload.character_id = resolvedCharacterId
  if (resolvedUniverseId)
    payload.universe_id = resolvedUniverseId

  const reply = asRecord(await daemonRequest<JournalAppendReply>('journal.append', payload))
  return typeof reply.id === 'string' ? reply.id : ''
}

/** Full-text-ish substring search over the daemon's journal, newest first. */
export async function searchDaemonJournal(
  query: string,
  limitOrOptions?: number | { limit?: number, queryEmbedding?: number[], embedding?: number[], query_embedding?: number[], characterId?: string, character_id?: string, universeId?: string, universe_id?: string },
  queryEmbedding?: number[],
  characterId?: string,
  universeId?: string,
): Promise<DaemonJournalEntry[]> {
  let limit: number | undefined
  let resolvedEmbedding: number[] | undefined
  if (typeof limitOrOptions === 'number') {
    limit = limitOrOptions
    resolvedEmbedding = queryEmbedding
  }
  else if (limitOrOptions && typeof limitOrOptions === 'object') {
    limit = limitOrOptions.limit
    resolvedEmbedding = limitOrOptions.queryEmbedding ?? limitOrOptions.embedding ?? limitOrOptions.query_embedding ?? queryEmbedding
    characterId = characterId ?? limitOrOptions.characterId ?? limitOrOptions.character_id
    universeId = universeId ?? limitOrOptions.universeId ?? limitOrOptions.universe_id
  }

  const payload: Record<string, unknown> = { query }
  if (limit !== undefined)
    payload.limit = limit
  if (Array.isArray(resolvedEmbedding) && resolvedEmbedding.length > 0)
    payload.queryEmbedding = resolvedEmbedding
  const resolvedCharacterId = characterId
  const resolvedUniverseId = universeId
  if (resolvedCharacterId)
    payload.character_id = resolvedCharacterId
  if (resolvedUniverseId)
    payload.universe_id = resolvedUniverseId

  const reply = asRecord(await daemonRequest<JournalSearchReply>('journal.search', payload))
  const entries = reply.entries
  if (!Array.isArray(entries))
    return []

  return entries.map(normalizeJournalEntry)
}

/** Whether the daemon's retrieval/augmented-memory lane is available. */
export async function getDaemonRetrievalStatus(): Promise<boolean> {
  const reply = asRecord(await daemonRequest<RetrievalStatusReply>('retrieval.status'))
  return reply.available === true
}

/** One `echo_chips` row as `echo.list` serializes it (snake_case, straight from the store). */
export interface DaemonEchoChip {
  id: string
  characterId?: string
  character_id?: string
  /** Opaque serialized typed chip; the daemon stores it verbatim. */
  chipJson?: string
  chip_json?: string
}

/** `data` payload of an `echo.list` reply. */
interface EchoListReply {
  chips?: unknown
}

/** `data` payload of an `echo.upsert` reply. */
interface EchoUpsertReply {
  ok?: unknown
}

/** `data` payload of an `echo.delete` reply. */
interface EchoDeleteReply {
  ok?: unknown
}

/** Normalize one `echo.list` row, tolerating both snake_case and camelCase keys. */
function normalizeEchoChip(value: unknown): DaemonEchoChip {
  const row = asRecord(value)
  const characterId = typeof (row.character_id ?? row.characterId) === 'string' ? (row.character_id ?? row.characterId) as string : undefined
  const chipJson = typeof (row.chip_json ?? row.chipJson) === 'string' ? (row.chip_json ?? row.chipJson) as string : undefined
  return {
    id: typeof row.id === 'string' ? row.id : '',
    characterId,
    character_id: characterId,
    chipJson,
    chip_json: chipJson,
  }
}

/**
 * Project a daemon echo row onto the store's typed chip shape.
 *
 * `chip_json` round-trips the full typed chip (the daemon stores it
 * opaquely), so the projection only fills the row identity; malformed or
 * absent payloads yield an id-only shell the store drops on read.
 */
export function toEchoChip(row: DaemonEchoChip, overrides: Partial<EchoChip> = {}): EchoChip {
  let payload: Partial<EchoChip> = {}
  const json = row.chipJson ?? row.chip_json ?? ''
  if (json) {
    try {
      payload = asRecord(JSON.parse(json)) as Partial<EchoChip>
    }
    catch {
      payload = {}
    }
  }
  const characterId = row.characterId ?? row.character_id ?? payload.characterId ?? ''
  return {
    ...payload,
    ...overrides,
    id: row.id || payload.id || overrides.id || '',
    characterId: overrides.characterId ?? characterId,
  } as EchoChip
}

/** Read one character's echo chips from the daemon. An empty id reads that character's rows (none for ''). */
export async function listDaemonEchoChips(characterId: string): Promise<DaemonEchoChip[]> {
  const reply = await daemonRequest<EchoListReply>('echo.list', { character_id: characterId })
  const chips = asRecord(reply).chips
  if (!Array.isArray(chips))
    return []
  return chips.map(normalizeEchoChip)
}

/** Persist one typed chip through the daemon-owned echo store (opaque `chip_json`). */
export async function upsertDaemonEchoChip(chip: EchoChip): Promise<boolean> {
  const reply = asRecord(await daemonRequest<EchoUpsertReply>('echo.upsert', {
    id: chip.id,
    character_id: chip.characterId,
    chip_json: JSON.stringify(chip),
  }))
  return reply.ok === true
}

/** Persist many typed chips; each is an independent `echo.upsert` (the verb takes one chip). */
export async function upsertDaemonEchoChips(chips: EchoChip[]): Promise<number> {
  let upserted = 0
  for (const chip of chips) {
    if (await upsertDaemonEchoChip(chip))
      upserted += 1
  }
  return upserted
}

/** Delete one chip by id; resolves false when no row was removed. */
export async function deleteDaemonEchoChip(id: string): Promise<boolean> {
  const reply = asRecord(await daemonRequest<EchoDeleteReply>('echo.delete', { id }))
  return reply.ok === true
}

/**
 * Project a daemon summary onto the store's block shape.
 *
 * Rows carry character/universe scope since R-047; `overrides` still win when
 * present (the store's merge-by-id heal passes its local scope so the cache
 * stays authoritative), and anything unset falls back to the local-only
 * defaults.
 *
 * @param overrides Partial overrides; fields omitted keep their derived value.
 */
export function toShortTermMemoryBlock(
  summary: DaemonSummary,
  overrides: Partial<ShortTermMemoryBlock> = {},
): ShortTermMemoryBlock {
  const summaryBody = summary.content ?? ''
  const createdAt = summary.createdAt
  const block = {
    id: summary.id,
    userId: LOCAL_USER_ID,
    characterId: summary.characterId ?? summary.character_id ?? '',
    characterName: '',
    date: summary.day,
    source: 'rebuilt',
    summary: summaryBody,
    estimatedTokens: summary.tokenEstimate > 0 ? summary.tokenEstimate : estimateTokens(summaryBody),
    messageCount: 0,
    sessionCount: summary.sourceSessionIds.length,
    createdAt,
    updatedAt: createdAt,
    universeId: summary.universeId ?? summary.universe_id,
    ...overrides,
  } as ShortTermMemoryBlock // `overrides` is partial: the derived fields below fill what it omits

  // Re-apply the derived fields after the spread: an override object may
  // carry them as `undefined` (e.g. a `Partial` built from optional data),
  // which would otherwise erase the derived value.
  block.createdAt = overrides.createdAt ?? createdAt
  block.updatedAt = overrides.updatedAt ?? createdAt
  block.characterId = overrides.characterId ?? summary.characterId ?? summary.character_id ?? ''
  block.universeId = overrides.universeId ?? summary.universeId ?? summary.universe_id
  // A single source session identifies the block's session; an explicit
  // override still wins.
  block.sessionId = overrides.sessionId ?? (summary.sourceSessionIds.length === 1 ? summary.sourceSessionIds[0] : undefined)
  return block
}

/** Daemon journal kind → store source/type. Unknown kinds read as `tool`/`message`. */
function journalKindToSource(kind: string): TextJournalEntrySource {
  switch (kind) {
    case 'dream':
      return 'dream'
    case 'milestone':
    case 'summary':
      return 'seed'
    default:
      return 'tool'
  }
}

/**
 * Project a daemon journal row onto the store's entry shape.
 *
 * `kind` maps to `source`/`type`; FSRS and embedding fields are owned by the
 * local store and default to the same zeroed values a fresh entry gets.
 */
export function toTextJournalEntry(
  entry: DaemonJournalEntry,
  overrides: Partial<TextJournalEntry> = {},
): TextJournalEntry {
  const type: TextJournalEntryType = entry.kind === 'summary' ? 'episode' : 'message'
  const rowCharacterId = entry.characterId ?? entry.character_id ?? ''
  const rowUniverseId = entry.universeId ?? entry.universe_id
  const normalized = {
    id: entry.id,
    userId: LOCAL_USER_ID,
    characterId: rowCharacterId,
    characterName: '',
    title: entry.content.trim().slice(0, 40) || 'Journal Entry',
    content: entry.content,
    source: journalKindToSource(entry.kind),
    type,

    stability: 0,
    difficulty: 0,
    elapsed_days: 0,
    scheduled_days: 0,
    last_review: entry.createdAt,
    universeId: rowUniverseId,
    ...overrides,
  } as TextJournalEntry // `overrides` is partial: `last_review` below fills what it omits

  // Re-apply the derived field after the spread: an override object may carry
  // it as `undefined`, which would otherwise erase the derived value.
  normalized.last_review = overrides.last_review ?? entry.createdAt
  return normalized
}