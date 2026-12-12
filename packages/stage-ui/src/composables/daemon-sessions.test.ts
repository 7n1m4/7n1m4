import { describe, expect, it, vi } from 'vitest'
import type { ChatHistoryItem } from '../types/chat'
import type { DaemonSessionsOptions, DaemonSessionsTransport } from './daemon-sessions'

import {
  activateDaemonSession,
  autoTitleDaemonSession,
  createDaemonSession,
  daemonToChatMessage,
  deleteDaemonSession,
  exportDaemonSession,
  forkDaemonSession,
  getChatSessionIndex,
  getChatSessionRecordWithHydrate,
  importDaemonSession,
  listDaemonSessions,
  parseDaemonSessionJsonl,
  sessionToDaemonJsonl,
  setDaemonSessionCharacter,
  setDaemonSessionUniverse,
} from './daemon-sessions'

/**
 * The daemon sessions seam (`sessions.*`): pinned payloads per verb,
 * reply normalization, no-daemon/abort gating. The transport is injected
 * per call (the `daemon-speech.test.ts` pattern), so only the wire shape
 * and gating rules run here.
 */

function harness(replies: Record<string, unknown>): { actions: Array<{ action: string, payload: Record<string, unknown> }>, options: DaemonSessionsOptions } {
  const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
  const daemonRequest: DaemonSessionsTransport = async <T>(action: string, payload: Record<string, unknown> = {}): Promise<T> => {
    actions.push({ action, payload })
    if (!(action in replies))
      throw new Error(`unexpected daemon action ${action}`)
    const reply = replies[action]
    if (reply instanceof Error)
      throw reply
    return reply as T
  }
  return { actions, options: { daemonRequest, hasDaemon: () => true } }
}

describe('createDaemonSession', () => {
  it('forwards title/characterId/universeId/metadata and normalizes the reply', async () => {
    const { actions, options } = harness({
      'sessions.create': {
        sessionId: 'daemon-1',
        title: 'Nap time',
        createdAt: 100,
        updatedAt: 200,
        metadata: { characterId: 'c1', universeId: 'u1', localSessionId: 'local-1' },
      },
    })

    const reply = await createDaemonSession({
      title: '  Nap time  ',
      characterId: 'c1',
      universeId: 'u1',
      metadata: { localSessionId: 'local-1' },
    }, options)

    expect(actions).toEqual([{
      action: 'sessions.create',
      payload: {
        title: 'Nap time',
        characterId: 'c1',
        universeId: 'u1',
        metadata: { localSessionId: 'local-1' },
      },
    }])
    expect(reply).toMatchObject({ sessionId: 'daemon-1', title: 'Nap time', createdAt: 100, updatedAt: 200 })
  })

  it('omits blank fields instead of sending empty stamps', async () => {
    const { actions, options } = harness({ 'sessions.create': { sessionId: 'd', title: 'New chat', metadata: {} } })

    await createDaemonSession({ title: '   ', characterId: '', universeId: '  ' }, options)

    expect(actions[0].payload).toEqual({})
  })

  it('throws when the reply carries no session id', async () => {
    const { options } = harness({ 'sessions.create': { title: 'x' } })
    await expect(createDaemonSession({}, options)).rejects.toThrow(/no session id/)
  })

  it('no-daemon: throws without any RPC', async () => {
    const daemonRequest = vi.fn()
    await expect(createDaemonSession({}, { daemonRequest, hasDaemon: () => false })).rejects.toThrow('daemon unavailable')
    expect(daemonRequest).not.toHaveBeenCalled()
  })

  it('abort-discard: aborted before the RPC throws AbortError, no call', async () => {
    const controller = new AbortController()
    controller.abort()
    const daemonRequest = vi.fn()
    await expect(createDaemonSession({}, { daemonRequest, hasDaemon: () => true, signal: controller.signal }))
      .rejects.toMatchObject({ name: 'AbortError' })
    expect(daemonRequest).not.toHaveBeenCalled()
  })
})

