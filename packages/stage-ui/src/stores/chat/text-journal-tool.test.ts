import type { DaemonJournalEntry } from '../../composables/daemon-memory'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import {
  createTextJournalTool,
  executeCreateTextJournalEntry,
  executeSearchTextJournalEntries,
  executeTextJournalAction,
  textJournalParams,
} from '../modules/tools/text-journal'

const seams = vi.hoisted(() => ({
  append: vi.fn(async (_content: string, _kind?: string) => 'entry-1'),
  searchDaemon: vi.fn(async (_query: string, _limit?: number) => [] as DaemonJournalEntry[]),
  searchBlocks: vi.fn(() => [] as unknown[]),
  loadShortTerm: vi.fn(async () => {}),
}))
const mockAppend = seams.append
const mockSearchDaemon = seams.searchDaemon
const mockSearchBlocks = seams.searchBlocks
const mockLoadShortTerm = seams.loadShortTerm

vi.mock('../../composables/daemon-memory', () => ({
  appendDaemonJournalEntry: seams.append,
  searchDaemonJournal: seams.searchDaemon,
}))

vi.mock('../memory-short-term', () => ({
  useShortTermMemoryStore: () => ({
    load: mockLoadShortTerm,
    searchBlocks: mockSearchBlocks,
  }),
}))

