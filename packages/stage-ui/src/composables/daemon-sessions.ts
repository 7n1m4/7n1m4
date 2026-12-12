import type { SessionCreateReply, SessionDeleteReply, SessionImportReply } from '../../../server-shared/src/types/generated/anima-channel'
import type { ChatHistoryItem } from '../types/chat'
import type { ChatSessionMeta, ChatSessionRecord, ChatSessionsIndex } from '../types/chat-session'

import { nanoid } from 'nanoid'

import { LOCAL_USER_ID } from '../local-user'
import { daemonRequest, hasDaemon } from './daemon-rpc'

/**
 * Daemon chat-session seam (`sessions.*`).
 *
 * The daemon owns session rows in its SQLite store (`crates/anima-daemon`
 * + `anima-core::sessions`); the Vue session store keeps IndexedDB
 * authoritative during the migration, so this module is the wire layer
 * only: it puts the right frame on the wire and normalizes replies into
 * plain TS shapes. Write callers are best-effort mirrors (local write
 * first, daemon second — see `session-store.ts`); every export here
 * throws on transport/gate failure so the caller decides the fallback.
 * `hasDaemon()` is the cheap pre-check: stage-web never dials.
 *
 * Id rule: the daemon mints ids for `sessions.create`/`sessions.fork` and
 * the verbs expose no id-override, so a mirrored local session can never
 * be re-keyed to the daemon id — the local session id travels as the
 * `localSessionId` metadata stamp, and the create/fork rows are
 * bookkeeping rows the session store does not adopt. Only
 * `sessions.import` preserves ids (it stores the snapshot's own id),
 * which is why the store mirrors bodies through import and reserves
 * create/fork for metadata-stamped rows.
 */

export type { SessionCreateReply, SessionDeleteReply, SessionImportReply }

/** One `sessions` row as `sessions.list` serializes it (snake_case, straight from the store). */
export interface DaemonSessionRow {
  id: string
  title: string
  createdAt: number
  updatedAt: number
  metadata: Record<string, unknown>
}

/** `data` payload of a `sessions.list` reply. */
interface SessionsListReply {
  sessions?: unknown
  truncated?: unknown
  cursor?: unknown
}

/** `data` payload of a raw-Value verb reply (`sessions.fork` etc.). */
interface SessionIdReply {
  session_id?: unknown
  sessionId?: unknown
}

/** `data` payload of a `sessions.auto_title` reply. */
interface SessionAutoTitleReply {
  ok?: unknown
  session_id?: unknown
  title?: unknown
}

/** Injectable transport for tests; defaults to the real `daemonRequest`. */
export type DaemonSessionsTransport = <T>(action: string, payload?: Record<string, unknown>, options?: { timeoutMs?: number, signal?: AbortSignal }) => Promise<T>

export interface DaemonSessionsOptions {
  signal?: AbortSignal
  timeoutMs?: number
  /** Injectable transport for tests; defaults to the real `daemonRequest`. */
  daemonRequest?: DaemonSessionsTransport
  /** Whether a daemon backs this stage. Defaults to `hasDaemon()`. */
  hasDaemon?: () => boolean
}

function asRecord(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' ? value as Record<string, unknown> : {}
}

function asNumber(value: unknown, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback
}

function asString(value: unknown, fallback: string): string {
  return typeof value === 'string' ? value : fallback
}

function abortError(): DOMException {
  return new DOMException('Aborted', 'AbortError')
}

function resolveTransport(options: DaemonSessionsOptions) {
  return {
    request: options.daemonRequest ?? daemonRequest,
    available: options.hasDaemon ?? hasDaemon,
    signal: options.signal,
    timeoutMs: options.timeoutMs,
  }
}

function assertAvailable(signal: AbortSignal | undefined, available: () => boolean): void {
  if (signal?.aborted)
    throw abortError()
  if (!available())
    throw new Error('daemon unavailable')
}

