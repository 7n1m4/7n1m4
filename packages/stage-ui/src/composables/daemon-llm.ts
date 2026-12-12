import { daemonRequest, hasDaemon } from './daemon-rpc'

/**
 * Daemon one-shot completion seam (`llm.complete`).
 *
 * The daemon resolves provider/model from its stored rows (hints only;
 * client credentials are rejected outright) and runs a bounded completion
 * with no session/persona/grounding/tools/persistence. Callers fall through
 * to the local `llmStore.generate`/`generateObject` path on any miss
 * (absent daemon, transport error, gated off) so behavior is preserved
 * wherever the daemon leg is unavailable.
 */

export interface DaemonLlmMessage {
  role: 'system' | 'user' | 'assistant'
  content: string
}

export interface DaemonLlmCompleteResult {
  text: string
  json?: unknown
  finishReason?: string
  providerId: string
  model: string
}

export interface CompleteViaDaemonOptions {
  messages: DaemonLlmMessage[]
  providerId?: string
  model?: string
  schema?: Record<string, unknown>
  responseFormat?: 'text' | 'json'
  temperature?: number
  maxTokens?: number
  timeoutMs?: number
  signal?: AbortSignal
  daemonRequest?: <T>(action: string, payload?: Record<string, unknown>, options?: { timeoutMs?: number, signal?: AbortSignal }) => Promise<T>
  /** Whether a daemon backs this stage. Defaults to `hasDaemon()`. */
  hasDaemon?: () => boolean
}

function abortError(): DOMException {
  return new DOMException('Aborted', 'AbortError')
}

function asRecord(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' ? value as Record<string, unknown> : {}
}

function asString(value: unknown): string | undefined {
  return typeof value === 'string' && value ? value : undefined
}

/**
 * Run one bounded `llm.complete` through the daemon. Throws on every miss
 * (no daemon, transport failure, gated off, malformed reply) so the caller
 * falls back to its local path; an abort always surfaces as `AbortError`.
 */
export async function completeViaDaemon(options: CompleteViaDaemonOptions): Promise<DaemonLlmCompleteResult> {
  const request = options.daemonRequest ?? daemonRequest
  const daemonAvailable = options.hasDaemon ?? hasDaemon
  const signal = options.signal

  if (signal?.aborted)
    throw abortError()
  if (!daemonAvailable())
    throw new Error('daemon unavailable')

  const payload: Record<string, unknown> = {
    messages: options.messages.map(m => ({ role: m.role, content: m.content })),
  }
  if (options.providerId?.trim())
    payload.providerId = options.providerId.trim()
  if (options.model?.trim())
    payload.model = options.model.trim()
  if (options.schema)
    payload.schema = options.schema
  if (options.responseFormat)
    payload.responseFormat = options.responseFormat
  if (options.temperature !== undefined)
    payload.temperature = options.temperature
  if (options.maxTokens !== undefined)
    payload.maxTokens = options.maxTokens
  if (options.timeoutMs !== undefined)
    payload.timeoutMs = options.timeoutMs

  const timeoutMs = options.timeoutMs !== undefined
    ? Math.min(Math.max(options.timeoutMs, 1000), 120_000)
    : undefined

  const reply = await request<Record<string, unknown>>(
    'llm.complete',
    payload,
    { ...(timeoutMs !== undefined ? { timeoutMs: timeoutMs + 5_000 } : {}), signal },
  )
  if (signal?.aborted)
    throw abortError()

  const record = asRecord(reply)
  const text = asString(record.text)
  if (text === undefined)
    throw new Error('daemon llm.complete returned empty reply')

  const result: DaemonLlmCompleteResult = {
    text,
    providerId: asString(record.providerId) ?? options.providerId ?? '',
    model: asString(record.model) ?? options.model ?? '',
  }
  if ('json' in record)
    result.json = record.json
  const finishReason = asString(record.finishReason)
  if (finishReason)
    result.finishReason = finishReason
  return result
}
