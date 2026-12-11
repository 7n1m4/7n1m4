import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import { useHearingSpeechInputPipeline } from './hearing-speech-input-pipeline'

// --- seams (vi.mock hoisted; factories reference vi.hoisted state) ---
const seams = vi.hoisted(() => ({
  activeProvider: { value: 'whisper-local' },
  activeModel: { value: 'whisper-model-x' },
  getProviderInstance: vi.fn(),
  transcription: vi.fn(),
  isTranscribing: false,
  daemon: vi.fn(),
}))

vi.mock('../providers/whisper-local', () => ({
  transcribeViaDaemon: (...args: unknown[]) => seams.daemon(...args),
}))

vi.mock('../providers', () => ({
  useProvidersStore: () => ({
    getProviderInstance: (...args: unknown[]) => seams.getProviderInstance(...args),
    getTranscriptionFeatures: () => ({ supportsStreamInput: false }),
  }),
}))

vi.mock('./hearing-store', () => ({
  useHearingStore: () => ({
    // storeToRefs needs refs for these two; isTranscribing is a plain flag the
    // pipeline reads/writes directly.
    activeTranscriptionProvider: ref(seams.activeProvider.value),
    activeTranscriptionModel: ref(seams.activeModel.value),
    get isTranscribing() {
      return seams.isTranscribing
    },
    set isTranscribing(v: boolean) {
      seams.isTranscribing = v
    },
    transcription: (...args: unknown[]) => seams.transcription(...args),
  }),
}))

vi.mock('./live-session', () => ({
  useLiveSessionStore: () => ({
    isActive: false,
    activeInputSource: 'mic',
    outputMode: undefined,
  }),
}))

function recording(): Blob {
  return new Blob([new Uint8Array([1, 2, 3])], { type: 'audio/wav' })
}

describe('transcribeForRecording daemon leg', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    seams.activeProvider.value = 'whisper-local'
    seams.activeModel.value = 'whisper-model-x'
    seams.isTranscribing = false
    seams.daemon.mockReset()
    seams.getProviderInstance.mockReset()
    seams.getProviderInstance.mockResolvedValue({ transcription: () => ({}) })
    seams.transcription.mockReset()
    seams.transcription.mockResolvedValue({ mode: 'generate', text: 'local transcript' })
  })

  it('daemon-first: returns daemon text without instantiating the provider', async () => {
    seams.daemon.mockResolvedValue('hello from daemon')
    const pipeline = useHearingSpeechInputPipeline()
    const blob = recording()

    const text = await pipeline.transcribeForRecording(blob)

    expect(text).toBe('hello from daemon')
    expect(seams.daemon).toHaveBeenCalledTimes(1)
    expect(seams.daemon).toHaveBeenCalledWith(blob, 'en')
    expect(seams.getProviderInstance).not.toHaveBeenCalled()
    expect(seams.transcription).not.toHaveBeenCalled()
    expect(pipeline.error).toBeUndefined()
    expect(seams.isTranscribing).toBe(false)
  })

  it('falls back to the provider path when the daemon returns undefined', async () => {
    seams.daemon.mockResolvedValue(undefined)
    const pipeline = useHearingSpeechInputPipeline()

    const text = await pipeline.transcribeForRecording(recording(), { model: 'm-x' })

    expect(text).toBe('local transcript')
    expect(seams.daemon).toHaveBeenCalledTimes(1)
    expect(seams.getProviderInstance).toHaveBeenCalledWith('whisper-local')
    expect(seams.transcription).toHaveBeenCalledTimes(1)
    const [providerId, , model, file] = seams.transcription.mock.calls[0] as unknown[]
    expect(providerId).toBe('whisper-local')
    expect(model).toBe('m-x')
    expect(file).toBeInstanceOf(File)
    expect((file as File).type).toBe('audio/wav')
  })

  it('non-whisper providers keep their path and never call the daemon', async () => {
    seams.activeProvider.value = 'deepgram-transcription'
    const pipeline = useHearingSpeechInputPipeline()

    const text = await pipeline.transcribeForRecording(recording())

    expect(text).toBe('local transcript')
    expect(seams.daemon).not.toHaveBeenCalled()
    expect(seams.getProviderInstance).toHaveBeenCalledWith('deepgram-transcription')
    expect(seams.transcription).toHaveBeenCalledTimes(1)
  })
})
