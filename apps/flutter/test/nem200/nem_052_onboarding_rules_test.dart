// SPDX-License-Identifier: MIT

// Deterministic edge-case unit tests for the frozen pure quick-start rules in
// `onboarding_rules.dart`. Scope is exactly that library's public API:
// `StarterCompanion`, `starterCompanions`, `starterCompanion`,
// `normalizeSpeechProviderId`, `companionVoice`, `initialLlmProvider`,
// `PacingPreset`, `pacingForTtftMs`.
//
// Coverage targets: entry ordering and lookup, the skip/next validation rules
// encoded by the catalog invariants and lookup fallbacks, unknown-id behaviour
// on every entry point, and edge-case drafts/companion values. No store, no
// daemon verb, no UI state.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/onboarding/onboarding_rules.dart';

StarterCompanion customCompanion({
  String id = 'custom',
  String name = 'Custom',
  String kokoroVoice = 'k-voice',
  String pocketTtsVoice = 'p-voice',
  String mossNanoVoice = 'm-voice',
}) =>
    StarterCompanion(
      id: id,
      name: name,
      title: name,
      tag: 'test',
      personality: 'test',
      personaCardId: id,
      vesselModelId: 'preset-test',
      kokoroVoice: kokoroVoice,
      pocketTtsVoice: pocketTtsVoice,
      mossNanoVoice: mossNanoVoice,
    );

