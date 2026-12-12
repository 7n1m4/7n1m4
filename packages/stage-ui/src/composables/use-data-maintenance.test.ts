import JSZip from 'jszip'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useDataMaintenance } from './use-data-maintenance'

const {
  mockChatSessionsRepo,
  mockEchoChipsRepo,
  mockLifetimeMemoryRepo,
  mockAiriCardStore,
  mockChatIndex,
  mockSTMMBlocks,
  mockLTMMEntries,
  mockStorage,
  mockBackgroundStore,
  mockSetDaemonSessionCharacter,
  mockListDaemonSessions,
  mockImportDaemonSession,
  mockHasDaemon,
} = vi.hoisted(() => {
  return {
    mockChatSessionsRepo: {
      getSession: vi.fn(),
      saveSession: vi.fn(),
      deleteSession: vi.fn(),
    },
    mockEchoChipsRepo: {
      getAll: vi.fn(),
      saveAll: vi.fn(),
    },
    mockLifetimeMemoryRepo: {
      getByCharacter: vi.fn(),
      save: vi.fn(),
      delete: vi.fn(),
    },
    mockAiriCardStore: {
      cards: new Map<string, any>(),
      resetState: vi.fn(),
      addCard: vi.fn(async () => 'imported-card'),
    },
    mockChatIndex: {
      userId: 'local',
      characters: {} as Record<string, any>,
    },
    mockSTMMBlocks: { value: [] as any[] },
    mockLTMMEntries: { value: [] as any[] },
    mockStorage: {
      getKeys: vi.fn(async (): Promise<string[]> => []),
      getItemRaw: vi.fn(),
      setItemRaw: vi.fn(),
      removeItem: vi.fn(),
    },
    mockBackgroundStore: {
      entries: new Map(),
      addBackground: vi.fn(async () => 'bg-mock-entry-id'),
    },
    mockSetDaemonSessionCharacter: vi.fn(async () => {}),
    mockListDaemonSessions: vi.fn(async (_input?: { limit?: number, cursor?: unknown }): Promise<{ sessions: Array<{ id: string, title: string, createdAt: number, updatedAt: number, metadata: Record<string, unknown> }>, truncated: boolean, cursor?: unknown }> => ({ sessions: [], truncated: false })),
    mockImportDaemonSession: vi.fn(async (_jsonl?: string) => ({ status: 'applied', revision: 1 })),
    mockHasDaemon: vi.fn(() => false),
  }
})

vi.mock('../database/storage', () => ({
  storage: mockStorage,
  storageState: { isImportingRemoteData: false },
}))

vi.mock('../database/repos/chat-sessions.repo', () => ({
  chatSessionsRepo: mockChatSessionsRepo,
}))

vi.mock('../database/repos/echo-chips.repo', () => ({
  echoChipsRepo: mockEchoChipsRepo,
}))

vi.mock('../database/repos/lifetime-memory.repo', () => ({
  lifetimeMemoryRepo: mockLifetimeMemoryRepo,
}))

vi.mock('../stores/modules/airi-card', () => ({
  useAiriCardStore: () => mockAiriCardStore,
}))

vi.mock('../stores/chat/session-store', () => ({
  useChatSessionStore: () => ({
    ready: true,
    initialize: vi.fn(),
    index: mockChatIndex,
    resetAllSessions: vi.fn(),
    exportSessions: vi.fn(async () => ({
      format: 'chat-sessions-index:v1',
      index: mockChatIndex,
      sessions: {},
    })),
    importSessions: vi.fn(),
    sessionMessages: {},
    sessionMetas: {},
    sessionGenerations: {},
    persistIndex: vi.fn(),
  }),
}))

vi.mock('../stores/memory-short-term', () => ({
  useShortTermMemoryStore: () => ({
    load: vi.fn(async () => {}),
    blocks: mockSTMMBlocks.value,
    persist: vi.fn(async (blocks: any[]) => {
      mockSTMMBlocks.value = blocks
    }),
  }),
}))

