// Structure, module seams and runtime flow: ./providers/README.md.
import type {
  ModelInfo,
  ProviderMetadata,
  ProviderRuntimeState,
} from './providers/types'

import { detectWebGPU } from '@proj-anima/stage-shared/webgpu'
import { useLocalStorage } from '@vueuse/core'
import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import { createProviderRegistry } from './providers/registry'
import { createProviderInstanceStore } from './providers/runtime/instance-store'
import { createProviderInstances } from './providers/runtime/instances'
import { createProviderLifecycle } from './providers/runtime/lifecycle'
import { createProviderModels } from './providers/runtime/models'
import { createProviderValidation } from './providers/runtime/validation'
import { createProvidersAvailabilitySelectors } from './providers/selectors/availability'
import { createProvidersConfigSelectors } from './providers/selectors/config'

export const useProvidersStore = defineStore('providers', () => {
  const instanceStore = createProviderInstanceStore()
  const providerCredentials = instanceStore.providerCredentials
  const addedProviders = useLocalStorage<Record<string, boolean>>('settings/providers/added', {})
  const providerInstanceCache = ref<Record<string, unknown>>({})
  const { t } = useI18n()

  // Proactively kick off WebGPU detection on store creation so capabilities (and shader-f16 support)
  // are pre-cached before provider settings or local inference workers query them.
  if (typeof window !== 'undefined' && typeof navigator !== 'undefined' && navigator.gpu) {
    void detectWebGPU().catch(() => {})
  }

  // Centralized provider metadata with provider factory functions
  // Phase 2: all hand-written definitions moved out of this orchestrator into
  // `registry/*` (speech, transcription, local-engines, chat-local) and into
  // `libs/providers` for the standard cloud chat catalog.
  const providerDefinitions: Record<string, ProviderMetadata> = {}

  const providerMetadata = createProviderRegistry(t, providerDefinitions)

  // const validatedCredentials = ref<Record<string, string>>({})
  const providerRuntimeState = useLocalStorage<Record<string, ProviderRuntimeState>>('settings/providers/runtime', {})
  const providerValidationInFlight = new Map<string, Promise<boolean>>()

  const {
    getDefaultProviderConfig,
    getProviderConfig,
    isProviderConfigured,
    shouldListProvider,
  } = createProvidersConfigSelectors({
    providerCredentials,
    addedProviders,
    providerMetadata,
    providerInstanceOptions: (providerId, instanceId) => instanceStore.providerInstanceOptions(providerId, instanceId),
  })

  const {
    configuredProviders,
    availableProviders,
    allProvidersMetadata,
    availableProvidersMetadata,
  } = createProvidersAvailabilitySelectors({
    providerCredentials,
    addedProviders,
    providerRuntimeState,
    providerMetadata,
  })

  const { getProviderInstance, disposeProviderInstance } = createProviderInstances({
    providerInstanceCache,
    providerMetadata,
    getProviderCredentials: () => providerCredentials.value,
    setProviderCredentials: (providerId, config) => { providerCredentials.value[providerId] = config },
    getDefaultProviderConfig,
    providerInstanceOptions: (providerId, instanceId) => instanceStore.providerInstanceOptions(providerId, instanceId),
  })

  const { fetchModelsForProvider, loadModelsForConfiguredProviders } = createProviderModels({
    providerCredentials,
    providerRuntimeState,
    providerMetadata,
    availableProviders,
    providerInstanceOptions: (providerId, instanceId) => instanceStore.providerInstanceOptions(providerId, instanceId),
  })

  function markProviderAdded(providerId: string) {
    addedProviders.value = {
      ...addedProviders.value,
      [providerId]: true,
    }
  }

  function unmarkProviderAdded(providerId: string) {
    const next = { ...addedProviders.value }
    delete next[providerId]
    addedProviders.value = next
  }

  const { validateProvider, getCredentialPresence } = createProviderValidation({
    providerCredentials,
    providerRuntimeState,
    providerValidationInFlight,
    providerMetadata,
    t,
    getDefaultProviderConfig,
    isProviderConfigured,
    markProviderAdded,
  })

  const {
    initializeProvider,
    deleteProvider,
    forceProviderConfigured,
    resetProviderSettings,
    registerCredentialWatch,
    seedConfiguredProvidersFromDaemon,
  } = createProviderLifecycle({
    providerCredentials,
    addedProviders,
    providerRuntimeState,
    providerMetadata,
    disposeProviderInstance,
    getCredentialPresence,
  })

  // Daemon-first hydrate (V-01): pull the daemon's redacted provider rows
  // once at store creation; local rows/secrets always win on merge. The
  // same rows then seed unset `isConfigured` entries (R-053 ⑥) — fill
  // only, never overwriting a validate verdict (see lifecycle).
  void instanceStore.hydrateFromDaemon((rows) => { seedConfiguredProvidersFromDaemon(rows) }).catch(() => {})

  // Watch for credential changes and refetch models accordingly
  registerCredentialWatch()

  const isLoadingModels = computed(() => {
    const result: Record<string, boolean> = {}
    for (const [key, state] of Object.entries(providerRuntimeState.value)) {
      result[key] = state.isLoadingModels
    }
    return result
  })

  const modelLoadError = computed(() => {
    const result: Record<string, string | null> = {}
    for (const [key, state] of Object.entries(providerRuntimeState.value)) {
      result[key] = state.modelLoadError
    }
    return result
  })

  // Get models for a specific provider (supports composite instance keys like providerId:instanceId)
  function getModelsForProvider(providerKey: string): ModelInfo[] {
    const baseId = providerKey.includes(':') ? providerKey.split(':')[0] : providerKey
    return providerRuntimeState.value[baseId]?.models || []
  }

  // Get all available models across all configured providers
  const allAvailableModels = computed(() => {
    const models: ModelInfo[] = []
    for (const providerId of availableProviders.value) {
      models.push(...(providerRuntimeState.value[providerId]?.models || []))
    }
    return models
  })

  // Function to get localized provider metadata (supports composite instance keys like providerId:instanceId)
  function getProviderMetadata(providerKey: string) {
    const baseId = providerKey.includes(':') ? providerKey.split(':')[0] : providerKey
    const metadata = providerMetadata[baseId]

    if (!metadata) {
      console.warn(`Provider metadata for ${providerKey} not found`)
      return null as any
    }

    return {
      ...metadata,
      localizedName: t(metadata.nameKey, metadata.name),
      localizedDescription: t(metadata.descriptionKey, metadata.description),
    }
  }

  // Get all providers metadata (for settings page)

  const availableModels = computed(() => {
    const result: Record<string, ModelInfo[]> = {}
    for (const [key, state] of Object.entries(providerRuntimeState.value)) {
      result[key] = state.models
    }
    return result
  })

  function getTranscriptionFeatures(providerId: string) {
    const metadata = providerMetadata[providerId]
    const features = metadata?.transcriptionFeatures

    return {
      supportsGenerate: features?.supportsGenerate ?? true,
      supportsStreamOutput: features?.supportsStreamOutput ?? false,
      supportsStreamInput: features?.supportsStreamInput ?? false,
    }
  }

  const allChatProvidersMetadata = computed(() => {
    return availableProvidersMetadata.value.filter(metadata =>
      metadata.category === 'chat'
      || metadata.tasks.some(task => ['chat', 'text-generation'].includes(task.toLowerCase())),
    )
  })

  const allAudioSpeechProvidersMetadata = computed(() => {
    return availableProvidersMetadata.value.filter(metadata =>
      metadata.category === 'speech'
      || metadata.tasks.some(task => ['text-to-speech', 'speech', 'tts'].includes(task.toLowerCase())),
    )
  })

  const allAudioTranscriptionProvidersMetadata = computed(() => {
    return availableProvidersMetadata.value.filter(metadata =>
      metadata.category === 'transcription'
      || metadata.tasks.some(task => ['speech-to-text', 'automatic-speech-recognition', 'asr', 'stt'].includes(task.toLowerCase())),
    )
  })

  const allVisionProvidersMetadata = computed(() => {
    return availableProvidersMetadata.value.filter(metadata =>
      metadata.category === 'vision'
      || metadata.tasks.some(task => ['vision', 'image-to-text'].includes(task.toLowerCase())),
    )
  })

  const allSystem1ProvidersMetadata = computed(() => {
    return availableProvidersMetadata.value.filter(metadata =>
      metadata.category === 'system1'
      || metadata.tasks.some(task => ['system1', 'system_one', 'system-one'].includes(task.toLowerCase())),
    )
  })

  const configuredSystem1ProvidersMetadata = computed(() => {
    return allSystem1ProvidersMetadata.value.filter(metadata => configuredProviders.value[metadata.id] || shouldListProvider(metadata.id))
  })

  const configuredChatProvidersMetadata = computed(() => {
    return allChatProvidersMetadata.value.filter(metadata => configuredProviders.value[metadata.id] || shouldListProvider(metadata.id))
  })

  const configuredChatProviderOptions = computed(() => {
    const list: Array<{
      value: string
      providerId: string
      instanceId: string
      label: string
    }> = []

    for (const metadata of configuredChatProvidersMetadata.value) {
      const instances = instanceStore.listInstances(metadata.id)
      const isMulti = instances.length > 1

      if (instances.length === 0) {
        const baseName = metadata.name || metadata.localizedName || metadata.id
        list.push({
          value: metadata.id,
          providerId: metadata.id,
          instanceId: '*',
          label: baseName,
        })
      }
      else {
        for (const inst of instances) {
          const baseName = metadata.name || metadata.localizedName || metadata.id
          let cleanId = inst.id
          const prefix = `${metadata.id}:`
          while (cleanId.startsWith(prefix)) {
            cleanId = cleanId.slice(prefix.length)
          }
          const displayName = isMulti
            ? `${baseName} (${inst.label || cleanId})`
            : baseName
          const valKey = isMulti ? `${metadata.id}:${cleanId}` : metadata.id
          list.push({
            value: valKey,
            providerId: metadata.id,
            instanceId: cleanId,
            label: displayName,
          })
        }
      }
    }
    return list
  })

  const configuredSystem1ProviderOptions = computed(() => {
    const list: Array<{
      value: string
      providerId: string
      instanceId: string
      label: string
    }> = []

    for (const metadata of configuredSystem1ProvidersMetadata.value) {
      const instances = instanceStore.listInstances(metadata.id)
      const isMulti = instances.length > 1

      if (instances.length === 0) {
        const baseName = metadata.name || metadata.localizedName || metadata.id
        list.push({
          value: metadata.id,
          providerId: metadata.id,
          instanceId: '*',
          label: baseName,
        })
      }
      else {
        for (const inst of instances) {
          const baseName = metadata.name || metadata.localizedName || metadata.id
          let cleanId = inst.id
          const prefix = `${metadata.id}:`
          while (cleanId.startsWith(prefix)) {
            cleanId = cleanId.slice(prefix.length)
          }
          const displayName = isMulti
            ? `${baseName} (${inst.label || cleanId})`
            : baseName
          const valKey = isMulti ? `${metadata.id}:${cleanId}` : metadata.id
          list.push({
            value: valKey,
            providerId: metadata.id,
            instanceId: cleanId,
            label: displayName,
          })
        }
      }
    }
    return list
  })

  const configuredSpeechProvidersMetadata = computed(() => {
    return allAudioSpeechProvidersMetadata.value.filter(metadata => configuredProviders.value[metadata.id] || shouldListProvider(metadata.id))
  })

  const configuredTranscriptionProvidersMetadata = computed(() => {
    return allAudioTranscriptionProvidersMetadata.value.filter(metadata => configuredProviders.value[metadata.id] || shouldListProvider(metadata.id))
  })

  const configuredVisionProvidersMetadata = computed(() => {
    return allVisionProvidersMetadata.value.filter(metadata => configuredProviders.value[metadata.id] || shouldListProvider(metadata.id))
  })

  const persistedProvidersMetadata = computed(() => {
    return availableProvidersMetadata.value.filter(metadata => shouldListProvider(metadata.id))
  })

  const persistedSystem1ProvidersMetadata = computed(() => {
    return persistedProvidersMetadata.value.filter(metadata =>
      metadata.category === 'system1'
      || metadata.tasks.some(task => ['system1', 'system_one', 'system-one'].includes(task.toLowerCase())),
    )
  })

  const persistedChatProvidersMetadata = computed(() => {
    return persistedProvidersMetadata.value.filter(metadata =>
      metadata.category === 'chat'
      || metadata.tasks.some(task => ['chat', 'text-generation'].includes(task.toLowerCase())),
    )
  })

  const persistedSpeechProvidersMetadata = computed(() => {
    return persistedProvidersMetadata.value.filter(metadata =>
      metadata.category === 'speech'
      || metadata.tasks.some(task => ['text-to-speech', 'speech', 'tts'].includes(task.toLowerCase())),
    )
  })

  const persistedTranscriptionProvidersMetadata = computed(() => {
    return persistedProvidersMetadata.value.filter(metadata =>
      metadata.category === 'transcription'
      || metadata.tasks.some(task => ['speech-to-text', 'automatic-speech-recognition', 'asr', 'stt'].includes(task.toLowerCase())),
    )
  })

  const persistedVisionProvidersMetadata = computed(() => {
    return persistedProvidersMetadata.value.filter(metadata =>
      metadata.category === 'vision'
      || metadata.tasks.some(task => ['vision', 'image-to-text'].includes(task.toLowerCase())),
    )
  })

  function removeInstance(providerId: string, instanceId?: string) {
    const key = instanceId ? `${providerId}:${instanceId}` : providerId
    // Cache keys carry no trailing segment: evict the exact key plus any
    // double-prefixed variants (`providerId:providerId:slug`).
    for (const cachedKey of Object.keys(providerInstanceCache.value)) {
      if (cachedKey === key || cachedKey.startsWith(`${key}:`))
        delete providerInstanceCache.value[cachedKey]
    }
    instanceStore.removeInstance(providerId, instanceId)
  }

  function removeAllInstances(providerId: string) {
    for (const cachedKey of Object.keys(providerInstanceCache.value)) {
      if (cachedKey === providerId || cachedKey.startsWith(`${providerId}:`))
        delete providerInstanceCache.value[cachedKey]
    }
    instanceStore.removeAllInstances(providerId)
  }

  const providerInstanceStoreApi = {
    listInstances: instanceStore.listInstances,
    getProviderInstanceConfig: instanceStore.getProviderInstanceConfig,
    providerInstanceOptions: instanceStore.providerInstanceOptions,
    addInstance: instanceStore.addInstance,
    setPrimaryInstance: instanceStore.setPrimaryInstance,
    setInstanceLabel: instanceStore.setInstanceLabel,
    removeInstance,
    removeAllInstances,
    ensurePrimaryInstance: instanceStore.ensurePrimaryInstance,
  }

  return {
    providers: providerCredentials,
    getProviderConfig,
    getDefaultProviderConfig,
    addedProviders,
    ...providerInstanceStoreApi,
    markProviderAdded,
    unmarkProviderAdded,
    deleteProvider,
    availableProviders,
    configuredProviders,
    providerRuntimeState,
    providerMetadata,
    getProviderMetadata,
    getTranscriptionFeatures,
    allProvidersMetadata,
    initializeProvider,
    validateProvider,
    availableModels,
    isLoadingModels,
    modelLoadError,
    fetchModelsForProvider,
    getModelsForProvider,
    allAvailableModels,
    loadModelsForConfiguredProviders,
    getProviderInstance,
    disposeProviderInstance,
    resetProviderSettings,
    forceProviderConfigured,
    availableProvidersMetadata,
    allChatProvidersMetadata,
    allAudioSpeechProvidersMetadata,
    allAudioTranscriptionProvidersMetadata,
    allVisionProvidersMetadata,
    allSystem1ProvidersMetadata,
    configuredChatProvidersMetadata,
    configuredChatProviderOptions,
    configuredSpeechProvidersMetadata,
    configuredTranscriptionProvidersMetadata,
    configuredVisionProvidersMetadata,
    configuredSystem1ProvidersMetadata,
    configuredSystem1ProviderOptions,
    persistedProvidersMetadata,
    persistedChatProvidersMetadata,
    persistedSpeechProvidersMetadata,
    persistedTranscriptionProvidersMetadata,
    persistedVisionProvidersMetadata,
    persistedSystem1ProvidersMetadata,
  }
})
