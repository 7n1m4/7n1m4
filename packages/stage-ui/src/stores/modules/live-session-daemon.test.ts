import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import { useLiveSessionStore } from './live-session'

/**
 * T-final T3-6 leg-2: TS live-session daemon relay client.
 *
 * A fake WebSocket stands in for both sockets (daemon gateway and the
 * direct Gemini endpoint) — the only boundary mocked — so the store's
 * real auth/subscribe/connect ordering, frame routing, and the
 * no-daemon fallback run for real. `hasDaemon` is driven per test.
 */

const daemonState = vi.hoisted(() => ({
  enabled: false,
  apiKey: 'test-google-key',
}))

vi.mock('vue-sonner', () => ({
  toast: { info: vi.fn(), success: vi.fn(), error: vi.fn() },
}))

vi.mock('../../composables/daemon-rpc', () => ({
  hasDaemon: () => daemonState.enabled,
  resolveDaemonWebSocketUrl: () => 'ws://localhost:6121/ws',
}))

vi.mock('../providers', () => ({
  useProvidersStore: () => ({
    getProviderConfig: vi.fn(() => ({ apiKey: daemonState.apiKey })),
  }),
}))

vi.mock('../chat/session-store', () => ({
  useChatSessionStore: () => ({
    messages: ref([]),
    inscribeTurn: vi.fn(),
  }),
}))

vi.mock('../chat', () => ({
  useChatOrchestratorStore: () => ({
    sending: false,
    emitTokenLiteralHooks: vi.fn(async () => {}),
    emitTokenSpecialHooks: vi.fn(async () => {}),
    emitBeforeMessageComposedHooks: vi.fn(async () => {}),
    emitStreamEndHooks: vi.fn(async () => {}),
    emitAssistantResponseEndHooks: vi.fn(async () => {}),
  }),
}))

vi.mock('../proactivity', () => ({
  useProactivityStore: () => ({
    resolveRegisteredTools: vi.fn(async () => []),
  }),
}))

vi.mock('./airi-card', () => ({
  useAiriCardStore: () => ({
    systemPrompt: 'You are a test companion.',
  }),
}))

vi.mock('./vision', () => ({
  useVisionStore: () => ({
    status: 'idle',
    isWitnessEnabled: false,
  }),
}))

vi.mock('../audio', () => ({
  useAudioContext: () => ({
    audioContext: {
      state: 'running',
      currentTime: 0,
      destination: {},
      resume: vi.fn(async () => {}),
      createBuffer: vi.fn(() => ({
        getChannelData: () => new Float32Array(0),
        duration: 0,
      })),
      createBufferSource: vi.fn(() => ({
        connect: vi.fn(),
        start: vi.fn(),
        stop: vi.fn(),
        disconnect: vi.fn(),
      })),
    },
  }),
}))

interface SentFrame {
  type?: string
  authToken?: string
  action?: string
  payload?: Record<string, unknown>
  id?: string
}

class FakeWebSocket {
  static instances: FakeWebSocket[] = []
  static OPEN = 1

  sent: SentFrame[] = []
  rawSent: string[] = []
  closed = false
  onopen: (() => void) | null = null
  onerror: ((event?: unknown) => void) | null = null
  onclose: ((event?: unknown) => void) | null = null
  onmessage: ((event: { data: unknown }) => void) | null = null

  constructor(public url: string) {
    FakeWebSocket.instances.push(this)
  }

  get readyState(): number {
    return this.closed ? 3 : FakeWebSocket.OPEN
  }

  send(raw: string) {
    this.rawSent.push(raw)
    this.sent.push(JSON.parse(raw) as SentFrame)
  }

  close() {
    this.closed = true
  }

  receive(frame: unknown) {
    this.onmessage?.({ data: JSON.stringify(frame) })
  }

  receiveText(text: string) {
    this.onmessage?.({ data: text })
  }

  open() {
    this.onopen?.()
  }

  rpc(action: string): SentFrame | undefined {
    return this.sent.find(frame => frame.type === 'rpc' && frame.action === action)
  }
}

function ackConnect(socket: FakeWebSocket) {
  const frame = socket.rpc('live_session.connect')!
  socket.receive({
    type: 'rpc',
    reply: true,
    action: 'live_session.connect',
    ok: true,
    id: frame.id,
    data: { sessionId: (frame.payload!.sessionId as string), connected: true },
  })
}

function emitLiveFrame(socket: FakeWebSocket, sessionId: string, message: unknown) {
  socket.receive({
    type: 'event',
    topic: 'live_session.frame',
    data: { sessionId, message: JSON.stringify(message), seq: 1, ts_ms: 100 },
  })
}