void main() {
  group('starter catalog ordering and lookup', () {
    test('catalog is ordered ReLU, Aria, Lupin with unique ids', () {
      expect(starterCompanions.map((c) => c.id).toList(),
          <String>['default', 'aria', 'lupin']);
      expect(
        starterCompanions.map((c) => c.id).toSet().length,
        starterCompanions.length,
      );
    });

    test('lookup returns the identical entry for every catalog id', () {
      for (final companion in starterCompanions) {
        expect(
          identical(starterCompanion(companion.id), companion),
          isTrue,
          reason: companion.id,
        );
      }
    });

    test('unknown and case-variant ids return null without trimming or folding', () {
      for (final id in <String>[
        'unknown',
        '',
        ' ',
        '\t\n',
        'Default',
        'ARIA',
        'lupin ',
        ' aria',
        'defaul',
        'lupi',
        'aria2',
        'aria-default',
      ]) {
        expect(starterCompanion(id), isNull, reason: 'id=[$id]');
      }
    });

    test('the lookup does not fall back for empty or non-catalog ids', () {
      expect(starterCompanion(''), isNull);
      expect(starterCompanion('unknown'), isNull);
      // The Vue caller supplies the fallback; the library itself does not.
      final fallback = starterCompanion('unknown') ?? starterCompanions.first;
      expect(fallback.id, 'default');
      expect(fallback.name, 'ReLU');
    });
  });

  group('companion voice mapping', () {
    test('Pocket and Moss engines pick their own slot; everything else uses Kokoro', () {
      final companion = customCompanion();
      expect(companionVoice(companion, 'pocket-tts-local'), 'p-voice');
      expect(companionVoice(companion, 'moss-nano-local'), 'm-voice');
      expect(companionVoice(companion, 'kokoro-local'), 'k-voice');
      expect(companionVoice(companion, 'elevenlabs'), 'k-voice');
      expect(companionVoice(companion, ''), 'k-voice');
    });

    test('engine aliases are matched case-insensitively and anywhere in the id', () {
      final companion = customCompanion();
      expect(companionVoice(companion, 'Pocket French'), 'p-voice');
      expect(companionVoice(companion, 'MOSS-nano'), 'm-voice');
      expect(companionVoice(companion, 'Kokoros'), 'k-voice');
      expect(companionVoice(companion, 'My-Moss-Engine'), 'm-voice');
    });

    test('multi-engine ids resolve by normalize precedence, not position', () {
      final companion = customCompanion();
      expect(companionVoice(companion, 'moss-pocket'), 'p-voice');
      expect(companionVoice(companion, 'pocket-moss-kokoro'), 'k-voice');
      expect(companionVoice(companion, 'kokoro-moss'), 'k-voice');
    });

    test('Moss with an empty voice falls back to Pocket', () {
      final companion = customCompanion(mossNanoVoice: '');
      expect(companionVoice(companion, 'moss-nano-local'), 'p-voice');
      expect(companionVoice(companion, 'moss-tts'), 'p-voice');
      expect(companionVoice(companion, 'Pocket'), 'p-voice');
    });

    test('whitespace-only Moss voice counts as present and is returned verbatim', () {
      expect(
        companionVoice(customCompanion(mossNanoVoice: ' '), 'moss-nano-local'),
        ' ',
      );
    });

    test('empty pocket propagates to Pocket and Moss fallback but not Kokoro', () {
      final companion = customCompanion(
        pocketTtsVoice: '',
        mossNanoVoice: '',
      );
      expect(companionVoice(companion, 'pocket-tts-local'), '');
      expect(companionVoice(companion, 'moss-nano-local'), '');
      expect(companionVoice(companion, 'kokoro-local'), 'k-voice');
    });

    test('every catalog entry yields a non-empty voice on every engine kind', () {
      const engines = <String>[
        'kokoro-local',
        'pocket-tts-local',
        'moss-nano-local',
        'elevenlabs',
        '',
      ];
      for (final companion in starterCompanions) {
        for (final engine in engines) {
          expect(
            companionVoice(companion, engine).isNotEmpty,
            isTrue,
            reason: '${companion.id} on [$engine]',
          );
        }
      }
    });
  });

  group('normalizeSpeechProviderId edge cases', () {
    test('Kokoro beats Pocket and Moss regardless of position', () {
      expect(normalizeSpeechProviderId('moss-pocket-kokoro'), 'kokoro-local');
      expect(normalizeSpeechProviderId('kokoro-moss-pocket'), 'kokoro-local');
      expect(normalizeSpeechProviderId('pocket-moss-kokoro'), 'kokoro-local');
    });

    test('Pocket beats Moss when Kokoro is absent', () {
      expect(normalizeSpeechProviderId('moss-pocket'), 'pocket-tts-local');
      expect(normalizeSpeechProviderId('pocket-moss'), 'pocket-tts-local');
    });

    test('unknown ids come back byte-for-byte including padding and case', () {
      for (final id in <String>[
        ' OpenAI ',
        'ElevenLabs',
        '  ',
        'gpt-4o-mini-tts',
        'AZURE-SPEECH',
        '\tcloud\n',
        'koko',
        'pocke',
        'mosquito',
      ]) {
        expect(normalizeSpeechProviderId(id), id, reason: id);
      }
    });

    test('normalization is idempotent', () {
      for (final id in <String>[
        'kokoro-local',
        'KOKORO Q4',
        'pocket-tts-local',
        'My-Moss-Engine',
        'elevenlabs',
        '',
      ]) {
        final once = normalizeSpeechProviderId(id);
        expect(normalizeSpeechProviderId(once), once, reason: id);
      }
    });
  });

  group('initialLlmProvider skip/next validation rules', () {
    test('explicit non-empty draft wins over everything, verbatim', () {
      expect(
        initialLlmProvider('groq', true, <String>['web-llm', 'kilo']),
        'groq',
      );
      expect(initialLlmProvider('Groq', false, <String>[]), 'Groq');
      expect(initialLlmProvider(' groq ', true, <String>['web-llm']), ' groq ');
    });

    test('empty and null draft fall through to the platform/registry rules', () {
      expect(initialLlmProvider(null, true, <String>[]), 'apple-core-ai');
      expect(initialLlmProvider('', true, <String>[]), 'apple-core-ai');
      expect(initialLlmProvider('', false, <String>[]), 'openai');
      expect(initialLlmProvider('', false, <String>['kilo']), 'kilo');
    });

    test('native platform wins even when preferred ids are registered', () {
      expect(
        initialLlmProvider(null, true, <String>['webllm', 'kilo', 'groq']),
        'apple-core-ai',
      );
    });

    test('web-llm/webllm beats kilo and first provider at any position', () {
      expect(initialLlmProvider(null, false, <String>['kilo', 'web-llm']), 'web-llm');
      expect(initialLlmProvider(null, false, <String>['groq', 'webllm']), 'web-llm');
      expect(
        initialLlmProvider(null, false, <String>['', '', 'webllm']),
        'web-llm',
      );
    });

    test('web-llm matching is exact: case and padding variants are not preferred', () {
      for (final variant in <String>[
        'WEB-LLM',
        'Web-LLM',
        'WEBLLM',
        ' web-llm',
        'web-llm ',
        'web_llm',
      ]) {
        expect(
          initialLlmProvider(null, false, <String>['groq', variant]),
          'groq',
          reason: '[$variant]',
        );
      }
    });

    test('kilo beats first provider but loses to web-llm', () {
      expect(initialLlmProvider(null, false, <String>['groq', 'kilo']), 'kilo');
      expect(initialLlmProvider(null, false, <String>['kilo', 'openai']), 'kilo');
      expect(initialLlmProvider(null, false, <String>['kilo', 'web-llm']), 'web-llm');
    });

    test('empty first entry falls back to openai instead of the second entry', () {
      expect(initialLlmProvider(null, false, <String>['', 'groq']), 'openai');
      expect(initialLlmProvider(null, false, <String>['', 'kilo']), 'kilo');
      expect(initialLlmProvider(null, false, <String>['', 'webllm']), 'web-llm');
      expect(initialLlmProvider(null, false, <String>['']), 'openai');
    });

    test('empty registry falls back to openai', () {
      expect(initialLlmProvider(null, false, <String>[]), 'openai');
    });

    test('whitespace-only first provider is non-empty and returned verbatim', () {
      expect(initialLlmProvider(null, false, <String>[' ', 'groq']), ' ');
      expect(initialLlmProvider(null, false, <String>[' groq']), ' groq');
    });

    test('does not mutate the available providers list', () {
      final providers = <String>['groq', 'kilo', 'web-llm'];
      expect(initialLlmProvider(null, false, providers), 'web-llm');
      expect(providers, <String>['groq', 'kilo', 'web-llm']);
    });
  });

  group('PacingPreset and pacingForTtftMs', () {
    test('enum has three values in snappy, balanced, deep order with distinct ids', () {
      expect(PacingPreset.values.length, 3);
      expect(
        PacingPreset.values.map((p) => p.name).toList(),
        <String>['snappy', 'balanced', 'deep'],
      );
      final ids = <String>{};
      for (final preset in PacingPreset.values) {
        expect(preset.id, preset.name);
        expect(ids.add(preset.id), isTrue, reason: preset.id);
      }
    });

    test('exact TTFT boundaries: 799 snappy, 800/2500 balanced, 2501 deep', () {
      expect(pacingForTtftMs(799), PacingPreset.snappy);
      expect(pacingForTtftMs(800), PacingPreset.balanced);
      expect(pacingForTtftMs(2500), PacingPreset.balanced);
      expect(pacingForTtftMs(2501), PacingPreset.deep);
    });

    test('band interiors and extremes map to their preset', () {
      expect(pacingForTtftMs(0).id, 'snappy');
      expect(pacingForTtftMs(801).id, 'balanced');
      expect(pacingForTtftMs(2499).id, 'balanced');
      expect(pacingForTtftMs(100000).id, 'deep');
      expect(pacingForTtftMs(9223372036854775807).id, 'deep');
    });

    test('negative TTFT values are snappy', () {
      expect(pacingForTtftMs(-1), PacingPreset.snappy);
      expect(pacingForTtftMs(-2500), PacingPreset.snappy);
      expect(pacingForTtftMs(-9223372036854775807 - 1), PacingPreset.snappy);
    });

    test('mapping is monotonically non-decreasing with exactly two transitions', () {
      var previous = pacingForTtftMs(-1000).index;
      var transitions = 0;
      for (var ms = -999; ms <= 4000; ms++) {
        final index = pacingForTtftMs(ms).index;
        expect(index >= previous, isTrue, reason: '$ms ms');
        if (index != previous) transitions++;
        previous = index;
      }
      expect(transitions, 2);
      expect(previous, PacingPreset.deep.index);
    });
  });
}