import assert from 'node:assert/strict'

import { spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
// eslint-disable-next-line test/no-import-node-test -- this guard suite runs under `node --test`
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

import { validateReceipt } from './validate-receipt.mjs'

const CLI = join(dirname(fileURLToPath(import.meta.url)), 'validate-receipt.mjs')

const DIFF_BYTES = [
  'scripts/tests/validate-receipt.mjs',
  'export function validateReceipt(obj) { return { ok: true, errors: [] } }',
  'scripts/tests/validate-receipt.test.mjs',
  'import { test } from \'node:test\'',
  '',
].join('\n')
const DIFF_HASH = 'e3b64aac3738298b84a7807e2418393d39d1d620a1bd127fcf339d54dd9c9761'
const RED_HASH = 'b1f51a511f1da0cd348b8f8598db32e61cb963e5fc69e2b41485bf99590ed75a'
const RESOLUTION_SHA = 'f7fbd5853d11940e045abc7c4d7b8e3253947bcde21b8cd8555d71c6f02fd912'

function receipt() {
  return {
    schema: 'wave-receipt/v1',
    lane: 'airi-teqh',
    round: 1,
    level: 'L4',
    base_sha: 'a'.repeat(40),
    head_sha: 'b'.repeat(40),
    diff_hash: DIFF_HASH,
    diff_recipe: {
      method: 'sha256 of the exact canonical bytes string',
      paths: ['scripts/tests/validate-receipt.mjs', 'scripts/tests/validate-receipt.test.mjs'],
      bytes: DIFF_BYTES,
    },
    gates: {
      'node --test scripts/tests/validate-receipt.test.mjs': 0,
      'eslint --no-warn-ignored scripts/tests/validate-receipt.mjs scripts/tests/validate-receipt.test.mjs': 0,
    },
    artifacts: {
      red: '.wave0/lane-airi-teqh/red.log',
      green: '.wave0/lane-airi-teqh/green.log',
    },
    escalation_audit: {
      outcome: 'CLEAN_RUN',
      red_hash: null,
      retry_count: 0,
      thread_ref: 'wave56/lane-L4',
      resolution_sha: null,
    },
  }
}

function errorsOf(value) {
  return validateReceipt(value).errors.join('\n')
}

function runCli(t, text) {
  const dir = mkdtempSync(join(tmpdir(), 'validate-receipt-'))
  t.after(() => rmSync(dir, { recursive: true, force: true }))

  const receiptPath = join(dir, 'receipt.txt')
  writeFileSync(receiptPath, text)

  const result = spawnSync(process.execPath, [CLI, receiptPath], { encoding: 'utf8' })
  assert.equal(result.error, undefined)
  return result
}

test('the in-test fixture hashes its own canonical bytes honestly', () => {
  const value = receipt()
  assert.equal(createHash('sha256').update(value.diff_recipe.bytes).digest('hex'), DIFF_HASH)
})

test('a normalized wave-receipt/v1 receipt validates with no errors', () => {
  assert.deepEqual(validateReceipt(receipt()), { ok: true, errors: [] })
})

test('schema is optional: a spec-less normalized receipt validates', () => {
  const value = receipt()
  delete value.schema

  assert.deepEqual(validateReceipt(value), { ok: true, errors: [] })
})

test('RED: a wrong schema is rejected when present', () => {
  const value = receipt()
  value.schema = 'wave-receipt/v0'

  const result = validateReceipt(value)
  assert.equal(result.ok, false)
  assert.match(errorsOf(value), /schema must be "wave-receipt\/v1"/)
})

test('RED: lane must be a bead id, not a level token', () => {
  const value = receipt()
  value.lane = 'L4'

  const result = validateReceipt(value)
  assert.equal(result.ok, false)
  assert.match(errorsOf(value), /lane must be a bead id/)
})

test('RED: deleting a required field fails with a named diagnostic', () => {
  const value = receipt()
  delete value.diff_recipe

  const result = validateReceipt(value)
  assert.equal(result.ok, false)
  assert.match(errorsOf(value), /diff_recipe must be an object/)
})

test('RED: escalation_audit as the string CLEAN_RUN is rejected, not coerced', () => {
  const value = receipt()
  value.escalation_audit = 'CLEAN_RUN'

  const result = validateReceipt(value)
  assert.equal(result.ok, false)
  assert.match(errorsOf(value), /escalation_audit must be a typed object/)
})

test('RED: diff_hash must equal sha256(diff_recipe.bytes)', () => {
  const value = receipt()
  value.diff_hash = createHash('sha256').update('a different byte stream').digest('hex')

  const result = validateReceipt(value)
  assert.equal(result.ok, false)
  assert.match(errorsOf(value), /diff_hash must equal sha256\(diff_recipe\.bytes\)/)
})

test('RED: an absent escalation_audit fails', () => {
  const value = receipt()
  delete value.escalation_audit

  const result = validateReceipt(value)
  assert.equal(result.ok, false)
  assert.match(errorsOf(value), /escalation_audit must be a typed object/)
})

test('RED: RESOLVED_VIA_SENIOR_DEV with a null resolution_sha fails', () => {
  const value = receipt()
  value.escalation_audit = {
    outcome: 'RESOLVED_VIA_SENIOR_DEV',
    red_hash: RED_HASH,
    retry_count: 1,
    thread_ref: 'wave56/lane-L4',
    resolution_sha: null,
  }

  const result = validateReceipt(value)
  assert.equal(result.ok, false)
  assert.match(errorsOf(value), /RESOLVED_VIA_SENIOR_DEV requires a 64-hex escalation_audit\.resolution_sha/)
})

test('RED: CLEAN_RUN with a non-null resolution_sha fails', () => {
  const value = receipt()
  value.escalation_audit.resolution_sha = RESOLUTION_SHA

  const result = validateReceipt(value)
  assert.equal(result.ok, false)
  assert.match(errorsOf(value), /CLEAN_RUN requires escalation_audit\.resolution_sha === null/)
})

test('RED: escalation_audit field types are enforced', () => {
  const value = receipt()
  value.escalation_audit.retry_count = -1
  value.escalation_audit.resolution_sha = 'not-a-sha'

  const errors = errorsOf(value)
  assert.match(errors, /escalation_audit\.retry_count must be an integer >= 0/)
  assert.match(errors, /escalation_audit\.resolution_sha must be null or 64-hex/)
})

test('RED: gates as an array fails instead of being read as a gate map', () => {
  const value = receipt()
  value.gates = []

  const result = validateReceipt(value)
  assert.equal(result.ok, false)
  assert.match(errorsOf(value), /gates must be a plain object/)
})

test('RED: non-object receipts are rejected with a specific diagnostic', () => {
  for (const value of [[], 'CLEAN_RUN', null, undefined, 42]) {
    const result = validateReceipt(value)
    assert.equal(result.ok, false)
    assert.match(result.errors.join('\n'), /receipt must be a plain object/)
  }
})

test('CLI: a JSON receipt file is accepted with exit 0', (t) => {
  const result = runCli(t, `${JSON.stringify(receipt())}\n`)

  assert.equal(result.status, 0)
  assert.match(result.stdout, /receipt OK: schema=wave-receipt\/v1 lane=airi-teqh/)
  assert.equal(result.stderr, '')
})

test('CLI: a trailing JSON object is extracted from a lead transcript', (t) => {
  const result = runCli(t, `Lead body for airi-teqh.\n\n${JSON.stringify(receipt())}\n\n`)

  assert.equal(result.status, 0)
  assert.match(result.stdout, /receipt OK: schema=wave-receipt\/v1 lane=airi-teqh/)
  assert.equal(result.stderr, '')
})

test('RED: CLI rejects two concatenated trailing JSON objects', (t) => {
  const json = JSON.stringify(receipt())
  const result = runCli(t, `${json}\n${json}\n`)

  assert.equal(result.status, 1)
  assert.match(result.stderr, /multiple trailing JSON objects/)
})

test('RED: CLI rejects a fenced JSON receipt', (t) => {
  const result = runCli(t, `\`\`\`json\n${JSON.stringify(receipt())}\n\`\`\`\n`)

  assert.equal(result.status, 1)
  assert.match(result.stderr, /fenced/)
})

test('CLI: an invalid receipt prints INVALID diagnostics and exits 1', (t) => {
  const value = receipt()
  value.diff_hash = createHash('sha256').update('tampered').digest('hex')
  const result = runCli(t, `${JSON.stringify(value)}\n`)

  assert.equal(result.status, 1)
  assert.match(result.stderr, /INVALID: diff_hash must equal sha256\(diff_recipe\.bytes\)/)
  assert.equal(result.stdout, '')
})

test('CLI: an array document exits 1 rather than being treated as a receipt', (t) => {
  const result = runCli(t, `${JSON.stringify([receipt()])}\n`)

  assert.equal(result.status, 1)
  assert.match(result.stderr, /INVALID: receipt must be a plain object/)
})

test('CLI: a missing path argument exits 2', () => {
  const result = spawnSync(process.execPath, [CLI], { encoding: 'utf8' })

  assert.equal(result.error, undefined)
  assert.equal(result.status, 2)
  assert.match(result.stderr, /usage: node validate-receipt\.mjs/)
})

test('CLI: an unreadable path exits 2', () => {
  const missing = join(tmpdir(), `validate-receipt-missing-${process.pid}-${Date.now()}`)
  const result = spawnSync(process.execPath, [CLI, missing], { encoding: 'utf8' })

  assert.equal(result.error, undefined)
  assert.equal(result.status, 2)
  assert.match(result.stderr, /unreadable/)
})
