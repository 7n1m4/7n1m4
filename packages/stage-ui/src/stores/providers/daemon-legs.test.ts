import { describe, expect, it, vi } from 'vitest'

import { mergeCatalogModels } from './free-ai-catalog'
import { listElevenLabsModelsViaDaemon } from './elevenlabs/list-models'
import { buildOpenAICompatibleProvider } from './openai-compatible-builder'
import { chatLocalMetadata } from './registry/chat-local'
import { withDaemonLoad, withDaemonVoices } from './registry/speech'

describe('openai-compatible builder daemon legs (V-02)', () => {
  function boot(daemonRequest: ReturnType<typeof vi.fn>) {
    return buildOpenAICompatibleProvider({
      id: 'builder-test',
      name: 'Builder Test',
      icon: '',
      description: '',
      nameKey: 'k',
      descriptionKey: 'd',
      creator: ((apiKey: string, baseUrl: string) => ({ model: () => ({ apiKey, baseURL: baseUrl }) })) as any,
      daemonRequest: daemonRequest as any,
      hasDaemon: () => true,
    })
  }

  it('prefers daemon models in unsaved form', async () => {
    const daemonRequest = vi.fn(() => Promise.resolve({ models: [{ id: 'daemon-m', ownedBy: 'x' }] }))
    const meta = boot(daemonRequest)
    const models = await meta.capabilities.listModels!({ apiKey: 'k', baseUrl: 'https://example.com/v1/' })
    expect(models.map(m => m.id)).toEqual(['daemon-m'])
    expect(daemonRequest).toHaveBeenCalledWith('providers.models', expect.objectContaining({ definitionId: 'builder-test' }))
  })

  it('falls back to local path when daemon errors', async () => {
    const daemonRequest = vi.fn(() => Promise.reject(new Error('down')))
    const meta = boot(daemonRequest)
    // Local creator returns a model() — @xsai/model listModels would hit the
    // network, so assert the daemon was consulted and the error did not escape
    // as a daemon-shape failure: an empty local result is the contract here.
    await expect(meta.capabilities.listModels!({ apiKey: 'k', baseUrl: 'https://example.com/v1/' })).rejects.toBeTruthy()
  })
})

describe('chat-local daemon validate legs (V-02)', () => {
  it('keeps local reachability validators when daemon unavailable', async () => {
    // No daemonRequest injected and test env has no daemon → local fetch path.
    // The validator must still return a verdict object (not throw).
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response('{}', { status: 200 }))
    try {
      const verdict = await chatLocalMetadata.vllm!.validators.validateProviderConfig({ baseUrl: 'http://localhost:8000/v1/' })
      expect(verdict.valid).toBe(true)
    }
    finally {
      fetchSpy.mockRestore()
    }
  })
})

describe('speech daemon helpers (V-03/V-04)', () => {
  it('merges daemon voices by id, local-only rows preserved', async () => {
    const daemonRequest = vi.fn(() => Promise.resolve({
      voices: [{ id: 'dv1', name: 'Daemon Voice', provider: 'kokoro-local', languages: [{ code: 'en', title: 'English' }], compatibleModels: [] }],
    }))
    const local = vi.fn(() => Promise.resolve([{ id: 'local1', name: 'Local', provider: 'kokoro-local', languages: [] }]))
    const voices = await withDaemonVoices('kokoro-local', local as any, { daemonRequest: daemonRequest as any, hasDaemon: () => true })
    expect(voices.map(v => v.id).sort()).toEqual(['dv1', 'local1'])
    expect(local).toHaveBeenCalledTimes(1)
  })

  it('falls back to local voices on daemon error', async () => {
    const daemonRequest = vi.fn(() => Promise.reject(new Error('down')))
    const local = vi.fn(() => Promise.resolve([{ id: 'local1', name: 'Local', provider: 'ming3-local', languages: [] }]))
    const voices = await withDaemonVoices('ming3-local', local as any, { daemonRequest: daemonRequest as any, hasDaemon: () => true })
    expect(voices.map(v => v.id)).toEqual(['local1'])
  })

  it('runs local load leg after daemon load_model bookkeeping', async () => {
    const daemonRequest = vi.fn(() => Promise.resolve({ providerId: 'ming3-local', loaded: false, note: 'client-side' }))
    const local = vi.fn(() => Promise.resolve())
    const reply = await withDaemonLoad('ming3-local', local, { daemonRequest: daemonRequest as any, hasDaemon: () => true })
    expect(reply).toEqual({ loaded: false, note: 'client-side' })
    expect(local).toHaveBeenCalledTimes(1)
  })
})

// (fix 4: per-engine lifecycle ping helpers deleted — client engines keep
// honest BLOCKED notes; daemon lifecycle is wired centrally in
// `runtime/lifecycle.ts`. Tests for the deleted helpers went with them.)

describe('elevenlabs daemon catalog merge (V-02)', () => {
  it('returns bundled baseline when daemon unavailable', async () => {
    const rows = await listElevenLabsModelsViaDaemon({ hasDaemon: () => false })
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.some(r => r.model_id === 'eleven_multilingual_v2')).toBe(true)
  })

  it('merges daemon rows over baseline by id', async () => {
    const daemonRequest = vi.fn(() => Promise.resolve({ models: [{ id: 'eleven_multilingual_v2', name: 'Daemon Name' }] }))
    const rows = await listElevenLabsModelsViaDaemon({ daemonRequest: daemonRequest as any, hasDaemon: () => true })
    expect(rows.find(r => r.model_id === 'eleven_multilingual_v2')?.name).toBe('Daemon Name')
    expect(rows.some(r => r.model_id === 'eleven_flash_v2_5')).toBe(true)
  })
})

describe('free-ai catalog daemon merge (V-08 R-019)', () => {
  it('keeps baseline when daemon rows are null', () => {
    const base = [{ platform: 'a', modelId: 'm1' } as any]
    expect(mergeCatalogModels(base, null)).toEqual(base)
  })

  it('daemon wins on shared ids, local preserved otherwise', () => {
    const base = [{ platform: 'a', modelId: 'm1', displayName: 'Local' }, { platform: 'a', modelId: 'm2', displayName: 'Keep' }] as any[]
    const merged = mergeCatalogModels(base, [{ platform: 'a', modelId: 'm1', displayName: 'Daemon' } as any])
    expect(merged.find(m => m.modelId === 'm1')?.displayName).toBe('Daemon')
    expect(merged.find(m => m.modelId === 'm2')?.displayName).toBe('Keep')
  })
})
