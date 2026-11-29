import process from 'node:process'

import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

import { extractTrailingJson } from './lib/trailing-json.mjs'

const STATUSES = new Set(['READY', 'NEEDS_WORKERS', 'BLOCKED'])

function isObject(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function isHandoffObject(value) {
  return isObject(value) && Object.hasOwn(value, 'status') && Object.hasOwn(value, 'owned_files') && Object.hasOwn(value, 'dispatch') && Object.hasOwn(value, 'gate_check')
}

function parseMatrix(text) {
  const lines = text.split(/\r?\n/)
  const header = lines.find(line => /^\|/.test(line) && /Exact owned paths/i.test(line))
  if (!header)
    throw new Error('matrix header missing \'Exact owned paths\' column')
  const ownedColumn = header.split('|').findIndex(cell => /Exact owned paths/i.test(cell))

  const rows = []
  for (const line of lines) {
    if (!/^\|\s*L\d+\s*\|/.test(line))
      continue
    const columns = line.split('|')
    const paths = new Set()
    for (const match of (columns[ownedColumn] ?? '').matchAll(/`([^`]+)`/g))
      paths.add(match[1])
    if (paths.size)
      rows.push({ lane: columns[1].trim(), paths })
  }
  if (rows.length === 0)
    throw new Error('matrix has no lane rows with owned paths')
  return rows
}

function validateHandoff(handoff, rows) {
  if (!STATUSES.has(handoff.status))
    throw new Error(`invalid status ${JSON.stringify(handoff.status)}; expected READY, NEEDS_WORKERS or BLOCKED`)

  const owned = handoff.owned_files
  if (!Array.isArray(owned) || owned.length === 0 || !owned.every(path => typeof path === 'string' && path.length > 0))
    throw new Error('owned_files must be a non-empty array of strings')

  for (const key of ['dispatch', 'gate_check']) {
    if (typeof handoff[key] !== 'string' || handoff[key].trim() === '')
      throw new Error(`${key} must be a non-empty string`)
  }

  const known = new Set(rows.flatMap(row => [...row.paths]))
  const outside = owned.filter(path => !known.has(path))
  if (outside.length > 0)
    throw new Error(`owned path(s) not present in matrix: ${outside.join(', ')}`)

  const matching = rows.filter(row => owned.every(path => row.paths.has(path)))
  if (matching.length === 0)
    throw new Error('owned_files span multiple matrix lanes; no single lane owns all paths')
  if (matching.length > 1)
    throw new Error(`ambiguous lane for owned_files: ${matching.map(row => row.lane).join(', ')}`)
  return matching[0].lane
}

function main() {
  const [transcriptPath, matrixPath] = process.argv.slice(2)
  if (!transcriptPath || !matrixPath)
    throw new Error('usage: node validate-lane-handoff.mjs <lead-transcript> <matrix.md>')

  const handoff = extractTrailingJson(readFileSync(transcriptPath, 'utf8'), {
    isCandidate: isHandoffObject,
    subject: 'handoff object',
  })
  const lane = validateHandoff(handoff, parseMatrix(readFileSync(matrixPath, 'utf8')))
  console.info(`handoff OK: lane ${lane} status=${handoff.status} owned_files=${handoff.owned_files.length}`)
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    main()
  }
  catch (error) {
    console.error(error.message)
    process.exitCode = 1
  }
}