/** Normalize one `sessions.list` row, tolerating both snake_case and camelCase keys. */
function normalizeSessionRow(value: unknown): DaemonSessionRow {
  const row = asRecord(value)
  return {
    id: asString(row.id, ''),
    title: asString(row.title, ''),
    createdAt: asNumber(row.createdAt ?? row.created_at, 0),
    updatedAt: asNumber(row.updatedAt ?? row.updated_at, 0),
    metadata: asRecord(row.metadata),
  }
}

/**
 * Create a daemon session row (`sessions.create`, gated write verb).
 *
 * Optional `characterId`/`universeId` are stamped into the row metadata
 * (the stamps win over caller-supplied metadata keys). The daemon mints
 * the session id — see the module header for why the store does not
 * adopt it. Throws when the daemon is absent, the signal aborts, or the
 * reply carries no id.
 */
export async function createDaemonSession(input: {
  title?: string
  characterId?: string
  universeId?: string
  metadata?: Record<string, unknown>
}, options: DaemonSessionsOptions = {}): Promise<SessionCreateReply> {
  const { request, available, signal, timeoutMs } = resolveTransport(options)
  assertAvailable(signal, available)

  const payload: Record<string, unknown> = {}
  const title = input.title?.trim()
  if (title)
    payload.title = title
  const characterId = input.characterId?.trim()
  if (characterId)
    payload.characterId = characterId
  const universeId = input.universeId?.trim()
  if (universeId)
    payload.universeId = universeId
  if (input.metadata && Object.keys(input.metadata).length > 0)
    payload.metadata = input.metadata

  const reply = await request<SessionCreateReply>('sessions.create', payload, { timeoutMs, signal })
  if (signal?.aborted)
    throw abortError()
  const row = asRecord(reply)
  const sessionId = asString(row.sessionId ?? row.session_id, '')
  if (!sessionId)
    throw new Error('daemon sessions.create returned no session id')
  return {
    sessionId,
    title: asString(row.title, ''),
    createdAt: asNumber(row.createdAt ?? row.created_at, 0),
    updatedAt: asNumber(row.updatedAt ?? row.updated_at, 0),
    metadata: row.metadata ?? {},
  }
}

/**
 * Page one window of daemon sessions (`sessions.list`, read verb).
 *
 * Keyset cursor: pass the previous reply's `cursor` back unchanged to
 * continue; `truncated` reports that more rows exist. Rows arrive
 * newest-updated first. Throws when the daemon is absent or aborted.
 */
export async function listDaemonSessions(input: {
  limit?: number
  cursor?: unknown
} = {}, options: DaemonSessionsOptions = {}): Promise<{ sessions: DaemonSessionRow[], truncated: boolean, cursor?: unknown }> {
  const { request, available, signal, timeoutMs } = resolveTransport(options)
  assertAvailable(signal, available)

  const payload: Record<string, unknown> = {}
  if (input.limit !== undefined)
    payload.limit = input.limit
  if (input.cursor !== undefined)
    payload.cursor = input.cursor

  const reply = await request<SessionsListReply>('sessions.list', payload, { timeoutMs, signal })
  if (signal?.aborted)
    throw abortError()
  const rows = asRecord(reply).sessions
  return {
    sessions: Array.isArray(rows) ? rows.map(normalizeSessionRow).filter(row => row.id !== '') : [],
    truncated: asRecord(reply).truncated === true,
    ...(asRecord(reply).cursor !== undefined ? { cursor: asRecord(reply).cursor } : {}),
  }
}

/**
 * Export one session's JSONL snapshot (`sessions.export`, bounded read).
 *
 * The snapshot is the daemon's own format: a `session` header line plus
 * one `message` line per stored message. Oversized sessions are an
 * explicit error, never a partial payload. Throws when the daemon is
 * absent, the signal aborts, or the reply carries no snapshot.
 */
