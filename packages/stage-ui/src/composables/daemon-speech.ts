import { daemonRequest, hasDaemon } from './daemon-rpc'

/**
 * Daemon speech synthesis seam (`speech.synthesize`).
 *
 * The daemon owns synthesis for admitted providers; the local
 * `generateSpeech` path stays the fallback for every miss. `text` must
 * already be post-UST / post-SSML — this helper forwards it verbatim and
 * never applies profile `effects` (WebAudio playback nodes, not provider
 * options). `response_format` is omitted: `decodeAudioData` handles any
 * container, unlike the Flutter PCM player which must force `wav`.
 */

const LOCAL_ONLY_PROVIDERS: Record<string, true> = { 'moss-nano-local': true, 'pocket-tts-local': true, 'ming3-local': true }

const DEFAULT_SYNTH_TIMEOUT_MS = 120_000

export interface SynthesizeViaDaemonOptions {
  providerId: string
  model?: string
  input: string
  voice?: string
  config?: Record<string, unknown> | null
  signal?: AbortSignal
  timeoutMs?: number
  /** Injectable transport for tests; defaults to the real `daemonRequest`. */
  daemonRequest?: <T>(action: string, payload?: Record<string, unknown>, options?: { timeoutMs?: number, signal?: AbortSignal }) => Promise<T>
  /** Whether a daemon backs this stage. Defaults to `hasDaemon()`. */
  hasDaemon?: () => boolean
}

function asRecord(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' ? value as Record<string, unknown> : {}
}

function stringField(config: Record<string, unknown>, ...keys: string[]): string | undefined {
  for (const key of keys) {
    const value = config[key]
    if (typeof value === 'string' && value.trim())
      return value.trim()
  }
  return undefined
}

function numberField(config: Record<string, unknown>, ...keys: string[]): number | undefined {
  for (const key of keys) {
    const value = config[key]
    if (typeof value === 'number' && Number.isFinite(value))
      return value
  }
  return undefined
}

function decodeBase64Audio(base64: string): ArrayBuffer {
  const binary = atob(base64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++)
    bytes[i] = binary.charCodeAt(i)
  return bytes.buffer
}

function abortError(): DOMException {
  return new DOMException('Aborted', 'AbortError')
}

/**
 * Synthesize through the daemon and return the same `ArrayBuffer` contract
 * local `generateSpeech` returns. Throws when the daemon is unavailable,
 * the provider is not admitted, the signal aborts, or the reply is empty —
 * callers must not fall through to local synthesis on an aborted signal.
 */
export async function synthesizeViaDaemon(options: SynthesizeViaDaemonOptions): Promise<ArrayBuffer> {
  const request = options.daemonRequest ?? daemonRequest
  const daemonAvailable = options.hasDaemon ?? hasDaemon
  const signal = options.signal

  if (signal?.aborted)
    throw abortError()
  if (!daemonAvailable())
    throw new Error('daemon unavailable')
  if (LOCAL_ONLY_PROVIDERS[options.providerId])
    throw new Error(`daemon speech unavailable for local provider: ${options.providerId}`)

  // Admission pre-check: `speechSynthesize` absent/false means local-only.
  // A capabilities miss must not block synthesis — the daemon is the final
  // authority — but an explicit `false` skips the RPC entirely.
  let admitted: boolean | undefined
  try {
    const capabilities = await request<{ speechSynthesize?: unknown }>(
      'providers.capabilities',
      { providerId: options.providerId },
      { timeoutMs: 5_000, signal },
    )
    if (capabilities?.speechSynthesize === true)
      admitted = true
    else if (capabilities?.speechSynthesize === false)
      admitted = false
  }
  catch (error) {
    if (signal?.aborted || (error as DOMException)?.name === 'AbortError')
      throw abortError()
    // Unknown admission (daemon older than the verb, transport miss):
    // proceed and let `speech.synthesize` answer.
  }
  if (admitted === false)
    throw new Error(`daemon speech not admitted for provider: ${options.providerId}`)
  if (signal?.aborted)
    throw abortError()

  const config = asRecord(options.config)
  const payload: Record<string, unknown> = {
    provider_id: options.providerId,
    text: options.input,
  }
  const voice = options.voice?.trim() || stringField(config, 'voice')
  if (voice)
    payload.voice = voice
  const model = options.model?.trim() || stringField(config, 'model')
  if (model)
    payload.model = model
  const apiKey = stringField(config, 'apiKey', 'api_key')
  if (apiKey)
    payload.api_key = apiKey
  const baseUrl = stringField(config, 'baseUrl', 'base_url', 'baseURL')
  if (baseUrl)
    payload.base_url = baseUrl
  const speed = numberField(config, 'speed')
  if (speed !== undefined)
    payload.speed = speed
  const pitch = numberField(config, 'pitch')
  if (pitch !== undefined)
    payload.pitch = pitch

  // ElevenLabs native path (scoped): the daemon ElevenLabs client reads
  // provider-level `voiceSettings` from `extra` (its typed stability /
  // similarity fields are not settable from this payload; see
  // `client_elevenlabs.rs`). Per the registry contract
  // (`supportsSSML: true` for elevenlabs), flag SSML-wrapped input so
  // the daemon knows the text is SSML, not plain prose. Every other
  // provider keeps the no-extra default above.
  if (options.providerId === 'elevenlabs' || options.providerId === 'elevenlabs-native') {
    const extra: Record<string, unknown> = {}
    const voiceSettings = config.voiceSettings ?? config.voice_settings
    if (voiceSettings && typeof voiceSettings === 'object')
      extra.voiceSettings = voiceSettings
    if (options.input.trimStart().startsWith('<speak'))
      extra.supportsSSML = true
    if (Object.keys(extra).length > 0)
      payload.extra = extra
  }

  const reply = await request<{ audio?: unknown }>(
    'speech.synthesize',
    payload,
    { timeoutMs: options.timeoutMs ?? DEFAULT_SYNTH_TIMEOUT_MS, signal },
  )
  if (signal?.aborted)
    throw abortError()

  const audio = reply?.audio
  if (typeof audio !== 'string' || !audio)
    throw new Error('daemon speech returned empty audio')
  const buffer = decodeBase64Audio(audio)
  if (buffer.byteLength === 0)
    throw new Error('daemon speech returned empty audio')
  return buffer
}
