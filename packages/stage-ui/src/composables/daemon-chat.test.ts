import { describe, expect, it, vi } from 'vitest'

import type { DaemonChatSocketLike, DaemonChatTransport } from './daemon-chat'

import { cancelDaemonChatTurn, isMcpOnlyTools, sendDaemonChatTurn } from './daemon-chat'

/** Injected transport fake (the `daemon-sessions.test.ts` pattern). */
function cancelTransport(): { daemonRequest: DaemonChatTransport, calls: Array<[string, Record<string, unknown>]> } {
  const calls: Array<[string, Record<string, unknown>]> = []
  return {
    calls,
    daemonRequest: async <T>(action: string, payload: Record<string, unknown> = {}): Promise<T> => {
      calls.push([action, payload])
      return { cancelled: true } as T
    },
  }
}

/**
 * The daemon chat seam (`chat.send`/`chat.cancel` + `token.delta`).
 *
 * A fake socket stands in for the gateway — the only boundary mocked —
 * so the auth/subscribe/send ordering, the pre-ack delta buffer, and the
 * terminal-delta settle all run for real. `chat.cancel` rides an injected
 * transport (the `daemon-sessions.test.ts` pattern).
 */

interface SentFrame {
  type?: string
  authToken?: string
  action?: string
  payload?: Record<string, unknown>
  id?: string
}

class FakeSocket implements DaemonChatSocketLike {
  sent: SentFrame[] = []
  closed = false
  onopen: (() => void) | null = null
  onerror: (() => void) | null = null
  onclose: (() => void) | null = null
  onmessage: ((event: { data: unknown }) => void) | null = null