export async function exportDaemonSession(sessionId: string, options: DaemonSessionsOptions = {}): Promise<string> {
  const { request, available, signal, timeoutMs } = resolveTransport(options)
  assertAvailable(signal, available)

  const reply = await request<{ jsonl?: unknown }>('sessions.export', { session_id: sessionId }, { timeoutMs, signal })
  if (signal?.aborted)
    throw abortError()
  const jsonl = asRecord(reply).jsonl
  if (typeof jsonl !== 'string' || !jsonl)
    throw new Error('daemon sessions.export returned empty snapshot')
  return jsonl
}

/** One parsed message line of a `sessions.export` snapshot (daemon row shape). */
export interface DaemonSessionMessageRow {
  id: string
  role: string
  content: string
  /** Structured message fields carried in the daemon row's opaque `metadata` JSON by TS field name; absent on legacy rows. */
  structured?: Record<string, unknown>
  createdAt: number
}

/** Parsed `sessions.export` snapshot: header fields plus message lines in stored order. */
export interface DaemonSessionExport {
  id: string
  title: string
  createdAt: number
  updatedAt: number
  metadata: Record<string, unknown>
  messages: DaemonSessionMessageRow[]
}

/**
 * Structured `ChatHistoryItem` fields carried through the daemon JSONL leg
 * inside the message row's opaque `metadata` JSON, keyed by TS field name.
 * The daemon persists `metadata` verbatim (`serde_json::Value` column) but
 * drops unknown top-level message fields when decoding `StoredMessage`, so
 * this is the only pass-through channel without a Rust schema change.
 * Oversized inline `data:` images are stripped by the caller before
 * serialization (message-sanitizer), mirroring the IDB write; small inline
 * images and remote references ride along inside these values.
 */
const STRUCTURED_MESSAGE_FIELDS = [
  'slices',
  'tool_results',
  'tool_calls',
  'tool_call_id',
  'name',
  'reasoning_content',
  'refusal',
  'rawContent',
  'categorization',
  'grounding',
  'error',
  'cadenceBubbles',
  'cadenceBubbleRanges',
  'cadenceBeatsMs',
  'cadenceTextDelaysMs',
  'cadencePausesMs',
  'context',
  'intensity',
  'title',
  'prompt',
  'target',
] as const

const HYDRATED_MESSAGE_FIELDS = [
  'image',
  'images',
  'attachments',
  'metadata',
] as const

function structuredMessageMetadata(message: ChatHistoryItem): Record<string, unknown> | undefined {
  const record = message as unknown as Record<string, unknown>
  let metadata: Record<string, unknown> | undefined
  for (const field of STRUCTURED_MESSAGE_FIELDS) {
    const value = record[field]
    if (value !== undefined) {
      metadata ??= {}
      metadata[field] = value
    }
  }
  return metadata
}

export function sessionToDaemonJsonl(meta: { sessionId: string, title?: string, createdAt: number, updatedAt: number, characterId: string, universeId?: string, napPeerId?: string }, messages: ChatHistoryItem[], newMessageId: () => string = nanoid): string {
  const header = {
    type: 'session',
    session: {
      id: meta.sessionId,
      title: meta.title || 'New chat',
      created_at: meta.createdAt,
      updated_at: meta.updatedAt,
      metadata: {
        characterId: meta.characterId,
        universeId: meta.universeId || 'global',
        ...(meta.napPeerId ? { napPeerId: meta.napPeerId } : {}),
        localSessionId: meta.sessionId,
      },
    },
  }
  const lines = messages.map((message) => {
    const role = typeof message.role === 'string' && message.role ? message.role : 'user'
    const content = typeof message.content === 'string' ? message.content : JSON.stringify(message.content ?? '')
    return JSON.stringify({
      type: 'message',
      message: {
        id: message.id || newMessageId(),
        session_id: meta.sessionId,
        role,
        content,
        created_at: message.createdAt ?? meta.createdAt,
        metadata: structuredMessageMetadata(message) ?? {},
      },
    })
  })
  return [JSON.stringify(header), ...lines].join('\n') + '\n'
}

