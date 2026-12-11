import type { ComposerTranslation } from 'vue-i18n'

import type { ProviderDefinition } from '../../libs/providers/types'
import type { ProviderValidationPlan } from '../../libs/providers/validators/run'
import type { ProviderMetadata } from './types'

import { merge } from '@moeru/std'
import { listModels } from '@xsai/model'

import { isModelProvider } from '../../libs/providers/types'
import { getValidatorsOfProvider, validateProvider, validateProviderManual } from '../../libs/providers/validators/run'
import { createDaemonProviders, stripSecretConfigKeys } from './runtime/daemon-providers'

/** Injectable daemon seam for definition-time discovery (V-02 unsaved `providers.models`). */
export interface ConverterDaemonDeps {
  daemonRequest?: NonNullable<Parameters<typeof createDaemonProviders>[0]>['daemonRequest']
  hasDaemon?: NonNullable<Parameters<typeof createDaemonProviders>[0]>['hasDaemon']
}

// NOTICE: `providers.models` is daemon-first behind the untouched local
// `listModels` fallback (same contract as `runtime/models.ts`). The daemon
// reply is id/ownedBy-only today, so daemon rows map via
// `mapModelsToMetadataModels` with only `id`/`ownedBy` populated. Any
// daemon miss (unknown definition, gated, unreachable) falls through.
function withDaemonModels(daemon: ReturnType<typeof createDaemonProviders>, providerId: string, config: Record<string, unknown>, local: () => Promise<unknown[]>): Promise<unknown[]> {
  if (!daemon.daemonAvailable())
    return local()
  return daemon.listModels({ definitionId: providerId, config: stripSecretConfigKeys(config) })
    .then((daemonModels) => {
      if (!daemonModels || daemonModels.length === 0)
        return local()
      return mapModelsToMetadataModels(providerId, daemonModels.map(m => ({
        id: m.id,
        name: m.name ?? undefined,
        description: m.description ?? undefined,
        context_length: m.contextLength ?? undefined,
        capabilities: m.capabilities,
        ...(m.ownedBy ? { ownedBy: m.ownedBy } : {}),
      })))
    })
    .catch(() => local())
}

let defaultDaemon: ReturnType<typeof createDaemonProviders> | undefined
function getDefaultDaemon() {
  defaultDaemon ??= createDaemonProviders()
  return defaultDaemon
}

function getCategoryFromTasks(tasks: string[]): ProviderMetadata['category'] {
  if (tasks.some(task => ['speech-to-text', 'automatic-speech-recognition', 'asr', 'stt'].includes(task.toLowerCase()))) {
    return 'transcription'
  }
  if (tasks.some(task => ['text-to-speech', 'speech', 'tts'].includes(task.toLowerCase()))) {
    return 'speech'
  }
  if (tasks.some(task => ['embed', 'embedding'].includes(task.toLowerCase()))) {
    return 'embed'
  }
  if (tasks.some(task => ['vision', 'image-to-text'].includes(task.toLowerCase()))) {
    return 'vision'
  }
  if (tasks.some(task => ['system1', 'system_one', 'system-one'].includes(task.toLowerCase()))) {
    return 'system1'
  }

  return 'chat'
}

function resolveEffectiveConfig(
  schemaDefaults: Record<string, unknown>,
  fallbackDefaults: (() => Record<string, unknown>) | undefined,
  config: unknown,
): Record<string, unknown> {
  const defaults = Object.keys(schemaDefaults).length > 0
    ? schemaDefaults
    : (fallbackDefaults?.() || {})
  const raw = (config && typeof config === 'object') ? (config as Record<string, unknown>) : {}
  const merged = merge(defaults, raw) as Record<string, unknown>
  if (typeof merged.baseUrl === 'string' && !merged.baseUrl.trim() && typeof defaults.baseUrl === 'string' && defaults.baseUrl.trim()) {
    merged.baseUrl = defaults.baseUrl
  }
  return merged
}