  send(raw: string) {
    this.sent.push(JSON.parse(raw) as SentFrame)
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

  get rpcFrames(): SentFrame[] {
    return this.sent.filter(frame => frame.type === 'rpc')
  }
}

let socket: FakeSocket

function harness() {
  socket = new FakeSocket()
  return {
    socketFactory: () => socket,
    hasDaemon: () => true,
    authToken: 'test-token',
  }
}

function ackFrame(overrides: Record<string, unknown> = {}) {
  const sendFrame = socket.rpcFrames.find(frame => frame.action === 'chat.send')
  return {
    type: 'rpc',
    reply: true,
    action: 'chat.send',
    ok: true,
    id: sendFrame?.id,
    data: { sessionId: 'sess-1', messageId: 'msg-1', accepted: true, ...overrides },
  }
}

function deltaFrame(overrides: Record<string, unknown> = {}) {
  return {
    type: 'event',
    topic: 'token.delta',
    data: {
      session_id: 'sess-1',
      message_id: 'msg-1',
      delta: 'hello',
      index: 0,
      final: false,
      seq: 1,
      ts_ms: 100,
      ...overrides,
    },
  }
}


describe('sendDaemonChatTurn', () => {
  it('subscribes before sending, buffers pre-ack deltas, and resolves done on the terminal delta', async () => {
    const { socketFactory, hasDaemon, authToken } = harness()
    const seen: string[] = []

    const turnPromise = sendDaemonChatTurn({
      sessionId: 'sess-1',
      content: 'hi there',
      persona: { systemPrompt: 'You are Airi', greetings: ['hey'] },
    }, {
      socketFactory,
      hasDaemon,
      authToken,
      onDelta: (delta) => {
        seen.push(delta.delta)
      },
    })

    socket.open()
    expect(socket.sent[0]).toEqual({ type: 'auth', authToken: 'test-token' })
    expect(socket.rpcFrames.map(frame => frame.action)).toEqual(['event.subscribe', 'chat.send'])
    expect(socket.rpcFrames[0].payload).toEqual({ topics: ['token.delta'] })
    expect(socket.rpcFrames[1].payload).toEqual({
      sessionId: 'sess-1',
      content: 'hi there',
      persona: { systemPrompt: 'You are Airi', greetings: ['hey'] },
    })

    // A delta for another turn arriving before the ack is dropped; ours is buffered.
    socket.receive(deltaFrame({ message_id: 'other', delta: 'noise' }))
    socket.receive(deltaFrame())
    socket.receive(ackFrame())

    const turn = await turnPromise
    expect(turn.sessionId).toBe('sess-1')
    expect(turn.messageId).toBe('msg-1')
    // Deliveries are chained; flush the microtask queue.
    await vi.waitFor(() => expect(seen).toEqual(['hello']))

    socket.receive(deltaFrame({ delta: ' world', index: 1, seq: 2 }))
    socket.receive(deltaFrame({ delta: '', index: 2, final: true, reason: 'complete', seq: 3 }))
    await expect(turn.done).resolves.toMatchObject({ final: true, reason: 'complete' })
    expect(socket.closed).toBe(true)
  })

  it('matches by session when the ack carries no message id, and forwards attachments/tools', async () => {
    const { socketFactory, hasDaemon, authToken } = harness()
    const seen: string[] = []

    const turnPromise = sendDaemonChatTurn({
      content: 'with image',
      genUi: true,
      toolsEnabled: true,
      attachments: [{ mimeType: 'image/png', data: 'AAAA', fileName: 'a.png' }],
      sceneHint: 'Current Scene: Cyber Cafe (Vibe: Neon lights)',
    }, {
      socketFactory,
      hasDaemon,
      authToken,
      onDelta: (delta) => {
        seen.push(delta.delta)
      },
    })

    socket.open()
    const sendPayload = socket.rpcFrames.find(frame => frame.action === 'chat.send')?.payload
    expect(sendPayload).toMatchObject({
      sessionId: '',
      genUi: true,
      toolsEnabled: true,
      attachments: [{ mimeType: 'image/png', data: 'AAAA', fileName: 'a.png' }],
      sceneHint: 'Current Scene: Cyber Cafe (Vibe: Neon lights)',
    })

    socket.receive(deltaFrame({ delta: 'first' }))
    socket.receive(ackFrame({ messageId: '' }))
    const turn = await turnPromise
    await vi.waitFor(() => expect(seen).toEqual(['first']))

    socket.receive(deltaFrame({ delta: '', final: true, reason: 'cancelled' }))
    await expect(turn.done).resolves.toMatchObject({ reason: 'cancelled' })
  })

  it('triggerOnly forwards the flag and accepts empty content; without it empty still throws', async () => {
    const { socketFactory, hasDaemon, authToken } = harness()
    const turnPromise = sendDaemonChatTurn({
      sessionId: 'sess-1',
      content: '',
      triggerOnly: true,
    }, { socketFactory, hasDaemon, authToken })
    socket.open()
    const sendPayload = socket.rpcFrames.find(frame => frame.action === 'chat.send')?.payload
    expect(sendPayload).toEqual({ sessionId: 'sess-1', content: '', triggerOnly: true })
    socket.receive(ackFrame())
    const turn = await turnPromise
    socket.receive(deltaFrame({ delta: '', final: true, reason: 'complete', index: 1, seq: 2 }))
    await expect(turn.done).resolves.toMatchObject({ final: true, reason: 'complete' })

    const failingFactory = vi.fn(() => new FakeSocket())
    await expect(sendDaemonChatTurn({ content: '  ' }, { socketFactory: failingFactory, hasDaemon: () => true, authToken: 't' }))
      .rejects.toThrow(/empty content/)
    expect(failingFactory).not.toHaveBeenCalled()
  })

  it('no-daemon and unsigned: throws before any socket or RPC', async () => {
    const socketFactory = vi.fn(() => new FakeSocket())
    await expect(sendDaemonChatTurn({ content: 'hi' }, { socketFactory, hasDaemon: () => false, authToken: 't' }))
      .rejects.toThrow('daemon unavailable')
    await expect(sendDaemonChatTurn({ content: 'hi' }, { socketFactory, hasDaemon: () => true, authToken: '' }))
      .rejects.toThrow('daemon unavailable: not connected')
    await expect(sendDaemonChatTurn({ content: '  ' }, { socketFactory, hasDaemon: () => true, authToken: 't' }))
      .rejects.toThrow(/empty content/)
    expect(socketFactory).not.toHaveBeenCalled()
  })

  it('abort before the ack rejects without sending chat.send', async () => {
    const { socketFactory, hasDaemon, authToken } = harness()
    const controller = new AbortController()

    const turnPromise = sendDaemonChatTurn({ content: 'hi' }, { socketFactory, hasDaemon, authToken, signal: controller.signal })
    socket.open()
    expect(socket.rpcFrames.map(frame => frame.action)).toEqual(['event.subscribe', 'chat.send'])

    controller.abort()
    await expect(turnPromise).rejects.toMatchObject({ name: 'AbortError' })
    expect(socket.closed).toBe(true)
  })

  it('rpc failure rejects the send; a mid-turn transport failure rejects done', async () => {
    const failing = harness()
    const failedPromise = sendDaemonChatTurn({ content: 'hi' }, { socketFactory: failing.socketFactory, hasDaemon: () => true, authToken: 't' })
    socket.open()
    const sendFrame = socket.rpcFrames.find(frame => frame.action === 'chat.send')
    socket.receive({ type: 'rpc', reply: true, action: 'chat.send', ok: false, id: sendFrame?.id, error: { message: 'chat.send: `system` is daemon-owned' } })
    await expect(failedPromise).rejects.toThrow(/daemon-owned/)

    const ok = harness()
    const turnPromise = sendDaemonChatTurn({ sessionId: 'sess-1', content: 'hi' }, { socketFactory: ok.socketFactory, hasDaemon: () => true, authToken: 't' })
    socket.open()
    socket.receive(ackFrame())
    const turn = await turnPromise
    socket.onerror?.()
    await expect(turn.done).rejects.toThrow('daemon unreachable')
  })

  it('idle timeout rejects done when the stream stalls', async () => {
    const { socketFactory, hasDaemon, authToken } = harness()
    const turnPromise = sendDaemonChatTurn({ sessionId: 'sess-1', content: 'hi' }, { socketFactory, hasDaemon, authToken, timeoutMs: 30 })
    socket.open()
    socket.receive(ackFrame())
    const turn = await turnPromise
    await expect(turn.done).rejects.toThrow(/timed out/)
  })

  it('turn.cancel issues chat.cancel for the ack session and never throws', async () => {
    const { socketFactory, hasDaemon, authToken } = harness()
    const { daemonRequest, calls } = cancelTransport()

    const turnPromise = sendDaemonChatTurn({ sessionId: 'sess-1', content: 'hi' }, { socketFactory, hasDaemon, authToken, daemonRequest })
    socket.open()
    socket.receive(ackFrame())
    const turn = await turnPromise

    await expect(turn.cancel()).resolves.toBe(true)
    expect(calls).toEqual([['chat.cancel', { sessionId: 'sess-1' }]])
    const failingHarness = harness()
    const failing = sendDaemonChatTurn({ sessionId: 'sess-1', content: 'hi' }, { socketFactory: failingHarness.socketFactory, hasDaemon: failingHarness.hasDaemon, authToken: failingHarness.authToken, daemonRequest: async () => { throw new Error('down') } })
    socket.open()
    socket.receive(ackFrame())
    const failingTurn = await failing
    await expect(failingTurn.cancel()).resolves.toBe(false)
  })
})

describe('isMcpOnlyTools', () => {
  it('accepts the MCP meta-tools and qualified server::tool names', async () => {
    await expect(isMcpOnlyTools([{ name: 'mcp_list_tools' }, { name: 'mcp_call_tool' }])).resolves.toBe(true)
    await expect(isMcpOnlyTools([{ name: 'filesystem::read_text_file' }])).resolves.toBe(true)
    await expect(isMcpOnlyTools([{ function: { name: 'mcp_call_tool' } }])).resolves.toBe(true)
    await expect(isMcpOnlyTools(async () => [{ name: 'mcp_list_tools' }])).resolves.toBe(true)
  })

  it('rejects builtin renderer tools, mixed sets, unnamed tools, and empty sets', async () => {
    await expect(isMcpOnlyTools([{ name: 'text_journal' }])).resolves.toBe(false)
    await expect(isMcpOnlyTools([{ name: 'image_journal' }])).resolves.toBe(false)
    await expect(isMcpOnlyTools([{ name: 'generate_motion' }])).resolves.toBe(false)
    await expect(isMcpOnlyTools([{ name: 'spawn_sticker' }])).resolves.toBe(false)
    await expect(isMcpOnlyTools([{ name: 'stage_widgets' }])).resolves.toBe(false)
    await expect(isMcpOnlyTools([{ name: 'mcp_call_tool' }, { name: 'text_journal' }])).resolves.toBe(false)
    await expect(isMcpOnlyTools([{ name: '' }])).resolves.toBe(false)
    await expect(isMcpOnlyTools([])).resolves.toBe(false)
    await expect(isMcpOnlyTools(undefined)).resolves.toBe(false)
  })
})

describe('cancelDaemonChatTurn', () => {
  it('forwards sessionId and reports the cancelled flag; empty id is a local no-op', async () => {
    const { daemonRequest, calls } = cancelTransport()
    await expect(cancelDaemonChatTurn('sess-9', { daemonRequest: daemonRequest as never, hasDaemon: () => true })).resolves.toBe(true)
    expect(calls).toEqual([['chat.cancel', { sessionId: 'sess-9' }]])
    await expect(cancelDaemonChatTurn('', { daemonRequest: daemonRequest as never, hasDaemon: () => true })).resolves.toBe(false)
    expect(calls).toHaveLength(1)
  })

  it('no-daemon: throws without any RPC', async () => {
    const daemonRequest = vi.fn()
    await expect(cancelDaemonChatTurn('sess-9', { daemonRequest, hasDaemon: () => false })).rejects.toThrow('daemon unavailable')
    expect(daemonRequest).not.toHaveBeenCalled()
  })
})
