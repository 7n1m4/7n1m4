import { describe, expect, it, vi } from 'vitest'

import { describeViaDaemon } from './daemon-vision'

/**
 * The daemon vision seam (`vision.describe`): daemon-first payload pinning,
 * hint-only forwarding (no credentials ever leave the renderer), reply
 * normalization, and fall-through throws. Transport is injected per call
 * (the `daemon-llm.test.ts` pattern).
 */

function transport(actions: Array<{ action: string, payload: Record<string, unknown> }>, reply: Record<string, unknown>) {
  return vi.fn(async (action: string, payload: Record<string, unknown> = {}) => {
    actions.push({ action, payload })
    return reply
  })
}

describe('describeViaDaemon', () => {
  it('daemon-first: forwards hints + image, normalizes reply', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, {
      caption: 'a cat on a mat',
      providerId: 'openai',
      model: 'gpt-4o-mini',
      finishReason: 'stop',
    })

    const result = await describeViaDaemon({
      imageB64: 'aGVsbG8=',
      mimeType: 'image/png',
      prompt: 'Describe it',
      providerId: 'openai',
      model: 'gpt-4o-mini',
      timeoutMs: 15_000,
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })

    expect(result).toEqual({
      caption: 'a cat on a mat',
      providerId: 'openai',
      model: 'gpt-4o-mini',
      finishReason: 'stop',
    })
    expect(actions.map(a => a.action)).toEqual(['vision.describe'])
    expect(actions[0].payload).toEqual({
      imageB64: 'aGVsbG8=',
      mimeType: 'image/png',
      prompt: 'Describe it',
      providerId: 'openai',
      model: 'gpt-4o-mini',
      timeoutMs: 15_000,
    })
    expect(actions[0].payload).not.toHaveProperty('apiKey')
    expect(actions[0].payload).not.toHaveProperty('baseUrl')
  })

  it('minimal request omits optional hints', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, {
      caption: 'ok',
      providerId: 'openai',
      model: 'gpt-4o-mini',
    })

    await describeViaDaemon({
      imageB64: 'aGVsbG8=',
      mimeType: 'image/jpeg',
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })

    expect(actions[0].payload).toEqual({
      imageB64: 'aGVsbG8=',
      mimeType: 'image/jpeg',
    })
  })

  it('no daemon: throws without any RPC (caller falls back locally)', async () => {
    const daemonRequest = vi.fn(async () => ({}))
    await expect(describeViaDaemon({
      imageB64: 'aGVsbG8=',
      mimeType: 'image/png',
      daemonRequest: daemonRequest as never,
      hasDaemon: () => false,
    })).rejects.toThrow('daemon unavailable')
    expect(daemonRequest).not.toHaveBeenCalled()
  })

  it('transport failure throws (caller falls back locally)', async () => {
    const daemonRequest = vi.fn(async () => {
      throw new Error('boom')
    })
    await expect(describeViaDaemon({
      imageB64: 'aGVsbG8=',
      mimeType: 'image/png',
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })).rejects.toThrow('boom')
  })

  it('empty reply throws (caller falls back locally)', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, { providerId: 'openai', model: 'm' })
    await expect(describeViaDaemon({
      imageB64: 'aGVsbG8=',
      mimeType: 'image/png',
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })).rejects.toThrow('empty reply')
  })

  it('missing image throws before any RPC', async () => {
    const daemonRequest = vi.fn(async () => ({}))
    await expect(describeViaDaemon({
      imageB64: '  ',
      mimeType: 'image/png',
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })).rejects.toThrow('imageB64')
    expect(daemonRequest).not.toHaveBeenCalled()
  })
})
