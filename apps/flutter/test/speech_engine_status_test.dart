// SPDX-License-Identifier: GPL-3.0-or-later

// Unit tests for the speech engine-status projection: a client-side engine
// answer (loaded:false) must never read as a daemon-loaded/playing state,
// and the daemon's honest note passes through verbatim.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/speech/speech_engine_status.dart';

void main() {
  group('EngineLifecycleStatus', () {
    test('loaded:false reads as runs on device, note verbatim', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': 'ming3-local',
        'loaded': false,
        'note': 'ming3-local runs as a client-side on-device adapter',
      });
      expect(status.label, 'Runs on device');
      expect(status.detail, contains('client-side on-device adapter'));
      expect(status.label, isNot(contains('playing')));
    });

    test('unavailable engine drops loaded notes', () {
      final loadedA = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': 'kokoro-local',
        'loaded': true,
        'note': 'daemon-native Kokoro synthesizer handle built',
      });
      final unavailableB = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': 'unavailable-engine',
        'loaded': false,
      });
      expect(loadedA.loaded, isTrue);
      expect(unavailableB.providerId, 'unavailable-engine');
      expect(unavailableB.loaded, isFalse);
      expect(unavailableB.label, 'Runs on device');
      expect(unavailableB.detail, unavailableB.label);
      expect(unavailableB.detail, isNot(contains(loadedA.note)));
    });

    test('unknown engine id with missing status fields defaults safely', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'provider_id': 'unknown-engine-xyz',
      });
      expect(status.providerId, 'unknown-engine-xyz');
      expect(status.loaded, isFalse);
      expect(status.note, '');
      expect(status.label, 'Runs on device');
      expect(status.detail, status.label);
    });

    test('loaded:true (kokoro-local) reads as daemon loaded', () {
      final status = EngineLifecycleStatus.fromReply(<String, dynamic>{
        'providerId': 'kokoro-local',
        'loaded': true,
        'note': 'daemon-native Kokoro synthesizer handle built',
      });
      expect(status.label, 'Loaded (daemon)');
      expect(status.detail, contains('Kokoro'));
    });
  });

  group('isClientSideEngine', () {
    test('knows the client-side engines, bare and composite', () {
      expect(isClientSideEngine('web-llm'), isTrue);
      expect(isClientSideEngine('ming3-local:inst-1'), isTrue);
      expect(isClientSideEngine('whisper-local'), isTrue);
      expect(isClientSideEngine('kokoro-local'), isFalse);
      expect(isClientSideEngine('openai'), isFalse);
    });
  });
}
