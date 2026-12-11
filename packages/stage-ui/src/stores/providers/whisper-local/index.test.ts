import { describe, expect, it, vi } from 'vitest'

import type { WhisperDaemonDeps } from './index'

import { createWhisperLocalTranscriptionProvider, transcribeViaDaemon } from './index'

type DaemonRequest = NonNullable<WhisperDaemonDeps['daemonRequest']>

function wavBytes(): Uint8Array<ArrayBuffer> {
  const header = new Uint8Array(new ArrayBuffer(44))
  const view = new DataView(header.buffer)
  const enc = new TextEncoder()
  header.set(enc.encode('RIFF'), 0)
  view.setUint32(4, 36, true)
  header.set(enc.encode('WAVE'), 8)
  header.set(enc.encode('fmt '), 12)
  view.setUint32(16, 16, true)
  view.setUint16(20, 1, true)
  view.setUint16(22, 1, true)
  view.setUint32(24, 16000, true)
  header.set(enc.encode('data'), 36)
  view.setUint32(40, 0, true)
  return header
}

describe('transcribeViaDaemon (stt.transcribe one-shot)', () => {
  it('skips the daemon when unavailable', async () => {
    const request = vi.fn(() => Promise.resolve({ text: 'hi' }))
    // vi.fn generic inference vs the deps signature: unchecked cast at the test seam.
    const daemonRequest = request as unknown as DaemonRequest
    const text = await transcribeViaDaemon(new Blob([wavBytes()]), 'en', {
      daemonRequest,
      hasDaemon: () => false,
    })
    expect(text).toBeUndefined()
    expect(request).not.toHaveBeenCalled()
  })

  it('sends WAV base64 + sample_rate + language and returns text', async () => {
    const request = vi.fn(() => Promise.resolve({ text: 'hello daemon' }))
    const daemonRequest = request as unknown as DaemonRequest
    const text = await transcribeViaDaemon(new Blob([wavBytes()], { type: 'audio/wav' }), 'ja', {
      daemonRequest,
      hasDaemon: () => true,
    })
    expect(text).toBe('hello daemon')
    expect(request).toHaveBeenCalledTimes(1)
    const [action, payload] = (request.mock.calls as unknown as [[string, Record<string, unknown>]])[0]
    expect(action).toBe('stt.transcribe')
    expect(payload.sample_rate).toBe(16000)
    expect(payload.language).toBe('ja')
    expect(typeof payload.audio).toBe('string')
    const decoded = Uint8Array.from(atob(payload.audio as string), c => c.charCodeAt(0))
    expect(decoded[0]).toBe(0x52) // R
    expect(decoded[8]).toBe(0x57) // W
  })

  it('returns undefined on daemon error (fallback contract)', async () => {
    const daemonRequest = (() => Promise.reject(new Error('down'))) as unknown as DaemonRequest
    const text = await transcribeViaDaemon(new Blob([wavBytes()]), 'en', {
      daemonRequest,
      hasDaemon: () => true,
    })
    expect(text).toBeUndefined()
  })

  it('returns undefined on malformed reply', async () => {
    const daemonRequest = (() => Promise.resolve({ nope: 1 })) as unknown as DaemonRequest
    const text = await transcribeViaDaemon(new Blob([wavBytes()]), 'en', {
      daemonRequest,
      hasDaemon: () => true,
    })
    expect(text).toBeUndefined()
  })
})

describe('createWhisperLocalTranscriptionProvider daemon leg', () => {
  it('prefers the daemon transcript without touching the local worker', async () => {
    const request = vi.fn(() => Promise.resolve({ text: 'from daemon' }))
    const daemonRequest = request as unknown as DaemonRequest
    const provider = createWhisperLocalTranscriptionProvider({
      daemon: { daemonRequest, hasDaemon: () => true },
    })
    const t = provider.transcription('model-x')
    if (!t.fetch)
      throw new Error('provider missing fetch')
    const fd = new FormData()
    fd.append('file', new Blob([wavBytes()], { type: 'audio/wav' }))
    fd.append('language', 'en')
    const res = await t.fetch(new URL('http://whisper-local/v1/audio/transcriptions'), { body: fd })
    expect(res.status).toBe(200)
    expect(await res.json()).toEqual({ text: 'from daemon' })
    expect(request).toHaveBeenCalledTimes(1)
  })

  it('falls back to local provider on daemon error', async () => {
    const request = vi.fn(() => Promise.reject(new Error('down')))
    const daemonRequest = request as unknown as DaemonRequest
    const provider = createWhisperLocalTranscriptionProvider({
      daemon: { daemonRequest, hasDaemon: () => true },
    })
    const t = provider.transcription('model-x')
    if (!t.fetch)
      throw new Error('provider missing fetch')
    const fd = new FormData()
    fd.append('file', new Blob([wavBytes()], { type: 'audio/wav' }))
    // Local decode fails in node (no AudioContext) — that rejection proves
    // the fallback path was taken after the daemon leg missed.
    await expect(t.fetch(new URL('http://whisper-local/v1/audio/transcriptions'), { body: fd })).rejects.toBeTruthy()
    expect(request).toHaveBeenCalledTimes(1)
  })
})
