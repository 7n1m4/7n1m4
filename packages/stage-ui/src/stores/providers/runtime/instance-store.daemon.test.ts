import { describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import { createProviderInstanceStore } from './instance-store'

type DaemonRequest = <T>(action: string, payload?: Record<string, unknown>) => Promise<T>

async function flushMicrotasks() {
  await Promise.resolve()
  await Promise.resolve()
  await Promise.resolve()
}

function boot(request: DaemonRequest, hasDaemon = () => true) {
  const state = ref({
    version: 2 as const,
    instancesByInstanceKey: {
      'openai:*': {
        instanceId: 'openai:*',
        id: '*',
        providerId: 'openai',
        label: 'Default',
        options: { apiKey: 'sk-local-secret', baseUrl: 'https://local.example/v1/', model: 'gpt-local' },
        isPrimary: true,
      },
    },
  })
  const store = createProviderInstanceStore(state, { daemonRequest: request, hasDaemon })
  return { store, state }
}

describe('instance-store daemon sync (V-01 + ruling (a))', () => {
  it('mirrors local writes to providers.save with config passthrough and top-level fields', async () => {
    const request = vi.fn(async () => ({ id: 'openai' })) as unknown as DaemonRequest
    const { store } = boot(request)

    store.providerCredentials.value.openai = { apiKey: 'sk-written', baseUrl: 'https://api.example/v1/', model: 'gpt-4o', temperature: 0.3 }
    await flushMicrotasks()

    const saveCall = (request as unknown as ReturnType<typeof vi.fn>).mock.calls.find(([a]) => a === 'providers.save')
    expect(saveCall).toBeTruthy()
    const payload = saveCall![1] as Record<string, unknown>
    expect(payload.id).toBe('openai')
    expect(payload.config).toMatchObject({ apiKey: 'sk-written', baseUrl: 'https://api.example/v1/', model: 'gpt-4o', temperature: 0.3 })
    expect(payload.apiKey).toBe('sk-written')
    expect(payload.baseUrl).toBe('https://api.example/v1/')
    expect(payload.model).toBe('gpt-4o')
    expect(payload.rotateSecrets).toBe(true)
  })

  it('hydrates from providers.list redacted projection without clobbering the local secret', async () => {
    const request = vi.fn(async (action: string) => {
      if (action === 'providers.list') {
        return {
          providers: [{
            id: 'openai',
            kind: 'openai-compatible',
            model: 'gpt-daemon',
            baseUrl: 'https://daemon.example/v1/',
            enabled: true,
            updatedAt: 1,
            isPrimary: true,
            config: { model: 'gpt-daemon', base_url: 'https://daemon.example/v1/', temperature: 0.9 },
          }],
        }
      }
      return {}
    }) as unknown as DaemonRequest
    const { store } = boot(request)

    const count = await store.hydrateFromDaemon()

    expect(count).toBe(1)
    const row = store.getProviderInstanceConfig('openai', '*')
    expect(row.options.apiKey).toBe('sk-local-secret')
    expect(row.options.baseUrl).toBe('https://daemon.example/v1/')
    expect(row.options.model).toBe('gpt-daemon')
    expect(row.options.temperature).toBe(0.9)
  })

  it('drops secret-shaped daemon echoes even when no local secret exists', async () => {
    const request = vi.fn(async (action: string) => {
      if (action === 'providers.list') {
        return {
          providers: [{
            id: 'novel-provider',
            kind: 'local-server',
            model: 'm-echo',
            baseUrl: 'https://echo.example/v1/',
            enabled: true,
            updatedAt: 1,
            isPrimary: true,
            config: { model: 'm-echo', apiKey: 'sk-echo', api_key: 'sk-echo-2', accessToken: 'tok-echo', bearertoken: 'b-echo', baseUrl: 'https://echo.example/v1/' },
          }],
        }
      }
      return {}
    }) as unknown as DaemonRequest
    const { store } = boot(request)

    await store.hydrateFromDaemon()

    const options = store.getProviderInstanceConfig('novel-provider', '*').options
    expect(options.model).toBe('m-echo')
    expect(options.apiKey).toBeUndefined()
    expect(options.api_key).toBeUndefined()
    expect(options.accessToken).toBeUndefined()
    expect(options.bearertoken).toBeUndefined()
  })

  // (fix 4: `loadInstanceFromDaemon` deleted — single-instance hydrate is
  // covered at its production site in `runtime/instances.ts`.)

  it('falls back to local-only state when the daemon errors or is absent', async () => {
    const failing = vi.fn(async () => { throw new Error('daemon down') }) as unknown as DaemonRequest
    const { store } = boot(failing)

    await expect(store.hydrateFromDaemon()).resolves.toBe(0)
    expect(store.getProviderInstanceConfig('openai', '*').options.apiKey).toBe('sk-local-secret')

    const absent = vi.fn(async () => ({})) as unknown as DaemonRequest
    const localOnly = boot(absent, () => false).store
    await expect(localOnly.hydrateFromDaemon()).resolves.toBe(0)
    expect(absent).not.toHaveBeenCalled()
  })

  it('mirrors per-instance delete scoped and family delete whole-family', async () => {
    const request = vi.fn(async () => ({ deleted: true })) as unknown as DaemonRequest
    const { store } = boot(request)
    const calls = request as unknown as ReturnType<typeof vi.fn>

    store.addInstance('openai', 'Work', { apiKey: 'k' })
    await flushMicrotasks()
    calls.mockClear()

    store.removeInstance('openai', 'work')
    await flushMicrotasks()
    const deleteCalls = calls.mock.calls.filter(([a]) => a === 'providers.delete')
    expect(deleteCalls).toHaveLength(1)
    expect(deleteCalls[0][1]).toMatchObject({ id: 'openai', instanceId: 'work' })

    store.removeInstance('openai')
    await flushMicrotasks()
    const familyCalls = calls.mock.calls.filter(([a]) => a === 'providers.delete')
    expect(familyCalls).toHaveLength(2)
    expect(familyCalls[1][1]).toEqual({ id: 'openai' })

    store.removeAllInstances('openai')
    await flushMicrotasks()
    expect(calls.mock.calls.filter(([a]) => a === 'providers.delete')).toHaveLength(3)
  })

  it('keeps per-instance delete local when the daemon mirror fails', async () => {
    const request = vi.fn(async () => { throw new Error('daemon down') }) as unknown as DaemonRequest
    const { store } = boot(request)

    expect(() => store.removeInstance('openai', '*')).not.toThrow()
    await flushMicrotasks()
    expect(store.listInstances('openai')).toHaveLength(0)
  })
})
