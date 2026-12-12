import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import type { ChatHistoryItem } from '../../types/chat'
import type { ChatSessionRecord, ChatSessionsExport } from '../../types/chat-session'
import { storage } from '../../database/storage'
import { useChatSessionStore } from './session-store'

/**
 * Terminal T3-1b: session custody flip. With hasDaemon(), the daemon
 * import/delete/universe writes are awaited FIRST inside the persist
 * task and the IndexedDB save after is the read cache / degraded-mode
 * write; IDB-only degradation when the daemon is off or failing.
 * Per-character active stays TS-owned (daemon activate is a hint).
 */

vi.mock('vue-i18n', () => ({
  useI18n: () => ({
    t: (key: string) => key,
  }),
}))

const card = {
  name: 'Airi',
  extensions: { airi: {} },
}
vi.mock('../modules/airi-card', () => ({
  buildSystemPrompt: (c: { systemPrompt?: string } | null | undefined) => c?.systemPrompt || '',
  useAiriCardStore: () => ({
    activeCard: ref(card),
    activeCardId: ref('card-airi'),
    systemPrompt: ref(''),
    isModelSyncPrevented: false,
    getCard: vi.fn(() => card),
    updateCard: vi.fn(),
    initialize: vi.fn(async () => {}),
  }),
}))

vi.mock('../memory-short-term', () => ({
  useShortTermMemoryStore: () => ({
    load: vi.fn(async () => {}),
    getCharacterBlocks: vi.fn(() => []),
  }),
}))

vi.mock('../memory-lifetime', () => ({
  useMemoryLifetimeStore: () => ({
    loadForCharacter: vi.fn(async () => {}),
    getArtifact: vi.fn(() => undefined),
  }),
}))

vi.mock('../sync-tombstones', () => ({
  markSyncTombstone: vi.fn(async () => {}),
}))

const daemonState = vi.hoisted(() => ({
  enabled: false,
  fail: false,
  calls: [] as Array<{ action: string, payload: Record<string, unknown> }>,
  rows: new Map<string, { id: string, title: string, metadata: Record<string, unknown>, messages: unknown[] }>(),
  counter: 0,
}))

