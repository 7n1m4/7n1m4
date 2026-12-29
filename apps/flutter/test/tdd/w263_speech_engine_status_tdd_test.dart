// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/speech/speech_engine_status.dart';

void main() {
  group('EngineLifecycleStatus const constructor', () {
    test('stores fields verbatim, loaded true label/detail', () {
      const s = EngineLifecycleStatus(providerId: 'x', loaded: true, note: 'n');
      expect(s.providerId, 'x');
      expect(s.loaded, isTrue);
      expect(s.note, 'n');
      expect(s.label, 'Loaded (daemon)');
      expect(s.detail, 'n');
    });
    test('loaded true empty note falls back to label', () {
      const s = EngineLifecycleStatus(providerId: 'kokoro-local', loaded: true, note: '');
      expect(s.label, 'Loaded (daemon)');
      expect(s.detail, 'Loaded (daemon)');
    });
    test('loaded false empty note falls back to on-device label, never playing/loaded', () {
      const s = EngineLifecycleStatus(providerId: 'web-llm', loaded: false, note: '');
      expect(s.label, 'Runs on device');
      expect(s.detail, 'Runs on device');
      expect(s.label.toLowerCase(), isNot(contains('playing')));
      expect(s.label.toLowerCase(), isNot(contains('loaded')));
    });
    test('whitespace-only note is used verbatim as detail (isNotEmpty only)', () {
      const s = EngineLifecycleStatus(providerId: 'web-llm', loaded: false, note: ' ');
      expect(s.detail, ' ');
    });
    test('empty providerId allowed', () {
      const s = EngineLifecycleStatus(providerId: '', loaded: false, note: '');
      expect(s.providerId, '');
      expect(isClientSideEngine(s.providerId), isFalse);
    });
  });

  group('EngineLifecycleStatus.fromReply parsing', () {
    test('empty map defaults', () {
      final s = EngineLifecycleStatus.fromReply(<String, dynamic>{});
      expect(s.providerId, '');
      expect(s.loaded, isFalse);
      expect(s.note, '');
      expect(s.detail, 'Runs on device');
    });
    test('providerId takes precedence over provider_id', () {
      final s = EngineLifecycleStatus.fromReply({'providerId': 'a', 'provider_id': 'b'});
      expect(s.providerId, 'a');
    });
    test('null providerId falls through to provider_id', () {
      final s = EngineLifecycleStatus.fromReply({'providerId': null, 'provider_id': 'b'});
      expect(s.providerId, 'b');
    });
    test('both ids null yields empty', () {
      final s = EngineLifecycleStatus.fromReply({'providerId': null, 'provider_id': null, 'note': null});
      expect(s.providerId, '');
      expect(s.note, '');
    });
    test('non-string providerId/note coerced via toString', () {
      final s = EngineLifecycleStatus.fromReply({'providerId': 42, 'loaded': true, 'note': 7});
      expect(s.providerId, '42');
      expect(s.note, '7');
    });
    test('bool providerId coerced', () {
      final s = EngineLifecycleStatus.fromReply({'providerId': true});
      expect(s.providerId, 'true');
    });
    // loaded is strict == true
    for (final entry in <String, Object?>{
      'bool true': true,
      'bool false': false,
      'int 1': 1,
      'int 0': 0,
      'string true': 'true',
      'string True': 'True',
      'null': null,
      'list': <int>[1],
      'list empty': <int>[],
    }.entries) {
      test('loaded from ${entry.key} is ${entry.value == true}', () {
        final s = EngineLifecycleStatus.fromReply({'providerId': 'x', 'loaded': entry.value});
        expect(s.loaded, entry.value == true);
        expect(s.label, entry.value == true ? 'Loaded (daemon)' : 'Runs on device');
      });
    }
    test('missing loaded defaults false', () {
      expect(EngineLifecycleStatus.fromReply({'providerId': 'x'}).loaded, isFalse);
    });
    test('note preserved verbatim incl whitespace/newlines', () {
      final s = EngineLifecycleStatus.fromReply({'providerId': 'x', 'note': '  a\nb  '});
      expect(s.note, '  a\nb  ');
      expect(s.detail, '  a\nb  ');
    });
    test('unrelated keys ignored', () {
      final s = EngineLifecycleStatus.fromReply({'providerId': 'x', 'loaded': true, 'extra': 1});
      expect(s.providerId, 'x');
      expect(s.loaded, isTrue);
    });
  });

  group('clientSideEngines set', () {
    test('exact contents', () {
      expect(clientSideEngines, {
        'moss-nano-local', 'pocket-tts-local', 'ming3-local', 'whisper-local',
        'web-rwkv', 'web-llm', 'apple-core-ai', 'moondream-local', 'blip-local',
      });
      expect(clientSideEngines.length, 9);
    });
    test('server engines absent', () {
      for (final id in ['kokoro-local', 'openai', 'openai-audio-speech', 'airi-audio-server', '']) {
        expect(clientSideEngines.contains(id), isFalse, reason: id);
      }
    });
  });

  group('isClientSideEngine', () {
    test('all nine bare ids true', () {
      for (final id in clientSideEngines) {
        expect(isClientSideEngine(id), isTrue, reason: id);
      }
    });
    test('composite ids: bare is segment before first colon', () {
      expect(isClientSideEngine('moss-nano-local:inst-2'), isTrue);
      expect(isClientSideEngine('web-llm:a:b:c'), isTrue);
      expect(isClientSideEngine('web-llm:'), isTrue);
      expect(isClientSideEngine('kokoro-local:inst'), isFalse);
      expect(isClientSideEngine(':web-llm'), isFalse); // bare is ''
      expect(isClientSideEngine(':'), isFalse);
      expect(isClientSideEngine('::'), isFalse);
    });
    test('whitespace trimmed on bare segment', () {
      expect(isClientSideEngine('  web-llm  '), isTrue);
      expect(isClientSideEngine('\tming3-local\n'), isTrue);
      expect(isClientSideEngine(' web-llm : inst'), isTrue);
      expect(isClientSideEngine(' kokoro-local '), isFalse);
      expect(isClientSideEngine('   '), isFalse);
    });
    test('empty string false', () {
      expect(isClientSideEngine(''), isFalse);
    });
    test('case sensitive: no lowercasing', () {
      expect(isClientSideEngine('WEB-LLM'), isFalse);
      expect(isClientSideEngine('Web-Llm'), isFalse);
      expect(isClientSideEngine('MOSS-NANO-LOCAL'), isFalse);
    });
    test('no substring/prefix/suffix matching', () {
      expect(isClientSideEngine('web-llm-extra'), isFalse);
      expect(isClientSideEngine('my-web-llm'), isFalse);
      expect(isClientSideEngine('web'), isFalse);
      expect(isClientSideEngine('llm'), isFalse);
      expect(isClientSideEngine('whisper'), isFalse);
      expect(isClientSideEngine('whisper-local-2'), isFalse);
    });
    test('unknown/server ids false', () {
      for (final id in ['kokoro-local', 'openai-audio-speech', 'openai-compatible-audio-speech', 'unknown-engine-xyz', 'speech']) {
        expect(isClientSideEngine(id), isFalse, reason: id);
      }
    });
    test('internal whitespace not collapsed', () {
      expect(isClientSideEngine('web -llm'), isFalse);
      expect(isClientSideEngine('web- llm'), isFalse);
    });
  });
}
