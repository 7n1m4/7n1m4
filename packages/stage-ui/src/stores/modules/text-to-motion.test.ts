import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useTextToMotionStore } from './text-to-motion'

describe('useTextToMotionStore', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.clearAllMocks()
  })

  it('rejects unsupported motion export formats before running generation', async () => {
    const store = useTextToMotionStore()

    await expect(
      store.generateMotion('wave hello', { format: 'vmd' }),
    ).rejects.toThrow('Unsupported motion export format "vmd"')

    await expect(
      store.generateMotion('wave hello', { format: 'motion_json' }),
    ).rejects.toThrow('Unsupported motion export format "motion_json"')
  })

  it('coerces legacy flowmdm mode selection to procedural (R-059)', () => {
    const store = useTextToMotionStore()
    // Legacy persisted value deliberately bypasses the narrowed type.
    store.setMode('flowmdm' as unknown as typeof store.mode)
    expect(store.mode).toBe('procedural')
  })
})
