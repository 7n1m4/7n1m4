<!-- SPDX-License-Identifier: MIT -->

# anima-speech

Text-to-speech synthesis for OpenAI-compatible services and local engines.
Use `openai-compatible-audio-speech` with an explicit base URL and model for a
custom `/audio/speech` endpoint. OpenRouter audio uses streamed OpenAI chat
completions. VOICEVOX, AivisSpeech and Player2 accept loopback endpoints only.
Synthesis requests do not follow redirects.

See the [crate documentation](src/lib.rs) for configuration and the
[provider catalog](src/config.rs) for defaults and engine availability.