describe('text_journal tool (Consumer 3)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    mockAppend.mockResolvedValue('entry-1')
    mockSearchDaemon.mockResolvedValue([])
    mockSearchBlocks.mockReturnValue([])
    mockLoadShortTerm.mockResolvedValue(undefined)
  })

  describe('schema validation (textJournalParams)', () => {
    it('accepts search action with only query provided (omitted optional fields)', () => {
      const res = textJournalParams.safeParse({
        action: 'search',
        query: 'door access pin code',
      })
      expect(res.success).toBe(true)
      if (res.success) {
        expect(res.data.action).toBe('search')
        expect(res.data.query).toBe('door access pin code')
        expect(res.data.limit).toBeUndefined()
        expect(res.data.title).toBeUndefined()
        expect(res.data.content).toBeUndefined()
      }
    })

    it('accepts explicit null values for optional fields', () => {
      const res = textJournalParams.safeParse({
        action: 'search',
        query: 'cafeteria heist',
        title: null,
        content: null,
        limit: null,
      })
      expect(res.success).toBe(true)
    })

    it('accepts create action with title and content', () => {
      const res = textJournalParams.safeParse({
        action: 'create',
        title: 'Secret Ramen Cache',
        content: 'Hid three packs of tonkotsu ramen under the desk.',
      })
      expect(res.success).toBe(true)
    })

    it('rejects invalid action', () => {
      const res = textJournalParams.safeParse({
        action: 'delete',
        query: 'something',
      })
      expect(res.success).toBe(false)
    })

    it('clamps or validates limit bounds', () => {
      expect(textJournalParams.safeParse({ action: 'search', query: 'test', limit: 0 }).success).toBe(false)
      expect(textJournalParams.safeParse({ action: 'search', query: 'test', limit: 15 }).success).toBe(false)
      expect(textJournalParams.safeParse({ action: 'search', query: 'test', limit: 5 }).success).toBe(true)
    })
  })

  describe('executeCreateTextJournalEntry', () => {
    it('returns error when content is empty or whitespace', async () => {
      const res1 = await executeCreateTextJournalEntry({ content: '' })
      expect(res1).toContain('Error: content is required')

      const res2 = await executeCreateTextJournalEntry({ content: '   ' })
      expect(res2).toContain('Error: content is required')
      expect(mockAppend).not.toHaveBeenCalled()
    })

    it('calls appendDaemonJournalEntry and returns confirmation message', async () => {
      mockAppend.mockResolvedValueOnce('entry-eva')

      const res = await executeCreateTextJournalEntry({
        title: 'EVA Unit 02 Maintenance',
        content: 'Synchronized power couplings.',
      })

      expect(mockAppend).toHaveBeenCalledWith('Synchronized power couplings.', 'note')
      expect(res).toBe('Saved text journal entry "EVA Unit 02 Maintenance" (id: entry-eva).')
    })

    it('falls back to title when content is omitted or empty', async () => {
      mockAppend.mockResolvedValueOnce('entry-rick')

      const res = await executeCreateTextJournalEntry({
        title: 'Rick and Richard\'s Dynamic',
      })

      expect(mockAppend).toHaveBeenCalledWith('Rick and Richard\'s Dynamic', 'note')
      expect(res).toBe('Saved text journal entry "Rick and Richard\'s Dynamic" (id: entry-rick).')
    })

    it('supports entry and text aliases when content is omitted', async () => {
      mockAppend.mockResolvedValueOnce('entry-portal')

      const res = await executeCreateTextJournalEntry({
        title: 'Portal Gun Coordinates',
        entry: 'Dimension C-137 calibration values',
      })

      expect(mockAppend).toHaveBeenCalledWith('Dimension C-137 calibration values', 'note')
      expect(res).toBe('Saved text journal entry "Portal Gun Coordinates" (id: entry-portal).')

      mockAppend.mockResolvedValueOnce('entry-portal-2')
      const res2 = await executeCreateTextJournalEntry({
        title: 'Portal Gun Coordinates',
        text: 'Dimension C-137 calibration values',
      })

      expect(mockAppend).toHaveBeenLastCalledWith('Dimension C-137 calibration values', 'note')
      expect(res2).toBe('Saved text journal entry "Portal Gun Coordinates" (id: entry-portal-2).')
    })
  })

  describe('executeSearchTextJournalEntries', () => {
    it('returns error when query is empty or whitespace', async () => {
      const res = await executeSearchTextJournalEntries({ query: '   ' })
      expect(res).toContain('Error: query is required')
      expect(mockSearchDaemon).not.toHaveBeenCalled()
    })

    it('maps daemon journal entries into structured Level 1 evidence objects', async () => {
      mockSearchDaemon.mockResolvedValueOnce([
        {
          id: 'journal-8',
          kind: 'note',
          content: 'A deep reflection on what happened in Tokyo-3.',
          createdAt: Date.parse('2026-05-30T10:00:00.000Z'),
          updatedAt: Date.parse('2026-05-30T10:00:00.000Z'),
        },
        {
          id: 'stmm-2',
          kind: 'summary',
          content: 'Yesterday we had lunch at the rooftop and planned the prank.',
          createdAt: Date.parse('2026-06-04T00:00:00.000Z'),
          updatedAt: Date.parse('2026-06-04T00:00:00.000Z'),
        },
        {
          id: 'dream-1',
          kind: 'dream',
          content: 'The door code for cafeteria storage was 3-3-9-0.',
          createdAt: Date.parse('2026-06-05T14:30:00.000Z'),
          updatedAt: Date.parse('2026-06-05T14:30:00.000Z'),
        },
        {
          id: 'mile-1',
          kind: 'milestone',
          content: 'Asuka pilots Evangelion Unit-02.',
          createdAt: Date.parse('2026-06-01T12:00:00.000Z'),
          updatedAt: Date.parse('2026-06-01T12:00:00.000Z'),
        },
      ])

      const rawResult = await executeSearchTextJournalEntries({
        query: 'door code EVA Asuka',
        limit: 5,
      })

      expect(mockSearchDaemon).toHaveBeenCalledWith('door code EVA Asuka', 5)

      const evidence = JSON.parse(rawResult)
      expect(Array.isArray(evidence)).toBe(true)
      expect(evidence).toHaveLength(4)

      // Long-Term Journal Entry
      expect(evidence[0]).toEqual({
        id: 'journal-8',
        layer: 'long-term',
        date: '2026-05-30',
        subject: 'A deep reflection on what happened in To',
        fact: 'A deep reflection on what happened in To',
        observed_text: 'A deep reflection on what happened in Tokyo-3.',
      })

      // Summary kind maps to short-term layer
      expect(evidence[1]).toEqual({
        id: 'stmm-2',
        layer: 'short-term',
        date: '2026-06-04',
        subject: 'Yesterday we had lunch at the rooftop an',
        fact: 'Yesterday we had lunch at the rooftop an',
        observed_text: 'Yesterday we had lunch at the rooftop and planned the prank.',
      })

      // Dream Entry
      expect(evidence[2]).toEqual({
        id: 'dream-1',
        layer: 'long-term',
        date: '2026-06-05',
        subject: 'The door code for cafeteria storage was ',
        fact: 'The door code for cafeteria storage was ',
        observed_text: 'The door code for cafeteria storage was 3-3-9-0.',
      })

      // Milestone Entry
      expect(evidence[3]).toEqual({
        id: 'mile-1',
        layer: 'long-term',
        date: '2026-06-01',
        subject: 'Asuka pilots Evangelion Unit-02.',
        fact: 'Asuka pilots Evangelion Unit-02.',
        observed_text: 'Asuka pilots Evangelion Unit-02.',
      })
    })

    it('falls back to shortTermStore if daemon search returns no items', async () => {
      mockSearchDaemon.mockResolvedValueOnce([])
      mockSearchBlocks.mockReturnValueOnce([
        {
          id: 'block-9',
          date: '2026-06-03',
          summary: 'Met Shinji near the convenience store.',
        },
      ])

      const rawResult = await executeSearchTextJournalEntries({
        query: 'convenience store',
      })

      expect(mockLoadShortTerm).toHaveBeenCalled()
      expect(mockSearchBlocks).toHaveBeenCalledWith({
        query: 'convenience store',
        limit: 5,
      })

      const evidence = JSON.parse(rawResult)
      expect(evidence).toHaveLength(1)
      expect(evidence[0]).toEqual({
        id: 'block-9',
        layer: 'short-term',
        date: '2026-06-03',
        subject: 'Recap: 2026-06-03',
        fact: 'Met Shinji near the convenience store.',
        observed_text: 'Met Shinji near the convenience store.',
      })
    })

    it('returns empty array string when both daemon and short-term yield 0 matches', async () => {
      mockSearchDaemon.mockResolvedValueOnce([])
      mockSearchBlocks.mockReturnValueOnce([])

      const rawResult = await executeSearchTextJournalEntries({
        query: 'nonexistent alien spaceship',
      })

      expect(rawResult).toBe('[]')
    })
  })

  describe('executeTextJournalAction router', () => {
    it('routes "create" action properly', async () => {
      mockAppend.mockResolvedValueOnce('entry-note')

      const res = await executeTextJournalAction({
        action: 'create',
        title: 'Note',
        content: 'Testing create action router.',
      })

      expect(mockAppend).toHaveBeenCalledWith('Testing create action router.', 'note')
      expect(res).toContain('Saved text journal entry "Note"')
    })

    it('routes "search" action properly', async () => {
      mockSearchDaemon.mockResolvedValueOnce([])
      mockSearchBlocks.mockReturnValueOnce([])

      const res = await executeTextJournalAction({
        action: 'search',
        query: 'testing query',
      })

      expect(res).toBe('[]')
    })

    it('returns no-op message for unknown action', async () => {
      const res = await executeTextJournalAction({ action: 'nope' } as never)
      expect(res).toBe('No text journal action performed.')
    })
  })
})

describe('createTextJournalTool factory', () => {
  it('creates an xsai tool named text_journal with parameters and execute function', async () => {
    mockAppend.mockResolvedValueOnce('tool-1')
    const toolDef = await createTextJournalTool()
    expect(toolDef.function.name).toBe('text_journal')
    expect(typeof toolDef.execute).toBe('function')
    const created = await toolDef.execute({ action: 'create', content: 'hello tool' }, { messages: [], toolCallId: '' })
    expect(created).toContain('Saved text journal entry')
  })
})
