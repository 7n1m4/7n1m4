import { daemonRequest, hasDaemon } from './daemon-rpc'

/**
 * Daemon dating-narrative seam (`dating_sim.generate_narrative`).
 *
 * The daemon owns the prompt template and provider selection: callers send
 * only the conversation context (+ optional character/universe hints and
 * mood/intimacy metrics) and receive `{subtitle, choices}`. Client secrets
 * never leave the renderer (rejected outright daemon-side).
 *
 * Every miss (no daemon, transport failure, gated off, malformed reply)
 * throws so the caller falls through to the local `llm.generate` prompt
 * path with behavior preserved.
 */

export interface DaemonNarrativeResult {
  subtitle: string
  choices: string[]
  providerId: string
  model: string
}

export interface GenerateNarrativeOptions {
  context: string
  characterId?: string
  universeId?: string
  mood?: number
  intimacy?: number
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
 * Generate one narrative turn through the daemon. Throws on every miss
 * (no daemon, transport failure, gated off, malformed reply) so the caller
 * falls back to its local path; an abort always surfaces as `AbortError`.
 */
export async function generateNarrativeViaDaemon(options: GenerateNarrativeOptions): Promise<DaemonNarrativeResult> {
  const request = options.daemonRequest ?? daemonRequest
  const daemonAvailable = options.hasDaemon ?? hasDaemon
  const signal = options.signal

  if (signal?.aborted)
    throw abortError()
  if (!daemonAvailable())
    throw new Error('daemon unavailable')

  const payload: Record<string, unknown> = { context: options.context }
  if (options.characterId?.trim())
    payload.characterId = options.characterId.trim()
  if (options.universeId?.trim())
    payload.universeId = options.universeId.trim()
  if (options.mood !== undefined)
    payload.mood = options.mood
  if (options.intimacy !== undefined)
    payload.intimacy = options.intimacy

  const reply = await request<Record<string, unknown>>(
    'dating_sim.generate_narrative',
    payload,
    { timeoutMs: 35_000, signal },
  )
  if (signal?.aborted)
    throw abortError()

  const record = asRecord(reply)
  const subtitle = asString(record.subtitle)
  const choices = Array.isArray(record.choices)
    ? record.choices.filter((c): c is string => typeof c === 'string' && c.length > 0)
    : []
  if (!subtitle || choices.length === 0)
    throw new Error('daemon dating_sim.generate_narrative returned empty reply')

  return {
    subtitle,
    choices: choices.slice(0, 4),
    providerId: asString(record.providerId) ?? '',
    model: asString(record.model) ?? '',
  }
}