function parseStructuredContent(content: string): unknown {
  try {
    const parsed: unknown = JSON.parse(content)
    return Array.isArray(parsed) ? parsed : undefined
  }
  catch {
    return undefined
  }
}

/** Map one exported daemon row back onto its `ChatHistoryItem` fields. */
export function daemonToChatMessage(m: DaemonSessionMessageRow): Record<string, unknown> {
  const message: Record<string, unknown> = {
    id: m.id,
    role: m.role,
    content: parseStructuredContent(m.content) ?? m.content,
    createdAt: m.createdAt,
  }
  const structured = m.structured ?? {}
  for (const field of STRUCTURED_MESSAGE_FIELDS)
    message[field] = structured[field]
  for (const field of HYDRATED_MESSAGE_FIELDS)
    message[field] = structured[field]
  return message
}

/**
 * Parse a `sessions.export` JSONL snapshot (header `session` line plus
 * `message` lines). Tolerates blank/malformed lines by skipping them;
 * message lines without a role or content are skipped. Returns null
 * when no header parses. This is the read inverse of
 * `sessionToDaemonJsonl`: structured fields ride the row's `metadata`
 * JSON and come back on `DaemonSessionMessageRow.structured`; legacy
 * rows without them parse to text-only messages.
 */
export function parseDaemonSessionJsonl(jsonl: string): DaemonSessionExport | null {
  let header: DaemonSessionExport | null = null
  const messages: DaemonSessionMessageRow[] = []
  for (const line of jsonl.split('\n')) {
    const trimmed = line.trim()
    if (!trimmed)
      continue
    let parsed: unknown
    try {
      parsed = JSON.parse(trimmed)
    }
    catch {
      continue
    }
    const row = asRecord(parsed)
    if (row.type === 'session') {
      const session = asRecord(row.session)
      const id = asString(session.id, '')
      if (!id)
        continue
      header = {
        id,
        title: asString(session.title, ''),
        createdAt: asNumber(session.createdAt ?? session.created_at, 0),
        updatedAt: asNumber(session.updatedAt ?? session.updated_at, 0),
        metadata: asRecord(session.metadata),
        messages,
      }
    }
    else if (row.type === 'message' && header) {
      const message = asRecord(row.message)
      const role = asString(message.role, '')
      const content = message.content
      if (!role || typeof content !== 'string')
        continue
      const metadata = asRecord(message.metadata)
      const structured: Record<string, unknown> = {}
      for (const field of STRUCTURED_MESSAGE_FIELDS) {
        if (field in metadata)
          structured[field] = metadata[field]
      }
      messages.push({
        id: asString(message.id, ''),
        role,
        content,
        ...(Object.keys(structured).length ? { structured } : {}),
        createdAt: asNumber(message.createdAt ?? message.created_at, 0),
      })
    }
  }
  return header
}

/**
 * Import one JSONL snapshot (`sessions.import`, gated write verb).
 *
 * LWW by header `updated_at`: a newer snapshot replaces the daemon row
 * and its messages atomically; an equal/older/divergent snapshot is a
 * no-op reported by `status`, never an error. This is the only verb
 * that preserves the caller's session id, which is what makes it the
 * store's body-mirror path. Throws on transport/gate failure only.
 */
export async function importDaemonSession(jsonl: string, options: DaemonSessionsOptions = {}): Promise<SessionImportReply> {
  const { request, available, signal, timeoutMs } = resolveTransport(options)
  assertAvailable(signal, available)

  const reply = await request<SessionImportReply>('sessions.import', { jsonl }, { timeoutMs, signal })
  if (signal?.aborted)
    throw abortError()
  return reply
}

/** Delete a daemon session row and its messages (`sessions.delete`, gated, idempotent). */
export async function deleteDaemonSession(sessionId: string, options: DaemonSessionsOptions = {}): Promise<SessionDeleteReply> {
  const { request, available, signal, timeoutMs } = resolveTransport(options)
  assertAvailable(signal, available)

  const reply = await request<SessionDeleteReply>('sessions.delete', { sessionId }, { timeoutMs, signal })
  if (signal?.aborted)
    throw abortError()
  return reply
}

