import type { BackgroundRemovalAdapter } from '../libs/inference/adapters/background-removal'

import localforage from 'localforage'

import { useIntervalFn, useLocalStorage } from '@vueuse/core'
import { nanoid } from 'nanoid'
import { computed, ref } from 'vue'

import * as Pinia from 'pinia'

import { chatStickers } from '../assets/stickers'
import { daemonRequest, hasDaemon } from '../composables/daemon-rpc'
import { createBackgroundRemovalAdapter } from '../libs/inference/adapters/background-removal'
import { applyAlphaMask, blobToImageData, imageDataToPngBlob } from '../libs/stickers/image-convert'
import { useAiriCardStore } from './modules/airi-card'

export { chatStickers }

export interface StickerMetadata {
  id: string
  label: string
  addedAt: number
  originalName: string
  mimeType: string
  characterId?: string
}

export interface StickerPlacement {
  instanceId: string
  stickerId: string
  x: number
  y: number
  rotation: number
  scale: number
  createdAt: number
  expiresAt?: number
}

export interface BackgroundRemovalOptions {
  signal?: AbortSignal
  sensitivity?: number
  onProgress?: (phase: 'loading-model' | 'segmenting', percent?: number) => void
}

export type CutoutBlob = Blob & {
  maskData?: Uint8Array
  sourceImageData?: ImageData
}

const KNOWN_STICKER_PREFIXES = new Set(['airi', 'lupin', 'character'])

function tokenizeStickerId(id: string): string[] {
  return id.toLowerCase().split(/[\s_-]+/).filter(Boolean)
}

function stripKnownStickerPrefix(tokens: string[]): string[] {
  if (tokens.length > 1 && KNOWN_STICKER_PREFIXES.has(tokens[0]))
    return tokens.slice(1)
  return tokens
}

function normalizeStickerKey(id: string): string {
  return tokenizeStickerId(id).join('-')
}

/** `data` payload of a `stickers.get` reply (bytes cross the wire base64-only). */
interface StickerGetReply {
  id?: unknown
  name?: unknown
  dataB64?: unknown
}

async function blobToBase64(blob: Blob): Promise<string> {
  const bytes = new Uint8Array(await blob.arrayBuffer())
  let binary = ''
  for (let i = 0; i < bytes.length; i += 0x8000)
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000))
  return btoa(binary)
}

function base64ToBlob(dataB64: string, mimeType?: string): Blob {
  const binary = atob(dataB64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++)
    bytes[i] = binary.charCodeAt(i)
  return new Blob([bytes], { type: mimeType || 'image/png' })
}

/**
 * Best-effort daemon mirror of a local sticker write.
 *
 * Local IndexedDB/localStorage stay authoritative for this stage (the Vue
 * renderer must keep working stage-web and daemon-down); when a daemon backs
 * this stage the same bytes + label/characterId/mimeType also go through
 * `stickers.put` so daemon-native clients (Flutter) see the sticker.
 * `stickers.put` persists label/character_id/mime_type (store v12) and
 * `refreshDaemonLibrary` merges `stickers.list` rows back by id (local
 * wins), so daemon-native stickers join the local library. A daemon
 * failure is logged and swallowed: it must never fail the local upload.
 */
async function mirrorStickerToDaemon(input: {
  id: string
  name: string
  blob: Blob
  label?: string
  characterId?: string
  mimeType?: string
}): Promise<void> {
  if (!hasDaemon())
    return
  try {
    const dataB64 = await blobToBase64(input.blob)
    await daemonRequest('stickers.put', {
      id: input.id,
      name: input.name,
      dataB64,
      label: input.label ?? null,
      characterId: input.characterId ?? null,
      mimeType: input.mimeType ?? (input.blob.type || null),
    })
  }
  catch (err) {
    console.error('[StickersStore] Failed to mirror sticker to daemon:', err)
  }
}

/** Fetch one sticker's bytes from the daemon (`stickers.get`); undefined on any miss. */
async function fetchStickerBlobFromDaemon(id: string, mimeType?: string): Promise<Blob | undefined> {
  if (!hasDaemon())
    return undefined
  try {
    const reply = await daemonRequest<StickerGetReply>('stickers.get', { id })
    if (typeof reply?.dataB64 !== 'string' || !reply.dataB64)
      return undefined
    return base64ToBlob(reply.dataB64, mimeType)
  }
  catch {
    return undefined
  }
}

