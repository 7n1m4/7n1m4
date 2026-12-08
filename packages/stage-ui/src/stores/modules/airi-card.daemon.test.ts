// @vitest-environment jsdom
import type { AiriCard } from './airi-card'

import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useAiriCardStore } from './airi-card'

vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (k: string) => k }) }))
vi.mock('../dating-sim', () => ({ useDatingSimStore: () => ({ enabled: true, activeStoryline: { premise: 'p', appearances: 'a', scene: 's' }, customPremise: 'cp' }) }))

const h = vi.hoisted(() => ({
  daemonRequest: vi.fn(async (_action: string, _payload: unknown) => ({})),
}))

vi.mock('../../composables/daemon-rpc', () => ({
  hasDaemon: () => true,
  daemonRequest: h.daemonRequest,
}))

function readName(payload: unknown): string {
  if (payload && typeof payload === 'object' && 'name' in payload) {
    const candidate = (payload as { name?: unknown }).name
    if (typeof candidate === 'string')
      return candidate
  }
  return ''
}

describe('airi-card daemon seam', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    if (typeof localStorage !== 'undefined')
      localStorage.clear()
    vi.restoreAllMocks()
    h.daemonRequest.mockImplementation(async (action: string, payload: unknown) => {
      if (action === 'cards.create')
        return { id: 'daemon-id', name: readName(payload) }
      if (action === 'cards.update')
        return { updated: true }
      if (action === 'cards.delete')
        return { deleted: true }
      return {}
    })
    globalThis.fetch = (async () => ({ ok: true, blob: async () => new Blob(['x']) })) as unknown as typeof fetch
  })

  it('create reconciles daemon id', async () => {
    const store = useAiriCardStore()
    await store.loadCards()
    const id = await store.addCard({ name: 'x' } as unknown as AiriCard)
    expect(id).toBe('daemon-id')
    expect(h.daemonRequest).toHaveBeenCalledWith('cards.create', expect.objectContaining({ name: 'x' }))
  })

  it('update calls daemon', async () => {
    const store = useAiriCardStore()
    await store.loadCards()
    const id = await store.addCard({ name: 'x' } as unknown as AiriCard)
    await store.updateCard(id, { name: 'Renamed' })
    expect(h.daemonRequest).toHaveBeenCalledWith('cards.update', expect.objectContaining({ id: 'daemon-id' }))
  })

  it('remove calls daemon', async () => {
    const store = useAiriCardStore()
    await store.loadCards()
    const id = await store.addCard({ name: 'x' } as unknown as AiriCard)
    await store.removeCard(id)
    expect(h.daemonRequest).toHaveBeenCalledWith('cards.delete', expect.objectContaining({ id: 'daemon-id' }))
  })
})