/**
 * Fork a daemon session (`sessions.fork`, gated write verb).
 *
 * Copies the message prefix up to `atIndex` (whole history when absent)
 * into a fresh-id row carrying the source title + metadata. With
 * `universeId`, the new row's metadata universe is re-stamped through
 * `sessions.universe.set` after the fork. Returns the new daemon id.
 * Throws on transport/gate failure or an empty reply.
 */
export async function forkDaemonSession(input: {
  sessionId: string
  atIndex?: number
  universeId?: string
}, options: DaemonSessionsOptions = {}): Promise<string> {
  const { request, available, signal, timeoutMs } = resolveTransport(options)
  assertAvailable(signal, available)

  const payload: Record<string, unknown> = { sessionId: input.sessionId }
  if (input.atIndex !== undefined)
    payload.atIndex = input.atIndex

  const reply = await request<SessionIdReply>('sessions.fork', payload, { timeoutMs, signal })
  if (signal?.aborted)
    throw abortError()
  const row = asRecord(reply)
  const newId = asString(row.session_id ?? row.sessionId, '')
  if (!newId)
    throw new Error('daemon sessions.fork returned no session id')

  const universeId = input.universeId?.trim()
  if (universeId)
    await setDaemonSessionUniverse(newId, universeId, options)

  return newId
}

/**
 * Mark a daemon session active (`sessions.activate`, gated write verb).
 *
 * WARNING: the daemon has exactly ONE global active session; mirroring
 * the per-character active index here would clobber Flutter's choice.
 * The session store therefore never calls this — it exists for parity
 * with the daemon surface. With no id the daemon heals/keeps its own
 * stored choice. Throws on transport/gate failure or an unknown id.
 */
export async function activateDaemonSession(sessionId?: string, options: DaemonSessionsOptions = {}): Promise<string> {
  const { request, available, signal, timeoutMs } = resolveTransport(options)
  assertAvailable(signal, available)

  const payload: Record<string, unknown> = {}
  if (sessionId)
    payload.sessionId = sessionId

  const reply = await request<SessionIdReply>('sessions.activate', payload, { timeoutMs, signal })
  if (signal?.aborted)
    throw abortError()
  const row = asRecord(reply)
  return asString(row.session_id ?? row.sessionId, sessionId ?? '')
}

/** Re-stamp a daemon session's universe (`sessions.universe.set`, gated; touches only `metadata.universeId`). */
export async function setDaemonSessionUniverse(sessionId: string, universeId: string, options: DaemonSessionsOptions = {}): Promise<void> {
  const { request, available, signal, timeoutMs } = resolveTransport(options)
  assertAvailable(signal, available)

  await request('sessions.universe.set', { sessionId, universeId }, { timeoutMs, signal })
  if (signal?.aborted)
    throw abortError()
}

/** Re-stamp a daemon session's character (`sessions.character.set`, gated; touches only `metadata.characterId`). */
export async function setDaemonSessionCharacter(sessionId: string, characterId: string, options: DaemonSessionsOptions = {}): Promise<void> {
  const { request, available, signal, timeoutMs } = resolveTransport(options)
  assertAvailable(signal, available)

  await request('sessions.character.set', { session_id: sessionId, character_id: characterId }, { timeoutMs, signal })
  if (signal?.aborted)
    throw abortError()
}

/**
 * Derive a daemon session title from its first messages
 * (`sessions.auto_title`, gated write verb — heuristic, not an LLM).
 *
 * Returns the title the daemon stored. Throws on transport/gate
 * failure, an unknown session, or an empty reply.
 */
