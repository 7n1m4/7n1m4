import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import process from 'node:process'

import { spawnSync } from 'node:child_process'
// eslint-disable-next-line test/no-import-node-test -- this guard suite runs under `node --test`
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  buildReport,
  classifyCandidate,
  collectLandedShas,
  filterBacklog,
} from './preflight-backlog-hygiene.mjs'

const __dirname = path.dirname(fileURLToPath(import.meta.url))
const repoRoot = path.join(__dirname, '..', '..')
const implementationPath = path.join(__dirname, 'preflight-backlog-hygiene.mjs')

const FIXTURE = {
  candidates: [
    { id: 'airi-zz-3cp', title: 'Blocked slice', description: 'Do not start airi-3cp work' },
    { id: 'airi-mm-landed', title: 'Already shipped', description: 'Follow-up to de0a4117' },
    { id: 'airi-aa-keep', title: 'Fresh slice', description: 'No prior commit referenced' },
  ],
  closed: [
    { id: 'airi-closed-landed', status: 'closed', close_reason: 'Landed at de0a4117' },
    { id: 'airi-closed-other', status: 'closed', close_reason: 'Duplicate of another slice' },
  ],
}

function classify(candidate, closed = FIXTURE.closed) {
  return classifyCandidate(candidate, collectLandedShas(closed))
}

test('exports: pure filter helpers are exported as functions', () => {
  for (const name of ['collectLandedShas', 'classifyCandidate', 'filterBacklog', 'buildReport']) {
    assert.equal(typeof { collectLandedShas, classifyCandidate, filterBacklog, buildReport }[name], 'function', `${name} must be exported`)
  }
})

test('airi-3cp: candidate mentioning the blocked scope is dropped', () => {
  const result = classify(FIXTURE.candidates[0])
  assert.equal(result.status, 'drop')
  assert.equal(result.reason, 'airi-3cp')
})

test('non-vacuous keep: a clean candidate survives the filter', () => {
  const result = classify(FIXTURE.candidates[2])
  assert.equal(result.status, 'keep')
  assert.equal(result.reason, null)
  const report = buildReport(FIXTURE.candidates, FIXTURE.closed)
  assert.ok(report.kept.some(entry => entry.id === 'airi-aa-keep'))
  assert.equal(report.kept.some(entry => entry.id === 'airi-mm-landed'), false)
})

test('seeded closed-bead landed SHA: de0a4117 is collected and dropped', () => {
  const shas = collectLandedShas(FIXTURE.closed)
  assert.equal(shas.has('de0a4117'), true, 'closed close_reason must seed the landed registry')
  const result = classify(FIXTURE.candidates[1])
  assert.equal(result.status, 'drop', 'a candidate citing a landed SHA must not reach the cartographer')
  assert.equal(result.reason, 'landed-sha')
  assert.equal(result.sha, 'de0a4117')
  const report = buildReport(FIXTURE.candidates, FIXTURE.closed)
  assert.ok(report.dropped.some(entry => entry.id === 'airi-mm-landed' && entry.reason === 'landed-sha'))
})

test('absent-hex: a hex-shaped token not in the landed registry is kept', () => {
  const candidate = { id: 'airi-fresh-sha', title: 'Fresh', description: 'Notes mention cafebabe' }
  assert.equal(collectLandedShas(FIXTURE.closed).has('cafebabe'), false)
  const result = classify(candidate)
  assert.equal(result.status, 'keep')
  assert.equal(result.reason, null)
})

test('no-SHA ignore: close reasons without "Landed at" seed nothing', () => {
  const closed = [{ id: 'airi-closed-other', close_reason: 'Duplicate; see airi-wxys' }]
  assert.equal(collectLandedShas(closed).size, 0)
  const result = classify({ id: 'airi-hex', description: 'references de0a4117' }, closed)
  assert.equal(result.status, 'keep')
})

test('7/8/40-hex case-insensitive: all supported SHA widths are matched', () => {
  const shas = ['abc1234', 'de0a4117', '0123456789abcdef0123456789abcdef01234567']
  const closed = shas.map((sha, i) => ({ id: `airi-closed-${i}`, close_reason: `Landed at ${sha}` }))
  const registry = collectLandedShas(closed)
  assert.deepEqual([...registry].sort(), shas.slice().sort())

  const upper = ['ABC1234', 'DE0A4117', '0123456789ABCDEF0123456789ABCDEF01234567']
  for (let i = 0; i < upper.length; i++) {
    const result = classifyCandidate({ id: `airi-candidate-${i}`, description: `commit ${upper[i]}` }, registry)
    assert.equal(result.status, 'drop', `${upper[i]} must be recognised case-insensitively`)
    assert.equal(result.reason, 'landed-sha')
    assert.equal(result.sha, shas[i])
  }
  const tooLong = 'a'.repeat(41)
  assert.equal(collectLandedShas([{ close_reason: `Landed at ${tooLong}` }]).size, 0, '41 hex chars are not a SHA token')
})

test('precedence: airi-3cp wins over a landed SHA in the same candidate', () => {
  const candidate = { id: 'airi-both', description: 'airi-3cp follow-up to de0a4117' }
  const result = classify(candidate)
  assert.equal(result.status, 'drop')
  assert.equal(result.reason, 'airi-3cp')
})

test('deterministic reorder: kept and dropped are sorted and stable', () => {
  const landedShas = collectLandedShas(FIXTURE.closed)
  const shuffled = [FIXTURE.candidates[1], FIXTURE.candidates[2], FIXTURE.candidates[0]]
  const first = filterBacklog(shuffled, landedShas)
  const second = filterBacklog(shuffled.slice().reverse(), landedShas)
  assert.deepEqual(first, second)
  assert.deepEqual(first.kept.map(entry => entry.id), ['airi-aa-keep'])
  assert.deepEqual(first.dropped.map(entry => entry.id), ['airi-mm-landed', 'airi-zz-3cp'])
})

