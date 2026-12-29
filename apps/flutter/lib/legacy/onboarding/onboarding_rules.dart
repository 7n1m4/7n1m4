// SPDX-License-Identifier: MIT

/// Legacy Flutter starter catalog and provider defaults from
/// `packages/stage-ui/src/components/scenarios/dialogs/onboarding/v3/quick-start.vue`
/// (web-death C3, `f40c2d277`). The voice aliases and pacing calibration are
/// retained for the historical quick-start regressions, not native setup.
library;

import '../../features/providers/provider_policy.dart';

/// One pinned entry of the official starter triad.
///
/// Mirrors the `StarterCompanion` interface in `quick-start.vue:49-59`. An
/// empty [mossNanoVoice] means "use [pocketTtsVoice]" (Vue's optional
/// `defaultMossVoice`).
final class StarterCompanion {
  /// Create a frozen catalog entry.
  const StarterCompanion({
    required this.id,
    required this.name,
    String? title,
    required this.tag,
    required this.personality,
    String? personaCardId,
    required this.vesselModelId,
    required this.kokoroVoice,
    required this.pocketTtsVoice,
    String? mossNanoVoice,
  }) : title = title ?? name,
       personaCardId = personaCardId ?? id,
       mossNanoVoice = mossNanoVoice ?? pocketTtsVoice;

  /// Quick-start catalog id.
  final String id;

  /// Display name shown on the companion card.
  final String name;

  /// Title shown in the active-companion subtitle.
  final String title;

  /// Short role tag shown on the card.
  final String tag;

  /// Personality line shown in the active-companion subtitle.
  final String personality;

  /// Persona card id seeded by the atomic commit.
  final String personaCardId;

  /// Display vessel model id bound by the atomic commit.
  final String vesselModelId;

  /// Default Kokoro Local voice id.
  final String kokoroVoice;

  /// Default Pocket-TTS Local voice id.
  final String pocketTtsVoice;

  /// Default Moss-Nano Local voice id (empty means "use Pocket voice").
  final String mossNanoVoice;
}

/// The starter catalog in its exact Vue declaration order
/// (`quick-start.vue:61-103`).
const List<StarterCompanion> starterCompanions = <StarterCompanion>[
  StarterCompanion(
    id: 'default',
    name: 'ReLU',
    tag: '🌸 Empathetic Companion',
    personality: 'Warm, playful kitten-girl soul mate',
    vesselModelId: 'preset-live2d-2',
    kokoroVoice: 'af_bella',
    pocketTtsVoice: 'airi_relu',
  ),
  StarterCompanion(
    id: 'aria',
    name: 'Dr. Aria',
    tag: '🔬 Analytical Scientist',
    personality: 'Rigorous science, sharp dry wit',
    vesselModelId: 'preset-vrm-1',
    kokoroVoice: 'af_sarah',
    pocketTtsVoice: 'airi_aria',
  ),
  StarterCompanion(
    id: 'lupin',
    name: 'Lupin',
    tag: '🛡️ Fierce Guardian',
    personality: 'Vigilant guardian, stoic & loyal',
    vesselModelId: 'preset-vrm-2',
    kokoroVoice: 'af_nicole',
    pocketTtsVoice: 'airi_lupin',
  ),
];

/// Look up a starter by catalog id. Unknown ids return `null`; the caller
/// applies Vue's `starterCompanions[0]` fallback (`quick-start.vue:115`).
StarterCompanion? starterCompanion(String id) {
  for (final companion in starterCompanions) {
    if (companion.id == id) return companion;
  }
  return null;
}

/// Collapse Kokoro/Pocket/Moss aliases to their canonical local engine ids.
/// Unknown ids are returned unchanged, as in the Vue source.
///
/// Match order is the Vue order: Kokoro, then Pocket, then Moss. An id
/// containing several engine names resolves to the first match.
String normalizeSpeechProviderId(String id) {
  final clean = id.toLowerCase();
  if (clean.contains('kokoro')) return 'kokoro-local';
  if (clean.contains('pocket')) return 'pocket-tts-local';
  if (clean.contains('moss')) return 'moss-nano-local';
  return id;
}

/// Pick a companion's default voice for a speech engine.
///
/// Pocket uses [StarterCompanion.pocketTtsVoice], Moss uses
/// [StarterCompanion.mossNanoVoice] with a fallback to
/// [StarterCompanion.pocketTtsVoice], and everything else (Kokoro and cloud
/// providers) uses [StarterCompanion.kokoroVoice]. Mirrors
/// `getCompanionVoice` at `quick-start.vue:148-155`.
String companionVoice(StarterCompanion companion, String engine) {
  return switch (normalizeSpeechProviderId(engine)) {
    'moss-nano-local' when companion.mossNanoVoice.isNotEmpty =>
      companion.mossNanoVoice,
    'pocket-tts-local' || 'moss-nano-local' => companion.pocketTtsVoice,
    _ => companion.kokoroVoice,
  };
}

/// Resolve the initial LLM provider with the quick-start precedence rules.
///
/// An explicit non-empty draft provider wins; otherwise native platforms take
/// `apple-core-ai` ([nativePlatform] is Vue's `isIOSNative.value`). All entries
/// are then scanned for `web-llm`/`webllm` and `kilo` (ahead of `providers[0]`);
/// if neither is registered, `providers[0]` is used, and an empty first entry
/// falls back to `openai`. Mirrors `getInitialProvider` at
/// `quick-start.vue:307-325`.
String initialLlmProvider(
  String? draftProvider,
  bool nativePlatform,
  List<String> availableProviders,
) {
  if (draftProvider != null && draftProvider.isNotEmpty) return draftProvider;
  if (nativePlatform) return 'apple-core-ai';
  String? fallback;
  for (final id in availableProviders) {
    if (isRetiredProvider(id)) continue;
    if (id == 'web-llm' || id == 'webllm') return 'web-llm';
    if (fallback == null || id == 'kilo') fallback = id;
  }
  return fallback == null || fallback.isEmpty ? 'openai' : fallback;
}

/// Pacing preset calibrated from a measured time-to-first-token.
enum PacingPreset {
  /// Sub-800 ms connection: `snappy`.
  snappy,

  /// 800-2500 ms connection: `balanced`.
  balanced,

  /// Over 2500 ms connection: `deep` (Deep CoT).
  deep;

  /// Stable id persisted into the onboarding draft.
  String get id => name;
}

/// Map a measured TTFT in milliseconds to a pacing preset.
///
/// Mirrors `elapsed < 800 ? 'snappy' : elapsed > 2500 ? 'deep' : 'balanced'`:
/// 799 ms is snappy, 800 and 2500 ms are balanced, 2501 ms is deep.
PacingPreset pacingForTtftMs(int ttftMs) {
  if (ttftMs < 800) return PacingPreset.snappy;
  if (ttftMs > 2500) return PacingPreset.deep;
  return PacingPreset.balanced;
}
