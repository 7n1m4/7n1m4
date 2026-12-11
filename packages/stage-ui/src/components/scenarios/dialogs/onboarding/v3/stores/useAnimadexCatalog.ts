import { defineStore } from 'pinia'
import { ref } from 'vue'

import catalogUrl from '../../../../../../assets/animadex-catalog.json?url'

export interface CharacterItem {
  id: string
  copyrightIndex: number
  name: string
  trigger: string
  tags: string
  traits: [number, number, number, number] // [genderIdx, hairLengthIdx, eyeColorIdx, hairColorIdx]
  copyrightName?: string
  isCustom?: boolean
}

type AnimadexCatalogJson = {
  copyrights: string[]
  characters: Array<[string, number, string, string, string, [number, number, number, number]]>
}

export const useAnimadexCatalogStore = defineStore('animadex-catalog', () => {
  const catalogLoaded = ref(false)
  const copyrights = ref<string[]>([])
  const characters = ref<CharacterItem[]>([])

  // Load the catalog JSON
  async function loadCatalog() {
    if (catalogLoaded.value)
      return
    try {
      const response = await fetch(catalogUrl)
      const data = await response.json() as AnimadexCatalogJson
      copyrights.value = data.copyrights

      // Map arrays to our CharacterItem format
      characters.value = data.characters.map(c => ({
        id: c[0],
        copyrightIndex: c[1],
        name: c[2],
        trigger: c[3],
        tags: c[4],
        traits: c[5],
      }))
      catalogLoaded.value = true
    }
    catch (error) {
      console.error('[AnimaDexCatalogStore] Failed to load catalog data', error)
    }
  }

  function getCharacterThumbUrl(canonicalTrigger: string | undefined): string | null {
    if (!canonicalTrigger || canonicalTrigger.startsWith('custom:'))
      return null

    // Replace invalid filename characters
    let clean = canonicalTrigger.replace(/[/\\:*?"<>|]/g, '_')
    if (clean.endsWith('.')) {
      clean = clean.slice(0, -1)
    }

    return `https://blobs.animadex.net/Outputs/thumbs/${encodeURIComponent(clean)}.webp`
  }

  return {
    copyrights,
    characters,
    loadCatalog,
    getCharacterThumbUrl,
  }
})
