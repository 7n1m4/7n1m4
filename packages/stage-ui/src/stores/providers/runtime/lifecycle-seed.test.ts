import type { ProviderMetadata, ProviderRuntimeState } from '../types'
import type { ProviderInfoRow } from './daemon-providers'

import { describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import { createProviderLifecycle } from './lifecycle'

function stubState(isConfigured = false, validatedCredentialHash?: string): ProviderRuntimeState {
  return {
    isConfigured,
    isInitialized: false,
    isLoadingModels: false,
    modelLoadError: null,
    isAvailable: false,
    isValidating: false,
    ...(validatedCredentialHash ? { validatedCredentialHash } : {}),
    models: [],
  }
}

function meta(id: string, patch: Partial<ProviderMetadata> = {}): ProviderMetadata {
  return {
    id,
    category: 'chat',
    tasks: [],
    nameKey: `test.${id}.name`,
    name: id,
    descriptionKey: `test.${id}.description`,
    description: id,
    requiresCredentials: true,
    deployment: 'cloud',
    defaultOptions: () => ({}),
    createProvider: undefined as unknown as ProviderMetadata['createProvider'],
    capabilities: {},
    validators: {
      validateProviderConfig: () => Promise.resolve({ errors: [], reason: '', valid: true }),
    },
    ...patch,
  } as ProviderMetadata
}

function row(id: string, enabled = true): ProviderInfoRow {
  return {
    id,
    kind: 'openai-compatible',
    model: 'm',
    baseUrl: '',
    enabled,
    updatedAt: 1,
    isPrimary: true,
    config: {},
  }
}

function boot(opts: {
  runtime?: Record<string, ProviderRuntimeState>
  presence?: (providerId: string) => boolean | undefined
  hasDaemon?: () => boolean
} = {}) {
  const providerRuntimeState = ref<Record<string, ProviderRuntimeState>>(opts.runtime ?? {})
  const lifecycle = createProviderLifecycle({
    providerCredentials: ref({}),
    addedProviders: ref({}),
    providerRuntimeState,
    providerMetadata: {
      'cloud-keyed': meta('cloud-keyed'),
      'keyless-chat': meta('keyless-chat', { requiresCredentials: false }),
      'local-llm': meta('local-llm', { requiresCredentials: true, deployment: 'local' }),
      'apple-core-ai': meta('apple-core-ai', { requiresCredentials: false, deployment: 'local' }),
      'disabled-cloud': meta('disabled-cloud'),
    },
    disposeProviderInstance: async () => {},
    hasDaemon: opts.hasDaemon ?? (() => true),
    getCredentialPresence: opts.presence,
  })
  return { lifecycle, providerRuntimeState }
}

describe('seedConfiguredProvidersFromDaemon (R-053 ⑥)', () => {
  it('seeds keyless/local listed+enabled providers true and creates the runtime entry', () => {
    const { lifecycle, providerRuntimeState } = boot()

    const seeded = lifecycle.seedConfiguredProvidersFromDaemon([
      row('keyless-chat'),
      row('local-llm'),
    ])

    expect(seeded).toBe(2)
    expect(providerRuntimeState.value['keyless-chat']?.isConfigured).toBe(true)
    expect(providerRuntimeState.value['local-llm']?.isConfigured).toBe(true)
    // Seeding must not stamp a validate verdict.
    expect(providerRuntimeState.value['keyless-chat']?.validatedCredentialHash).toBeUndefined()
  })

  it('seeds credentialed providers from cached hasCredentials (true and false)', () => {
    const presence = vi.fn((providerId: string) => providerId === 'cloud-keyed')
    const { lifecycle, providerRuntimeState } = boot({ presence })

    const seeded = lifecycle.seedConfiguredProvidersFromDaemon([row('cloud-keyed'), row('disabled-cloud')])

    expect(seeded).toBe(2)
    expect(providerRuntimeState.value['cloud-keyed']?.isConfigured).toBe(true)
    expect(providerRuntimeState.value['disabled-cloud']?.isConfigured).toBe(false)
    // Present-but-false still leaves a verdict-less stub (hash absent), so a
    // later real validate can stamp it; only the value was filled.
    expect(providerRuntimeState.value['disabled-cloud']?.validatedCredentialHash).toBeUndefined()
  })

  it('leaves credentialed entries unset when the presence cache has no evidence (no network probe)', () => {
    const presence = vi.fn(() => undefined)
    const { lifecycle, providerRuntimeState } = boot({
      runtime: { 'cloud-keyed': stubState(false) },
      presence,
    })

    const seeded = lifecycle.seedConfiguredProvidersFromDaemon([row('cloud-keyed')])

    expect(seeded).toBe(0)
    expect(providerRuntimeState.value['cloud-keyed']?.isConfigured).toBe(false)
    expect(presence).toHaveBeenCalledWith('cloud-keyed')
  })

  it('never overwrites a stamped validate verdict or a forced-true entry', () => {
    const { lifecycle, providerRuntimeState } = boot({
      runtime: {
        'keyless-chat': stubState(true, '{"apiKey":"old"}'),
        'local-llm': stubState(false, '{"model":"old"}'),
        'cloud-keyed': stubState(true),
      },
      presence: () => false,
    })

    const seeded = lifecycle.seedConfiguredProvidersFromDaemon([
      row('keyless-chat'),
      row('local-llm'),
      row('cloud-keyed'),
    ])

    expect(seeded).toBe(0)
    expect(providerRuntimeState.value['keyless-chat']).toMatchObject({ isConfigured: true, validatedCredentialHash: '{"apiKey":"old"}' })
    expect(providerRuntimeState.value['local-llm']).toMatchObject({ isConfigured: false, validatedCredentialHash: '{"model":"old"}' })
    expect(providerRuntimeState.value['cloud-keyed']?.isConfigured).toBe(true)
  })

  it('skips disabled rows, unknown providers and apple-core-ai', () => {
    const { lifecycle, providerRuntimeState } = boot()

    const seeded = lifecycle.seedConfiguredProvidersFromDaemon([
      row('keyless-chat', false),
      row('unknown-daemon-only'),
      row('apple-core-ai'),
    ])

    expect(seeded).toBe(0)
    expect(providerRuntimeState.value['keyless-chat']).toBeUndefined()
    expect(providerRuntimeState.value['apple-core-ai']).toBeUndefined()
  })

  it('is a no-op when the daemon is unavailable (daemon-down = today’s behavior)', () => {
    const { lifecycle, providerRuntimeState } = boot({ hasDaemon: () => false })

    const seeded = lifecycle.seedConfiguredProvidersFromDaemon([row('keyless-chat')])

    expect(seeded).toBe(0)
    expect(providerRuntimeState.value['keyless-chat']).toBeUndefined()
  })

  it('fills a verdict-less stub in place without touching other fields', () => {
    const models = [{ id: 'm1' }] as unknown as ProviderRuntimeState['models']
    const { lifecycle, providerRuntimeState } = boot({
      runtime: {
        'keyless-chat': {
          ...stubState(false),
          models,
          modelLoadError: 'boom',
        },
      },
    })

    lifecycle.seedConfiguredProvidersFromDaemon([row('keyless-chat')])

    expect(providerRuntimeState.value['keyless-chat']).toMatchObject({
      isConfigured: true,
      modelLoadError: 'boom',
      models,
    })
  })
})
