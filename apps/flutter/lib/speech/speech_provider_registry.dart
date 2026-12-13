// SPDX-License-Identifier: GPL-3.0-or-later

// Pure-Dart core of the speech provider registry. Ports the zero-IO subset of
// the deleted `packages/stage-ui/src/stores/modules/speech.ts` (web-death C3,
// `f40c2d277`; capability precedence, openai-compatible fallback voice,
// transform bypass) and the deleted
// `packages/stage-ui/src/stores/providers/registry/speech.ts` (web-death C2,
// `864e17d21`; speech-noop and virtual profile listing).
//
// No IO, network, WebGPU or daemon wire. Providers whose voices/capabilities
// are fetched remotely (AIRI Audio Server, OpenAI-compatible probing, local
// inference engines, ...) remain deferred to a follow-up bead.

import 'ust_transform.dart';

/// One language advertised by a [VoiceInfo]. Mirrors the `{ code, title }`
/// entries of `VoiceInfo.languages` in the deleted
/// `packages/stage-ui/src/stores/providers/types.ts:101-114` (web-death C2/C3).
class VoiceLanguage {
  const VoiceLanguage({required this.code, required this.title});

  final String code;
  final String title;
}

/// Mirrors `VoiceInfo` in the deleted
/// `packages/stage-ui/src/stores/providers/types.ts:101-114` (web-death C2/C3).
class VoiceInfo {
  const VoiceInfo({
    required this.id,
    required this.name,
    required this.provider,
    required this.languages,
    this.compatibleModels,
    this.description,
    this.gender,
    this.deprecated,
    this.previewURL,
  });

  final String id;
  final String name;
  final String provider;
  final List<VoiceLanguage> languages;
  final List<String>? compatibleModels;
  final String? description;
  final String? gender;
  final bool? deprecated;
  final String? previewURL;
}

/// Mirrors `SpeechExpressionTagInfo` in the deleted
/// `packages/stage-ui/src/stores/providers/types.ts:116-120` (web-death C2/C3).
class SpeechExpressionTag {
  const SpeechExpressionTag({
    required this.tag,
    required this.category,
    this.description,
  });

  final String tag;
  final String category;
  final String? description;
}

/// Mirrors `SpeechMannerismInfo` in the deleted
/// `packages/stage-ui/src/stores/providers/types.ts:122-126` (web-death C2/C3).
class SpeechMannerism {
  const SpeechMannerism({required this.id, required this.label});

  final String id;
  final String label;
}

/// Mirrors `SpeechCapabilitiesInfo` in the deleted
/// `packages/stage-ui/src/stores/providers/types.ts:128-136` (web-death C2/C3).
class SpeechCapabilities {
  const SpeechCapabilities({
    this.supportsPresets = false,
    this.supportsExpressionTags = false,
    this.supportsMannerisms = false,
    this.expressionTags = const <SpeechExpressionTag>[],
    this.mannerisms = const <SpeechMannerism>[],
    this.supportsSSML = false,
    this.supportsPitch = false,
  });

  final bool supportsPresets;
  final bool supportsExpressionTags;
  final bool supportsMannerisms;
  final List<SpeechExpressionTag> expressionTags;
  final List<SpeechMannerism> mannerisms;
  final bool supportsSSML;
  final bool supportsPitch;
}

// Legacy SSML providers from speech.ts:515; alibaba-cloud-model-studio is the
// separate model-gated exception at speech.ts:512-514.
const Set<String> _legacySSMLProviders = <String>{
  'elevenlabs',
  'microsoft-speech',
  'azure-speech',
};

/// Resolve SSML/pitch support with the precedence of speech.ts:504-526:
/// an explicit metadata override wins, then the legacy provider/model rules,
/// then all-false defaults. Pitch has no legacy path.
SpeechCapabilities resolveCapabilities({
  required String providerId,
  String model = '',
  bool? supportsSSMLOverride,
  bool? supportsPitchOverride,
}) {
  final supportsSSML =
      supportsSSMLOverride ??
      ((providerId == 'alibaba-cloud-model-studio' &&
              model == 'cosyvoice-v2') ||
          _legacySSMLProviders.contains(providerId));
  final supportsPitch = supportsPitchOverride ?? false;
  return SpeechCapabilities(
    supportsSSML: supportsSSML,
    supportsPitch: supportsPitch,
  );
}

/// Pure zero-IO voice listing. Only the providers whose voices are known
/// without a fetch are handled; every other provider yields an empty list.
List<VoiceInfo> listVoices(
  String providerId, {
  List<Map<String, dynamic>> voiceProfiles = const <Map<String, dynamic>>[],
  String voiceId = '',
}) {
  switch (providerId) {
    case 'speech-noop':
      return const <VoiceInfo>[];
    case 'virtual-audio-studio':
      return _virtualVoices(voiceProfiles);
    case 'openai-compatible-audio-speech':
      return _openAICompatibleFallback(voiceId);
    default:
      return const <VoiceInfo>[];
  }
}

// Port of the virtual-audio-studio `listVoices` closure in the deleted
// `packages/stage-ui/src/stores/providers/registry/speech.ts:300-319` (web-death C3).
List<VoiceInfo> _virtualVoices(List<Map<String, dynamic>> profiles) {
  final voices = <VoiceInfo>[];
  for (final profile in profiles) {
    final id = profile['id'];
    if (id is! String || id.isEmpty || id == 'voice_profile_auto_preview') {
      continue;
    }
    final name = profile['name'];
    final baseProvider = profile['baseProvider'] as String? ?? '';
    voices.add(
      VoiceInfo(
        id: id,
        name: name is String && name.isNotEmpty ? name : id,
        provider: 'virtual-audio-studio',
        languages: const <VoiceLanguage>[
          VoiceLanguage(code: 'en', title: 'English'),
        ],
        compatibleModels: const <String>['virtual'],
        description: 'Virtual voice mapping to $baseProvider',
      ),
    );
  }
  return voices;
}

// Port of the openai-compatible fallback object in speech.ts:625-640: when no
// discovered voice matches, synthesise one from the configured voice id.
List<VoiceInfo> _openAICompatibleFallback(String voiceId) {
  if (voiceId.isEmpty) return const <VoiceInfo>[];
  return <VoiceInfo>[
    VoiceInfo(
      id: voiceId,
      name: voiceId,
      description: voiceId,
      previewURL: '',
      languages: const <VoiceLanguage>[
        VoiceLanguage(code: 'en', title: 'English'),
      ],
      provider: 'openai-compatible-audio-speech',
      gender: 'neutral',
    ),
  ];
}

/// Whether spoken text should bypass UST transformation.
///
/// The raw-text providers (`chatterbox` / `airi-audio-server`) are already
/// short-circuited by [UstOptions.fromSpeechSettings], which returns
/// `enabled: false` for them (ust_transform.dart:91-93). Compose with that
/// decision rather than duplicating the provider-id check here.
bool bypassTextTransform(String providerId, Map<String, dynamic> settings) =>
    !UstOptions.fromSpeechSettings(<String, dynamic>{
      ...settings,
      'activeProvider': providerId,
    }).enabled;
