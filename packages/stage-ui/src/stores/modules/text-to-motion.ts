import type { ChatProvider } from '@xsai-ext/providers/utils'

import type { VRMAMotionSpec } from '../../utils/vrmaSchema'

import { useStorage } from '@vueuse/core'
import { defineStore } from 'pinia'
import { computed, ref } from 'vue'

import { buildVRMA, VRMA_SYSTEM_PROMPT, VRMAMotionSpecSchema } from '../../utils'
import { useLLM } from '../llm'
import { useProvidersStore } from '../providers'
import { useConsciousnessStore } from './consciousness'

export type TextToMotionMode = 'procedural'

export interface MotionGenerationResult {
  buffer: Uint8Array
  fileName: string
  format: 'vrma' | 'vmd' | 'motion_json'
}

export interface ModelDownloadProgress {
  percentage: number
  file: string
  status: string
  isDownloading: boolean
}

export const useTextToMotionStore = defineStore('text-to-motion', () => {
  const mode = useStorage<TextToMotionMode>('airi:text-to-motion:mode', 'procedural')
  // NOTICE: legacy persisted 'flowmdm' coerces to procedural on read (R-059 engine drop).
  if ((mode.value as string) !== 'procedural')
    mode.value = 'procedural'

  const downloadProgress = ref<ModelDownloadProgress>({
    percentage: 0,
    file: '',
    status: '',
    isDownloading: false,
  })

  function setMode(newMode: TextToMotionMode) {
    // NOTICE: legacy 'flowmdm' selections coerce to procedural on write (R-059).
    mode.value = ((newMode as string) === 'flowmdm' ? 'procedural' : newMode) as TextToMotionMode
  }

  function isWebGPUSupported(): boolean {
    return typeof navigator !== 'undefined' && 'gpu' in navigator && !!navigator.gpu
  }

  const enabled = computed(() => true)
  const configured = computed(() => true)

  /**
   * Centralized Motion Generation Entry Point (procedural LLM route only;
   * FlowMDM engine dropped per R-059, legacy engine selections ignored).
   */
  async function generateMotion(
    prompt: string,
    options?: {
      format?: 'vrma' | 'vmd' | 'motion_json'
      outputLength?: number
      onLog?: (msg: string) => void
      /** Legacy engine selection; only 'procedural' remains (R-059). */
      engine?: TextToMotionMode
    },
  ): Promise<MotionGenerationResult> {
    const format = options?.format || 'vrma'
    if (format !== 'vrma') {
      throw new Error(`Unsupported motion export format "${format}". Currently only "vrma" is supported.`)
    }
    const log = options?.onLog || (() => {})

    // Procedural LLM Route
    log('Using Procedural LLM Motion Generator...')
    const consciousnessStore = useConsciousnessStore()
    const providersStore = useProvidersStore()
    const llmStore = useLLM()

    const providerId = consciousnessStore.activeProvider
    const model = consciousnessStore.activeModel

    if (!providerId || !model) {
      throw new Error('No active LLM provider or model is configured for procedural motion generation.')
    }

    const provider = await providersStore.getProviderInstance<ChatProvider>(providerId)
    if (!provider) {
      throw new Error(`Failed to resolve provider instance for "${providerId}".`)
    }

    log('Querying LLM for motion specification schema...')
    const messages = [
      { role: 'system' as const, content: VRMA_SYSTEM_PROMPT },
      { role: 'user' as const, content: `Create a motion animation for: ${prompt}` },
    ]

    const spec = await llmStore.generateObject<VRMAMotionSpec>(model, provider, {
      messages,
      schema: VRMAMotionSpecSchema,
      maxAttempts: 3,
    })

    log('Compiling motion spec to VRMA binary buffer...')
    const buffer = new Uint8Array(buildVRMA(spec))

    const fileName = `${spec.name || 'motion'}_${Date.now()}.${format}`
    log(`Procedural motion generated: ${fileName}`)

    return {
      buffer,
      fileName,
      format,
    }
  }

  /**
   * Download a motion generation result to disk via browser download prompt.
   */
  function downloadResultToDisk(result: MotionGenerationResult) {
    const blob = new Blob([result.buffer.buffer as ArrayBuffer], { type: 'model/gltf-binary' })
    const url = URL.createObjectURL(blob)
    const a = document.createElement('a')
    a.href = url
    a.download = result.fileName
    a.click()
    URL.revokeObjectURL(url)
  }

  /**
   * Save a motion generation result to the custom VRM animations library.
   * Accepts the addCustomAnimation function from useCustomVrmAnimationsStore
   * to avoid coupling stage-ui with stage-ui-three.
   */
  async function saveResultToLibrary(
    result: MotionGenerationResult,
    addCustomAnimation: (file: File) => Promise<string>,
  ): Promise<string> {
    const file = new File(
      [result.buffer.buffer as ArrayBuffer],
      result.fileName,
      { type: 'model/gltf-binary' },
    )
    return addCustomAnimation(file)
  }

  return {
    mode,
    enabled,
    configured,
    downloadProgress,
    setMode,
    isWebGPUSupported,
    generateMotion,
    downloadResultToDisk,
    saveResultToLibrary,
  }
})
