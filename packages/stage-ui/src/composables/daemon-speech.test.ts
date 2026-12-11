import { describe, expect, it, vi } from 'vitest'

import { synthesizeViaDaemon } from './daemon-speech'

/**
 * The daemon speech seam (`speech.synthesize`): admission pre-check,
 * pinned snake_case payload, base64 decode, abort discard. The transport
 * is injected per call (the `daemon-legs.test.ts` pattern), so only the
 * gating and payload rules run here.
 */

function b64(bytes: number[]): string {
  return btoa(String.fromCharCode(...bytes))
}

function transport(actions: Array<{ action: string, payload: Record<string, unknown> }>, reply: Record<string, unknown>) {
  return vi.fn(async (action: string, payload: Record<string, unknown> = {}) => {
    actions.push({ action, payload })
    if (action === 'providers.capabilities')
      return reply.capabilities ?? { speechSynthesize: true }
    return reply.synth ?? { audio: b64([1, 2, 3]) }
  })
}

describe('synthesizeViaDaemon', () => {
  it('daemon-first: decodes admitted audio and forwards snake_case payload', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, {})

    const buffer = await synthesizeViaDaemon({
      providerId: 'elevenlabs',
      model: 'eleven_multilingual_v2',
      input: 'hello',
      voice: 'voice-1',
      config: { apiKey: 'sk-test', baseUrl: 'https://api.elevenlabs.io', speed: 1.1 },
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })

    expect(new Uint8Array(buffer)).toEqual(new Uint8Array([1, 2, 3]))
    expect(actions.map(a => a.action)).toEqual(['providers.capabilities', 'speech.synthesize'])
    expect(actions[1].payload).toEqual({
      provider_id: 'elevenlabs',
      text: 'hello',
      voice: 'voice-1',
      model: 'eleven_multilingual_v2',
      api_key: 'sk-test',
      base_url: 'https://api.elevenlabs.io',
      speed: 1.1,
    })
    expect(actions[1].payload).not.toHaveProperty('response_format')
    expect(actions[1].payload).not.toHaveProperty('extra')
  })

  it('admission-skip: speechSynthesize false never reaches speech.synthesize', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, { capabilities: { speechSynthesize: false } })

    await expect(synthesizeViaDaemon({
      providerId: 'some-local-provider',
      input: 'hello',
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })).rejects.toThrow(/not admitted/)

    expect(actions.map(a => a.action)).toEqual(['providers.capabilities'])
  })

  it('WASM trio always local: skips without any RPC', async () => {
    const daemonRequest = vi.fn(async () => ({ speechSynthesize: true }))

    for (const providerId of ['moss-nano-local', 'pocket-tts-local', 'ming3-local']) {
      await expect(synthesizeViaDaemon({
        providerId,
        input: 'hello',
        daemonRequest: daemonRequest as never,
        hasDaemon: () => true,
      })).rejects.toThrow(/local provider/)
    }
    expect(daemonRequest).not.toHaveBeenCalled()
  })

  it('no daemon: throws without any RPC', async () => {
    const daemonRequest = vi.fn(async () => ({}))

    await expect(synthesizeViaDaemon({
      providerId: 'elevenlabs',
      input: 'hello',
      daemonRequest: daemonRequest as never,
      hasDaemon: () => false,
    })).rejects.toThrow(/daemon unavailable/)
    expect(daemonRequest).not.toHaveBeenCalled()
  })

  it('abort-discard: aborted before the RPC throws AbortError, no synthesis', async () => {
    const daemonRequest = vi.fn(async () => ({ audio: b64([9]) }))
    const controller = new AbortController()
    controller.abort()

    await expect(synthesizeViaDaemon({
      providerId: 'elevenlabs',
      input: 'hello',
      signal: controller.signal,
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })).rejects.toMatchObject({ name: 'AbortError' })
    expect(daemonRequest).not.toHaveBeenCalled()
  })

  it('abort-discard: aborted after the reply discards late audio', async () => {
    const controller = new AbortController()
    const daemonRequest = vi.fn(async (action: string) => {
      if (action === 'providers.capabilities')
        return { speechSynthesize: true }
      controller.abort()
      return { audio: b64([9, 9, 9]) }
    })

    await expect(synthesizeViaDaemon({
      providerId: 'elevenlabs',
      input: 'hello',
      signal: controller.signal,
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })).rejects.toMatchObject({ name: 'AbortError' })
  })

  it('empty audio reply throws (caller falls back locally)', async () => {
    const daemonRequest = vi.fn(async (action: string) =>
      action === 'providers.capabilities' ? { speechSynthesize: true } : { audio: '' })

    await expect(synthesizeViaDaemon({
      providerId: 'elevenlabs',
      input: 'hello',
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })).rejects.toThrow(/empty audio/)
  })

  it('capabilities miss does not block: synth still attempted', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = vi.fn(async (action: string, payload: Record<string, unknown> = {}) => {
      actions.push({ action, payload })
      if (action === 'providers.capabilities')
        throw new Error('unknown providerId')
      return { audio: b64([4, 5]) }
    })

    const buffer = await synthesizeViaDaemon({
      providerId: 'elevenlabs',
      input: 'hello',
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })

    expect(new Uint8Array(buffer)).toEqual(new Uint8Array([4, 5]))
    expect(actions.map(a => a.action)).toEqual(['providers.capabilities', 'speech.synthesize'])
  })
})
