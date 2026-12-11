import type { Tool } from '@xsai/shared-chat'

import type { ChatAssistantMessage, ChatStreamEventContext, StreamingAssistantMessage } from '../../types/chat'
import type { LatestTurnUsage } from './gemini-live-seams'
import type { LiveSessionFrameData } from '../../../../server-shared/src/types/generated/anima-channel'

import { debug } from '@proj-anima/stage-shared'
import { useBroadcastChannel, useLocalStorage } from '@vueuse/core'
import { nanoid } from 'nanoid'
import { defineStore } from 'pinia'
import { computed, reactive, ref, shallowRef, watch } from 'vue'
import { toast } from 'vue-sonner'

import { hasDaemon, resolveDaemonWebSocketUrl } from '../../composables/daemon-rpc'
import { useLlmmarkerParser } from '../../composables/llm-marker-parser'
import { createStreamingCategorizer } from '../../composables/response-categoriser'
import { useAudioContext } from '../audio'
import { useChatOrchestratorStore } from '../chat'
import { useChatSessionStore } from '../chat/session-store'
import { useProactivityStore } from '../proactivity'
import { useProvidersStore } from '../providers'
import { useAiriCardStore } from './airi-card'
import {
  buildLiveSetupMessage,
  checkToolRateLimit,
  decodePcm16Chunk,
  extractInferenceUsage,
  formatToolResponsePayload,
  GEMINI_LIVE_MODEL,
  GEMINI_LIVE_SAMPLE_RATE,
  GEMINI_LIVE_WS_BASE,

  MAX_TOOL_CALLS_PER_TURN,
  parseBridgeMarker,
  sanitizeTokenCount,
} from './gemini-live-seams'
import { useVisionStore } from './vision'

/*
 * Token usage metrics (source of truth)
 *
 * Persisted keys:
 *  - `settings/gemini/voice-tokens` (live Bidi session usage)
 *  - `settings/gemini/inference-tokens` (global lifetime inference, all providers)
 *  - `settings/gemini/inference-prompt-tokens`
 *  - `settings/gemini/inference-completion-tokens`
 *  - `settings/gemini/grounding`
 *  - `settings/gemini/output-mode`
 *  - `airi:live-session:latest-turn-usage`
 *  - `airi:usage-telemetry` BroadcastChannel
 *
 * NOTICE: the `gemini` namespace is historical — the counter aggregates all providers
 * (OpenAI, Anthropic, …). The proposed rename to `settings/usage/global-tokens` /
 * `settings/usage/live-tokens` is NOT applied. Read-migration snippet from the design doc:
 *
 * ```js
 * // On app load
 * if (localStorage.getItem('settings/gemini/inference-tokens')) {
 *   const globalTokens = localStorage.getItem('settings/gemini/inference-tokens')
 *   localStorage.setItem('settings/usage/global-tokens', globalTokens)
 *   // Mark as migrated to avoid duplicate
 *   localStorage.setItem('settings/gemini/_migrated', 'true')
 * }
 * ```
 *
 * `recordInferenceUsage()` (below) is the single writer and also records silent background
 * turns (heartbeats/NO_REPLY) because those tokens are billed.
 *
 * No active UI renders the lifetime total today; the deprecated "Gemini Island"/"Control
 * Island" components no longer exist.
 *
 * Display plan: chatbox toolbar "Lifetime" chip next to the "Session" context-width pill;
 * Control Strip stats button with popover (global/live tokens, estimated cost, mini daily
 * chart, reset action in the customizer). No Settings > Usage page in MVP.
 *
 * docs/design-token-usage-metrics.md is only an architecture pointer here.
 */
const MODEL = GEMINI_LIVE_MODEL
const LIVE_WS_BASE = GEMINI_LIVE_WS_BASE

