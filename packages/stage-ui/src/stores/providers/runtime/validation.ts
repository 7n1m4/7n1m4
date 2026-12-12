import type { Ref } from 'vue'
import type { ComposerTranslation } from 'vue-i18n'

import type { ProviderMetadata, ProviderRuntimeState } from '../types'
import type { DaemonProvidersDeps } from './daemon-providers'

import { toast } from 'vue-sonner'

import { keylessOrOptionalKey } from '../../../libs/providers/types'
import { createDaemonProviders, stripSecretConfigKeys } from './daemon-providers'

const SECRET_KEY_PATTERN = /key|secret|token|password|credential|authorization/i

/**
 * Replace secret values with '***' in place, keeping the keys so consumers can
 * still detect their presence. Non-string and empty values are left alone.
 */
export function redactSecrets(config: Record<string, unknown>): Record<string, unknown> {
  for (const key of Object.keys(config)) {
    const value = config[key]
    if (SECRET_KEY_PATTERN.test(key) && typeof value === 'string' && value.length > 0)
      config[key] = '***'
  }
  return config
}

export interface ProviderValidationDeps {
  providerCredentials: Ref<Record<string, Record<string, unknown>>>
  providerRuntimeState: Ref<Record<string, ProviderRuntimeState>>
  providerValidationInFlight: Map<string, Promise<boolean>>
  providerMetadata: Record<string, ProviderMetadata>
  t: ComposerTranslation
  getDefaultProviderConfig: (providerId: string) => Record<string, unknown>
  isProviderConfigured: (providerId: string) => boolean
  markProviderAdded: (providerId: string) => void
  /** Injectable daemon transport for the V-02 `providers.validate` leg. */
  daemonRequest?: DaemonProvidersDeps['daemonRequest']
  /** Whether a daemon backs this stage. Defaults to `hasDaemon()`. */
  hasDaemon?: DaemonProvidersDeps['hasDaemon']
}

/**
 * Provider configuration validation runtime.
 *
 * Encapsulates the three caching layers (credential-hash short-circuit,
 * in-flight promise de-duplication, and runtime-state persistence), the
 * Electron IPC emission (`provider-validation-result`), and the toast
 * notification side effect — all injected through `deps` so the module
 * remains properly testable and free of circular `providers.ts` imports.
 */