describe('listDaemonSessions', () => {
  it('normalizes snake_case rows and passes limit/cursor through', async () => {
    const cursor = { updatedAt: 5, rowId: 9 }
    const { actions, options } = harness({
      'sessions.list': {
        sessions: [
          { id: 's1', title: 'One', created_at: 1, updated_at: 2, metadata: { characterId: 'c1' } },
          { id: 's2', title: 'Two', createdAt: 3, updatedAt: 4, metadata: null },
          { title: 'no id' },
        ],
        truncated: true,
        cursor,
      },
    })

    const page = await listDaemonSessions({ limit: 50, cursor }, options)

    expect(actions).toEqual([{ action: 'sessions.list', payload: { limit: 50, cursor } }])
    expect(page.sessions).toEqual([
      { id: 's1', title: 'One', createdAt: 1, updatedAt: 2, metadata: { characterId: 'c1' } },
      { id: 's2', title: 'Two', createdAt: 3, updatedAt: 4, metadata: {} },
    ])
    expect(page.truncated).toBe(true)
    expect(page.cursor).toEqual(cursor)
  })

  it('returns an empty page on a reply without a sessions array', async () => {
    const { options } = harness({ 'sessions.list': {} })
    await expect(listDaemonSessions({}, options)).resolves.toEqual({ sessions: [], truncated: false })
  })
})

describe('export/import/delete round-trip', () => {
  it('export forwards snake_case session_id and rejects an empty snapshot', async () => {
    const { actions, options } = harness({ 'sessions.export': { jsonl: '{"type":"session"}\n' } })
    await expect(exportDaemonSession('s1', options)).resolves.toBe('{"type":"session"}\n')
    expect(actions).toEqual([{ action: 'sessions.export', payload: { session_id: 's1' } }])

    const empty = harness({ 'sessions.export': { jsonl: '' } })
    await expect(exportDaemonSession('s1', empty.options)).rejects.toThrow(/empty snapshot/)
  })

  it('import forwards jsonl verbatim and returns the LWW status', async () => {
    const { actions, options } = harness({ 'sessions.import': { status: 'applied', revision: 42 } })
    await expect(importDaemonSession('line1\nline2\n', options)).resolves.toEqual({ status: 'applied', revision: 42 })
    expect(actions).toEqual([{ action: 'sessions.import', payload: { jsonl: 'line1\nline2\n' } }])
  })

  it('delete forwards sessionId and reports the deleted flag', async () => {
    const { actions, options } = harness({ 'sessions.delete': { deleted: false } })
    await expect(deleteDaemonSession('gone', options)).resolves.toEqual({ deleted: false })
    expect(actions).toEqual([{ action: 'sessions.delete', payload: { sessionId: 'gone' } }])
  })

describe('parseDaemonSessionJsonl', () => {
  it('parses header and message lines in stored order', () => {
    const jsonl = [
      JSON.stringify({ type: 'session', session: { id: 's1', title: 'Hello', created_at: 10, updated_at: 20, metadata: { characterId: 'c1', universeId: 'u1' } } }),
      JSON.stringify({ type: 'message', message: { id: 'm1', session_id: 's1', role: 'user', content: 'hi', created_at: 11, metadata: {} } }),
      JSON.stringify({ type: 'message', message: { id: 'm2', session_id: 's1', role: 'assistant', content: 'hello back', created_at: 12, metadata: {} } }),
      '',
    ].join('\n')

    expect(parseDaemonSessionJsonl(jsonl)).toEqual({
      id: 's1',
      title: 'Hello',
      createdAt: 10,
      updatedAt: 20,
      metadata: { characterId: 'c1', universeId: 'u1' },
      messages: [
        { id: 'm1', role: 'user', content: 'hi', createdAt: 11 },
        { id: 'm2', role: 'assistant', content: 'hello back', createdAt: 12 },
      ],
    })
  })

  it('tolerates camelCase timestamps and skips malformed or contentless lines', () => {
    const jsonl = [
      JSON.stringify({ type: 'session', session: { id: 's2', title: '', createdAt: 1, updatedAt: 2, metadata: null } }),
      'not json',
      JSON.stringify({ type: 'message', message: { id: 'bad', role: '', content: 'no role' } }),
      JSON.stringify({ type: 'message', message: { id: 'm3', role: 'user', content: 42 } }),
      JSON.stringify({ type: 'message', message: { id: 'm4', role: 'user', content: 'kept', createdAt: 3 } }),
    ].join('\n')

    expect(parseDaemonSessionJsonl(jsonl)).toEqual({
      id: 's2',
      title: '',
      createdAt: 1,
      updatedAt: 2,
      metadata: {},
      messages: [{ id: 'm4', role: 'user', content: 'kept', createdAt: 3 }],
    })
  })

  it('returns null when no header parses', () => {
    expect(parseDaemonSessionJsonl('')).toBeNull()
    expect(parseDaemonSessionJsonl(JSON.stringify({ type: 'message', message: { role: 'user', content: 'hi' } }))).toBeNull()
  })
})
})

