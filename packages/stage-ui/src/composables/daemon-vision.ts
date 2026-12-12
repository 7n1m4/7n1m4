import { daemonRequest, hasDaemon } from './daemon-rpc'

/**
 * Daemon vision seam (`vision.describe`).
 *
 * The daemon resolves provider/model from its stored rows (hints only;
 * client credentials are rejected outright) and runs one bounded image
 * description with no session/persona/grounding/tools/persistence. Callers
 * fall through to the local `llmStore.generate(..., {vision:true})` path on
 * any miss (absent daemon, transport error, gated off) so behavior is
 * preserved wherever the daemon leg is unavailable.
 */

export interface DaemonVisionResult {
  caption: string
  finishReason?: string
  providerId: string
  model: string
}

export interface DescribeViaDaemonOptions {
  imageB64: string
  mimeType: string
  prompt?: string
  providerId?: string
  model?: string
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
 * Describe one image through the daemon. Throws on every miss (no daemon,
 * transport failure, gated off, malformed reply) so the caller falls back
 * to its local path; an abort always surfaces as `AbortError`.
 */
export async function describeViaDaemon(options: DescribeViaDaemonOptions): Promise<DaemonVisionResult> {
  const request = options.daemonRequest ?? daemonRequest
  const daemonAvailable = options.hasDaemon ?? hasDaemon
  const signal = options.signal

  if (signal?.aborted)
    throw abortError()
  if (!daemonAvailable())
    throw new Error('daemon unavailable')
  if (!options.imageB64?.trim())
    throw new Error('daemon vision.describe requires imageB64')
  if (!options.mimeType?.trim())
    throw new Error('daemon vision.describe requires mimeType')

  const payload: Record<string, unknown> = {
    imageB64: options.imageB64,
    mimeType: options.mimeType,
  }
  if (options.providerId?.trim())
    payload.providerId = options.providerId.trim()
  if (options.model?.trim())
    payload.model = options.model.trim()
  if (options.prompt?.trim())
    payload.prompt = options.prompt.trim()
  if (options.timeoutMs !== undefined)
    payload.timeoutMs = options.timeoutMs

  const timeoutMs = options.timeoutMs !== undefined
    ? Math.min(Math.max(options.timeoutMs, 1000), 120_000)
    : undefined

  const reply = await request<Record<string, unknown>>(
    'vision.describe',
    payload,
    { ...(timeoutMs !== undefined ? { timeoutMs: timeoutMs + 5_000 } : {}), signal },
  )
  if (signal?.aborted)
    throw abortError()

  const record = asRecord(reply)
  const caption = asString(record.caption)
  if (caption === undefined)
    throw new Error('daemon vision.describe returned empty reply')

  const result: DaemonVisionResult = {
    caption,
    providerId: asString(record.providerId) ?? options.providerId ?? '',
    model: asString(record.model) ?? options.model ?? '',
  }
  const finishReason = asString(record.finishReason)
  if (finishReason)
    result.finishReason = finishReason
  return result
}