vi.mock('../stores/memory-text-journal', () => ({
  useTextJournalStore: () => ({
    load: vi.fn(async () => {}),
    entries: mockLTMMEntries.value,
    persist: vi.fn(async (entries: any[]) => {
      mockLTMMEntries.value = entries
    }),
  }),
}))

vi.mock('../stores/background', () => ({
  useBackgroundStore: () => mockBackgroundStore,
}))

vi.mock('../stores/chat', () => ({
  useChatOrchestratorStore: () => ({
    cancelPendingSends: vi.fn(),
  }),
}))

vi.mock('../stores/display-models', () => ({
  useDisplayModelsStore: () => ({
    resetDisplayModels: vi.fn(),
  }),
}))

vi.mock('../stores/mcp', () => ({
  useMcpStore: () => ({
    resetState: vi.fn(),
  }),
}))

vi.mock('../stores/modules/consciousness', () => ({
  useConsciousnessStore: () => ({
    resetState: vi.fn(),
  }),
}))

vi.mock('../stores/modules/discord', () => ({
  useDiscordStore: () => ({
    resetState: vi.fn(),
  }),
}))

vi.mock('../stores/modules/hearing', () => ({
  useHearingStore: () => ({
    resetState: vi.fn(),
  }),
}))

vi.mock('../stores/modules/speech', () => ({
  useSpeechStore: () => ({
    resetState: vi.fn(),
  }),
}))

vi.mock('../stores/onboarding', () => ({
  useOnboardingStore: () => ({
    resetSetupState: vi.fn(),
  }),
}))

vi.mock('../stores/providers', () => ({
  useProvidersStore: () => ({
    resetProviderSettings: vi.fn(),
  }),
}))

vi.mock('../stores/settings', () => ({
  useSettings: () => ({
    stageModelSelected: 'preset-live2d-1',
    updateStageModel: vi.fn(),
    resetState: vi.fn(),
  }),
  useSettingsAudioDevice: () => ({
    resetState: vi.fn(),
  }),
}))

vi.mock('@proj-anima/stage-ui-live2d', () => ({
  useLive2d: () => ({
    resetState: vi.fn(),
  }),
}))

vi.mock('./daemon-rpc', () => ({
  hasDaemon: mockHasDaemon,
}))

vi.mock('./daemon-sessions', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./daemon-sessions')>()
  return {
    ...actual,
    setDaemonSessionCharacter: mockSetDaemonSessionCharacter,
    listDaemonSessions: mockListDaemonSessions,
    importDaemonSession: mockImportDaemonSession,
  }
})

