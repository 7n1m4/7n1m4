import process from 'node:process'

import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const STATUSES = new Set(['READY', 'NEEDS_WORKERS', 'BLOCKED'])
const FENCE = /^\s*(```|~~~)/

function isObject(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function isHandoffObject(value) {
  return isObject(value) && Object.hasOwn(value, 'status') && Object.hasOwn(value, 'owned_files')
}

// End offset of the JSON object starting at `start`, respecting string escapes.
function objectEnd(text, start) {
  let depth = 0
  let inString = false
  let escaped = false
  for (let i = start; i < text.length; i++) {
    const char = text[i]
    if (inString) {
      if (escaped) {
        escaped = false
      }
      else if (char === '\\') {
        escaped = true
      }
      else if (char === '"') {
        inString = false
      }
      continue
    }
    if (char === '"') {
      inString = true
    }
    else if (char === '{') {
      depth++
    }
    else if (char === '}' && --depth === 0) {
      return i + 1
    }
  }
  return -1
}

function objectsOnLine(text, from, to) {
  const found = []
  for (let pos = from; pos < to;) {
    const start = text.indexOf('{', pos)
    if (start === -1 || start >= to)
      break
    const end = objectEnd(text, start)
    if (end === -1 || end > to)
      break
    let value
    try {
      value = JSON.parse(text.slice(start, end))
    }
    catch {
      // Not a JSON object literal on this line.
    }
    if (isObject(value))
      found.push({ start, value })
    pos = end
  }
  return found
}

// Blank lines do not end the scan: a handoff-like object on any earlier line is
// still a duplicate. Inline prose examples such as `Example: {"foo":1}` are
// filtered by handoff keys; only the last non-empty line may carry prose before
// its object.
function trailingObjects(text) {
  const lines = []
  let offset = 0
  for (const line of text.split('\n')) {
    lines.push({ from: offset, to: offset + line.length, line })
    offset += line.length + 1
  }

  const found = []
  let isLast = true
  for (let i = lines.length - 1; i >= 0; i--) {
    const { from, to, line } = lines[i]
    if (line.trim() === '')
      continue
    const objects = objectsOnLine(text, from, to).filter(object => isHandoffObject(object.value))
    const indent = line.length - line.trimStart().length
    const standalone = objects.filter(object => object.start === from + indent)
    if (objects.length > 1)
      found.push(...objects)
    else if (standalone.length === 1 || (isLast && objects.length === 1))
      found.push(objects[0])
    isLast = false
  }
  return found
}

function trailingJson(transcript) {
  let text = transcript.replace(/\s+$/, '')
  let closedFence = false
  const lastLine = text.slice(text.lastIndexOf('\n') + 1)
  if (FENCE.test(lastLine)) {
    text = text.slice(0, text.lastIndexOf('\n')).replace(/\s+$/, '')
    closedFence = true
  }

  const found = trailingObjects(text)
  if (found.length === 0)
    throw new Error('no trailing JSON object at EOF; transcript must end with one handoff object')
  if (found.length > 1)
    throw new Error('multiple trailing JSON objects at EOF; expected exactly one')

  const { start, value } = found[0]
  const fencesBefore = text.slice(0, start).split('\n').filter(line => FENCE.test(line)).length
  if (closedFence || fencesBefore % 2 === 1)
    throw new Error('trailing JSON object is fenced; handoff JSON must be outside code fences')
  return value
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

  const handoff = trailingJson(readFileSync(transcriptPath, 'utf8'))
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