function extractSchemaDefaults(definition: ProviderDefinition<any>, t: ComposerTranslation) {
  const defaults: Record<string, unknown> = {}

  try {
    const schema = definition.createProviderConfig({ t }) as any
    const shape = schema?.shape

    // Zod object-level parsing fails when required fields (for example apiKey) are missing.
    // Extract each field default individually to preserve default base URLs.
    if (shape && typeof shape === 'object') {
      for (const [key, fieldSchema] of Object.entries(shape)) {
        const parsedField = (fieldSchema as any)?.safeParse?.(undefined)
        if (parsedField?.success) {
          defaults[key] = parsedField.data
        }
      }
    }

    const parsed = schema?.safeParse?.({})
    if (parsed?.success && typeof parsed.data === 'object' && parsed.data !== null) {
      Object.assign(defaults, parsed.data as Record<string, unknown>)
    }
  }
  catch {
  }

  return defaults
}

function buildConfigValidationResult(plan: ProviderValidationPlan) {
  const invalidSteps = plan.steps.filter(step => step.kind === 'config' && step.status === 'invalid')
  if (invalidSteps.length === 0) {
    return {
      errors: [],
      reason: '',
      valid: true,
    }
  }

  const reasons = invalidSteps.map(step => step.reason).filter(Boolean)
  return {
    errors: invalidSteps.map(step => new Error(step.reason || `${step.id} is invalid`)),
    reason: reasons.join('; '),
    valid: false,
  }
}

function mapModelsToMetadataModels(providerId: string, models: any[]) {
  return models.map((model: any) => {
    const capabilities: string[] = Array.isArray(model.capabilities) ? [...model.capabilities] : []

    // Strict VLM detection based on explicit modalities (OpenRouter/Standard format)
    const inputModalities = model.input_modalities || model.architecture?.input_modalities || []
    const outputModalities = model.output_modalities || model.architecture?.output_modalities || []

    const hasVisionModality = model.architecture?.modality?.includes('image')
      || (inputModalities.includes('image') && outputModalities.includes('text'))

    const idLower = (model.id || '').toLowerCase()
    const nameLower = (model.name || model.display_name || '').toLowerCase()
    const matchesVisionPattern = /vision|image|\bvl\b|-vl|_vl|omni|\b4o\b|\b4\.5\b|pixtral|llava|internvl|florence|moondream|cogvlm|minicpm|gemini-1\.5|gemini-2|gemini-3|claude-3|claude-4/i.test(`${idLower} ${nameLower}`)

    const hasExplicitVisionCapability = Array.isArray(model.capabilities)
      ? model.capabilities.includes('vision')
      : model.capabilities?.vision === true

    const isVision = hasVisionModality || hasExplicitVisionCapability || matchesVisionPattern

    if (typeof localStorage !== 'undefined' && localStorage.getItem('airi:debug') === '1') {
      // NOTICE: `console.info` (not `console.log`) because eslint's no-console
      // only allows warn/error/info. Gated behind the debug opt-in flag.
      console.info(`[VLM Check] ${model.id}: input=[${inputModalities.join(', ')}] output=[${outputModalities.join(', ')}] modality=${model.architecture?.modality} isVision=${isVision}`)
    }

    if (isVision && !capabilities.includes('vision')) {
      capabilities.push('vision')
    }

    return {
      id: model.id,
      name: model.name || model.display_name || model.id,
      provider: providerId,
      description: model.description || '',
      contextLength: model.context_length || model.contextLength || 0,
      capabilities,
      deprecated: false,
    }
  })
}

function appendUniqueReason(reasons: string[], next: string) {
  if (!next)
    return
  if (!reasons.includes(next))
    reasons.push(next)
}