/** Best-effort daemon mirror of a local delete (`stickers.delete`); never throws. */
async function deleteStickerFromDaemon(id: string): Promise<void> {
  if (!hasDaemon())
    return
  try {
    await daemonRequest('stickers.delete', { id })
  }
  catch (err) {
    console.error('[StickersStore] Failed to delete sticker on daemon:', err)
  }
}

/** `data` payload of a `stickers.list` reply (metadata only, no bytes). */
interface StickerListReply {
  stickers?: unknown
}

interface StickerListRow {
  id?: unknown
  name?: unknown
  label?: unknown
  characterId?: unknown
  mimeType?: unknown
  createdAt?: unknown
  updatedAt?: unknown
}

/**
 * Fetch the daemon sticker catalog (`stickers.list`) as library metadata.
 *
 * Daemon-first, local-fallback (echo/session precedent): `stickers.list`
 * returns persisted label/character_id/mime_type (store v12), so daemon
 * rows are usable for label/character filtering. Legacy rows carry no
 * metadata: label falls back to `name`, mime to `image/png`, and an unset
 * character stays global (visible to every character, matching the local
 * `currentLibrary` rule). Never throws — [] on any miss leaves the local
 * IndexedDB/localStorage copy authoritative and untouched.
 */
async function fetchStickerListFromDaemon(): Promise<StickerMetadata[]> {
  if (!hasDaemon())
    return []
  try {
    const reply = await daemonRequest<StickerListReply>('stickers.list')
    if (!Array.isArray(reply?.stickers))
      return []
    const out: StickerMetadata[] = []
    for (const row of reply.stickers as StickerListRow[]) {
      if (typeof row?.id !== 'string' || !row.id)
        continue
      const name = typeof row.name === 'string' && row.name ? row.name : row.id
      out.push({
        id: row.id,
        label: typeof row.label === 'string' && row.label ? row.label : name,
        addedAt: typeof row.updatedAt === 'number' ? row.updatedAt : typeof row.createdAt === 'number' ? row.createdAt : Date.now(),
        originalName: name,
        mimeType: typeof row.mimeType === 'string' && row.mimeType ? row.mimeType : 'image/png',
        ...(typeof row.characterId === 'string' && row.characterId ? { characterId: row.characterId } : {}),
      })
    }
    return out
  }
  catch (err) {
    console.error('[StickersStore] Failed to list stickers from daemon:', err)
    return []
  }
}

