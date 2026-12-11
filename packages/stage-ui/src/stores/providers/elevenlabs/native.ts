import type { SpeechProviderWithExtraOptions } from '@xsai-ext/providers/utils'
import type { UnElevenLabsOptions } from 'unspeech'

export interface NativeElevenLabsOptions {
  voiceSettings?: UnElevenLabsOptions['voiceSettings']
}

/**
 * Creates a native ElevenLabs speech provider that bypasses unspeech / OpenAI format standards.
 *
 * xsai's `generateSpeech` strictly assumes OpenAI's `/v1/audio/speech` JSON payload shape.
 * However, the native ElevenLabs API requires:
 * 1. `{voice_id}` in the URL instead of the JSON body.
 * 2. `text` instead of `input`, and `model_id` instead of `model`.
 * 3. Proprietary `voice_settings` for tuning.
 *
 * To bridge this without a custom proxy server, we must intercept the payload via a custom `fetch`.
 */

// Daemon synthesis (native handler exists): `speech.synthesize` admits
// `elevenlabs` (alias `elevenlabs-native` -> `elevenlabs`) and the
// daemon's ElevenLabs client is a faithful port of this factory (voice
// in the URL path, `text`, `model_id`, `voice_settings`). The seam
// (`composables/daemon-speech.ts`) forwards provider `voiceSettings`
// as daemon `extra`, plus `supportsSSML` for SSML-wrapped input (per
// the registry `supportsSSML` capability), on the elevenlabs path
// only. This factory stays the offline fallback when no daemon
// answers or the provider is not admitted; its custom fetch intercept
// below is behavior-identical in that case. The daemon-first catalog
// leg lives in `./list-models.ts`.
export function createNativeElevenLabsProvider(
  apiKey: string,
  baseUrl: string,
  baseVoiceSettings?: UnElevenLabsOptions['voiceSettings'],
): SpeechProviderWithExtraOptions<string, NativeElevenLabsOptions> {
  const normalizedBaseUrl = baseUrl.trim().replace(/\/$/, '')

  return {
    speech: (model: string, options?: NativeElevenLabsOptions) => {
      const nativeFetch: typeof globalThis.fetch = async (_url, init) => {
        const body = JSON.parse((init?.body as string) || '{}') as {
          input?: string
          voice?: string
          model?: string
        }

        const voiceId = encodeURIComponent(body.voice ?? '')
        const text = body.input ?? ''
        const modelId = model.replace(/^elevenlabs\//, '')

        // Priority: per-request options > provider-level config > hardcoded defaults
        const voiceSettings = options?.voiceSettings ?? baseVoiceSettings ?? { similarityBoost: 0.75, stability: 0.5 }

        return globalThis.fetch(`${normalizedBaseUrl}/text-to-speech/${voiceId}`, {
          method: 'POST',
          headers: {
            'xi-api-key': apiKey,
            'content-type': 'application/json',
            'accept': 'audio/mpeg',
          },
          body: JSON.stringify({
            text,
            model_id: modelId,
            voice_settings: {
              stability: voiceSettings.stability ?? 0.5,
              similarity_boost: voiceSettings.similarityBoost ?? 0.75,
              style: voiceSettings.style,
              use_speaker_boost: voiceSettings.useSpeakerBoost,
            },
          }),
        })
      }

      return {
        apiKey,
        baseURL: normalizedBaseUrl,
        model: `elevenlabs/${model}`,
        fetch: nativeFetch,
      }
    },
  }
}
