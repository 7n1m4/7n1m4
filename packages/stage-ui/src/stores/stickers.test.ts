import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { daemonRequest } from '../composables/daemon-rpc'
import { useStickersStore } from './stickers'

vi.mock('./modules/airi-card', () => ({
  useAiriCardStore: () => ({
    activeCardId: 'default',
    activeCard: {
      extensions: {
        airi: {
          stickers: {},
        },
      },
    },
  }),
}))

// In-memory localforage so addSticker/updateSticker round-trip Blobs in Node.
const mockStickerDb = new Map<string, any>()
vi.mock('localforage', () => ({
  default: {
    getItem: vi.fn(async (key: string) => mockStickerDb.get(key) ?? null),
    setItem: vi.fn(async (key: string, value: any) => {
      mockStickerDb.set(key, value)
      return value
    }),
    removeItem: vi.fn(async (key: string) => {
      mockStickerDb.delete(key)
    }),
  },
}))

// Daemon RPC seam: backed by an in-memory map so addSticker/updateSticker
// mirror writes are observable, and getStickerUrl can serve daemon-only rows.
const daemonState = vi.hoisted(() => ({
  enabled: false,
  rows: new Map<string, { name: string, dataB64: string, label?: unknown, characterId?: unknown, mimeType?: unknown }>(),
  calls: [] as Array<{ action: string, payload: Record<string, unknown> }>,
}))
vi.mock('../composables/daemon-rpc', () => ({
  hasDaemon: () => daemonState.enabled,
  daemonRequest: vi.fn(async (action: string, payload: Record<string, unknown> = {}) => {
    daemonState.calls.push({ action, payload })
    if (action === 'stickers.put') {
      daemonState.rows.set(String(payload.id), {
        name: String(payload.name ?? ''),
        dataB64: String(payload.dataB64 ?? ''),
        label: payload.label,
        characterId: payload.characterId,
        mimeType: payload.mimeType,
      })
      return { ok: true, sticker: { id: payload.id } }
    }
    if (action === 'stickers.list') {
      return {
        stickers: [...daemonState.rows.entries()].map(([id, row]) => ({
          id,
          name: row.name,
          label: row.label ?? null,
          characterId: row.characterId ?? null,
          mimeType: row.mimeType ?? null,
          createdAt: 1000,
          updatedAt: 2000,
        })),
      }
    }
    if (action === 'stickers.get') {
      const row = daemonState.rows.get(String(payload.id))
      if (!row)
        throw new Error('unknown sticker id')
      return { id: payload.id, name: row.name, dataB64: row.dataB64 }
    }
    if (action === 'stickers.delete') {
      return { deleted: daemonState.rows.delete(String(payload.id)) }
    }
    throw new Error(`unexpected daemon action ${action}`)
  }),
}))

function resetDaemon() {
  daemonState.enabled = false
  daemonState.rows.clear()
  daemonState.calls.length = 0
}

// Stub the worker adapter: no WebGPU/worker in unit tests.
const processImageMock = vi.fn(async (image: { width: number, height: number }) => ({
  data: new Uint8ClampedArray(image.width * image.height * 4),
  width: image.width,
  height: image.height,
}))
type AdapterState = 'idle' | 'loading' | 'ready' | 'processing' | 'error' | 'terminated'
const createdAdapters: Array<{ terminate: ReturnType<typeof vi.fn>, state: AdapterState }> = []
let mockAdapterState: AdapterState = 'ready'
vi.mock('../libs/inference/adapters/background-removal', () => ({
  createBackgroundRemovalAdapter: vi.fn(() => {
    const adapter = {
      load: vi.fn(async () => {}),
      processImage: processImageMock,
      terminate: vi.fn(),
      get state(): AdapterState { return mockAdapterState },
      deviceLossCount: 0,
    }
    createdAdapters.push(adapter)
    return adapter
  }),
}))

// Stub DOM image conversion (createImageBitmap/canvas unavailable in Node).
vi.mock('../libs/stickers/image-convert', () => ({
  blobToImageData: vi.fn(async (_blob: Blob) => ({
    data: new Uint8ClampedArray([255, 0, 0, 255]),
    width: 1,
    height: 1,
  })),
  imageDataToPngBlob: vi.fn(async (_image: unknown) => new Blob(['cutout'], { type: 'image/png' })),
  applyAlphaMask: vi.fn((source: any) => source),
}))

