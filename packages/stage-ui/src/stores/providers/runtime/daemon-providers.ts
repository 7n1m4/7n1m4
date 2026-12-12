import { daemonRequest, hasDaemon } from '../../../composables/daemon-rpc'

/**
 * Shared daemon-first seam for the providers spine (V-01..V-08).
 *
 * Every providers/* file that can talk to the daemon goes through here so
 * the injected-seam pattern from `runtime/models.ts` (`hasDaemon` +
 * `daemonRequest` defaults) lives in exactly one place. Callers inject a
 * fake in tests; nothing here owns a socket at import time.
 *
 * Reply payloads mirror `crates/anima-channel/src/wire.rs` verbatim
 * (camelCase). Secret-redacted projections only: `providers.list`,
 * `providers.get_instance` and `providers.voices` never carry credential
 * values (daemon `strip_secret_config_keys` drops the keys).
 */

export interface ProviderInfoRow {
  id: string
  kind: string
  model: string
  baseUrl: string
  enabled: boolean
  updatedAt: number
  instanceId?: string
  label?: string
  isPrimary: boolean
  config: unknown
}

export interface ProviderInstanceRow {
  id: string
  kind: string
  config: unknown
  enabled: boolean
  updatedAt: number
  instanceId: string
  label: string
  isPrimary: boolean
}

export interface ProviderValidateReplyRow {
  valid: boolean
  reason: string
  hasCredentials: boolean
  cached: boolean
}

export interface ProviderVoiceRow {
  id: string
  name: string
  provider: string
  description?: string
  gender?: string
  compatibleModels: string[]
  languages: Array<{ code: string, title: string }>
}

export interface ProviderCapabilitiesRow {
  providerId: string
  label?: string
  category: string
  tasks: string[]
  chat: boolean
  streaming: boolean
  tools: boolean
  modelsEndpoint: boolean
  speechSynthesize: boolean
  requiresApiKey: boolean
  baseUrl?: string
  defaultModel?: string
}

export interface ProviderModelRow {
  id: string
  ownedBy?: string | null
  name?: string | null
  description?: string | null
  capabilities?: string[]
  contextLength?: number | null
}

export interface ProviderLoadModelRow {
  providerId: string
  loaded: boolean
  note: string
}

export interface ProviderVoiceDesignRow {
  id: string
  name: string
  createdAt?: number
  designPrompt: string
  [key: string]: unknown
}

export interface DaemonProvidersDeps {
  /** Injectable RPC transport. Defaults to the real `daemonRequest`. */
  daemonRequest?: <T>(action: string, payload?: Record<string, unknown>) => Promise<T>
  /** Whether a daemon backs this stage. Defaults to `hasDaemon()`. */
  hasDaemon?: () => boolean
}

/**
 * Secret-key policy mirroring the daemon (`crates/anima-core/src/providers.rs`
 * `is_secret_config_key`): normalize (strip non-alphanumerics, lowercase —
 * `apiKey`, `api_key`, `API-Key` all collapse), then match substrings
 * `apikey|authheader|authorization|secret|password|credential|bearer` or
 * suffixes `key|token`. One copy for every send/ingest leg so the client
 * never hand-maintains a second table.
 */
const SECRET_KEY_SUBSTRINGS = ['apikey', 'authheader', 'authorization', 'secret', 'password', 'credential', 'bearer'] as const
const SECRET_KEY_SUFFIXES = ['token', 'key'] as const

export function isSecretConfigKey(key: string): boolean {
  const normalized = key.replace(/[^a-z0-9]/gi, '').toLowerCase()
  return SECRET_KEY_SUBSTRINGS.some(s => normalized.includes(s))
    || SECRET_KEY_SUFFIXES.some(s => normalized.endsWith(s))
}

/**
 * Shallow copy of `config` with every secret-shaped key removed. Read/probe
 * paths (`providers.validate`, unsaved `providers.models`) send this so the
 * daemon probes with its stored credential — secrets never ride the RPC.
 * `saveProvider` intentionally does NOT use this (writes carry the key).
 */
export function stripSecretConfigKeys(config: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  for (const [key, value] of Object.entries(config)) {
    if (!isSecretConfigKey(key))
      out[key] = value
  }
  return out
}

