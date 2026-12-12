import { describe, expect, it, vi } from 'vitest'

import { generateNarrativeViaDaemon } from './daemon-dating-narrative'

/**
 * The daemon dating-narrative seam (`dating_sim.generate_narrative`):
 * context-only payload pinning (no credentials ever leave the renderer),
 * reply normalization, and fall-through throws. Transport is injected per
 * call (the `daemon-llm.test.ts` pattern).
 */

function transport(actions: Array<{ action: string, payload: Record<string, unknown> }>, reply: Record<string, unknown>) {
  return vi.fn(async (action: string, payload: Record<string, unknown> = {}) => {
    actions.push({ action, payload })
    return reply
  })
}

describe('generateNarrativeViaDaemon', () => {
  it('daemon-first: forwards context + metrics, normalizes reply', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, {
      subtitle: 'She smiles.',
      choices: ['Ask about her day', 'Offer tea'],
      providerId: 'openai',
      model: 'gpt-4o-mini',
    })

    const result = await generateNarrativeViaDaemon({
      context: 'User: hi\nCompanion: hello',
      characterId: 'c1',
      mood: 42,
      intimacy: 10,
      hasDaemon: () => true,
      daemonRequest: daemonRequest as never,
    })

    expect(result).toEqual({
      subtitle: 'She smiles.',
      choices: ['Ask about her day', 'Offer tea'],
      providerId: 'openai',
      model: 'gpt-4o-mini',
    })
    expect(actions.map(a => a.action)).toEqual(['dating_sim.generate_narrative'])
    expect(actions[0].payload).toEqual({
      context: 'User: hi\nCompanion: hello',
      characterId: 'c1',
      mood: 42,
      intimacy: 10,
    })
    expect(actions[0].payload).not.toHaveProperty('apiKey')
    expect(actions[0].payload).not.toHaveProperty('baseUrl')
  })

  it('trims choices to four and drops empty entries', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, {
      subtitle: 'Hi',
      choices: ['a', '', 'b', 'c', 'd', 'e'],
      providerId: 'openai',
      model: 'gpt-4o-mini',
    })

    const result = await generateNarrativeViaDaemon({
      context: 'ctx',
      hasDaemon: () => true,
      daemonRequest: daemonRequest as never,
    })

    expect(result.choices).toEqual(['a', 'b', 'c', 'd'])
  })

  it('no daemon: throws without any RPC (caller falls back locally)', async () => {
    const daemonRequest = vi.fn(async () => ({}))

    await expect(generateNarrativeViaDaemon({
      context: 'ctx',
      hasDaemon: () => false,
      daemonRequest: daemonRequest as never,
    })).rejects.toThrow('daemon unavailable')
    expect(daemonRequest).not.toHaveBeenCalled()
  })

  it('transport failure throws (caller falls back locally)', async () => {
    await expect(generateNarrativeViaDaemon({
      context: 'ctx',
      hasDaemon: () => true,
      daemonRequest: async () => {
        throw new Error('socket closed')
      },
    })).rejects.toThrow('socket closed')
  })

  it('malformed reply throws (caller falls back locally)', async () => {
    const actions: Array<{ action: string, payload: Record<string, unknown> }> = []
    const daemonRequest = transport(actions, { subtitle: '', choices: [] })

    await expect(generateNarrativeViaDaemon({
      context: 'ctx',
      hasDaemon: () => true,
      daemonRequest: daemonRequest as never,
    })).rejects.toThrow('empty reply')
  })

  it('abort-discard: aborted before the RPC throws AbortError, no call', async () => {
    const daemonRequest = vi.fn(async () => ({}))
    const signal = AbortSignal.abort()

    await expect(generateNarrativeViaDaemon({
      context: 'ctx',
      signal,
      hasDaemon: () => true,
      daemonRequest: daemonRequest as never,
    })).rejects.toThrow('Aborted')
    expect(daemonRequest).not.toHaveBeenCalled()
  })
})
