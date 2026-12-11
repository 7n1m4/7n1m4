import { unref } from 'vue'

import { useBackgroundStore } from '../../background'
import { useAiriCardStore } from '../../modules/airi-card'

interface SceneCardShape {
  extensions?: {
    airi?: {
      modules?: {
        activeBackgroundId?: string
      }
    }
  }
}

function readSceneText(): string | null {
  const backgroundStore = useBackgroundStore()
  const airiCardStore = useAiriCardStore()

  const card = unref(airiCardStore.activeCard) as SceneCardShape | null | undefined
  const activeBackgroundId = card?.extensions?.airi?.modules?.activeBackgroundId
  const background = activeBackgroundId ? backgroundStore.entries.get(activeBackgroundId) : null

  // NOTICE: Scoping the visible scenes available to only items intended as environmental backgrounds.
  // We exclude 'selfie' and other image types to prevent roleplay confusion.
  const isValidScene = background && ['builtin', 'scene', 'journal'].includes(background.type)

  if (!background || !isValidScene) {
    return null
  }

  let sceneInfo = background.title
  if (background.prompt) {
    // For generated backgrounds, the prompt often contains more descriptive detail
    sceneInfo += ` (Vibe: ${background.prompt})`
  }

  return `Current Scene: ${sceneInfo}`
}

/**
 * Raw scene text for the `chat.send` `sceneHint` (daemon renders it
 * verbatim as a grounding block; the daemon owns no background store).
 * Null when no valid scene background is active.
 */
export function createScenesHint(): string | null {
  return readSceneText()
}
