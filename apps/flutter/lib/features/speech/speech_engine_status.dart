// SPDX-License-Identifier: GPL-3.0-or-later

/// Honest engine-status projection for the speech feature.
///
/// The daemon's providers spine (V-04) answers `providers.load_model` with
/// `loaded: false` for every client-side engine (moss, pocket, ming3,
/// whisper, web-rwkv, web-llm, apple-core-ai, moondream, blip). This file
/// turns that verdict into UI copy: a client-side engine is never shown as
/// "playing" or "loaded" on the daemon's behalf — it "runs on device".
///
/// Speech synthesis itself stays client-side (R-005: `speech.synthesize`
/// has zero feature callers in this app). Nothing here calls that verb;
/// callers pass the already-fetched lifecycle note and render it verbatim.
library;

/// Lifecycle verdict for one engine id, as the providers screen learned it
/// from `providers.load_model` / `providers.dispose_instance`.
class EngineLifecycleStatus {
  const EngineLifecycleStatus({
    required this.providerId,
    required this.loaded,
    required this.note,
  });

  /// Parse a `providers.load_model` reply map.
  factory EngineLifecycleStatus.fromReply(Map<String, dynamic> json) =>
      EngineLifecycleStatus(
        providerId: (json['providerId'] ?? json['provider_id'] ?? '')
            .toString(),
        loaded: json['loaded'] == true,
        note: (json['note'] ?? '').toString(),
      );

  final String providerId;

  /// True only for a daemon-native handle (kokoro-local today).
  final bool loaded;
  final String note;

  /// Short honest label for an engine chip. Never claims playback.
  String get label => loaded ? 'Loaded (daemon)' : 'Runs on device';

  /// The daemon's own note when present, else the label.
  String get detail => note.isNotEmpty ? note : label;
}

/// Engines whose adapters live in the renderer. The daemon can bookkeep
/// them but cannot load them; showing them as loaded would be a lie.
const Set<String> clientSideEngines = <String>{
  'moss-nano-local',
  'pocket-tts-local',
  'ming3-local',
  'whisper-local',
  'web-rwkv',
  'web-llm',
  'apple-core-ai',
  'moondream-local',
  'blip-local',
};

/// True when [providerId] is a client-side engine (bare or composite id).
bool isClientSideEngine(String providerId) {
  final bare = providerId.split(':').first.trim();
  return clientSideEngines.contains(bare);
}