export function convertProviderDefinitionToMetadata(
  definition: ProviderDefinition<any>,
  t: ComposerTranslation,
  options: {
    fallbackDefaultOptions?: ProviderMetadata['defaultOptions']
    daemonDeps?: ConverterDaemonDeps
  } = {},
): ProviderMetadata {
  const daemon = options.daemonDeps ? createDaemonProviders(options.daemonDeps) : getDefaultDaemon()
  const keyExtractor = (input: string): string => input
  const category = getCategoryFromTasks(definition.tasks)
  const schemaDefaults = extractSchemaDefaults(definition, t)
  const allValidators = (definition.validators?.validateProvider || []).map(creator => creator({ t }))
  const hasManualValidators = allValidators.some(v => v.manualOnly)

  const business = definition.business?.({ t })
  const pricing = business?.pricing
  const deployment = business?.deployment
  const beginnerRecommended = business?.beginnerRecommended
  const consoleUrl = business?.consoleUrl

  return {
    id: definition.id,
    order: definition.order,
    category,
    tasks: definition.tasks,
    nameKey: definition.nameLocalize({ t: keyExtractor }),
    name: definition.name,
    descriptionKey: definition.descriptionLocalize({ t: keyExtractor }),
    description: definition.description,
    icon: definition.icon,
    iconColor: definition.iconColor,
    iconImage: definition.iconImage,
    isAvailableBy: definition.isAvailableBy,
    pricing,
    deployment,
    requiresCredentials: definition.requiresCredentials ?? (deployment === 'local' ? false : undefined),
    beginnerRecommended,
    consoleUrl,
    defaultOptions: () => {
      if (Object.keys(schemaDefaults).length > 0) {
        return { ...schemaDefaults }
      }

      return options.fallbackDefaultOptions?.() || {}
    },
    createProvider: async (config) => {
      const effectiveConfig = resolveEffectiveConfig(schemaDefaults, options.fallbackDefaultOptions, config)
      return await definition.createProvider(effectiveConfig as any) as any
    },
    capabilities: {
      // Daemon-first leg wraps both local branches (see `withDaemonModels`
      // note above); the local bodies are the untouched fallback.
      listModels: async (config) => {
        const effectiveConfig = resolveEffectiveConfig(schemaDefaults, options.fallbackDefaultOptions, config)
        const local = async (): Promise<any[]> => {
          const provider = await definition.createProvider(effectiveConfig as any)
          try {
            if (definition.extraMethods?.listModels) {
              const models = await definition.extraMethods!.listModels!(effectiveConfig as any, provider)
              return mapModelsToMetadataModels(definition.id, models as any[])
            }
            if (isModelProvider(provider)) {
              const models = await listModels(provider.model())
              return mapModelsToMetadataModels(definition.id, models as any[])
            }
            const baseUrl = typeof effectiveConfig.baseUrl === 'string' ? effectiveConfig.baseUrl.trim() : ''
            const apiKey = typeof effectiveConfig.apiKey === 'string' ? effectiveConfig.apiKey.trim() : ''
            if (!baseUrl)
              return []
            const models = await listModels({
              baseURL: baseUrl,
              ...(apiKey ? { apiKey } : {}),
            })
            return mapModelsToMetadataModels(definition.id, models as any[])
          }
          catch (error) {
            if (definition.extraMethods?.listModels)
              throw error
            return []
          }
          finally {
            await (provider as { dispose?: () => Promise<void> | void }).dispose?.()
          }
        }
        const models = await withDaemonModels(daemon, definition.id, effectiveConfig, local)
        return models as any
      },
      listVoices: definition.extraMethods?.listVoices
        ? async (config) => {
          const effectiveConfig = resolveEffectiveConfig(schemaDefaults, options.fallbackDefaultOptions, config)
          const provider = await definition.createProvider(effectiveConfig as any)
          try {
            return await definition.extraMethods!.listVoices!(effectiveConfig as any, provider)
          }
          finally {
            await (provider as { dispose?: () => Promise<void> | void }).dispose?.()
          }
        }
        : undefined,
      loadModel: definition.extraMethods?.loadModel
        ? async (config, hooks) => {
          const effectiveConfig = resolveEffectiveConfig(schemaDefaults, options.fallbackDefaultOptions, config)
          const provider = await definition.createProvider(effectiveConfig as any)
          try {
            await definition.extraMethods!.loadModel!(effectiveConfig as any, provider, hooks)
          }
          finally {
            await (provider as { dispose?: () => Promise<void> | void }).dispose?.()
          }
        }
        : undefined,
    },
    validators: {
      validateProviderConfig: async (config) => {
        const plan = getValidatorsOfProvider({
          definition,
          config,
          schemaDefaults,
          contextOptions: { t },
        })

        // Run full validation pipeline (config + provider validators) only when required.
        // This preserves strict config checks while avoiding unnecessary network checks.
        if (plan.shouldValidate) {
          await validateProvider(plan, { t })
          const invalidSteps = plan.steps.filter(step => step.status === 'invalid')
          if (invalidSteps.length === 0) {
            return {
              errors: [],
              reason: '',
              valid: true,
            }
          }

          const reasons = invalidSteps.map(step => step.reason).filter(Boolean)
          const hasMissingBaseUrlError = reasons.some(reason => reason.includes('Base URL is required'))
          const defaultBaseUrl = typeof schemaDefaults.baseUrl === 'string' ? schemaDefaults.baseUrl.trim() : ''
          if (hasMissingBaseUrlError && defaultBaseUrl) {
            appendUniqueReason(reasons, `Default to ${defaultBaseUrl}.`)
          }

          const connectivityFailed = invalidSteps.some(step => step.id === 'openai-compatible:check-connectivity')
          if (connectivityFailed) {
            const troubleshooting = definition.business?.({ t })?.troubleshooting?.validators?.openaiCompatibleCheckConnectivity?.content || ''
            if (troubleshooting) {
              appendUniqueReason(reasons, troubleshooting)
            }
          }

          return {
            errors: invalidSteps.map(step => new Error(step.reason || `${step.id} is invalid`)),
            reason: reasons.join('; '),
            valid: false,
          }
        }

        await validateProvider(plan, { t })
        return buildConfigValidationResult(plan)
      },
      runManualValidation: hasManualValidators
        ? async (config) => {
          const plan = getValidatorsOfProvider({
            definition,
            config,
            schemaDefaults,
            contextOptions: { t },
          })

          const steps = await validateProviderManual(plan, { t })
          const invalidSteps = steps.filter(step => step.status === 'invalid')
          if (invalidSteps.length === 0) {
            return {
              errors: [],
              reason: '',
              valid: true,
            }
          }

          const reasons = invalidSteps.map(step => step.reason).filter(Boolean)
          return {
            errors: invalidSteps.map(step => new Error(step.reason || `${step.id} is invalid`)),
            reason: reasons.join('; '),
            valid: false,
          }
        }
        : undefined,
    },
    transcriptionFeatures: definition.capabilities?.transcription
      ? {
          supportsGenerate: definition.capabilities.transcription.generateOutput,
          supportsStreamOutput: definition.capabilities.transcription.streamOutput,
          supportsStreamInput: definition.capabilities.transcription.streamInput,
        }
      : undefined,
  }
}

