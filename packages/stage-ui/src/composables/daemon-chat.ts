import type { AiriPersonaPrompt } from '../stores/modules/airi-card'

import { daemonRequest, hasDaemon, resolveDaemonWebSocketUrl } from './daemon-rpc'

export { hasDaemon }

/**
 * Daemon chat turn seam (`chat.send` / `chat.cancel` + `token.delta`).
 *
 * `chat.send` acks immediately and streams the turn as `token.delta`
 * *events*, which the short-lived request/reply transport in
 * `daemon-rpc.ts` cannot receive — so a turn here owns one authenticated
 * socket for its lifetime: auth, `event.subscribe` for `token.delta`,
 * then `chat.send`, all on that socket. Closing the socket does NOT stop
 * the daemon turn (it runs on a bounded daemon task); only `chat.cancel`
 * flags it. The turn therefore resolves its `done` promise from the
 * terminal delta (`final: true`, reason `complete`/`cancelled`/`error`),
 * and callers that stop a turn must call `cancel()`, not just close.
 *
 * Gating mirrors `daemon-sessions.ts`: an absent daemon, an aborted
 * signal, or a missing auth token throws BEFORE any socket opens, so the
 * caller can fall back to the local send path without having started a
 * daemon turn. Deltas that arrive before the ack are buffered and only
 * the ack session/message's deltas are delivered (the daemon bus is
 * shared by every in-flight turn).
 */

export interface DaemonChatAttachment {
  mimeType: string
  data: string
  fileName?: string
  url?: string
}

/** One normalized `token.delta` event payload. */
export interface DaemonTokenDelta {
  sessionId: string
  messageId: string
  delta: string
  index: number
  final: boolean
  seq: number
  tsMs: number
  /** Terminal reason on the final delta: `complete`, `cancelled`, or `error`. */
  reason?: string
}

/** A started daemon turn: ack identity plus stream/cancel handles. */
export interface DaemonChatTurn {
  sessionId: string
  messageId: string
  /** Resolves with the terminal delta; rejects on transport/idle/abort failure. */
  done: Promise<DaemonTokenDelta>
  /** Best-effort `chat.cancel` for this turn's session. Never throws. */
  cancel: () => Promise<boolean>
  /** Close the turn socket; rejects `done` if the turn has not terminated. */
  close: () => void
}

/** Minimal socket surface the turn needs; the platform `WebSocket` fits. */
export interface DaemonChatSocketLike {
  send: (data: string) => void
  close: () => void
  onopen: ((event?: unknown) => void) | null
  onerror: ((event?: unknown) => void) | null
  onclose: ((event?: unknown) => void) | null
  onmessage: ((event: { data: unknown }) => void) | null
}

/** Injectable transport for tests; defaults to the real `daemonRequest`. */
export type DaemonChatTransport = <T>(action: string, payload?: Record<string, unknown>, options?: { timeoutMs?: number, signal?: AbortSignal }) => Promise<T>

export interface DaemonChatOptions {
  signal?: AbortSignal
  /** Idle timeout: reset by every delivered delta. Defaults to 5 minutes. */
  timeoutMs?: number
  /** Called in order for each of this turn's deltas, terminal included. */
  onDelta?: (delta: DaemonTokenDelta) => void | Promise<void>
  /** Injectable transport for `cancel()`; defaults to the real `daemonRequest`. */
  daemonRequest?: DaemonChatTransport
  /** Whether a daemon backs this stage. Defaults to `hasDaemon()`. */
  hasDaemon?: () => boolean
  /** Auth token override for tests; defaults to the connection-settings token. */
  authToken?: string
  /** Socket factory override for tests; defaults to the platform `WebSocket`. */
  socketFactory?: (url: string) => DaemonChatSocketLike
}

export interface DaemonChatCancelOptions {
  signal?: AbortSignal
  timeoutMs?: number
  /** Injectable transport for tests; defaults to the real `daemonRequest`. */
  daemonRequest?: DaemonChatTransport
  /** Whether a daemon backs this stage. Defaults to `hasDaemon()`. */
  hasDaemon?: () => boolean
}

