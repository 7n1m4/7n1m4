import process from 'node:process'

import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

export const SCHEMA = 'wave-receipt/v1'

const LEVELS = new Set(['L1', 'L2', 'L3', 'L4'])
const OUTCOMES = new Set(['CLEAN_RUN', 'RESOLVED_VIA_SENIOR_DEV'])
const HEX40 = /^[0-9a-f]{40}$/
const HEX64 = /^[0-9a-f]{64}$/
const BEAD_ID = /^airi-[a-z0-9]+$/

function isPlainObject(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

function isNonEmptyString(value) {
  return typeof value === 'string' && value.trim() !== ''
}

function isHex(value, pattern) {
  return typeof value === 'string' && pattern.test(value)
}

export function validateReceipt(obj) {
  const errors = []

  if (!isPlainObject(obj))
    return { ok: false, errors: ['receipt must be a plain object'] }

  if ('schema' in obj && obj.schema !== SCHEMA)
    errors.push(`schema must be "${SCHEMA}"`)
  if (typeof obj.lane !== 'string' || !BEAD_ID.test(obj.lane))
    errors.push('lane must be a bead id matching /^airi-[a-z0-9]+$/')
  if (!Number.isInteger(obj.round) || obj.round <= 0)
    errors.push('round must be a positive integer')
  if (!LEVELS.has(obj.level))
    errors.push('level must be one of L1, L2, L3, L4')

  for (const key of ['base_sha', 'head_sha']) {
    if (!isHex(obj[key], HEX40))
      errors.push(`${key} must be a 40-hex sha`)
  }

  if (!isHex(obj.diff_hash, HEX64))
    errors.push('diff_hash must be a 64-hex sha256')

  const recipe = obj.diff_recipe
  if (!isPlainObject(recipe)) {
    errors.push('diff_recipe must be an object { method, paths, bytes }')
  }
  else {
    if (!isNonEmptyString(recipe.method))
      errors.push('diff_recipe.method must be a non-empty string')
    if (!Array.isArray(recipe.paths) || !recipe.paths.every(path => isNonEmptyString(path)))
      errors.push('diff_recipe.paths must be an array of non-empty strings')
    if (typeof recipe.bytes !== 'string') {
      errors.push('diff_recipe.bytes must be a string')
    }
    else if (isHex(obj.diff_hash, HEX64)) {
      const digest = createHash('sha256').update(recipe.bytes).digest('hex')
      if (digest !== obj.diff_hash)
        errors.push('diff_hash must equal sha256(diff_recipe.bytes)')
    }
  }

  if (!isPlainObject(obj.gates)) {
    errors.push('gates must be a plain object mapping gate name to integer exit code')
  }
  else {
    for (const [name, exitCode] of Object.entries(obj.gates)) {
      if (!Number.isInteger(exitCode))
        errors.push(`gates.${name} must be an integer exit code`)
    }
  }

  if (!isPlainObject(obj.artifacts)) {
    errors.push('artifacts must be an object { red, green }')
  }
  else {
    for (const key of ['red', 'green']) {
      if (!isNonEmptyString(obj.artifacts[key]))
        errors.push(`artifacts.${key} must be a non-empty string path`)
    }
  }

  const audit = obj.escalation_audit
  if (!isPlainObject(audit)) {
    errors.push('escalation_audit must be a typed object')
  }
  else {
    if (!OUTCOMES.has(audit.outcome))
      errors.push('escalation_audit.outcome must be CLEAN_RUN or RESOLVED_VIA_SENIOR_DEV')
    if (audit.red_hash !== null && !isHex(audit.red_hash, HEX64))
      errors.push('escalation_audit.red_hash must be null or 64-hex')
    if (!Number.isInteger(audit.retry_count) || audit.retry_count < 0)
      errors.push('escalation_audit.retry_count must be an integer >= 0')
    if (typeof audit.thread_ref !== 'string')
      errors.push('escalation_audit.thread_ref must be a string')
    if (audit.resolution_sha !== null && !isHex(audit.resolution_sha, HEX64))
      errors.push('escalation_audit.resolution_sha must be null or 64-hex')

    if (audit.outcome === 'RESOLVED_VIA_SENIOR_DEV') {
      if (audit.red_hash === null)
        errors.push('RESOLVED_VIA_SENIOR_DEV requires a non-null escalation_audit.red_hash')
      if (!isNonEmptyString(audit.thread_ref))
        errors.push('RESOLVED_VIA_SENIOR_DEV requires a non-empty escalation_audit.thread_ref')
      if (!isHex(audit.resolution_sha, HEX64))
        errors.push('RESOLVED_VIA_SENIOR_DEV requires a 64-hex escalation_audit.resolution_sha')
    }
    if (audit.outcome === 'CLEAN_RUN' && audit.resolution_sha !== null)
      errors.push('CLEAN_RUN requires escalation_audit.resolution_sha === null')
  }

  return { ok: errors.length === 0, errors }
}

function objectsEndingAt(text) {
  const found = []
  let start = text.lastIndexOf('{')
  while (start >= 0) {
    try {
      const value = JSON.parse(text.slice(start))
      if (isPlainObject(value))
        found.push({ start, value })
    }
    catch {
      // This brace does not start a JSON object ending at EOF.
    }

    const next = text.lastIndexOf('{', start - 1)
    start = next < start ? next : -1
  }
  return found
}

function trailingJsonObject(text) {
  const body = text.replace(/\s+$/, '')
  if (body.split(/\r?\n/).some(line => /^\s*(```|~~~)/.test(line)))
    throw new Error('fenced JSON is not accepted; emit the receipt object outside code fences')

  const ending = objectsEndingAt(body)
  if (ending.length === 0)
    throw new Error('no trailing JSON object at EOF; expected a receipt object')

  const { start, value } = ending[0]
  const prefix = body.slice(0, start).replace(/\s+$/, '')
  if (prefix.endsWith('}') && objectsEndingAt(prefix).length > 0)
    throw new Error('multiple trailing JSON objects at EOF; expected exactly one')
  return value
}

function parseReceipt(text) {
  try {
    return JSON.parse(text.trim())
  }
  catch {
    return trailingJsonObject(text)
  }
}

function main() {
  const [path] = process.argv.slice(2)
  if (!path) {
    console.error('usage: node validate-receipt.mjs <receipt.json|lead-transcript>')
    return 2
  }

  let text
  try {
    text = readFileSync(path, 'utf8')
  }
  catch (error) {
    console.error(`unreadable: ${path}: ${error.message}`)
    return 2
  }

  let value
  try {
    value = parseReceipt(text)
  }
  catch (error) {
    console.error(`INVALID: ${error.message}`)
    return 1
  }

  const result = validateReceipt(value)
  if (!result.ok) {
    for (const error of result.errors)
      console.error(`INVALID: ${error}`)
    return 1
  }

  console.info(`receipt OK: schema=${SCHEMA} lane=${value.lane} round=${value.round}`)
  return 0
}

if (process.argv[1] === fileURLToPath(import.meta.url))
  process.exitCode = main()
