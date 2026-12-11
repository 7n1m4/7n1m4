import { describe, expect, it, vi } from 'vitest'

import { applyDaemonRegistryFeed, convertRegistryRowToMetadata } from './converters'

function meta(id: string) {
  return {
    id,
    category: 'chat' as const,
    tasks: ['chat'],
    nameKey: id,
    name: `local-${id}`,
    descriptionKey: id,
    description: 'd',
    createProvider: () => ({}) as never,
    capabilities: {},
    validators: { validateProviderConfig: () => ({ errors: [], reason: '', valid: true }) },
    defaultOptions: () => ({ model: 'local-model' }),
  }
}

describe('convertRegistryRowToMetadata', () => {
  it('maps a daemon row, nulls malformed rows, defaults unknown category to chat', () => {
    expect(convertRegistryRowToMetadata({ id: 'x', label: 'X', category: 'speech', baseUrl: 'https://x' }))
      .toMatchObject({ id: 'x', name: 'X', category: 'speech', baseUrl: 'https://x' })
    expect(convertRegistryRowToMetadata({ label: 'no-id' })).toBeNull()
    expect(convertRegistryRowToMetadata({ id: 'y', category: 'bogus' })).toMatchObject({ id: 'y', category: 'chat' })
    expect(convertRegistryRowToMetadata({ id: 'z', deployment: 'local', pricing: 'free' })).toMatchObject({ deployment: 'local', pricing: 'free' })
    expect(convertRegistryRowToMetadata({ id: 'w', deployment: 'other', pricing: 'cheap' })).not.toHaveProperty('deployment')
    expect(convertRegistryRowToMetadata({ id: 'w', deployment: 'other', pricing: 'cheap' })).not.toHaveProperty('pricing')
  })
})

describe('applyDaemonRegistryFeed', () => {
  it('daemon-first overlay by id; daemon-only ids skipped; local factory kept', async () => {
    const feed = {
      openai: meta('openai'),
    }
    const request = vi.fn(async () => ({
      version: 1,
      providers: [
        { id: 'openai', label: 'Daemon OpenAI', category: 'chat', baseUrl: 'https://daemon.example/v1/' },
        { id: 'daemon-only', label: 'Ghost', category: 'chat' },
      ],
    }))
    const next = await applyDaemonRegistryFeed(feed, { daemonRequest: request as never, hasDaemon: () => true })
    expect(next.openai.name).toBe('Daemon OpenAI')
    expect(next.openai.category).toBe('chat')
    expect(next.openai.defaultOptions?.().baseUrl).toBe('https://daemon.example/v1/')
    expect(next.openai.defaultOptions?.().model).toBe('local-model')
    expect(next['daemon-only']).toBeUndefined()
  })

  it('overlays daemon deployment/pricing when present; local entry untouched when absent', async () => {
    const feed = { openai: meta('openai') }
    const withFields = await applyDaemonRegistryFeed(feed, {
      daemonRequest: vi.fn(async () => ({
        version: 1,
        providers: [{ id: 'openai', label: 'Daemon OpenAI', category: 'chat', deployment: 'local', pricing: 'free' }],
      })) as never,
      hasDaemon: () => true,
    })
    expect(withFields.openai.deployment).toBe('local')
    expect(withFields.openai.pricing).toBe('free')
    const bare = await applyDaemonRegistryFeed(feed, {
      daemonRequest: vi.fn(async () => ({
        version: 1,
        providers: [{ id: 'openai', label: 'Daemon OpenAI', category: 'chat' }],
      })) as never,
      hasDaemon: () => true,
    })
    expect(bare.openai.deployment).toBeUndefined()
    expect(bare.openai.pricing).toBeUndefined()
  })

  it('daemon-down and daemon error return the local registry untouched', async () => {
    const feed = { openai: meta('openai') }
    const down = await applyDaemonRegistryFeed(feed, { hasDaemon: () => false })
    expect(down).toBe(feed)
    const boom = await applyDaemonRegistryFeed(feed, {
      daemonRequest: vi.fn(async () => { throw new Error('down') }) as never,
      hasDaemon: () => true,
    })
    expect(boom).toBe(feed)
  })
})
