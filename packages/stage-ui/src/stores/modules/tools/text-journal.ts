import type { Tool } from '@xsai/shared-chat'

import z from 'zod'

import { tool } from '@xsai/tool'

import { appendDaemonJournalEntry, searchDaemonJournal, type DaemonJournalEntry } from '../../../composables/daemon-memory'
import { useShortTermMemoryStore } from '../../memory-short-term'

export interface TextJournalEvidenceItem {
  id: string
  layer: 'long-term' | 'short-term' | 'dialogue' | 'knowledge-graph'
  date: string
  subject?: string
  fact: string
  observed_text: string
  relevanceScore?: number
}

export const textJournalParams = z.object({
  action: z.enum(['create', 'search']).describe('Choose one: "create" to log a new memory entry, or "search" to query memories.'),
  title: z.string().nullish().describe('Short human-readable label for the journal entry when creating.'),
  content: z.string().nullish().describe('The journal entry text to append for the active character when creating. Required when action is "create".'),
  entry: z.string().nullish().describe('Alias for content when action is "create".'),
  text: z.string().nullish().describe('Alias for content when action is "create".'),
  query: z.string().nullish().describe('Keyword or concept query to search within memories (dialogue history, recaps, knowledge graph, journal). Required when action is "search".'),
  limit: z.number().int().min(1).max(10).nullish().describe('Maximum number of search results to return (1-10, default 5).'),
})

export async function executeCreateTextJournalEntry(params: {
  title?: string
  content?: string
  entry?: string
  text?: string
}) {
  const contentCandidate = params.content?.trim() || params.entry?.trim() || params.text?.trim()
  const titleCandidate = params.title?.trim()
  const resolvedContent = contentCandidate || titleCandidate || ''

  if (!resolvedContent)
    return 'Error: content is required for text_journal.create. Please provide the content you wish to save.'

  const resolvedTitle = titleCandidate || resolvedContent.slice(0, 40)
  const id = await appendDaemonJournalEntry(resolvedContent, 'note')

  return `Saved text journal entry "${resolvedTitle}"${id ? ` (id: ${id})` : ''}.`
}

export async function executeSearchTextJournalEntries(params: { query?: string, limit?: number }) {
  if (!params.query?.trim())
    return 'Error: query is required for text_journal.search. Please provide a keyword query to search.'

  const limit = Math.max(1, Math.min(params.limit ?? 5, 10))

  let daemonEntries: DaemonJournalEntry[] = []
  try {
    daemonEntries = await searchDaemonJournal(params.query, limit)
  }
  catch {
    daemonEntries = []
  }

  if (daemonEntries.length > 0) {
    const evidenceList: TextJournalEvidenceItem[] = daemonEntries.map((entry) => {
      const layer: TextJournalEvidenceItem['layer'] = entry.kind === 'summary'
        ? 'short-term'
        : 'long-term'

      const date = entry.createdAt ? new Date(entry.createdAt).toISOString().split('T')[0] : ''
      const fact = entry.content.trim().slice(0, 40)

      return {
        id: entry.id,
        layer,
        date,
        subject: fact || undefined,
        fact: fact || entry.content,
        observed_text: entry.content,
      }
    })

    return JSON.stringify(evidenceList, null, 2)
  }

  const shortTermStore = useShortTermMemoryStore()
  await shortTermStore.load()
  const shortTermBlocks = shortTermStore.searchBlocks({
    query: params.query,
    limit,
  })

  if (shortTermBlocks.length === 0)
    return JSON.stringify([])

  const fallbackList: TextJournalEvidenceItem[] = shortTermBlocks.map(block => ({
    id: block.id,
    layer: 'short-term',
    date: block.date || (block.createdAt ? new Date(block.createdAt).toISOString().split('T')[0] : ''),
    subject: `Recap: ${block.date}`,
    fact: block.summary,
    observed_text: block.summary,
  }))

  return JSON.stringify(fallbackList, null, 2)
}

export async function executeTextJournalAction(params: {
  action: 'create' | 'search'
  title?: string | null
  content?: string | null
  entry?: string | null
  text?: string | null
  query?: string | null
  limit?: number | null
}) {
  const normalizedParams = {
    action: params.action,
    title: params.title ?? undefined,
    content: params.content ?? undefined,
    entry: params.entry ?? undefined,
    text: params.text ?? undefined,
    query: params.query ?? undefined,
    limit: params.limit ?? undefined,
  }

  if (normalizedParams.action === 'create')
    return await executeCreateTextJournalEntry(normalizedParams)

  if (normalizedParams.action === 'search')
    return await executeSearchTextJournalEntries(normalizedParams)

  return 'No text journal action performed.'
}

export function createTextJournalTool(): Promise<Tool> {
  return tool({
    name: 'text_journal',
    description: 'Create or search memories for the currently active character across dialogue history, daily recaps, knowledge graph facts, and long-term journal entries.',
    execute: params => executeTextJournalAction(params as {
      action: 'create' | 'search'
      title?: string
      content?: string
      entry?: string
      text?: string
      query?: string
      limit?: number
    }),
    parameters: textJournalParams,
  })
}
