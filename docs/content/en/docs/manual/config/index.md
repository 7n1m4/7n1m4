---
title: Configuration Guide
description: Choose a chat account, set up transcription and speech, or replace an unavailable provider in the Rune preview.
---

# Configuration Guide

## Choose a chat provider in the Rune preview

Use a local engine or a service with an OpenAI-compatible chat API. A model
name alone doesn't tell you which API a service supports. A remote service
receives the requests you send to it, including any attached images.

1. Open **Providers**. To add an account, choose **Add account**, select a
   provider and fill in its settings. For a compatible service not listed, use
   **Custom OpenAI-compatible endpoint** with that service’s base URL and
   credentials. Choose **Save account**.
2. On the account you want, select **Choose for chat**. Enter the full model
   ID, including any provider prefix, or use **Find models** to ask the
   provider for its list.
3. Select **Use for chat** to save the account and model for chat. This does
   not select a microphone, transcription service or speaking voice.

## Set up voice separately

- **Voice → Listening**: choose the transcription account and model, then
  **Save listening settings**. To dictate, also select and enable your input
  device and save the device settings. In **Try a voice**, choose **Dictate to
  current draft** and allow microphone access for this recording. Review the
  text before sending. **Choose WAV and transcribe** keeps its result in the
  playground instead of editing the draft.
- **Voice → Voice settings**: choose the speech account, model and voice, then
  **Save voice settings**. Use **Try a voice → Synthesize and play** to hear a
  sample. Turn on **Speak replies** if you want completed replies read aloud.

Local engines need the corresponding build support and model files. A remote
transcription service receives the recording; a remote speech service receives
text to speak. A chat service may not support either audio task.

## If a saved provider is unavailable

Gemini Live and remote providers that require a different API, including
MiMo speech, are retired. OpenRouter audio uses a compatible chat API and
remains a speech option. Dictation and spoken replies are separate actions,
not a live call.
Choose a supported account and model for each affected task. You don't need
to delete the old account or move its key to a different service.

> **RETIRED wave58:** the Settings Overview (`./settings-overview`), Intelligence Modules (`./modules`), and System & Data (`./system-data`) cards below pointed at pages purged in wave58. They are kept as retired markers; the surviving entry points are Character & Card, Studio, Gateway, Discord commands, Memory, Proactivity, and Vision.

## Configuration Categories

Select a category below to learn more:

<div flex="~ gap-6 wrap" mt-8>
  <div flex="~ col 1" min-w-64 p-6 rounded-2xl border="1 $border-color" opacity-50>
    <div text-2xl mb-2 i-lucide:rocket />
    <h3 m-0 mb-2>Settings Overview — RETIRED wave58</h3>
    <p m-0 text-sm opacity-70>Page purged in wave58; use this Configuration Guide as the entry point.</p>
  </div>

  <a href="./character-card" flex="~ col 1" min-w-64 p-6 rounded-2xl border="1 $border-color" hover:bg="$bg-secondary-color" transition-all no-underline>
    <div text-2xl mb-2 i-lucide:user />
    <h3 m-0 mb-2>Character & Card</h3>
    <p m-0 text-sm opacity-70>Configure personality, behavior, and visual representation.</p>
  </a>

  <div flex="~ col 1" min-w-64 p-6 rounded-2xl border="1 $border-color" opacity-50>
    <div text-2xl mb-2 i-lucide:cpu />
    <h3 m-0 mb-2>Intelligence & Modules — RETIRED wave58</h3>
    <p m-0 text-sm opacity-70>For chat, transcription and speech in the Rune preview, see Providers and Voice above.</p>
  </div>

  <div flex="~ col 1" min-w-64 p-6 rounded-2xl border="1 $border-color" opacity-50>
    <div text-2xl mb-2 i-lucide:settings />
    <h3 m-0 mb-2>System & Data — RETIRED wave58</h3>
    <p m-0 text-sm opacity-70>Page purged in wave58; see Memory and Gateway below for the surviving data and gateway guidance.</p>
  </div>
</div>

---

### Tips for Customization

- **Start Small**: Use the default Anima preset cards to get a feel for the interaction before creating your own from scratch.
- **Changing models**: Confirm the account as well as the model before choosing **Use for chat**.
- **Proactivity**: Fine-tune the proactivity settings to ensure the character feels alive without becoming overwhelming.
