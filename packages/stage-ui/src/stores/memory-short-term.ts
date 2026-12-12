import type { ChatProvider } from '@xsai-ext/providers/utils'
import type { Message } from '@xsai/shared-chat'

import type { ChatSessionsIndex } from '../types/chat-session'
import type { ShortTermMemoryBlock } from '../types/short-term-memory'
import type { AiriCard } from './modules/airi-card'

import { estimateTokens } from '@proj-anima/stage-shared'
import { useBroadcastChannel } from '@vueuse/core'
import { nanoid } from 'nanoid'
import { defineStore, storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import { hasDaemonMemory, listDaemonSummaries, rebuildDaemonShortTermMemory, toShortTermMemoryBlock, upsertDaemonSummaries, type DaemonSummary } from '../composables/daemon-memory'
import { daemonRequest } from '../composables/daemon-rpc'
import { getChatSessionRecordWithHydrate } from '../composables/daemon-sessions'
import { chatSessionsRepo } from '../database/repos/chat-sessions.repo'
import { shortTermMemoryRepo } from '../database/repos/short-term-memory.repo'
import { LOCAL_USER_ID } from '../local-user'
import { extractMessageContent, mergeById } from './chat/session-message-merge'
import { useChatSessionStore } from './chat/session-store'
import { useLLM } from './llm'
import { useAiriCardStore } from './modules/airi-card'
import { useConsciousnessStore } from './modules/consciousness'
import { useLiveSessionStore } from './modules/live-session'
import { useProvidersStore } from './providers'
import { markSyncTombstone } from './sync-tombstones'

interface RebuildResult {
  created: number
  updated: number
  skipped: number
  pruned: number
}

interface DayBucket {
  date: string
  lines: string[]
  messageCount: number
  sessionIds: Set<string>
}

const MAX_SOURCE_CHARS_PER_DAY = 24000
// `stmm.list` clamps `limit` server-side; ask for the ceiling so the daemon is
// the authority for the whole block set rather than the newest page of it.
const DAEMON_SUMMARY_LIST_LIMIT = 500

/** Remove one daemon-owned summary row. Narrow verb; no rebuild side effects. */
async function deleteDaemonSummary(id: string): Promise<boolean> {
  const reply = await daemonRequest<{ deleted?: unknown }>('stmm.delete', { id })
  return reply?.deleted === true
}

function normalizeBlock(block: ShortTermMemoryBlock): ShortTermMemoryBlock {
  return {
    id: String(block.id),
    userId: String(block.userId),
    characterId: String(block.characterId),
    characterName: String(block.characterName),
    date: String(block.date),
    source: block.source === 'automatic' ? 'automatic' : 'rebuilt',
    summary: String(block.summary ?? ''),
    estimatedTokens: Number.isFinite(block.estimatedTokens) ? Number(block.estimatedTokens) : estimateTokens(String(block.summary ?? '')),
    messageCount: Number.isFinite(block.messageCount) ? Number(block.messageCount) : 0,
    sessionCount: Number.isFinite(block.sessionCount) ? Number(block.sessionCount) : 0,
    createdAt: Number.isFinite(block.createdAt) ? Number(block.createdAt) : Date.now(),
    updatedAt: Number.isFinite(block.updatedAt) ? Number(block.updatedAt) : Date.now(),
    universeId: block.universeId,
    sessionId: block.sessionId,
  }
}

function normalizeBlocks(blocks: ShortTermMemoryBlock[]) {
  const normalized = blocks.map(normalizeBlock)
  const uniqueMap = new Map<string, ShortTermMemoryBlock>()

  for (const block of normalized) {
    const key = `${block.userId}:${block.characterId}:${block.date}:${block.universeId || 'global'}`
    const existing = uniqueMap.get(key)
    if (!existing) {
      uniqueMap.set(key, block)
    }
    else {
      // Pick the more complete or newer block
      const existingScore = (existing.updatedAt || existing.createdAt || 0) + (existing.messageCount || 0) * 1000
      const currentScore = (block.updatedAt || block.createdAt || 0) + (block.messageCount || 0) * 1000
      if (currentScore >= existingScore) {
        uniqueMap.set(key, block)
      }
    }
  }

  return Array.from(uniqueMap.values())
}

function formatLocalDayKey(timestamp: number) {
  const date = new Date(timestamp)
  const year = date.getFullYear()
  const month = String(date.getMonth() + 1).padStart(2, '0')
  const day = String(date.getDate()).padStart(2, '0')
  return `${year}-${month}-${day}`
}

function buildCharacterSummaryContext(card: AiriCard) {
  const sections = [
    `Name: ${card.name}`,
    card.nickname?.trim() ? `Nickname: ${card.nickname.trim()}` : '',
    card.description?.trim() ? `Description: ${card.description.trim()}` : '',
    card.systemPrompt?.trim() ? `System Prompt:\n${card.systemPrompt.trim()}` : '',
    card.postHistoryInstructions?.trim() ? `Summary / Memory Instructions:\n${card.postHistoryInstructions.trim()}` : '',
  ].filter(Boolean)

  return sections.join('\n\n')
}

function buildSummarizerMessages(
  card: AiriCard,
  date: string,
  transcript: string,
  targetTokensPerDay: number,
): Message[] {
  return [
    {
      role: 'system',
      content: [
        'You summarize one local-calendar day of chat history into a compact short-term memory block for future session continuity.',
        'Write concise markdown only.',
        'Use the same main language(s) as the chat history for the summary.',
        'Focus on salient events, emotional tone shifts, promises or plans, preferences, facts worth remembering, and unresolved threads.',
        'Do not roleplay. Do not embellish. Do not invent facts. Do not quote large chunks of dialogue.',
        `Aim for roughly ${targetTokensPerDay} tokens or less unless the day is unusually dense.`,
      ].join('\n'),
    },
    {
      role: 'user',
      content: [
        `Character context:\n${buildCharacterSummaryContext(card)}`,
        `Date: ${date}`,
        'Transcript:',
        transcript,
        'Produce a single dense markdown summary block that future sessions can load as hidden continuity context.',
      ].join('\n\n'),
    },
  ]
}

function getYesterdayLocalDayKey() {
  const yesterday = new Date()
  yesterday.setDate(yesterday.getDate() - 1)
  return formatLocalDayKey(yesterday.getTime())
}

export const useShortTermMemoryStore = defineStore('short-term-memory', () => {
  const { cards, activeCardId } = storeToRefs(useAiriCardStore())
  const { activeProvider, activeModel } = storeToRefs(useConsciousnessStore())
  const providersStore = useProvidersStore()
  const llmStore = useLLM()

  const blocks = ref<ShortTermMemoryBlock[]>([])
  const loading = ref(false)
  const rebuilding = ref(false)
  const rebuildProgress = ref('')
  const error = ref<string | null>(null)
  const initializedForUserId = ref<string | null>(null)

  const sortedBlocks = computed(() => {
    const chatSessionStore = useChatSessionStore()
    const targetCharacterId = activeCardId.value
    const activeSessionId = targetCharacterId
      ? (chatSessionStore.getCharacterIndex(targetCharacterId)?.activeSessionId || chatSessionStore.activeSessionId)
      : chatSessionStore.activeSessionId
    const activeSessionMeta = chatSessionStore.getSessionMeta(activeSessionId)
    const currentUniverseId = activeSessionMeta?.universeId || 'global'

    return [...blocks.value]
      .filter(b => (b.universeId || 'global') === currentUniverseId)
      .sort((a, b) => b.date.localeCompare(a.date) || b.updatedAt - a.updatedAt)
  })

  function getCurrentUserId() {
    return LOCAL_USER_ID
  }

  function getCharacterBlocks(characterId: string) {
    return sortedBlocks.value.filter(block => block.characterId === characterId)
  }

  function searchBlocks(input: {
    query: string
    limit?: number
    characterId?: string
  }) {
    const normalizedQuery = input.query.trim().toLowerCase()
    if (!normalizedQuery)
      return []

    const targetCharacterId = input.characterId ?? activeCardId.value ?? ''
    const scopedBlocks = sortedBlocks.value.filter(block => !targetCharacterId || block.characterId === targetCharacterId)

    return scopedBlocks
      .map((block) => {
        const summary = block.summary.toLowerCase()
        const characterName = block.characterName.toLowerCase()
        const date = block.date.toLowerCase()

        let score = 0
        if (summary.includes(normalizedQuery))
          score += 3
        if (characterName.includes(normalizedQuery))
          score += 1
        if (date.includes(normalizedQuery))
          score += 1

        return {
          block,
          score,
        }
      })
      .filter(item => item.score > 0)
      .sort((a, b) => b.score - a.score || b.block.date.localeCompare(a.block.date) || b.block.updatedAt - a.block.updatedAt)
      .slice(0, Math.max(1, Math.min(input.limit ?? 5, 10)))
      .map(item => item.block)
  }

  const { data: stmSyncSignal, post: broadcastStmSync } = useBroadcastChannel({ name: 'airi:short-term-memory-sync' })

  watch(stmSyncSignal, (val) => {
    if (val) {
      console.info('[ShortTermMemory] Received short-term memory sync signal, reloading...')
      void load(true, true)
    }
  })

  /**
   * Merge one page of daemon-owned rows into the locally known blocks.
   *
   * R-047 rows carry character/universe scope, but the local cache stays
   * authoritative while scoped rows round-trip: a row only describes a block
   * the cache already knows (matched by id) or is dropped, and scope always
   * comes from the local block — the daemon is the authority for the
   * *content* of a block, never for which card or universe it belongs to.
   */
  function mergeDaemonSummaries(local: ShortTermMemoryBlock[], summaries: DaemonSummary[]) {
    if (summaries.length === 0)
      return local

    const byId = new Map(local.map(block => [block.id, block]))
    for (const summary of summaries) {
      const existing = byId.get(summary.id)
      if (!existing)
        continue
      byId.set(summary.id, normalizeBlock(toShortTermMemoryBlock(summary, {
        userId: existing.userId,
        characterId: existing.characterId,
        characterName: existing.characterName,
        source: existing.source,
        messageCount: existing.messageCount,
        updatedAt: existing.updatedAt,
        universeId: existing.universeId,
        sessionId: existing.sessionId,
      })))
    }
    return [...byId.values()]
  }

  async function load(force = false, silent = false) {
    const currentUserId = getCurrentUserId()
    if ((!force && initializedForUserId.value === currentUserId) || loading.value)
      return

    if (!silent)
      loading.value = true
    error.value = null

    try {
      const cached = normalizeBlocks(await shortTermMemoryRepo.getAll(currentUserId) ?? [])
      // Daemon first: `stmm.list` is the authority for block bodies. The local
      // IndexedDB copy stays the cache/fallback for stage-web and for a
      // temporarily unreachable gateway.
      let next = cached
      if (hasDaemonMemory()) {
        try {
          next = normalizeBlocks(mergeDaemonSummaries(cached, await listDaemonSummaries(DAEMON_SUMMARY_LIST_LIMIT)))
        }
        catch (daemonError) {
          console.error('[ShortTermMemory] Daemon summary list unavailable; using local cache', daemonError)
        }
      }
      blocks.value = next
      initializedForUserId.value = currentUserId
    }
    catch (loadError) {
      error.value = loadError instanceof Error ? loadError.message : String(loadError)
      throw loadError
    }
    finally {
      if (!silent)
        loading.value = false
    }
  }

  /**
   * Write generated or deleted blocks through the daemon.
   *
   * `stmm.upsert` is the only daemon write verb for summaries: it replaces a
   * row by id (so re-sending a regenerated block is idempotent) and has no
   * delete, which is why a local delete is expressed as the remaining snapshot
   * plus a prune. Chunking and the empty-batch guard live in the daemon-memory
   * helper `upsertDaemonSummaries`.
   */
  async function persistToDaemon(snapshot: ShortTermMemoryBlock[]) {
    return await upsertDaemonSummaries(snapshot)
  }

  async function persist(nextBlocks: ShortTermMemoryBlock[]) {
    const currentUserId = getCurrentUserId()
    // NOTICE: Re-read the repo and union by id before writing — both the chat window and the
    // main stage persist full snapshots, so blind last-write-wins would drop the other
    // window's blocks. Local deletes (ids in memory but filtered out here) are mergeById-tombstoned
    // for the repo re-read, and marked in the device-local sync tombstone store so the BYOS
    // merge cannot resurrect them either. Saves are still whole-array; no per-entry keys yet.
    const nextIds = new Set(nextBlocks.map(b => b.id))
    const removedIds = new Set(blocks.value.map(b => b.id).filter(id => !nextIds.has(id)))
    if (removedIds.size > 0)
      await markSyncTombstone(`local:memory/short-term/${currentUserId}`, [...removedIds])
    const stored = await shortTermMemoryRepo.getAll(currentUserId).catch(() => null) ?? []
    const merged = mergeById(stored, nextBlocks, removedIds)
    const snapshot = normalizeBlocks(JSON.parse(JSON.stringify(merged)) as ShortTermMemoryBlock[])

    try {
      await shortTermMemoryRepo.saveAll(currentUserId, snapshot)
      blocks.value = snapshot
      initializedForUserId.value = currentUserId
      broadcastStmSync(Date.now())
    }
    catch (persistError) {
      console.error('[ShortTermMemory] Failed to persist short-term blocks.', {
        userId: currentUserId,
        blockCount: snapshot.length,
        firstBlock: snapshot[0],
        lastBlock: snapshot.at(-1),
        error: persistError,
      })
      throw persistError
    }

    if (hasDaemonMemory()) {
      try {
        await persistToDaemon(snapshot)
      }
      catch (daemonError) {
        // The local snapshot is already durable; a temporarily unreachable
        // gateway must not fail the user's save. The next load re-lists.
        console.error('[ShortTermMemory] Failed to mirror short-term blocks to the daemon; local snapshot retained', daemonError)
      }
    }
  }

  async function collectCharacterDayBuckets(characterId: string, universeId = 'global') {
    const currentUserId = getCurrentUserId()
    const index = await chatSessionsRepo.getIndex(currentUserId) as ChatSessionsIndex | null
    const characterIndex = index?.characters?.[characterId]
    if (!characterIndex)
      return []

    const buckets = new Map<string, DayBucket>()
    const sessionIds = Object.keys(characterIndex.sessions)

    for (const sessionId of sessionIds) {
      const meta = characterIndex.sessions[sessionId]
      if ((meta.universeId || 'global') !== universeId)
        continue

      const record = await getChatSessionRecordWithHydrate(sessionId, meta)
      if (!record)
        continue

      for (const message of record.messages) {
        if ((message.role !== 'user' && message.role !== 'assistant') || !message.createdAt)
          continue

        const content = extractMessageContent(message).trim()
        if (!content)
          continue

        const card = cards.value.get(characterId)
        const roleLabel = message.role === 'user' ? 'User' : card?.name || 'Assistant'
        const date = formatLocalDayKey(message.createdAt)
        const bucket = buckets.get(date) ?? {
          date,
          lines: [],
          messageCount: 0,
          sessionIds: new Set<string>(),
        }

        bucket.lines.push(`${roleLabel}: ${content}`)
        bucket.messageCount += 1
        bucket.sessionIds.add(sessionId)
        buckets.set(date, bucket)
      }
    }

    return [...buckets.values()].sort((a, b) => a.date.localeCompare(b.date))
  }

  async function summarizeBucket(
    characterId: string,
    card: AiriCard,
    provider: ChatProvider,
    modelId: string,
    bucket: DayBucket,
    source: ShortTermMemoryBlock['source'],
    options?: { tokenBudgetPerDay?: number, universeId?: string, sessionId?: string },
  ) {
    const transcript = bucket.lines.join('\n').slice(0, MAX_SOURCE_CHARS_PER_DAY)
    if (!transcript.trim())
      return null

    const budget = options?.tokenBudgetPerDay ?? card?.extensions?.airi?.shortTermMemory?.tokenBudgetPerDay ?? 1000
    const response = await llmStore.generate(modelId, provider, buildSummarizerMessages(
      card,
      bucket.date,
      transcript,
      budget,
    ))
    useLiveSessionStore().recordInferenceUsage(response.usage)

    const summary = (response.text || '').trim()
    if (!summary)
      return null

    const currentUserId = getCurrentUserId()
    const chatSessionStore = useChatSessionStore()
    const activeSessionId = options?.sessionId !== undefined
      ? options.sessionId
      : (characterId
          ? (chatSessionStore.getCharacterIndex(characterId)?.activeSessionId || chatSessionStore.activeSessionId)
          : chatSessionStore.activeSessionId)
    const activeSessionMeta = chatSessionStore.getSessionMeta(activeSessionId)

    const resolvedUniverseId = options?.universeId !== undefined ? options.universeId : (activeSessionMeta?.universeId || 'global')
    const resolvedSessionId = options?.sessionId !== undefined ? options.sessionId : activeSessionId

    const existingBlock = blocks.value.find(block => block.userId === currentUserId && block.characterId === characterId && block.date === bucket.date && (block.universeId || 'global') === resolvedUniverseId)
    const now = Date.now()

    return {
      id: existingBlock?.id ?? nanoid(),
      userId: currentUserId,
      characterId,
      characterName: card.name,
      date: bucket.date,
      source,
      summary,
      estimatedTokens: estimateTokens(summary),
      messageCount: bucket.messageCount,
      sessionCount: bucket.sessionIds.size,
      createdAt: existingBlock?.createdAt ?? now,
      updatedAt: now,
      universeId: resolvedUniverseId,
      sessionId: resolvedSessionId,
    } satisfies ShortTermMemoryBlock
  }

  async function rebuildFromHistory(characterId: string, options?: { tokenBudgetPerDay?: number, universeId?: string }) {
    await load()

    const card = cards.value.get(characterId)
    if (!card)
      throw new Error('Selected character could not be resolved for short-term rebuild.')

    const providerId = card.extensions?.airi?.modules?.consciousness?.provider || activeProvider.value
    const modelId = card.extensions?.airi?.modules?.consciousness?.model || activeModel.value
    if (!providerId || !modelId)
      throw new Error('No chat provider/model is available for short-term rebuild.')
    if (hasDaemonMemory()) {
      rebuilding.value = true
      error.value = null
      rebuildProgress.value = 'Rebuilding short-term memory...'
      try {
        // Scope stamps (R-047): daemon buckets sessions per character/universe.
        const scopedStore = useChatSessionStore()
        const scopedUniverseId = options?.universeId !== undefined ? options.universeId : (scopedStore.getSessionMeta(scopedStore.getCharacterIndex(characterId)?.activeSessionId || scopedStore.activeSessionId)?.universeId || 'global')
        const result = await rebuildDaemonShortTermMemory({ providerId, model: modelId, characterId, universeId: scopedUniverseId })
        await load(true)
        return { created: result.created, updated: result.updated, skipped: result.skipped, pruned: result.pruned } satisfies RebuildResult
      }
      catch (rebuildError) {
        error.value = rebuildError instanceof Error ? rebuildError.message : String(rebuildError)
        throw rebuildError
      }
      finally {
        rebuilding.value = false
        rebuildProgress.value = ''
      }
    }

    const provider = await providersStore.getProviderInstance<ChatProvider>(providerId)
    if (!provider)
      throw new Error(`Failed to resolve provider instance for "${providerId}".`)

    rebuilding.value = true
    error.value = null
    rebuildProgress.value = 'Loading chat history...'

    const chatSessionStore = useChatSessionStore()
    const activeSessionId = chatSessionStore.getCharacterIndex(characterId)?.activeSessionId || chatSessionStore.activeSessionId
    const activeSessionMeta = chatSessionStore.getSessionMeta(activeSessionId)
    const currentUniverseId = options?.universeId !== undefined ? options.universeId : (activeSessionMeta?.universeId || 'global')

    try {
      const currentUserId = getCurrentUserId()
      const days = await collectCharacterDayBuckets(characterId, currentUniverseId)

      if (days.length === 0)
        return { created: 0, updated: 0, skipped: 0, pruned: 0 } satisfies RebuildResult

      const nextBlocks = [...blocks.value]
      let created = 0
      let updated = 0
      let skipped = 0

      for (const [index, bucket] of days.entries()) {
        rebuildProgress.value = `Summarizing ${bucket.date} (${index + 1} / ${days.length})...`

        // NOTICE: rebuild is deliberately capped per day to prevent one pathological chat day
        // from exploding prompt size and stalling the whole recovery pass.
        const nextBlock = await summarizeBucket(characterId, card, provider, modelId, bucket, 'rebuilt', { ...options, universeId: currentUniverseId })
        if (!nextBlock) {
          skipped += 1
          continue
        }

        const existingIndex = nextBlocks.findIndex(block => block.userId === currentUserId && block.characterId === characterId && block.date === bucket.date && (block.universeId || 'global') === currentUniverseId)

        if (existingIndex >= 0) {
          nextBlocks.splice(existingIndex, 1, nextBlock)
          updated += 1
        }
        else {
          nextBlocks.push(nextBlock)
          created += 1
        }

        // NOTICE: persist each completed block immediately so long rebuilds don't lose all
        // progress if a later day or IndexedDB write fails.
        await persist(nextBlocks)
      }
      return { created, updated, skipped, pruned: 0 } satisfies RebuildResult
    }
    catch (rebuildError) {
      error.value = rebuildError instanceof Error ? rebuildError.message : String(rebuildError)
      throw rebuildError
    }
    finally {
      rebuilding.value = false
      rebuildProgress.value = ''
    }
  }

  async function rebuildToday(characterId: string, options?: { tokenBudgetPerDay?: number, universeId?: string }): Promise<boolean> {
    await load()

    const card = cards.value.get(characterId)
    if (!card)
      throw new Error('Selected character could not be resolved for rebuild today.')

    const providerId = card.extensions?.airi?.modules?.consciousness?.provider || activeProvider.value
    const modelId = card.extensions?.airi?.modules?.consciousness?.model || activeModel.value
    if (!providerId || !modelId)
      throw new Error('No chat provider/model is available for rebuild today.')
    // (provider/model already validated above)

    if (hasDaemonMemory()) {
      rebuilding.value = true
      error.value = null
      rebuildProgress.value = 'Rebuilding short-term memory...'
      try {
        // Scope stamps (R-047): daemon buckets sessions per character/universe.
        const scopedStore = useChatSessionStore()
        const scopedUniverseId = options?.universeId !== undefined ? options.universeId : (scopedStore.getSessionMeta(scopedStore.getCharacterIndex(characterId)?.activeSessionId || scopedStore.activeSessionId)?.universeId || 'global')
        await daemonRequest<{ created?: unknown, updated?: unknown, skipped?: unknown, pruned?: unknown }>('stmm.rebuild_today', { provider_id: providerId, model: modelId, character_id: characterId, ...(scopedUniverseId && scopedUniverseId !== 'global' ? { universe_id: scopedUniverseId } : {}) })
        await load(true)
        return true
      }
      catch (rebuildError) {
        error.value = rebuildError instanceof Error ? rebuildError.message : String(rebuildError)
        throw rebuildError
      }
      finally {
        rebuilding.value = false
        rebuildProgress.value = ''
      }
    }

    const provider = await providersStore.getProviderInstance<ChatProvider>(providerId)
    if (!provider)
      throw new Error(`Failed to resolve provider instance for "${providerId}".`)

    rebuilding.value = true
    error.value = null
    const targetDate = formatLocalDayKey(Date.now())
    rebuildProgress.value = `Summarizing today (${targetDate})...`

    const chatSessionStore = useChatSessionStore()
    const activeSessionId = chatSessionStore.getCharacterIndex(characterId)?.activeSessionId || chatSessionStore.activeSessionId
    const activeSessionMeta = chatSessionStore.getSessionMeta(activeSessionId)
    const currentUniverseId = options?.universeId !== undefined ? options.universeId : (activeSessionMeta?.universeId || 'global')

    try {
      const dayBucket = (await collectCharacterDayBuckets(characterId, currentUniverseId)).find(bucket => bucket.date === targetDate)
      if (!dayBucket) {
        throw new Error(`No messages found for today (${targetDate}) to summarize.`)
      }

      const nextBlock = await summarizeBucket(characterId, card, provider, modelId, dayBucket, 'rebuilt', { ...options, universeId: currentUniverseId })
      if (!nextBlock)
        return false

      const currentUserId = getCurrentUserId()
      const nextBlocks = [...blocks.value]
      const existingIndex = nextBlocks.findIndex(block => block.userId === currentUserId && block.characterId === characterId && block.date === targetDate && (block.universeId || 'global') === currentUniverseId)

      if (existingIndex >= 0) {
        nextBlocks.splice(existingIndex, 1, nextBlock)
      }
      else {
        nextBlocks.push(nextBlock)
      }

      await persist(nextBlocks)
      return true
    }
    catch (rebuildError) {
      error.value = rebuildError instanceof Error ? rebuildError.message : String(rebuildError)
      throw rebuildError
    }
    finally {
      rebuilding.value = false
      rebuildProgress.value = ''
    }
  }

  const runningEnsure = new Map<string, Promise<boolean>>()

  async function ensureYesterdayBlock(characterId: string, options?: { tokenBudgetPerDay?: number, universeId?: string }) {
    const chatSessionStore = useChatSessionStore()
    const activeSessionId = chatSessionStore.getCharacterIndex(characterId)?.activeSessionId || chatSessionStore.activeSessionId
    const activeSessionMeta = chatSessionStore.getSessionMeta(activeSessionId)
    const currentUniverseId = options?.universeId !== undefined ? options.universeId : (activeSessionMeta?.universeId || 'global')

    const key = `${characterId}:${currentUniverseId}`
    if (runningEnsure.has(key)) {
      return runningEnsure.get(key)!
    }

    const promise = (async () => {
      await load()

      const card = cards.value.get(characterId)
      if (!card)
        return false

      const targetDate = getYesterdayLocalDayKey()
      const existingBlock = blocks.value.find(block => block.characterId === characterId && block.date === targetDate && (block.universeId || 'global') === currentUniverseId)
      if (existingBlock)
        return false

      const providerId = card.extensions?.airi?.modules?.consciousness?.provider || activeProvider.value
      const modelId = card.extensions?.airi?.modules?.consciousness?.model || activeModel.value
      if (!providerId || !modelId)
        return false

      const provider = await providersStore.getProviderInstance<ChatProvider>(providerId)
      if (!provider)
        return false

      if (hasDaemonMemory()) {
        try {
          // Scope stamps (R-047): daemon buckets sessions per character/universe.
          const reply = await daemonRequest<{ created?: unknown }>('stmm.ensure_yesterday', { provider_id: providerId, model: modelId, character_id: characterId, ...(currentUniverseId !== 'global' ? { universe_id: currentUniverseId } : {}) })
          await load(true)
          return reply?.created === true
        }
        catch (ensureError) {
          error.value = ensureError instanceof Error ? ensureError.message : String(ensureError)
          throw ensureError
        }
      }

      const dayBucket = (await collectCharacterDayBuckets(characterId, currentUniverseId)).find(bucket => bucket.date === targetDate)
      if (!dayBucket)
        return false

      const nextBlock = await summarizeBucket(characterId, card, provider, modelId, dayBucket, 'automatic', { ...options, universeId: currentUniverseId })
      if (!nextBlock)
        return false

      const currentUserId = getCurrentUserId()
      const nextBlocks = [...blocks.value]
      const existingIndex = nextBlocks.findIndex(block => block.userId === currentUserId && block.characterId === characterId && block.date === targetDate && (block.universeId || 'global') === currentUniverseId)

      if (existingIndex >= 0) {
        nextBlocks.splice(existingIndex, 1, nextBlock)
      }
      else {
        nextBlocks.push(nextBlock)
      }

      await persist(nextBlocks)
      return true
    })()

    runningEnsure.set(key, promise)
    try {
      return await promise
    }
    finally {
      runningEnsure.delete(key)
    }
  }

  async function deleteBlock(blockId: string): Promise<boolean> {
    await load()
    const targetIndex = blocks.value.findIndex(b => b.id === blockId)
    if (targetIndex < 0)
      return false

    // ROOT CAUSE:
    //
    // `stmm.upsert` only replaces by id and `stmm.rebuild` prunes by age, so
    // re-sending the surviving snapshot left a deleted summary row in the
    // daemon; a reload (or any client that reads the daemon directly)
    // resurrected it. Delete the daemon row explicitly through `stmm.delete`.
    const nextBlocks = blocks.value.filter(b => b.id !== blockId)
    if (hasDaemonMemory()) {
      // Delete on the daemon first: never remove the local copy when the
      // daemon call fails, so a transient failure cannot silently fork state.
      try {
        const deleted = await deleteDaemonSummary(blockId)
        if (!deleted)
          console.warn('[ShortTermMemory] Daemon summary was already absent', blockId)
      }
      catch (daemonError) {
        console.error('[ShortTermMemory] Daemon delete failed; keeping the local block', daemonError)
        throw daemonError
      }
    }
    await persist(nextBlocks)
    return true
  }

  return {
    activeCardId,
    blocks: sortedBlocks,
    loading,
    rebuilding,
    rebuildProgress,
    error,
    load,
    getCharacterBlocks,
    searchBlocks,
    rebuildFromHistory,
    rebuildToday,
    ensureYesterdayBlock,
    deleteBlock,
    summarizeBucket,
    persist,
  }
})