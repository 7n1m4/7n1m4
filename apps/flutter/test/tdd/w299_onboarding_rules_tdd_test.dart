// SPDX-License-Identifier: MIT

// Boundary / edge-case tests for the pure onboarding quick-start rules.
// Complements onboarding_rules_parity_test.dart (exact Vue catalog pins) by
// pinning consumer-visible quirks the parity table does not cover: case
// sensitivity, whitespace handling, substring precedence, scan ordering and
// catalog invariants.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/onboarding/onboarding_rules.dart';

StarterCompanion custom({
  String kokoro = 'k-voice',
  String pocket = 'p-voice',
  String moss = 'm-voice',
}) => StarterCompanion(
  id: 'custom',
  name: 'Custom',
  title: 'Custom',
  tag: 'test',
  personality: 'test',
  personaCardId: 'custom',
  vesselModelId: 'preset-test',
  kokoroVoice: kokoro,
  pocketTtsVoice: pocket,
  mossNanoVoice: moss,
);

void main() {
  group('starterCompanion lookup', () {
    test('every catalog id resolves to the identical catalog entry', () {
      for (final companion in starterCompanions) {
        expect(identical(starterCompanion(companion.id), companion), isTrue);
      }
    });

    test('unknown, empty and whitespace ids return null', () {
      for (final id in <String>['unknown', '', ' ', '   ', '\t\n']) {
        expect(starterCompanion(id), isNull, reason: 'id=[$id]');
      }
    });

    test('lookup is exact: case, padding and affixes are not trimmed', () {
      for (final id in <String>[
        'Default',
        'DEFAULT',
        'ARIA',
        'Lupin',
        ' aria',
        'aria ',
        ' aria ',
        'default\n',
        'ar',
        'aria2',
        '2aria',
        'default-default',
      ]) {
        expect(starterCompanion(id), isNull, reason: 'id=[$id]');
      }
    });

    test('partial ids do not match any catalog entry', () {
      expect(starterCompanion('a'), isNull);
      expect(starterCompanion('lupi'), isNull);
      expect(starterCompanion('defaul'), isNull);
    });
  });

  group('starter catalog invariants', () {
    test('has exactly three entries in Vue declaration order', () {
      expect(starterCompanions.length, 3);
      expect(
        starterCompanions.map((c) => c.id).toList(),
        <String>['default', 'aria', 'lupin'],
      );
    });

    test('ids, names and vessel models are unique across the catalog', () {
      expect(starterCompanions.map((c) => c.id).toSet().length, 3);
      expect(starterCompanions.map((c) => c.name).toSet().length, 3);
      expect(starterCompanions.map((c) => c.vesselModelId).toSet().length, 3);
    });

    test('personaCardId mirrors the catalog id for every entry', () {
      for (final companion in starterCompanions) {
        expect(companion.personaCardId, companion.id, reason: companion.id);
      }
    });

    test('every catalog field is non-empty', () {
      for (final c in starterCompanions) {
        final fields = <String>[
          c.id,
          c.name,
          c.title,
          c.tag,
          c.personality,
          c.personaCardId,
          c.vesselModelId,
          c.kokoroVoice,
          c.pocketTtsVoice,
          c.mossNanoVoice,
        ];
        expect(fields.every((f) => f.isNotEmpty), isTrue, reason: c.id);
        expect(fields.every((f) => f.trim().isNotEmpty), isTrue, reason: c.id);
      }
    });

    test('kokoro voices are the pinned distinct set', () {
      expect(
        starterCompanions.map((c) => c.kokoroVoice).toSet(),
        <String>{'af_bella', 'af_sarah', 'af_nicole'},
      );
    });

    test('pocket and moss voices coincide and differ from kokoro per entry', () {
      for (final c in starterCompanions) {
        expect(c.mossNanoVoice, c.pocketTtsVoice, reason: c.id);
        expect(c.pocketTtsVoice, isNot(c.kokoroVoice), reason: c.id);
      }
      expect(
        starterCompanions.map((c) => c.pocketTtsVoice).toSet(),
        <String>{'airi_relu', 'airi_aria', 'airi_lupin'},
      );
    });

    test('name and title agree for every catalog entry', () {
      for (final c in starterCompanions) {
        expect(c.title, c.name, reason: c.id);
      }
    });
  });

  group('normalizeSpeechProviderId', () {
    test('precedence is Kokoro over Pocket over Moss regardless of position', () {
      const cases = <(String, String)>[
        ('moss-pocket-kokoro', 'kokoro-local'),
        ('kokoro-moss-pocket', 'kokoro-local'),
        ('pocket-moss-kokoro', 'kokoro-local'),
        ('pocket-kokoro', 'kokoro-local'),
        ('moss-kokoro', 'kokoro-local'),
        ('moss-pocket', 'pocket-tts-local'),
        ('pocket-moss', 'pocket-tts-local'),
      ];
      for (final (input, expected) in cases) {
        expect(normalizeSpeechProviderId(input), expected, reason: input);
      }
    });

    test('matching is a case-insensitive substring anywhere in the id', () {
      const cases = <(String, String)>[
        ('XXKOKOROYY', 'kokoro-local'),
        ('KoKoRo-local', 'kokoro-local'),
        ('my-POCKET-engine', 'pocket-tts-local'),
        ('theMOSSvoice', 'moss-nano-local'),
        ('_kokoro_', 'kokoro-local'),
        ('123pocket456', 'pocket-tts-local'),
        ('☃moss☃', 'moss-nano-local'),
      ];
      for (final (input, expected) in cases) {
        expect(normalizeSpeechProviderId(input), expected, reason: input);
      }
    });

    test('engine names embedded inside longer words still match', () {
      expect(normalizeSpeechProviderId('pocketbook'), 'pocket-tts-local');
      expect(normalizeSpeechProviderId('kokoros'), 'kokoro-local');
      expect(normalizeSpeechProviderId('mossy'), 'moss-nano-local');
    });

    test('near misses without the full engine name stay verbatim', () {
      for (final input in <String>[
        'koko',
        'kokor',
        'ko koro',
        'pocke',
        'poket',
        'mos',
        'moss'.replaceAll('ss', 's'),
        'mosquito',
        'kokoro'.replaceAll('ko', 'k o'),
      ]) {
        expect(normalizeSpeechProviderId(input), input, reason: input);
      }
    });

    test('unknown ids are returned byte-for-byte, including padding and case', () {
      for (final input in <String>[
        ' OpenAI ',
        'ElevenLabs',
        '  ',
        ' ',
        'gpt-4o-mini-tts',
        'AZURE-SPEECH',
        '\tcloud\n',
      ]) {
        expect(normalizeSpeechProviderId(input), input);
      }
    });

    test('normalization is idempotent for canonical and alias inputs', () {
      const inputs = <String>[
        'kokoro-local',
        'KOKORO Q4',
        'pocket-tts-local',
        'Pocket English',
        'moss-nano-local',
        'My-Moss-Engine',
        'moss-pocket-kokoro',
        'elevenlabs',
        '',
      ];
      for (final input in inputs) {
        final once = normalizeSpeechProviderId(input);
        expect(normalizeSpeechProviderId(once), once, reason: input);
      }
    });
  });

  group('companionVoice', () {
    test('routes each canonical engine to its distinct custom voice', () {
      final c = custom();
      expect(companionVoice(c, 'kokoro-local'), 'k-voice');
      expect(companionVoice(c, 'pocket-tts-local'), 'p-voice');
      expect(companionVoice(c, 'moss-nano-local'), 'm-voice');
    });

    test('unknown, cloud, empty and whitespace engines use the kokoro voice', () {
      final c = custom();
      for (final engine in <String>[
        'elevenlabs',
        'openai',
        'azure-speech',
        '',
        '   ',
        'unknown-engine',
      ]) {
        expect(companionVoice(c, engine), 'k-voice', reason: '[$engine]');
      }
    });

    test('engine matching is case-insensitive through normalization', () {
      final c = custom();
      expect(companionVoice(c, 'POCKET-TTS-LOCAL'), 'p-voice');
      expect(companionVoice(c, 'Moss-Nano-Local'), 'm-voice');
      expect(companionVoice(c, 'KOKORO-LOCAL'), 'k-voice');
    });

    test('multi-engine ids resolve by normalize precedence, not position', () {
      final c = custom();
      expect(companionVoice(c, 'moss-pocket'), 'p-voice');
      expect(companionVoice(c, 'pocket-moss'), 'p-voice');
      expect(companionVoice(c, 'moss-pocket-kokoro'), 'k-voice');
      expect(companionVoice(c, 'kokoro-moss'), 'k-voice');
    });

    test('empty moss voice falls back to pocket for every moss alias', () {
      final c = custom(moss: '');
      for (final engine in <String>[
        'moss-nano-local',
        'moss-tts',
        'MOSS',
        'my-moss-engine',
      ]) {
        expect(companionVoice(c, engine), 'p-voice', reason: engine);
      }
    });

    test('whitespace-only moss voice counts as present and is returned', () {
      expect(companionVoice(custom(moss: ' '), 'moss-nano-local'), ' ');
    });

    test('empty pocket voice propagates to pocket and moss-fallback slots', () {
      final c = custom(pocket: '', moss: '');
      expect(companionVoice(c, 'pocket-tts-local'), '');
      expect(companionVoice(c, 'moss-nano-local'), '');
      expect(companionVoice(c, 'kokoro-local'), 'k-voice');
    });

    test('catalog companions yield a non-empty voice on every engine kind', () {
      const engines = <String>[
        'kokoro-local',
        'pocket-tts-local',
        'moss-nano-local',
        'elevenlabs',
        '',
      ];
      for (final c in starterCompanions) {
        for (final engine in engines) {
          expect(
            companionVoice(c, engine).isNotEmpty,
            isTrue,
            reason: '${c.id} on [$engine]',
          );
        }
      }
    });
  });

  group('initialLlmProvider', () {
    test('whitespace-only and padded drafts win verbatim (no trim)', () {
      expect(initialLlmProvider(' ', false, <String>['kilo']), ' ');
      expect(initialLlmProvider(' groq ', true, <String>[]), ' groq ');
      expect(initialLlmProvider('Groq', false, <String>['kilo']), 'Groq');
    });

    test('draft wins over native, preferred ids, first provider and empty list', () {
      expect(
        initialLlmProvider('custom', true, <String>['web-llm', 'kilo']),
        'custom',
      );
      expect(initialLlmProvider('custom', false, <String>[]), 'custom');
    });

    test('empty-string draft behaves like null on every later branch', () {
      expect(initialLlmProvider('', true, <String>[]), 'apple-core-ai');
      expect(initialLlmProvider('', false, <String>['kilo']), 'kilo');
      expect(initialLlmProvider('', false, <String>[]), 'openai');
      expect(
        initialLlmProvider('', false, <String>['', 'groq']),
        'openai',
      );
    });

    test('native wins even with an empty registry or preferred ids present', () {
      expect(initialLlmProvider(null, true, <String>[]), 'apple-core-ai');
      expect(
        initialLlmProvider(null, true, <String>['webllm', 'kilo', 'groq']),
        'apple-core-ai',
      );
    });

    test('web-llm scan finds the id at any position and beats kilo in any order', () {
      expect(
        initialLlmProvider(null, false, <String>['kilo', 'web-llm']),
        'web-llm',
      );
      expect(
        initialLlmProvider(null, false, <String>['groq', 'anthropic', 'web-llm']),
        'web-llm',
      );
      expect(
        initialLlmProvider(null, false, <String>['kilo', 'webllm']),
        'web-llm',
      );
      expect(
        initialLlmProvider(null, false, <String>['', '', 'webllm']),
        'web-llm',
      );
    });

    test('web-llm matching is exact: case and padding variants do not match', () {
      for (final variant in <String>[
        'WEB-LLM',
        'Web-LLM',
        'WEBLLM',
        'Webllm',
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

    test('kilo matching is exact and located anywhere in the list', () {
      expect(
        initialLlmProvider(null, false, <String>['groq', 'anthropic', 'kilo']),
        'kilo',
      );
      for (final variant in <String>['KILO', 'Kilo', ' kilo', 'kilo ', 'kilos']) {
        expect(
          initialLlmProvider(null, false, <String>['groq', variant]),
          'groq',
          reason: '[$variant]',
        );
      }
    });

    test('preferred scan runs before the empty-first fallback', () {
      expect(initialLlmProvider(null, false, <String>['', 'kilo']), 'kilo');
      expect(
        initialLlmProvider(null, false, <String>['', 'webllm']),
        'web-llm',
      );
      expect(
        initialLlmProvider(null, false, <String>['', 'groq']),
        'openai',
      );
    });

    test('whitespace first provider is non-empty and returned verbatim', () {
      expect(initialLlmProvider(null, false, <String>[' ', 'groq']), ' ');
      expect(initialLlmProvider(null, false, <String>[' groq']), ' groq');
    });

    test('single-entry registries resolve through each branch', () {
      expect(initialLlmProvider(null, false, <String>['groq']), 'groq');
      expect(initialLlmProvider(null, false, <String>['kilo']), 'kilo');
      expect(initialLlmProvider(null, false, <String>['web-llm']), 'web-llm');
      expect(initialLlmProvider(null, false, <String>['webllm']), 'web-llm');
      expect(initialLlmProvider(null, false, <String>['']), 'openai');
    });

    test('does not mutate the available providers list', () {
      final providers = <String>['groq', 'kilo', 'web-llm'];
      expect(initialLlmProvider(null, false, providers), 'web-llm');
      expect(providers, <String>['groq', 'kilo', 'web-llm']);
    });
  });

  group('PacingPreset', () {
    test('has exactly three values in snappy, balanced, deep order', () {
      expect(PacingPreset.values.length, 3);
      expect(
        PacingPreset.values.map((p) => p.name).toList(),
        <String>['snappy', 'balanced', 'deep'],
      );
    });

    test('id equals the enum name and all ids are distinct', () {
      final ids = <String>{};
      for (final preset in PacingPreset.values) {
        expect(preset.id, preset.name);
        expect(ids.add(preset.id), isTrue, reason: preset.id);
      }
      expect(ids, <String>{'snappy', 'balanced', 'deep'});
    });
  });

  group('pacingForTtftMs', () {
    test('negative ttft values are snappy, including the int64 minimum', () {
      for (final ms in <int>[-1, -799, -800, -2500, -1000000]) {
        expect(pacingForTtftMs(ms), PacingPreset.snappy, reason: '$ms');
      }
      expect(
        pacingForTtftMs(-9223372036854775807 - 1),
        PacingPreset.snappy,
      );
    });

    test('exact thresholds: 799 snappy, 800/2500 balanced, 2501 deep', () {
      expect(pacingForTtftMs(799), PacingPreset.snappy);
      expect(pacingForTtftMs(800), PacingPreset.balanced);
      expect(pacingForTtftMs(2500), PacingPreset.balanced);
      expect(pacingForTtftMs(2501), PacingPreset.deep);
    });

    test('band interiors and extremes map to their preset', () {
      expect(pacingForTtftMs(0).id, 'snappy');
      expect(pacingForTtftMs(1).id, 'snappy');
      expect(pacingForTtftMs(801).id, 'balanced');
      expect(pacingForTtftMs(1650).id, 'balanced');
      expect(pacingForTtftMs(2499).id, 'balanced');
      expect(pacingForTtftMs(100000).id, 'deep');
      expect(pacingForTtftMs(9223372036854775807).id, 'deep');
    });

    test('preset is monotonically non-decreasing across a wide sweep', () {
      var previousIndex = -1;
      for (var ms = -1000; ms <= 4000; ms++) {
        final index = pacingForTtftMs(ms).index;
        expect(index >= previousIndex, isTrue, reason: '$ms ms');
        previousIndex = index;
      }
      expect(previousIndex, PacingPreset.deep.index);
    });

    test('only two transition points exist in the sweep range', () {
      PacingPreset? previous;
      var transitions = 0;
      for (var ms = -1000; ms <= 4000; ms++) {
        final preset = pacingForTtftMs(ms);
        if (previous != null && preset != previous) transitions++;
        previous = preset;
      }
      expect(transitions, 2);
    });
  });
}
