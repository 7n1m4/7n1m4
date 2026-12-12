import type { Ref, WritableComputedRef } from 'vue'

import type { ProviderInstanceConfig } from '../types'
import type { DaemonProvidersDeps, ProviderInfoRow } from './daemon-providers'

import { useLocalStorage } from '@vueuse/core'
import { computed } from 'vue'

import { createDaemonProviders, isSecretConfigKey } from './daemon-providers'

/**
 * Internal persisted shape for multi-instance provider options.
 *
 * instanceKey format: `${providerId}:${instanceId}`. The `'*'` record holds
 * the primary instance for each provider, so legacy single-instance callers
 * can keep addressing store state with the template providerId prefix.
 */
type PersistedProviderInstance = ProviderInstanceConfig

interface ProviderInstanceStoreSnapshot {
  version: 2
  instancesByInstanceKey: Record<string, PersistedProviderInstance>
}
const STORAGE_KEY = 'settings/credentials/providers'
const PRIMARY_INSTANCE_INFIX = '*'

type LegacyProviderCredentials = Record<string, Record<string, unknown>>

/**
 * Multi-instance persisted store adapter.
 *
 * The legacy Phase 1 shape was a single options dictionary per provider id.
 * Phase 3 normalizes storage into instance records (`providerId:instanceId`).
 * A single primary instance per provider (`providerId:*`) holds the options
 * that the entire legacy public surface reads and writes.
 */
/**
 * Multi-instance persisted store adapter.
 *
 * @param initialState Test-only override for the persisted ref. When
 *   supplied, the store drives this ref directly instead of `useLocalStorage`
 *   so deterministic unit tests can seed legacy fixture payloads without a
 *   browser storage host.
 */
