import type { Mock } from 'vitest'

import type { ProviderMetadata } from '../types'
import type { ProviderValidationDeps } from './validation'

import { describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import { createProviderValidation, redactSecrets } from './validation'

const PROVIDER_ID = 'aliyun-nls-transcription'

// Aliyun NLS credentials: the secret is not `apiKey`.
const aliyunConfig = {
  accessKeyId: 'AKIDEXAMPLE',
  accessKeySecret: 'super-secret',
  appKey: 'app-key-value',
  region: 'cn-shanghai',
}

interface ProviderValidationPayload {
  providerId: string
  valid: boolean
  reason: string
  config?: Record<string, unknown>
}

// `window.electron` is injected by the Electron preload script and is absent from the
// DOM lib typings; confine that cast to the one place the fixture needs it.
interface ElectronWindow {
  electron: { ipcRenderer: { send: (channel: string, payload: ProviderValidationPayload) => void } }
}

const metadata: ProviderMetadata = {
  id: PROVIDER_ID,
  category: 'transcription',
  tasks: [],
  nameKey: 'settings.pages.providers.provider.aliyun-nls-transcription.name',
  name: 'Aliyun NLS',
  descriptionKey: 'settings.pages.providers.provider.aliyun-nls-transcription.description',
  description: 'Aliyun NLS',
  requiresCredentials: true,
  deployment: 'cloud',
  defaultOptions: () => ({ ...aliyunConfig }),
  // never invoked by the validation runtime
  createProvider: undefined as unknown as ProviderMetadata['createProvider'],
  capabilities: {},
  validators: {
    validateProviderConfig: () => Promise.resolve({ errors: [], reason: '', valid: true }),
  },
}

describe('redactSecrets', () => {
  it('masks every secret-ish key and leaves the rest untouched', () => {
    const redacted = redactSecrets({
      apiKey: 'sk-1',
      accessKeySecret: 's',
      secretAccessKey: 's',
      appKey: 'k',
      password: 'p',
      accessToken: 't',
      authorization: 'Bearer x',
      region: 'cn-shanghai',
      baseUrl: 'https://example.com',
      model: 'm',
      emptySecret: '',
    })

    expect(redacted).toEqual({
      apiKey: '***',
      accessKeySecret: '***',
      secretAccessKey: '***',
      appKey: '***',
      password: '***',
      accessToken: '***',
      authorization: '***',
      region: 'cn-shanghai',
      baseUrl: 'https://example.com',
      model: 'm',
      emptySecret: '',
    })
  })

  it('keeps empty secret keys present, since consumers check for presence', () => {
    const redacted = redactSecrets({ apiKey: '', baseUrl: 'https://example.com' })
    expect(redacted).toEqual({ apiKey: '', baseUrl: 'https://example.com' })
  })
})

describe('provider validation IPC payload', () => {
  async function sendPayloadFor(config: Record<string, unknown>) {
    const send: Mock<(channel: string, payload: ProviderValidationPayload) => void> = vi.fn()
    ;(window as unknown as ElectronWindow).electron = { ipcRenderer: { send } }

    const validation = createProviderValidation({
      providerCredentials: ref({ [PROVIDER_ID]: config }),
      providerRuntimeState: ref({}),
      providerValidationInFlight: new Map(),
      providerMetadata: { [PROVIDER_ID]: metadata },
      t: ((key: string) => key) as unknown as ProviderValidationDeps['t'],
      getDefaultProviderConfig: () => ({ ...aliyunConfig }),
      isProviderConfigured: () => true,
      markProviderAdded: () => {},
    })

    expect(await validation.validateProvider(PROVIDER_ID)).toBe(true)
    expect(send).toHaveBeenCalledTimes(1)
    delete (window as Partial<ElectronWindow>).electron

    const [channel, payload] = send.mock.calls[0]!
    return { channel, payload }
  }

  it('redacts non-apiKey secrets on the sending side', async () => {
    const { channel, payload } = await sendPayloadFor({ ...aliyunConfig })

    expect(channel).toBe('provider-validation-result')
    expect(payload.providerId).toBe(PROVIDER_ID)
    expect(payload.config).toEqual({
      accessKeyId: '***',
      accessKeySecret: '***',
      appKey: '***',
      region: 'cn-shanghai',
    })
  })

describe('provider validation daemon legs (V-02)', () => {
  function boot(daemonRequest: unknown, hasDaemon: () => boolean, localValid: boolean) {
    const localValidator = vi.fn(() => Promise.resolve({ errors: [], reason: '', valid: localValid }))
    const meta: ProviderMetadata = {
      ...metadata,
      validators: { validateProviderConfig: localValidator },
    }
    const validation = createProviderValidation({
      providerCredentials: ref({ [PROVIDER_ID]: { ...aliyunConfig } }),
      providerRuntimeState: ref({}),
      providerValidationInFlight: new Map(),
      providerMetadata: { [PROVIDER_ID]: meta },
      t: ((key: string) => key) as unknown as ProviderValidationDeps['t'],
      getDefaultProviderConfig: () => ({ ...aliyunConfig }),
      isProviderConfigured: () => true,
      markProviderAdded: () => {},
      daemonRequest: daemonRequest as ProviderValidationDeps['daemonRequest'],
      hasDaemon,
    })
    return { validation, localValidator }
  }

  it('prefers daemon valid verdict and skips local validator', async () => {
    const daemonRequest = vi.fn(() => Promise.resolve({ valid: true, reason: 'ok', hasCredentials: true, cached: false }))
    const { validation, localValidator } = boot(daemonRequest, () => true, false)
    expect(await validation.validateProvider(PROVIDER_ID)).toBe(true)
    expect(daemonRequest).toHaveBeenCalledWith('providers.validate', expect.objectContaining({ definitionId: PROVIDER_ID }))
    expect(localValidator).not.toHaveBeenCalled()
  })

  it('falls back to local validator when daemon unavailable', async () => {
    const daemonRequest = vi.fn(() => Promise.resolve({ valid: false, reason: 'no', hasCredentials: false, cached: false }))
    const { validation, localValidator } = boot(daemonRequest, () => false, true)
    expect(await validation.validateProvider(PROVIDER_ID)).toBe(true)
    expect(daemonRequest).not.toHaveBeenCalled()
    expect(localValidator).toHaveBeenCalledTimes(1)
  })

  it('falls back to local validator when daemon errors', async () => {
    const daemonRequest = vi.fn(() => Promise.reject(new Error('unreachable')))
    const { validation, localValidator } = boot(daemonRequest, () => true, true)
    expect(await validation.validateProvider(PROVIDER_ID)).toBe(true)
    expect(localValidator).toHaveBeenCalledTimes(1)
  })

  it('records the secret-free hasCredentials bit for seeding, keyed to the probed config (R-053 ⑥)', async () => {
    const credentials = ref({ [PROVIDER_ID]: { ...aliyunConfig } })
    const daemonRequest = vi.fn(() => Promise.resolve({ valid: false, reason: 'probe failed', hasCredentials: false, cached: false }))
    const validation = createProviderValidation({
      providerCredentials: credentials,
      providerRuntimeState: ref({}),
      providerValidationInFlight: new Map(),
      providerMetadata: { [PROVIDER_ID]: metadata },
      t: ((key: string) => key) as unknown as ProviderValidationDeps['t'],
      getDefaultProviderConfig: () => ({ ...aliyunConfig }),
      isProviderConfigured: () => true,
      markProviderAdded: () => {},
      daemonRequest: daemonRequest as unknown as ProviderValidationDeps['daemonRequest'],
      hasDaemon: () => true,
    })

    expect(await validation.validateProvider(PROVIDER_ID)).toBe(false)
    expect(validation.getCredentialPresence(PROVIDER_ID)).toBe(false)

    // Rotating the config invalidates the cached bit: seeding must miss,
    // never reuse presence from a different credential set.
    credentials.value[PROVIDER_ID] = { ...aliyunConfig, accessKeySecret: 'rotated' }
    expect(validation.getCredentialPresence(PROVIDER_ID)).toBeUndefined()
  })
})
})