describe('useStickersStore - resolveStickerId', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
  })

  it('resolves exact match', () => {
    const store = useStickersStore()
    expect(store.resolveStickerId('airi-happy')).toBe('airi-happy')
    expect(store.resolveStickerId('lupin-warm-smile')).toBe('lupin-warm-smile')
  })

  it('resolves case and underscore/hyphen/space normalization', () => {
    const store = useStickersStore()
    expect(store.resolveStickerId('airi_happy')).toBe('airi-happy')
    expect(store.resolveStickerId('Airi Happy')).toBe('airi-happy')
    expect(store.resolveStickerId('LUPIN_WARM_SMILE')).toBe('lupin-warm-smile')
    expect(store.resolveStickerId('lupin cheer')).toBe('lupin-cheer')
  })

  it('resolves custom stickers with space-delimited names and character prefix', () => {
    const store = useStickersStore()
    store.libraryMetadata.push({
      id: 'character-smug',
      label: 'Character smug',
      addedAt: Date.now(),
      originalName: 'character-smug.png',
      mimeType: 'image/png',
    })
    store.libraryMetadata.push({
      id: 'character-neko',
      label: 'neko',
      addedAt: Date.now(),
      originalName: 'character-neko.png',
      mimeType: 'image/png',
    })

    // Exact space-separated display name
    expect(store.resolveStickerId('Character smug')).toBe('character-smug')
    expect(store.resolveStickerId('Character neko')).toBe('character-neko')

    // Single-word shorthand with 'character' prefix stripped
    expect(store.resolveStickerId('smug')).toBe('character-smug')
    expect(store.resolveStickerId('neko')).toBe('character-neko')
  })

  it('resolves builtin sticker descriptions', () => {
    const store = useStickersStore()
    expect(store.resolveStickerId('Celebration')).toBe('airi-celebrate')
    expect(store.resolveStickerId('Warm Smile')).toBe('lupin-warm-smile')
  })

  it('resolves token-overlap fuzzy matches with character prefix', () => {
    const store = useStickersStore()
    // arona_warm_smile -> [arona, warm, smile] -> strips known prefixes (none for arona) -> [arona, warm, smile]
    // candidates include lupin-warm-smile ([warm, smile] after stripping 'lupin') -> 2 shared tokens -> matches!
    expect(store.resolveStickerId('arona_warm_smile')).toBe('lupin-warm-smile')
    expect(store.resolveStickerId('arona_cheer')).toBe('lupin-cheer')
    expect(store.resolveStickerId('arona_tired')).toBe('airi-tired')
    expect(store.resolveStickerId('arona-thanks')).toBe('airi-thanks')
  })

  it('returns undefined for empty or non-matching inputs with no overlap', () => {
    const store = useStickersStore()
    expect(store.resolveStickerId('')).toBeUndefined()
    expect(store.resolveStickerId('completely_unrelated_xyz_123')).toBeUndefined()
  })
})

describe('useStickersStore - updateSticker', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    const store = useStickersStore()
    store.libraryMetadata = []
    store.activePlacements = []
  })

  it('updates label without changing ID', async () => {
    const store = useStickersStore()
    store.libraryMetadata.push({
      id: 'custom-smile',
      label: 'Old Label',
      addedAt: Date.now(),
      originalName: 'custom-smile.png',
      mimeType: 'image/png',
    })

    const result = await store.updateSticker('custom-smile', {
      label: 'New Grin Label',
    })

    expect(result).toBe('custom-smile')
    const item = store.libraryMetadata.find(m => m.id === 'custom-smile')
    expect(item?.label).toBe('New Grin Label')
  })

  it('renames sticker ID and updates metadata and active placements', async () => {
    const store = useStickersStore()
    store.libraryMetadata.push({
      id: 'smug',
      label: 'Smug Face',
      addedAt: Date.now(),
      originalName: 'smug.png',
      mimeType: 'image/png',
    })
    store.activePlacements.push({
      instanceId: 'inst-1',
      stickerId: 'smug',
      x: 100,
      y: 100,
      rotation: 0,
      scale: 1,
      createdAt: Date.now(),
    })

    const result = await store.updateSticker('smug', {
      id: 'character-smug',
      label: 'Smug Smirk',
    })

    expect(result).toBe('character-smug')
    expect(store.libraryMetadata.find(m => m.id === 'smug')).toBeUndefined()
    const item = store.libraryMetadata.find(m => m.id === 'character-smug')
    expect(item?.label).toBe('Smug Smirk')
    expect(store.activePlacements[0].stickerId).toBe('character-smug')
  })
})