export function convertProviderDefinitionsToMetadata(
  definitions: ProviderDefinition<any>[],
  t: ComposerTranslation,
  currentMetadata: Record<string, ProviderMetadata>,
) {
  const translated: Record<string, ProviderMetadata> = {}

  for (const definition of definitions) {
    translated[definition.id] = convertProviderDefinitionToMetadata(definition, t, {
      fallbackDefaultOptions: currentMetadata[definition.id]?.defaultOptions,
    })
  }

  return translated
}

/**
 * Map one daemon `providers.registry` row onto the local metadata fields the
 * pure-read surfaces render (id/category/label-base). Daemon rows are
 * definition-only (chat/speech/transcription, no configured flag, no
 * secrets): they carry no `createProvider`/`capabilities`/`validators`
 * factory, so a daemon-only id can never become a live `ProviderMetadata`
 * entry. Callers overlay these fields onto the sync-registry entry for the
 * same id instead (daemon wins where it speaks; local fills the rest).
 */
export function convertRegistryRowToMetadata(row: {
  id?: unknown
  label?: unknown
  category?: unknown
  baseUrl?: unknown
  defaultModel?: unknown
  deployment?: unknown
  pricing?: unknown
}): { id: string, category: ProviderMetadata['category'], name?: string, baseUrl?: string, defaultModel?: string, deployment?: 'local' | 'cloud', pricing?: 'free' | 'paid' } | null {
  if (!row || typeof row.id !== 'string' || row.id.length === 0)
    return null
  const category = row.category === 'speech' || row.category === 'transcription' || row.category === 'vision' || row.category === 'embed' || row.category === 'system1'
    ? row.category
    : 'chat'
  const out: { id: string, category: ProviderMetadata['category'], name?: string, baseUrl?: string, defaultModel?: string, deployment?: 'local' | 'cloud', pricing?: 'free' | 'paid' } = {
    id: row.id,
    category,
  }
  if (typeof row.label === 'string' && row.label.length > 0)
    out.name = row.label
  if (typeof row.baseUrl === 'string' && row.baseUrl.length > 0)
    out.baseUrl = row.baseUrl
  if (typeof row.defaultModel === 'string' && row.defaultModel.length > 0)
    out.defaultModel = row.defaultModel
  // R-053: registry rows stay definition-only — no *new* registry fields are
  // invented here, but when a row does carry the closed `deployment`/`pricing`
  // enums they map through, so the overlay never degrades them; unknown values
  // are dropped (fail-closed gates keep their local rows).
  if (row.deployment === 'local' || row.deployment === 'cloud')
    out.deployment = row.deployment
  if (row.pricing === 'free' || row.pricing === 'paid')
    out.pricing = row.pricing
  return out
}

