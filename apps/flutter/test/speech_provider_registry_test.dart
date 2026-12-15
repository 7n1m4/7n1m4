// SPDX-License-Identifier: GPL-3.0-or-later

// airi-4h51 / wave v59 L4: pure-Dart zero-IO core of the speech provider
// registry. Mirrors packages/stage-ui/src/stores/modules/speech.ts:475-526
// (capability precedence), :625-640 (openai-compatible fallback voice),
// :659-681 (transform bypass) and
// packages/stage-ui/src/stores/providers/registry/speech.ts:279-328
// (virtual profile listing). No IO, network, WebGPU or daemon wire here.

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/speech/speech_provider_registry.dart';

Map<String, dynamic> _profile(
  String id,
  String name,
  String baseProvider, {
  bool ustEnabled = true,
}) => <String, dynamic>{
  'id': id,
  'name': name,
  'baseVoice': 'v1',
  'baseProvider': baseProvider,
  'ust': <String, dynamic>{'enabled': ustEnabled},
};

Map<String, dynamic> _settings(
  String provider,
  String voice,
  List<Map<String, dynamic>> profiles,
) => <String, dynamic>{
  'activeProvider': provider,
  'voice': voice,
  'voiceProfiles': profiles,
};

void main() {
  group('resolveCapabilities (override > legacy > all-false defaults)', () {
    test('SSML override wins over a legacy SSML provider', () {
      final caps = resolveCapabilities(
        providerId: 'elevenlabs',
        supportsSSMLOverride: false,
      );
      expect(caps.supportsSSML, isFalse);
    });

    test('SSML override can enable a provider with no legacy support', () {
      final caps = resolveCapabilities(
        providerId: 'chatterbox',
        supportsSSMLOverride: true,
      );
      expect(caps.supportsSSML, isTrue);
    });

    test('legacy elevenlabs/microsoft/azure providers default SSML on', () {
      for (final provider in <String>[
        'elevenlabs',
        'microsoft-speech',
        'azure-speech',
      ]) {
        expect(
          resolveCapabilities(providerId: provider).supportsSSML,
          isTrue,
          reason: provider,
        );
      }
    });

    test('alibaba + cosyvoice-v2 is the only legacy model exception', () {
      expect(
        resolveCapabilities(
          providerId: 'alibaba-cloud-model-studio',
          model: 'cosyvoice-v2',
        ).supportsSSML,
        isTrue,
      );
      expect(
        resolveCapabilities(
          providerId: 'alibaba-cloud-model-studio',
          model: 'cosyvoice-v3',
        ).supportsSSML,
        isFalse,
      );
    });

    test('unknown provider with no overrides gets all-false defaults', () {
      final caps = resolveCapabilities(providerId: 'speech-noop');
      expect(caps.supportsSSML, isFalse);
      expect(caps.supportsPitch, isFalse);
      expect(caps.supportsPresets, isFalse);
      expect(caps.supportsExpressionTags, isFalse);
      expect(caps.supportsMannerisms, isFalse);
      expect(caps.expressionTags, isEmpty);
      expect(caps.mannerisms, isEmpty);
    });

    test('unknown provider with explicit overrides honors both', () {
      final caps = resolveCapabilities(
        providerId: 'unknown-provider-xyz',
        supportsSSMLOverride: true,
        supportsPitchOverride: true,
      );
      expect(caps.supportsSSML, isTrue);
      expect(caps.supportsPitch, isTrue);
      expect(caps.supportsPresets, isFalse);
    });

    test('pitch has no legacy path and takes only its override', () {
      expect(
        resolveCapabilities(providerId: 'elevenlabs').supportsPitch,
        isFalse,
      );
      expect(
        resolveCapabilities(
          providerId: 'elevenlabs',
          supportsPitchOverride: true,
        ).supportsPitch,
        isTrue,
      );
    });
  });

  group('listVoices (pure zero-IO subset)', () {
    test('noop provider lists no voices', () {
      expect(listVoices('speech-noop'), isEmpty);
    });

    test('unknown provider lists no voices', () {
      expect(listVoices('not-a-provider'), isEmpty);
    });

    test('virtual provider maps injected profiles minus auto-preview', () {
      final voices = listVoices(
        'virtual-audio-studio',
        voiceProfiles: <Map<String, dynamic>>[
          _profile('voice_profile_auto_preview', 'Preview', 'kokoro-local'),
          _profile('v1', 'My Voice', 'elevenlabs'),
        ],
      );
      expect(voices, hasLength(1));
      final voice = voices.single;
      expect(voice.id, 'v1');
      expect(voice.name, 'My Voice');
      expect(voice.provider, 'virtual-audio-studio');
      expect(voice.languages, hasLength(1));
      expect(voice.languages.single.code, 'en');
      expect(voice.languages.single.title, 'English');
      expect(voice.compatibleModels, <String>['virtual']);
      expect(voice.description, 'Virtual voice mapping to elevenlabs');
    });

    test('virtual provider with no injected profiles is empty', () {
      expect(listVoices('virtual-audio-studio'), isEmpty);
    });

    test('openai-compatible fallback voice mirrors speech.ts:625-640', () {
      final voices = listVoices(
        'openai-compatible-audio-speech',
        voiceId: 'custom-voice',
      );
      expect(voices, hasLength(1));
      final voice = voices.single;
      expect(voice.id, 'custom-voice');
      expect(voice.name, 'custom-voice');
      expect(voice.description, 'custom-voice');
      expect(voice.previewURL, '');
      expect(voice.languages.single.code, 'en');
      expect(voice.languages.single.title, 'English');
      expect(voice.provider, 'openai-compatible-audio-speech');
      expect(voice.gender, 'neutral');
    });

    test('openai-compatible fallback needs a non-empty voice id', () {
      expect(listVoices('openai-compatible-audio-speech'), isEmpty);
      expect(
        listVoices('openai-compatible-audio-speech', voiceId: ''),
        isEmpty,
      );
    });
  });

  group(
    'bypassTextTransform (composed with UstOptions.fromSpeechSettings)',
    () {
      test('bypasses chatterbox even when a profile would enable UST', () {
        final profile = _profile('p1', 'P1', 'elevenlabs');
        final settings = _settings('elevenlabs', 'v1', <Map<String, dynamic>>[
          profile,
        ]);
        // Control: the same profile enables UST on a normal provider.
        expect(bypassTextTransform('elevenlabs', settings), isFalse);
        expect(bypassTextTransform('chatterbox', settings), isTrue);
      });

      test('bypasses airi-audio-server', () {
        final settings = _settings('elevenlabs', 'v1', <Map<String, dynamic>>[
          _profile('p1', 'P1', 'elevenlabs'),
        ]);
        expect(bypassTextTransform('airi-audio-server', settings), isTrue);
      });

      test(
        'does not bypass a matching enabled profile on a normal provider',
        () {
          final settings = _settings(
            'openai-audio-speech',
            'v1',
            <Map<String, dynamic>>[
              _profile('p1', 'P1', 'openai-audio-speech', ustEnabled: true),
            ],
          );
          expect(bypassTextTransform('openai-audio-speech', settings), isFalse);
        },
      );

      test('bypasses a normal provider whose UST resolves disabled', () {
        // ust_transform.dart:120 returns enabled:false for ust.enabled:false,
        // so the composed bypass must be true. A provider-id-only mutant
        // cannot produce this result.
        final settings = _settings('elevenlabs', 'v1', <Map<String, dynamic>>[
          _profile('p1', 'P1', 'elevenlabs', ustEnabled: false),
        ]);
        expect(bypassTextTransform('elevenlabs', settings), isTrue);
      });
    },
  );
}
