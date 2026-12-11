import { createTestingPinia } from '@pinia/testing'
import { setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import { getEventSourceKey } from '../../../utils/event-source'
import { createScenesContext } from './scenes'
import { createScenesHint } from './scenes'
import { createStickersContext } from './stickers'


const mockStickersStore = {
  currentLibrary: [] as Array<{ label: string }>,
  refreshDaemonLibrary: vi.fn(async () => {}),
}

const mockActiveCardRef = ref<any>({
  id: 'card-airi',
  extensions: {
    airi: {
      modules: {
        activeBackgroundId: null as string | null,
      },
    },
  },
})

const mockBackgroundStore = {
  entries: new Map<string, any>(),
}


vi.mock('../../stickers', () => ({
  useStickersStore: () => mockStickersStore,
}))

vi.mock('../../background', () => ({
  useBackgroundStore: () => mockBackgroundStore,
}))

vi.mock('../../modules/airi-card', () => ({
  useAiriCardStore: () => ({
    activeCard: mockActiveCardRef.value,
  }),
}))

describe('chat context providers contracts', () => {
  beforeEach(() => {
    const pinia = createTestingPinia({ createSpy: vi.fn, stubActions: false })
    setActivePinia(pinia)

    mockStickersStore.currentLibrary = []
    mockActiveCardRef.value.extensions.airi.modules.activeBackgroundId = null
    mockBackgroundStore.entries.clear()
  })

  describe('createStickersContext', () => {
    it('returns null when stickers library is empty', async () => {
      mockStickersStore.currentLibrary = []
      expect(await createStickersContext()).toBeNull()
    })

    it('returns formatted context with source="stickers" when stickers exist', async () => {
      mockStickersStore.currentLibrary = [{ label: 'sparkle' }, { label: 'heart' }]
      const ctx = await createStickersContext()
      expect(ctx).not.toBeNull()
      expect(ctx?.source).toBe('stickers')
      expect(ctx?.contextId).toBe('stickers')
      expect(ctx?.text).toContain('sparkle, heart')
    })
  })

  describe('createScenesContext', () => {
    it('returns null when no background is active', () => {
      expect(createScenesContext()).toBeNull()
    })

    it('returns null when background type is not a valid scene (e.g. selfie)', () => {
      mockActiveCardRef.value.extensions.airi.modules.activeBackgroundId = 'bg-selfie'
      mockBackgroundStore.entries.set('bg-selfie', {
        id: 'bg-selfie',
        type: 'selfie',
        title: 'Selfie shot',
      })
      expect(createScenesContext()).toBeNull()
    })

    it('returns formatted context with source="scenes" when valid scene background is set', () => {
      mockActiveCardRef.value.extensions.airi.modules.activeBackgroundId = 'bg-cafe'
      mockBackgroundStore.entries.set('bg-cafe', {
        id: 'bg-cafe',
        type: 'scene',
        title: 'Cyber Cafe',
        prompt: 'Neon lights and rain outside',
      })

      const ctx = createScenesContext()
      expect(ctx).not.toBeNull()
      expect(ctx?.source).toBe('scenes')
      expect(ctx?.contextId).toBe('system:scenes')
      expect(ctx?.text).toContain('Cyber Cafe')
      expect(ctx?.text).toContain('(Vibe: Neon lights and rain outside)')
    })
  })

  describe('createScenesHint', () => {
    it('returns null when no valid scene background is active', () => {
      expect(createScenesHint()).toBeNull()
      mockActiveCardRef.value.extensions.airi.modules.activeBackgroundId = 'bg-selfie'
      mockBackgroundStore.entries.set('bg-selfie', { id: 'bg-selfie', type: 'selfie', title: 'Selfie shot' })
      expect(createScenesHint()).toBeNull()
    })

    it('returns the verbatim scene text sent as the daemon sceneHint', () => {
      mockActiveCardRef.value.extensions.airi.modules.activeBackgroundId = 'bg-cafe'
      mockBackgroundStore.entries.set('bg-cafe', {
        id: 'bg-cafe',
        type: 'scene',
        title: 'Cyber Cafe',
        prompt: 'Neon lights and rain outside',
      })
      expect(createScenesHint()).toBe('Current Scene: Cyber Cafe (Vibe: Neon lights and rain outside)')
      expect(createScenesContext()?.text).toBe(createScenesHint())
    })
  })


  describe('getEventSourceKey', () => {
    it('uses event.source when present', () => {
      expect(getEventSourceKey({ source: 'expressions' })).toBe('expressions')
    })

    it('falls back to contextId stripping system: prefix', () => {
      expect(getEventSourceKey({ contextId: 'system:expressions' })).toBe('expressions')
      expect(getEventSourceKey({ contextId: 'stickers' })).toBe('stickers')
    })

    it('prefers metadata source over event.source or contextId', () => {
      expect(getEventSourceKey({
        source: 'expressions',
        contextId: 'system:expressions',
        metadata: { source: { kind: 'plugin', plugin: { id: 'custom-plugin' }, id: 'inst-1' } },
      })).toBe('custom-plugin:inst-1')
    })

    it('falls back to default fallback "unknown" when nothing is specified', () => {
      expect(getEventSourceKey({})).toBe('unknown')
    })
  })
})