describe('useDataMaintenance characterization tests', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    mockAiriCardStore.cards = new Map()
    mockSTMMBlocks.value = []
    mockLTMMEntries.value = []
    mockChatIndex.userId = 'local'
    mockChatIndex.characters = {}
    mockHasDaemon.mockReturnValue(false)
  })

  describe('characters Export & Import', () => {
    it('exports characters in airi-characters:v1 format', async () => {
      mockAiriCardStore.cards.set('card-1', { name: 'Airi', nickname: 'Airi-Chan' })
      const { exportAllCharacters } = useDataMaintenance()

      const blob = await exportAllCharacters()
      const text = await blob.text()
      const json = JSON.parse(text)

      expect(json.format).toBe('airi-characters:v1')
      expect(Array.isArray(json.cards)).toBe(true)
      expect(json.cards.length).toBe(1)
      expect(json.cards[0][0]).toBe('card-1')
      expect(json.cards[0][1].name).toBe('Airi')
    })

    it('imports characters and skips already existing IDs to prevent overwrites', async () => {
      mockAiriCardStore.cards.set('existing-card', { name: 'Original' })
      const { importAllCharacters } = useDataMaintenance()

      await importAllCharacters({
        format: 'airi-characters:v1',
        cards: [
          ['existing-card', { name: 'Should Not Overwrite' }],
          ['new-card', { name: 'New Companion' }],
        ],
      })

      expect(mockAiriCardStore.cards.get('existing-card').name).toBe('Original')
      expect(mockAiriCardStore.cards.get('new-card').name).toBe('New Companion')
    })
  })

  describe('memory Export & Import', () => {
    it('exports short term and text journal memory blocks', async () => {
      mockSTMMBlocks.value = [{ id: 'stmm-1', summary: 'Day 1 recap' }]
      mockLTMMEntries.value = [{ id: 'ltmm-1', content: 'Journal note' }]
      const { exportMemory } = useDataMaintenance()

      const blob = await exportMemory()
      const text = await blob.text()
      const json = JSON.parse(text)

      expect(json.format).toBe('airi-memory:v1')
      expect(json.shortTermBlocks).toHaveLength(1)
      expect(json.journalEntries).toHaveLength(1)
    })

    it('imports memory without duplicating existing block IDs', async () => {
      mockSTMMBlocks.value = [{ id: 'stmm-1', summary: 'Day 1' }]
      mockLTMMEntries.value = [{ id: 'ltmm-1', content: 'Note 1' }]
      const { importMemory } = useDataMaintenance()

      await importMemory({
        format: 'airi-memory:v1',
        shortTermBlocks: [
          { id: 'stmm-1', summary: 'Duplicate' },
          { id: 'stmm-2', summary: 'Day 2' },
        ],
        journalEntries: [
          { id: 'ltmm-1', content: 'Duplicate note' },
          { id: 'ltmm-2', content: 'Note 2' },
        ],
      })

      expect(mockSTMMBlocks.value).toHaveLength(2)
      expect(mockSTMMBlocks.value.map(b => b.id)).toEqual(['stmm-1', 'stmm-2'])
      expect(mockLTMMEntries.value).toHaveLength(2)
      expect(mockLTMMEntries.value.map(e => e.id)).toEqual(['ltmm-1', 'ltmm-2'])
    })
  })

  describe('orphan Detection (getOrphanedGroups)', () => {
    it('identifies character IDs in the session index that do not exist in cards store', async () => {
      mockAiriCardStore.cards.set('default', { name: 'ReLU' })

      mockChatIndex.characters = {
        'default': {
          activeSessionId: 'sess-default',
          sessions: {
            'sess-default': { messageCount: 10, updatedAt: 1000 },
          },
        },
        'orphan-yuriel': {
          activeSessionId: 'sess-yuriel-active',
          sessions: {
            'sess-yuriel-1': { messageCount: 20, updatedAt: 2000 },
            'sess-yuriel-active': { messageCount: 43, updatedAt: 3000 },
          },
        },
      }

      mockChatSessionsRepo.getSession.mockImplementation(async (sid: string) => {
        if (sid === 'sess-yuriel-active') {
          return {
            messages: [{ content: 'Hello Sorako, remember me?' }],
          }
        }
        return null
      })

      const { getOrphanedGroups } = useDataMaintenance()
      const orphans = await getOrphanedGroups()

      expect(orphans).toHaveLength(1)
      expect(orphans[0].characterId).toBe('orphan-yuriel')
      expect(orphans[0].messageCount).toBe(63)
      expect(orphans[0].lastActive).toBe(3000)
      expect(orphans[0].preview).toBe('Hello Sorako, remember me?')
    })
  })

  describe('orphan Restoration (restoreOrphanedGroups)', () => {
    it('restores orphan as a new companion card when targetId is "new"', async () => {
      mockChatIndex.characters = {
        'orphan-yuriel': {
          activeSessionId: 'sess-empty',
          sessions: {
            'sess-empty': { messageCount: 0, updatedAt: 1000 },
            'sess-populated': { messageCount: 63, updatedAt: 2000 },
          },
        },
      }

      const { restoreOrphanedGroups } = useDataMaintenance()
      await restoreOrphanedGroups({ 'orphan-yuriel': 'new' })

      expect(mockAiriCardStore.cards.has('orphan-yuriel')).toBe(true)
      expect(mockAiriCardStore.cards.get('orphan-yuriel').name).toBe('orphan-yuriel')
      expect(mockChatIndex.characters['orphan-yuriel'].activeSessionId).toBe('sess-populated')
    })

    it('merges orphan sessions into existing companion and migrates multi-pillar memory records', async () => {
      mockAiriCardStore.cards.set('default', { name: 'ReLU' })

      mockChatIndex.characters = {
        'default': {
          activeSessionId: 'sess-default-blank',
          sessions: {
            'sess-default-blank': { messageCount: 0, updatedAt: 500 },
          },
        },
        'orphan-yuriel': {
          activeSessionId: 'sess-yuriel-main',
          sessions: {
            'sess-yuriel-main': { messageCount: 63, updatedAt: 2000 },
          },
        },
      }

      mockSTMMBlocks.value = [
        { id: 'stmm-yuriel', characterId: 'orphan-yuriel', summary: 'Yuriel summary' },
      ]
      mockLTMMEntries.value = [
        { id: 'ltmm-yuriel', characterId: 'orphan-yuriel', content: 'Yuriel memory' },
      ]
      mockLifetimeMemoryRepo.getByCharacter.mockResolvedValue({
        id: 'lifetime-yuriel',
        characterId: 'orphan-yuriel',
      })
      mockEchoChipsRepo.getAll.mockResolvedValue([
        { id: 'chip-1', characterId: 'orphan-yuriel', content: 'sweet smile' },
      ])

      const { restoreOrphanedGroups } = useDataMaintenance()
      await restoreOrphanedGroups({ 'orphan-yuriel': 'default' })

      expect(mockChatIndex.characters['orphan-yuriel']).toBeUndefined()

      const targetChar = mockChatIndex.characters.default
      expect(targetChar.sessions['sess-yuriel-main']).toBeDefined()
      expect(targetChar.sessions['sess-yuriel-main'].characterId).toBe('default')
      expect(targetChar.activeSessionId).toBe('sess-yuriel-main')

      expect(mockSTMMBlocks.value[0].characterId).toBe('default')
      expect(mockLTMMEntries.value[0].characterId).toBe('default')
      expect(mockLifetimeMemoryRepo.save).toHaveBeenCalledWith('default', 'global', expect.objectContaining({ characterId: 'default' }))
      expect(mockLifetimeMemoryRepo.delete).toHaveBeenCalledWith('orphan-yuriel', 'global')
      expect(mockEchoChipsRepo.saveAll).toHaveBeenCalledWith('local', expect.arrayContaining([
        expect.objectContaining({ characterId: 'default' }),
      ]))
    })

    it('merge re-stamps via daemon character.set first when a daemon backs the stage', async () => {
      mockHasDaemon.mockReturnValue(true)
      mockChatIndex.characters = {
        'orphan-yuriel': {
          activeSessionId: 'sess-yuriel-main',
          sessions: {
            'sess-yuriel-main': { messageCount: 63, updatedAt: 2000 },
          },
        },
      }
      mockChatSessionsRepo.getSession.mockResolvedValue({
        meta: { sessionId: 'sess-yuriel-main', characterId: 'orphan-yuriel' },
        messages: [],
      })

      const { restoreOrphanedGroups } = useDataMaintenance()
      await restoreOrphanedGroups({ 'orphan-yuriel': 'default' })

      expect(mockSetDaemonSessionCharacter).toHaveBeenCalledWith('sess-yuriel-main', 'default')
      expect(mockChatSessionsRepo.saveSession).toHaveBeenCalledWith('sess-yuriel-main', expect.objectContaining({
        meta: expect.objectContaining({ characterId: 'default' }),
      }))
    })

    it('merge still succeeds local-only when the daemon character.set fails', async () => {
      mockHasDaemon.mockReturnValue(true)
      mockSetDaemonSessionCharacter.mockRejectedValueOnce(new Error('daemon down'))
      mockChatIndex.characters = {
        'orphan-yuriel': {
          activeSessionId: 'sess-yuriel-main',
          sessions: {
            'sess-yuriel-main': { messageCount: 63, updatedAt: 2000 },
          },
        },
      }
      mockChatSessionsRepo.getSession.mockResolvedValue({
        meta: { sessionId: 'sess-yuriel-main', characterId: 'orphan-yuriel' },
        messages: [],
      })

      const { restoreOrphanedGroups } = useDataMaintenance()
      await expect(restoreOrphanedGroups({ 'orphan-yuriel': 'default' })).resolves.not.toThrow()

      expect(mockSetDaemonSessionCharacter).toHaveBeenCalledWith('sess-yuriel-main', 'default')
      expect(mockChatSessionsRepo.saveSession).toHaveBeenCalledWith('sess-yuriel-main', expect.objectContaining({
        meta: expect.objectContaining({ characterId: 'default' }),
      }))
      expect(mockChatIndex.characters.default.sessions['sess-yuriel-main'].characterId).toBe('default')
    })
  })

  describe('data Vault Archive & Commit', () => {
    it('exports selected domains as a zip archive and commits extracted data', async () => {
      mockAiriCardStore.cards.set('card-test', { name: 'Test Companion' })
      mockSTMMBlocks.value = [{ id: 'stmm-test', summary: 'Recap' }]

      const { exportDataVaultArchive, commitVaultImport } = useDataMaintenance()

      const zipBlob = await exportDataVaultArchive({
        characters: true,
        memory: true,
      })

      expect(zipBlob).toBeInstanceOf(Blob)
      expect(zipBlob.size).toBeGreaterThan(0)

      // Test committing extracted vault payload
      const mockPayload: any = {
        manifest: { domains: ['characters'] },
        characters: [
          ['new-vault-card', { name: 'From Vault' }],
        ],
      }

      await commitVaultImport(mockPayload)
      expect(mockAiriCardStore.cards.has('new-vault-card')).toBe(true)
      expect(mockAiriCardStore.cards.get('new-vault-card').name).toBe('From Vault')
    })
  })

  describe('orphan Nuking (nukeOrphanedGroups)', () => {
    it('deletes sessions from repository and removes character from index and memory stores', async () => {
      mockChatIndex.characters = {
        'orphan-junk': {
          sessions: {
            'sess-junk-1': { messageCount: 5 },
            'sess-junk-2': { messageCount: 1 },
          },
        },
      }

      mockSTMMBlocks.value = [
        { id: 'stmm-junk', characterId: 'orphan-junk', content: 'Orphan STMM' },
        { id: 'stmm-keep', characterId: 'valid-char', content: 'Keep this' },
      ]
      mockLTMMEntries.value = [
        { id: 'ltmm-junk', characterId: 'orphan-junk', text: 'Orphan LTMM' },
        { id: 'ltmm-keep', characterId: 'valid-char', text: 'Keep this' },
      ]

      const { nukeOrphanedGroups } = useDataMaintenance()
      await nukeOrphanedGroups(['orphan-junk'])

      expect(mockChatSessionsRepo.deleteSession).toHaveBeenCalledWith('sess-junk-1')
      expect(mockChatSessionsRepo.deleteSession).toHaveBeenCalledWith('sess-junk-2')
      expect(mockChatIndex.characters['orphan-junk']).toBeUndefined()

      expect(mockSTMMBlocks.value).toEqual([
        { id: 'stmm-keep', characterId: 'valid-char', content: 'Keep this' },
      ])
      expect(mockLTMMEntries.value).toEqual([
        { id: 'ltmm-keep', characterId: 'valid-char', text: 'Keep this' },
      ])
      expect(mockLifetimeMemoryRepo.delete).toHaveBeenCalledWith('orphan-junk', 'global')
    })
  })

  describe('card zip session import (site-1 daemon-first)', () => {
    async function buildCardZip(sessions: Record<string, unknown>): Promise<File> {
      const zip = new JSZip()
      zip.file('manifest.json', JSON.stringify({
        format: 'airi-card-package',
        card: { path: 'card.json', spec: 'chara_card_v3' },
        resources: { memories: { chatSessions: { path: 'memories/chat_sessions.json' } } },
      }))
      zip.file('card.json', JSON.stringify({
        spec: 'chara_card_v3',
        data: { name: 'Imported Char' },
      }))
      zip.file('memories/chat_sessions.json', JSON.stringify({ sessions }))
      return new File([await zip.generateAsync({ type: 'blob' })], 'card.zip')
    }

    const importedRecord = {
      meta: { sessionId: 'sess-imported', characterId: 'old-card', title: 'Imported', createdAt: 1000, updatedAt: 1000 },
      messages: [{ id: 'm-1', role: 'user', content: 'hello', createdAt: 1000 }],
    }

    it('re-keys a daemon-known id found by the full paginated scan and writes the re-keyed id daemon-first', async () => {
      mockHasDaemon.mockReturnValue(true)
      mockChatSessionsRepo.getSession.mockResolvedValue(null)
      mockListDaemonSessions
        .mockResolvedValueOnce({ sessions: [{ id: 'other', title: '', createdAt: 0, updatedAt: 0, metadata: {} }], truncated: true, cursor: 'c1' })
        .mockResolvedValueOnce({ sessions: [{ id: 'sess-imported', title: '', createdAt: 0, updatedAt: 0, metadata: {} }], truncated: false })

      const { importCardZipPackage } = useDataMaintenance()
      const result = await importCardZipPackage(await buildCardZip({ 'sess-imported': importedRecord }))

      expect(result.importedSessionCount).toBe(1)
      expect(result.warnings.some(w => w.includes('re-keyed on import'))).toBe(true)
      expect(mockListDaemonSessions).toHaveBeenCalledTimes(2)
      expect(mockImportDaemonSession).toHaveBeenCalledTimes(1)
      const jsonl = mockImportDaemonSession.mock.calls[0][0] as string
      const header = JSON.parse(jsonl.split('\n')[0])
      expect(header.session.id).not.toBe('sess-imported')
      expect(mockChatSessionsRepo.saveSession).toHaveBeenCalledWith(header.session.id, expect.objectContaining({
        meta: expect.objectContaining({ sessionId: header.session.id }),
      }))
    })

    it('falls back to local-only success when the daemon write fails', async () => {
      mockHasDaemon.mockReturnValue(true)
      mockChatSessionsRepo.getSession.mockResolvedValue(null)
      mockListDaemonSessions.mockResolvedValue({ sessions: [], truncated: false })
      mockImportDaemonSession.mockRejectedValue(new Error('daemon down'))

      const { importCardZipPackage } = useDataMaintenance()
      const result = await importCardZipPackage(await buildCardZip({ 'sess-imported': importedRecord }))

      expect(result.importedSessionCount).toBe(1)
      expect(mockImportDaemonSession).toHaveBeenCalledTimes(1)
      expect(mockChatSessionsRepo.saveSession).toHaveBeenCalledWith('sess-imported', expect.objectContaining({
        meta: expect.objectContaining({ sessionId: 'sess-imported' }),
      }))
      expect(mockChatIndex.characters['imported-card'].sessions['sess-imported']).toBeDefined()
    })

    it('keeps the no-daemon path unchanged (no scan, no daemon write)', async () => {
      mockChatSessionsRepo.getSession.mockResolvedValue(null)

      const { importCardZipPackage } = useDataMaintenance()
      const result = await importCardZipPackage(await buildCardZip({ 'sess-imported': importedRecord }))

      expect(result.importedSessionCount).toBe(1)
      expect(mockListDaemonSessions).not.toHaveBeenCalled()
      expect(mockImportDaemonSession).not.toHaveBeenCalled()
      expect(mockChatSessionsRepo.saveSession).toHaveBeenCalledWith('sess-imported', expect.objectContaining({
        meta: expect.objectContaining({ sessionId: 'sess-imported' }),
      }))
    })
  })
})
