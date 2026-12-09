import { describe, expect, it } from 'vitest'

import { resolveConceptStack } from './artistry-template'

describe('artistry ComfyUI template processing & concept stack', () => {
  describe('resolveConceptStack (Autonomous Director)', () => {
    const visualAssets = {
      base_shinobu: {
        isBase: true,
        prompt: 'oshino shinobu, young vampire',
        description: 'Shinobu base appearance',
      },
      base_kiss_shot: {
        isBase: true,
        prompt: 'kiss-shot acerola-orion heart-under-blade, adult vampire',
        description: 'Adult Kiss-Shot base appearance',
      },
      layer_straw_hat: {
        isBase: false,
        prompt: 'straw hat, yellow dress',
        description: 'Summer outfit',
      },
      layer_goggles: {
        isBase: false,
        prompt: 'aviator goggles on head',
        description: 'Aviator goggles',
      },
      identity_vampire_lore: {
        isBase: false,
        prompt: '', // Non-visual layer
        description: 'Immortal oddity background lore',
      },
    }

    it('returns unchanged stack if director picks are empty or all unrecognized', () => {
      const current = ['base_shinobu', 'layer_straw_hat']
      expect(resolveConceptStack(current, [], visualAssets)).toEqual(current)
      expect(resolveConceptStack(current, ['unknown_concept_xyz'], visualAssets)).toEqual(current)
    })

    it('wipes visual stack and preserves non-visual identity layers when a new Base is selected', () => {
      const current = ['base_shinobu', 'identity_vampire_lore', 'layer_straw_hat']
      const picks = ['base_kiss_shot', 'layer_goggles']

      const next = resolveConceptStack(current, picks, visualAssets)
      // Must have new base first, then preserved non-visual layer, then new layer
      expect(next).toEqual(['base_kiss_shot', 'identity_vampire_lore', 'layer_goggles'])
      expect(next).not.toContain('base_shinobu')
      expect(next).not.toContain('layer_straw_hat')
    })

    it('preserves existing Base and identity layers while replacing modifiers when only Layers are selected', () => {
      const current = ['base_shinobu', 'identity_vampire_lore', 'layer_straw_hat']
      const picks = ['layer_goggles']

      const next = resolveConceptStack(current, picks, visualAssets)
      expect(next).toEqual(['base_shinobu', 'identity_vampire_lore', 'layer_goggles'])
      expect(next).not.toContain('layer_straw_hat')
    })

    it('deduplicates concept selections cleanly', () => {
      const current = ['base_shinobu']
      const picks = ['layer_goggles', 'layer_goggles']

      const next = resolveConceptStack(current, picks, visualAssets)
      expect(next).toEqual(['base_shinobu', 'layer_goggles'])
    })
  })
})