export function createDaemonProviders(deps: DaemonProvidersDeps = {}) {
  const request = deps.daemonRequest ?? daemonRequest
  const daemonAvailable = deps.hasDaemon ?? hasDaemon

  async function listProviders(): Promise<ProviderInfoRow[]> {
    const reply = await request<{ providers: ProviderInfoRow[] }>('providers.list', {})
    return reply.providers ?? []
  }

  async function saveProvider(payload: Record<string, unknown>): Promise<{ id: string }> {
    return request<{ id: string }>('providers.save', payload)
  }

  async function deleteProvider(id: string, instanceId?: string): Promise<{ deleted: boolean }> {
    return request<{ deleted: boolean }>('providers.delete', {
      id,
      // Present-but-undefined keeps the whole-family spelling; an explicit
      // '' scopes to the primary row daemon-side.
      ...(instanceId !== undefined ? { instanceId } : {}),
    })
  }

  async function getInstance(providerId: string, instanceId?: string): Promise<ProviderInstanceRow> {
    return request<ProviderInstanceRow>('providers.get_instance', {
      providerId,
      ...(instanceId ? { instanceId } : {}),
    })
  }

  async function validateProvider(payload: { definitionId: string, config?: Record<string, unknown>, instanceId?: string, force?: boolean }): Promise<ProviderValidateReplyRow> {
    return request<ProviderValidateReplyRow>('providers.validate', {
      definitionId: payload.definitionId,
      // Probe path: secret-shaped keys stripped here so future callers are
      // safe by default — the daemon probes with its stored credential.
      ...(payload.config ? { config: stripSecretConfigKeys(payload.config) } : {}),
      ...(payload.instanceId ? { instanceId: payload.instanceId } : {}),
      ...(payload.force !== undefined ? { force: payload.force } : {}),
    })
  }

  async function listModels(payload: { providerId?: string, definitionId?: string, config?: Record<string, unknown> }): Promise<ProviderModelRow[]> {
    const reply = await request<{ providerId: string, models: ProviderModelRow[] }>('providers.models', {
      ...(payload.providerId ? { providerId: payload.providerId } : {}),
      ...(payload.definitionId ? { definitionId: payload.definitionId } : {}),
      // Unsaved-config probe: same strip as validate (see above).
      ...(payload.config ? { config: stripSecretConfigKeys(payload.config) } : {}),
    })
    return reply.models ?? []
  }

  async function listVoices(providerId: string): Promise<ProviderVoiceRow[]> {
    const reply = await request<{ provider: string, voices: ProviderVoiceRow[] }>('providers.voices', { providerId })
    return reply.voices ?? []
  }

  async function getCapabilities(providerId: string): Promise<ProviderCapabilitiesRow> {
    return request<ProviderCapabilitiesRow>('providers.capabilities', { providerId })
  }

  async function loadModel(providerId: string): Promise<ProviderLoadModelRow> {
    return request<ProviderLoadModelRow>('providers.load_model', { providerId })
  }

  async function disposeInstance(providerId: string): Promise<ProviderLoadModelRow> {
    return request<ProviderLoadModelRow>('providers.dispose_instance', { providerId })
  }

  async function getCatalog(): Promise<Record<string, unknown>> {
    return request<Record<string, unknown>>('providers.catalog', {})
  }

  async function getRegistry(): Promise<{ version: number, providers: unknown }> {
    return request<{ version: number, providers: unknown }>('providers.registry', {})
  }

  async function listVoiceDesigns(providerId: string): Promise<ProviderVoiceDesignRow[]> {
    const reply = await request<{ designs: ProviderVoiceDesignRow[] }>('providers.voice_designs.list', { providerId })
    return reply.designs ?? []
  }

  async function saveVoiceDesign(providerId: string, design: ProviderVoiceDesignRow): Promise<ProviderVoiceDesignRow> {
    const reply = await request<{ design: ProviderVoiceDesignRow }>('providers.voice_designs.save', { providerId, design })
    return reply.design
  }

  async function deleteVoiceDesign(providerId: string, id: string): Promise<boolean> {
    const reply = await request<{ deleted: boolean }>('providers.voice_designs.delete', { providerId, id })
    return reply.deleted
  }

  return {
    daemonAvailable,
    listProviders,
    saveProvider,
    deleteProvider,
    getInstance,
    validateProvider,
    listModels,
    listVoices,
    getCapabilities,
    loadModel,
    disposeInstance,
    getCatalog,
    getRegistry,
    listVoiceDesigns,
    saveVoiceDesign,
    deleteVoiceDesign,
  }
}

export type DaemonProviders = ReturnType<typeof createDaemonProviders>