describe('useStickersStore - background removal', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    mockStickerDb.clear()
    processImageMock.mockClear()
    createdAdapters.length = 0
    mockAdapterState = 'ready'
    const store = useStickersStore()
    store.libraryMetadata = []
  })

  async function seedSticker() {
    const store = useStickersStore()
    const id = await store.addSticker(new Blob(['opaque'], { type: 'image/jpeg' }), 'mug')
    return { store, id }
  }

  it('replaces the stored blob with a transparent PNG and keeps a revert backup', async () => {
    const { store, id } = await seedSticker()
    expect(store.hasTransparencyBackup(id)).toBe(false)

    await store.makeTransparent(id)

    expect(processImageMock).toHaveBeenCalledTimes(1)
    expect(store.hasTransparencyBackup(id)).toBe(true)
    const meta = store.libraryMetadata.find(m => m.id === id)
    expect(meta?.mimeType).toBe('image/png')
  })

  it('reverts to the original blob and clears the backup', async () => {
    const { store, id } = await seedSticker()
    await store.makeTransparent(id)
    expect(await store.revertTransparency(id)).toBe(true)
    expect(store.hasTransparencyBackup(id)).toBe(false)
    expect(await store.revertTransparency(id)).toBe(false)
  })

  it('throws when no sticker data is stored', async () => {
    const store = useStickersStore()
    await expect(store.makeTransparent('missing')).rejects.toThrow('No sticker data')
  })

  it('removeImageBackground returns a PNG blob without touching the library', async () => {
    const store = useStickersStore()
    const out = await store.removeImageBackground(new Blob(['raw'], { type: 'image/jpeg' }))
    expect(out).toBeInstanceOf(Blob)
    expect(out.type).toBe('image/png')
    expect(store.libraryMetadata).toHaveLength(0)
    expect(processImageMock).toHaveBeenCalledTimes(1)
  })

  it('rebuilds the adapter when the previous one died without a model', async () => {
    const { store, id } = await seedSticker()
    await store.makeTransparent(id)
    expect(createdAdapters).toHaveLength(1)

    // Simulate host restart/teardown: fresh worker, no model loaded.
    mockAdapterState = 'idle'
    await store.makeTransparent(id)

    // Dead adapter terminated and replaced; original backup preserved.
    expect(createdAdapters).toHaveLength(2)
    expect(createdAdapters[0]!.terminate).toHaveBeenCalled()
    expect(store.hasTransparencyBackup(id)).toBe(true)
  })

  it('reuses the ready adapter across calls', async () => {
    const { store, id } = await seedSticker()
    await store.makeTransparent(id)
    await store.makeTransparent(id)
    expect(createdAdapters).toHaveLength(1)
  })
})