/**
 * Overlay daemon `providers.registry` rows onto sync-registry metadata.
 * Daemon-first with local fallback: when no daemon answers (stage-web,
 * daemon-down, malformed rows) this returns `metadata` untouched, and a
 * daemon miss never fails a local read (same contract as
 * `withDaemonModels` above). Only ids present in BOTH surfaces are
 * overlaid; daemon-only definitions stay picker-only (no local factory).
 */
export async function applyDaemonRegistryFeed(
  metadata: Record<string, ProviderMetadata>,
  deps?: ConverterDaemonDeps,
): Promise<Record<string, ProviderMetadata>> {
  const daemon = deps ? createDaemonProviders(deps) : getDefaultDaemon()
  if (!daemon.daemonAvailable())
    return metadata
  try {
    const reply = await daemon.getRegistry()
    const rows = reply?.providers
    if (!Array.isArray(rows))
      return metadata
    const next = { ...metadata }
    for (const raw of rows) {
      const mapped = convertRegistryRowToMetadata(raw as Record<string, unknown>)
      if (!mapped)
        continue
      const existing = next[mapped.id]
      if (!existing)
        continue
      const overlaid: ProviderMetadata = {
        ...existing,
        category: mapped.category,
        ...(mapped.name ? { name: mapped.name } : {}),
        ...(mapped.deployment ? { deployment: mapped.deployment } : {}),
        ...(mapped.pricing ? { pricing: mapped.pricing } : {}),
      }
      if (mapped.baseUrl && !existing.defaultOptions?.().baseUrl) {
        const defaults = existing.defaultOptions?.() ?? {}
        overlaid.defaultOptions = () => ({ ...defaults, baseUrl: mapped.baseUrl })
      }
      next[mapped.id] = overlaid
    }
    return next
  }
  catch {
    return metadata
  }
}