vi.mock('../../composables/daemon-rpc', () => ({
  hasDaemon: () => daemonState.enabled,
  daemonRequest: vi.fn(async (action: string, payload: Record<string, unknown> = {}) => {
    daemonState.calls.push({ action, payload })
    if (daemonState.fail)
      throw new Error('daemon down')
    if (action === 'sessions.create') {
      const id = `daemon-created-${++daemonState.counter}`
      daemonState.rows.set(id, {
        id,
        title: String(payload.title ?? 'New chat'),
        metadata: (payload.metadata as Record<string, unknown> | undefined) ?? {},
        messages: [],
      })
      return { sessionId: id, title: payload.title ?? 'New chat', createdAt: 1, updatedAt: 1, metadata: payload.metadata ?? {} }
    }
    if (action === 'sessions.list') {
      return {
        sessions: [...daemonState.rows.values()].map(row => ({
          id: row.id,
          title: row.title,
          createdAt: 1,
          updatedAt: 2,
          metadata: row.metadata,
        })),
        truncated: false,
      }
    }
    if (action === 'sessions.import') {
      const [headerLine, ...messageLines] = String(payload.jsonl).trim().split('\n')
      const header = JSON.parse(headerLine) as { session: { id: string, title: string, updated_at: number, metadata: Record<string, unknown> } }
      daemonState.rows.set(header.session.id, {
        id: header.session.id,
        title: header.session.title,
        metadata: header.session.metadata,
        messages: messageLines.map(line => (JSON.parse(line) as { message: unknown }).message),
      })
      return { status: 'applied', revision: header.session.updated_at }
    }
    if (action === 'sessions.export') {
      const id = String(payload.session_id ?? '')
      const row = daemonState.rows.get(id)
      if (!row)
        throw new Error(`unknown session: ${id}`)
      const header = JSON.stringify({
        type: 'session',
        session: { id: row.id, title: row.title, created_at: 1, updated_at: 2, metadata: row.metadata },
      })
      const lines = row.messages.map(m => JSON.stringify({ type: 'message', message: m }))
      return { jsonl: [header, ...lines].join('\n') + '\n' }
    }
    if (action === 'sessions.fork') {
      const sourceId = String(payload.sessionId ?? '')
      const source = daemonState.rows.get(sourceId)
      if (!source)
        throw new Error(`unknown session: ${sourceId}`)
      const id = `daemon-fork-${++daemonState.counter}`
      const atIndex = typeof payload.atIndex === 'number' ? payload.atIndex : source.messages.length
      daemonState.rows.set(id, { ...source, id, messages: source.messages.slice(0, atIndex) })
      return { session_id: id }
    }
    if (action === 'sessions.activate') {
      const id = payload.sessionId ? String(payload.sessionId) : ''
      if (id && !daemonState.rows.has(id))
        throw new Error(`unknown session: ${id}`)
      return { ok: true, session_id: id || [...daemonState.rows.keys()][0] || '' }
    }
    if (action === 'sessions.universe.set') {
      const row = daemonState.rows.get(String(payload.sessionId))
      if (!row)
        throw new Error(`unknown session: ${String(payload.sessionId)}`)
      row.metadata = { ...row.metadata, universeId: payload.universeId }
      return { ok: true, session_id: row.id, universe_id: payload.universeId }
    }
    if (action === 'sessions.auto_title') {
      const row = daemonState.rows.get(String(payload.sessionId))
      if (!row)
        throw new Error(`unknown session: ${String(payload.sessionId)}`)
      const first = row.messages[0]
      const firstContent = first && typeof first === 'object' && 'content' in first && typeof first.content === 'string'
        ? first.content
        : ''
      row.title = firstContent.slice(0, 40) || row.title
      return { ok: true, session_id: row.id, title: row.title }
    }
    if (action === 'sessions.delete') {
      return { deleted: daemonState.rows.delete(String(payload.sessionId)) }
    }
    throw new Error(`unexpected daemon action ${action}`)
  }),
}))

function resetDaemon() {
  daemonState.enabled = false
  daemonState.fail = false
  daemonState.calls.length = 0
  daemonState.rows.clear()
  daemonState.counter = 0
}

const userMsg = (content: string): ChatHistoryItem => ({ role: 'user', content })
const assistantMsg = (content: string): ChatHistoryItem => ({ role: 'assistant', content, slices: [{ type: 'text', text: content }], tool_results: [] })

const structuredAssistantMsg = (content: string): Extract<ChatHistoryItem, { role: 'assistant' }> => ({
  role: 'assistant',
  content,
  slices: [{ type: 'text', text: content }],
  tool_results: [{ id: 'tc1', result: 'pong' }],
  rawContent: `<|ACTOR:solo|>${content}`,
  categorization: { speech: content, reasoning: 'greeting' },
  grounding: { queries: ['q'], hits: [{ id: 'h1', title: 'T', score: 0.5 }] },
  cadenceBubbles: [content],
})

/** Mirrors are fire-and-forget; wait on the observable daemon effect, not a duration. */
async function waitForMirrors(predicate: () => boolean) {
  await vi.waitFor(() => expect(predicate()).toBe(true))
}