const roundTripMeta = { sessionId: 's-rt', title: 'Round trip', createdAt: 100, updatedAt: 200, characterId: 'relu', universeId: 'u1' }

describe('sessionToDaemonJsonl structured round-trip', () => {
  it('carries structured fields through metadata and restores them field-identical', () => {
    const original: ChatHistoryItem[] = [
      {
        id: 'm1',
        role: 'assistant',
        content: 'hello',
        createdAt: 110,
        slices: [
          { type: 'text', text: 'hello' },
          { type: 'tool-call', toolCall: { args: '{}', toolCallId: 'tc1', toolCallType: 'function', toolName: 'ping' }, state: 'done', result: 'pong' },
        ],
        tool_results: [{ id: 'tc1', result: 'pong' }],
        rawContent: '<|ACTOR:solo|>hello',
        categorization: { speech: 'hello', reasoning: 'greeting' },
        grounding: { queries: ['q'], hits: [{ id: 'h1', title: 'T', score: 0.5 }] },
        cadenceBubbles: ['hello'],
        cadenceBubbleRanges: [{ start: 0, end: 5 }],
      } as ChatHistoryItem,
      {
        id: 'm2',
        role: 'tool',
        content: 'tool output',
        createdAt: 111,
        tool_call_id: 'tc1',
      } as unknown as ChatHistoryItem,
    ]
    const jsonl = sessionToDaemonJsonl(roundTripMeta, original, () => 'unused-id')
    const lines = jsonl.trim().split('\n')
    expect(lines).toHaveLength(3)
    const firstMessage = JSON.parse(lines[1]).message
    expect(firstMessage.role).toBe('assistant')
    expect(firstMessage.content).toBe('hello')
    expect(firstMessage.metadata.slices).toEqual((original[0] as unknown as Record<string, unknown>).slices)
    expect(firstMessage.metadata.tool_results).toEqual((original[0] as unknown as Record<string, unknown>).tool_results)
    expect(firstMessage.metadata.categorization).toEqual((original[0] as unknown as Record<string, unknown>).categorization)
    expect(firstMessage.metadata.grounding).toEqual((original[0] as unknown as Record<string, unknown>).grounding)

    const parsed = parseDaemonSessionJsonl(jsonl)
    expect(parsed).not.toBeNull()
    const restored = parsed!.messages.map(m => daemonToChatMessage(m))
    expect(restored).toEqual(original.map(m => JSON.parse(JSON.stringify(m))))
  })

  it('legacy string-content lines without structured metadata still parse to text-only messages', () => {
    const jsonl = [
      JSON.stringify({ type: 'session', session: { id: 'legacy', title: 'Old', created_at: 1, updated_at: 2, metadata: {} } }),
      JSON.stringify({ type: 'message', message: { id: 'lm1', session_id: 'legacy', role: 'user', content: 'plain text', created_at: 3, metadata: {} } }),
    ].join('\n')
    const parsed = parseDaemonSessionJsonl(jsonl)
    expect(parsed).not.toBeNull()
    expect(parsed!.messages).toEqual([{ id: 'lm1', role: 'user', content: 'plain text', createdAt: 3 }])
    expect(daemonToChatMessage(parsed!.messages[0])).toEqual({
      id: 'lm1',
      role: 'user',
      content: 'plain text',
      createdAt: 3,
    })
  })

  it('non-string content parts survive as JSON content', () => {
    const parts = [
      { type: 'text', text: 'see this' },
      { type: 'image_url', image_url: { url: 'https://example.test/a.png' } },
    ]
    const original: ChatHistoryItem[] = [
      { id: 'pm1', role: 'user', content: parts, createdAt: 42 } as unknown as ChatHistoryItem,
    ]
    const jsonl = sessionToDaemonJsonl(roundTripMeta, original, () => 'unused-id')
    const parsed = parseDaemonSessionJsonl(jsonl)
    expect(parsed).not.toBeNull()
    expect(parsed!.messages[0].content).toBe(JSON.stringify(parts))
    expect(daemonToChatMessage(parsed!.messages[0]).content).toEqual(parts)
  })
})

