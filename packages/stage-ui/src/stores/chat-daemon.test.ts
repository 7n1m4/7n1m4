import { createTestingPinia } from '@pinia/testing'
import { setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import { useChatOrchestratorStore } from './chat'
import { useChatSessionStore } from './chat/session-store'
import { useLLM } from './llm'
import { useStickersStore } from './stickers'

/**
 * Wave-11 S2: chat send daemon-direct. The daemon transport is an
 * in-memory fake behind the daemon-rpc seam (the session-store.daemon
 * pattern): `chat.send` acks, deltas arrive through the fake socket the
 * production seam opens, and the terminal delta ends the turn. Local
 * IndexedDB (in-memory unstorage in tests) stays authoritative for the
 * persisted messages the store API exposes.
 */

vi.mock('vue-i18n', () => ({
  useI18n: () => ({
    t: (key: string) => key,
  }),
}))

vi.mock('./modules/airi-card', () => {
  const card = {
    name: 'Airi',
    description: 'A test companion',
    extensions: { airi: {} },
  }
  return {
    // Keep in sync with chat-cancellation.test.ts: ingest throws without
    // the buildSystemPrompt export. buildPersonaPrompt feeds chat.send.
    buildSystemPrompt: (card: any) => card?.systemPrompt || '',
    buildPersonaPrompt: (card: any) => (card ? { description: card.description } : undefined),
    useAiriCardStore: () => ({
      activeCard: ref(card),
      activeCardId: ref('card-airi'),
      systemPrompt: ref(''),
      isModelSyncPrevented: false,
      getCard: vi.fn(() => card),
      updateCard: vi.fn(),
    }),
  }
})

vi.mock('./providers', () => ({
  useProvidersStore: () => ({
    getProviderInstance: vi.fn(async () => ({})),
    getProviderConfig: vi.fn(() => ({})),
    getModelsForProvider: vi.fn(() => [{ id: 'test-model', capabilities: [] }]),
  }),
}))

vi.mock('./modules/consciousness', () => ({
  useConsciousnessStore: () => ({
    activeProvider: ref('test-provider'),
    activeModel: ref('test-model'),
  }),
}))

vi.mock('./modules/vision', () => ({
  useVisionStore: () => ({
    activeProvider: null,
    activeModel: null,
    promptShimDirect: '',
  }),
}))

const daemonState = vi.hoisted(() => ({
  enabled: false,
  failSend: false,
  calls: [] as Array<{ action: string, payload: Record<string, unknown> }>,
  sockets: [] as FakeSocketLike[],
}))

interface FakeSocketLike {
  sent: Array<Record<string, unknown>>
  closed: boolean
  onopen: (() => void) | null
  onerror: (() => void) | null
  onclose: (() => void) | null
  onmessage: ((event: { data: unknown }) => void) | null
}

vi.mock('../composables/daemon-rpc', () => {
  return {
    hasDaemon: () => daemonState.enabled,
    resolveDaemonWebSocketUrl: () => 'ws://localhost:6121/ws',
    daemonRequest: vi.fn(async (action: string, payload: Record<string, unknown> = {}) => {
      daemonState.calls.push({ action, payload })
      if (action === 'chat.cancel')
        return { cancelled: true }
      throw new Error(`unexpected daemon action ${action}`)
    }),
  }
})

vi.mock('../composables/daemon-sessions', () => ({
  createDaemonSession: vi.fn(async () => ({ sessionId: 'daemon-x', title: 't', createdAt: 1, updatedAt: 1, metadata: {} })),
  listDaemonSessions: vi.fn(async () => ({ sessions: [], truncated: false })),
  importDaemonSession: vi.fn(async () => ({ status: 'applied', revision: 1 })),
  deleteDaemonSession: vi.fn(async () => ({ deleted: true })),
  forkDaemonSession: vi.fn(async () => 'daemon-fork'),
  setDaemonSessionUniverse: vi.fn(async () => {}),
  autoTitleDaemonSession: vi.fn(async () => 'title'),
  activateDaemonSession: vi.fn(async () => 'daemon-x'),
}))

function resetDaemon() {
  daemonState.enabled = false
  daemonState.failSend = false
  daemonState.calls.length = 0
  daemonState.sockets.length = 0
}


function ackSend(socket: any, sessionId: string, messageId = 'msg-daemon-1') {
  const sendFrame = socket.rpc('chat.send')
  socket.receive({ type: 'rpc', reply: true, action: 'chat.send', ok: true, id: sendFrame.id, data: { sessionId, messageId, accepted: true } })
}

function emitDelta(socket: any, sessionId: string, messageId: string, delta: string, overrides: Record<string, unknown> = {}) {
  socket.receive({
    type: 'event',
    topic: 'token.delta',
    data: { session_id: sessionId, message_id: messageId, delta, index: 0, final: false, seq: 1, ts_ms: 100, ...overrides },
  })
}

async function waitForSend(socket: any) {
  await vi.waitFor(() => expect(socket.rpc('chat.send')).toBeDefined())
}

describe('chat send daemon-direct (Wave-11 S2)', () => {
  let pinia: ReturnType<typeof createTestingPinia>

  beforeEach(() => {
    resetDaemon()
    vi.spyOn(console, 'error').mockImplementation(() => {})
    // The seam reads the auth token from localStorage; stub it.
    vi.stubGlobal('localStorage', {
      getItem: (key: string) => (key === 'settings/connection/auth-token' ? 'test-token' : null),
      setItem: () => {},
      removeItem: () => {},
    })
    // Route the seam's `new WebSocket(url)` to the fake transport.
    vi.stubGlobal('WebSocket', class {
      static instances: any[] = []
      sent: any[] = []
      closed = false
      onopen: any = null
      onerror: any = null
      onclose: any = null
      onmessage: any = null
      constructor(public url: string) {
        daemonState.sockets.push(this)
      }

      send(raw: string) {
        this.sent.push(JSON.parse(raw))
      }

      close() {
        this.closed = true
      }

      receive(frame: unknown) {
        this.onmessage?.({ data: JSON.stringify(frame) })
      }

      open() {
        this.onopen?.()
      }

      rpc(action: string) {
        return this.sent.find((f: any) => f.type === 'rpc' && f.action === action)
      }
    })
    pinia = createTestingPinia({ createSpy: vi.fn, stubActions: false })
    setActivePinia(pinia)
  })

  it('daemon turn streams into the same store state and persists', async () => {
    daemonState.enabled = true
    const chatStore = useChatOrchestratorStore(pinia)
    const chatSession = useChatSessionStore(pinia)
    const llmStore = useLLM(pinia)
    llmStore.stream = vi.fn(async () => {
      throw new Error('local stream must not run on a daemon turn')
    })

    const sessionId = 'test-session-daemon'
    chatSession.activeSessionId = sessionId
    chatSession.setSessionMessages(sessionId, [])

    const ingestPromise = chatStore.ingest('Hello daemon', { triggerOnly: false })

    await vi.waitFor(() => expect(daemonState.sockets.length).toBeGreaterThan(0))
    const socket: any = daemonState.sockets[daemonState.sockets.length - 1]
    socket.open()
    await waitForSend(socket)

    const payload = socket.rpc('chat.send').payload as Record<string, any>
    expect(payload.content).toBe('Hello daemon')
    expect(payload.sessionId).toBe(sessionId)
    expect(payload.persona).toMatchObject({ description: 'A test companion' })
    expect(payload.system).toBeUndefined()
    // S4: datetime/eternal blocks are daemon-owned (b37bbe6e). The payload
    // must never carry them — the daemon emits them server-side — and the
    // TS ingest is gated off on daemon turns so they are not double-included.
    expect(payload.contexts).toBeUndefined()
    expect(JSON.stringify(payload)).not.toContain('Current datetime:')
    expect(JSON.stringify(payload)).not.toContain('[ETERNAL RECORD]')
    // T3-2a: stickers ingest is likewise gated off on daemon turns —
    // the daemon payload carries no sticker context, so the labels must
    // not cross in any field.
    expect(JSON.stringify(payload)).not.toContain('Kawaii Sticker System')

    ackSend(socket, sessionId)
    emitDelta(socket, sessionId, 'msg-daemon-1', 'Daemon says hello, this is a long enough reply to stream.')
    emitDelta(socket, sessionId, 'msg-daemon-1', '', { final: true, reason: 'complete', index: 1, seq: 2 })

    await ingestPromise

    expect(chatStore.sending).toBe(false)
    const messages = chatSession.getSessionMessages(sessionId)
    const assistant = messages.find(m => m.role === 'assistant')
    expect(assistant?.content).toContain('Daemon says hello')
  })

  it('daemon cancellation is a clean stop with the partial reply persisted', async () => {
    daemonState.enabled = true
    const chatStore = useChatOrchestratorStore(pinia)
    const chatSession = useChatSessionStore(pinia)
    useLLM(pinia).stream = vi.fn(async () => {
      throw new Error('local stream must not run on a daemon turn')
    })

    const sessionId = 'test-session-daemon-cancel'
    chatSession.activeSessionId = sessionId
    chatSession.setSessionMessages(sessionId, [])

    const generationStoppedSpy = vi.fn()
    chatStore.onGenerationStopped(async () => {
      generationStoppedSpy()
    })

    const ingestPromise = chatStore.ingest('Cancel me', { triggerOnly: false })
    await vi.waitFor(() => expect(daemonState.sockets.length).toBeGreaterThan(0))
    const socket: any = daemonState.sockets[daemonState.sockets.length - 1]
    socket.open()
    await waitForSend(socket)
    ackSend(socket, sessionId)
    emitDelta(socket, sessionId, 'msg-daemon-1', 'Partial daemon reply before the user stops this turn.')
    // Wait until the ack landed and the partial text streamed in, so the
    // handle's daemon fields are populated before stop reads them.
    await vi.waitFor(() => expect((chatStore.streamingMessage as any)?.content ?? '').toContain('Partial daemon reply'))

    await chatStore.stopCurrentGeneration(sessionId)

    await vi.waitFor(() => expect(daemonState.calls.filter(c => c.action === 'chat.cancel')).toEqual([
      { action: 'chat.cancel', payload: { sessionId } },
    ]))
    expect(generationStoppedSpy).toHaveBeenCalledTimes(1)

    // The daemon answers the cancel with a terminal cancelled delta.
    emitDelta(socket, sessionId, 'msg-daemon-1', '', { final: true, reason: 'cancelled', index: 1, seq: 2 })
    await ingestPromise

    expect(chatStore.sending).toBe(false)
    const messages = chatSession.getSessionMessages(sessionId)
    const assistant = messages.find(m => m.role === 'assistant')
    expect((assistant as any)?.aborted).toBe(true)
    expect(assistant?.content).toContain('Partial daemon reply')
  })

  it('unsigned daemon falls back to the local send path', async () => {
    daemonState.enabled = true
    // No auth token in localStorage: the seam throws before any socket.
    vi.stubGlobal('localStorage', { getItem: () => null, setItem: () => {}, removeItem: () => {} })

    const chatStore = useChatOrchestratorStore(pinia)
    const chatSession = useChatSessionStore(pinia)
    const llmStore = useLLM(pinia)
    const fallbackStreamMessages: Array<{ content?: unknown }> = []
    llmStore.stream = vi.fn(async (_m: any, _p: any, _msgs: any, options: any) => {
      fallbackStreamMessages.push(..._msgs)
      await options.onStreamEvent({ type: 'text-delta', text: 'Local fallback reply, long enough to pass the parser gates.' })
    })

    const sessionId = 'test-session-local-fallback'
    chatSession.activeSessionId = sessionId
    chatSession.setSessionMessages(sessionId, [])
    // Seed the library so createStickersContext yields the gated
    // envelope the fallback re-ingest must carry (global row: no
    // characterId, visible to every character's currentLibrary).
    useStickersStore(pinia).libraryMetadata.push({
      id: 'test-sparkle',
      label: 'sparkle',
      addedAt: Date.now(),
      originalName: 'sparkle.png',
      mimeType: 'image/png',
    })

    await chatStore.ingest('Hello local', { triggerOnly: false })

    expect(llmStore.stream).toHaveBeenCalled()
    const messages = chatSession.getSessionMessages(sessionId)
    expect(messages.find(m => m.role === 'assistant')?.content).toContain('Local fallback reply')
    // T3-2a: the local fallback turn must still carry the stickers
    // context block (gated ingest re-ingests exactly once pre-ack).
    expect(fallbackStreamMessages.some(m => String(m.content ?? '').includes('Kawaii Sticker System'))).toBe(true)
  })

  it('daemon rpc failure before the ack falls back to local without double-sending', async () => {
    daemonState.enabled = true
    const chatStore = useChatOrchestratorStore(pinia)
    const chatSession = useChatSessionStore(pinia)
    const llmStore = useLLM(pinia)
    const rpcFallbackStreamMessages: Array<{ content?: unknown }> = []
    llmStore.stream = vi.fn(async (_m: any, _p: any, _msgs: any, options: any) => {
      rpcFallbackStreamMessages.push(..._msgs)
      await options.onStreamEvent({ type: 'text-delta', text: 'Recovered locally after the daemon refused the turn cleanly.' })
    })

    const sessionId = 'test-session-rpc-fail'
    chatSession.activeSessionId = sessionId
    chatSession.setSessionMessages(sessionId, [])
    useStickersStore(pinia).libraryMetadata.push({
      id: 'test-sparkle',
      label: 'sparkle',
      addedAt: Date.now(),
      originalName: 'sparkle.png',
      mimeType: 'image/png',
    })

    const ingestPromise = chatStore.ingest('Will the daemon refuse?', { triggerOnly: false })
    await vi.waitFor(() => expect(daemonState.sockets.length).toBeGreaterThan(0))
    const socket: any = daemonState.sockets[daemonState.sockets.length - 1]
    socket.open()
    await waitForSend(socket)
    const sendFrame = socket.rpc('chat.send')
    socket.receive({ type: 'rpc', reply: true, action: 'chat.send', ok: false, id: sendFrame.id, error: { message: 'chat.send: `system` is daemon-owned' } })

    await ingestPromise

    expect(llmStore.stream).toHaveBeenCalled()
    const messages = chatSession.getSessionMessages(sessionId)
    const userMessages = messages.filter(m => m.role === 'user')
    expect(userMessages).toHaveLength(1)
    expect(messages.find(m => m.role === 'assistant')?.content).toContain('Recovered locally')
    // T3-2a: pre-ack RPC refusal re-ingests the gated stickers envelope
    // exactly once into the local fallback turn.
    expect(rpcFallbackStreamMessages.some(m => String(m.content ?? '').includes('Kawaii Sticker System'))).toBe(true)
  })

  it('triggerOnly turn routes daemon-side with empty content and inserts no user row (regenerate)', async () => {
    daemonState.enabled = true
    const chatStore = useChatOrchestratorStore(pinia)
    const chatSession = useChatSessionStore(pinia)
    const llmStore = useLLM(pinia)
    llmStore.stream = vi.fn(async () => {
      throw new Error('local stream must not run on a triggerOnly daemon turn')
    })

    const sessionId = 'test-session-triggeronly'
    chatSession.activeSessionId = sessionId
    chatSession.setSessionMessages(sessionId, [
      { role: 'system', content: 'persona', id: 's1', createdAt: 0 } as any,
      { role: 'user', content: 'Original question to regenerate', id: 'u1', createdAt: 1 } as any,
      { role: 'assistant', content: '', id: 'a1', createdAt: 2 } as any,
    ])

    const ingestPromise = chatStore.ingest('', { triggerOnly: true })
    await vi.waitFor(() => expect(daemonState.sockets.length).toBeGreaterThan(0))
    const socket: any = daemonState.sockets[daemonState.sockets.length - 1]
    socket.open()
    await waitForSend(socket)

    const payload = socket.rpc('chat.send').payload as Record<string, any>
    expect(payload.triggerOnly).toBe(true)
    expect(payload.content).toBe('')
    expect(payload.sessionId).toBe(sessionId)

    ackSend(socket, sessionId)
    emitDelta(socket, sessionId, 'msg-daemon-1', 'Regenerated reply, long enough to stream through the parser.')
    emitDelta(socket, sessionId, 'msg-daemon-1', '', { final: true, reason: 'complete', index: 1, seq: 2 })
    await ingestPromise

    expect(chatStore.sending).toBe(false)
    const messages = chatSession.getSessionMessages(sessionId)
    expect(messages.filter(m => m.role === 'user')).toHaveLength(1)
    expect(messages.filter(m => m.role === 'assistant').some(m => String(m.content).includes('Regenerated reply'))).toBe(true)
  })

  it('first-greeting sentinel routes daemon-side as triggerOnly with empty content', async () => {
    daemonState.enabled = true
    const chatStore = useChatOrchestratorStore(pinia)
    const chatSession = useChatSessionStore(pinia)
    useLLM(pinia).stream = vi.fn(async () => {
      throw new Error('local stream must not run on the first-greeting daemon turn')
    })

    const sessionId = 'test-session-first-greeting'
    chatSession.activeSessionId = sessionId
    chatSession.setSessionMessages(sessionId, [])

    const ingestPromise = chatStore.ingest('INVOKE_CHARACTER_FIRST', { triggerOnly: true })
    await vi.waitFor(() => expect(daemonState.sockets.length).toBeGreaterThan(0))
    const socket: any = daemonState.sockets[daemonState.sockets.length - 1]
    socket.open()
    await waitForSend(socket)

    const payload = socket.rpc('chat.send').payload as Record<string, any>
    expect(payload.triggerOnly).toBe(true)
    expect(payload.content).toBe('')

    ackSend(socket, sessionId)
    emitDelta(socket, sessionId, 'msg-daemon-1', 'First greeting reply, long enough to stream through the parser.')
    emitDelta(socket, sessionId, 'msg-daemon-1', '', { final: true, reason: 'complete', index: 1, seq: 2 })
    await ingestPromise

    expect(chatStore.sending).toBe(false)
    const messages = chatSession.getSessionMessages(sessionId)
    expect(messages.filter(m => m.role === 'user')).toHaveLength(0)
    expect(messages.filter(m => m.role === 'assistant').some(m => String(m.content).includes('First greeting reply'))).toBe(true)
  })
})