describe('session-store daemon mirror (Wave-11 S1)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    resetDaemon()
    vi.spyOn(console, 'error').mockImplementation(() => {})
  })

  it('createSession mirrors create+activate and keeps the local id', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const sessionId = await store.createSession('card-airi', { title: 'Hello', universeId: 'u1', messages: [userMsg('hi there friend')] })
    await waitForMirrors(() => daemonState.calls.some(c => c.action === 'sessions.activate'))

    expect(store.sessionMetas[sessionId]?.title).toBe('Hello')
    expect(daemonState.calls.find(c => c.action === 'sessions.create')?.payload).toMatchObject({
      title: 'Hello',
      characterId: 'card-airi',
      universeId: 'u1',
      metadata: { localSessionId: sessionId },
    })
    // Body mirror rides persistSession; inscribe/persist brings it in.
    await store.persistSessionMessages(sessionId)
    await waitForMirrors(() => (daemonState.rows.get(sessionId)?.messages.length ?? 0) > 0)
  })

  it('daemon-off: zero RPC, local create/fork/delete still work', async () => {
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const a = await store.createSession('card-airi', { messages: [userMsg('one')] })
    const b = await store.forkSession({ fromSessionId: a, atIndex: 1 })
    await store.deleteSession(b)

    expect(daemonState.calls).toHaveLength(0)
    expect(store.getSessionMeta(a)).not.toBeNull()
  })

  it('daemon failure never fails local create/fork/delete', async () => {
    daemonState.enabled = true
    daemonState.fail = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const a = await store.createSession('card-airi', { messages: [userMsg('one')] })
    const b = await store.forkSession({ fromSessionId: a, atIndex: 1 })
    await store.deleteSession(b)

    expect(a).toBeTruthy()
    expect(b).toBeTruthy()
    expect(store.sessionMetas[b]).toBeUndefined()
  })

  it('forkSession mirrors import(source)+fork+import(fork) after the local fork', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const src = await store.createSession('card-airi', {
      messages: [userMsg('m0'), assistantMsg('m1'), userMsg('m2')],
    })
    await waitForMirrors(() => daemonState.calls.some(c => c.action === 'sessions.create'))
    daemonState.calls.length = 0

    const forkId = await store.forkSession({ fromSessionId: src, atIndex: 2 })
    await waitForMirrors(() => daemonState.rows.has(forkId))

    // createSession (inside forkSession) also fires sessions.create.
    expect(daemonState.calls.map(c => c.action).filter(a => a !== 'sessions.create')).toEqual(['sessions.import', 'sessions.import', 'sessions.fork', 'sessions.import'])
    // Daemon create+import rode the fork's local create (T3-1b flip):
    // create persists before forkSession starts mirroring the fork.
    expect(daemonState.calls.filter(c => c.action === 'sessions.create').length).toBeGreaterThanOrEqual(1)
    expect(daemonState.calls.filter(c => c.action === 'sessions.import').length).toBe(3)
    expect(daemonState.rows.get(src)?.messages.length).toBe(3)
    expect(daemonState.rows.get(forkId)?.messages.length).toBe(2)
    // Local fork is the hasDaemon-independent artifact that matters.
    expect(store.getSessionMessages(forkId).length).toBe(2)
  })

  it('deleteSession mirrors sessions.delete', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const id = await store.createSession('card-airi', { messages: [userMsg('x')] })
    await store.persistSessionMessages(id)
    await waitForMirrors(() => daemonState.rows.has(id))

    daemonState.calls.length = 0
    await store.deleteSession(id)
    await waitForMirrors(() => !daemonState.rows.has(id))

    expect(daemonState.calls.map(c => c.action)).toContain('sessions.delete')
  })

  it('renames survive a daemon outage (local title wins, no RPC needed)', async () => {
    daemonState.enabled = true
    daemonState.fail = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const id = await store.createSession('card-airi', { messages: [userMsg('x')] })
    await store.renameSession(id, 'Renamed locally')

    expect(store.getSessionMeta(id)?.title).toBe('Renamed locally')
  })

  it('importSessions mirrors each body via sessions.import', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()

    const payload: ChatSessionsExport = {
      format: 'chat-sessions-index:v1',
      index: {
        userId: 'local-user',
        characters: {
          'card-airi': {
            activeSessionId: 'imp-1',
            sessions: {
              'imp-1': {
                sessionId: 'imp-1',
                userId: 'local-user',
                characterId: 'card-airi',
                title: 'Imported',
                createdAt: 10,
                updatedAt: 20,
              },
            },
          },
        },
      },
      sessions: {
        'imp-1': {
          meta: {
            sessionId: 'imp-1',
            userId: 'local-user',
            characterId: 'card-airi',
            title: 'Imported',
            createdAt: 10,
            updatedAt: 20,
          },
          messages: [{ ...userMsg('imported hi'), id: 'm-imp' }],
        },
      },
    }
    await store.importSessions(payload)
    await waitForMirrors(() => daemonState.rows.has('imp-1'))

    expect(daemonState.rows.get('imp-1')?.messages.length).toBe(1)
    expect(daemonState.calls.filter(c => c.action === 'sessions.import').length).toBeGreaterThan(0)
  })

  it('migrateSessionUniverse mirrors universe.set', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const id = await store.createSession('card-airi', { messages: [userMsg('x')] })
    await store.persistSessionMessages(id)
    await waitForMirrors(() => daemonState.rows.has(id))
    daemonState.calls.length = 0

    await store.migrateSessionUniverse(id, 'u-new')
    await waitForMirrors(() => daemonState.rows.get(id)?.metadata.universeId === 'u-new')

    expect(daemonState.calls.map(c => c.action)).toContain('sessions.universe.set')
    expect(store.getSessionMeta(id)?.universeId).toBe('u-new')
  })

  it('list merge adopts daemon-only rows, local meta wins by id', async () => {
    daemonState.enabled = true
    daemonState.rows.set('daemon-only-1', {
      id: 'daemon-only-1',
      title: 'From Flutter',
      metadata: { characterId: 'card-airi', universeId: 'u9' },
      messages: [],
    })

    const store = useChatSessionStore()
    store.index = {
      userId: 'local-user',
      characters: {
        'card-airi': {
          activeSessionId: 'local-1',
          sessions: {
            'local-1': {
              sessionId: 'local-1',
              userId: 'local-user',
              characterId: 'card-airi',
              title: 'Local title',
              createdAt: 5,
              updatedAt: 6,
            },
          },
        },
      },
    }
    // A daemon row colliding with the local id must not clobber local meta.
    daemonState.rows.set('local-1', {
      id: 'local-1',
      title: 'Daemon title',
      metadata: { characterId: 'card-airi', universeId: 'uX' },
      messages: [],
    })

    const adopted = await store.refreshDaemonSessions()

    expect(adopted).toBe(1)
    expect(store.getSessionMeta('daemon-only-1')?.title).toBe('From Flutter')
    expect(store.getSessionMeta('daemon-only-1')?.universeId).toBe('u9')
    expect(store.getSessionMeta('local-1')?.title).toBe('Local title')
  })

  it('autoTitleSession applies the daemon title locally', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const id = await store.createSession('card-airi', { messages: [userMsg('hello there world this is long')] })
    await waitForMirrors(() => daemonState.calls.some(c => c.action === 'sessions.activate'))

    const title = await store.autoTitleSession(id)

    expect(title).toBe('hello there world this is long')
    expect(store.getSessionMeta(id)?.title).toBe('hello there world this is long')
  })

  it('adopted daemon-only session hydrates its body via sessions.export on load', async () => {
    daemonState.enabled = true
    daemonState.rows.set('daemon-only-body', {
      id: 'daemon-only-body',
      title: 'Daemon title',
      metadata: { characterId: 'card-airi', universeId: 'u9' },
      messages: [
        { id: 'dm-1', session_id: 'daemon-only-body', role: 'user', content: 'hello from daemon', created_at: 11, metadata: {} },
        { id: 'dm-2', session_id: 'daemon-only-body', role: 'assistant', content: 'hi back', created_at: 12, metadata: {} },
      ],
    })

    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const adopted = await store.refreshDaemonSessions()
    expect(adopted).toBe(1)
    // Index-only so far: no export fetch yet, no local body.
    expect(daemonState.calls.some(c => c.action === 'sessions.export')).toBe(false)
    expect(store.sessionMessages['daemon-only-body']).toBeUndefined()

    await store.loadSession('daemon-only-body')

    expect(daemonState.calls.some(c => c.action === 'sessions.export' && c.payload.session_id === 'daemon-only-body')).toBe(true)
    const loaded = store.sessionMessages['daemon-only-body'] ?? []
    expect(loaded.map(m => m.content)).toEqual(['hello from daemon', 'hi back'])
    expect(loaded.map(m => m.id)).toEqual(['dm-1', 'dm-2'])
    // Local index meta (adopted title/universe) wins over the export header.
    expect(store.getSessionMeta('daemon-only-body')?.title).toBe('Daemon title')
    expect(store.getSessionMeta('daemon-only-body')?.universeId).toBe('u9')
    expect(store.getSessionMeta('daemon-only-body')?.messageCount).toBe(2)
  })

  it('crash after daemon import rehydrates structured fields from metadata', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const source = structuredAssistantMsg('structured hello')
    const id = await store.createSession('card-airi', { messages: [userMsg('question'), source] })
    await waitForMirrors(() => (daemonState.rows.get(id)?.messages.length ?? 0) >= 2)

    // The daemon row carries the structured fields in opaque metadata.
    const daemonRow = daemonState.rows.get(id)!
    const assistantRow = (daemonRow.messages as Array<Record<string, any>>).find(m => m.role === 'assistant')!
    expect(assistantRow.metadata.slices).toEqual(source.slices)
    expect(assistantRow.metadata.tool_results).toEqual(source.tool_results)
    expect(assistantRow.metadata.categorization).toEqual(source.categorization)
    expect(assistantRow.metadata.grounding).toEqual(source.grounding)
    expect(assistantRow.metadata.rawContent).toBe(source.rawContent)

    // Simulate the crash window: a fresh store/IDB cache that never saw the
    // body save, while the index entry (persisted first) survives.
    const stored = await storage.getItemRaw<ChatSessionRecord>(`local:chat/sessions/${id}`)
    expect(stored).not.toBeNull()
    await storage.removeItem(`local:chat/sessions/${id}`)

    setActivePinia(createPinia())
    const fresh = useChatSessionStore()
    fresh.index = store.index
    await fresh.loadSession(id)

    const loaded = fresh.sessionMessages[id] ?? []
    expect(loaded).toHaveLength(2)
    const restored = loaded.find(m => m.role === 'assistant') as Extract<ChatHistoryItem, { role: 'assistant' }>
    expect(restored).toBeDefined()
    expect(restored.content).toBe('structured hello')
    expect(restored.slices).toEqual(source.slices)
    expect(restored.tool_results).toEqual(source.tool_results)
    expect(restored.categorization).toEqual(source.categorization)
    expect(restored.grounding).toEqual(source.grounding)
    expect(restored.rawContent).toBe(source.rawContent)
    expect(restored.cadenceBubbles).toEqual(source.cadenceBubbles)

    // The hydrate also rebuilt the IDB cache with the structured fields.
    const cached = await storage.getItemRaw<ChatSessionRecord>(`local:chat/sessions/${id}`)
    const cachedAssistant = cached?.messages.find(m => m.role === 'assistant') as Extract<ChatHistoryItem, { role: 'assistant' }> | undefined
    expect(cachedAssistant?.slices).toEqual(source.slices)
  })

  it('persistSession awaits the daemon import inside the persist queue', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const id = await store.createSession('card-airi', { messages: [userMsg('awaited')] })
    await waitForMirrors(() => daemonState.calls.some(c => c.action === 'sessions.activate'))
    daemonState.calls.length = 0
    daemonState.rows.delete(id)

    // persistSessionMessages is void-wrapped; drain via a second awaited op:
    // renameSession awaits persistSession for a loaded timeline, so a
    // resolved rename proves the queued import already landed.
    store.persistSessionMessages(id)
    await store.renameSession(id, 'Awaited rename')

    expect(daemonState.calls.some(c => c.action === 'sessions.import')).toBe(true)
    expect(daemonState.rows.get(id)?.messages.length).toBe(1)
    expect(store.getSessionMeta(id)?.title).toBe('Awaited rename')
  })
})

