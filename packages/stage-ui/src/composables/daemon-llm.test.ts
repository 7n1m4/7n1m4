import { describe, expect, it, vi } from 'vitest'

import { completeViaDaemon } from './daemon-llm'

/**
 * The daemon LLM seam (`llm.complete`): daemon-first payload pinning,
 * hint-only forwarding (no credentials ever leave the renderer), reply
 * normalization, and fall-through throws. Transport is injected per call
 * (the `daemon-speech.test.ts` pattern).
 */

function transport(actions: Array<{ action: string, payload: Record<string, unknown> }>, reply: Record<string, unknown>) {
  return vi.fn(async (action: string, payload: Record<string, unknown> = {}) => {
    actions.push({ action, payload })
    return reply
  })
}

describe('completeViaDaemon', () => {
  it('daemon-first: forwards hints + messages, normalizes reply', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, {
      text: 'hello',
      providerId: 'openai',
      model: 'gpt-4o-mini',
      finishReason: 'stop',
    })

    const result = await completeViaDaemon({
      messages: [{ role: 'user', content: 'hi' }],
      providerId: 'openai',
      model: 'gpt-4o-mini',
      responseFormat: 'json',
      temperature: 0.2,
      maxTokens: 512,
      timeoutMs: 15_000,
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })

    expect(result).toEqual({
      text: 'hello',
      providerId: 'openai',
      model: 'gpt-4o-mini',
      finishReason: 'stop',
    })
    expect(actions.map(a => a.action)).toEqual(['llm.complete'])
    expect(actions[0].payload).toEqual({
      messages: [{ role: 'user', content: 'hi' }],
      providerId: 'openai',
      model: 'gpt-4o-mini',
      responseFormat: 'json',
      temperature: 0.2,
      maxTokens: 512,
      timeoutMs: 15_000,
    })
    expect(actions[0].payload).not.toHaveProperty('apiKey')
    expect(actions[0].payload).not.toHaveProperty('baseUrl')
  })

  it('json reply carries the parsed object through', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, {
      text: '{"ok":true}',
      json: { ok: true },
      providerId: 'openai',
      model: 'gpt-4o-mini',
    })

    const result = await completeViaDaemon({
      messages: [{ role: 'user', content: 'hi' }],
      schema: { type: 'object' },
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })

    expect(result.json).toEqual({ ok: true })
    expect(actions[0].payload.schema).toEqual({ type: 'object' })
  })

  it('no daemon: throws without any RPC (caller falls back locally)', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, {})

    await expect(completeViaDaemon({
      messages: [{ role: 'user', content: 'hi' }],
      daemonRequest: daemonRequest as never,
      hasDaemon: () => false,
    })).rejects.toThrow('daemon unavailable')
    expect(actions).toEqual([])
  })

  it('transport failure throws (caller falls back locally)', async () => {
    const daemonRequest = vi.fn(async () => {
      throw new Error('daemon rpc timed out: llm.complete')
    })

    await expect(completeViaDaemon({
      messages: [{ role: 'user', content: 'hi' }],
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })).rejects.toThrow('timed out')
  })

  it('abort-discard: aborted before the RPC throws AbortError, no call', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, { text: 'late' })
    const controller = new AbortController()
    controller.abort()

    await expect(completeViaDaemon({
      messages: [{ role: 'user', content: 'hi' }],
      signal: controller.signal,
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })).rejects.toMatchObject({ name: 'AbortError' })
    expect(actions).toEqual([])
  })

  it('empty reply throws (caller falls back locally)', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, {})

    await expect(completeViaDaemon({
      messages: [{ role: 'user', content: 'hi' }],
      daemonRequest: daemonRequest as never,
      hasDaemon: () => true,
    })).rejects.toThrow('empty reply')
  })
})
