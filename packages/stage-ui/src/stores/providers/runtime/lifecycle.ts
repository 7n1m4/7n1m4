import type { Ref } from 'vue'

import type { ProviderMetadata, ProviderRuntimeState } from '../types'
import type { DaemonProvidersDeps } from './daemon-providers'

import { ref, watch } from 'vue'

import { createDaemonProviders } from './daemon-providers'

export interface ProviderLifecycleDeps {
  providerCredentials: Ref<Record<string, Record<string, unknown>>>
  addedProviders: Ref<Record<string, boolean>>
  providerRuntimeState: Ref<Record<string, ProviderRuntimeState>>
  providerMetadata: Record<string, ProviderMetadata>
  disposeProviderInstance: (providerId: string) => Promise<void>
  /** Injectable daemon transport for the V-04 dispose / family-delete legs. */
  daemonRequest?: DaemonProvidersDeps['daemonRequest']
  /** Whether a daemon backs this stage. Defaults to `hasDaemon()`. */
  hasDaemon?: DaemonProvidersDeps['hasDaemon']
}

/**
 * Provider lifecycle runtime.
 *
 * Phase 3 removes the background polling loop (`updateConfigurationStatus`)
 * and the silent startup network validation it drove. Provider availability
 * is now **static and catalog-driven** (see `registry/` and
 * `selectors/config.ts#isProviderConfigured`) and runtime validation only
 * runs from explicit user actions (`validateProvider(..., { force: true })`).
 *
 * This module retains only:
 * - the reactive seed-row initializer (`initializeProvider`)
 * - explicit reset / delete / force-configured helpers
 * - the credential-change watcher that disposes cached provider instances so
 *   stale instances never pick up the wrong API key
 *
 * All state refs are injected singletons owned by `providers.ts`.
 */
export function createProviderLifecycle(deps: ProviderLifecycleDeps) {
  const {
    providerCredentials,
    addedProviders,
    providerRuntimeState,
  } = deps

  const daemon = createDaemonProviders({ daemonRequest: deps.daemonRequest, hasDaemon: deps.hasDaemon })

  // ----------------------------------------------------------------------------------
  // Public state management
  // ----------------------------------------------------------------------------------

  // Initialize provider configurations (only used for bookkeeping)
  function initializeProvider(providerId: string) {
    if (!providerCredentials.value[providerId]) {
      providerCredentials.value[providerId] = {}
    }
    if (!providerRuntimeState.value[providerId]) {
      providerRuntimeState.value[providerId] = {
        isConfigured: false,
        isInitialized: false,
        isLoadingModels: false,
        modelLoadError: null,
        isAvailable: false,
        isValidating: false,
        models: [],
      }
    }
  }

  function deleteProvider(providerId: string) {
    delete providerCredentials.value[providerId]
    delete providerRuntimeState.value[providerId]
    delete addedProviders.value[providerId]
    // Daemon mirror (gated family delete): local state above is the
    // offline fallback and is never rolled back on a daemon miss.
    if (daemon.daemonAvailable())
      void daemon.deleteProvider(providerId).catch(() => {})
  }

  // Residual BLOCKED (per-instance teardown): daemon `providers.delete`
  // hardcodes instance_id=None (whole family), so there is no safe wire
  // spelling for deleting one named instance. `deleteProvider` above is
  // already family-shaped (drops credentials + runtime + added flag for the
  // base id), so its daemon mirror below is exact; per-instance teardown
  // stays local in `runtime/instance-store.ts#removeInstance` until the
  // gateway forwards an instanceId.

  function forceProviderConfigured(providerId: string) {
    if (providerRuntimeState.value[providerId]) {
      providerRuntimeState.value[providerId].isConfigured = true
      // Also cache the current config to prevent re-validation from overwriting
      const config = providerCredentials.value[providerId]
      if (config) {
        providerRuntimeState.value[providerId].validatedCredentialHash = JSON.stringify(config)
      }
    }
    addedProviders.value[providerId] = true
  }

  async function resetProviderSettings() {
    providerCredentials.value = {}
    addedProviders.value = {}
    providerRuntimeState.value = {}
  }

  /**
   * Daemon-first dispose (V-04 `providers.dispose_instance`): the daemon
   * releases daemon-native handles (kokoro-local) and honestly reports
   * `loaded: false` for client-side adapters — local renderer-side disposal
   * below always runs, so a daemon miss never skips the cache eviction.
   */
  async function disposeProviderInstanceWithDaemon(providerKey: string): Promise<void> {
    if (daemon.daemonAvailable()) {
      try {
        await daemon.disposeInstance(providerKey)
      }
      catch {
        // Daemon unreachable: local disposal below still runs.
      }
    }
    await deps.disposeProviderInstance(providerKey)
  }

  // ----------------------------------------------------------------------------------
  // Credential cache → instance disposal watcher
  // ----------------------------------------------------------------------------------

  const previousCredentialHashes = ref<Record<string, string>>({})

  /**
   * Watch for credential changes and dispose the affected provider instance
   * so the new credentials take effect on the next `getProviderInstance()`.
   *
   * NOTICE: this watcher deliberately does **not** auto-refetch models. Model
   * listing is lazy — `fetchModelsForProvider` runs only when a settings page
   * or inference call explicitly requests it (see
   * `runtime/models.ts#fetchModelsForProvider`).
   */
  function registerCredentialWatch() {
    return watch(providerCredentials, (newCreds) => {
      const affected = new Set<string>()

      for (const providerId in newCreds) {
        const currentHash = JSON.stringify(newCreds[providerId])
        if (currentHash !== previousCredentialHashes.value[providerId])
          affected.add(providerId)
        previousCredentialHashes.value[providerId] = currentHash
      }

      // Deletions never show up in `newCreds`, so diff against the previous
      // snapshot: otherwise a deleted provider keeps its cached client alive.
      // Stale entries are pruned so a later re-add still looks like a change.
      for (const providerId in previousCredentialHashes.value) {
        if (!(providerId in newCreds)) {
          affected.add(providerId)
          delete previousCredentialHashes.value[providerId]
        }
      }

      for (const providerId of affected) {
        // Since credentials changed, dispose the cached instance so new creds take effect.
        void disposeProviderInstanceWithDaemon(providerId)
      }
    }, { deep: true, immediate: true })
  }

  return {
    initializeProvider,
    deleteProvider,
    forceProviderConfigured,
    resetProviderSettings,
    previousCredentialHashes,
    registerCredentialWatch,
    disposeProviderInstanceWithDaemon,
  }
}