describe('session-store custody flip (T3-1b)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    resetDaemon()
    vi.spyOn(console, 'error').mockImplementation(() => {})
  })

  it('createSession daemon-first: body present after await, no mirror settling needed', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const sessionId = await store.createSession('card-airi', { messages: [userMsg('custody')] })

    // T3-1b flip: the daemon import is awaited inside
    // createSession's persist task, so the body is daemon-side
    // immediately after the await (before it rode persistSession).
    expect(daemonState.rows.get(sessionId)?.messages.length).toBe(1)
    expect(store.getSessionMeta(sessionId)?.title).toBeUndefined()
    // Per-character active stays TS-owned in the local index.
    expect(store.index?.characters['card-airi']?.activeSessionId).toBe(sessionId)
  })

  it('daemon-down degraded write: failing import still persists locally, next persist retries daemon-first', async () => {
    daemonState.enabled = true
    daemonState.fail = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const id = await store.createSession('card-airi', { messages: [userMsg('degraded')] })
    expect(store.getSessionMeta(id)).not.toBeNull()
    expect(store.sessionMessages[id]?.length).toBe(1)
    // Daemon came back: the next persist imports daemon-first.
    daemonState.fail = false
    daemonState.calls.length = 0
    await store.renameSession(id, 'Recovered')
    expect(daemonState.rows.get(id)?.messages.length).toBe(1)
    expect(daemonState.rows.get(id)?.title).toBe('Recovered')
  })

  it('deleteSession daemon-first: row gone when deleteSession resolves', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const id = await store.createSession('card-airi', { messages: [userMsg('x')] })
    expect(daemonState.rows.has(id)).toBe(true)
    await store.deleteSession(id)
    expect(daemonState.rows.has(id)).toBe(false)
  })

  it('migrateSessionUniverse daemon-first: universe stamped daemon-side on resolve', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const id = await store.createSession('card-airi', { messages: [userMsg('x')] })
    await store.migrateSessionUniverse(id, 'u-flip')
    expect(daemonState.rows.get(id)?.metadata.universeId).toBe('u-flip')
  })

  it('rename of unopened timeline goes daemon-first (import before cache save)', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const id = await store.createSession('card-airi', { messages: [userMsg('x')] })
    // Simulate an unopened timeline: index entry stays, memory goes.
    delete store.sessionMessages[id]
    delete store.sessionMetas[id]
    daemonState.calls.length = 0
    await store.renameSession(id, 'Unopened rename')
    expect(daemonState.calls.some(c => c.action === 'sessions.import')).toBe(true)
    expect(daemonState.rows.get(id)?.title).toBe('Unopened rename')
  })
})