describe('forkDaemonSession', () => {
  it('forwards camelCase ids and returns the new daemon id', async () => {
    const { actions, options } = harness({ 'sessions.fork': { session_id: 'fork-new' } })
    await expect(forkDaemonSession({ sessionId: 'src', atIndex: 2 }, options)).resolves.toBe('fork-new')
    expect(actions).toEqual([{ action: 'sessions.fork', payload: { sessionId: 'src', atIndex: 2 } }])
  })

  it('re-stamps the universe on the forked row when one is given', async () => {
    const { actions, options } = harness({
      'sessions.fork': { sessionId: 'fork-new' },
      'sessions.universe.set': { ok: true, session_id: 'fork-new', universe_id: 'u2' },
    })

    await expect(forkDaemonSession({ sessionId: 'src', universeId: 'u2' }, options)).resolves.toBe('fork-new')

    expect(actions.map(a => a.action)).toEqual(['sessions.fork', 'sessions.universe.set'])
    expect(actions[1].payload).toEqual({ sessionId: 'fork-new', universeId: 'u2' })
  })

  it('throws when the fork reply carries no id', async () => {
    const { options } = harness({ 'sessions.fork': {} })
    await expect(forkDaemonSession({ sessionId: 'src' }, options)).rejects.toThrow(/no session id/)
  })
})

describe('activate/universe/auto_title', () => {
  it('activate forwards the requested id and returns the daemon choice', async () => {
    const { actions, options } = harness({ 'sessions.activate': { ok: true, session_id: 's9' } })
    await expect(activateDaemonSession('s9', options)).resolves.toBe('s9')
    expect(actions).toEqual([{ action: 'sessions.activate', payload: { sessionId: 's9' } }])
  })

  it('activate without an id sends an empty payload (daemon heals its own choice)', async () => {
    const { actions, options } = harness({ 'sessions.activate': { ok: true, sessionId: 'healed' } })
    await expect(activateDaemonSession(undefined, options)).resolves.toBe('healed')
    expect(actions).toEqual([{ action: 'sessions.activate', payload: {} }])
  })

  it('universe.set forwards sessionId/universeId', async () => {
    const { actions, options } = harness({ 'sessions.universe.set': { ok: true } })
    await setDaemonSessionUniverse('s1', 'u2', options)
    expect(actions).toEqual([{ action: 'sessions.universe.set', payload: { sessionId: 's1', universeId: 'u2' } }])
  })

  it('character.set forwards session_id/character_id', async () => {
    const { actions, options } = harness({ 'sessions.character.set': { ok: true, session_id: 's1', character_id: 'c2' } })
    await setDaemonSessionCharacter('s1', 'c2', options)
    expect(actions).toEqual([{ action: 'sessions.character.set', payload: { session_id: 's1', character_id: 'c2' } }])
  })

  it('character.set no-daemon: throws without any RPC (sibling parity)', async () => {
    const daemonRequest = vi.fn()
    await expect(setDaemonSessionCharacter('s1', 'c2', { daemonRequest, hasDaemon: () => false })).rejects.toThrow('daemon unavailable')
    expect(daemonRequest).not.toHaveBeenCalled()
  })

  it('auto_title returns the stored title', async () => {
    const { actions, options } = harness({ 'sessions.auto_title': { ok: true, session_id: 's1', title: 'Hello there' } })
    await expect(autoTitleDaemonSession('s1', options)).resolves.toBe('Hello there')
    expect(actions).toEqual([{ action: 'sessions.auto_title', payload: { sessionId: 's1' } }])
  })
})

