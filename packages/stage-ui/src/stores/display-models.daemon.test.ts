import type { DisplayModel } from './display-models'

import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { daemonRequest } from '../composables/daemon-rpc'
import { DisplayModelFormat, useDisplayModelsStore } from './display-models'

// ---------------------------------------------------------------------------
// Daemon catalog mirror seams (R-019 + descriptor ext 0e527232).
//
// Binaries stay client-side: localforage holds the model bytes, the daemon
// holds only metadata in the `stage-model` settings catalog. These tests pin
// the mirror contract: daemon-first reads merge by id without `None`
// clobbering richer local rows; writes mirror the full descriptor through
// gated `settings.set`; daemon-down stays local-only and never fails.
// ---------------------------------------------------------------------------

type AnyRecord = Record<string, unknown>

const h = vi.hoisted(() => ({
  enabled: false,
  failList: false,
  failSet: false,
  rows: [] as AnyRecord[],
  calls: [] as Array<{ action: string, payload: AnyRecord }>,
  fora: new Map<string, unknown>(),
  metaCache: null as unknown,
}))

// Local alias used inside the hoisted factory (vi.hoisted runs before imports).
type HoistedRecord = Record<string, unknown>

vi.mock('../composables/daemon-rpc', () => ({
  hasDaemon: () => h.enabled,
  daemonRequest: vi.fn(async (action: string, payload: HoistedRecord = {}) => {
    h.calls.push({ action, payload })
    if (action === 'display-model.list') {
      if (h.failList)
        throw new Error('daemon unreachable')
      return { models: h.rows }
    }
    if (action === 'display-model.resolve') {
      const row = h.rows.find(r => r.id === payload.id)
      if (!row)
        throw new Error(`unknown display model id: ${String(payload.id)}`)
      return row
    }
    if (action === 'settings.set') {
      if (h.failSet)
        throw new Error('daemon down')
      const settings = payload.settings as { catalog?: HoistedRecord[] } | undefined
      h.rows = settings?.catalog ?? []
      return { ok: true }
    }
    throw new Error(`unexpected daemon action: ${action}`)
  }),
}))

vi.mock('localforage', () => ({
  default: {
    keys: vi.fn(async () => [...h.fora.keys()].filter((k: string) => !k.endsWith('-textures'))),
    getItem: vi.fn(async (key: string) => h.fora.get(key) ?? null),
    setItem: vi.fn(async (key: string, value: unknown) => {
      h.fora.set(key, value)
      return value
    }),
    removeItem: vi.fn(async (key: string) => {
      h.fora.delete(key)
    }),
  },
}))

vi.mock('../database/storage', () => ({
  storage: {
    getItemRaw: vi.fn(async (key: string) => {
      if (key === 'local:display-models/metadata-cache')
        return h.metaCache
      return null
    }),
    setItemRaw: vi.fn(async (key: string, value: unknown) => {
      if (key === 'local:display-models/metadata-cache')
        h.metaCache = value
    }),
    removeItem: vi.fn(async () => {}),
  },
}))

vi.mock('@vueuse/core', async (importOriginal) => {
  const actual = await importOriginal() as Record<string, unknown>
  return {
    ...actual,
    useBroadcastChannel: () => ({ data: { value: 0 }, post: vi.fn(), close: vi.fn() }),
  }
})

function resetHarness() {
  h.enabled = false
  h.failList = false
  h.failSet = false
  h.rows = []
  h.calls.length = 0
  h.fora.clear()
  h.metaCache = null
}

function asRecord(value: unknown): AnyRecord {
  return value && typeof value === 'object' ? value as AnyRecord : {}
}

function seedLocalModel(overrides: AnyRecord = {}) {
  const expressionCapabilities = [{ rawKey: 'Joy', label: 'Joy', usable: true }]
  const motionCapabilities = [{ rawKey: 'Wave', label: 'Wave', usable: true }]
  const model: AnyRecord = {
    id: 'display-model-local-1',
    format: 'vrm',
    type: 'file',
    file: new File(['bytes'], 'a.vrm'),
    name: 'Local A',
    importedAt: 1000,
    previewImage: 'data:image/png;base64,local',
    tags: ['local-tag'],
    groups: ['local-group'],
    nsfw: false,
    expressionCapabilities,
    motionCapabilities,
    outfits: [{ id: 'outfit-1', name: 'Casual' }],
    ...overrides,
  }
  h.fora.set(String(model.id), model)
  h.metaCache = [{
    id: model.id,
    format: model.format,
    type: 'file',
    file: undefined,
    name: model.name,
    importedAt: model.importedAt,
    previewImage: model.previewImage,
    tags: model.tags,
    groups: model.groups,
    nsfw: model.nsfw,
    expressionCapabilities: model.expressionCapabilities,
    motionCapabilities: model.motionCapabilities,
    outfits: model.outfits,
  }]
  return model
}