describe('session-store degraded replay sweep (T-final)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    resetDaemon()
    vi.spyOn(console, 'error').mockImplementation(() => {})
  })

  const localMeta = (sessionId: string) => ({
    sessionId,
    userId: 'local-user',
    characterId: 'card-airi',
    title: 'Degraded write',
    createdAt: 5,
    updatedAt: 6,
  })

  it('IDB-only index session absent from daemon list is mirrored on init', async () => {
    daemonState.enabled = true
    const store = useChatSessionStore()
    // Written while the daemon was down: index entry + IDB record only.
    await storage.setItemRaw('local:chat/sessions/degraded-1', {
      meta: localMeta('degraded-1'),
      messages: [userMsg('degraded body')],
    })
    store.index = { userId: 'local-user', characters: { 'card-airi': { activeSessionId: 'degraded-1', sessions: { 'degraded-1': localMeta('degraded-1') } } } }

    await store.refreshDaemonSessions()

    expect(daemonState.calls.some(c => c.action === 'sessions.import')).toBe(true)
    expect(daemonState.rows.get('degraded-1')?.messages.length).toBe(1)
    expect(daemonState.rows.get('degraded-1')?.title).toBe('Degraded write')
  })

  it('mirror failure on replay does not throw; session stays readable from IDB', async () => {
    daemonState.enabled = true
    daemonState.fail = true
    const store = useChatSessionStore()
    await storage.setItemRaw('local:chat/sessions/degraded-2', {
      meta: localMeta('degraded-2'),
      messages: [userMsg('still local')],
    })
    store.index = { userId: 'local-user', characters: { 'card-airi': { activeSessionId: 'degraded-2', sessions: { 'degraded-2': localMeta('degraded-2') } } } }

    // Daemon still down: init resolves (fails soft), zero rows land.
    await expect(store.refreshDaemonSessions()).resolves.toBe(0)
    expect(daemonState.rows.has('degraded-2')).toBe(false)

    // Cache-only read path unaffected.
    await store.loadSession('degraded-2')
    expect(store.sessionMessages['degraded-2']?.map(m => m.content)).toEqual(['still local'])
  })

  it('session already in daemon list is not re-mirrored by the pass', async () => {
    daemonState.enabled = true
    daemonState.rows.set('known-1', {
      id: 'known-1',
      title: 'Daemon title',
      metadata: { characterId: 'card-airi' },
      messages: [],
    })
    const store = useChatSessionStore()
    await storage.setItemRaw('local:chat/sessions/known-1', {
      meta: localMeta('known-1'),
      messages: [userMsg('daemon already has it')],
    })
    store.index = { userId: 'local-user', characters: { 'card-airi': { activeSessionId: 'known-1', sessions: { 'known-1': localMeta('known-1') } } } }

    daemonState.calls.length = 0
    await store.refreshDaemonSessions()

    expect(daemonState.calls.some(c => c.action === 'sessions.import')).toBe(false)
  })

  it('hasDaemon false (stage-web shape): zero import calls', async () => {
    const store = useChatSessionStore()
    await storage.setItemRaw('local:chat/sessions/web-1', {
      meta: localMeta('web-1'),
      messages: [userMsg('web only')],
    })
    store.index = { userId: 'local-user', characters: { 'card-airi': { activeSessionId: 'web-1', sessions: { 'web-1': localMeta('web-1') } } } }

    await store.refreshDaemonSessions()

    expect(daemonState.calls.length).toBe(0)
  })
})