export async function autoTitleDaemonSession(sessionId: string, options: DaemonSessionsOptions = {}): Promise<string> {
  const { request, available, signal, timeoutMs } = resolveTransport(options)
  assertAvailable(signal, available)

  const reply = await request<SessionAutoTitleReply>('sessions.auto_title', { sessionId }, { timeoutMs, signal })
  if (signal?.aborted)
    throw abortError()
  const title = asRecord(reply).title
  if (typeof title !== 'string' || !title)
    throw new Error('daemon sessions.auto_title returned no title')
  return title
}

/**
 * Read one chat-session record IDB-first, with a daemon export-hydrate
 * fallback on an IDB miss (T-final item-2c).
 *
 * The 8 direct stored-record `getSession` consumers (echo chips,
 * entity ledger, lifetime, short-term, text journal, proactivity,
 * ChatSessionModal analytics, data-maintenance export) bypassed the
 * session store's `loadSession` hydrate leg, so a daemon-only session
 * (index-known, no IDB body) read as empty for them. This helper is
 * the shared leg: IDB hit returns unchanged; on a miss it asks the
 * session store to load/hydrate (which runs `sessions.export` →
 * `daemonToChatMessage` → IDB cache save), then re-reads IDB. When the
 * store has no index meta for the id (loadSession no-ops), it falls
 * back to a direct export and builds the record from the export
 * header/metadata plus the caller-supplied index meta when present,
 * caching it via `saveSession` so the next read is a fast-path hit.
 * Any failure returns null — the caller's previous empty behavior —
 * never throws.
 *
 * All I/O is injected (storage, store load/meta, transport) so consumer
 * suites that mock the storage/store seams keep working unchanged; the
 * defaults are the real modules, resolved lazily for `loadSession` to
 * avoid a static cycle (session-store imports this module).
 */
export interface HydratableSessionIO {
  getSession: (sessionId: string) => Promise<ChatSessionRecord | null>
  saveSession: (sessionId: string, record: ChatSessionRecord) => Promise<void>
  loadSession: (sessionId: string) => Promise<void>
  getSessionMeta: (sessionId: string) => ChatSessionMeta | null
}

export interface GetChatSessionRecordOptions extends DaemonSessionsOptions {
  io?: Partial<HydratableSessionIO>
}

type HydrateIO = HydratableSessionIO

async function defaultHydrateIO(): Promise<HydrateIO> {
  const { getStoredChatSession, saveStoredChatSession } = await import('../database/chat-sessions-storage')
  return {
    getSession: sessionId => getStoredChatSession(sessionId),
    saveSession: (sessionId, record) => saveStoredChatSession(sessionId, record),
    // Exception to static import: session-store statically imports this
    // module, so a static import back would form a cycle; the store leg
    // is also only reached on an IDB miss, so IDB hits never load it.
    loadSession: async (sessionId) => {
      const { useChatSessionStore } = await import('../stores/chat/session-store')
      await useChatSessionStore().loadSession(sessionId)
    },
    getSessionMeta: (sessionId) => {
      // Sync default cannot resolve the store lazily; callers with
      // index meta pass it explicitly. The direct-export leg only
      // needs it to prefer local title/character over the header.
      void sessionId
      return null
    },
  }
}

function daemonRecordToChatSessionRecord(
  exported: DaemonSessionExport,
  indexMeta: ChatSessionMeta | null,
): ChatSessionRecord {
  const messages = exported.messages.map(m => ({
    ...daemonToChatMessage(m),
    id: m.id || nanoid(),
    createdAt: m.createdAt || exported.createdAt,
  } as ChatHistoryItem))
  const characterId = indexMeta?.characterId
    || (typeof exported.metadata.characterId === 'string' && exported.metadata.characterId ? exported.metadata.characterId : 'relu')
  const meta: ChatSessionMeta = {
    sessionId: exported.id,
    userId: indexMeta?.userId || LOCAL_USER_ID,
    characterId,
    title: indexMeta?.title || exported.title || undefined,
    messageCount: messages.length,
    universeId: indexMeta?.universeId
      || (typeof exported.metadata.universeId === 'string' && exported.metadata.universeId ? exported.metadata.universeId : 'global'),
    ...(indexMeta?.napPeerId ? { napPeerId: indexMeta.napPeerId } : {}),
    createdAt: indexMeta?.createdAt || exported.createdAt,
    updatedAt: indexMeta?.updatedAt || exported.updatedAt,
  }
  return { meta, messages }
}