export const useLiveSessionStore = defineStore('live-session', () => {
  const providersStore = useProvidersStore()
  const chatSession = useChatSessionStore()
  const chatOrchestrator = useChatOrchestratorStore()
  const proactivityStore = useProactivityStore()
  const airiCard = useAiriCardStore()

  const audioCtxStore = useAudioContext()

  const isActive = ref(false)
  const isConnecting = ref(false)
  const messages = ref<Array<{ role: 'user' | 'assistant', text: string }>>([])
  const lastTranscript = ref('')
  const voiceTokens = useLocalStorage('settings/gemini/voice-tokens', 0)
  const inferenceTokens = useLocalStorage('settings/gemini/inference-tokens', 0)
  const inferencePromptTokens = useLocalStorage('settings/gemini/inference-prompt-tokens', 0)
  const inferenceCompletionTokens = useLocalStorage('settings/gemini/inference-completion-tokens', 0)
  const latestTurnUsage = useLocalStorage<LatestTurnUsage | null>('airi:live-session:latest-turn-usage', null)
  const { post: postUsageTelemetry } = useBroadcastChannel<LatestTurnUsage, LatestTurnUsage>({ name: 'airi:usage-telemetry' })
  const totalTokens = computed(() => sanitizeTokenCount(voiceTokens.value) + sanitizeTokenCount(inferenceTokens.value))
  const voiceName = ref<'Leda' | 'Zephyr' | 'Achernar' | 'Algenib' | 'Fenrir'>('Leda')
  const isGroundingEnabled = useLocalStorage('settings/gemini/grounding', false)
  const outputMode = useLocalStorage<'gemini' | 'custom'>('settings/gemini/output-mode', 'gemini')
  const error = ref<string | null>(null)

  // Tracks whether the current conversation turn was initiated from the local
  // desktop microphone or from a Discord voice channel. This determines where
  // Gemini's audio response should be routed (local speakers vs Discord AudioPlayer).
  const activeInputSource = ref<'local' | 'discord'>('local')

  // Audio playback queue for Gemini native PCM audio
  // NOTICE: Gemini sends PCM16 at 24kHz in small chunks via inlineData.
  // We queue AudioBuffers and schedule them sequentially to prevent
  // gaps/clicks between chunks.
  let audioPlaybackTime = 0

  const socket = shallowRef<WebSocket | null>(null)

  // Daemon relay transport (preferred when a daemon is eligible): one
  // long-lived socket carries auth + event.subscribe + live_session.*
  // RPCs, mirroring composables/daemon-chat.ts. `daemonSessionId` is set
  // synchronously at start so frames arriving right after the connect
  // ack pass the filter; `daemonConnected` flips on the ack and gates
  // outbound sends.
  let daemonSocket: WebSocket | null = null
  let daemonSessionId: string | null = null
  let daemonConnected = false
  let daemonConnectTimer: ReturnType<typeof setTimeout> | undefined

  // Internal tracking for the current live session to calculate deltas
  let sessionTokenHighWaterMark = 0
  const activeAudioSources = new Set<AudioBufferSourceNode>()

  watch(isGroundingEnabled, (enabled) => {
    if (isActive.value && liveTransportOpen()) {
      debug(`[LiveSession] Grounding toggled to ${enabled}. Restarting connection...`)
      toast.info('Reconnecting Gemini Live to apply new Grounding settings...')

      // We must close the current socket because tools can only be provided
      // in the initial setup message of a Bidi session.
      stop()
      setTimeout(() => start(), 500)
    }
  })

  // Streaming State for hooking into the Chat Orchestrator's TTS
  let currentStreamingMessage: StreamingAssistantMessage | null = null
  let currentStreamContext: ChatStreamEventContext | null = null
  let currentCategoriser: ReturnType<typeof createStreamingCategorizer> | null = null
  let currentMarkerParser: ReturnType<typeof useLlmmarkerParser> | null = null
  let streamPosition = 0

  // Rate limiter: counts tool-call invocations within the current turn chain.
  // Resets on every new user utterance (voice or text).
  let toolCallCounter = 0

  // Cached resolved tools for the active session (resolved on connect, used for execution)
  let resolvedToolRegistry: Tool[] = []

  /**
   * Executes a single tool call from the Gemini Bidi stream.
   * Handles rate limiting, tool registry lookup, execution, and WebSocket response.
   * Called from BOTH wire format paths:
   *   1. Inline functionCall inside serverContent.modelTurn.parts[]
   *   2. Top-level response.toolCall.functionCalls[]
   */
  async function executeToolCall(
    call: { name: string, args?: Record<string, unknown>, id?: string },
    send: (payload: Record<string, unknown>) => boolean,
  ) {
    const { name, args, id: callId } = call
    debug(`[LiveSession] 🛠️ Tool call received: ${name}`, args)

    const rateCheck = checkToolRateLimit(toolCallCounter, MAX_TOOL_CALLS_PER_TURN, { callId, name })
    if (!rateCheck.allowed) {
      debug(`[LiveSession] ⚠️ Rate limit reached (${MAX_TOOL_CALLS_PER_TURN} calls). Skipping tool: ${name}`)
      if (rateCheck.rateLimitPayload) {
        send(rateCheck.rateLimitPayload)
      }
      return
    }

    toolCallCounter++

    try {
      // Resolve tools from the store's registry
      const allTools = await proactivityStore.resolveRegisteredTools()
      debug(`[LiveSession] 🔍 Searching registry for "${name}" among ${allTools.length} tools...`)

      const matchedTool = (allTools as Tool[]).find(t => t.function.name === name)

      if (!matchedTool) {
        debug(`[LiveSession] ❌ Tool not found in registry: ${name}`)
        send(formatToolResponsePayload(callId, name, new Error(`Tool "${name}" not found in registry.`)))
        return
      }

      // Add 'executing' slice to the chat UI and trigger toast
      debug(`[LiveSession] 🚀 Executing "${name}"...`)
      toast.info(`Executing tool: ${name}...`)

      if (currentStreamingMessage) {
        if (!currentStreamingMessage.slices)
          currentStreamingMessage.slices = []
        // TypeScript complains slice needs to be cast as any because types don't exactly align locally,
        // but ChatSlicesToolCall matches what we need for presentation layer here.
        ;(currentStreamingMessage.slices as any[]).push({
          type: 'tool-call',
          state: 'executing',
          toolCall: {
            toolName: name,
            args: JSON.stringify(args || {}),
            toolCallId: callId,
            toolCallType: 'function',
          },
        })
      }

      const result = await matchedTool.execute(
        args || {},
        {
          toolCallId: callId || nanoid(),
          messages: chatSession.messages as any,
          abortSignal: undefined as any,
        },
      )

      debug(`[LiveSession] ✅ Tool "${name}" result:`, result)
      toast.success(`Tool ${name} completed.`)

      // Send the tool response back through the WebSocket
      send(formatToolResponsePayload(callId, name, result))

      // Inscribe tool result into the streaming message for history and update the slice state
      if (currentStreamingMessage) {
        const resultString = typeof result === 'string' ? result : JSON.stringify(result)

        if (!currentStreamingMessage.tool_results)
          currentStreamingMessage.tool_results = []
        ;(currentStreamingMessage.tool_results as any[]).push({
          toolCallId: callId,
          toolName: name,
          result: resultString,
        })

        // Find the slice we just pushed and mark it 'done'
        const executingSlice = (currentStreamingMessage.slices as any[]).find(
          s => s.type === 'tool-call' && s.toolCall?.toolCallId === callId,
        )
        if (executingSlice) {
          executingSlice.state = 'done'
          executingSlice.result = resultString
        }
      }
    }
    catch (err) {
      console.error(`[LiveSession] ❌ Tool "${name}" execution failed:`, err)

      if (currentStreamingMessage) {
        const executingSlice = (currentStreamingMessage.slices as any[]).find(
          s => s.type === 'tool-call' && s.toolCall?.toolCallId === callId,
        )
        if (executingSlice) {
          executingSlice.state = 'error'
          executingSlice.result = err instanceof Error ? err.message : String(err)
        }
      }

      send(formatToolResponsePayload(callId, name, err instanceof Error ? err : new Error(String(err))))
    }
  }

  /**
   * Evaluates a special marker string to see if it qualifies as a bridged tool call.
   * If matched, it executes the tool and sends the result back to Gemini Bidi
   * to trigger a trajectory adjustment (follow-up response).
   */
  async function tryBridgeMarker(marker: string, send: (payload: Record<string, unknown>) => boolean): Promise<boolean> {
    const parsed = parseBridgeMarker(marker)
    if (!parsed)
      return false

    const { toolName, args } = parsed
    debug(`[LiveSession] 🌉 Bridging marker to tool call: ${toolName}`, args)

    // Execute via our standard Bidi-compatible tool runner
    // This handles UI slices, proactivity registry lookup, and result feedback.
    await executeToolCall({
      name: toolName,
      args: Object.keys(args).length > 0 ? args : undefined,
      id: `bridge-${nanoid()}`,
    }, send)

    return true
  }

  function getApiKey(): string {
    const creds = providersStore.getProviderConfig('google-generative-ai')
    const key = typeof creds?.apiKey === 'string' ? creds.apiKey.trim() : ''
    return key
  }

  function liveTransportOpen(): boolean {
    return socket.value?.readyState === WebSocket.OPEN
      || (daemonConnected && !!daemonSessionId && daemonSocket?.readyState === WebSocket.OPEN)
  }

  /**
   * Send one Bidi payload over the active transport: the direct socket, or
   * `live_session.send` over the daemon frame socket (message verbatim
   * JSON, per the relay contract). Returns whether it was handed off.
   */
  function sendLiveMessage(payload: Record<string, unknown>): boolean {
    if (socket.value?.readyState === WebSocket.OPEN) {
      socket.value.send(JSON.stringify(payload))
      return true
    }
    if (daemonConnected && daemonSessionId && daemonSocket?.readyState === WebSocket.OPEN) {
      daemonSocket.send(JSON.stringify({
        type: 'rpc',
        action: 'live_session.send',
        payload: { sessionId: daemonSessionId, message: JSON.stringify(payload) },
        id: `live_session.send-${Date.now()}-${Math.random().toString(36).slice(2)}`,
      }))
      return true
    }
    return false
  }

  function rpcErrorMessage(frame: Record<string, unknown>): string {
    const err = frame.error as { message?: unknown } | undefined
    return typeof err?.message === 'string' && err.message ? err.message : 'daemon live_session rpc failed'
  }

  /**
   * Handle one upstream Bidi frame. Shared verbatim by both transports:
   * the direct socket passes `ws.onmessage` data through, the daemon
   * relay passes `live_session.frame` payloads. `send` is the active
   * transport's outbound path (tool responses, history injection,
   * bridged markers).
   */
  async function handleLiveFrame(data: string, send: (payload: Record<string, unknown>) => boolean) {
    try {
      const response = JSON.parse(data)

      if (response.setupComplete) {
        debug('[LiveSession] Setup complete!')
        isActive.value = true
        isConnecting.value = false

        // 1. Inject historical turns FIRST (Gemini Live context restoration)
        const history = chatSession.messages.filter(m => m.role === 'user' || m.role === 'assistant')
        if (history.length > 0) {
          const rawTurns = history.map(m => ({
            role: m.role === 'assistant' ? 'model' : 'user',
            parts: [{ text: m.content || '' }],
          }))

          // Strict role alternation: merge consecutive turns of the same role
          const turns: typeof rawTurns = []
          for (const turn of rawTurns) {
            const last = turns[turns.length - 1]
            if (last && last.role === turn.role) {
              last.parts[0].text = `${last.parts[0].text}\n\n${turn.parts[0].text}`
            }
            else {
              turns.push(turn)
            }
          }

          send({
            clientContent: {
              turns,
              turnComplete: true,
            },
          })
          debug(`[LiveSession] Injected ${turns.length} historical turns into Bidi session (raw: ${rawTurns.length})`)
        }

      }

      if (response.serverContent) {
        const content = response.serverContent

        // Detect new turn start
        if ((content.modelTurn || content.outputTranscription) && !currentStreamingMessage) {
          const id = nanoid()
          currentStreamingMessage = reactive({
            role: 'assistant',
            content: '',
            slices: [],
            tool_results: [],
            createdAt: Date.now(),
            id,
          }) as StreamingAssistantMessage

          // Empty contexts so standard chat hooks don't break (T3-2b).
          currentStreamContext = {
            message: currentStreamingMessage,
            input: { type: 'input:text', data: { text: '' } },
            contexts: {},
            composedMessage: [],
          }

          currentCategoriser = createStreamingCategorizer('google-generative-ai')
          streamPosition = 0

          // Reset the audio playback timeline for a new turn
          audioPlaybackTime = 0

          // Capture the output mode at turn start so it's consistent for the whole turn
          const turnOutputMode = outputMode.value
          debug(`[LiveSession] New assistant turn started. Output Mode: ${turnOutputMode}`, {
            responseModalities: content.modelTurn ? 'AUDIO/TEXT' : 'TRANSCRIPTION_ONLY',
          })

          // NOTICE: The marker parser strips <|ACT:...|> special tokens BEFORE
          // the categorizer sees the text. This mirrors the real chat.ts pipeline:
          // raw text → useLlmmarkerParser → categorizer → TTS hooks.
          // Without this layer, ACT markers bleed directly into speech output.
          currentMarkerParser = useLlmmarkerParser({
            onLiteral: async (literalText) => {
              if (!currentStreamingMessage || !currentCategoriser || !currentStreamContext)
                return

              currentCategoriser.consume(literalText)
              const speechOnly = currentCategoriser.filterToSpeech(literalText, streamPosition)
              streamPosition += literalText.length

              // Update the in-memory streaming message content
              if (speechOnly) {
                currentStreamingMessage!.content = (currentStreamingMessage!.content as string) + speechOnly
                const lastSlice = (currentStreamingMessage as any).slices.at(-1)
                if (lastSlice?.type === 'text') {
                  lastSlice.text += speechOnly
                }
                else {
                  ;(currentStreamingMessage as any).slices.push({ type: 'text', text: speechOnly })
                }
              }

              if (turnOutputMode === 'custom' && (speechOnly.trim() || speechOnly.includes(' '))) {
                debug(`[LiveSession] Forwarding literal to Custom TTS: "${speechOnly}"`)
                await chatOrchestrator.emitTokenLiteralHooks(speechOnly, currentStreamContext!)
              }
              else if (turnOutputMode === 'gemini') {
                // Mute the Custom TTS, but we MUST emit at least one zero-length literal
                // to the orchestrator to set `currentChatIntentReceivedLiteral = true` in Stage.vue.
                // Otherwise, Stage.vue sees the turn end with 0 literals and assumes it was a non-streaming
                // failure, triggering a full-text TTS fallback (the "double playback" bug).
                if (!(currentStreamContext as any)._geminiLiteralHandled) {
                  await chatOrchestrator.emitTokenLiteralHooks('', currentStreamContext!)
                  ;(currentStreamContext as any)._geminiLiteralHandled = true
                }

                // Log occasionally to confirm suppression is working without spamming
                if (speechOnly.trim().length > 0 && Math.random() > 0.8) {
                  debug(`[LiveSession] Gemini mode: suppressed Custom TTS for "${speechOnly.substring(0, 20)}..."`)
                }
              }
            },
            onSpecial: async (special) => {
              // ACT/DELAY/TOOL markers are handled here — emit as special tokens
              // so the stage orchestrator can process expressions/animations.
              // These fire in BOTH modes so expressions always work.
              if (currentStreamContext) {
                await chatOrchestrator.emitTokenSpecialHooks(special, currentStreamContext)
              }

              // Check for bridged tool markers (pseudo-token tool calls)
              // This allows markers to trigger trajectory adjustments in Live mode.
              await tryBridgeMarker(special, send)
            },
          })

          // Only prep the Custom TTS pipeline when in 'custom' mode.
          // In 'gemini' mode, Gemini speaks directly — no need for TTS init.
          if (turnOutputMode === 'custom') {
            await chatOrchestrator.emitBeforeMessageComposedHooks('', currentStreamContext)
          }
        }

        // Play Gemini native audio from inlineData PCM chunks
        if (outputMode.value === 'gemini' && content.modelTurn?.parts) {
          for (const part of content.modelTurn.parts) {
            if (part.inlineData?.mimeType?.startsWith('audio/pcm') && part.inlineData.data) {
              debug(`[LiveSession] Received PCM chunk: ${part.inlineData.data.length} bytes (base64)`)
              playPcmChunk(part.inlineData.data)
            }
          }
        }

        // Handle transcription text as a streaming delta
        if (content.outputTranscription?.text) {
          const textDelta = content.outputTranscription.text
          lastTranscript.value = textDelta

          // Feed raw delta through the marker parser — it will call onLiteral/onSpecial
          // which drives the categorizer and TTS hooks above.
          if (currentMarkerParser) {
            await currentMarkerParser.consume(textDelta)
          }
        }

        // NOTICE: In the raw WebSocket format (not the Google SDK), tool calls can arrive
        // as `functionCall` parts INSIDE `serverContent.modelTurn.parts[]`.
        // This is the format verified in our POC (03-function-calling.ts, line 82).
        // The model may first emit text parts, then follow with a functionCall part
        // in the same modelTurn — we must scan for both.
        if (content.modelTurn?.parts) {
          for (const part of content.modelTurn.parts) {
            // Check both camelCase and snake_case variants (API inconsistency)
            const funcCall = part.functionCall || part.function_call
            if (funcCall) {
              await executeToolCall({
                name: funcCall.name,
                args: funcCall.args,
                id: funcCall.id,
              }, send)
            }
          }
        }

        // Handle user speech transcription (ingestion of user spoken input)
        if (content.inputTranscription?.text) {
          const userText = content.inputTranscription.text
          const logMsg = `[LiveSession] 🎙️ Intercepted User Speech Transcription: "${userText}" - Inscribing into active chat session.`
          debug(logMsg)
          if (typeof window !== 'undefined' && (window as any).electron?.ipcRenderer) {
            (window as any).electron.ipcRenderer.send('logger:write', 'info', logMsg)
          }

          chatSession.inscribeTurn({
            id: nanoid(),
            role: 'user',
            content: userText,
            createdAt: Date.now(),
            slices: [],
            tool_results: [],
          } as any)
        }

        if (content.turnComplete) {
          if (currentStreamingMessage && currentStreamContext) {
            // Flush any buffered tail from the marker parser before finalizing
            if (currentMarkerParser) {
              await currentMarkerParser.end()
            }

            const fullText = (currentStreamingMessage.content as string) || ''
            // Finish the turn
            messages.value.push({ role: 'assistant', text: fullText })

            chatSession.inscribeTurn({
              id: currentStreamingMessage.id,
              role: 'assistant',
              content: fullText,
              slices: currentStreamingMessage.slices as any,
              tool_results: currentStreamingMessage.tool_results as any,
              createdAt: currentStreamingMessage.createdAt,
            } as ChatAssistantMessage)

            const logMsg = `[LiveSession] 🤖 Intercepted Assistant Response: "${fullText}" - Inscribing into active chat session.`
            debug(logMsg)
            if (typeof window !== 'undefined' && (window as any).electron?.ipcRenderer) {
              (window as any).electron.ipcRenderer.send('logger:write', 'info', logMsg)
            }

            await chatOrchestrator.emitStreamEndHooks(currentStreamContext)
            await chatOrchestrator.emitAssistantResponseEndHooks(fullText, currentStreamContext)

            currentStreamingMessage = null
            currentStreamContext = null
            currentCategoriser = null
            currentMarkerParser = null
            streamPosition = 0
          }
        }

        // Capture grounding metadata from google_search for future UI citation rendering
        if (content.groundingMetadata) {
          debug('[LiveSession] Grounding metadata received:', JSON.stringify(content.groundingMetadata, null, 2))

          // Extract chunks/sources if available
          const chunks = content.groundingMetadata.groundingChunks || []
          const searchQueries = content.groundingMetadata.searchEntryPoints?.map((sep: any) => sep.renderedContent).filter(Boolean) || []

          if (currentStreamingMessage) {
            const msg = currentStreamingMessage
            if (!msg.grounding) {
              msg.grounding = {
                queries: [],
                chunks: [],
              }
            }
            const grounding = msg.grounding
            const queriesList = grounding.queries || (grounding.queries = [])
            const chunksList = grounding.chunks || (grounding.chunks = [])

            // De-duplicate and add queries
            searchQueries.forEach((q: string) => {
              if (!queriesList.includes(q))
                queriesList.push(q)
            })

            // Add chunks (sources)
            chunks.forEach((chunk: any) => {
              if (chunk.web) {
                chunksList.push({
                  title: chunk.web.title,
                  uri: chunk.web.uri,
                })
              }
            })
          }
        }
      }

      // Handle tool calls from the model (top-level toolCall in the Bidi stream)
      // NOTICE: This is the format the Google GenAI SDK normalizes to.
      // Different from the inline format above — we handle BOTH paths.
      if (response.toolCall) {
        const { functionCalls } = response.toolCall
        if (functionCalls && Array.isArray(functionCalls)) {
          for (const call of functionCalls) {
            await executeToolCall({
              name: call.name,
              args: call.args,
              id: call.id,
            }, send)
          }
        }
      }

      // Capture usage metadata for token tracking and cost calculation
      const usage = response.usageMetadata || response.serverContent?.usageMetadata
      if (usage) {
        const totalInSession = sanitizeTokenCount(usage.totalTokenCount)
        const delta = Math.max(0, totalInSession - sessionTokenHighWaterMark)

        if (delta > 0) {
          voiceTokens.value = sanitizeTokenCount(voiceTokens.value) + delta
          sessionTokenHighWaterMark = totalInSession
        }

        debug(
          `[LiveSession] usageMetadata: delta=+${delta}, voiceTokens=${voiceTokens.value}, inferenceTokens=${inferenceTokens.value}, totalTokens=${totalTokens.value}`,
        )
      }

      if (response.error) {
        console.error('[LiveSession] Server Error:', response.error)
        error.value = response.error.message ?? JSON.stringify(response.error)
      }
    }
    catch (err) {
      console.error('[LiveSession] Parse Error:', err)
    }
  }

  /**
   * Daemon-preferred start: one long-lived socket (auth →
   * `event.subscribe` → `live_session.connect`), mirroring
   * composables/daemon-chat.ts. The daemon reads the Google key from its
   * own provider store; no client key read happens on this path. Frames
   * arrive as `live_session.frame` events and feed the same
   * `handleLiveFrame` the direct socket uses.
   */
  function startViaDaemon() {
    error.value = null
    debug('[LiveSession] Starting Gemini Live session via daemon relay...')
    isConnecting.value = true

    const authToken = localStorage.getItem('settings/connection/auth-token')
    if (!authToken) {
      error.value = 'Daemon unavailable: not connected. Connect the desktop shell to the daemon or configure the "Google Gemini" provider key.'
      console.error('[LiveSession]', error.value)
      isConnecting.value = false
      return
    }

    // Fresh id per start: reconnect-after-stop mints a new one, and the
    // daemon's replace-on-same-id semantics are never relied on.
    const sessionId = nanoid()
    daemonSessionId = sessionId
    const ds = new WebSocket(resolveDaemonWebSocketUrl())
    daemonSocket = ds
    const subscribeId = `event.subscribe-${Date.now()}-${Math.random().toString(36).slice(2)}`
    const connectId = `live_session.connect-${Date.now()}-${Math.random().toString(36).slice(2)}`

    daemonConnectTimer = setTimeout(() => {
      if (daemonSocket !== ds || daemonConnected)
        return
      debug('[LiveSession] Daemon relay connect timed out; live session unavailable.')
      error.value = 'Live session unavailable: the daemon did not answer the relay connect in time.'
      reset()
    }, 20_000)

    ds.onopen = async () => {
      // Resolve tools client-side and forward the setup verbatim as the
      // connect `setup` field (the TS client owns the Bidi shape).
      const proactiveTools = await proactivityStore.resolveRegisteredTools() as Tool[]
      resolvedToolRegistry = [...proactiveTools]

      const setupMessage = buildLiveSetupMessage({
        model: MODEL,
        voiceName: voiceName.value,
        systemPrompt: airiCard.systemPrompt || 'You are an AI assistant.',
        resolvedTools: resolvedToolRegistry,
        isGroundingEnabled: isGroundingEnabled.value,
      })

      debug('[LiveSession] Sending setup with mandatory AUDIO modality via daemon relay:', JSON.stringify(setupMessage, null, 2))
      ds.send(JSON.stringify({ type: 'auth', authToken }))
      ds.send(JSON.stringify({ type: 'rpc', action: 'event.subscribe', payload: { topics: ['live_session.frame'] }, id: subscribeId }))
      ds.send(JSON.stringify({ type: 'rpc', action: 'live_session.connect', payload: { sessionId, setup: setupMessage }, id: connectId }))
    }

    ds.onerror = () => {
      console.error('[LiveSession] Daemon relay socket error.')
      error.value = 'Live session unavailable: the daemon relay socket failed.'
      reset()
    }

    ds.onclose = () => {
      // reset() closes this socket itself; only react to a daemon-side
      // close of a live session.
      if (daemonSocket === ds && (isActive.value || daemonConnected)) {
        debug('[LiveSession] Daemon relay socket CLOSED.')
        reset()
      }
    }

    ds.onmessage = async (event) => {
      let frame: Record<string, unknown> | null = null
      try {
        frame = JSON.parse(String(event.data)) as Record<string, unknown>
      }
      catch {
        return
      }
      if (!frame || typeof frame !== 'object')
        return

      if (frame.type === 'error') {
        const frameId = typeof frame.id === 'string' ? frame.id : ''
        if (!frameId || frameId === connectId) {
          debug(`[LiveSession] Daemon relay unavailable: ${rpcErrorMessage(frame)}`)
          error.value = 'Live session unavailable: the daemon relay could not be opened.'
          reset()
        }
        return
      }

      if (frame.type === 'rpc' && frame.id === connectId) {
        if (frame.ok !== true) {
          debug(`[LiveSession] live_session.connect failed: ${rpcErrorMessage(frame)}`)
          error.value = 'Live session unavailable: the daemon relay could not be opened.'
          reset()
          return
        }
        // Ack landed: daemon-connected; isActive flips on setupComplete
        // via handleLiveFrame, same as the direct path.
        daemonConnected = true
        clearTimeout(daemonConnectTimer)
        return
      }

      if (frame.type === 'event' && frame.topic === 'live_session.frame') {
        const data = frame.data as LiveSessionFrameData | undefined
        if (!data || data.sessionId !== sessionId || typeof data.message !== 'string')
          return
        await handleLiveFrame(data.message, sendLiveMessage)
      }
    }
  }

  function start() {
    if (socket.value || daemonSessionId || isConnecting.value)
      return

    // Daemon-preferred: a long-lived daemon socket carries the relay and
    // the daemon holds the Google key. Stage-web has no daemon, so the
    // direct-WSS path below stays byte-identical there.
    if (hasDaemon()) {
      startViaDaemon()
      return
    }

    startDirect()
  }

  function startDirect() {
    const apiKey = getApiKey()
    if (!apiKey) {
      error.value = 'No API key found for "Google Gemini" provider. Please configure it under Settings → Providers.'
      console.error('[LiveSession]', error.value)
      return
    }

    error.value = null
    debug('[LiveSession] Starting Gemini Live session...')

    const endpoint = `${LIVE_WS_BASE}?key=${apiKey}`
    const ws = new WebSocket(endpoint)
    socket.value = ws

    ws.onopen = async () => {
      debug('[LiveSession] WebSocket connected. Resolving tools and sending setup...')

      // Resolve the full AIRI toolchain: proactive tools
      const proactiveTools = await proactivityStore.resolveRegisteredTools() as Tool[]
      resolvedToolRegistry = [...proactiveTools]

      const setupMessage = buildLiveSetupMessage({
        model: MODEL,
        voiceName: voiceName.value,
        systemPrompt: airiCard.systemPrompt || 'You are an AI assistant.',
        resolvedTools: resolvedToolRegistry,
        isGroundingEnabled: isGroundingEnabled.value,
      })

      debug('[LiveSession] Sending setup with mandatory AUDIO modality:', JSON.stringify(setupMessage, null, 2))
      ws.send(JSON.stringify(setupMessage))
    }

    ws.onmessage = async (event) => {
      const data = typeof event.data === 'string' ? event.data : await (event.data as Blob).text()
      await handleLiveFrame(data, sendLiveMessage)
    }

    ws.onclose = (event) => {
      debug(`[LiveSession] WebSocket CLOSED! Code: ${event.code}, Reason: ${event.reason || 'None provided'}`)

      // Surface 1011 or Internal Error specifically
      if (event.code === 1011 || (event.reason && event.reason.includes('Internal error'))) {
        toast.error(`Gemini Live API Error: Internal error encountered. Check your API key.`)
      }
      else if (event.code !== 1000) {
        toast.error(`Gemini Live Disconnected (Code ${event.code})`)
      }

      reset()
    }

    ws.onerror = (event) => {
      console.error(`[LiveSession] WebSocket ENCOUNTERED AN ERROR!`, event)
      error.value = 'WebSocket connection failed.'
      isConnecting.value = false
    }
  }

  function stop() {
    debug('[LiveSession] Stopping session...')
    if (daemonSessionId && daemonSocket?.readyState === WebSocket.OPEN) {
      try {
        daemonSocket.send(JSON.stringify({
          type: 'rpc',
          action: 'live_session.close',
          payload: { sessionId: daemonSessionId },
          id: `live_session.close-${Date.now()}-${Math.random().toString(36).slice(2)}`,
        }))
      }
      catch {}
    }
    socket.value?.close()
    reset()
  }

  function sendText(text: string) {
    debug(`[LiveSession] sendText() called. transport open:`, liveTransportOpen())
    if (!liveTransportOpen()) {
      console.error(`[LiveSession] Cannot sendText. No live transport is open.`)
      return
    }

    const message = {
      realtimeInput: { text },
    }

    debug(`[LiveSession] Sending payload:`, JSON.stringify(message))
    try {
      sendLiveMessage(message)
      debug(`[LiveSession] Payload sent successfully.`)
    }
    catch (err) {
      console.error(`[LiveSession] FAILED to send payload!`, err)
    }

    messages.value.push({ role: 'user', text })

    // Reset tool-call rate limit counter on every new user utterance
    toolCallCounter = 0

    // Mirror the user's message into the shared chat session so WhisperDock
    // and the chat UI stay in sync during live mode.
    chatSession.inscribeTurn({
      id: nanoid(),
      role: 'user',
      content: text,
      createdAt: Date.now(),
      slices: [],
      tool_results: [],
    } as any)


  }

  function sendRealtimeAudio(base64Pcm: string, source: 'local' | 'discord' = 'local') {
    if (!liveTransportOpen())
      return

    // Track the source so playPcmChunk knows where to route the response
    activeInputSource.value = source

    // NOTICE: the daemon relay caps live_session.send at 1 MiB. The only
    // producer (hearing pipeline) ticks ~500 B PCM (~0.7 KB base64), far
    // below the cap, so no re-chunking is needed on either transport.
    try {
      sendLiveMessage({
        realtimeInput: {
          audio: {
            mimeType: 'audio/pcm;rate=16000',
            data: base64Pcm,
          },
        },
      })
    }
    catch (err) {
      console.error(`[LiveSession] FAILED to send audio PCM chunk!`, err)
    }
  }

  function sendAudioStreamEnd() {
    if (!liveTransportOpen())
      return
    try {
      sendLiveMessage({
        realtimeInput: {
          audioStreamEnd: true,
        },
      })
      debug('[LiveSession] Sent explicit audioStreamEnd signal to server.')
    }
    catch (err) {
      console.error(`[LiveSession] FAILED to send audioStreamEnd!`, err)
    }
  }

  function toggle() {
    debug('[LiveSession] Toggle requested. Current state:', { isActive: isActive.value, isConnecting: isConnecting.value })
    if (isActive.value || isConnecting.value) {
      stop()
    }
    else {
      start()
    }
  }


  function toggleOutputMode() {
    outputMode.value = outputMode.value === 'gemini' ? 'custom' : 'gemini'
    debug('[LiveSession] Output mode toggled to:', outputMode.value)
    toast.info(`Output: ${outputMode.value === 'gemini' ? 'Gemini Native' : 'Custom TTS'}`)
  }

  /**
   * Decodes a base64 PCM16 chunk from Gemini's inlineData and schedules
   * it for gapless playback through the shared AudioContext.
   *
   * Gemini sends audio as PCM16 little-endian at 24kHz.
   * We convert to Float32 and create an AudioBuffer, then schedule it
   * right after the previous chunk to prevent gaps/clicks.
   */
  function playPcmChunk(base64Data: string) {

    try {
      const ctx = audioCtxStore.audioContext
      if (ctx.state === 'suspended') {
        ctx.resume()
      }

      // Decode base64 → raw bytes → Int16 PCM → Float32
      const float32 = decodePcm16Chunk(base64Data)
      debug(`[LiveSession] Decoded ${float32.length} samples of PCM data`)

      // Create AudioBuffer at Gemini's native 24kHz sample rate
      const audioBuffer = ctx.createBuffer(1, float32.length, GEMINI_LIVE_SAMPLE_RATE)
      audioBuffer.getChannelData(0).set(float32)

      // Schedule gapless playback by chaining chunks sequentially
      const source = ctx.createBufferSource()
      source.buffer = audioBuffer
      source.connect(ctx.destination)

      const now = ctx.currentTime
      const startTime = Math.max(now, audioPlaybackTime)

      source.onended = () => activeAudioSources.delete(source)
      activeAudioSources.add(source)
      source.start(startTime)
      audioPlaybackTime = startTime + audioBuffer.duration
    }
    catch (err) {
      console.error('[LiveSession] PCM playback error:', err)
    }
  }

  /**
   * Records consumed inference tokens from any LLM call (chat turns, VLM/cognition
   * first hops, proactivity heartbeats, memory provisioning, artistry analysis).
   *
   * Accepts either a raw total count or a provider usage object
   * ({ total_tokens | totalTokenCount, prompt_tokens, completion_tokens }).
   *
   * NOTICE: Heartbeats and other background loops are recorded here even when the
   * model stays silent (NO_REPLY) — those tokens were genuinely billed by the API.
   */
  function recordInferenceUsage(usage: number | object | null | undefined) {
    debug('[LiveSession:Usage] recordInferenceUsage received:', usage)
    const payload = extractInferenceUsage(usage)

    if (payload) {
      latestTurnUsage.value = payload
      try {
        postUsageTelemetry(payload)
      }
      catch {}
      debug('[LiveSession:Usage] Inference tokens recorded:', payload)
      // Sanitize the persisted operand too: a previously-tainted localStorage value
      // (a string from an old session) must not turn this addition into concatenation.
      inferenceTokens.value = sanitizeTokenCount(inferenceTokens.value) + payload.total
      inferencePromptTokens.value = sanitizeTokenCount(inferencePromptTokens.value) + payload.prompt
      inferenceCompletionTokens.value = sanitizeTokenCount(inferenceCompletionTokens.value) + payload.completion
      debug(`[LiveSession] Inference usage recorded: +${payload.total}. New total inference: ${inferenceTokens.value}`)
    }
    else {
      debug('[LiveSession:Usage] recordInferenceUsage yielded 0 total tokens from input:', usage)
    }
  }


  function reset() {
    isActive.value = false
    isConnecting.value = false
    socket.value = null
    clearTimeout(daemonConnectTimer)
    daemonSocket?.close()
    daemonSocket = null
    daemonSessionId = null
    daemonConnected = false
    currentStreamingMessage = null
    currentStreamContext = null
    currentCategoriser = null
    currentMarkerParser = null
    streamPosition = 0
    toolCallCounter = 0
    resolvedToolRegistry = []
    sessionTokenHighWaterMark = 0
    audioPlaybackTime = 0
    activeInputSource.value = 'local'
    activeAudioSources.forEach((src) => {
      src.stop()
      src.disconnect()
    })
    activeAudioSources.clear()
  }

  const visionStore = useVisionStore()
  const powerState = computed(() => {
    // Master off switch: if not active and not connecting, it's OFF.
    if (!isActive.value && !isConnecting.value)
      return 'off'

    if (chatOrchestrator.sending || visionStore.status === 'capturing')
      return 'busy'
    if (isConnecting.value)
      return 'connecting'

    // If we're here, we are active.
    // If vision is also enabled, it's 'ambient' (orange).
    // Otherwise, it's 'active' (red).
    if (visionStore.isWitnessEnabled)
      return 'ambient'

    return 'active'
  })


  return {
    isActive,
    isConnecting,
    messages,
    lastTranscript,
    totalTokens,
    voiceTokens,
    inferenceTokens,
    inferencePromptTokens,
    inferenceCompletionTokens,
    latestTurnUsage,
    voiceName,
    isGroundingEnabled,
    outputMode,
    activeInputSource,
    error,
    powerState,
    start,
    stop,
    toggle,
    toggleOutputMode,
    sendText,
    sendRealtimeAudio,
    sendAudioStreamEnd,
    recordInferenceUsage,
    reset,
  }
})
