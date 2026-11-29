import assert from 'node:assert/strict'
import test from 'node:test'

import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'

const ciYaml = readFileSync(fileURLToPath(new URL('../../.github/workflows/ci.yml', import.meta.url)), 'utf-8')
const pkg = JSON.parse(readFileSync(fileURLToPath(new URL('../../package.json', import.meta.url)), 'utf-8'))

const INVOKE_TESTED_CHECKER = /node\s+scripts\/tests\/check-precommit-hook-chain\.mjs/
const INVOKE_LEGACY_CHECKER = /node\s+scripts\/tests\/check-nano-staged-scope\.mjs/
const USES_REAL_CONFIG = /--config\s+package\.json/
const INVOKE_GUARD_TESTS = [
  /node\s+--test\s+\S*check-precommit-hook-chain\.test\.mjs/,
  /node\s+--test\s+\S*test-ci-guard-wiring\.mjs/,
]
const INVOKE_WAVE_VALIDATOR_TESTS = [
  /node\s+--test\s+[^\n|&]*validate-lane-handoff\.test\.mjs/,
  /node\s+--test\s+[^\n|&]*validate-receipt\.test\.mjs/,
]

// Slice the `unit-test` job only, from its header to the next top-level job
// header, so a step placed in a different job cannot satisfy the assertion.
function unitTestStepLines(yaml) {
  const lines = yaml.split('\n')
  const start = lines.findIndex(line => /^ {2}unit-test:\s*$/.test(line))
  assert.notEqual(start, -1, 'ci.yml must define a unit-test job')
  const end = lines.findIndex((line, i) => i > start && /^ {2}[\w-]+:\s*$/.test(line))
  assert.notEqual(end, -1, 'ci.yml must define a job after unit-test')
  return lines.slice(start, end)
}

// Resolve `pnpm run <script>` steps through package.json rather than pinning
// command text in CI, so the guard follows the script's implementation.
function unitTestScriptCommands(yaml, scripts) {
  const commands = []
  for (const line of unitTestStepLines(yaml)) {
    const match = line.match(/^\s+- run:\s*pnpm run ([\w:-]+)\s*$/)
    if (!match)
      continue
    const name = match[1]
    const command = scripts?.[name]
    assert.equal(typeof command, 'string', `package.json must define the CI-invoked script "${name}"`)
    commands.push({ name, command })
  }
  assert.ok(commands.length > 0, 'unit-test job must run at least one `pnpm run <script>` step')
  return commands
}

function describe(commands) {
  return commands.map(({ name, command }) => `${name} -> ${command}`).join(' | ')
}

test('a resolved CI unit-test script executes the tested checker with the real config', () => {
  const commands = unitTestScriptCommands(ciYaml, pkg.scripts)
  const tested = commands.filter(({ command }) => INVOKE_TESTED_CHECKER.test(command))
  assert.ok(
    tested.length > 0,
    `no resolved CI script executes check-precommit-hook-chain.mjs; resolved commands: ${describe(commands)}`,
  )
  assert.ok(
    tested.every(({ command }) => USES_REAL_CONFIG.test(command)),
    `every resolved checker invocation must pass --config package.json; resolved commands: ${describe(tested)}`,
  )
})

test('no resolved CI unit-test script is legacy-only', () => {
  const commands = unitTestScriptCommands(ciYaml, pkg.scripts)
  const legacyOnly = commands
    .filter(({ command }) => INVOKE_LEGACY_CHECKER.test(command) && !INVOKE_TESTED_CHECKER.test(command))
    .map(({ name }) => name)
  assert.deepEqual(
    legacyOnly,
    [],
    `resolved CI scripts still rely only on the untested check-nano-staged-scope.mjs: ${legacyOnly.join(', ')}`,
  )
})

test('every tested-checker script also executes both guard test files', () => {
  const commands = unitTestScriptCommands(ciYaml, pkg.scripts)
  const tested = commands.filter(({ command }) => INVOKE_TESTED_CHECKER.test(command))
  assert.ok(tested.length > 0, `no resolved CI script executes check-precommit-hook-chain.mjs; resolved commands: ${describe(commands)}`)
  assert.ok(
    tested.every(({ command }) => INVOKE_GUARD_TESTS.every(pattern => pattern.test(command))),
    `every tested-checker script must execute node --test for both guard test files; resolved commands: ${describe(tested)}`,
  )
})

test('a resolved CI unit-test script executes both wave validator test suites', () => {
  const commands = unitTestScriptCommands(ciYaml, pkg.scripts)
  const both = commands.filter(({ command }) => INVOKE_WAVE_VALIDATOR_TESTS.every(pattern => pattern.test(command)))
  assert.ok(
    both.length > 0,
    `no resolved CI script executes both wave validator test suites; resolved commands: ${describe(commands)}`,
  )
  for (const pattern of INVOKE_WAVE_VALIDATOR_TESTS) {
    assert.ok(
      commands.some(({ command }) => pattern.test(command)),
      `wave validator test suite ${pattern.source} must be executed by a resolved CI script; resolved commands: ${describe(commands)}`,
    )
  }
})
