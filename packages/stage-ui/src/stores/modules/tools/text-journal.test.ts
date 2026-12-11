import type { DaemonJournalEntry } from '../../../composables/daemon-memory'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import {
  createTextJournalTool,
  executeCreateTextJournalEntry,
  executeSearchTextJournalEntries,
  executeTextJournalAction,
  textJournalParams,
} from './text-journal'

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

vi.mock('../../../composables/daemon-memory', () => ({
  appendDaemonJournalEntry: seams.append,
  searchDaemonJournal: seams.searchDaemon,
}))
vi.mock('../../memory-short-term', () => ({
  useShortTermMemoryStore: () => ({
    load: mockLoadShortTerm,
    searchBlocks: mockSearchBlocks,
  }),
}))

describe('text-journal module (daemon-direct)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    mockAppend.mockResolvedValue('entry-1')
    mockSearchDaemon.mockResolvedValue([])
    mockSearchBlocks.mockReturnValue([])
  })

  it('creates entry from content via journal.append', async () => {
    const res = await executeCreateTextJournalEntry({ content: 'hello world' })
    expect(mockAppend).toHaveBeenCalledWith('hello world', 'note')
    expect(res).toBe('Saved text journal entry "hello world" (id: entry-1).')
  })

  it('creates entry using title when content missing', async () => {
    const res = await executeCreateTextJournalEntry({ title: 'My Title' })
    expect(mockAppend).toHaveBeenCalledWith('My Title', 'note')
    expect(res).toBe('Saved text journal entry "My Title" (id: entry-1).')
  })

  it('returns Saved without id suffix when daemon omits id', async () => {
    mockAppend.mockResolvedValueOnce('')
    const res = await executeCreateTextJournalEntry({ content: 'hello world' })
    expect(res).toBe('Saved text journal entry "hello world".')
  })

  it('returns error when no content and does not append', async () => {
    const res = await executeCreateTextJournalEntry({})
    expect(res).toContain('Error: content is required')
    expect(mockAppend).not.toHaveBeenCalled()
  })

  it('truncates title to 40 chars but appends full content', async () => {
    const long = 'a'.repeat(60)
    const res = await executeCreateTextJournalEntry({ content: long })
    expect(mockAppend).toHaveBeenCalledWith(long, 'note')
    expect(res).toContain(`"${long.slice(0, 40)}"`)
  })

  it('searches daemon journal entries', async () => {
    mockSearchDaemon.mockResolvedValueOnce([
      { id: '1', kind: 'note', content: 'c', createdAt: Date.parse('2024-01-02T00:00:00Z'), updatedAt: Date.parse('2024-01-02T00:00:00Z') },
    ])
    const res = await executeSearchTextJournalEntries({ query: 'q', limit: 3 })
    const parsed = JSON.parse(res)
    expect(mockSearchDaemon).toHaveBeenCalledWith('q', 3)
    expect(parsed).toHaveLength(1)
    expect(parsed[0].layer).toBe('long-term')
    expect(parsed[0].date).toBe('2024-01-02')
    expect(parsed[0].fact).toBe('c')
    expect(parsed[0].observed_text).toBe('c')
    expect(parsed[0].relevanceScore).toBeUndefined()
  })

  it('summary kind maps to short-term layer', async () => {
    mockSearchDaemon.mockResolvedValueOnce([
      { id: '3', kind: 'summary', content: 'c', createdAt: Date.parse('2024-05-06T00:00:00Z'), updatedAt: Date.parse('2024-05-06T00:00:00Z') },
    ])
    const res = await executeSearchTextJournalEntries({ query: 'q' })
    const parsed = JSON.parse(res)
    expect(parsed[0].layer).toBe('short-term')
  })

  it('falls back to short-term blocks when daemon returns no entries', async () => {
    mockSearchDaemon.mockResolvedValueOnce([])
    mockSearchBlocks.mockReturnValueOnce([
      { id: 'b1', date: '2024-01-01', summary: 'sum', createdAt: '2024-01-01T00:00:00Z' },
    ])
    const res = await executeSearchTextJournalEntries({ query: 'q' })
    const parsed = JSON.parse(res)
    expect(parsed).toHaveLength(1)
    expect(parsed[0].layer).toBe('short-term')
    expect(parsed[0].fact).toBe('sum')
    expect(parsed[0].date).toBe('2024-01-01')
  })

  it('falls back to short-term blocks when daemon search throws', async () => {
    mockSearchDaemon.mockRejectedValueOnce(new Error('daemon unreachable'))
    mockSearchBlocks.mockReturnValueOnce([
      { id: 'b2', summary: 'sum2', createdAt: '2024-02-03T00:00:00Z' },
    ])
    const res = await executeSearchTextJournalEntries({ query: 'q' })
    const parsed = JSON.parse(res)
    expect(parsed[0].date).toBe('2024-02-03')
  })

  it('short-term block without date or createdAt', async () => {
    mockSearchDaemon.mockResolvedValueOnce([])
    mockSearchBlocks.mockReturnValueOnce([
      { id: 'b3', summary: 'sum3' },
    ])
    const res = await executeSearchTextJournalEntries({ query: 'q' })
    const parsed = JSON.parse(res)
    expect(parsed[0].date).toBe('')
    expect(parsed[0].subject).toBe('Recap: undefined')
  })

  it('returns empty array when no fallback', async () => {
    mockSearchDaemon.mockResolvedValueOnce([])
    mockSearchBlocks.mockReturnValueOnce([])
    const res = await executeSearchTextJournalEntries({ query: 'q' })
    expect(JSON.parse(res)).toEqual([])
  })

  it('requires query and does not search', async () => {
    const res = await executeSearchTextJournalEntries({})
    expect(res).toContain('Error: query is required')
    expect(mockSearchDaemon).not.toHaveBeenCalled()
  })

  it('action dispatch create', async () => {
    const res = await executeTextJournalAction({ action: 'create', content: 'x' })
    expect(res).toContain('Saved')
    expect(mockAppend).toHaveBeenCalledWith('x', 'note')
  })

  it('action dispatch search', async () => {
    mockSearchDaemon.mockResolvedValueOnce([])
    mockSearchBlocks.mockReturnValueOnce([])
    const res = await executeTextJournalAction({ action: 'search', query: 'q' })
    expect(JSON.parse(res)).toEqual([])
  })

  it('no-op message', async () => {
    const res = await executeTextJournalAction({ action: 'nope' as never })
    expect(res).toBe('No text journal action performed.')
  })

  it('createTextJournalTool factory', async () => {
    mockAppend.mockResolvedValueOnce('tool-1')
    const toolDef = await createTextJournalTool()
    expect(toolDef.function.name).toBe('text_journal')
    expect(typeof toolDef.execute).toBe('function')
    const created = await toolDef.execute({ action: 'create', content: 'hello tool' }, { messages: [], toolCallId: '' })
    expect(created).toContain('Saved text journal entry')
  })

  it('params schema validates', () => {
    const r = textJournalParams.safeParse({ action: 'create', content: 'x' })
    expect(r.success).toBe(true)
    const r2 = textJournalParams.safeParse({ action: 'nope' })
    expect(r2.success).toBe(false)
  })
})
