import type { ModelInfo, ProviderMetadata, ProviderRuntimeState } from '../types'

import { daemonRequest, hasDaemon } from '../../../composables/daemon-rpc'
import { uniqBy } from 'es-toolkit'

/** `data` payload of a `providers.models` reply (secret-free projection). */
interface ProvidersModelsReply {
  providerId: string
  models: Array<{ id: string, ownedBy?: string | null }>
}

// NOTICE: `providers.models` is daemon-first behind the existing local
// fallback, never a replacement for it (brief constraint: no
// offline-fallback deletions). The daemon resolves models from its own
// provider config, so this leg only runs for the primary instance of a
// cloud provider the daemon knows; named instances, local engines, and any
// daemon miss fall through to the untouched `listModels(config)` path below,
// which keeps stage-web and offline behavior byte-identical.

export interface ProviderModelsDeps {
  providerCredentials: Ref<Record<string, Record<string, unknown>>>
  providerRuntimeState: Ref<Record<string, ProviderRuntimeState>>
  providerMetadata: Record<string, ProviderMetadata>
  availableProviders: Ref<string[]>
  /**
   * Optionally override the options source to use a per-instance row rather
   * than the primary facade (spotlight fetched items for other endpoints).
   */
  providerInstanceOptions?: (providerId: string, instanceId?: string) => Record<string, unknown> | undefined
  /**
   * Daemon model discovery (`providers.models`). Optional and injectable so
   * unit tests drive the seam without a socket; defaults to the real RPC.
   * Resolves the daemon's secret-free model list for one provider id.
   */
  fetchDaemonModels?: (providerId: string) => Promise<Array<{ id: string, ownedBy?: string | null }>>
  /** Whether a daemon backs this stage. Defaults to `hasDaemon()`. */
  hasDaemon?: () => boolean
}

export function createProviderModels(deps: ProviderModelsDeps) {
  const { providerCredentials, providerRuntimeState, providerMetadata } = deps

  const daemonAvailable = deps.hasDaemon ?? hasDaemon
  const daemonModels = deps.fetchDaemonModels ?? (async (providerId: string) => {
    const reply = await daemonRequest<ProvidersModelsReply>('providers.models', { providerId })
    return reply.models
  })

  /**
   * Fetch the model catalog for a provider instance dynamically from the provider API.
   *
   * Instance-aware: if `options.instanceId` is supplied and the store exposes a
   * per-instance options getter, the model fetch targets that explicit instance
   * instead of the primary-backed canonical facade. This avoids writes to the
   * primary facade when a settings page is browsing other endpoints.
   */
  async function fetchModelsForProvider(providerKey: string, options: { instanceId?: string } = {}) {
    let providerId = providerKey
    let targetInstanceId = options.instanceId

    if (providerKey.includes(':')) {
      const parts = providerKey.split(':')
      providerId = parts[0]
      if (!targetInstanceId) {
        let instance = parts.slice(1).join(':')
        const prefix = `${providerId}:`
        while (instance.startsWith(prefix)) {
          instance = instance.slice(prefix.length)
        }
        targetInstanceId = instance || undefined
      }
    }

    const metadata = providerMetadata[providerId]
    if (!metadata)
      return []

    const config = deps.providerInstanceOptions?.(providerId, targetInstanceId)
      ?? providerCredentials.value[providerId]
      ?? metadata.defaultOptions?.()
      ?? {}

    if (!providerRuntimeState.value[providerId]) {
      providerRuntimeState.value[providerId] = {
        isConfigured: false,
        isInitialized: false,
        isLoadingModels: false,
        modelLoadError: null,
        isAvailable: false,
        isValidating: false,
        models: [],
      }
    }

    const runtimeState = providerRuntimeState.value[providerId]
    runtimeState.isLoadingModels = true
    runtimeState.modelLoadError = null

    try {
      // Daemon-first, primary-instance cloud providers only: the daemon
      // resolves models from its own config and has no per-instance or
      // local-engine leg, so named instances and local deployments keep the
      // local `listModels` path untouched. Any daemon miss (unknown provider,
      // unreachable gateway) falls through to that same path.
      const isPrimary = !targetInstanceId || targetInstanceId === '*'
      if (isPrimary && metadata.deployment !== 'local' && daemonAvailable()) {
        try {
          const daemonList = await daemonModels(providerId)
          if (daemonList.length > 0) {
            runtimeState.models = uniqBy(daemonList.filter(model => !!model.id), m => m.id)
              .map((model): ModelInfo => ({
                id: model.id,
                name: model.id,
                provider: providerId,
                ...(model.ownedBy ? { description: model.ownedBy } : {}),
              }))
            return runtimeState.models
          }
        }
        catch {
          // Daemon unreachable or provider unknown there: local fallback below.
        }
      }

      const models = metadata.capabilities.listModels ? await metadata.capabilities.listModels(config) : []

      // Transform and store the models
      runtimeState.models = uniqBy(models.filter(model => !!model.id), m => m.id)
        .map(model => ({
          ...model, // Preserve all additional fields (modalities, architecture, etc.)
          id: model.id,
          name: model.name || model.id,
          description: model.description,
          contextLength: model.contextLength || model.context_length,
          deprecated: model.deprecated,
          provider: providerId,
        }))
      return runtimeState.models
    }
    catch (error) {
      console.warn(`Error fetching live models for ${providerId}:`, error)
      runtimeState.modelLoadError = error instanceof Error ? error.message : 'Unknown error'
      runtimeState.models = []
      return []
    }
    finally {
      runtimeState.isLoadingModels = false
    }
  }

  // Load models for all configured providers
  async function loadModelsForConfiguredProviders() {
    for (const providerId of deps.availableProviders.value) {
      await fetchModelsForProvider(providerId)
    }
  }

  return {
    fetchModelsForProvider,
    loadModelsForConfiguredProviders,
  }
}