async function flush() {
  // Store init kicks off eager IndexedDB + remote-cache loads; drain the
  // microtask queue so those settle before assertions. No wall-clock wait.
  await Promise.resolve()
  await Promise.resolve()
  await Promise.resolve()
  await Promise.resolve()
}

function catalogFromSetCall(call: { payload: AnyRecord } | undefined): AnyRecord[] {
  const settings = asRecord(call?.payload.settings)
  const catalog = settings.catalog
  return Array.isArray(catalog) ? catalog.map(asRecord) : []
}

beforeEach(() => {
  resetHarness()
  vi.mocked(daemonRequest).mockClear()
  setActivePinia(createPinia())
})

describe('useDisplayModelsStore - daemon catalog mirror', () => {
  it('daemon-first list: present daemon fields win, None metadata keeps local values', async () => {
    h.enabled = true
    seedLocalModel()
    h.rows = [{
      id: 'display-model-local-1',
      name: 'Daemon A',
      format: 'vrm',
      source: 'file',
      file: 'a.vrm',
      url: '',
      // previewImage/tags/expressionCapabilities/outfits omitted (None on the wire)
      expressionCapabilities: null,
      tags: null,
    }]

    const store = useDisplayModelsStore()
    await flush()
    await store.loadDisplayModelsFromIndexedDB()

    const model = store.displayModels.find(m => m.id === 'display-model-local-1') as DisplayModel | undefined
    expect(model?.name).toBe('Daemon A')
    expect(model?.expressionCapabilities).toEqual([{ rawKey: 'Joy', label: 'Joy', usable: true }])
    expect(model?.tags).toEqual(['local-tag'])
    expect(model?.outfits).toEqual([{ id: 'outfit-1', name: 'Casual' }])
    expect(model?.previewImage).toBe('data:image/png;base64,local')
    expect(h.calls.some(c => c.action === 'display-model.list')).toBe(true)
  })

  it('appends daemon-only rows without a local binary leg', async () => {
    h.enabled = true
    seedLocalModel()
    h.rows = [{
      id: 'display-model-daemon-only',
      name: 'Daemon Only',
      format: 'live2d-zip',
      source: 'url',
      file: '',
      url: 'https://example.invalid/model.zip',
      tags: ['daemon'],
      expressionCapabilities: [{ rawKey: 'Smile', label: 'Smile', usable: true }],
    }]

    const store = useDisplayModelsStore()
    await flush()
    await store.loadDisplayModelsFromIndexedDB()

    const model = store.displayModels.find(m => m.id === 'display-model-daemon-only') as DisplayModel | undefined
    expect(model?.name).toBe('Daemon Only')
    expect(model?.type).toBe('url')
    expect(model && 'url' in model ? model.url : undefined).toBe('https://example.invalid/model.zip')
    expect(model?.tags).toEqual(['daemon'])
  })

  it('daemon resolve caps leg serves mirrored capabilities without a binary scan', async () => {
    h.enabled = true
    seedLocalModel({ expressionCapabilities: undefined, motionCapabilities: undefined, outfits: undefined })
    h.metaCache = [{
      id: 'display-model-local-1',
      format: 'vrm',
      type: 'file',
      file: undefined,
      name: 'Local A',
      importedAt: 1000,
    }]
    h.rows = [{
      id: 'display-model-local-1',
      name: 'Local A',
      format: 'vrm',
      source: 'file',
      file: 'a.vrm',
      url: '',
      expressionCapabilities: [{ rawKey: 'Joy', label: 'Joy', usable: true }],
      motionCapabilities: [{ rawKey: 'Wave', label: 'Wave', usable: true }],
    }]

    const store = useDisplayModelsStore()
    await flush()

    const caps = await store.getOrLoadModelCapabilities('display-model-local-1')

    expect(caps.expressionCapabilities).toEqual([{ rawKey: 'Joy', label: 'Joy', usable: true }])
    expect(caps.motionCapabilities).toEqual([{ rawKey: 'Wave', label: 'Wave', usable: true }])
    expect(h.calls.map(c => c.action)).toContain('display-model.resolve')
  })

  it('updateDisplayModelCapabilities mirrors the full descriptor via settings.set', async () => {
    h.enabled = true
    seedLocalModel()
    h.rows = []

    const store = useDisplayModelsStore()
    await flush()
    h.calls.length = 0

    await store.updateDisplayModelCapabilities('display-model-local-1', {
      expressionCapabilities: [{ rawKey: 'Joy', label: 'Joy', usable: true }],
      motionCapabilities: [{ rawKey: 'Wave', label: 'Wave', usable: true }],
      outfits: [{ id: 'outfit-2', name: 'Formal', tag: '', icon: '', meshes: [], defaultEnabled: false }],
    })

    const set = h.calls.find(c => c.action === 'settings.set')
    expect(set?.payload.section).toBe('stage-model')
    const catalog = catalogFromSetCall(set)
    const row = catalog.find(r => r.id === 'display-model-local-1')
    expect(row?.format).toBe('vrm')
    expect(row?.source).toBe('file')
    // Loaded metadata rows carry no File handle, so no file name mirrors
    // (the addDisplayModel path below pins the named-file case).
    expect(row?.file).toBe('')
    expect(row?.expressionCapabilities).toEqual([{ rawKey: 'Joy', label: 'Joy', usable: true }])
    expect(row?.motionCapabilities).toEqual([{ rawKey: 'Wave', label: 'Wave', usable: true }])
    expect(row?.outfits).toEqual([{ id: 'outfit-2', name: 'Formal', tag: '', icon: '', meshes: [], defaultEnabled: false }])
    // Settings patch carries catalog only: modelId is preserved daemon-side.
    expect(Object.keys(asRecord(set?.payload.settings))).toEqual(['catalog'])
  })

  it('addDisplayModel mirrors the new descriptor without touching the binary leg', async () => {
    h.enabled = true
    h.rows = []

    const store = useDisplayModelsStore()
    await flush()
    h.calls.length = 0

    await store.addDisplayModel(DisplayModelFormat.VRM, new File(['bytes'], 'new.vrm'))

    const set = h.calls.find(c => c.action === 'settings.set')
    expect(set?.payload.section).toBe('stage-model')
    const catalog = catalogFromSetCall(set)
    expect(catalog).toHaveLength(1)
    expect(catalog[0]?.format).toBe('vrm')
    expect(catalog[0]?.file).toBe('new.vrm')
    expect(h.fora.size).toBeGreaterThan(0)
  })

  it('daemon-down stays local-only and never fails the local write', async () => {
    h.enabled = true
    h.failList = true
    h.failSet = true
    seedLocalModel()

    const store = useDisplayModelsStore()
    await flush()

    await store.loadDisplayModelsFromIndexedDB()
    expect(store.displayModels.find(m => m.id === 'display-model-local-1')?.name).toBe('Local A')

    await store.updateDisplayModelCapabilities('display-model-local-1', {
      expressionCapabilities: [{ rawKey: 'Joy', label: 'Joy', usable: true }],
    })

    expect(asRecord(h.fora.get('display-model-local-1')).expressionCapabilities)
      .toEqual([{ rawKey: 'Joy', label: 'Joy', usable: true }])
  })

  it('no daemon (stage-web) skips the RPC plane entirely', async () => {
    h.enabled = false
    seedLocalModel()

    const store = useDisplayModelsStore()
    await flush()
    await store.updateDisplayModelCapabilities('display-model-local-1', {
      expressionCapabilities: [{ rawKey: 'Joy', label: 'Joy', usable: true }],
    })

    expect(store.displayModels.find(m => m.id === 'display-model-local-1')).toBeTruthy()
    expect(h.calls).toHaveLength(0)
    expect(vi.mocked(daemonRequest)).not.toHaveBeenCalled()
  })

  it('refreshDaemonCatalog merges daemon rows into the live catalog', async () => {
    h.enabled = true
    seedLocalModel()
    h.rows = [{
      id: 'display-model-local-1',
      name: 'Daemon A',
      format: 'vrm',
      source: 'file',
      file: 'a.vrm',
      url: '',
      expressionCapabilities: null,
    }, {
      id: 'display-model-daemon-2',
      name: 'Daemon Two',
      format: 'live2d-zip',
      source: 'url',
      file: '',
      url: 'https://example.invalid/two.zip',
    }]

    const store = useDisplayModelsStore()
    await flush()
    await store.refreshDaemonCatalog()

    const local = store.displayModels.find(m => m.id === 'display-model-local-1') as DisplayModel | undefined
    expect(local?.name).toBe('Daemon A')
    expect(local?.expressionCapabilities).toEqual([{ rawKey: 'Joy', label: 'Joy', usable: true }])
    expect(store.displayModels.find(m => m.id === 'display-model-daemon-2')?.name).toBe('Daemon Two')
  })

  it('removeDisplayModel propagates the delete to the daemon catalog', async () => {
    h.enabled = true
    seedLocalModel()
    h.rows = [{
      id: 'display-model-local-1',
      name: 'Daemon A',
      format: 'vrm',
      source: 'file',
      file: 'a.vrm',
      url: '',
    }]

    const store = useDisplayModelsStore()
    await flush()
    await store.loadDisplayModelsFromIndexedDB()
    h.calls.length = 0

    await store.removeDisplayModel('display-model-local-1')

    expect(store.displayModels.find(m => m.id === 'display-model-local-1')).toBeUndefined()
    const set = h.calls.find(c => c.action === 'settings.set')
    expect(set?.payload.section).toBe('stage-model')
    expect(catalogFromSetCall(set).map(r => r.id)).not.toContain('display-model-local-1')
    expect(h.rows.map(r => r.id)).not.toContain('display-model-local-1')
    // Settings patch carries catalog only: modelId is preserved daemon-side.
    expect(Object.keys(asRecord(set?.payload.settings))).toEqual(['catalog'])

    // The deleted row must not resurrect on the next daemon seed.
    h.calls.length = 0
    await store.loadDisplayModelsFromIndexedDB()
    expect(store.displayModels.find(m => m.id === 'display-model-local-1')).toBeUndefined()
  })

  it('removeLocalCopy propagates the delete to the daemon catalog', async () => {
    h.enabled = true
    seedLocalModel()
    h.rows = [{
      id: 'display-model-local-1',
      name: 'Daemon A',
      format: 'vrm',
      source: 'file',
      file: 'a.vrm',
      url: '',
    }]

    const store = useDisplayModelsStore()
    await flush()
    await store.loadDisplayModelsFromIndexedDB()
    h.calls.length = 0

    await store.removeLocalCopy('display-model-local-1', true)

    expect(store.displayModels.find(m => m.id === 'display-model-local-1')).toBeUndefined()
    const set = h.calls.find(c => c.action === 'settings.set')
    expect(set?.payload.section).toBe('stage-model')
    expect(catalogFromSetCall(set).map(r => r.id)).not.toContain('display-model-local-1')
    expect(h.rows.map(r => r.id)).not.toContain('display-model-local-1')

    await store.loadDisplayModelsFromIndexedDB()
    expect(store.displayModels.find(m => m.id === 'display-model-local-1')).toBeUndefined()
  })

  it('daemon-down delete stays local-only and never fails the local delete', async () => {
    h.enabled = true
    h.failList = true
    h.failSet = true
    seedLocalModel()

    const store = useDisplayModelsStore()
    await flush()
    await store.loadDisplayModelsFromIndexedDB()
    expect(store.displayModels.find(m => m.id === 'display-model-local-1')).toBeTruthy()

    await store.removeDisplayModel('display-model-local-1')

    expect(store.displayModels.find(m => m.id === 'display-model-local-1')).toBeUndefined()
    expect(h.fora.has('display-model-local-1')).toBe(false)
  })

  it('no daemon (stage-web) delete skips the RPC plane entirely', async () => {
    h.enabled = false
    seedLocalModel()

    const store = useDisplayModelsStore()
    await flush()
    h.calls.length = 0

    await store.removeDisplayModel('display-model-local-1')

    expect(store.displayModels.find(m => m.id === 'display-model-local-1')).toBeUndefined()
    expect(h.calls).toHaveLength(0)
    expect(vi.mocked(daemonRequest)).not.toHaveBeenCalled()
  })
})
