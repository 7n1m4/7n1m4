// SPDX-License-Identifier: MIT
import 'dart:async';

import 'package:anima_control/speech/speech.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('LipSyncRmsData via speech barrel', () {
    test('toJson/fromJson round-trips all fields with wire keys', () {
      const data = LipSyncRmsData(
        actorId: 'pet',
        level: 0.42,
        seq: 7,
        tsMs: 1720000000123,
      );
      final json = data.toJson();
      expect(json, <String, dynamic>{
        'actor_id': 'pet',
        'level': 0.42,
        'seq': 7,
        'ts_ms': 1720000000123,
      });
      final restored = LipSyncRmsData.fromJson(json);
      expect(restored.actorId, 'pet');
      expect(restored.level, 0.42);
      expect(restored.seq, 7);
      expect(restored.tsMs, 1720000000123);
      expect(restored.toString(),
          'LipSyncRmsData(actorId: pet, level: 0.42, seq: 7, tsMs: 1720000000123)');
    });

    test('fromJson coerces num level/seq/ts_ms', () {
      final restored = LipSyncRmsData.fromJson(<String, dynamic>{
        'actor_id': 'a',
        'level': 1,
        'seq': 2.0,
        'ts_ms': 3.0,
      });
      expect(restored.level, 1.0);
      expect(restored.seq, 2);
      expect(restored.tsMs, 3);
    });
  });

  group('MemoryPcmSource via speech barrel', () {
    test('exposes config and yields configured samples in order', () async {
      final source = MemoryPcmSource(
        sampleRate: 22050,
        channels: 2,
        samples: const <double>[0.0, 0.5, -0.5, 1.0],
      );
      expect(source.sampleRate, 22050);
      expect(source.channels, 2);
      expect(await source.open().toList(), <double>[0.0, 0.5, -0.5, 1.0]);
    });

    test('empty source yields no samples', () async {
      final source = MemoryPcmSource(
        sampleRate: 16000,
        channels: 1,
        samples: const <double>[],
      );
      expect(await source.open().toList(), isEmpty);
    });

    test('AbortHandle flips isAborted after abort()', () {
      final handle = AbortHandle();
      expect(handle.isAborted, isFalse);
      handle.abort();
      expect(handle.isAborted, isTrue);
    });
  });

  group('SpeechIntentQueue via speech barrel', () {
    test('higher priority pending intent runs before lower priority', () async {
      final calls = <String>[];
      final gate = Completer<void>();
      final queue = SpeechIntentQueue(
        sink: (text, {AbortHandle? abort}) async {
          calls.add(text);
          if (text == 'first') await gate.future;
        },
      );

      final first = queue.openIntent(text: 'first', intentId: 'i1');
      queue.openIntent(text: 'low', intentId: 'i2', priority: 10);
      queue.openIntent(text: 'high', intentId: 'i3', priority: 200);

      await pumpEventQueue();
      expect(calls, <String>['first']);
      expect(first.priority, 100);

      gate.complete();
      await pumpEventQueue();
      await pumpEventQueue();
      expect(calls, <String>['first', 'high', 'low']);
    });

    test('cancelIntent aborts and prevents queued intent from running', () async {
      final calls = <String>[];
      final gate = Completer<void>();
      final queue = SpeechIntentQueue(
        sink: (text, {AbortHandle? abort}) async {
          calls.add(text);
          if (text == 'first') await gate.future;
        },
      );

      queue.openIntent(text: 'first', intentId: 'i1');
      final queued = queue.openIntent(text: 'second', intentId: 'i2');
      queue.cancelIntent('i2');
      expect(queued.canceled, isTrue);
      expect(queued.abort.isAborted, isTrue);

      gate.complete();
      await pumpEventQueue();
      await pumpEventQueue();
      expect(calls, <String>['first']);
    });

    test('resolveSpeechPriority maps named/null/numeric priorities', () {
      expect(resolveSpeechPriority(null), 100);
      expect(resolveSpeechPriority(42), 42);
      expect(resolveSpeechPriority(SpeechPriority.high), greaterThan(100));
      expect(resolveSpeechPriority(SpeechPriority.low), lessThan(100));
      expect(resolveSpeechPriority('critical'),
          resolveSpeechPriority(SpeechPriority.critical));
    });
  });

  group('applyUstTransform via speech barrel', () {
    test('null options is exact passthrough', () {
      const input = r'*smiles* hello';
      expect(applyUstTransform(input), input);
    });

    test('flatten asterisks strips markers but keeps inner text', () {
      const options = UstOptions(
        asterisks: UstBracketAction.flatten,
        stripEmojis: false,
        tildeReplacement: null,
      );
      expect(applyUstTransform('*smiles* hello', options), 'smiles hello');
      expect(applyUstTransform('plain text', options), 'plain text');
    });

    test('mute asterisks drops bracketed direction, keeps arithmetic', () {
      const options = UstOptions(
        asterisks: UstBracketAction.mute,
        stripEmojis: false,
        tildeReplacement: null,
      );
      expect(
          applyUstTransform('*smiles* 2 * 3 = 6', options), '2 * 3 = 6');
    });

    test('default options mute code blocks', () {
      const input = 'Start\n```bash\npnpm dev\n```\nDone';
      expect(applyUstTransform(input, const UstOptions()), 'Start\n\nDone');
    });
  });
}