const DEFAULT_TURN_IDLE_TIMEOUT_MS = 300_000
/**
 * Whether every resolved tool name is an MCP-server tool: the renderer's
 * MCP meta-tools (`mcp_list_tools` / `mcp_call_tool`, the only MCP surface
 * the stage advertises locally) or a qualified `server::tool` name (the
 * daemon's advertised form). Builtin renderer tools (`text_journal`,
 * `image_journal`, `generate_motion`, `spawn_sticker`, `stage_widgets`,
 * `update_dating_sim_variables`, ACP agents, ...) execute renderer-side
 * only, so any of them (or an unnamed tool) vetoes daemon routing.
 * `effectiveTools` may be an array or a resolver function returning one;
 * the function form is resolved here. Empty/undefined is not MCP-only.
 */
export async function isMcpOnlyTools(
  tools: Array<{ name?: string, function?: { name?: string } }> | (() => Promise<Array<{ name?: string, function?: { name?: string } }> | undefined>) | undefined,
): Promise<boolean> {
  const resolved = typeof tools === 'function' ? await tools() : tools
  if (!resolved?.length)
    return false
  return resolved.every((t) => {
    const name = t.function?.name || t.name || ''
    if (!name)
      return false
    if (name === 'mcp_list_tools' || name === 'mcp_call_tool')
      return true
    const separator = name.indexOf('::')
    return separator > 0 && separator < name.length - 2
  })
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

function assertAvailable(signal: AbortSignal | undefined, available: () => boolean): void {
  if (signal?.aborted)
    throw abortError()
  if (!available())
    throw new Error('daemon unavailable')
}

function rpcErrorMessage(frame: Record<string, unknown>): string {
  return asString(asRecord(frame.error).message, '') || 'daemon rpc failed'
}

/** Normalize one `token.delta` payload, tolerating camelCase twins. */
function normalizeTokenDelta(value: unknown): DaemonTokenDelta | null {
  const row = asRecord(value)
  const sessionId = asString(row.session_id ?? row.sessionId, '')
  const messageId = asString(row.message_id ?? row.messageId, '')
  if (!sessionId && !messageId)
    return null
  const reason = asString(row.reason, '')
  return {
    sessionId,
    messageId,
    delta: asString(row.delta, ''),
    index: asNumber(row.index, 0),
    final: row.final === true,
    seq: asNumber(row.seq, 0),
    tsMs: asNumber(row.ts_ms ?? row.tsMs, 0),
    ...(reason ? { reason } : {}),
  }
}

/**
 * Cancel an in-flight daemon turn (`chat.cancel`, gated write verb).
 *
 * Returns the daemon's `cancelled` flag. An empty session id is a local
 * no-op (`false`, no RPC): nothing was ever started under it. Throws on
 * transport/gate failure — `DaemonChatTurn.cancel` is the never-throws
 * wrapper for stop paths.
 */
export async function cancelDaemonChatTurn(sessionId: string, options: DaemonChatCancelOptions = {}): Promise<boolean> {
  if (!sessionId)
    return false
  const request = options.daemonRequest ?? daemonRequest
  const available = options.hasDaemon ?? hasDaemon
  assertAvailable(options.signal, available)

  const reply = await request<{ cancelled?: unknown }>('chat.cancel', { sessionId }, { timeoutMs: options.timeoutMs, signal: options.signal })
  if (options.signal?.aborted)
    throw abortError()
  return asRecord(reply).cancelled === true
}

/**
 * Start one daemon chat turn (`chat.send`) and resolve with its handles
 * once the ack arrives; deltas then stream to `options.onDelta` and the
 * terminal delta resolves `turn.done`.
 *
 * The payload never carries daemon-owned prompt keys: `system`/`a2ui`
 * are rejected by the gateway, so the persona crosses only as declared
 * `PersonaPrompt` sections. Throws BEFORE the ack when the daemon is
 * absent, unauthenticated, unreachable, aborted, or the RPC fails — the
 * caller may then fall back to a local send, because no turn was accepted.
 * Failures after the ack reject `done` instead; retrying locally then
 * would double-send the user turn.
 */
export async function sendDaemonChatTurn(input: {
  sessionId?: string
  content: string
  /** Re-trigger generation over existing history; daemon skips the user-row insert and accepts empty content. */
  triggerOnly?: boolean
  persona?: AiriPersonaPrompt
  genUi?: boolean
  toolsEnabled?: boolean
  attachments?: DaemonChatAttachment[]
  sceneHint?: string
}, options: DaemonChatOptions = {}): Promise<DaemonChatTurn> {
  const available = options.hasDaemon ?? hasDaemon
  const signal = options.signal
  assertAvailable(signal, available)
  if (!input.content?.trim() && !input.triggerOnly)
    throw new Error('chat.send: empty content')
  // Same token `daemonRequest` reads; checked before any socket opens so
  // an unsigned stage falls back without touching the network.
  const authToken = options.authToken ?? localStorage.getItem('settings/connection/auth-token')
  if (!authToken)
    throw new Error('daemon unavailable: not connected')

  const payload: Record<string, unknown> = {
    sessionId: input.sessionId ?? '',
    content: input.content,
  }
  if (input.genUi)
    payload.genUi = true
  if (input.triggerOnly)
    payload.triggerOnly = true
  if (input.persona && Object.keys(input.persona).length > 0)
    payload.persona = input.persona
  if (input.attachments && input.attachments.length > 0) {
    payload.attachments = input.attachments.map(attachment => ({
      mimeType: attachment.mimeType,
      data: attachment.data,
      ...(attachment.fileName ? { fileName: attachment.fileName } : {}),
      ...(attachment.url ? { url: attachment.url } : {}),
    }))
  }
  if (input.toolsEnabled)
    payload.toolsEnabled = true
  if (input.sceneHint)
    payload.sceneHint = input.sceneHint

  const timeoutMs = options.timeoutMs ?? DEFAULT_TURN_IDLE_TIMEOUT_MS
  const socketFactory = options.socketFactory ?? ((url: string) => new WebSocket(url) as unknown as DaemonChatSocketLike)
  const socket = socketFactory(resolveDaemonWebSocketUrl())

  const ack = Promise.withResolvers<DaemonChatTurn>()
  const done = Promise.withResolvers<DaemonTokenDelta>()
  // A pre-ack failure rejects `done` before any caller holds the handle;
  // sink it so an abandoned turn never surfaces as an unhandled rejection.
  done.promise.catch(() => {})

  const subscribeId = `event.subscribe-${Date.now()}-${Math.random().toString(36).slice(2)}`
  const sendId = `chat.send-${Date.now()}-${Math.random().toString(36).slice(2)}`

  let ackSettled = false
  let doneSettled = false
  let cleanedUp = false
  let ackSessionId = ''
  let ackMessageId = ''
  const bufferedDeltas: DaemonTokenDelta[] = []
  let deliveryChain: Promise<void> = Promise.resolve()
  let idleTimer: ReturnType<typeof setTimeout> | undefined

  function stopTimer() {
    if (idleTimer) {
      clearTimeout(idleTimer)
      idleTimer = undefined
    }
  }

  function cleanup() {
    if (cleanedUp)
      return
    cleanedUp = true
    stopTimer()
    signal?.removeEventListener('abort', onAbort)
    socket.onopen = null
    socket.onerror = null
    socket.onclose = null
    socket.onmessage = null
    try {
      socket.close()
    }
    catch {}
  }

  function fail(error: Error) {
    if (!ackSettled) {
      ackSettled = true
      ack.reject(error)
    }
    if (!doneSettled) {
      doneSettled = true
      done.reject(error)
    }
    cleanup()
  }

  function onAbort() {
    fail(abortError())
  }

  function armTimer() {
    stopTimer()
    idleTimer = setTimeout(() => fail(new Error('daemon chat turn timed out')), timeoutMs)
  }

  function matchesTurn(delta: DaemonTokenDelta): boolean {
    return ackMessageId
      ? delta.messageId === ackMessageId
      : delta.sessionId === ackSessionId
  }

  async function deliver(delta: DaemonTokenDelta) {
    if (doneSettled)
      return
    armTimer()
    try {
      await options.onDelta?.(delta)
    }
    catch (error) {
      fail(error instanceof Error ? error : new Error(String(error)))
      return
    }
    if (delta.final && !doneSettled) {
      doneSettled = true
      done.resolve(delta)
      cleanup()
    }
  }

  function enqueueDelta(delta: DaemonTokenDelta) {
    // Serialize delivery: consumers (the chat parser pipeline) assume
    // deltas arrive strictly in publication order.
    deliveryChain = deliveryChain.then(() => deliver(delta)).catch(() => {})
  }

  const turn: DaemonChatTurn = {
    get sessionId() {
      return ackSessionId
    },
    get messageId() {
      return ackMessageId
    },
    done: done.promise,
    cancel: async () => {
      const sessionId = ackSessionId || input.sessionId || ''
      if (!sessionId || !available())
        return false
      try {
        // No signal: stop paths abort their controller around this call,
        // and an aborted signal must not swallow the daemon cancel.
        return await cancelDaemonChatTurn(sessionId, {
          daemonRequest: options.daemonRequest,
          hasDaemon: options.hasDaemon,
          timeoutMs: 5_000,
        })
      }
      catch {
        return false
      }
    },
    close: () => fail(new Error('daemon chat turn closed')),
  }

  signal?.addEventListener('abort', onAbort, { once: true })
  armTimer()

  socket.onopen = () => {
    socket.send(JSON.stringify({ type: 'auth', authToken }))
    // Subscribe before sending: frames on one socket are processed in
    // order, so the subscription is registered before the turn starts.
    socket.send(JSON.stringify({ type: 'rpc', action: 'event.subscribe', payload: { topics: ['token.delta'] }, id: subscribeId }))
    socket.send(JSON.stringify({ type: 'rpc', action: 'chat.send', payload, id: sendId }))
  }
  socket.onerror = () => fail(new Error('daemon unreachable'))
  socket.onclose = () => fail(new Error('daemon chat stream closed before the turn completed'))
  socket.onmessage = (event) => {
    let frame: Record<string, unknown> | null = null
    try {
      frame = JSON.parse(String(event.data)) as Record<string, unknown>
    }
    catch {
      return
    }
    if (!frame || typeof frame !== 'object')
      return


    if (frame.type === 'error') {
      const frameId = asString(frame.id, '')
      if (!frameId || frameId === sendId)
        fail(new Error(rpcErrorMessage(frame)))
      return
    }

    if (frame.type === 'rpc' && frame.id === sendId) {
      if (frame.ok !== true) {
        fail(new Error(rpcErrorMessage(frame)))
        return
      }
      const data = asRecord(frame.data)
      ackSessionId = asString(data.sessionId ?? data.session_id, input.sessionId ?? '')
      ackMessageId = asString(data.messageId ?? data.message_id, '')
      if (!ackSessionId && !ackMessageId) {
        fail(new Error('daemon chat.send returned no session id'))
        return
      }
      ackSettled = true
      ack.resolve(turn)
      for (const delta of bufferedDeltas.splice(0)) {
        if (matchesTurn(delta))
          enqueueDelta(delta)
      }
      return
    }

    if (frame.type === 'event' && frame.topic === 'token.delta') {
      const delta = normalizeTokenDelta(frame.data)
      if (!delta)
        return
      if (!ackSettled) {
        bufferedDeltas.push(delta)
        return
      }
      if (matchesTurn(delta))
        enqueueDelta(delta)
    }
  }

  return await ack.promise
}