test('non-array rejection: non-array inputs are rejected, not silently filtered', () => {
  assert.throws(() => filterBacklog(null, new Set()), TypeError)
  assert.equal(buildReport(null, FIXTURE.closed).exitCode, 1)
  assert.equal(buildReport(FIXTURE.candidates, null).exitCode, 1)
  assert.deepEqual([...collectLandedShas(null)], [])
})

test('CLI --fixture JSON: hermetic fixture produces a stable machine report', (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'preflight-backlog-'))
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }))
  const fixturePath = path.join(dir, 'fixture.json')
  fs.writeFileSync(fixturePath, `${JSON.stringify(FIXTURE)}\n`)
  const result = spawnSync(process.execPath, [implementationPath, '--fixture', fixturePath, '--json'], {
    cwd: repoRoot,
    encoding: 'utf-8',
  })
  assert.equal(result.status, 0, `CLI failed:\n${result.stdout ?? ''}${result.stderr ?? ''}`)
  const report = JSON.parse(result.stdout)
  assert.deepEqual(report.kept.map(entry => entry.id), ['airi-aa-keep'])
  assert.deepEqual(report.dropped.map(entry => [entry.id, entry.reason]), [
    ['airi-mm-landed', 'landed-sha'],
    ['airi-zz-3cp', 'airi-3cp'],
  ])
  assert.deepEqual(report.landedShas, ['de0a4117'])
})

test('M1: landed/landing close reasons seed all their hex tokens', () => {
  const closed = [
    { id: 'airi-c1', close_reason: 'Landed 63bb60a2: one shared helper replaces two parsers' },
    { id: 'airi-c2', close_reason: 'Wave v59 four lanes landed in 9b2f9dde, 57df5b8d, 2987e752' },
    { id: 'airi-c3', close_reason: 'LANDED IN DE0A4117 at HEAD' },
    { id: 'airi-c4', close_reason: 'Closing as duplicate of cafebabe' },
  ]
  const registry = collectLandedShas(closed)
  for (const sha of ['63bb60a2', '9b2f9dde', '57df5b8d', '2987e752', 'de0a4117']) {
    assert.equal(registry.has(sha), true, `${sha} from a landed close reason must seed the registry`)
  }
  assert.equal(registry.has('cafebabe'), false, 'a non-landed close reason must not seed SHAs')
  const result = classifyCandidate({ id: 'airi-candidate', description: 'follows 9b2f9dde' }, registry)
  assert.equal(result.status, 'drop')
  assert.equal(result.reason, 'landed-sha')
  assert.equal(result.sha, '9b2f9dde')
})

test('M1 guard: a non-landed close reason with hex seeds nothing', () => {
  const registry = collectLandedShas([{ close_reason: 'Duplicate of de0a4117; superseded by other work' }])
  assert.equal(registry.size, 0)
})

test('M2: all hex tokens are scanned, not just the first', () => {
  const registry = collectLandedShas(FIXTURE.closed)
  const late = classifyCandidate({ id: 'airi-late', description: 'based on abc1234 then de0a4117' }, registry)
  assert.equal(late.status, 'drop', 'a non-landed token must not mask a later landed SHA')
  assert.equal(late.reason, 'landed-sha')
  assert.equal(late.sha, 'de0a4117')
  const early = classifyCandidate({ id: 'airi-early', description: 'based on de0a4117 then abc1234' }, registry)
  assert.equal(early.status, 'drop')
  assert.equal(early.sha, 'de0a4117')
})

test('Should: uppercase airi-3cp keyword is still dropped', () => {
  const result = classifyCandidate({ id: 'airi-upper-3cp', description: 'AIRI-3CP scope stays blocked' }, new Set())
  assert.equal(result.status, 'drop')
  assert.equal(result.reason, 'airi-3cp')
})

test('Should: a 41-hex candidate token is not truncated into a landed SHA', () => {
  const token = `de0a4117${'a'.repeat(33)}`
  assert.equal(token.length, 41)
  const result = classifyCandidate({ id: 'airi-long-hex', description: `commit ${token}` }, collectLandedShas(FIXTURE.closed))
  assert.equal(result.status, 'keep')
  assert.equal(result.reason, null)
})

test('Should: landed SHA in third position among multiple hex tokens is found', () => {
  const result = classifyCandidate(
    { id: 'airi-third', description: 'abc1234 deadbeef de0a4117' },
    collectLandedShas(FIXTURE.closed),
  )
  assert.equal(result.status, 'drop')
  assert.equal(result.reason, 'landed-sha')
  assert.equal(result.sha, 'de0a4117')
})

test('M1 extension: commit/complete close reasons seed their SHAs too', () => {
  const closed = [
    { id: 'airi-c5', close_reason: 'Wave v47 executed end to end: 4 explicit-path commits (35f11790, fd0cb907, 271dd5ad, 1a5d6928)' },
    { id: 'airi-c6', close_reason: 'Round 14 complete: 3 lint follow-ups committed (3e6b433a, 15d0bdc3, 43021e1f, 31295343)' },
  ]
  const registry = collectLandedShas(closed)
  for (const sha of ['1a5d6928', '43021e1f', '31295343']) {
    assert.equal(registry.has(sha), true, `${sha} must be collected from a completion close reason`)
  }
  const result = classifyCandidate({ id: 'airi-followup', description: 'debounce slice landed in 1a5d6928' }, registry)
  assert.equal(result.status, 'drop')
  assert.equal(result.reason, 'landed-sha')
  assert.equal(result.sha, '1a5d6928')
})
