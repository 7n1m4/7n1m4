import type { SpeechProviderWithExtraOptions } from '@xsai-ext/providers/utils'

import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useProvidersStore } from '../providers'
import { useSpeechStore } from './speech'

/**
 * The `speech()` daemon-first branch: admitted providers synthesize via
 * `speech.synthesize`, every miss falls back to local `generateSpeech`,
 * and an aborted signal never falls through. Only the transport and
 * `generateSpeech` are mocked — the store's UST/profile resolution runs.
 */
vi.mock('vue-i18n', () => ({
  useI18n: () => ({ t: (key: string) => key }),
}))

const h = vi.hoisted(() => ({
  generateSpeech: vi.fn(async () => new Uint8Array([7, 7]).buffer),
  synthCalls: [] as Array<Record<string, unknown>>,
  synthImpl: vi.fn(async () => new Uint8Array([3, 3, 3]).buffer),
  instances: new Map<string, unknown>(),
  configs: new Map<string, Record<string, unknown>>(),
}))

vi.mock('@xsai/generate-speech', () => ({
  generateSpeech: h.generateSpeech,
}))

vi.mock('../../composables/daemon-speech', () => ({
  synthesizeViaDaemon: async (opts: Record<string, unknown>) => {
    h.synthCalls.push(opts)
    return h.synthImpl()
  },
}))

function fakeProvider(): SpeechProviderWithExtraOptions<string, never> {
  return {
    speech: vi.fn(() => ({})),
  } as unknown as SpeechProviderWithExtraOptions<string, never>
}

function installProvider(providerId: string, instance: unknown, config: Record<string, unknown> = {}) {
  h.instances.set(providerId, instance)
  h.configs.set(providerId, config)
}

describe('speech() daemon seam', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    h.generateSpeech.mockReset()
    h.generateSpeech.mockImplementation(async () => new Uint8Array([7, 7]).buffer)
    h.synthCalls.length = 0
    h.synthImpl.mockReset()
    h.synthImpl.mockImplementation(async () => new Uint8Array([3, 3, 3]).buffer)
    h.instances.clear()
    h.configs.clear()

    const providers = useProvidersStore() as unknown as {
      getProviderInstance: (id: string) => Promise<unknown>
      getProviderConfig: (id: string) => Record<string, unknown> | undefined
    }
    vi.spyOn(providers, 'getProviderInstance').mockImplementation(
      async (id: string) => h.instances.get(id) ?? null,
    )
    vi.spyOn(providers, 'getProviderConfig').mockImplementation(
      (id: string) => h.configs.get(id),
    )
  })

  it('daemon-first: admitted provider returns daemon bytes, local skipped', async () => {
    const instance = fakeProvider()
    installProvider('elevenlabs', instance, { apiKey: 'sk-x' })
    const speech = useSpeechStore()
    speech.activeSpeechProvider = 'elevenlabs'
    speech.activeSpeechModel = 'eleven_multilingual_v2'

    const out = await speech.speech(instance, 'eleven_multilingual_v2', 'hi', 'voice-1')

    expect(new Uint8Array(out)).toEqual(new Uint8Array([3, 3, 3]))
    expect(h.generateSpeech).not.toHaveBeenCalled()
    expect(h.synthCalls).toHaveLength(1)
    expect(h.synthCalls[0]).toMatchObject({
      providerId: 'elevenlabs',
      input: 'hi',
      voice: 'voice-1',
      model: 'eleven_multilingual_v2',
    })
  })

  it('fallback-on-error: daemon reject falls back to local synthesis', async () => {
    const instance = fakeProvider()
    installProvider('elevenlabs', instance)
    h.synthImpl.mockRejectedValue(new Error('daemon down'))
    const speech = useSpeechStore()
    speech.activeSpeechProvider = 'elevenlabs'
    speech.activeSpeechModel = 'eleven_multilingual_v2'

    const out = await speech.speech(instance, 'eleven_multilingual_v2', 'hi', 'voice-1')

    expect(new Uint8Array(out)).toEqual(new Uint8Array([7, 7]))
    expect(h.generateSpeech).toHaveBeenCalledTimes(1)
  })

  it('admission-skip: non-active instance never goes to the daemon', async () => {
    const instance = fakeProvider()
    const speech = useSpeechStore()
    speech.activeSpeechProvider = 'speech-noop'

    const out = await speech.speech(instance, 'm', 'hi', 'voice-1')

    expect(new Uint8Array(out)).toEqual(new Uint8Array([7, 7]))
    expect(h.synthCalls).toHaveLength(0)
    expect(h.generateSpeech).toHaveBeenCalledTimes(1)
  })

  it('abort-discard: aborted signal rethrows, local synthesis never runs', async () => {
    const instance = fakeProvider()
    installProvider('elevenlabs', instance)
    const controller = new AbortController()
    controller.abort()
    h.synthImpl.mockRejectedValue(new DOMException('Aborted', 'AbortError'))
    const speech = useSpeechStore()
    speech.activeSpeechProvider = 'elevenlabs'
    speech.activeSpeechModel = 'eleven_multilingual_v2'

    await expect(
      speech.speech(instance, 'eleven_multilingual_v2', 'hi', 'voice-1', {}, controller.signal),
    ).rejects.toMatchObject({ name: 'AbortError' })
    expect(h.generateSpeech).not.toHaveBeenCalled()
  })

  it('virtual profile: base provider goes to daemon, effects never forwarded', async () => {
    const baseInstance = fakeProvider()
    installProvider('elevenlabs', baseInstance, { apiKey: 'sk-base' })
    const speech = useSpeechStore()
    speech.savedVoiceProfiles = [{
      id: 'prof-1',
      name: 'Profile One',
      baseProvider: 'elevenlabs',
      baseModel: 'eleven_multilingual_v2',
      baseVoice: 'base-voice',
      effects: { pitch: 1.2, rate: 0.9, volume: 1, asmr: 0, radio: 0, robot: 0, reverb: 0, spatial: 0 },
      ust: { enabled: false },
    } as never]

    const out = await speech.speech(fakeProvider(), 'virtual', 'hi', 'prof-1')

    expect(new Uint8Array(out)).toEqual(new Uint8Array([3, 3, 3]))
    expect(h.synthCalls).toHaveLength(1)
    expect(h.synthCalls[0]).toMatchObject({ providerId: 'elevenlabs', voice: 'base-voice' })
    const config = h.synthCalls[0].config as Record<string, unknown>
    expect(config).not.toHaveProperty('effects')
    expect(config).not.toHaveProperty('asmr')
    expect(config).not.toHaveProperty('pitch')
    expect(h.generateSpeech).not.toHaveBeenCalled()
  })
})