describe('live-session daemon relay client (T3-6 leg-2)', () => {
  beforeEach(() => {
    daemonState.enabled = false
    daemonState.apiKey = 'test-google-key'
    FakeWebSocket.instances = []
    vi.stubGlobal('WebSocket', FakeWebSocket)
    vi.spyOn(console, 'error').mockImplementation(() => {})
    vi.stubGlobal('localStorage', {
      getItem: (key: string) => (key === 'settings/connection/auth-token' ? 'test-token' : null),
      setItem: () => {},
      removeItem: () => {},
    })
    setActivePinia(createPinia())
  })

  it('daemon-eligible start subscribes then connects with the setup and no key anywhere', async () => {
    daemonState.enabled = true
    const store = useLiveSessionStore()

    store.toggle()
    expect(store.isConnecting).toBe(true)

    const socket = FakeWebSocket.instances[0]
    expect(socket.url).toBe('ws://localhost:6121/ws')
    socket.open()
    await vi.waitFor(() => expect(socket.rpc('live_session.connect')).toBeDefined())

    expect(socket.sent[0]).toEqual({ type: 'auth', authToken: 'test-token' })
    expect(socket.sent.filter(f => f.type === 'rpc').map(f => f.action)).toEqual(['event.subscribe', 'live_session.connect'])
    expect(socket.rpc('event.subscribe')!.payload).toEqual({ topics: ['live_session.frame'] })

    const connectPayload = socket.rpc('live_session.connect')!.payload!
    expect(connectPayload.sessionId).toBeTypeOf('string')
    const setup = connectPayload.setup as { setup: { model: string, generationConfig: { responseModalities: string[] } } }
    expect(setup.setup.model).toBe('models/gemini-3.1-flash-live-preview')
    expect(setup.setup.generationConfig.responseModalities).toEqual(['AUDIO'])
    expect(socket.rawSent.join('')).not.toContain('test-google-key')
    expect(socket.rawSent.join('')).not.toContain('apiKey')

    // No direct Gemini socket was opened.
    expect(FakeWebSocket.instances).toHaveLength(1)
  })

  it('routes live_session.frame payloads through the shared frame handler and filters by sessionId', async () => {
    daemonState.enabled = true
    const store = useLiveSessionStore()

    store.toggle()
    const socket = FakeWebSocket.instances[0]
    socket.open()
    await vi.waitFor(() => expect(socket.rpc('live_session.connect')).toBeDefined())
    const sessionId = socket.rpc('live_session.connect')!.payload!.sessionId as string
    ackConnect(socket)

    emitLiveFrame(socket, sessionId, { setupComplete: true })
    await vi.waitFor(() => expect(store.isActive).toBe(true))

    // A frame for another relay session is ignored.
    emitLiveFrame(socket, 'other-session', { serverContent: { outputTranscription: { text: 'leaked' } } })
    expect(store.lastTranscript).toBe('')

    emitLiveFrame(socket, sessionId, { serverContent: { outputTranscription: { text: 'hello from relay' } } })
    expect(store.lastTranscript).toBe('hello from relay')

    // The send path rides live_session.send on the same socket.
    store.sendRealtimeAudio('AAAA')
    const sendFrame = socket.rpc('live_session.send')!
    expect(sendFrame).toBeDefined()
    expect(sendFrame.payload!.sessionId).toBe(sessionId)
    expect(JSON.parse(sendFrame.payload!.message as string)).toEqual({
      realtimeInput: { audio: { mimeType: 'audio/pcm;rate=16000', data: 'AAAA' } },
    })

    store.sendText('hi there')
    expect(socket.sent.filter(f => f.action === 'live_session.send')).toHaveLength(2)

    store.stop()
    expect(socket.rpc('live_session.close')!.payload).toEqual({ sessionId })
    expect(socket.closed).toBe(true)
    expect(store.isActive).toBe(false)
  })

  it('connect failure fails soft into the error state and never throws out of toggle', async () => {
    daemonState.enabled = true
    const store = useLiveSessionStore()

    expect(() => store.toggle()).not.toThrow()
    const socket = FakeWebSocket.instances[0]
    socket.open()
    await vi.waitFor(() => expect(socket.rpc('live_session.connect')).toBeDefined())

    const frame = socket.rpc('live_session.connect')!
    socket.receive({
      type: 'rpc',
      reply: true,
      action: 'live_session.connect',
      ok: false,
      id: frame.id,
      error: { code: 'rpc_failed', message: 'live_session: actions are off' },
    })

    expect(store.isActive).toBe(false)
    expect(store.isConnecting).toBe(false)
    expect(store.error).toContain('unavailable')
    expect(socket.closed).toBe(true)
  })

  it('no-daemon path still opens the direct WSS with the client key (fallback unchanged)', async () => {
    daemonState.enabled = false
    const store = useLiveSessionStore()

    store.toggle()
    expect(FakeWebSocket.instances).toHaveLength(1)
    const socket = FakeWebSocket.instances[0]
    expect(socket.url).toContain('BidiGenerateContent?key=test-google-key')

    socket.open()
    await vi.waitFor(() => expect(socket.sent.length).toBeGreaterThan(0))
    const sent = socket.rawSent[0]
    expect(JSON.parse(sent)).toMatchObject({ setup: { model: 'models/gemini-3.1-flash-live-preview' } })

    socket.receiveText(JSON.stringify({ setupComplete: true }))
    await vi.waitFor(() => expect(store.isActive).toBe(true))

    // Outbound still rides the direct socket verbatim.
    store.sendRealtimeAudio('AAAA')
    expect(JSON.parse(socket.rawSent[socket.rawSent.length - 1])).toEqual({
      realtimeInput: { audio: { mimeType: 'audio/pcm;rate=16000', data: 'AAAA' } },
    })
  })
})