export function createProviderInstanceStore(
  initialState?: Ref<ProviderInstanceStoreSnapshot | LegacyProviderCredentials>,
  daemonDeps?: DaemonProvidersDeps,
) {
  const state = (initialState ?? useLocalStorage<ProviderInstanceStoreSnapshot | LegacyProviderCredentials>(STORAGE_KEY, {
    version: 2,
    instancesByInstanceKey: {},
  })) as Ref<ProviderInstanceStoreSnapshot | LegacyProviderCredentials>

  // Daemon-first sync (ruling (a), now landed): local writes mirror to the
  // daemon via `providers.save` (arbitrary `config` passthrough plus the
  // top-level model/baseUrl/apiKey spellings this daemon build reads), and
  // `hydrateFromDaemon`/`loadInstanceFromDaemon` pull the secret-redacted
  // `providers.list` / `providers.get_instance` projection back in. Local
  // state is always written first and stays the offline fallback: every
  // daemon leg is guarded by `daemonAvailable()` and swallows errors, and
  // daemon config merges never overwrite a locally-held secret (the daemon
  // projection drops secret-shaped keys, so local credentials survive).
  const daemon = createDaemonProviders(daemonDeps ?? {})

  // NOTICE: daemon config is a secret-redacted projection, but a hostile or
  // buggy daemon could echo a credential back. Secret-shaped keys (shared
  // `isSecretConfigKey` policy, mirroring the daemon) are dropped
  // unconditionally on ingest — never copied into local options.

  // Daemon `ProviderKind` tags are kebab-case and closed (openai-compatible,
  // anthropic, google-gemini, aws-bedrock, local-server). Guess from the id;
  // unknown ids default to openai-compatible, matching the builder below.
  function providerKindFor(providerId: string): string {
    const id = providerId.toLowerCase()
    if (id.includes('anthropic') || id.includes('claude'))
      return 'anthropic'
    if (id.includes('google') || id.includes('gemini'))
      return 'google-gemini'
    if (id.includes('bedrock') || id.includes('aws'))
      return 'aws-bedrock'
    if (id.includes('ollama') || id.includes('lm-studio') || id.includes('llama') || id.includes('-local') || id === 'local')
      return 'local-server'
    return 'openai-compatible'
  }

  function stringOption(options: Record<string, unknown>, key: string): string | undefined {
    const value = options[key]
    return typeof value === 'string' && value.trim().length > 0 ? value : undefined
  }

  async function syncInstanceToDaemon(instance: PersistedProviderInstance): Promise<void> {
    if (!daemon.daemonAvailable())
      return
    const options = instance.options ?? {}
    // Never materialize empty auto-created stubs on the daemon.
    if (Object.keys(options).length === 0)
      return
    const infix = cleanInfix(instance.providerId, instance.id)
    const model = stringOption(options, 'model')
    const baseUrl = stringOption(options, 'baseUrl') ?? stringOption(options, 'base_url')
    const apiKey = stringOption(options, 'apiKey') ?? stringOption(options, 'api_key')
    try {
      await daemon.saveProvider({
        id: instance.providerId,
        kind: providerKindFor(instance.providerId),
        config: options,
        ...(model ? { model } : {}),
        ...(baseUrl ? { baseUrl } : {}),
        // The daemon preserves stored secrets unless rotation is explicit;
        // a locally-written key is an explicit edit, so opt in.
        ...(apiKey ? { apiKey, rotateSecrets: true } : {}),
        enabled: true,
        instanceId: infix === PRIMARY_INSTANCE_INFIX ? '' : infix,
        label: instance.label ?? '',
        setPrimary: instance.isPrimary || infix === PRIMARY_INSTANCE_INFIX,
      })
    }
    catch {
      // Daemon unreachable/rejecting: local row already persisted above.
    }
  }

  function daemonConfigEntries(config: unknown, model: string, baseUrl: string): Record<string, unknown> {
    const out: Record<string, unknown> = {}
    if (isPlainRecord(config)) {
      for (const [key, value] of Object.entries(config)) {
        if (key === 'base_url')
          out.baseUrl = value
        else if (key === 'api_key')
          out.apiKey = value
        else
          out[key] = value
      }
    }
    if (model)
      out.model = model
    if (baseUrl)
      out.baseUrl = baseUrl
    return out
  }

  function applyDaemonRow(
    snap: ProviderInstanceStoreSnapshot,
    row: { providerId: string, instanceId?: string | null, label?: string | null, isPrimary?: boolean, entries: Record<string, unknown> },
  ): PersistedProviderInstance {
    const infix = row.instanceId && row.instanceId !== PRIMARY_INSTANCE_INFIX
      ? cleanInfix(row.providerId, row.instanceId)
      : PRIMARY_INSTANCE_INFIX
    const key = toStorageKey(row.providerId, infix)
    const local = snap.instancesByInstanceKey[key]
    const options: Record<string, unknown> = { ...(local?.options ?? {}) }
    for (const [entryKey, value] of Object.entries(row.entries)) {
      // Secret-shaped keys are dropped unconditionally: a daemon reply can
      // never plant a credential into local options (see NOTICE above).
      if (isSecretConfigKey(entryKey))
        continue
      options[entryKey] = value
    }
    const merged = normalizeInstance({
      id: infix,
      label: (row.label && row.label.trim()) || local?.label || 'Default',
      options,
      isPrimary: local ? local.isPrimary : (!!row.isPrimary || infix === PRIMARY_INSTANCE_INFIX),
    }, row.providerId, infix)
    snap.instancesByInstanceKey[key] = merged
    return merged
  }

  async function hydrateFromDaemon(onRows?: (rows: ProviderInfoRow[]) => void | Promise<void>): Promise<number> {
    if (!daemon.daemonAvailable())
      return 0
    let rows
    try {
      rows = await daemon.listProviders()
    }
    catch {
      return 0
    }
    if (!rows || rows.length === 0)
      return 0
    const snap = snapshot()
    let count = 0
    for (const row of rows) {
      applyDaemonRow(snap, {
        providerId: row.id,
        instanceId: row.instanceId,
        label: row.label,
        isPrimary: row.isPrimary,
        entries: daemonConfigEntries(row.config, row.model, row.baseUrl),
      })
      count++
    }
    // Seeding consumer (R-053 ⑥) runs on the same rows just merged here;
    // fail-soft so a seeding fault never changes the hydrate outcome.
    try {
      await onRows?.(rows)
    }
    catch {
      // Local rows above already landed; seeding is best-effort only.
    }
    return count
  }

  // (fix 4: single-instance `providers.get_instance` hydrate lives in
  // `runtime/instances.ts`, the production call site; no second copy here.)

  function isLegacy(raw: any): raw is LegacyProviderCredentials {
    return !!raw
      && (typeof raw !== 'object' || raw.version !== 2 || typeof raw.instancesByInstanceKey !== 'object' || raw.instancesByInstanceKey === null)
  }

  // NOTICE: upstream/main persists credentials with snake_case aliases
  // (`api_key` → `apiKey`, `base_url` → `baseUrl`) that this fork's runtime and
  // Zod schemas read as camelCase. Migration normalizes aliases into the
  // camelCase key only when that key is absent, leaving any unknown host-specific
  // keys untouched.
  function normalizeLegacyCredentialKeyAliases(options: Record<string, unknown>): Record<string, unknown> {
    const normalized: Record<string, unknown> = { ...options }

    const aliasPairs: Array<[alias: string, canonical: string]> = [
      ['api_key', 'apiKey'],
      ['base_url', 'baseUrl'],
      ['aws_access_key_id', 'awsAccessKeyId'],
      ['aws_secret_access_key', 'awsSecretAccessKey'],
    ]

    for (const [alias, canonical] of aliasPairs) {
      if (normalized[canonical] === undefined && typeof options[alias] === 'string')
        normalized[canonical] = options[alias]
    }

    return normalized
  }

  function isPlainRecord(value: unknown): value is Record<string, unknown> {
    return typeof value === 'object' && value !== null && !Array.isArray(value)
  }

  // A migrated record is an "empty stub" when it carries no usable credential
  // material. Whitespace-only values count as empty so users can't be stuck
  // with a blank-but-truthy shell that polls correctly but never authenticates.
  function isEmptyCredentialStub(options: Record<string, unknown>): boolean {
    if (Object.keys(options).length === 0)
      return true

    return Object.values(options).every((value) => {
      if (typeof value === 'string')
        return value.trim().length === 0
      if (Array.isArray(value))
        return value.length === 0
      if (isPlainRecord(value))
        return Object.values(value as Record<string, unknown>).every(v => typeof v === 'string' ? v.trim().length === 0 : v == null || v === false)
      return value === undefined || value === null || value === false
    })
  }

  function migrate() {
    if (!isLegacy(state.value))
      return

    const legacy = state.value as LegacyProviderCredentials
    const instancesByInstanceKey: ProviderInstanceStoreSnapshot['instancesByInstanceKey'] = {}

    for (const [providerId, rawRecord] of Object.entries(legacy)) {
      if (!isPlainRecord(rawRecord))
        continue

      const normalizedOptions = normalizeLegacyCredentialKeyAliases(rawRecord)
      if (isEmptyCredentialStub(normalizedOptions))
        continue

      instancesByInstanceKey[`${providerId}:${PRIMARY_INSTANCE_INFIX}`] = normalizeInstance({
        id: PRIMARY_INSTANCE_INFIX,
        providerId,
        label: 'Default',
        options: normalizedOptions,
        isPrimary: true,
      }, providerId, PRIMARY_INSTANCE_INFIX)
    }

    state.value = { version: 2, instancesByInstanceKey }
  }

  function cleanInfix(providerId: string, instanceId?: string): string {
    if (!instanceId || instanceId === PRIMARY_INSTANCE_INFIX)
      return PRIMARY_INSTANCE_INFIX
    let clean = instanceId
    const prefix = `${providerId}:`
    while (clean.startsWith(prefix)) {
      clean = clean.slice(prefix.length)
    }
    return clean || PRIMARY_INSTANCE_INFIX
  }

  function normalizeInstance(
    instance: Partial<ProviderInstanceConfig>,
    providerId: string,
    infix: string,
  ): PersistedProviderInstance {
    const resolvedInfix = cleanInfix(providerId, infix)
    return {
      instanceId: `${providerId}:${resolvedInfix}`,
      id: resolvedInfix,
      providerId,
      label: instance.label ?? 'Default',
      options: instance.options ?? {},
      isPrimary: !!instance.isPrimary,
    }
  }

  function healDirtySnapshot(snap: ProviderInstanceStoreSnapshot) {
    if (!snap || typeof snap.instancesByInstanceKey !== 'object')
      return
    let touched = false
    const healed: ProviderInstanceStoreSnapshot['instancesByInstanceKey'] = {}
    for (const [key, row] of Object.entries(snap.instancesByInstanceKey)) {
      if (!row || typeof row !== 'object')
        continue
      const providerId = row.providerId || key.split(':')[0]
      const cleanId = cleanInfix(providerId, row.id)
      const cleanKey = toStorageKey(providerId, cleanId)

      if (cleanKey !== key || row.id !== cleanId || row.instanceId !== cleanKey) {
        touched = true
        healed[cleanKey] = normalizeInstance(row, providerId, cleanId)
      }
      else {
        healed[key] = row
      }
    }
    if (touched) {
      snap.instancesByInstanceKey = healed
    }
  }

  function snapshot(): ProviderInstanceStoreSnapshot {
    migrate()
    const snap = state.value as ProviderInstanceStoreSnapshot
    healDirtySnapshot(snap)
    return snap
  }

  function toStorageKey(providerId: string, instanceId?: string) {
    const resolvedInfix = cleanInfix(providerId, instanceId)
    return `${providerId}:${resolvedInfix}`
  }

  function readRow(providerId: string, instanceId?: string) {
    const snap = snapshot()
    return snap.instancesByInstanceKey[toStorageKey(providerId, instanceId)]
  }

  function writeRow(instance: Omit<PersistedProviderInstance, 'instanceId'> & { instanceId?: string }) {
    const snap = snapshot()
    const rowForWrite = normalizeInstance(instance, instance.providerId, instance.id ?? PRIMARY_INSTANCE_INFIX)
    const storageKey = rowForWrite.instanceId
    snap.instancesByInstanceKey[storageKey] = rowForWrite
    void syncInstanceToDaemon(rowForWrite)
    return snap.instancesByInstanceKey[storageKey]
  }

  function getProviderInstanceConfig(providerId: string, instanceId?: string): PersistedProviderInstance {
    const existing = readRow(providerId, instanceId)
    if (existing)
      return existing
    const resolvedId = instanceId ?? PRIMARY_INSTANCE_INFIX
    const isDefault = resolvedId === PRIMARY_INSTANCE_INFIX
    return writeRow({
      id: resolvedId,
      providerId,
      label: 'Default',
      options: {},
      isPrimary: isDefault,
    })
  }

  function providerInstanceOptions(providerId: string, instanceId?: string) {
    return getProviderInstanceConfig(providerId, instanceId).options
  }

  function listInstances(providerId: string): ProviderInstanceConfig[] {
    const snap = snapshot()
    const prefix = `${providerId}:`
    const rows = Object.entries(snap.instancesByInstanceKey)
      .filter(([key]) => key.startsWith(prefix))
      .map(([, row]) => row)
    return rows.slice().sort((a, b) => (a.isPrimary === b.isPrimary ? a.label.localeCompare(b.label) : a.isPrimary ? -1 : 1))
  }

  function setPrimaryInstance(providerId: string, instanceId: string) {
    const snap = snapshot()
    const prefix = `${providerId}:`
    for (const [key, row] of Object.entries(snap.instancesByInstanceKey)) {
      if (!key.startsWith(prefix))
        continue
      row.isPrimary = key === `${providerId}:${instanceId}`
    }
    const promoted = readRow(providerId, instanceId)
    if (promoted)
      void syncInstanceToDaemon(promoted)
  }

  function setInstanceLabel(providerId: string, instanceId: string, label: string) {
    const row = getProviderInstanceConfig(providerId, instanceId)
    row.label = label
    writeRow(row)
  }


  // Per-instance delete mirrors to the daemon fail-soft after the local
  // row is gone: the primary infix maps to the daemon's '' primary row,
  // a named infix forwards itself, and an absent instanceId stays
  // whole-family (back-compat with the pre-instance spelling).
  function removeInstance(providerId: string, instanceId?: string) {
    const snap = snapshot()
    const key = `${providerId}:${instanceId ?? PRIMARY_INSTANCE_INFIX}`
    delete snap.instancesByInstanceKey[key]

    if (daemon.daemonAvailable()) {
      const daemonInstanceId = instanceId === undefined
        ? undefined
        : instanceId === PRIMARY_INSTANCE_INFIX
          ? ''
          : cleanInfix(providerId, instanceId)
      void daemon.deleteProvider(providerId, daemonInstanceId).catch(() => {})
    }

    if (instanceId === undefined || instanceId === PRIMARY_INSTANCE_INFIX)
      return

    const remaining = listInstances(providerId)
    if (!remaining.some(row => row.id === PRIMARY_INSTANCE_INFIX)) {
      const fallback = remaining.find(row => row.isPrimary) ?? remaining[0]
      if (fallback) {
        snap.instancesByInstanceKey[toStorageKey(providerId, PRIMARY_INSTANCE_INFIX)] = normalizeInstance({
          ...fallback,
          id: PRIMARY_INSTANCE_INFIX,
          isPrimary: true,
        }, providerId, PRIMARY_INSTANCE_INFIX)
      }
    }
  }

  function removeAllInstances(providerId: string) {
    const snap = snapshot()
    const prefix = `${providerId}:`
    for (const key of Object.keys(snap.instancesByInstanceKey)) {
      if (key.startsWith(prefix))
        delete snap.instancesByInstanceKey[key]
    }
    // Family delete stays whole-family; per-instance teardown mirrors
    // scoped deletes in `removeInstance` above.
    if (daemon.daemonAvailable())
      void daemon.deleteProvider(providerId).catch(() => {})
  }

  function ensurePrimaryInstance(providerId: string, template: Record<string, unknown> = {}) {
    const row = getProviderInstanceConfig(providerId, PRIMARY_INSTANCE_INFIX)
    if (Object.keys(row.options).length === 0 && Object.keys(template).length) {
      row.options = { ...template }
      writeRow(row)
    }
    return row
  }

  /**
   * Create a new named instance of a provider family.
   *
   * If no instances exist yet, materializes the implicit primary (`*`) from the
   * given template and returns it. Otherwise creates a second-record instance
   * keyed by the provided label.
   */
  function addInstance(providerId: string, label: string, template: Record<string, unknown> = {}) {
    const normalizedLabel = label.trim() || `Instance ${listInstances(providerId).length + 1}`
    const slug = normalizedLabel.toLowerCase().replace(/\W+/g, '-')
    const storageKey = toStorageKey(providerId, slug)

    const existing = snapshot().instancesByInstanceKey[storageKey]
    if (existing)
      return existing

    return writeRow({
      id: slug,
      providerId,
      label: normalizedLabel,
      options: { ...template },
      isPrimary: false,
    })
  }

  function createOptionsProxy(providerId: string, instanceId: string, options: Record<string, unknown>) {
    return new Proxy(options, {
      set(target, prop, val, receiver) {
        Reflect.set(target, prop, val, receiver)
        const row = getProviderInstanceConfig(providerId, instanceId)
        row.options[prop as string] = val
        writeRow(row)
        return true
      },
      deleteProperty(target, prop) {
        Reflect.deleteProperty(target, prop)
        const row = getProviderInstanceConfig(providerId, instanceId)
        delete row.options[prop as string]
        writeRow(row)
        return true
      },
    })
  }

  /**
   * Backward-compatible writable projection of the primary instance's options.
   *
   * Phase 1 shape: `providerCredentials.value[providerId] = { ... }`. External
   * callers (settings pages, composables) do nested sets such as
   * `credentials.value[id].apiKey = x` and occasional replacement
   * `credentials.value[id] = { ... }`. This computed ref preserves both forms
   * while storing data in the new per-instance shape.
   */
  const providerCredentials: WritableComputedRef<Record<string, Record<string, unknown>>> = computed({
    get: () => {
      const snap = snapshot()
      const out: Record<string, Record<string, unknown>> = {}
      for (const [key, row] of Object.entries(snap.instancesByInstanceKey)) {
        const providerId = key.split(':', 1)[0]
        const primaryKey = `${providerId}:${PRIMARY_INSTANCE_INFIX}`
        const primaryRow = snap.instancesByInstanceKey[primaryKey]
        const targetRow = primaryRow ?? (row.isPrimary ? row : undefined)
        // NOTICE: Never synthesize `{}` for a provider with no primary row.
        // Upstream semantics treat *missing* credentials as `undefined` so
        // callers can distinguish "unconfigured" from "empty object"; an
        // empty-but-truthy `{}` was the Phase-3 regression root cause.
        if (targetRow && targetRow.options !== undefined) {
          out[providerId] = createOptionsProxy(providerId, targetRow.id, targetRow.options)
        }
      }
      return new Proxy(out, {
        set(target, prop, value, receiver) {
          if (typeof prop === 'string') {
            const providerId = prop
            const row = getProviderInstanceConfig(providerId, PRIMARY_INSTANCE_INFIX)
            row.options = value ? { ...value } : {}
            writeRow(row)
            target[providerId] = createOptionsProxy(providerId, PRIMARY_INSTANCE_INFIX, row.options)
            return true
          }
          return Reflect.set(target, prop, value, receiver)
        },
        deleteProperty(target, prop) {
          if (typeof prop === 'string') {
            const providerId = prop
            removeInstance(providerId, PRIMARY_INSTANCE_INFIX)
            delete target[providerId]
            return true
          }
          return Reflect.deleteProperty(target, prop)
        },
      })
    },
    set: (next) => {
      const snap = snapshot()
      for (const [providerId, options] of Object.entries(next)) {
        snap.instancesByInstanceKey[`${providerId}:${PRIMARY_INSTANCE_INFIX}`] = normalizeInstance({
          id: PRIMARY_INSTANCE_INFIX,
          providerId,
          label: 'Default',
          options: options ?? {},
          isPrimary: true,
        }, providerId, PRIMARY_INSTANCE_INFIX)
        const written = snap.instancesByInstanceKey[`${providerId}:${PRIMARY_INSTANCE_INFIX}`]
        if (written)
          void syncInstanceToDaemon(written)
      }
    },
  })

  return {
    state,
    migrate,
    listInstances,
    getProviderInstanceConfig,
    providerInstanceOptions,
    addInstance,
    setPrimaryInstance,
    setInstanceLabel,
    removeInstance,
    removeAllInstances,
    ensurePrimaryInstance,
    providerCredentials,
    hydrateFromDaemon,
    syncInstanceToDaemon,
  }
}