describe('session-store lost-index guarantee (T-final 2a)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    resetDaemon()
    vi.spyOn(console, 'error').mockImplementation(() => {})
  })

  it('degraded write persists the index before the body', async () => {
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const setItemRawSpy = vi.spyOn(storage, 'setItemRaw')

    const id = await store.createSession('card-airi', { messages: [userMsg('guaranteed')] })

    expect(setItemRawSpy).toHaveBeenCalledWith(`local:chat/sessions/${id}`, expect.objectContaining({
      meta: expect.objectContaining({ sessionId: id }),
    }))
    const indexCall = setItemRawSpy.mock.calls.findIndex(c => String(c[0]).startsWith('local:chat/index/'))
    const sessionCall = setItemRawSpy.mock.calls.findIndex(c => c[0] === `local:chat/sessions/${id}`)
    expect(indexCall).toBeGreaterThanOrEqual(0)
    expect(indexCall).toBeLessThan(sessionCall)
    const saved = await storage.getItemRaw<ChatSessionRecord>(`local:chat/sessions/${id}`)
    expect(saved?.messages.map(m => m.content)).toEqual(['guaranteed'])
    setItemRawSpy.mockRestore()
  })

  it('index-persist failure skips the body write and does not throw out of the public path', async () => {
    const store = useChatSessionStore()
    store.index = { userId: 'local-user', characters: {} }

    const id = await store.createSession('card-airi', { messages: [userMsg('first')] })

    const setItemRawSpy = vi.spyOn(storage, 'setItemRaw').mockImplementation(async (key: string) => {
      if (key.startsWith('local:chat/index/'))
        throw new Error('index write failed')
    })

    store.persistSessionMessages(id)
    await expect(store.renameSession(id, 'After failure')).resolves.toBe(true)

    expect(setItemRawSpy.mock.calls.some(c => c[0] === `local:chat/sessions/${id}`)).toBe(false)
    setItemRawSpy.mockRestore()
  })
})