export function createProviderValidation(deps: ProviderValidationDeps) {
  const {
    providerCredentials,
    providerRuntimeState,
    providerValidationInFlight,
    providerMetadata,
    t,
    getDefaultProviderConfig,
    isProviderConfigured,
    markProviderAdded,
  } = deps

  const daemon = createDaemonProviders({ daemonRequest: deps.daemonRequest, hasDaemon: deps.hasDaemon })
  // Secret-free credential-presence cache (R-053 ⑥ seeding): populated only
  // from daemon `providers.validate` replies this session, keyed by the
  // config hash the reply was probed with. Boot seeding peeks here instead
  // of issuing a fresh probe — a miss means "no evidence", never a verdict.
  const credentialPresenceCache = new Map<string, { configString: string, hasCredentials: boolean }>()
  const CREDENTIAL_PRESENCE_CACHE_MAX = 128

  function recordCredentialPresence(providerId: string, configString: string, hasCredentials: boolean) {
    if (!credentialPresenceCache.has(providerId) && credentialPresenceCache.size >= CREDENTIAL_PRESENCE_CACHE_MAX) {
      const oldest = credentialPresenceCache.keys().next().value
      if (oldest !== undefined)
        credentialPresenceCache.delete(oldest)
    }
    credentialPresenceCache.set(providerId, { configString, hasCredentials })
  }

  /**
   * Cached presence bit for the current local config, or `undefined` when
   * no daemon validate reply this session covers that exact config.
   * Synchronous and network-free by design: seeding must never probe.
   */
  function getCredentialPresence(providerId: string): boolean | undefined {
    const hit = credentialPresenceCache.get(providerId)
    if (!hit)
      return undefined
    const configString = JSON.stringify(providerCredentials.value[providerId] || {})
    return hit.configString === configString ? hit.hasCredentials : undefined
  }

  // Configuration validation functions
  async function validateProvider(providerId: string, options: { force?: boolean } = {}): Promise<boolean> {
    if (providerId === 'virtual-audio-studio' || providerId === 'speech-noop') {
      if (providerRuntimeState.value[providerId]) {
        providerRuntimeState.value[providerId].isConfigured = true
      }
      return true
    }

    const metadata = providerMetadata[providerId]
    if (!metadata)
      return false

    if (!providerCredentials.value[providerId] && (keylessOrOptionalKey(metadata.requiresCredentials) || metadata.deployment === 'local' || providerId === 'browser-web-speech-api')) {
      providerCredentials.value[providerId] = getDefaultProviderConfig(providerId)
    }

    const config = providerCredentials.value[providerId]
    if (!config && !keylessOrOptionalKey(metadata.requiresCredentials) && metadata.deployment !== 'local' && providerId !== 'browser-web-speech-api')
      return false

    const configString = JSON.stringify(config || {})
    const runtimeState = providerRuntimeState.value[providerId]
    const cacheKey = `${providerId}:${configString}`
    const forceValidation = options.force === true

    if (!forceValidation && runtimeState?.validatedCredentialHash === configString && typeof runtimeState.isConfigured === 'boolean')
      return runtimeState.isConfigured

    if (!forceValidation) {
      const pending = providerValidationInFlight.get(cacheKey)
      if (pending) {
        return pending
      }
    }

    const runValidation = async () => {
      // Logic for determining if a provider is configured
      const isConfigured = isProviderConfigured(providerId)

      // If not configured and not forced, bail out early with a "valid but unconfigured" state
      // This prevents loud network errors on fresh startups.
      if (!isConfigured && !options.force) {
        if (providerRuntimeState.value[providerId]) {
          providerRuntimeState.value[providerId].isConfigured = false
          providerRuntimeState.value[providerId].validatedCredentialHash = configString
        }
        return false
      }

      // Daemon-first (V-02 `providers.validate`): the daemon probes with its
      // own credential (presence / speech-admission / skip-probe table) and
      // replies secret-free. The client hash short-circuit and in-flight
      // dedup above already ran, so this leg only fires on a cache miss.
      // Any daemon miss/error falls through to the untouched local
      // `validateProviderConfig` path below (stage-web/offline identical).
      let validationResult: { errors: unknown[], reason: string, valid: boolean } | undefined
      if (daemon.daemonAvailable()) {
        try {
          const reply = await daemon.validateProvider({
            definitionId: providerId,
            ...(config ? { config: stripSecretConfigKeys(config) } : {}),
            force: options.force === true,
          })
          recordCredentialPresence(providerId, configString, reply.hasCredentials)
          validationResult = {
            errors: reply.valid ? [] : [new Error(reply.reason || 'Provider validation failed')],
            reason: reply.reason,
            valid: reply.valid,
          }
        }
        catch {
          // Daemon unreachable or definition unknown there: local fallback.
        }
      }
      validationResult ??= await metadata.validators.validateProviderConfig(config || {})

      // Suppress logging and toasts for unconfigured providers unless forced
      const isUnconfigured = !validationResult.valid && !isConfigured

      if ((window as any).electron?.ipcRenderer) {
        // Only send results to the main process if it's NOT unconfigured.
        // Even if forced (periodic check), we don't want terminal spam for things that aren't set up.
        if (!isUnconfigured) {
          try {
            // Clone through JSON to strip Vue/Pinia proxies (and avoid "object could not be cloned"),
            // then mask every secret-ish field — Aliyun NLS, Bedrock and Polly keep theirs outside `apiKey`.
            const safeConfig = config ? redactSecrets(JSON.parse(JSON.stringify(config))) : undefined

            ;(window as any).electron?.ipcRenderer?.send('provider-validation-result', {
              providerId,
              valid: validationResult.valid,
              reason: validationResult.reason,
              config: safeConfig,
            })
          }
          catch (e) {
            console.error('[Provider Validation] IPC send failed:', e)
          }
        }
      }

      if (!validationResult.valid && options.force && !isUnconfigured) {
        const localizedName = t(metadata.nameKey, metadata.name)
        toast.error(`Provider "${localizedName}" validation failed`, {
          description: validationResult.reason || 'Check your configuration in Settings > Providers.',
        })
      }

      if (providerRuntimeState.value[providerId]) {
        providerRuntimeState.value[providerId].isConfigured = validationResult.valid
        providerRuntimeState.value[providerId].validatedCredentialHash = configString
      }

      if (validationResult.valid && options.force) {
        markProviderAdded(providerId)
      }

      return validationResult.valid
    }

    if (forceValidation) {
      return runValidation()
    }

    const task = runValidation()
    providerValidationInFlight.set(cacheKey, task)
    return task.finally(() => {
      providerValidationInFlight.delete(cacheKey)
    })
  }

  return { validateProvider, getCredentialPresence }
}