describe('useStickersStore - daemon mirror', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    mockStickerDb.clear()
    resetDaemon()
    const store = useStickersStore()
    store.libraryMetadata = []
    store.activePlacements = []
  })

  it('mirrors addSticker to stickers.put with label/characterId/mimeType when a daemon backs the stage', async () => {
    daemonState.enabled = true
    const store = useStickersStore()

    const id = await store.addSticker(new Blob(['opaque'], { type: 'image/png' }), 'Mug', 'card-9', 'mug-1')

    expect(id).toBe('mug-1')
    const put = daemonState.calls.find(c => c.action === 'stickers.put')
    expect(put?.payload).toMatchObject({ id: 'mug-1', name: 'Mug', label: 'Mug', characterId: 'card-9', mimeType: 'image/png' })
    expect(typeof put?.payload.dataB64).toBe('string')
    expect(put?.payload.dataB64).not.toBe('')
  })

  it('keeps the local write and skips the daemon entirely when no daemon backs the stage', async () => {
    const store = useStickersStore()

    const id = await store.addSticker(new Blob(['opaque'], { type: 'image/png' }), 'Solo', 'card-9', 'solo-1')

    expect(id).toBe('solo-1')
    expect(store.libraryMetadata.find(m => m.id === 'solo-1')?.label).toBe('Solo')
    expect(daemonState.calls).toHaveLength(0)
  })

  it('a daemon put failure never fails the local add', async () => {
    daemonState.enabled = true
    vi.mocked(daemonRequest).mockRejectedValueOnce(new Error('daemon down'))
    const store = useStickersStore()

    const id = await store.addSticker(new Blob(['opaque'], { type: 'image/png' }), 'Fragile', 'card-9', 'fragile-1')

    expect(id).toBe('fragile-1')
    expect(store.libraryMetadata.find(m => m.id === 'fragile-1')?.label).toBe('Fragile')
  })

  it('mirrors a file update to stickers.put under the same id', async () => {
    daemonState.enabled = true
    const store = useStickersStore()
    await store.addSticker(new Blob(['v1'], { type: 'image/png' }), 'V1', 'card-9', 'upd-1')
    daemonState.calls.length = 0

    await store.updateSticker('upd-1', { file: new Blob(['v2'], { type: 'image/png' }), mimeType: 'image/png' })

    const put = daemonState.calls.find(c => c.action === 'stickers.put')
    expect(put?.payload).toMatchObject({ id: 'upd-1', mimeType: 'image/png' })
  })

  it('mirrors a rename to stickers.put under the new id and deletes the old daemon row', async () => {
    daemonState.enabled = true
    const store = useStickersStore()
    await store.addSticker(new Blob(['v1'], { type: 'image/png' }), 'Old', 'card-9', 'old-1')
    daemonState.calls.length = 0

    await store.updateSticker('old-1', { id: 'new-1', label: 'New' })

    expect(daemonState.rows.has('old-1')).toBe(false)
    expect(daemonState.rows.has('new-1')).toBe(true)
    expect(daemonState.calls.map(c => c.action)).toEqual(['stickers.put', 'stickers.delete'])
  })

  it('mirrors deleteSticker to stickers.delete', async () => {
    daemonState.enabled = true
    const store = useStickersStore()
    await store.addSticker(new Blob(['v1'], { type: 'image/png' }), 'Gone', 'card-9', 'gone-1')
    daemonState.calls.length = 0

    await store.deleteSticker('gone-1')

    expect(daemonState.rows.has('gone-1')).toBe(false)
    expect(daemonState.calls.map(c => c.action)).toEqual(['stickers.delete'])
  })

  it('getStickerUrl serves a daemon-only sticker through stickers.get', async () => {
    daemonState.enabled = true
    const bytes = new Uint8Array([137, 80, 78, 71])
    daemonState.rows.set('daemon-only', {
      name: 'Daemon Only',
      dataB64: btoa(String.fromCharCode(...bytes)),
    })
    const createObjectURL = vi.fn(() => 'blob:daemon')
    const original = URL.createObjectURL
    URL.createObjectURL = createObjectURL
    try {
      const store = useStickersStore()

      const url = await store.getStickerUrl('daemon-only')

      expect(url).toBe('blob:daemon')
      expect(createObjectURL).toHaveBeenCalledTimes(1)
      expect(daemonState.calls.map(c => c.action)).toContain('stickers.get')
    }
    finally {
      URL.createObjectURL = original
    }
  })

  it('getStickerUrl falls through to undefined when the daemon has no row', async () => {
    daemonState.enabled = true
    const store = useStickersStore()

    expect(await store.getStickerUrl('nowhere')).toBeUndefined()
    expect(daemonState.calls.map(c => c.action)).toEqual(['stickers.get'])
  })

  it('refreshDaemonLibrary adopts daemon-only rows with persisted label/character/mime', async () => {
    daemonState.enabled = true
    daemonState.rows.set('remote-1', {
      name: 'Remote',
      dataB64: 'eA==',
      label: 'Remote Cat',
      characterId: 'default',
      mimeType: 'image/webp',
    })
    const store = useStickersStore()

    await store.refreshDaemonLibrary()

    const adopted = store.libraryMetadata.find(m => m.id === 'remote-1')
    expect(adopted).toMatchObject({ label: 'Remote Cat', characterId: 'default', mimeType: 'image/webp', addedAt: 2000 })
    expect(store.currentLibrary.map(m => m.id)).toContain('remote-1')
    expect(store.resolveStickerId('Remote Cat')).toBe('remote-1')
    expect(daemonState.calls.map(c => c.action)).toContain('stickers.list')
  })

  it('refreshDaemonLibrary keeps the local row on id clash (local wins)', async () => {
    daemonState.enabled = true
    const store = useStickersStore()
    store.libraryMetadata.push({
      id: 'clash-1',
      label: 'Local',
      addedAt: 1,
      originalName: 'local.png',
      mimeType: 'image/png',
      characterId: 'default',
    })
    daemonState.rows.set('clash-1', {
      name: 'Remote',
      dataB64: 'eA==',
      label: 'Remote',
      characterId: 'other',
      mimeType: 'image/gif',
    })

    await store.refreshDaemonLibrary()

    expect(store.libraryMetadata.filter(m => m.id === 'clash-1')).toHaveLength(1)
    expect(store.libraryMetadata.find(m => m.id === 'clash-1')).toMatchObject({ label: 'Local', characterId: 'default', mimeType: 'image/png' })
  })

  it('refreshDaemonLibrary keeps local rows when stickers.list fails', async () => {
    daemonState.enabled = true
    vi.mocked(daemonRequest).mockRejectedValueOnce(new Error('daemon down'))
    const store = useStickersStore()
    store.libraryMetadata.push({
      id: 'keep-1',
      label: 'Keep',
      addedAt: 1,
      originalName: 'keep.png',
      mimeType: 'image/png',
    })

    await store.refreshDaemonLibrary()

    expect(store.libraryMetadata.map(m => m.id)).toEqual(['keep-1'])
  })

  it('refreshDaemonLibrary is a no-op when no daemon backs the stage', async () => {
    const store = useStickersStore()

    await store.refreshDaemonLibrary()

    expect(store.libraryMetadata).toEqual([])
    expect(daemonState.calls).toHaveLength(0)
  })
})
