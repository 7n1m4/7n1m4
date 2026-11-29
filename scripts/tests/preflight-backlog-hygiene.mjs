#!/usr/bin/env node

/**
 * Deterministic pre-cartography backlog hygiene filter.
 *
 * Drops ready candidates that the cartographer would reject anyway: anything
 * mentioning `airi-3cp` (DO NOT START) and anything citing a commit already
 * recorded in a closed bead's landed/committed `close_reason`. This is a
 * read-only input filter — it never writes to Beads and never replaces the
 * cartographer.
 *
 * Usage:
 *   node scripts/tests/preflight-backlog-hygiene.mjs [--fixture <path>] [--json]
 *   node scripts/tests/preflight-backlog-hygiene.mjs --candidates <path> --closed <path> --json
 *
 * A `--fixture` file is `{ "candidates": [...], "closed": [...] }`; the
 * separate flags expect top-level arrays. Without any flag the candidate list
 * comes from `bd --sandbox ready --limit 0 --json` and closed beads from
 * `bd --sandbox list --status closed --json`.
 */

import fs from 'node:fs'
import path from 'node:path'
import process from 'node:process'

import { spawnSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const REPO_ROOT = path.resolve(__dirname, '..', '..')

// Standalone hex tokens only: a 41-char run or a word such as `deadbeefg`
// must not be truncated into a match. The `i` flag makes lookup case-insensitive;
// SHAs are normalised to lowercase before registry membership is tested.
const HEX_TOKEN_RE = /(?<![0-9a-z])[0-9a-f]{7,40}(?![0-9a-z])/gi
// Close reasons record landed work in several house styles: `Landed at <sha>`,
// `landed in <sha>`, `commits (...)`, `Round N complete: ... committed (...)`.
const LANDED_HINT_RE = /\b(?:land(?:ed|ing)|commits?|committed|completed?|executed|merged|shipped)\b/i

/** Collect every lowercase hex token from a close reason that records landed work. */
export function collectLandedShas(closed) {
  const shas = new Set()
  if (!Array.isArray(closed))
    return shas
  for (const bead of closed) {
    const reason = bead?.close_reason
    if (typeof reason !== 'string' || !LANDED_HINT_RE.test(reason))
      continue
    for (const token of reason.match(HEX_TOKEN_RE) ?? [])
      shas.add(token.toLowerCase())
  }
  return shas
}

/** Classify one ready candidate; `airi-3cp` takes precedence over a landed SHA. */
export function classifyCandidate(candidate, landedShas) {
  const id = candidate?.id == null ? '<unknown>' : String(candidate.id)
  const title = candidate?.title == null ? '' : String(candidate.title)
  const text = JSON.stringify(candidate ?? null) ?? ''
  if (text.toLowerCase().includes('airi-3cp'))
    return { id, title, status: 'drop', reason: 'airi-3cp', sha: null }

  const hexTokens = text.match(HEX_TOKEN_RE) ?? []
  for (const token of hexTokens) {
    const sha = token.toLowerCase()
    if (landedShas.has(sha))
      return { id, title, status: 'drop', reason: 'landed-sha', sha }
  }

  return { id, title, status: 'keep', reason: null, sha: null }
}

/** Split candidates into stable, id-sorted keep/drop lists. */
export function filterBacklog(candidates, landedShas) {
  if (!Array.isArray(candidates))
    throw new TypeError('filterBacklog expects an array of candidates')
  const kept = []
  const dropped = []
  for (const candidate of candidates) {
    const result = classifyCandidate(candidate, landedShas)
    if (result.status === 'drop')
      dropped.push(result)
    else
      kept.push(result)
  }
  const byId = (a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : a.title < b.title ? -1 : a.title > b.title ? 1 : 0
  kept.sort(byId)
  dropped.sort(byId)
  return { kept, dropped }
}

/** Pure report builder: no spawn, no filesystem access, no console output. */
export function buildReport(candidates, closed) {
  if (!Array.isArray(candidates) || !Array.isArray(closed)) {
    return {
      exitCode: 1,
      kept: [],
      dropped: [],
      landedShas: [],
      lines: ['❌ Preflight backlog hygiene expects `candidates` and `closed` arrays.'],
    }
  }
  const landedShas = collectLandedShas(closed)
  const { kept, dropped } = filterBacklog(candidates, landedShas)
  const lines = [
    `📊 Preflight backlog hygiene: ${candidates.length} candidate(s), ${kept.length} kept, ${dropped.length} dropped (${landedShas.size} landed SHA(s)).`,
    ...dropped.map(entry => `⛔ ${entry.id}: ${entry.reason}${entry.sha ? ` @ ${entry.sha}` : ''}`),
  ]
  return { exitCode: 0, kept, dropped, landedShas: [...landedShas].sort(), lines }
}

function parseArgs(args) {
  const options = { fixture: null, candidates: null, closed: null, json: args.includes('--json') }
  for (let i = 0; i < args.length; i++) {
    const flag = args[i]
    if (['--fixture', '--candidates', '--closed'].includes(flag) && args[i + 1])
      options[flag.slice(2)] = args[++i]
  }
  return options
}

function readJson(file) {
  return JSON.parse(fs.readFileSync(path.resolve(process.cwd(), file), 'utf8'))
}

function readBd(bdArgs) {
  // `bd list --status closed --json` is >1 MB at HEAD; Node's default 1 MB buffer overflows.
  const result = spawnSync('bd', bdArgs, { cwd: REPO_ROOT, encoding: 'utf-8', maxBuffer: 64 * 1024 * 1024 })
  if (result.error)
    throw new Error(`bd invocation failed: ${result.error.message}`)
  if (result.status !== 0)
    throw new Error(`bd exited with status ${result.status}: ${(result.stderr || '').trim()}`)
  return JSON.parse(result.stdout)
}

function emit(report, json) {
  if (json) {
    process.stdout.write(`${JSON.stringify(report)}\n`)
  }
  else {
    for (const line of report.lines)
      console.info(line)
  }
  process.exitCode = report.exitCode
}

function main() {
  const options = parseArgs(process.argv.slice(2))
  let candidates
  let closed
  try {
    if (options.fixture) {
      const fixture = readJson(options.fixture)
      if (!fixture || typeof fixture !== 'object' || Array.isArray(fixture))
        throw new Error('fixture must be an object with candidates and closed arrays')
      candidates = fixture.candidates
      closed = fixture.closed
    }
    else {
      candidates = options.candidates ? readJson(options.candidates) : readBd(['--sandbox', 'ready', '--limit', '0', '--json'])
      closed = options.closed ? readJson(options.closed) : readBd(['--sandbox', 'list', '--status', 'closed', '--json'])
    }
  }
  catch (error) {
    emit({
      exitCode: 1,
      kept: [],
      dropped: [],
      landedShas: [],
      lines: [`❌ ${error.message}`],
    }, options.json)
    return
  }
  emit(buildReport(candidates, closed), options.json)
}

// The test suite imports the pure exports; only act as a CLI when invoked directly.
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url))
  main()