export const useStickersStore = Pinia.defineStore('stickers', () => {
  // Persisted metadata list
  const libraryMetadata = useLocalStorage<StickerMetadata[]>('stickers/library-v2', [])

  /**
   * The library subset belonging to the currently active character
   */
  const currentLibrary = computed(() => {
    const airiCardStore = useAiriCardStore()
    return libraryMetadata.value.filter(s => !s.characterId || s.characterId === airiCardStore.activeCardId)
  })

  /**
   * Daemon-first library refresh (`stickers.list`).
   *
   * Merges daemon-only rows into `libraryMetadata` by id (local wins on
   * clash, echo/session precedent); adopted rows carry the persisted
   * label/characterId/mimeType, so `currentLibrary` filtering and
   * `resolveStickerId` see daemon-native stickers with no local write.
   * Local rows are never removed or overwritten here — the local
   * IndexedDB/localStorage copy stays authoritative, and a daemon miss
   * is a no-op. Concurrent calls share one in-flight list; kicked once
   * at store creation and awaited by the stickers context provider.
   */
  let daemonListPromise: Promise<void> | null = null
  async function refreshDaemonLibrary(): Promise<void> {
    if (!daemonListPromise) {
      daemonListPromise = (async () => {
        try {
          const daemonRows = await fetchStickerListFromDaemon()
          if (daemonRows.length === 0)
            return
          const localIds = new Set(libraryMetadata.value.map(m => m.id))
          const adopted = daemonRows.filter(m => !localIds.has(m.id))
          if (adopted.length)
            libraryMetadata.value = [...libraryMetadata.value, ...adopted]
        }
        finally {
          daemonListPromise = null
        }
      })()
    }
    return daemonListPromise
  }

  // Daemon-first kick: adopt daemon-only stickers on first store use.
  void refreshDaemonLibrary()

  // Reactive state for active instances on screen
  const activePlacements = ref<StickerPlacement[]>([])

  // UI toggle for spawning standalone widgets (for Desktop support)
  const standaloneMode = useLocalStorage<boolean>('stickers/standalone-mode', false)

  // Cache for object URLs to avoid recreating them constantly
  const objectUrlCache = new Map<string, string>()

  /**
   * Resolve a model-emitted sticker id to a catalog id.
   * Order: exact match, normalized exact (_/-/case-insensitive/whitespace),
   * exact label/description match, then token-overlap fuzzy on prefix-stripped tokens.
   */
  function resolveStickerId(rawId: string): string | undefined {
    const raw = rawId?.trim()
    if (!raw)
      return undefined

    if (chatStickers.some(s => s.id === raw))
      return raw

    let customIds: string[] = []
    try {
      const airiCardStore = useAiriCardStore()
      customIds = Object.keys(airiCardStore.activeCard?.extensions?.airi?.stickers || {})
      if (customIds.includes(raw))
        return raw
    }
    catch {}

    const candidates = [
      ...chatStickers.map(s => s.id),
      ...customIds,
      ...currentLibrary.value.map(m => m.id),
      ...libraryMetadata.value.map(m => m.id),
    ]

    const normalizedRaw = normalizeStickerKey(raw)
    const normalizedMatch = candidates.find(c => normalizeStickerKey(c) === normalizedRaw)
    if (normalizedMatch)
      return normalizedMatch

    // Match against user-facing custom sticker labels and builtin descriptions
    const labelMatch = currentLibrary.value.find(m => normalizeStickerKey(m.label) === normalizedRaw)
      ?? libraryMetadata.value.find(m => normalizeStickerKey(m.label) === normalizedRaw)
    if (labelMatch)
      return labelMatch.id

    const descMatch = chatStickers.find(s => normalizeStickerKey(s.description) === normalizedRaw)
    if (descMatch)
      return descMatch.id

    const inputTokens = stripKnownStickerPrefix(tokenizeStickerId(raw))
    if (inputTokens.length === 0)
      return undefined
    const inputSet = new Set(inputTokens)

    let best: string | undefined
    let bestShared = 0
    let bestLen = Number.POSITIVE_INFINITY
    for (const candidate of candidates) {
      const customMeta = currentLibrary.value.find(m => m.id === candidate)
        ?? libraryMetadata.value.find(m => m.id === candidate)
      const builtinMeta = chatStickers.find(s => s.id === candidate)

      const candidateTokens = [
        ...stripKnownStickerPrefix(tokenizeStickerId(candidate)),
        ...(customMeta ? stripKnownStickerPrefix(tokenizeStickerId(customMeta.label)) : []),
        ...(builtinMeta ? stripKnownStickerPrefix(tokenizeStickerId(builtinMeta.description)) : []),
      ]
      const uniqueCandidateTokens = [...new Set(candidateTokens)]
      const shared = uniqueCandidateTokens.filter(t => inputSet.has(t)).length
      if (shared === 0)
        continue
      if (shared > bestShared || (shared === bestShared && uniqueCandidateTokens.length < bestLen)) {
        best = candidate
        bestShared = shared
        bestLen = uniqueCandidateTokens.length
      }
    }
    return best
  }

  /**
   * Get target sticker image as as Object URL
   */
  async function getStickerUrl(id: string): Promise<string | undefined> {
    const builtin = chatStickers.find(s => s.id === id)
    if (builtin) {
      return builtin.src
    }

    if (objectUrlCache.has(id)) {
      return objectUrlCache.get(id)
    }

    const resolved = resolveStickerId(id) ?? id
    const resolvedBuiltin = resolved === id
      ? undefined
      : chatStickers.find(s => s.id === resolved)
    if (resolvedBuiltin) {
      return resolvedBuiltin.src
    }
    if (resolved !== id && objectUrlCache.has(resolved)) {
      const cached = objectUrlCache.get(resolved)!
      objectUrlCache.set(id, cached)
      return cached
    }

    // NOTICE: persisted cards strip embedded dataUrls, but a freshly imported
    // card (or a failed blob unpack) may still carry one — use it before giving up.
    try {
      const airiCardStore = useAiriCardStore()
      const dataUrl = airiCardStore.activeCard?.extensions?.airi?.stickers?.[resolved]?.dataUrl
      if (dataUrl)
        return dataUrl
    }
    catch {}

    try {
      const blob = await localforage.getItem<Blob>(`sticker-data-${resolved}`)
      if (blob) {
        const url = URL.createObjectURL(blob)
        objectUrlCache.set(resolved, url)
        if (resolved !== id)
          objectUrlCache.set(id, url)
        return url
      }
    }
    catch (err) {
      console.error(`[StickersStore] Failed to fetch sticker ${id} (resolved: ${resolved}):`, err)
    }
    // Daemon leg: stickers written from daemon-native clients (Flutter
    // stickers.put) have no localforage blob on this stage. Fetch through
    // stickers.get and cache the object URL; bytes are not written back
    // to IndexedDB (the daemon stays the owner of those rows).
    const daemonBlob = await fetchStickerBlobFromDaemon(resolved, libraryMetadata.value.find(m => m.id === resolved)?.mimeType)
    if (daemonBlob) {
      const url = URL.createObjectURL(daemonBlob)
      objectUrlCache.set(resolved, url)
      if (resolved !== id)
        objectUrlCache.set(id, url)
      return url
    }
    return undefined
  }

  /**
   * Upload and register a new sticker
   */
  async function addSticker(file: File | Blob, label?: string, characterId?: string, customId?: string) {
    const airiCardStore = useAiriCardStore()
    const id = customId || nanoid()
    const originalName = (file as File).name || `${id}.png`
    const mimeType = file.type || 'image/png'
    const metadata: StickerMetadata = {
      id,
      label: label || originalName.replace(/\.[^/.]+$/, ''), // remove extension
      addedAt: Date.now(),
      originalName,
      mimeType,
      characterId: characterId || airiCardStore.activeCardId,
    }

    try {
      // Store blob in IndexedDB
      await localforage.setItem(`sticker-data-${id}`, file)

      // Update metadata list
      const existingIdx = libraryMetadata.value.findIndex(m => m.id === id)
      if (existingIdx >= 0) {
        libraryMetadata.value[existingIdx] = metadata
      }
      else {
        libraryMetadata.value.push(metadata)
      }

      // Daemon mirror (best-effort; the local write above stays authoritative).
      await mirrorStickerToDaemon({
        id,
        name: metadata.label,
        blob: file,
        label: metadata.label,
        characterId: metadata.characterId,
        mimeType: metadata.mimeType,
      })

      return id
    }
    catch (err) {
      console.error('[StickersStore] Failed to save sticker:', err)
      throw err
    }
  }

  /**
   * Update or rename an existing sticker
   */
  async function updateSticker(oldId: string, updates: {
    id?: string
    label?: string
    file?: File | Blob
    characterId?: string
    mimeType?: string
  }): Promise<string> {
    const targetId = updates.id ? updates.id.trim() : oldId

    try {
      // 1. If ID changed, move binary data in IndexedDB
      if (targetId !== oldId) {
        let blob = updates.file
        if (!blob) {
          blob = (await localforage.getItem<Blob>(`sticker-data-${oldId}`)) ?? undefined
        }
        if (blob) {
          await localforage.setItem(`sticker-data-${targetId}`, blob)
          await localforage.removeItem(`sticker-data-${oldId}`)
        }

        // Clean up object URL cache
        if (objectUrlCache.has(oldId)) {
          URL.revokeObjectURL(objectUrlCache.get(oldId)!)
          objectUrlCache.delete(oldId)
        }
        if (objectUrlCache.has(targetId)) {
          URL.revokeObjectURL(objectUrlCache.get(targetId)!)
          objectUrlCache.delete(targetId)
        }

        // Update libraryMetadata
        const oldEntry = libraryMetadata.value.find(m => m.id === oldId)
        if (oldEntry) {
          libraryMetadata.value = libraryMetadata.value.filter(m => m.id !== oldId && m.id !== targetId)
          libraryMetadata.value.push({
            ...oldEntry,
            id: targetId,
            label: updates.label !== undefined ? updates.label : oldEntry.label,
            originalName: updates.file ? ((updates.file as File).name || `${targetId}.png`) : oldEntry.originalName,
            mimeType: updates.mimeType ?? (updates.file ? (updates.file.type || 'image/png') : oldEntry.mimeType),
            characterId: updates.characterId || oldEntry.characterId,
          })
        }

        // Update any active placements
        for (const p of activePlacements.value) {
          if (p.stickerId === oldId) {
            p.stickerId = targetId
          }
        }

        // Mirror the rename to the daemon under the new id so daemon-native
        // clients stop seeing the old row. No blob anywhere -> nothing to put.
        if (blob) {
          const meta = libraryMetadata.value.find(m => m.id === targetId)
          await mirrorStickerToDaemon({
            id: targetId,
            name: meta?.label ?? targetId,
            blob,
            label: meta?.label,
            characterId: meta?.characterId,
            mimeType: meta?.mimeType,
          })
        }
        await deleteStickerFromDaemon(oldId)
      }
      else {
        // ID remains same
        if (updates.file) {
          await localforage.setItem(`sticker-data-${targetId}`, updates.file)
          if (objectUrlCache.has(targetId)) {
            URL.revokeObjectURL(objectUrlCache.get(targetId)!)
            objectUrlCache.delete(targetId)
          }
        }

        const idx = libraryMetadata.value.findIndex(m => m.id === targetId)
        if (idx >= 0) {
          const prev = libraryMetadata.value[idx]
          libraryMetadata.value[idx] = {
            ...prev,
            label: updates.label !== undefined ? updates.label : prev.label,
            originalName: updates.file ? ((updates.file as File).name || `${targetId}.png`) : prev.originalName,
            mimeType: updates.mimeType ?? (updates.file ? (updates.file.type || 'image/png') : prev.mimeType),
            characterId: updates.characterId || prev.characterId,
          }
        }

        // Mirror replaced bytes (and label-only edits, via the stored blob)
        // to the daemon. stickers.put needs bytes, so an edit with no local
        // blob anywhere cannot mirror and stays local-only.
        if (updates.file || updates.label !== undefined || updates.characterId || updates.mimeType) {
          const storedBlob = updates.file ?? await localforage.getItem<Blob>(`sticker-data-${targetId}`)
          if (storedBlob) {
            const meta = libraryMetadata.value.find(m => m.id === targetId)
            await mirrorStickerToDaemon({
              id: targetId,
              name: meta?.label ?? targetId,
              blob: storedBlob,
              label: meta?.label,
              characterId: meta?.characterId,
              mimeType: meta?.mimeType,
            })
          }
        }
      }

      return targetId
    }
    catch (err) {
      console.error(`[StickersStore] Failed to update sticker ${oldId}:`, err)
      throw err
    }
  }

  /**
   * Remote a sticker from the library
   */
  async function deleteSticker(id: string) {
    try {
      await localforage.removeItem(`sticker-data-${id}`)

      // Revoke and clear cache
      if (objectUrlCache.has(id)) {
        URL.revokeObjectURL(objectUrlCache.get(id)!)
        objectUrlCache.delete(id)
      }

      // Update metadata
      libraryMetadata.value = libraryMetadata.value.filter(m => m.id !== id)

      // Clean up active placements
      activePlacements.value = activePlacements.value.filter(p => p.stickerId !== id)

      // Mirror the delete to the daemon row, if any (best-effort).
      await deleteStickerFromDaemon(id)
    }
    catch (err) {
      console.error(`[StickersStore] Failed to delete sticker ${id}:`, err)
    }
  }

  /**
   * Spawn a sticker instance at coordinates (or center)
   */
  function spawnSticker(idOrLabel: string, options: { x?: number, y?: number, duration?: number } = {}) {
    const builtin = chatStickers.find(s => s.id === idOrLabel || s.description.toLowerCase() === idOrLabel.toLowerCase())
    const resolvedId = builtin ? builtin.id : (resolveStickerId(idOrLabel) ?? idOrLabel)
    const resolvedBuiltin = chatStickers.find(s => s.id === resolvedId)
    const sticker = resolvedBuiltin
      ? { id: resolvedBuiltin.id, label: resolvedBuiltin.description }
      : currentLibrary.value.find(m => m.id === resolvedId || m.label === idOrLabel)
    if (!sticker) {
      const availableBuiltin = chatStickers.map(s => s.id).join(', ')
      const availableCustom = currentLibrary.value.map(s => s.label).join(', ')
      const allAvailable = [availableBuiltin, availableCustom].filter(Boolean).join(', ')
      const errorMsg = `Sticker "${idOrLabel}" not found. Available stickers: ${allAvailable}`
      console.warn(`[StickersStore] ${errorMsg}`)
      return errorMsg
    }

    // "randomly creeked by like 3 to 8 degrees"
    const direction = Math.random() > 0.5 ? 1 : -1
    const rotation = (3 + Math.random() * 5) * direction

    // Wild positioning: use window dimensions or default to safe center if size unknown.
    // We target 10% to 90% of the viewport to ensure they are at least partially visible.
    const width = typeof window !== 'undefined' ? window.innerWidth : 1000
    const height = typeof window !== 'undefined' ? window.innerHeight : 1000

    const finalX = options.x !== undefined ? options.x : (width * (0.1 + Math.random() * 0.8))
    const finalY = options.y !== undefined ? options.y : (height * (0.1 + Math.random() * 0.8))

    const createdAt = Date.now()
    const placement: StickerPlacement = {
      instanceId: nanoid(),
      stickerId: sticker.id,
      x: finalX,
      y: finalY,
      rotation,
      scale: 1,
      createdAt,
      expiresAt: options.duration ? createdAt + (options.duration * 1000) : undefined,
    }

    activePlacements.value.push(placement)
    return placement
  }

  /**
   * Remove a specific placement instance
   */
  function removePlacement(instanceId: string) {
    activePlacements.value = activePlacements.value.filter(p => p.instanceId !== instanceId)
  }

  /**
   * Update placement position
   */
  function updatePlacement(instanceId: string, updates: Partial<StickerPlacement>) {
    const p = activePlacements.value.find(i => i.instanceId === instanceId)
    if (p) {
      Object.assign(p, updates)
    }
  }

  /**
   * Clear all active stickers from the screen
   */
  function clearPlacements() {
    activePlacements.value = []
  }

  /**
   * Delete every sticker in the current character's library
   */
  async function clearLibrary() {
    const toRemove = [...currentLibrary.value].map(s => s.id)
    for (const id of toRemove) {
      await deleteSticker(id)
    }
  }

  // Background removal (lazy singleton; worker lifecycle owned by the adapter).
  let bgAdapter: BackgroundRemovalAdapter | null = null
  let bgAdapterLoading: Promise<BackgroundRemovalAdapter> | null = null

  /**
   * Pre-cutout blobs, keyed by sticker id. Session-only and never persisted —
   * the source of truth for `revertTransparency`.
   */
  const transparencyOriginals = new Map<string, Blob>()

  async function ensureBgAdapter(
    onProgress?: (phase: 'loading-model' | 'segmenting', percent?: number) => void,
    signal?: AbortSignal,
  ): Promise<BackgroundRemovalAdapter> {
    if (bgAdapter) {
      const state = bgAdapter.state
      if (state === 'ready' || state === 'processing' || state === 'loading')
        return bgAdapter
      // NOTICE: a previous load failed, or the host restarted/tore down the
      // worker without a model (phase 'idle'/'error'/'terminated'). The old
      // code returned the dead adapter here, bricking the feature until app
      // restart with "Model not loaded". Rebuild instead so retry just works.
      try {
        bgAdapter.terminate()
      }
      catch {}
      bgAdapter = null
      bgAdapterLoading = null
    }
    if (!bgAdapterLoading) {
      bgAdapterLoading = (async () => {
        const adapter = createBackgroundRemovalAdapter()
        try {
          await adapter.load(
            p => onProgress?.('loading-model', typeof p?.percent === 'number' ? p.percent : undefined),
            signal ? { signal } : undefined,
          )
        }
        catch (err) {
          bgAdapterLoading = null
          adapter.terminate()
          throw err
        }
        bgAdapter = adapter
        return adapter
      })()
    }
    return bgAdapterLoading
  }

  /**
   * Run a raw image blob through IS-Net anime and return a transparent PNG cutout.
   * Blob-in/Blob-out building block shared by the upload dialog (pre-save)
   * and `makeTransparent` (stored stickers).
   */
  async function removeImageBackground(
    blob: Blob,
    options?: BackgroundRemovalOptions,
  ): Promise<CutoutBlob> {
    const adapter = await ensureBgAdapter(options?.onProgress, options?.signal)
    options?.signal?.throwIfAborted()

    const imageData = await blobToImageData(blob)
    options?.onProgress?.('segmenting')
    const cutout = await adapter.processImage(imageData, {
      signal: options?.signal,
      sensitivity: options?.sensitivity ?? 65,
    })
    const outBlob = await imageDataToPngBlob(cutout) as CutoutBlob
    outBlob.maskData = cutout.maskData
    outBlob.sourceImageData = imageData
    return outBlob
  }

  /**
   * Re-composite a cutout blob with a new sensitivity value using cached mask data.
   * Zero model latency (instant canvas update).
   */
  async function recomputeCutoutBlob(
    sourceImageData: ImageData,
    maskData: Uint8Array,
    sensitivity = 65,
  ): Promise<Blob> {
    const updated = applyAlphaMask(sourceImageData, maskData, sensitivity)
    return imageDataToPngBlob(updated)
  }

  /**
   * Strip the background of a stored sticker via IS-Net anime and replace its binary
   * with a transparent PNG. The pre-cutout blob is retained in memory so the
   * operation can be reverted within the session.
   */
  async function makeTransparent(
    id: string,
    options?: BackgroundRemovalOptions,
  ): Promise<void> {
    const blob = await localforage.getItem<Blob>(`sticker-data-${id}`)
    if (!blob)
      throw new Error(`No sticker data for ${id}`)

    options?.signal?.throwIfAborted()

    if (!transparencyOriginals.has(id))
      transparencyOriginals.set(id, blob)

    const outBlob = await removeImageBackground(blob, options)
    await updateSticker(id, { file: outBlob, mimeType: 'image/png' })
  }

  function hasTransparencyBackup(id: string): boolean {
    return transparencyOriginals.has(id)
  }

  /**
   * Restore the pre-cutout blob kept by `makeTransparent`. Returns false when
   * there is nothing to revert.
   */
  async function revertTransparency(id: string): Promise<boolean> {
    const original = transparencyOriginals.get(id)
    if (!original)
      return false
    await updateSticker(id, { file: original })
    transparencyOriginals.delete(id)
    return true
  }

  // --- Internals ---

  // Automatic cleanup of expired stickers
  useIntervalFn(() => {
    const now = Date.now()
    const initialCount = activePlacements.value.length
    activePlacements.value = activePlacements.value.filter(p => !p.expiresAt || p.expiresAt > now)

    if (import.meta.env.DEV && activePlacements.value.length !== initialCount) {
      console.info(`[StickersStore] Purged ${initialCount - activePlacements.value.length} expired stickers.`)
    }
  }, 2000)

  /**
   * Slap a sticker to the desktop via the Electron widget MPA if available,
   * falling back to in-DOM placement on web or stage surfaces.
   */
  async function slapSticker(idOrLabel: string, options: { weight?: number, pos?: string, ttlMs?: number } = {}) {
    const builtin = chatStickers.find(s => s.id === idOrLabel || s.description.toLowerCase() === idOrLabel.toLowerCase())
    const resolvedId = builtin ? builtin.id : (resolveStickerId(idOrLabel) ?? idOrLabel)

    if (typeof window !== 'undefined') {
      const win = window as any
      if (typeof win.spawnSticker === 'function') {
        return await win.spawnSticker(resolvedId, options)
      }
      if (win.electron?.ipcRenderer?.invoke) {
        return await win.electron.ipcRenderer.invoke('eventa:invoke:electron:windows:widgets:add', [{
          componentName: 'sticker',
          componentProps: {
            stickerId: resolvedId,
            weight: options.weight ?? 0.5,
            pos: options.pos ?? 'random',
          },
          ttlMs: options.ttlMs ?? 0,
        }])
      }
    }

    // Web / non-electron fallback: spawn in-DOM placement on stage
    return spawnSticker(resolvedId)
  }

  return {
    libraryMetadata,
    currentLibrary,
    standaloneMode,
    activePlacements,
    resolveStickerId,
    getStickerUrl,
    refreshDaemonLibrary,
    addSticker,
    updateSticker,
    deleteSticker,
    spawnSticker,
    slapSticker,
    removePlacement,
    updatePlacement,
    clearPlacements,
    clearLibrary,
    removeImageBackground,
    recomputeCutoutBlob,
    makeTransparent,
    revertTransparency,
    hasTransparencyBackup,
    chatStickers,
  }
})
