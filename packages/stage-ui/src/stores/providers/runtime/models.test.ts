import type { ProviderMetadata, ProviderRuntimeState } from '../types'

import { describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import { createProviderModels } from './models'

function metadata(overrides: Partial<ProviderMetadata> = {}): ProviderMetadata {
  return {
    id: 'openai',
    category: 'chat',
    tasks: [],
    nameKey: 'test.openai.name',
    name: 'openai',
    descriptionKey: 'test.openai.description',
    description: 'openai',
    requiresCredentials: true,
    defaultOptions: () => ({}),
    createProvider: vi.fn(),
    capabilities: {},
    validators: {
      validateProviderConfig: () => ({ valid: true }),
    },
    ...overrides,
  } as ProviderMetadata
}

function boot(overrides: Partial<Parameters<typeof createProviderModels>[0]> = {}) {
  const providerCredentials = ref<Record<string, Record<string, unknown>>>({ openai: { apiKey: 'sk-test' } })
  const providerRuntimeState = ref<Record<string, ProviderRuntimeState>>({})
  const providerMetadata = { openai: metadata() }
  const models = createProviderModels({
    providerCredentials,
    providerRuntimeState,
    providerMetadata,
    availableProviders: ref(['openai']),
    hasDaemon: () => true,
    fetchDaemonModels: vi.fn(async () => [{ id: 'gpt-daemon', ownedBy: 'openai' }]),
    ...overrides,
  })
  return { models, providerRuntimeState, providerMetadata }
}

describe('runtime/models daemon-first providers.models', () => {
  it('prefers the daemon list for a configured cloud provider and maps the projection', async () => {
    const localList = vi.fn(async () => [{ id: 'gpt-local', name: 'GPT Local', provider: 'openai' }])
    const { models, providerRuntimeState, providerMetadata } = boot({
      fetchDaemonModels: vi.fn(async () => [{ id: 'gpt-daemon', ownedBy: 'openai' }]),
    })
    providerMetadata.openai.capabilities = { listModels: localList }

    const result = await models.fetchModelsForProvider('openai')

    expect(result).toEqual([{ id: 'gpt-daemon', name: 'gpt-daemon', provider: 'openai', description: 'openai' }])
    expect(providerRuntimeState.value.openai.models).toEqual(result)
    expect(localList).not.toHaveBeenCalled()
  })

  it('falls back to local listModels when the daemon misses', async () => {
    const { models, providerMetadata } = boot({
      fetchDaemonModels: vi.fn(async () => { throw new Error('provider not found') }),
    })
    providerMetadata.openai.capabilities = {
      listModels: async () => [{ id: 'gpt-local', name: 'GPT Local', provider: 'openai' }],
    }

    const result = await models.fetchModelsForProvider('openai')

    expect(result.map(m => m.id)).toEqual(['gpt-local'])
  })

  it('never consults the daemon for local deployments', async () => {
    const fetchDaemonModels = vi.fn(async () => [{ id: 'gpt-daemon' }])
    const { models, providerMetadata } = boot({ fetchDaemonModels })
    providerMetadata.openai = metadata({ deployment: 'local' })
    providerMetadata.openai.capabilities = {
      listModels: async () => [{ id: 'gpt-local', name: 'GPT Local', provider: 'openai' }],
    }

    const result = await models.fetchModelsForProvider('openai')

    expect(fetchDaemonModels).not.toHaveBeenCalled()
    expect(result.map(m => m.id)).toEqual(['gpt-local'])
  })

  it('never consults the daemon for a named instance', async () => {
    const fetchDaemonModels = vi.fn(async () => [{ id: 'gpt-daemon' }])
    const { models, providerMetadata } = boot({ fetchDaemonModels })
    providerMetadata.openai.capabilities = {
      listModels: async () => [{ id: 'gpt-local', name: 'GPT Local', provider: 'openai' }],
    }

    const result = await models.fetchModelsForProvider('openai:other-endpoint')

    expect(fetchDaemonModels).not.toHaveBeenCalled()
    expect(result.map(m => m.id)).toEqual(['gpt-local'])
  })
})
