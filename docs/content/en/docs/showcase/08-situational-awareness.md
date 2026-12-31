# Situational Awareness & Conversational Pacing

![Situational Awareness & Pacing](/showcase/hero-08-situational-awareness.avif)

In the Rune preview, you can [approve a character phrase for one message](#speak-a-phrase-while-waiting-in-rune-chat). The desktop sensing examples and screenshots below describe the older Flutter client and Vue simulator, not permissions granted by Chat.

---

## Desktop Perception & Environmental Sensors

![Situational Awareness Telemetry](/showcase/hero-08-situational-awareness.avif)

Anima gathers environmental telemetry without compromising user privacy:
- **Active Window Telemetry**: Tracks active application titles (IDE, browser tabs, media players) to generate relevant conversational banter.
- **Hardware Load Sensors**: Measures CPU, GPU, and RAM utilization to react with concern or amusement during heavy gaming or rendering workloads.
- **AFK & Idle Detection**: Distinguishes between active typing, brief reading pauses, and extended away-from-keyboard states.

---

## Continuous Screen Perception & Vision Simulator

![Vision Simulator Interactive](/showcase/settings-vision-simulator-interactive.avif)

- **Cascaded Salience Gate**: Background screen capture pipeline with perceptual hashing (pHash) and OCR filtering to only send meaningful screen changes to the Vision LLM.
- **Interactive Vision Simulator**: Test and calibrate screen perception sensitivity, OCR confidence thresholds, and application exclusion lists inside settings.
- **Privacy Exclusions**: Automatically blanks out password managers, private messaging apps, and banking windows from screen perception.

---

## Speak a phrase while waiting in Rune Chat

![Conversational Pacing & Audio Fillers](/showcase/pacing-audio-fillers.avif)

With speech enabled, Chat can show a short phrase from the character's card above the message box. Read the phrase before turning on **Speak on next Send only**. It's off by default. Your saved speech provider may charge for one extra speech synthesis.

If the answer arrives quickly, the phrase won't start. If it's already playing, it can finish before the spoken reply. The next message needs fresh approval, and retrying a reply doesn't repeat the phrase.

---

## Flutter and Vue reference features

- **Active-Window Awareness**: Contextual reactions based on current desktop software and tasks.
- **System Telemetry Sensing**: Live awareness of CPU/GPU utilization and system idle status.
- **Cascaded Salience Gate**: Intelligent vision filter preventing redundant VLM API calls.
- **Privacy Exclusions**: Excludes sensitive windows and applications from screen capture.