describe('session-store R5 lost-index migration proof (repo-plan step 5)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    resetDaemon()
    vi.spyOn(console, 'error').mockImplementation(() => {})
  })

  const localMeta = (sessionId: string) => ({
    sessionId,
    userId: 'local',
    characterId: 'card-airi',
    title: 'Lost-index orphan',
    createdAt: 5,
    updatedAt: 6,
  })

  it('lost-index orphan: body-only record is re-indexed on cold init and replay-imported daemon-side', async () => {
    daemonState.enabled = true
    // Seed ONLY the body key; the stored index is absent entirely.
    await storage.setItemRaw('local:chat/sessions/orphan-1', {
      meta: localMeta('orphan-1'),
      messages: [userMsg('orphan body')],
    })

    const store = useChatSessionStore()
    await store.initialize()

    // Reconstruct re-indexed the orphan into its character bucket.
    expect(store.index?.userId).toBe('local')
    expect(store.index?.characters['card-airi']?.sessions['orphan-1']).toMatchObject({
      sessionId: 'orphan-1',
      characterId: 'card-airi',
      title: 'Lost-index orphan',
    })
    expect(store.getSessionMeta('orphan-1')?.title).toBe('Lost-index orphan')
    // Replay imported it daemon-side on the same cold init.
    expect(daemonState.calls.some(c => c.action === 'sessions.import')).toBe(true)
    expect(daemonState.rows.get('orphan-1')?.messages.length).toBeGreaterThanOrEqual(1)
    expect(daemonState.rows.get('orphan-1')?.messages[0]).toMatchObject({ content: 'orphan body' })
    expect(daemonState.rows.get('orphan-1')?.title).toBe('Lost-index orphan')
  })

  it('escape-1: meta-null body is skipped in the same cold init while the parseable orphan migrates', async () => {
    daemonState.enabled = true
    // Parseable orphan + meta-null (corrupt) record side by side.
    await storage.setItemRaw('local:chat/sessions/orphan-escape-good', {
      meta: localMeta('orphan-escape-good'),
      messages: [userMsg('good orphan')],
    })
    await storage.setItemRaw('local:chat/sessions/orphan-escape-null', {
      meta: null,
      messages: [userMsg('null-meta body')],
    })

    const store = useChatSessionStore()
    await store.initialize()

    // The parseable orphan re-indexes and migrates daemon-side.
    expect(store.index?.characters['card-airi']?.sessions['orphan-escape-good']).toMatchObject({
      sessionId: 'orphan-escape-good',
      characterId: 'card-airi',
    })
    expect(daemonState.rows.get('orphan-escape-good')?.messages.length).toBeGreaterThanOrEqual(1)
    expect(daemonState.rows.get('orphan-escape-good')?.messages[0]).toMatchObject({ content: 'good orphan' })
    // Escape-1 hole, documented explicitly: the meta-null record is
    // skipped by reconstruct (no index entry) and therefore never
    // reaches the replay pass (not imported, no daemon row).
    const allIndexedIds = Object.values(store.index?.characters ?? {}).flatMap(c => Object.keys(c.sessions))
    expect(allIndexedIds).not.toContain('orphan-escape-null')
    expect(daemonState.rows.has('orphan-escape-null')).toBe(false)
    const importPayloads = daemonState.calls.filter(c => c.action === 'sessions.import').map(c => String(c.payload.jsonl ?? ''))
    expect(importPayloads.some(j => j.includes('orphan-escape-null'))).toBe(false)
  })
})
