// SPDX-License-Identifier: MIT

// Deterministic unit tests for the speech engine-status projection edge
// cases: available/unavailable/error states, reason text, equality, and the
// `fromReply` parsing helpers.

import 'package:anima_control/features/speech/speech_engine_status.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('EngineLifecycleStatus constructor', () {
    test('loaded true daemon handle stores fields verbatim', () {
      const status = EngineLifecycleStatus(
        providerId: 'kokoro-local',
        loaded: true,
        note: 'daemon-native Kokoro synthesizer handle built',
      );
      expect(status.providerId, 'kokoro-local');
      expect(status.loaded, isTrue);
      expect(status.note, 'daemon-native Kokoro synthesizer handle built');
    });

    test('loaded false client-side engine stores fields verbatim', () {
      const status = EngineLifecycleStatus(
        providerId: 'ming3-local',
        loaded: false,
        note: 'runs as a client-side on-device adapter',
      );
      expect(status.providerId, 'ming3-local');
      expect(status.loaded, isFalse);
      expect(status.note, 'runs as a client-side on-device adapter');
    });

    test('empty note falls back to label regardless of loaded', () {
      const loaded = EngineLifecycleStatus(
        providerId: 'kokoro-local',
        loaded: true,
        note: '',
      );
      expect(loaded.detail, loaded.label);
      expect(loaded.label, 'Loaded (daemon)');

      const unloaded = EngineLifecycleStatus(
        providerId: 'ming3-local',
        loaded: false,
        note: '',
      );
      expect(unloaded.detail, unloaded.label);
      expect(unloaded.label, 'Runs on device');
    });

    test('whitespace-only note is used verbatim as detail (isNotEmpty only)', () {
      const status = EngineLifecycleStatus(
        providerId: 'whisper-local',
        loaded: false,
        note: '   ',
      );
      expect(status.detail, '   ');
      expect(status.label, 'Runs on device');
      expect(status.detail, isNot(status.label));
    });

    test('empty providerId is allowed', () {
      const status = EngineLifecycleStatus(
        providerId: '',
        loaded: false,
        note: '',
      );
      expect(status.providerId, '');
      expect(status.label, 'Runs on device');
      expect(status.detail, status.label);
    });
  });

  group('EngineLifecycleStatus.fromReply parsing', () {
    test('empty map defaults safely', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{});
      expect(status.providerId, '');
      expect(status.loaded, isFalse);
      expect(status.note, '');
      expect(status.label, 'Runs on device');
      expect(status.detail, status.label);
    });

    test('providerId key takes precedence over provider_id', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': 'by-providerId',
        'provider_id': 'by-provider_id',
      });
      expect(status.providerId, 'by-providerId');
    });

    test('null providerId falls through to provider_id', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': null,
        'provider_id': 'fallback-id',
      });
      expect(status.providerId, 'fallback-id');
    });

    test('both ids null yields empty string', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': null,
        'provider_id': null,
      });
      expect(status.providerId, '');
    });

    test('non-string providerId and note are coerced via toString', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': 123,
        'loaded': true,
        'note': 999,
      });
      expect(status.providerId, '123');
      expect(status.note, '999');
      expect(status.loaded, isTrue);
    });

    test('loaded is strict equality to true (truthy non-true values fail)', () {
      expect(
        EngineLifecycleStatus.fromReply(<String, dynamic>{
          'providerId': 'x',
          'loaded': 1,
        }).loaded,
        isFalse,
      );
      expect(
        EngineLifecycleStatus.fromReply(<String, dynamic>{
          'providerId': 'x',
          'loaded': 'true',
        }).loaded,
        isFalse,
      );
      expect(
        EngineLifecycleStatus.fromReply(<String, dynamic>{
          'providerId': 'x',
          'loaded': true,
        }).loaded,
        isTrue,
      );
    });

    test('missing loaded defaults false', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': 'x',
        'note': 'note',
      });
      expect(status.loaded, isFalse);
    });

    test('note preserved verbatim incl whitespace and newlines', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': 'x',
        'loaded': false,
        'note': '  spaced \n newline  ',
      });
      expect(status.note, '  spaced \n newline  ');
      expect(status.detail, '  spaced \n newline  ');
    });

    test('unrelated keys are ignored', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': 'x',
        'loaded': true,
        'note': 'n',
        'unrelated': 'ignored',
        'extra': 42,
      });
      expect(status.providerId, 'x');
      expect(status.loaded, isTrue);
      expect(status.note, 'n');
    });

    test('error reply with no note falls back to label', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': 'broken-engine',
        'loaded': false,
      });
      expect(status.label, 'Runs on device');
      expect(status.detail, 'Runs on device');
      expect(status.label, isNot(contains('playing')));
    });
  });

  group('clientSideEngines set', () {
    test('contains all documented client-side engines', () {
      expect(clientSideEngines.contains('moss-nano-local'), isTrue);
      expect(clientSideEngines.contains('pocket-tts-local'), isTrue);
      expect(clientSideEngines.contains('ming3-local'), isTrue);
      expect(clientSideEngines.contains('whisper-local'), isTrue);
      expect(clientSideEngines.contains('web-rwkv'), isTrue);
      expect(clientSideEngines.contains('web-llm'), isTrue);
      expect(clientSideEngines.contains('apple-core-ai'), isTrue);
      expect(clientSideEngines.contains('moondream-local'), isTrue);
      expect(clientSideEngines.contains('blip-local'), isTrue);
    });

    test('does not contain daemon-native kokoro-local', () {
      expect(clientSideEngines.contains('kokoro-local'), isFalse);
    });
  });

  group('isClientSideEngine', () {
    test('bare client-side ids are recognized', () {
      expect(isClientSideEngine('web-llm'), isTrue);
      expect(isClientSideEngine('ming3-local'), isTrue);
      expect(isClientSideEngine('whisper-local'), isTrue);
    });

    test('composite ids resolve their bare prefix', () {
      expect(isClientSideEngine('ming3-local:inst-1'), isTrue);
      expect(isClientSideEngine('web-llm:session-42'), isTrue);
    });

    test('non-client-side ids return false', () {
      expect(isClientSideEngine('kokoro-local'), isFalse);
      expect(isClientSideEngine('openai'), isFalse);
      expect(isClientSideEngine(''), isFalse);
    });
  });
}
