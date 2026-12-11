import type { ChatHistoryItem, ChatStreamEvent } from '../../types/chat'
import type { ChatSessionMeta, ChatSessionRecord, ChatSessionsExport, ChatSessionsIndex } from '../../types/chat-session'

import { debug, isStageTamagotchi } from '@proj-anima/stage-shared'
import { useBroadcastChannel, watchDebounced } from '@vueuse/core'
import { nanoid } from 'nanoid'
import { defineStore, storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'
import { toast } from 'vue-sonner'
import { hasDaemon } from '../../composables/daemon-rpc'
import {
  activateDaemonSession,
  autoTitleDaemonSession,
  createDaemonSession,
  deleteDaemonSession,
  exportDaemonSession,
  forkDaemonSession,
  importDaemonSession,
  listDaemonSessions,
  parseDaemonSessionJsonl,
  setDaemonSessionUniverse,
} from '../../composables/daemon-sessions'

import { chatSessionsRepo } from '../../database/repos/chat-sessions.repo'
import { echoChipsRepo } from '../../database/repos/echo-chips.repo'
import { shortTermMemoryRepo } from '../../database/repos/short-term-memory.repo'
import { textJournalRepo } from '../../database/repos/text-journal.repo'
import { storage } from '../../database/storage'
import { layeredMemory } from '../../libs/search/layered-memory'
import { LOCAL_USER_ID } from '../../local-user'
import { useBackgroundStore } from '../background'
import { useEchoesStore } from '../echo-chips'
import { useMemoryLifetimeStore } from '../memory-lifetime'
import { useShortTermMemoryStore } from '../memory-short-term'
import { useTextJournalStore } from '../memory-text-journal'
import { useAiriCardStore } from '../modules/airi-card'
import { markSyncTombstone } from '../sync-tombstones'
import { CHAT_STREAM_CHANNEL_NAME } from './constants'
import { stripLargeInlineImagesForPersistence } from './message-sanitizer'
import { updateRecentTopics } from './recent-topics'
import { extractMessageContent, mergeLoadedSessionMessages } from './session-message-merge'

export const useChatSessionStore = defineStore('chat-session', () => {
  const { activeCardId, systemPrompt } = storeToRefs(useAiriCardStore())
  const shortTermMemory = useShortTermMemoryStore()
  const lifetimeMemory = useMemoryLifetimeStore()

  // NOTICE: This BroadcastChannel reuses the same channel as context-bridge to notify
  // other windows (e.g. chatbox) that session data changed and they should reload from DB.
  const { post: broadcastStreamEvent, data: incomingSessionUpdate, close: closeStreamChannel } = useBroadcastChannel<ChatStreamEvent, ChatStreamEvent>({ name: CHAT_STREAM_CHANNEL_NAME })

  // Strategy E (single teardown ledger — exactly ONE dispose per module):
  // without this, HMR re-evaluation duplicates the channel instance and every
  // session update is handled twice (double reloads/persists). Watches stay on
  // the Pinia effect scope (full 0C); the channel is the multiplying native.
  // No-op in production/test (import.meta.hot is undefined).
  if (import.meta.hot) {
    import.meta.hot.dispose(() => {
      try {
        closeStreamChannel()
      }
      catch (err) {
        debug('[ChatSession:HMR] BroadcastChannel close during HMR dispose failed:', err)
      }
    })
  }

  const isMainWindow = !isStageTamagotchi()
    || (typeof window !== 'undefined' && (
      window.location.hash === ''
      || window.location.hash === '#/'
      || window.location.hash === '#'
      || window.location.hash.startsWith('#/chat')
    ))

  const activeSessionId = ref<string>('')
  const sessionMessages = ref<Record<string, ChatHistoryItem[]>>({})
  const sessionMetas = ref<Record<string, ChatSessionMeta>>({})
  const sessionGenerations = ref<Record<string, number>>({})
  const index = ref<ChatSessionsIndex | null>(null)

  const ready = ref(false)
  const isReady = computed(() => ready.value)
  const initializing = ref(false)
  let initializePromise: Promise<void> | null = null

  let persistQueue = Promise.resolve()
  const loadedSessions = new Set<string>()
  const loadingSessions = new Map<string, Promise<void>>()
  let ensuringSessionPromise: Promise<void> | null = null
  // Reactive flag so external stores (e.g. proactivity) can gate on card-switch completion.
  const isEnsuringSession = ref(false)

  // NOTICE (T3-1b): user scoping deliberately retired. This install
  // has exactly one user (LOCAL_USER_ID is a compile-time constant)
  // and the daemon session list is global with no user dimension.
  // index.userId survives only as the chatSessionsRepo index-key and
  // sync-tombstone compatibility stamp; loadIndexForUser keeps its
  // parameter for existing callers and stored keys, not as a
  // multi-user boundary.
  function getCurrentUserId() {
    return LOCAL_USER_ID
  }

  function getCurrentCharacterId() {
    return activeCardId.value || 'relu'
  }

  function enqueuePersist(task: () => Promise<void>) {
    persistQueue = persistQueue.then(task, task)
    return persistQueue
  }

  function ensureSessionMessageIds(sessionId: string) {
    const current = sessionMessages.value[sessionId] ?? []
    let changed = false
    const next = current.map((message) => {
      if (message.id)
        return message
      changed = true
      return {
        ...message,
        id: nanoid(),
      }
    })

    if (changed) {
      sessionMessages.value[sessionId] = next
      // NOTICE: We do NOT persist here to avoid infinite loops,
      // but we return the modified array.
    }
    return next
  }

  function buildShortTermMemoryContext(characterId = getCurrentCharacterId()) {
    if (!characterId)
      return ''
    const cardStore = useAiriCardStore()
    const card = cardStore.getCard(characterId)
    if (card?.extensions?.airi?.shortTermMemory?.enabled === false)
      return ''
    const limit = card?.extensions?.airi?.shortTermMemory?.windowSize ?? 3
    const blocks = shortTermMemory.getCharacterBlocks(characterId).slice(0, limit)
    if (blocks.length === 0)
      return ''

    return [
      '[PAST CONTINUITY / DAILY SUMMARIES]',
      'The following daily continuity blocks were distilled from recent chat history from previous days. Use them as background continuity context:',
      ...blocks.map(block => `Date: ${block.date}\n${block.summary}`),
    ].join('\n\n')
  }

  function buildLifetimeMemoryContext(characterId = getCurrentCharacterId(), universeId?: string) {
    if (!characterId)
      return ''
    const cardStore = useAiriCardStore()
    const card = cardStore.getCard(characterId)
    if (card?.extensions?.airi?.lifetimeMemory?.enabled === false)
      return ''
    const resolvedUniverseId = universeId
      ?? sessionMetas.value[activeSessionId.value]?.universeId
      ?? 'global'
    const artifact = lifetimeMemory.getArtifact(characterId, resolvedUniverseId)
    const distilledContent = artifact?.distilledContent?.trim()
    if (!distilledContent)
      return ''

    return [
      '[LIFETIME RELATIONSHIP ARTIFACT]',
      'The following distilled long-horizon continuity block represents the durable relationship context for this character. Use it as background continuity alongside recent short-term memory:',
      distilledContent,
    ].join('\n\n')
  }

  function generateInitialMessageFromPrompt(prompt: string, _characterId = getCurrentCharacterId()) {
    return {
      role: 'system',
      content: prompt,
      id: nanoid(),
      createdAt: Date.now(),
    } satisfies ChatHistoryItem
  }

  function generateInitialMessage() {
    return generateInitialMessageFromPrompt(systemPrompt.value, getCurrentCharacterId())
  }

  function ensureGeneration(sessionId: string) {
    if (sessionGenerations.value[sessionId] === undefined)
      sessionGenerations.value[sessionId] = 0
  }

  // NOTICE (T-final degraded replay): index-known IDB-only sessions
  // (written while the daemon was down/unsigned) replay to the
  // daemon on init — mergeDaemonSessionsOnInit re-imports every index
  // session absent from its sessions.list result (see
  // replayDegradedSessionsOnInit), so degraded writes reach daemon
  // custody without a user visit to that timeline.
  //
  // Lost-index guarantee (T-final fidelity 2a): every new-session
  // write path in this store persists the index entry BEFORE the
  // chatSessionsRepo.saveSession body write. persistSession,
  // createSession, the unopened branch of renameSession, and
  // migrateSessionUniverse await persistIndex() first and skip the
  // body write when it fails (console.error + fail-soft return;
  // in-memory state is kept so the next persist retries).
  // importSessions already saved the payload index before its body
  // writes. The loadSession hydrate leg needs no guard of its own:
  // it only runs for an id getSessionMeta already resolved, i.e. an
  // index entry persisted at adoption/creation, so its cache write
  // cannot orphan. A crash between the index write and the body
  // write therefore leaves at worst an index entry pointing at the
  // previous record (or no record yet for a new session) — states
  // the merge/replay tail tolerates — never an invisible orphan.
  //
  // Residuals (why this scan stays): (1) legacy lost-index orphans —
  // IDB records written before this guarantee whose index entry was
  // lost; this key scan finds them by key and re-indexes them in
  // loadIndexForUser before the merge/replay tail, so they still
  // replay on the same init. The 'default'→'relu' record rewrite
  // below only updates such a pre-existing record in place and
  // cannot create an orphan. (2) Structured-field fidelity: daemon
  // JSONL carries text only, so a crash after a daemon import but
  // before the IDB cache save loses structured fields on rehydrate
  // (text survives via sessions.export). (3) Direct IDB consumers:
  // 8 consumers read chatSessionsRepo records directly, bypassing
  // the daemon/index, so the IDB cache stays load-bearing even when
  // the daemon holds custody. (4) Stage-web: hasDaemon() is
  // permanently false there, IDB is the sole store, and the replay
  // tail no-ops — this scan remains its only orphan recovery.
  // Retire this path only when a scan covers lost-index records on
  // every surface.
  async function reconstructIndexFromIndexedDB(currentUserId: string) {
    try {
      const rawLocalKeys = await storage.getKeys('local')
      const localKeys = rawLocalKeys.map((fullKey) => {
        if (fullKey.startsWith('local:airi-local:')) {
          const relative = fullKey.substring('local:airi-local:'.length)
          return `local:${relative.replace(/:/g, '/')}`
        }
        if (fullKey.startsWith('local:')) {
          const relative = fullKey.substring('local:'.length)
          return `local:${relative.replace(/:/g, '/')}`
        }
        return null
      }).filter((k): k is string => k !== null)

      const sessionKeys = localKeys.filter(k => k.startsWith('local:chat/sessions/'))
      if (sessionKeys.length === 0)
        return

      let changed = false
      if (!index.value) {
        index.value = {
          userId: currentUserId,
          characters: {},
        }
      }

      for (const key of sessionKeys) {
        const sessionId = key.substring('local:chat/sessions/'.length)
        if (!sessionId)
          continue

        // Retrieve the record to get its meta (characterId, createdAt, etc.)
        const record = await chatSessionsRepo.getSession(sessionId)
        if (!record || !record.meta)
          continue

        // NOTICE: Legacy 'default' ghost ID migration — sessions created before
        // 7178d242a carry characterId 'default'; fold them into 'relu'.
        let charId = record.meta.characterId || 'relu'
        if (charId === 'default') {
          charId = 'relu'
          if (record.meta.characterId !== charId) {
            record.meta = { ...record.meta, characterId: charId }
            void chatSessionsRepo.saveSession(sessionId, record).catch(() => {})
          }
        }
        if (!index.value.characters[charId]) {
          index.value.characters[charId] = {
            activeSessionId: sessionId,
            sessions: {},
          }
          changed = true
        }

        const charIndex = index.value.characters[charId]
        if (!charIndex.sessions[sessionId]) {
          debug(`[ChatSessionStore] Reconstructing index entry for orphaned session: ${sessionId}`)
          charIndex.sessions[sessionId] = {
            sessionId,
            userId: currentUserId,
            characterId: charId,
            title: record.meta.title,
            messageCount: record.messages?.length || record.meta.messageCount || 0,
            createdAt: record.meta.createdAt || Date.now(),
            updatedAt: record.meta.updatedAt || Date.now(),
          }
          changed = true
        }
      }

      if (changed) {
        debug('[ChatSessionStore] Reconstructed index entries successfully. Saving index...')
        await persistIndex()
      }
    }
    catch (err) {
      console.error('[ChatSessionStore] Failed to reconstruct index from IndexedDB:', err)
    }
  }

  async function loadIndexForUser(currentUserId: string) {
    const stored = await chatSessionsRepo.getIndex(currentUserId)
    index.value = stored ?? {
      userId: currentUserId,
      characters: {},
    }
    // NOTICE: Fold legacy `characters['default']` index into `characters['relu']`
    // so pre-rename timelines stay attached. Never delete user timelines.
    if (index.value?.characters?.default) {
      const legacy = index.value.characters.default
      const targetKey = 'relu'
      if (!index.value.characters[targetKey]) {
        index.value.characters[targetKey] = { activeSessionId: '', sessions: {} }
      }
      const target = index.value.characters[targetKey]
      for (const [sid, meta] of Object.entries(legacy.sessions || {})) {
        if (!target.sessions[sid]) {
          target.sessions[sid] = { ...(meta as any), characterId: targetKey }
        }
      }
      if (!target.activeSessionId && legacy.activeSessionId)
        target.activeSessionId = legacy.activeSessionId
      delete (index.value.characters as any).default
      void persistIndex()
    }
    await reconstructIndexFromIndexedDB(currentUserId)
  }

  function getCharacterIndex(characterId: string) {
    if (!index.value)
      return null
    return index.value.characters[characterId] ?? null
  }

  function getSessionDisplayTitle(sessionId: string, characterId?: string): string {
    const meta = sessionMetas.value[sessionId]
    if (meta?.title && meta.title !== 'Untitled Timeline')
      return meta.title

    const charId = characterId || meta?.characterId || getCurrentCharacterId()
    const charIndex = getCharacterIndex(charId)
    const indexed = charIndex?.sessions?.[sessionId]
    if (indexed?.title && indexed.title !== 'Untitled Timeline')
      return indexed.title

    const sessions = charIndex ? Object.values(charIndex.sessions) : []
    const sorted = [...sessions].sort((a, b) => (a.createdAt || 0) - (b.createdAt || 0))
    const foundIdx = sorted.findIndex(s => s.sessionId === sessionId)
    const orderNumber = foundIdx >= 0 ? foundIdx + 1 : 1
    const shortHash = sessionId ? sessionId.slice(0, 5) : ''
    return shortHash ? `Timeline ${orderNumber} (${shortHash})` : `Timeline ${orderNumber}`
  }

  async function persistIndex() {
    if (!index.value)
      return
    const snapshot = JSON.parse(JSON.stringify(index.value)) as ChatSessionsIndex
    await enqueuePersist(async () => {
      await chatSessionsRepo.saveIndex(snapshot)
      broadcastStreamEvent({ type: 'index-refreshed', userId: snapshot.userId })
    })
  }
  // NOTICE: Session custody (terminal T3-1b flip). When hasDaemon(),
  // the daemon is the write authority: sessions.import is awaited
  // FIRST inside the persist queue (see persistSession), and the
  // IndexedDB save that follows is a read cache (the full-fidelity
  // local copy loadSession and direct repo consumers such as echo
  // chips and the memory stores read) plus the degraded-mode write.
  // When hasDaemon() is false (stage-web, unsigned, daemon never
  // dialed) or the import fails, the IDB write alone is the write
  // (degraded local-only mode) and the session stays unmarked so
  // the next persist retries daemon-first.
  // The per-character active-session index stays TS-owned; the
  // daemon's single global active session is a hint only (see
  // composables/daemon-sessions.ts). Daemon ids minted by
  // sessions.create/fork are bookkeeping rows, never adopted:
  // local nanoid ids cross only via sessions.import, which
  // preserves ids.
  const daemonMirroredSessionIds = new Set<string>()

  function sessionToDaemonJsonl(meta: ChatSessionMeta, messages: ChatHistoryItem[]): string {
    const header = {
      type: 'session',
      session: {
        id: meta.sessionId,
        title: meta.title || 'New chat',
        created_at: meta.createdAt,
        updated_at: meta.updatedAt,
        metadata: {
          characterId: meta.characterId,
          universeId: meta.universeId || 'global',
          ...(meta.napPeerId ? { napPeerId: meta.napPeerId } : {}),
          localSessionId: meta.sessionId,
        },
      },
    }
    const lines = messages.map((message) => {
      const role = typeof message.role === 'string' && message.role ? message.role : 'user'
      const content = typeof message.content === 'string' ? message.content : JSON.stringify(message.content ?? '')
      return JSON.stringify({
        type: 'message',
        message: {
          id: message.id || nanoid(),
          session_id: meta.sessionId,
          role,
          content,
          created_at: message.createdAt ?? meta.createdAt,
          metadata: {},
        },
      })
    })
    return [JSON.stringify(header), ...lines].join('\n') + '\n'
  }

  async function mirrorCreateToDaemon(meta: ChatSessionMeta): Promise<void> {
    if (!hasDaemon() || daemonMirroredSessionIds.has(meta.sessionId))
      return
    try {
      await createDaemonSession({
        title: meta.title,
        characterId: meta.characterId,
        universeId: meta.universeId === 'global' ? undefined : meta.universeId,
        metadata: { localSessionId: meta.sessionId, ...(meta.napPeerId ? { napPeerId: meta.napPeerId } : {}) },
      })
      daemonMirroredSessionIds.add(meta.sessionId)
    }
    catch (err) {
      console.error('[ChatSessionStore] Failed to mirror session create to daemon:', err)
    }
  }

  async function mirrorBodyToDaemon(meta: ChatSessionMeta, messages: ChatHistoryItem[]): Promise<boolean> {
    if (!hasDaemon())
      return false
    try {
      await importDaemonSession(sessionToDaemonJsonl(meta, messages))
      daemonMirroredSessionIds.add(meta.sessionId)
      return true
    }
    catch (err) {
      console.error('[ChatSessionStore] Failed to mirror session body to daemon:', err)
      return false
    }
  }

  async function mirrorForkToDaemon(input: { fromSessionId: string, atIndex: number, universeId: string, localSessionId: string }): Promise<void> {
    if (!hasDaemon())
      return
    try {
      // The daemon fork mints its own id and copies the daemon-side
      // source — which has no row until the source body was imported.
      // Import the source body first, then fork at the same index,
      // then import the local fork body so both ids exist daemon-side.
      const sourceMeta = getSessionMeta(input.fromSessionId)
      if (sourceMeta) {
        const sourceMessages = sessionMessages.value[input.fromSessionId] ?? []
        await importDaemonSession(sessionToDaemonJsonl(sourceMeta, sourceMessages))
      }
      await forkDaemonSession({
        sessionId: input.fromSessionId,
        atIndex: input.atIndex,
        universeId: input.universeId === 'global' ? undefined : input.universeId,
      })
      const forkMeta = getSessionMeta(input.localSessionId)
      if (forkMeta) {
        const forkMessages = sessionMessages.value[input.localSessionId] ?? []
        await importDaemonSession(sessionToDaemonJsonl(forkMeta, forkMessages))
      }
    }
    catch (err) {
      console.error('[ChatSessionStore] Failed to mirror session fork to daemon:', err)
    }
  }

  async function mirrorDeleteToDaemon(sessionId: string): Promise<void> {
    daemonMirroredSessionIds.delete(sessionId)
    if (!hasDaemon())
      return
    try {
      await deleteDaemonSession(sessionId)
    }
    catch (err) {
      console.error('[ChatSessionStore] Failed to mirror session delete to daemon:', err)
    }
  }

  async function mirrorActivateToDaemon(sessionId: string): Promise<void> {
    if (!hasDaemon() || !sessionId)
      return
    try {
      // Import-then-activate: sessions.activate rejects unknown daemon
      // ids, and a local-only session has no daemon row yet. The import
      // is LWW (equal/older = no-op), so this never clobbers a newer
      // daemon body. The daemon's GLOBAL active choice gets this
      // stage's current session as a hint only — per-character active
      // stays TS-owned in the local index.
      const meta = getSessionMeta(sessionId)
      if (meta)
        await importDaemonSession(sessionToDaemonJsonl(meta, sessionMessages.value[sessionId] ?? []))
      await activateDaemonSession(sessionId)
    }
    catch (err) {
      console.error('[ChatSessionStore] Failed to mirror session activate to daemon:', err)
    }
  }

  async function mirrorUniverseToDaemon(sessionId: string, universeId: string): Promise<void> {
    if (!hasDaemon() || !universeId || universeId === 'global')
      return
    try {
      await setDaemonSessionUniverse(sessionId, universeId)
    }
    catch (err) {
      console.error('[ChatSessionStore] Failed to mirror session universe to daemon:', err)
    }
  }

  async function autoTitleSession(sessionId: string): Promise<string | null> {
    const meta = getSessionMeta(sessionId)
    if (!hasDaemon() || !meta)
      return null
    try {
      // The daemon derives the title from its own message rows, so the
      // body must be there first (same import-then-touch order as
      // activate).
      await importDaemonSession(sessionToDaemonJsonl(meta, sessionMessages.value[sessionId] ?? []))
      const title = await autoTitleDaemonSession(sessionId)
      if (title && title !== meta.title) {
        meta.title = title
        meta.updatedAt = Date.now()
        sessionMetas.value[sessionId] = meta
        const characterIndex = index.value?.characters[meta.characterId]
        if (characterIndex?.sessions[sessionId])
          characterIndex.sessions[sessionId] = meta
        void persistIndex()
      }
      return title
    }
    catch (err) {
      console.error('[ChatSessionStore] Failed to auto-title session on daemon:', err)
      return null
    }
  }

  // NOTICE (T-final degraded replay): sessions written while the
  // daemon was down/unsigned exist only in the IDB cache. After the
  // merge below, every index session the daemon's list did not name
  // is re-imported from its IDB record (daemon-first, same pattern
  // as persistSession), so degraded writes reach daemon custody on
  // the next daemon-reachable init instead of stranding cache-only.
  // Per-session failures leave the session cache-only and unmarked;
  // the next init retries. Covers index-known sessions only —
  // lost-index IDB orphans are re-indexed by
  // reconstructIndexFromIndexedDB before this runs (see its NOTICE).
  async function replayDegradedSessionsOnInit(daemonSessionIds: Set<string>): Promise<void> {
    if (!hasDaemon() || !index.value)
      return
    for (const charIndex of Object.values(index.value.characters)) {
      for (const meta of Object.values(charIndex.sessions)) {
        if (!meta?.sessionId || daemonSessionIds.has(meta.sessionId) || daemonMirroredSessionIds.has(meta.sessionId))
          continue
        try {
          const record = await chatSessionsRepo.getSession(meta.sessionId)
          if (!record?.meta)
            continue
          // NOTICE: import is LWW by header updated_at, so a stale
          // cache record cannot clobber a newer daemon body.
          await mirrorBodyToDaemon(record.meta, record.messages ?? [])
        }
        catch (err) {
          console.error('[ChatSessionStore] Failed to replay degraded session to daemon:', meta.sessionId, err)
        }
      }
    }
  }

  async function mergeDaemonSessionsOnInit(): Promise<void> {
    if (!hasDaemon() || !index.value)
      return
    try {
      const { sessions } = await listDaemonSessions({ limit: 200 })
      // Merge by id, local meta wins: a row whose id already exists
      // locally keeps every local field (title/timestamps/character);
      // only daemon-only rows are adopted, into the character bucket
      // their metadata names (defaulting to the current character).
      // Adopted rows land in the index only here; their bodies hydrate
      // lazily on loadSession via sessions.export (see loadSession),
      // so an adopted session serves daemon text without a local payload.
      let changed = false
      for (const row of sessions) {
        const knownLocally = Boolean(sessionMetas.value[row.id])
          || Object.values(index.value?.characters ?? {}).some(charIndex => Boolean(charIndex.sessions[row.id]))
        if (daemonMirroredSessionIds.has(row.id) || knownLocally)
          continue
        const characterId = typeof row.metadata.characterId === 'string' && row.metadata.characterId
          ? row.metadata.characterId
          : getCurrentCharacterId()
        const characterIndex = index.value.characters[characterId] ?? { activeSessionId: '', sessions: {} }
        characterIndex.sessions[row.id] = {
          sessionId: row.id,
          userId: getCurrentUserId(),
          characterId,
          title: row.title || undefined,
          universeId: typeof row.metadata.universeId === 'string' && row.metadata.universeId ? row.metadata.universeId : 'global',
          createdAt: row.createdAt,
          updatedAt: row.updatedAt,
        }
        index.value.characters[characterId] = characterIndex
        changed = true
      }
      if (changed)
        await persistIndex()
      await replayDegradedSessionsOnInit(new Set(sessions.map(row => row.id)))
    }
    catch (err) {
      console.error('[ChatSessionStore] Failed to merge daemon sessions:', err)
    }
  }

  async function refreshDaemonSessions(): Promise<number> {
    if (!hasDaemon())
      return 0
    const before = index.value ? Object.values(index.value.characters).reduce((n, c) => n + Object.keys(c.sessions).length, 0) : 0
    await mergeDaemonSessionsOnInit()
    const after = index.value ? Object.values(index.value.characters).reduce((n, c) => n + Object.keys(c.sessions).length, 0) : 0
    return Math.max(0, after - before)
  }

  async function persistSession(sessionId: string) {
    const meta = sessionMetas.value[sessionId]
    if (!meta)
      return
    // NOTICE: Keep the strip here but NOT a deep clone — the repo sanitizes and
    // clones on write (chat-sessions.repo.ts). A store-side JSON round-trip only
    // duplicated that work. The stripped array may still reference live store
    // objects; the repo serializes at write time, so a message streaming to a
    // slightly newer state persists newer bytes, and loadSession re-derives
    // messageCount if it drifts.
    const messages = stripLargeInlineImagesForPersistence(ensureSessionMessageIds(sessionId))
    const now = Date.now()
    const updatedMeta: ChatSessionMeta = {
      ...meta,
      messageCount: messages.length,
      updatedAt: now,
    }

    sessionMetas.value[sessionId] = updatedMeta
    const characterIndex = index.value?.characters[meta.characterId]
    if (characterIndex)
      characterIndex.sessions[sessionId] = updatedMeta

    const record: ChatSessionRecord = {
      meta: updatedMeta,
      messages,
    }

    // NOTICE: Custody flip (T3-1b): the daemon import goes FIRST and
    // is awaited inside this persist task, so the persist resolves
    // only after the daemon holds the body; the IDB save after it is
    // the read cache / degraded-mode write. Import failure (daemon
    // down/unsigned) falls back to the cache write alone and unmarks
    // the session so the next persist retries daemon-first. Crash
    // after the import but before the cache save loses structured
    // field fidelity only (text rehydrates via sessions.export on
    // next load); crash during the import is daemon LWW/no-op with
    // the previous cache intact.
    // NOTICE: Lost-index guarantee (2a): persistIndex runs BEFORE
    // the body task, outside the queue (persistIndex itself enqueues
    // saveIndex — awaiting it from inside a running persist task
    // would deadlock the queue). Failure skips the body write
    // entirely and keeps the in-memory meta/index for the next
    // persist to retry.
    try {
      await persistIndex()
    }
    catch (err) {
      console.error('[ChatSessionStore] Failed to persist index before session body; skipping body write:', err)
      return
    }
    await enqueuePersist(async () => {
      // NOTICE: A persist whose body task lands after a delete must
      // not resurrect the session. The index-first restructure made
      // this reachable: the enqueue now happens after an awaited
      // index task, so deleteSession (which clears this meta) can
      // land in between. Skip when the meta is gone.
      if (sessionMetas.value[sessionId] === undefined)
        return
      if (hasDaemon()) {
        const mirrored = await mirrorBodyToDaemon(updatedMeta, messages)
        if (!mirrored)
          daemonMirroredSessionIds.delete(sessionId)
      }
      await chatSessionsRepo.saveSession(sessionId, record)
    })

    // Trigger Recent Topics background computation if enabled
    const cardStore = useAiriCardStore()
    const card = cardStore.getCard(updatedMeta.characterId)
    if (card?.extensions?.airi?.groundingTopicsEnabled) {
      const stmBlocks = shortTermMemory.getCharacterBlocks(updatedMeta.characterId)
      void updateRecentTopics(
        updatedMeta.characterId,
        sessionId,
        LOCAL_USER_ID,
        messages,
        stmBlocks,
        updatedMeta.universeId || 'global',
      ).catch((err) => {
        console.error('[ChatSessionStore] Failed to update recent topics:', err)
      })
    }
  }


  function getSessionMeta(sessionId: string): ChatSessionMeta | null {
    if (!sessionId)
      return null
    if (sessionMetas.value[sessionId]) {
      return sessionMetas.value[sessionId]
    }
    if (index.value?.characters) {
      for (const charId in index.value.characters) {
        const charIndex = index.value.characters[charId]
        if (charIndex?.sessions?.[sessionId]) {
          return charIndex.sessions[sessionId]
        }
      }
    }
    return null
  }

  function persistSessionMessages(sessionId: string) {
    void persistSession(sessionId)
  }

  async function renameSession(sessionId: string, title: string): Promise<boolean> {
    const val = title.trim()
    if (!val)
      return false
    // NOTICE: The timeline popover lists sessions from the character index,
    // which includes unopened timelines with no sessionMetas entry. Resolve
    // the meta through the index fallback so a rename always has a base.
    const existing = sessionMetas.value[sessionId] ?? getSessionMeta(sessionId)
    if (!existing)
      return false
    if (existing.title === val)
      return true
    const updated: ChatSessionMeta = { ...existing, title: val, updatedAt: Date.now() }
    sessionMetas.value[sessionId] = updated
    const characterIndex = index.value?.characters[updated.characterId]
    if (characterIndex?.sessions[sessionId])
      characterIndex.sessions[sessionId] = updated
    if (sessionMessages.value[sessionId]) {
      // Loaded timeline: persistSession writes the record and the index.
      await persistSession(sessionId)
    }
    else {
      // Unopened timeline: persistSession would no-op on the missing
      // sessionMetas entry, and must not run with no loaded messages (it
      // would snapshot an empty record). Patch the stored record in place
      // when one exists, then flush the renamed index entry.
      const stored = await chatSessionsRepo.getSession(sessionId)
      if (stored) {
        // NOTICE: Lost-index guarantee (2a): index first (see
        // persistSession). Failure leaves the rename in memory
        // only and returns false; the next rename/persist retries.
        try {
          await persistIndex()
        }
        catch (err) {
          console.error('[ChatSessionStore] Failed to persist index before session body; skipping rename write:', err)
          return false
        }
        // NOTICE: Custody flip: daemon import first/awaited, IDB save
        // after as read cache / degraded write (see persistSession).
        await enqueuePersist(async () => {
          if (hasDaemon())
            await mirrorBodyToDaemon(updated, stored.messages)
          await chatSessionsRepo.saveSession(sessionId, { meta: updated, messages: stored.messages })
        })
      }
      else {
        await persistIndex()
      }
    }
    return true
  }

  async function setSessionMessages(sessionId: string, next: ChatHistoryItem[]) {
    const prev = sessionMessages.value[sessionId] ?? []

    // 1. Assign IDs to all messages in the new array first
    const nextWithIds = next.map(msg => ({
      ...msg,
      id: msg.id ?? nanoid(),
    }))

    // 2. Set the store value
    sessionMessages.value[sessionId] = nextWithIds

    // 3. Broadcast new or updated messages
    const prevById = new Map(prev.map(m => [m.id, m]))
    for (const msg of nextWithIds) {
      const prevMsg = msg.id ? prevById.get(msg.id) : undefined
      const isNew = !prevMsg
      const isUpdated = prevMsg && (
        prevMsg.content !== msg.content
        || JSON.stringify((prevMsg as any).slices) !== JSON.stringify((msg as any).slices)
        || JSON.stringify((prevMsg as any).tool_results) !== JSON.stringify((msg as any).tool_results)
        || JSON.stringify((prevMsg as any).categorization) !== JSON.stringify((msg as any).categorization)
      )

      if (isNew || isUpdated) {
        debug(`[ChatStore] Broadcasting message (setSessionMessages):`, {
          id: msg.id,
          role: msg.role,
          isNew,
          isUpdated,
          contentPreview: typeof msg.content === 'string' ? msg.content.slice(0, 60) : '[Complex Content]',
        })
        // NOTICE: Broadcast the lean copy — full `data:` image payloads must not
        // ride every BroadcastChannel turn (structured-clone + JSON cost per window).
        broadcastStreamEvent({ type: 'session-updated', sessionId, message: JSON.parse(JSON.stringify(stripLargeInlineImagesForPersistence([msg])[0])) })
      }
    }

    // 4. Persist
    await persistSession(sessionId)

    // 5. Broadcast session-refreshed if any previous messages were removed
    const nextIds = new Set(nextWithIds.map(n => n.id))
    const removedAny = prev.some(m => m.id && !nextIds.has(m.id))
    if (removedAny) {
      broadcastStreamEvent({ type: 'session-refreshed', sessionId, messages: JSON.parse(JSON.stringify(stripLargeInlineImagesForPersistence(nextWithIds))) })
    }
  }

  function inscribeTurn(message: ChatHistoryItem, sessionId = activeSessionId.value) {
    if (!sessionId)
      return
    const current = sessionMessages.value[sessionId] ?? []
    sessionMessages.value[sessionId] = [...current, message]
    void persistSession(sessionId)

    debug(`[ChatStore] Inscribing turn in session ${sessionId}:`, {
      id: message.id,
      role: message.role,
      createdAt: message.createdAt,
      contentPreview: typeof message.content === 'string' ? message.content.slice(0, 60) : '[Complex Content]',
      source: (message as any).metadata?.source ?? 'unknown',
      metadata: (message as any).metadata,
    })

    // NOTICE: Broadcast the actual message payload so other windows can apply it directly
    // without waiting for the DB write to complete (avoids race condition).
    // Sanitized first — `data:` image payloads stay out of cross-window traffic.
    broadcastStreamEvent({ type: 'session-updated', sessionId, message: JSON.parse(JSON.stringify(stripLargeInlineImagesForPersistence([message])[0])) })
  }

  async function loadSession(sessionId: string, force = false) {
    if (!force && loadedSessions.has(sessionId))
      return
    if (loadingSessions.has(sessionId)) {
      await loadingSessions.get(sessionId)
      return
    }

    const loadPromise = (async () => {
      let stored = await chatSessionsRepo.getSession(sessionId)

      if (!stored) {
        // Fallback: check if the session is registered in the character index (e.g. metadata is synced but payload is cloud-only)
        const indexMeta = getSessionMeta(sessionId)
        if (indexMeta) {
          sessionMetas.value[sessionId] = indexMeta
          ensureGeneration(sessionId)
          debug(`[ChatSession] loadSession: session ${sessionId} is registered in index but not yet present in local IDB. Preserved index metadata.`)
          // NOTICE: Daemon body-read leg (T3-1a): an adopted daemon-only
          // row has index meta but no IDB payload. Fetch its body via
          // sessions.export, hydrate the IDB cache, then fall through
          // to the normal stored path below. Local index meta wins for
          // title/character/universe; the export supplies text messages
          // only (daemon JSONL is lossy by design). Any export failure
          // keeps the previous index-only behavior.
          if (hasDaemon()) {
            try {
              const exported = parseDaemonSessionJsonl(await exportDaemonSession(sessionId))
              if (exported) {
                const hydratedMessages: ChatHistoryItem[] = exported.messages.map(m => ({
                  id: m.id || nanoid(),
                  role: m.role,
                  content: m.content,
                  createdAt: m.createdAt || indexMeta.createdAt,
                } as ChatHistoryItem))
                const hydratedMeta: ChatSessionMeta = {
                  ...indexMeta,
                  title: indexMeta.title || exported.title || undefined,
                  messageCount: hydratedMessages.length,
                }
                stored = { meta: hydratedMeta, messages: hydratedMessages }
                await enqueuePersist(() => chatSessionsRepo.saveSession(sessionId, stored!))
              }
            }
            catch (err) {
              console.error('[ChatSessionStore] Failed to hydrate daemon session body:', err)
            }
          }
          if (!stored)
            return
        }
        else {
          debug(`[ChatSession] loadSession aborted: session ${sessionId} was not found in storage or index.`)
          return
        }
      }

      // NOTICE: Normalize legacy 'default' before the mid-flight guard so
      // pre-rename sessions don't abort loading after index migration.
      if (stored.meta?.characterId === 'default') {
        stored.meta = { ...stored.meta, characterId: 'relu' }
      }
      // NOTICE: Guard against mid-flight session deletions during the async IDB fetch.
      // If the session is no longer registered in our character index, abort loading.
      const characterId = stored.meta?.characterId
      const characterIndex = characterId ? index.value?.characters[characterId] : undefined
      if (!characterIndex || !characterIndex.sessions[sessionId]) {
        // Fallback: legacy session may still be registered under the other key
        const fallbackIndex = index.value?.characters[characterId === 'relu' ? 'default' : 'relu']
        if (fallbackIndex?.sessions[sessionId]) {
          fallbackIndex.sessions[sessionId] = { ...fallbackIndex.sessions[sessionId], characterId: characterId || 'relu' } as any
        }
        else {
          debug(`[ChatSession] loadSession aborted: session ${sessionId} was deleted mid-flight.`)
          return
        }
      }

      const currentMessages = sessionMessages.value[sessionId] ?? []
      const mergedMessages = force
        ? stored.messages
        : mergeLoadedSessionMessages(stored.messages, currentMessages)

      // NOTICE: One-time migration for pre-sanitizer records — strip oversized
      // inline `data:` images left over in IndexedDB so neither memory nor the
      // re-persist below keeps the multi-megabyte base64 payloads.
      const leanMessages = stripLargeInlineImagesForPersistence(mergedMessages)

      // Ensure the meta messageCount is correct and up to date
      const actualCount = leanMessages.length
      let needsPersist = mergedMessages !== stored.messages || leanMessages !== mergedMessages

      if (stored.meta.messageCount !== actualCount) {
        stored.meta.messageCount = actualCount
        needsPersist = true
      }

      sessionMetas.value[sessionId] = stored.meta
      sessionMessages.value[sessionId] = leanMessages
      ensureGeneration(sessionId)

      if (needsPersist)
        await persistSession(sessionId)
      loadedSessions.add(sessionId)
    })()

    loadingSessions.set(sessionId, loadPromise)
    await loadPromise
    loadingSessions.delete(sessionId)
  }

  async function createSession(characterId: string, options?: { setActive?: boolean, messages?: ChatHistoryItem[], title?: string, universeId?: string, napPeerId?: string }) {
    const currentUserId = getCurrentUserId()
    const sessionId = nanoid()
    const now = Date.now()
    const initialMessages = options?.messages?.length ? options.messages : [generateInitialMessage()]
    const meta: ChatSessionMeta = {
      sessionId,
      userId: currentUserId,
      characterId,
      title: options?.title,
      messageCount: initialMessages.length,
      universeId: options?.universeId || 'global',
      ...(options?.napPeerId ? { napPeerId: options.napPeerId } : {}),
      createdAt: now,
      updatedAt: now,
    }

    sessionMetas.value[sessionId] = meta
    sessionMessages.value[sessionId] = initialMessages
    ensureGeneration(sessionId)

    if (!index.value)
      index.value = { userId: currentUserId, characters: {} }

    const characterIndex = index.value.characters[characterId] ?? {
      activeSessionId: sessionId,
      sessions: {},
    }
    characterIndex.sessions[sessionId] = meta
    if (options?.setActive !== false)
      characterIndex.activeSessionId = sessionId
    index.value.characters[characterId] = characterIndex

    const record: ChatSessionRecord = { meta, messages: initialMessages }
    // NOTICE: Daemon bookkeeping create fires first (its daemon-minted
    // row is never adopted); the body custody write is daemon-import
    // first/awaited inside the persist task, IDB save after as read
    // cache / degraded-mode write (see persistSession).
    void mirrorCreateToDaemon(meta)
    // NOTICE: Lost-index guarantee (2a): persistIndex runs BEFORE
    // the body task (see persistSession). Failure skips the body
    // write but not the create — in-memory meta/index/active stay
    // and the next persist retries, the same fail-soft shape as a
    // daemon-down create.
    let indexPersisted = true
    try {
      await persistIndex()
    }
    catch (err) {
      console.error('[ChatSessionStore] Failed to persist index before session body; skipping body write:', err)
      indexPersisted = false
    }
    if (indexPersisted) {
      await enqueuePersist(async () => {
        if (hasDaemon())
          await mirrorBodyToDaemon(meta, initialMessages)
        await chatSessionsRepo.saveSession(sessionId, record)
      })
    }

    if (options?.setActive !== false) {
      activeSessionId.value = sessionId
      broadcastStreamEvent({ type: 'session-activated', sessionId, characterId })
      void mirrorActivateToDaemon(sessionId)
    }

    return sessionId
  }

  async function ensureActiveSessionForCharacter() {
    if (ensuringSessionPromise)
      return ensuringSessionPromise

    isEnsuringSession.value = true
    ensuringSessionPromise = (async () => {
      const airiCardStore = useAiriCardStore()
      await airiCardStore.initialize()

      const currentUserId = getCurrentUserId()
      const characterId = getCurrentCharacterId()

      debug('[ChatSession] ensureActiveSessionForCharacter:start', {
        currentUserId,
        characterId,
        activeSessionId: activeSessionId.value,
      })

      if (!index.value || index.value.userId !== currentUserId)
        await loadIndexForUser(currentUserId)

      // NOTICE: Daemon session list merge (best-effort, local meta
      // wins by id) so daemon-native rows (Flutter) surface here.
      await mergeDaemonSessionsOnInit()

      // Smart-Heal heuristic trigger
      if (index.value && index.value.characters[characterId]) {
        const charSessions = index.value.characters[characterId].sessions
        const sessionIds = Object.keys(charSessions)
        if (sessionIds.length === 1) {
          const singleSessionId = sessionIds[0]
          void smartHealCharacter(characterId, singleSessionId)
        }
      }

      const characterIndex = getCharacterIndex(characterId)
      if (!characterIndex) {
        debug('[ChatSession] no character index, creating session', { characterId })
        await createSession(characterId)
        return
      }

      if (!characterIndex.activeSessionId) {
        debug('[ChatSession] character has no active session, creating session', { characterId })
        await createSession(characterId)
        return
      }

      let activeId = characterIndex.activeSessionId
      await loadSession(activeId)

      const sessionMeta = characterIndex.sessions[activeId]
      const currentUniverseId = sessionMeta?.universeId || 'global'
      await lifetimeMemory.loadForCharacter(characterId, currentUniverseId)

      // RECOVERY BRIDGE: If active session is unregistered/orphaned, or completely empty/corrupted, switch to the most populated one.
      const isSessionRegistered = !!characterIndex.sessions[activeId]
      const currentMessages = sessionMessages.value[activeId] ?? []
      if (!isSessionRegistered || currentMessages.length === 0) {
        const otherSessionIds = Object.keys(characterIndex.sessions).filter(id => id !== activeId)
        if (otherSessionIds.length > 0) {
          debug('[ChatSession] RECOVERY BRIDGE: Active session is empty/unregistered, checking candidates...', { characterId, count: otherSessionIds.length })
          let bestId = activeId
          let maxCount = currentMessages.length

          for (const otherId of otherSessionIds) {
            await loadSession(otherId)
            const count = sessionMessages.value[otherId]?.length ?? 0
            if (count > maxCount) {
              maxCount = count
              bestId = otherId
            }
          }

          if (bestId !== activeId) {
            debug('[ChatSession] RECOVERY BRIDGE: Switching to populated session', { from: activeId, to: bestId, messageCount: maxCount })
            activeId = bestId
            characterIndex.activeSessionId = bestId
            await persistIndex()
          }
        }
      }

      activeSessionId.value = activeId
      ensureSession(activeId)

      // NOTICE: Ensure prompt is up to date immediately after card-switch context is resolved.
      // Only perform prompt refresh in the main window to prevent cross-window infinite update loops.
      if (isMainWindow) {
        await refreshActiveSystemMessage({
          sessionId: activeId,
          characterId,
          prompt: systemPrompt.value,
        })
      }

      debug('[ChatSession] ensureActiveSessionForCharacter:resolved', {
        characterId,
        activeSessionId: activeSessionId.value,
        messageCount: sessionMessages.value[activeSessionId.value]?.length ?? 0,
        allLoadedSessions: Array.from(loadedSessions),
      })
    })()

    try {
      await ensuringSessionPromise
    }
    finally {
      ensuringSessionPromise = null
      isEnsuringSession.value = false
    }
  }

  async function initialize() {
    if (ready.value)
      return
    if (initializePromise)
      return initializePromise
    initializing.value = true
    initializePromise = (async () => {
      debug('[ChatSession] initialize:start')
      await shortTermMemory.load()

      // 1. Resolve the active character session
      await ensureActiveSessionForCharacter()
      ready.value = true

      // 2. RECOVERY BRIDGE: Check if there are orphaned messages in the phantom session ('')
      // and merge them into the now-resolved active session.
      const phantomMessages = sessionMessages.value[''] || []
      const activeId = activeSessionId.value
      if (phantomMessages.length > 0 && activeId && activeId !== '') {
        const filteredPhantom = phantomMessages.filter(m => m.role !== 'system')
        if (filteredPhantom.length > 0) {
          debug('[ChatSession] RECOVERY: Merging orphaned messages into active session', {
            count: filteredPhantom.length,
            targetSession: activeId,
          })
          const current = sessionMessages.value[activeId] ?? []
          sessionMessages.value[activeId] = [...current, ...filteredPhantom]
          sessionMessages.value[''] = [] // Clear the phantom
          await persistSession(activeId)
        }
      }

      debug('[ChatSession] initialize:complete', {
        activeSessionId: activeId,
        ready: ready.value,
      })
    })()

    try {
      await initializePromise
    }
    finally {
      initializePromise = null
      initializing.value = false
    }
  }

  function ensureSession(sessionId: string) {
    ensureGeneration(sessionId)
    if (loadingSessions.has(sessionId)) {
      debug(`[ChatSession] ensureSession skipped for ${sessionId} because it is currently loading`)
      return
    }
    if (!sessionMessages.value[sessionId] || sessionMessages.value[sessionId].length === 0) {
      const meta = sessionMetas.value[sessionId] || getSessionMeta(sessionId)
      if (meta && (meta.messageCount || 0) > 0) {
        debug(`[ChatSession] ensureSession skipped for ${sessionId}: meta indicates ${meta.messageCount} messages exist but memory is empty.`)
        return
      }
      sessionMessages.value[sessionId] = [generateInitialMessage()]
      void persistSession(sessionId)
    }
  }

  const messages = computed<ChatHistoryItem[]>({
    get: () => {
      if (!activeSessionId.value)
        return []
      return sessionMessages.value[activeSessionId.value] ?? []
    },
    set: (value) => {
      if (!activeSessionId.value)
        return
      sessionMessages.value[activeSessionId.value] = value
      void persistSession(activeSessionId.value)
    },
  })

  function setActiveSession(sessionId: string) {
    debug('[ChatSession] setActiveSession', {
      from: activeSessionId.value,
      to: sessionId,
      characterId: getCurrentCharacterId(),
    })
    const characterId = getCurrentCharacterId()
    const changed = activeSessionId.value !== sessionId
    activeSessionId.value = sessionId
    ensureSession(sessionId)

    const characterIndex = index.value?.characters[characterId]
    if (characterIndex) {
      characterIndex.activeSessionId = sessionId
      void persistIndex()
    }

    // NOTICE: Daemon activate mirror is a hint only (the daemon has one
    // global active session; per-character active stays TS-owned).
    void mirrorActivateToDaemon(sessionId)

    if (ready.value)
      void loadSession(sessionId)

    if (changed)
      broadcastStreamEvent({ type: 'session-activated', sessionId, characterId })
  }

  function cleanupMessages(sessionId = activeSessionId.value) {
    ensureGeneration(sessionId)
    sessionGenerations.value[sessionId] += 1
    setSessionMessages(sessionId, [generateInitialMessage()])
  }

  /**
   * Refreshes all persona-related system messages in a session to reflect
   * current character settings without resetting the chat history.
   * This ensures that even mid-chat system injections remain consistent with the Acting tab.
   */
  async function refreshActiveSystemMessage(options?: { sessionId?: string, characterId?: string, prompt?: string, force?: boolean }) {
    const sessionId = options?.sessionId ?? activeSessionId.value
    if (!sessionId || !ready.value)
      return

    const meta = sessionMetas.value[sessionId] || getSessionMeta(sessionId)
    if (!meta)
      return

    // NOTICE: Strict integrity check to prevent cross-session prompt pollution.
    const targetCharacterId = options?.characterId ?? activeCardId.value
    if (meta.characterId !== targetCharacterId) {
      debug('[ChatSession] Skipping prompt refresh: session characterId mismatch', {
        sessionId,
        sessionCharacterId: meta.characterId,
        targetCharacterId,
      })
      return
    }

    const currentMessages = sessionMessages.value[sessionId] ?? []
    const nextSystemMessage = options?.prompt
      ? generateInitialMessageFromPrompt(options.prompt, targetCharacterId)
      : generateInitialMessage()

    if (currentMessages.length === 0) {
      await setSessionMessages(sessionId, [nextSystemMessage])
      return
    }

    let changed = false
    const nextContent = extractMessageContent(nextSystemMessage)

    const personaIndices: number[] = []
    const nextMessagesBase = currentMessages.map((msg, index) => {
      if (msg.role !== 'system')
        return msg

      const content = extractMessageContent(msg)
      const isContext = content.startsWith('These are the contextual information retrieved')
        || content.startsWith('[ENVIRONMENTAL AWARENESS]')
        || content.includes('[CONTEXT_AWARENESS]')

      if (isContext)
        return msg

      // This is a Persona block
      personaIndices.push(index)
      return msg
    })

    // Determine which persona blocks to keep: Index 0 and the Last one.
    const headIndex = personaIndices[0]
    const tailIndex = personaIndices.length > 1 ? personaIndices[personaIndices.length - 1] : -1

    const finalMessages: ChatHistoryItem[] = []
    for (let i = 0; i < nextMessagesBase.length; i++) {
      const msg = nextMessagesBase[i]

      // If it's a Persona block, check if it's Head or Tail
      if (personaIndices.includes(i)) {
        if (i === headIndex || i === tailIndex) {
          const content = extractMessageContent(msg)
          if (content !== nextContent) {
            changed = true
            finalMessages.push({
              ...nextSystemMessage,
              id: msg.id ?? nanoid(),
              createdAt: msg.createdAt,
            })
            continue
          }
        }
        else {
          // Prune intermediate persona blocks
          changed = true
          continue
        }
      }

      finalMessages.push(msg)
    }

    if (personaIndices.length === 0) {
      finalMessages.unshift({
        ...nextSystemMessage,
        id: nanoid(),
        createdAt: Date.now(),
      })
      changed = true
    }

    if (changed) {
      debug('[ChatSession] Successfully refreshed and pruned persona system messages', {
        sessionId,
        characterId: targetCharacterId,
        originalCount: currentMessages.length,
        newCount: finalMessages.length,
        personaCount: personaIndices.length,
      })
      await setSessionMessages(sessionId, finalMessages)
      // NOTICE: Do NOT broadcast session-refreshed here. setSessionMessages() already
      // broadcasts session-updated for each changed message. An extra session-refreshed
      // would cause the cross-window handler to force-reload the session, triggering
      // persistIndex() → index-refreshed → (old) ensureActiveSessionForCharacter loop.
    }
    else {
      console.info('[ChatSession] No stale persona messages found to refresh', { sessionId })
    }
  }

  function getAllSessions() {
    return JSON.parse(JSON.stringify(sessionMessages.value)) as Record<string, ChatHistoryItem[]>
  }

  async function resetAllSessions() {
    const currentUserId = getCurrentUserId()
    const characterId = getCurrentCharacterId()
    const sessionIds = new Set<string>()

    if (index.value && index.value.userId === currentUserId) {
      for (const character of Object.values(index.value.characters)) {
        for (const sessionId of Object.keys(character.sessions))
          sessionIds.add(sessionId)
      }
    }

    for (const sessionId of sessionIds)
      await enqueuePersist(() => chatSessionsRepo.deleteSession(sessionId))
    if (sessionIds.size > 0)
      await markSyncTombstone(`local:chat/index/${index.value?.userId ?? currentUserId}`, [...sessionIds])

    sessionMessages.value = {}
    sessionMetas.value = {}
    sessionGenerations.value = {}
    loadedSessions.clear()
    loadingSessions.clear()

    index.value = {
      userId: currentUserId,
      characters: {},
    }

    await createSession(characterId)
  }

  function getSessionMessages(sessionId: string) {
    if (ready.value)
      void loadSession(sessionId)
    return sessionMessages.value[sessionId] ?? []
  }

  function getLastGroundedTurn(sessionId = activeSessionId.value) {
    if (!sessionId)
      return null
    const msgs = sessionMessages.value[sessionId] || []
    for (let i = msgs.length - 1; i >= 0; i--) {
      const msg = msgs[i]
      if (msg && (msg as any).grounding && (((msg as any).grounding.hits?.length > 0) || ((msg as any).grounding.entities?.length > 0))) {
        return {
          message: msg,
          grounding: (msg as any).grounding,
        }
      }
    }
    return null
  }

  function getSessionGeneration(sessionId: string) {
    ensureGeneration(sessionId)
    return sessionGenerations.value[sessionId] ?? 0
  }

  function bumpSessionGeneration(sessionId: string) {
    ensureGeneration(sessionId)
    sessionGenerations.value[sessionId] += 1
    return sessionGenerations.value[sessionId]
  }

  function getSessionGenerationValue(sessionId?: string) {
    const target = sessionId ?? activeSessionId.value
    return getSessionGeneration(target)
  }

  async function forkSession(options: { fromSessionId: string, atIndex?: number, reason?: string, hidden?: boolean, universeId?: string }) {
    const characterId = getCurrentCharacterId()
    const parentMessages = getSessionMessages(options.fromSessionId)
    const forkIndex = options.atIndex ?? parentMessages.length
    const nextMessages = JSON.parse(JSON.stringify(parentMessages.slice(0, forkIndex)))
    const parentMeta = sessionMetas.value[options.fromSessionId]
    const targetUniverseId = options.universeId !== undefined ? options.universeId : (parentMeta?.universeId || 'global')
    const localForkId = await createSession(characterId, { setActive: false, messages: nextMessages, title: parentMeta?.title, universeId: targetUniverseId })
    void mirrorForkToDaemon({ fromSessionId: options.fromSessionId, atIndex: forkIndex, universeId: targetUniverseId, localSessionId: localForkId })
    return localForkId
  }

  async function deleteSession(sessionId: string) {
    let characterId = sessionMetas.value[sessionId]?.characterId
    if (!characterId && index.value) {
      for (const [id, charIndex] of Object.entries(index.value.characters)) {
        if (charIndex.sessions && charIndex.sessions[sessionId]) {
          characterId = id
          break
        }
      }
    }

    if (!characterId)
      return

    // NOTICE: record the delete in the device-local sync tombstone store before unloading,
    // so the BYOS merge drops this session's messages/index entry instead of resurrecting them.
    // Loaded sessions expose their message ids in memory; unopened ones need one repo read.
    let deletedMessageIds = (sessionMessages.value[sessionId] ?? []).map(m => m?.id).filter((id): id is string => Boolean(id))
    if (deletedMessageIds.length === 0) {
      const stored = await chatSessionsRepo.getSession(sessionId).catch(() => null)
      deletedMessageIds = (stored?.messages ?? []).map(m => m?.id).filter((id): id is string => Boolean(id))
    }
    if (deletedMessageIds.length > 0)
      await markSyncTombstone(`local:chat/sessions/${sessionId}`, deletedMessageIds)
    await markSyncTombstone(`local:chat/index/${index.value?.userId ?? getCurrentUserId()}`, [sessionId])

    // NOTICE: Delete from local reactive memory first to clear the state immediately,
    // preventing in-flight updates or broadcast events from resurrecting it during IDB await.
    delete sessionMessages.value[sessionId]
    delete sessionMetas.value[sessionId]
    delete sessionGenerations.value[sessionId]
    loadedSessions.delete(sessionId)

    // NOTICE: Custody flip: daemon delete first/awaited inside the
    // persist task, IDB cache eviction after; sessions.delete is
    // idempotent daemon-side and failure degrades to cache-only.
    await enqueuePersist(async () => {
      if (hasDaemon())
        await mirrorDeleteToDaemon(sessionId)
      await chatSessionsRepo.deleteSession(sessionId)
    })

    const characterIndex = index.value?.characters[characterId]
    if (characterIndex) {
      delete characterIndex.sessions[sessionId]
      if (characterIndex.activeSessionId === sessionId) {
        const remaining = Object.keys(characterIndex.sessions)
        if (remaining.length > 0) {
          setActiveSession(remaining[0])
        }
        else {
          await createSession(characterId)
        }
      }
      await persistIndex()
    }


    broadcastStreamEvent({ type: 'session-deleted', sessionId })
  }

  async function deleteMessage(messageId: string, sessionId = activeSessionId.value) {
    if (!sessionId)
      return
    const current = sessionMessages.value[sessionId] ?? []
    const next = current.filter(msg => msg.id !== messageId)
    if (next.length !== current.length) {
      await markSyncTombstone(`local:chat/sessions/${sessionId}`, [messageId])
      sessionMessages.value[sessionId] = next
      await persistSession(sessionId)
      broadcastStreamEvent({ type: 'session-refreshed', sessionId, messages: JSON.parse(JSON.stringify(next)) })
      void layeredMemory.removeDocument(messageId)
    }
  }

  async function deleteMessagesFromHere(messageId: string, sessionId = activeSessionId.value) {
    if (!sessionId)
      return
    const current = sessionMessages.value[sessionId] ?? []
    const index = current.findIndex(msg => msg.id === messageId)
    if (index !== -1) {
      const deleted = current.slice(index + 1)
      const next = current.slice(0, index + 1)
      sessionMessages.value[sessionId] = next
      await persistSession(sessionId)
      broadcastStreamEvent({ type: 'session-refreshed', sessionId, messages: JSON.parse(JSON.stringify(next)) })
      for (const msg of deleted) {
        if (msg.id) {
          void layeredMemory.removeDocument(msg.id)
        }
      }
    }
  }

  async function exportSessions(): Promise<ChatSessionsExport> {
    if (!ready.value)
      await initialize()

    if (!index.value) {
      return {
        format: 'chat-sessions-index:v1',
        index: { userId: getCurrentUserId(), characters: {} },
        sessions: {},
      }
    }

    const sessions: Record<string, ChatSessionRecord> = {}
    for (const character of Object.values(index.value.characters)) {
      for (const sessionId of Object.keys(character.sessions)) {
        const stored = await chatSessionsRepo.getSession(sessionId)
        if (stored) {
          sessions[sessionId] = stored
          continue
        }
        const meta = sessionMetas.value[sessionId]
        const messages = sessionMessages.value[sessionId]
        if (meta && messages)
          sessions[sessionId] = { meta, messages }
      }
    }

    return {
      format: 'chat-sessions-index:v1',
      index: index.value,
      sessions,
    }
  }

  async function importSessions(payload: ChatSessionsExport) {
    if (payload.format !== 'chat-sessions-index:v1')
      return

    const totalSessions = Object.entries(payload.sessions).length
    const toastId = toast.loading(`Importing Chat History (0/${totalSessions})...`)
    debug(`[ChatSession] Starting import of ${totalSessions} sessions`)

    index.value = payload.index
    sessionMessages.value = {}
    sessionMetas.value = {}
    sessionGenerations.value = {}
    loadedSessions.clear()
    loadingSessions.clear()

    await enqueuePersist(() => chatSessionsRepo.saveIndex(payload.index))

    let processedCount = 0
    for (const [sessionId, record] of Object.entries(payload.sessions)) {
      // Force recalculation of message count on import to ensure total integrity
      record.meta.messageCount = record.messages.length

      sessionMetas.value[sessionId] = record.meta
      sessionMessages.value[sessionId] = record.messages
      ensureGeneration(sessionId)
      // NOTICE: Custody flip: daemon import first/awaited per
      // session, IDB save after as read cache (see persistSession).
      await enqueuePersist(async () => {
        if (hasDaemon())
          await mirrorBodyToDaemon(record.meta, record.messages)
        await chatSessionsRepo.saveSession(sessionId, record)
      })

      processedCount++
      if (processedCount % 10 === 0 || processedCount === totalSessions) {
        toast.loading(`Importing Chat History (${processedCount}/${totalSessions})...`, { id: toastId })
        debug(`[ChatSession] Imported ${processedCount}/${totalSessions} sessions...`)
      }
    }

    toast.success(`Successfully imported ${totalSessions} sessions!`, { id: toastId })
    debug(`[ChatSession] Import complete. Total: ${totalSessions}`)

    await ensureActiveSessionForCharacter()
  }

  watch([activeCardId], ([nextCardId], [prevCardId]) => {
    if (!ready.value)
      return
    debug('[ChatSession] watcher:activeCardId', {
      prevUserId: LOCAL_USER_ID,
      nextUserId: LOCAL_USER_ID,
      prevCardId,
      nextCardId,
      activeSessionId: activeSessionId.value,
    })
    void ensureActiveSessionForCharacter()
  })

  // NOTICE: Synchronize character settings (systemPrompt) with the active session
  // by hot-swapping the root system message content.
  watchDebounced(systemPrompt, () => {
    if (!ready.value || !isMainWindow)
      return
    refreshActiveSystemMessage({ force: true })
  }, { debounce: 300 })

  // NOTICE: Watch artifact version + id (rather than updatedAt) so routine days
  // where changed=false only advance the watermark without dirtying the system prompt.
  watch(
    () => {
      const charId = activeCardId.value || 'relu'
      const currentUniverseId = sessionMetas.value[activeSessionId.value]?.universeId || 'global'
      const artifact = lifetimeMemory.getArtifact(charId, currentUniverseId)
      return artifact ? `${artifact.id}:${artifact.version}` : ''
    },
    () => {
      if (!ready.value || !isMainWindow)
        return
      void refreshActiveSystemMessage()
    },
  )

  watch(activeSessionId, async (nextId) => {
    if (!nextId || !ready.value)
      return
    await loadSession(nextId)
    ensureSession(nextId)

    // Trigger Recent Topics background computation if enabled on load/switch
    const cardStore = useAiriCardStore()
    const card = cardStore.getCard(activeCardId.value || '')
    if (card?.extensions?.airi?.groundingTopicsEnabled) {
      const messages = getSessionMessages(nextId)
      const stmBlocks = shortTermMemory.getCharacterBlocks(activeCardId.value || '')
      void updateRecentTopics(
        activeCardId.value || '',
        nextId,
        LOCAL_USER_ID,
        messages,
        stmBlocks,
        sessionMetas.value[nextId]?.universeId || 'global',
      ).catch((err) => {
        console.error('[ChatSessionStore] Failed to update recent topics on session load:', err)
      })
    }
  })

  // NOTICE: Cross-window sync receiver. When another window (e.g. main stage)
  // inscribes a turn (STT input, proactive message), it broadcasts a session-updated
  // event with the message payload. We apply it directly to the local store to avoid
  // race conditions with async DB persistence.
  watch(incomingSessionUpdate, (event) => {
    if (!event)
      return
    if (event.type === 'session-refreshed') {
      debug('[ChatSession] Cross-window session-refreshed, reloading session', { sessionId: event.sessionId, hasMessages: !!event.messages })
      if (event.messages) {
        sessionMessages.value[event.sessionId] = event.messages
        const meta = sessionMetas.value[event.sessionId]
        if (meta) {
          meta.messageCount = event.messages.length
          meta.updatedAt = Date.now()
        }
      }
      void loadSession(event.sessionId, true)
      return
    }
    if (event.type === 'index-refreshed') {
      const currentUserId = getCurrentUserId()
      if (event.userId === currentUserId) {
        debug('[ChatSession] Cross-window index-refreshed, reloading index')
        // NOTICE: Index reloads from cross-window broadcasts are purely for data sync (message
        // counts, titles, universe metadata). They must NEVER change which timeline a window
        // currently views — doing so caused the cross-window "message leaks into another
        // timeline" bug whenever this window reloaded a stale snapshot.
        // Timeline switching is driven exclusively by explicit user actions and by the
        // dedicated 'session-activated' broadcast, not by background index persistence.
        void loadIndexForUser(currentUserId)
      }
      return
    }
    if (event.type === 'session-activated') {
      const currentCharacterId = getCurrentCharacterId()
      if (event.characterId !== currentCharacterId)
        return
      if (!event.sessionId || activeSessionId.value === event.sessionId)
        return

      debug('[ChatSession] Cross-window session-activated, synchronizing active session', {
        from: activeSessionId.value,
        to: event.sessionId,
      })
      activeSessionId.value = event.sessionId
      const characterIndex = getCharacterIndex(currentCharacterId)
      if (characterIndex && characterIndex.activeSessionId !== event.sessionId) {
        characterIndex.activeSessionId = event.sessionId
        void persistIndex()
      }
      ensureSession(event.sessionId)
      if (ready.value)
        void loadSession(event.sessionId)
      return
    }
    if (event.type === 'session-deleted') {
      const { sessionId } = event
      debug('[ChatSession] Cross-window session-deleted, clearing session from memory', { sessionId })
      delete sessionMessages.value[sessionId]
      delete sessionMetas.value[sessionId]
      delete sessionGenerations.value[sessionId]
      loadedSessions.delete(sessionId)
      return
    }
    if (event.type !== 'session-updated')
      return

    if (!ready.value)
      return

    const { sessionId, message } = event
    const current = sessionMessages.value[sessionId] ?? []
    let existingIndex = message.id ? current.findIndex(m => m.id === message.id) : -1

    if (existingIndex === -1) {
      const msgContent = extractMessageContent(message)
      const msgTime = message.createdAt || 0
      if (msgContent.trim()) {
        existingIndex = current.findIndex((m) => {
          if (m.role !== message.role)
            return false
          if (extractMessageContent(m) !== msgContent)
            return false
          const mTime = m.createdAt || 0
          if (msgTime && mTime && Math.abs(msgTime - mTime) <= 3000)
            return true
          return false
        })
      }
    }

    if (existingIndex !== -1) {
      debug(`[ChatStore] Cross-window session-updated UPDATING existing message:`, {
        id: message.id,
        role: message.role,
        contentPreview: typeof message.content === 'string' ? message.content.slice(0, 60) : '[Complex Content]',
      })
      current[existingIndex] = message
      sessionMessages.value[sessionId] = [...current]
      return
    }

    debug(`[ChatStore] Cross-window session-updated ADDING message:`, {
      id: message.id,
      role: message.role,
      createdAt: message.createdAt,
      contentPreview: typeof message.content === 'string' ? message.content.slice(0, 60) : '[Complex Content]',
      source: (message as any).metadata?.source ?? 'unknown',
      metadata: (message as any).metadata,
    })
    debug(`[IngestDebug] Cross-window ADDING message payload stringified:`, JSON.stringify(message))

    const nextMessages = [...current, message]
    sessionMessages.value[sessionId] = nextMessages
    debug(`[IngestDebug] Updated sessionMessages in memory. Count is now: ${sessionMessages.value[sessionId].length}`)

    // Reactively update local metadata count and timestamp in other windows
    const meta = sessionMetas.value[sessionId]
    if (meta) {
      meta.messageCount = nextMessages.length
      meta.updatedAt = Date.now()
    }
    const characterId = meta?.characterId || getCurrentCharacterId()
    const characterIndex = index.value?.characters[characterId]
    if (characterIndex && characterIndex.sessions[sessionId]) {
      characterIndex.sessions[sessionId].messageCount = nextMessages.length
      characterIndex.sessions[sessionId].updatedAt = Date.now()
    }
  })
  async function smartHealCharacter(characterId: string, sessionId: string) {
    const currentUserId = getCurrentUserId()
    debug(`[SmartHeal] Starting heuristic healing for character: ${characterId} with session: ${sessionId}`)

    // 1. Text Journal (LTMM)
    try {
      const ltmmRaw = await textJournalRepo.getAll(currentUserId) ?? []
      let ltmmChanged = false
      const nextLtmm = ltmmRaw.map((entry) => {
        if (entry.characterId === characterId && !entry.sessionId) {
          ltmmChanged = true
          return { ...entry, sessionId, universeId: entry.universeId || 'global' }
        }
        return entry
      })
      if (ltmmChanged) {
        const textJournalStore = useTextJournalStore()
        await textJournalStore.persist(nextLtmm)
        debug(`[SmartHeal] Updated Text Journal entries for ${characterId}`)
      }
    }
    catch (e) {
      console.error('[SmartHeal] LTMM healing failed:', e)
    }

    // 2. STMM Blocks
    try {
      const stmmRaw = await shortTermMemoryRepo.getAll(currentUserId) ?? []
      let stmmChanged = false
      const nextStmm = stmmRaw.map((block) => {
        if (block.characterId === characterId && !block.sessionId) {
          stmmChanged = true
          return { ...block, sessionId, universeId: block.universeId || 'global' }
        }
        return block
      })
      if (stmmChanged) {
        const shortTermMemoryStore = useShortTermMemoryStore()
        await shortTermMemoryStore.persist(nextStmm)
        debug(`[SmartHeal] Updated STMM blocks for ${characterId}`)
      }
    }
    catch (e) {
      console.error('[SmartHeal] STMM healing failed:', e)
    }

    // 3. Echo Chips
    try {
      const echoesRaw = await echoChipsRepo.getAll(currentUserId) ?? []
      let echoesChanged = false
      const nextEchoes = echoesRaw.map((chip) => {
        if (chip.characterId === characterId && !chip.sessionId) {
          echoesChanged = true
          return { ...chip, sessionId, universeId: chip.universeId || 'global' }
        }
        return chip
      })
      if (echoesChanged) {
        const echoesStore = useEchoesStore()
        await echoesStore.persist(nextEchoes)
        debug(`[SmartHeal] Updated Echo Chips for ${characterId}`)
      }
    }
    catch (e) {
      console.error('[SmartHeal] Echo Chips healing failed:', e)
    }

    // 4. Backgrounds
    try {
      const lf = (await import('localforage')).default
      const STORAGE_PREFIX = 'bg-'
      await lf.iterate<any, void>(async (val, key) => {
        if (key.startsWith(STORAGE_PREFIX) && val.characterId === characterId && !val.sessionId) {
          const updated = { ...val, sessionId, universeId: val.universeId || 'global' }
          await lf.setItem(key, updated)
        }
      })
      debug(`[SmartHeal] Finished background check for ${characterId}`)
      const backgroundStore = useBackgroundStore()
      await backgroundStore.initializeStore()
    }
    catch (e) {
      console.error('[SmartHeal] Background healing failed:', e)
    }
  }

  async function migrateSessionUniverse(sessionId: string, newUniverseId: string) {
    const currentUserId = getCurrentUserId()
    debug(`[MigrationResolver] Migrating sessionId ${sessionId} to universe: ${newUniverseId}`)

    // 1. Update Chat Session Meta
    const meta = sessionMetas.value[sessionId]
    const characterId = meta?.characterId || getCurrentCharacterId()

    // Update index meta first: the entry is persisted BEFORE the
    // body write (lost-index guarantee, see persistSession). On
    // index failure the body write is skipped; the satellite-store
    // migration below still proceeds (fail-soft, each step logs
    // its own failure).
    const characterIndex = index.value?.characters[characterId]
    if (characterIndex?.sessions[sessionId]) {
      characterIndex.sessions[sessionId].universeId = newUniverseId
      characterIndex.sessions[sessionId].updatedAt = Date.now()
    }
    let indexPersisted = true
    try {
      await persistIndex()
    }
    catch (err) {
      console.error('[MigrationResolver] Failed to persist index before session body; skipping body write:', err)
      indexPersisted = false
    }

    if (meta && indexPersisted) {
      meta.universeId = newUniverseId
      meta.updatedAt = Date.now()
      const messages = sessionMessages.value[sessionId] ?? []
      const record: ChatSessionRecord = { meta, messages }
      // NOTICE: Custody flip: daemon universe.set first (helper
      // no-ops when the daemon is absent and swallows failure),
      // IDB cache save after as the degraded write.
      await mirrorUniverseToDaemon(sessionId, newUniverseId)
      await chatSessionsRepo.saveSession(sessionId, record)
    }


    // 2. Text Journal (LTMM)
    try {
      const ltmmRaw = await textJournalRepo.getAll(currentUserId) ?? []
      let ltmmChanged = false
      const nextLtmm = ltmmRaw.map((entry) => {
        if (entry.sessionId === sessionId) {
          ltmmChanged = true
          return { ...entry, universeId: newUniverseId }
        }
        return entry
      })
      if (ltmmChanged) {
        const textJournalStore = useTextJournalStore()
        await textJournalStore.persist(nextLtmm)
      }
    }
    catch (e) {
      console.error('[MigrationResolver] LTMM migration failed:', e)
    }

    // 3. STMM Blocks
    try {
      const stmmRaw = await shortTermMemoryRepo.getAll(currentUserId) ?? []
      let stmmChanged = false
      const nextStmm = stmmRaw.map((block) => {
        if (block.sessionId === sessionId) {
          stmmChanged = true
          return { ...block, universeId: newUniverseId }
        }
        return block
      })
      if (stmmChanged) {
        const shortTermMemoryStore = useShortTermMemoryStore()
        await shortTermMemoryStore.persist(nextStmm)
      }
    }
    catch (e) {
      console.error('[MigrationResolver] STMM migration failed:', e)
    }

    // 4. Echo Chips
    try {
      const echoesRaw = await echoChipsRepo.getAll(currentUserId) ?? []
      let echoesChanged = false
      const nextEchoes = echoesRaw.map((chip) => {
        if (chip.sessionId === sessionId) {
          echoesChanged = true
          return { ...chip, universeId: newUniverseId }
        }
        return chip
      })
      if (echoesChanged) {
        const echoesStore = useEchoesStore()
        await echoesStore.persist(nextEchoes)
      }
    }
    catch (e) {
      console.error('[MigrationResolver] Echo Chips migration failed:', e)
    }

    // 5. Backgrounds
    try {
      const lf = (await import('localforage')).default
      const STORAGE_PREFIX = 'bg-'
      await lf.iterate<any, void>(async (val, key) => {
        if (key.startsWith(STORAGE_PREFIX) && val.sessionId === sessionId) {
          const updated = { ...val, universeId: newUniverseId }
          await lf.setItem(key, updated)
        }
      })
      const backgroundStore = useBackgroundStore()
      await backgroundStore.initializeStore()
    }
    catch (e) {
      console.error('[MigrationResolver] Background migration failed:', e)
    }

    // 6. Update lifetime memory store if migrating active session
    if (activeSessionId.value === sessionId) {
      await lifetimeMemory.loadForCharacter(characterId, newUniverseId)
    }

    // Broadcast update so other windows reload
    broadcastStreamEvent({ type: 'session-refreshed', sessionId })
    debug(`[MigrationResolver] Completed migration for sessionId ${sessionId} to ${newUniverseId}`)
  }

  return {
    ready,
    isReady,
    initialize,

    activeSessionId,
    isEnsuringSession,
    messages,

    createSession,
    refreshDaemonSessions,
    setActiveSession,
    ensureActiveSessionForCharacter,
    autoTitleSession,
    cleanupMessages,
    getAllSessions,
    resetAllSessions,
    getCharacterIndex,
    getSessionDisplayTitle,

    ensureSession,
    loadSession,
    setSessionMessages,
    persistSessionMessages,
    getSessionMessages,
    getLastGroundedTurn,
    sessionMessages,
    sessionMetas,
    getSessionMeta,
    getSessionGeneration,
    bumpSessionGeneration,
    getSessionGenerationValue,

    deleteSession,
    renameSession,
    deleteMessage,
    deleteMessagesFromHere,
    forkSession,
    inscribeTurn,
    exportSessions,
    importSessions,
    refreshActiveSystemMessage,

    index,
    persistIndex,
    sessionGenerations,
    migrateSessionUniverse,

    buildShortTermMemoryContext,
    buildLifetimeMemoryContext,
  }
})