describe('getChatSessionRecordWithHydrate (T-final 2c)', () => {
  const jsonl = [
    JSON.stringify({ type: 'session', session: { id: 's1', title: 'Daemon title', created_at: 10, updated_at: 20, metadata: { characterId: 'c1', universeId: 'u1' } } }),
    JSON.stringify({ type: 'message', message: { id: 'm1', session_id: 's1', role: 'user', content: 'hello from daemon', created_at: 11, metadata: {} } }),
  ].join('\n')

  it('returns the cached record on an IDB hit without consulting the daemon or loadSession', async () => {
    const { actions, options } = harness({ 'sessions.export': { jsonl } })
    const cached = { meta: { sessionId: 's1', userId: 'local', characterId: 'c1', createdAt: 1, updatedAt: 2 }, messages: [{ id: 'x', role: 'user', content: 'cached', createdAt: 1 }] }
    const record = await getChatSessionRecordWithHydrate('s1', null, {
      ...options,
      io: {
        getSession: vi.fn(async () => cached as never),
        loadSession: vi.fn(async () => { throw new Error('must not load') }),
        saveSession: vi.fn(async () => {}),
        getSessionMeta: () => null,
      },
    })
    expect(record).toBe(cached)
    expect(actions).toEqual([])
  })

  it('falls back to loadSession hydrate then re-reads IDB on an IDB miss', async () => {
    const { options } = harness({ 'sessions.export': { jsonl } })
    const hydrated = { meta: { sessionId: 's1', userId: 'local', characterId: 'c1', createdAt: 1, updatedAt: 2 }, messages: [{ id: 'm1', role: 'user', content: 'hydrated', createdAt: 11 }] }
    const getSession = vi.fn()
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(hydrated as never)
    const loadSession = vi.fn(async () => {})
    const record = await getChatSessionRecordWithHydrate('s1', null, {
      ...options,
      io: { getSession, loadSession, saveSession: vi.fn(async () => {}), getSessionMeta: () => null },
    })
    expect(loadSession).toHaveBeenCalledWith('s1')
    expect(record).toBe(hydrated)
  })

  it('falls back to direct export and caches on an IDB miss with no store meta', async () => {
    const { actions, options } = harness({ 'sessions.export': { jsonl } })
    const saved: unknown[] = []
    const record = await getChatSessionRecordWithHydrate('s1', null, {
      ...options,
      io: {
        getSession: vi.fn(async () => null),
        loadSession: vi.fn(async () => {}),
        saveSession: vi.fn(async (_sid: string, r: unknown) => { saved.push(r) }),
        getSessionMeta: () => null,
      },
    })
    expect(actions).toEqual([{ action: 'sessions.export', payload: { session_id: 's1' } }])
    expect(record?.meta).toMatchObject({ sessionId: 's1', characterId: 'c1', universeId: 'u1', title: 'Daemon title', messageCount: 1 })
    expect(record?.messages[0]).toMatchObject({ id: 'm1', role: 'user', content: 'hello from daemon' })
    expect(saved).toHaveLength(1)
    expect(saved[0]).toBe(record)
  })

  it('export failure returns null without throwing', async () => {
    const { options } = harness({ 'sessions.export': new Error('daemon down') })
    await expect(getChatSessionRecordWithHydrate('s1', null, {
      ...options,
      io: {
        getSession: vi.fn(async () => null),
        loadSession: vi.fn(async () => {}),
        saveSession: vi.fn(async () => {}),
        getSessionMeta: () => null,
      },
    })).resolves.toBeNull()
  })
})

describe('getChatSessionIndex (T-final R4)', () => {
  const storeIndex = {
    userId: 'local',
    characters: {
      'char-1': {
        activeSessionId: 'sess-1',
        sessions: {
          'sess-1': { sessionId: 'sess-1', userId: 'local', characterId: 'char-1', messageCount: 7, createdAt: 10, updatedAt: 20 },
        },
      },
    },
  }
  const repoIndex = {
    userId: 'local',
    characters: {
      'char-repo': {
        activeSessionId: 'sess-repo',
        sessions: {
          'sess-repo': { sessionId: 'sess-repo', userId: 'local', characterId: 'char-repo', messageCount: 3, createdAt: 10, updatedAt: 20 },
        },
      },
    },
  }

  it('store-index hit returns the store index without consulting the repo', async () => {
    const getRepoIndex = vi.fn(async () => repoIndex as never)
    const index = await getChatSessionIndex('local', {
      io: { getStoreIndex: async () => storeIndex as never, getRepoIndex },
    })
    expect(index).toBe(storeIndex)
    expect(getRepoIndex).not.toHaveBeenCalled()
    // TS-index-only semantics preserved verbatim (no sessions.list shape).
    expect(index?.characters['char-1']?.activeSessionId).toBe('sess-1')
    expect(index?.characters['char-1']?.sessions['sess-1']?.messageCount).toBe(7)
  })

  it('store miss falls back to the repo index (prior behavior)', async () => {
    const getRepoIndex = vi.fn(async (_userId: string) => repoIndex as never)
    const index = await getChatSessionIndex('local', {
      io: { getStoreIndex: async () => null, getRepoIndex },
    })
    expect(index).toBe(repoIndex)
    expect(getRepoIndex).toHaveBeenCalledWith('local')
  })

  it('store failure falls back to the repo index without throwing', async () => {
    const getRepoIndex = vi.fn(async () => repoIndex as never)
    const index = await getChatSessionIndex('local', {
      io: {
        getStoreIndex: async () => { throw new Error('store unavailable') },
        getRepoIndex,
      },
    })
    expect(index).toBe(repoIndex)
  })

  it('repo failure returns null without throwing', async () => {
    const index = await getChatSessionIndex('local', {
      io: {
        getStoreIndex: async () => null,
        getRepoIndex: async () => { throw new Error('idb down') },
      },
    })
    expect(index).toBeNull()
  })
})