export async function getChatSessionRecordWithHydrate(
  sessionId: string,
  indexMeta?: ChatSessionMeta | null,
  options: GetChatSessionRecordOptions = {},
): Promise<ChatSessionRecord | null> {
  const io = { ...(await defaultHydrateIO()), ...options.io }
  const cached = await io.getSession(sessionId).catch(() => null)
  if (cached)
    return cached

  const { available } = resolveTransport(options)
  const daemonAvailable = (() => {
    try {
      return available()
    }
    catch {
      return false
    }
  })()
  if (!daemonAvailable)
    return null

  const resolvedIndexMeta = indexMeta ?? io.getSessionMeta(sessionId)

  try {
    await io.loadSession(sessionId)
  }
  catch {
  }
  const hydrated = await io.getSession(sessionId).catch(() => null)
  if (hydrated)
    return hydrated

  try {
    const exported = parseDaemonSessionJsonl(await exportDaemonSession(sessionId, options))
    if (!exported)
      return null
    const record = daemonRecordToChatSessionRecord(exported, resolvedIndexMeta)
    await io.saveSession(sessionId, record).catch(() => {})
    return record
  }
  catch {
    return null
  }
}

/** Injection seam for the index enumeration helper (mirrors `HydratableSessionIO`). */
export interface ChatSessionIndexIO {
  getStoreIndex: () => Promise<ChatSessionsIndex | null>
  getRepoIndex: (userId: string) => Promise<ChatSessionsIndex | null>
}

export interface GetChatSessionIndexOptions {
  io?: Partial<ChatSessionIndexIO>
}

async function defaultIndexIO(): Promise<ChatSessionIndexIO> {
  return {
    // Exception to static import: session-store statically imports this
    // module, so a static import back would form a cycle (same exception
    // as `defaultHydrateIO`'s `loadSession` leg).
    getStoreIndex: async () => {
      try {
        const { useChatSessionStore } = await import('../stores/chat/session-store')
        return useChatSessionStore().index ?? null
      }
      catch {
        return null
      }
    },
    // Exception to static import: mirrors `defaultHydrateIO`'s storage leg,
    // resolved lazily so IDB-only suites never pull the storage stack here.
    getRepoIndex: async (userId) => {
      const { getStoredChatIndex } = await import('../database/chat-sessions-storage')
      return getStoredChatIndex(userId)
    },
  }
}

/**
 * Enumerate the chat-session index store-first (T-final R4).
 *
 * The session store's initialized index is authoritative: it folds the
 * legacy `characters['default']` key, reconstructs orphan IDB records,
 * and carries daemon-merged rows the IDB index snapshot may lag. Only
 * when the store has no index yet (uninitialized, or a suite that
 * stubs the store seam without an `index`) does this fall back to
 * the storage-direct index read — the caller's prior behavior —
 * so storage-mocking suites keep working unchanged. Any failure returns
 * null — the caller's prior empty behavior — never throws.
 *
 * Per-character `activeSessionId` + `messageCount` semantics stay
 * TS-index-only: the returned rows keep those fields exactly as the
 * store holds them; this never consults `sessions.list`.
 *
 * All I/O is injected (store read, storage read) so consumer suites that
 * mock either seam keep working; the defaults are the real seams.
 */
export async function getChatSessionIndex(
  userId: string,
  options: GetChatSessionIndexOptions = {},
): Promise<ChatSessionsIndex | null> {
  const io = { ...(await defaultIndexIO()), ...options.io }
  try {
    const stored = await io.getStoreIndex()
    if (stored)
      return stored
  }
  catch {
  }
  try {
    return await io.getRepoIndex(userId)
  }
  catch {
    return null
  }
}
