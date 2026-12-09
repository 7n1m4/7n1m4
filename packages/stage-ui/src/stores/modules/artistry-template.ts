/**
 * Resolve the next concept stack based on the Director selections.
 * Implements the "Keep Base, Refresh Modifiers" rule:
 * - If the Director selects a new Base concept, the stack is wiped and rebuilt.
 * - If the Director selects only Layer concepts, the current Base is preserved
 *   and all other modifiers are replaced by the Director new choices.
 */
export function resolveConceptStack(
  currentStack: string[],
  directorPicks: string[],
  visualAssets: Record<string, any>,
): string[] {
  const isVisual = (asset: any) => asset?.prompt?.trim() || (asset?.artistry?.provider && !['none', 'inherit'].includes(asset.artistry.provider))

  const validPicks = directorPicks.filter(id => !!visualAssets[id])
  if (validPicks.length === 0)
    return currentStack

  // Identify non-visual concepts that the Director shouldn not be managing (Identity layers, etc)
  const nonVisualLayers = currentStack.filter(id => !isVisual(visualAssets[id]))

  // Separate Director picks into bases and layers
  const newBases = validPicks.filter(id => visualAssets[id]?.isBase)
  const newLayers = validPicks.filter(id => !visualAssets[id]?.isBase)

  if (newBases.length > 0) {
    // Director picked a new Base: wipe visual stack, preserve non-visual identity layers
    const primaryBase = newBases[newBases.length - 1]
    return Array.from(new Set([primaryBase, ...nonVisualLayers, ...newLayers]))
  }

  // Director picked only Layers: preserve existing Base and non-visual identity layers, clear old modifiers
  const currentBase = currentStack.find(id => visualAssets[id]?.isBase)
  const nextStack = currentBase ? [currentBase] : []
  nextStack.push(...nonVisualLayers)
  nextStack.push(...newLayers)
  return Array.from(new Set(nextStack))
}
