import assert from 'node:assert/strict'

import { spawnSync } from 'node:child_process'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
// eslint-disable-next-line test/no-import-node-test -- this guard suite runs under `node --test`
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

const CLI = join(dirname(fileURLToPath(import.meta.url)), 'validate-lane-handoff.mjs')

const MATRIX = [
  '# Wave v56 ownership matrix',
  '',
  '| Lane | Bead | Exact owned paths | Tier / reviewers | Call-site proof |',
  '| --- | --- | --- | --- | --- |',
  '| L3 | airi-9610 | `scripts/tests/validate-lane-handoff.mjs` (new), `scripts/tests/validate-lane-handoff.test.mjs` (new) | tier2 / 2 | proof |',
  '| L4 | airi-teqh | `scripts/tests/validate-receipt.mjs` (new) | tier2 / 2 | proof |',
  '',
].join('\n')

const REORDERED_MATRIX = [
  '# Wave v56 ownership matrix (reordered columns)',
  '',
  '| Lane | Exact owned paths | Bead | Tier / reviewers | Call-site proof |',
  '| --- | --- | --- | --- | --- |',
  '| L10 | `scripts/tests/validate-lane-handoff.mjs` (new), `scripts/tests/validate-lane-handoff.test.mjs` (new) | airi-9610 | tier2 / 2 | proof |',
  '',
].join('\n')

const VALID = {
  status: 'READY',
  owned_files: [
    'scripts/tests/validate-lane-handoff.mjs',
    'scripts/tests/validate-lane-handoff.test.mjs',
  ],
  dispatch: 'airi-9610: implement the validator',
  gate_check: 'node --test scripts/tests/validate-lane-handoff.test.mjs',
}

function run(t, transcript, matrix = MATRIX) {
  const dir = mkdtempSync(join(tmpdir(), 'lane-handoff-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))

  const leadPath = join(dir, 'lead.txt')
  const matrixPath = join(dir, 'matrix.md')
  writeFileSync(leadPath, transcript)
  writeFileSync(matrixPath, matrix)

  const result = spawnSync(process.execPath, [CLI, leadPath, matrixPath], { encoding: 'utf8' })
  assert.equal(result.error, undefined)
  return result
}

test('missing trailing JSON fails with a discriminating message', (t) => {
  const result = run(t, 'Lead transcript with no handoff JSON.\n')
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /no trailing JSON object at EOF/)
})

test('fenced trailing JSON fails instead of being accepted', (t) => {
  const result = run(t, `\`\`\`json\n${JSON.stringify(VALID)}\n\`\`\`\n`)
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /fenced/)
})

test('duplicated trailing JSON objects fail instead of picking the last one', (t) => {
  const result = run(t, `${JSON.stringify(VALID)}\n${JSON.stringify(VALID)}\n`)
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /multiple trailing JSON objects/)
})

test('comma-separated duplicate handoffs fail with a discriminating message', (t) => {
  const result = run(t, `${JSON.stringify(VALID)},${JSON.stringify(VALID)}\n`)
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /multiple trailing JSON objects/)
})

test('prose-separated duplicate handoffs fail with a discriminating message', (t) => {
  const result = run(t, `${JSON.stringify(VALID)} (superseded)\n${JSON.stringify(VALID)}\n`)
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /multiple trailing JSON objects/)
})

test('blank-line-separated handoffs fail instead of last-wins', (t) => {
  const first = { ...VALID, dispatch: 'first dispatch' }
  const second = { ...VALID, dispatch: 'second dispatch' }
  const result = run(t, `${JSON.stringify(first)}\n\n${JSON.stringify(second)}\n`)
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /multiple trailing JSON objects/)
})

test('whitespace-only-line-separated handoffs fail instead of last-wins', (t) => {
  const first = { ...VALID, dispatch: 'first dispatch' }
  const second = { ...VALID, dispatch: 'second dispatch' }
  const result = run(t, `${JSON.stringify(first)}\n   \n${JSON.stringify(second)}\n`)
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /multiple trailing JSON objects/)
})

test('pretty-printed multi-line earlier handoff is caught as a duplicate', (t) => {
  const pretty = JSON.stringify(VALID, null, 2)
  const result = run(t, `${pretty}\n${JSON.stringify(VALID)}\n`)
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /multiple trailing JSON objects/)
})

test('illustrative object with all four handoff keys is caught as a duplicate', (t) => {
  const illustration = {
    status: 'BLOCKED',
    owned_files: ['scripts/tests/validate-lane-handoff.mjs'],
    dispatch: 'example dispatch (illustration only)',
    gate_check: 'example gate check (illustration only)',
  }
  const result = run(t, `Illustration: ${JSON.stringify(illustration)}\n${JSON.stringify(VALID)}\n`)
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /multiple trailing JSON objects/)
})

test('bad status fails with an allowed-status message', (t) => {
  const result = run(t, `${JSON.stringify({ ...VALID, status: 'UNKNOWN' })}\n`)
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /invalid status/)
})

test('empty owned_files fails with the shape requirement', (t) => {
  const result = run(t, `${JSON.stringify({ ...VALID, owned_files: [] })}\n`)
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /owned_files must be a non-empty array of strings/)
})

test('out-of-matrix owned path fails with the offending path', (t) => {
  const path = 'scripts/tests/not-in-matrix.mjs'
  const result = run(t, `${JSON.stringify({ ...VALID, owned_files: [path] })}\n`)
  assert.notEqual(result.status, 0)
  assert.match(result.stderr, /not present in matrix/)
  assert.match(result.stderr, /not-in-matrix\.mjs/)
})

test('valid handoff reports the inferred lane and exits zero', (t) => {
  const result = run(t, `Lead body.\n\n${JSON.stringify(VALID)}\n`)
  assert.equal(result.status, 0)
  assert.match(result.stdout, /handoff OK: lane L3/)
  assert.equal(result.stderr, '')
})

test('inline prose JSON example before the handoff is accepted', (t) => {
  const result = run(t, `Example: {"foo":1}\n${JSON.stringify(VALID)}\n`)
  assert.equal(result.status, 0)
  assert.match(result.stdout, /handoff OK: lane L3/)
  assert.equal(result.stderr, '')
})

test('partial two-key illustration before the handoff is accepted', (t) => {
  const illustration = { status: 'READY', owned_files: [] }
  const result = run(t, `Example: ${JSON.stringify(illustration)}\n${JSON.stringify(VALID)}\n`)
  assert.equal(result.status, 0)
  assert.match(result.stdout, /handoff OK: lane L3/)
  assert.equal(result.stderr, '')
})

test('last-line handoff object preceded by prose is accepted', (t) => {
  const result = run(t, `Handoff: ${JSON.stringify(VALID)}\n`)
  assert.equal(result.status, 0)
  assert.match(result.stdout, /handoff OK: lane L3/)
  assert.equal(result.stderr, '')
})

test('L10 row with reordered columns resolves owned paths by header name', (t) => {
  const result = run(t, `${JSON.stringify(VALID)}\n`, REORDERED_MATRIX)
  assert.equal(result.status, 0)
  assert.match(result.stdout, /handoff OK: lane L10/)
  assert.equal(result.stderr, '')
})
