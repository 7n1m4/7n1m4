// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/speech/viseme_analyzer.dart';

void main() {
  group('LipSyncRmsData edge cases', () {
    test('toJson emits exactly the frozen 4 wire keys and drops visemes', () {
      final visemes = VisemeWeights(aa: 0.8, oh: 0.2);
      final data = LipSyncRmsData(
        actorId: 'actor-7',
        level: 0.5,
        seq: 123,
        tsMs: 1700000000000,
        visemes: visemes,
      );

      final json = data.toJson();
      expect(json, {
        'actor_id': 'actor-7',
        'level': 0.5,
        'seq': 123,
        'ts_ms': 1700000000000,
      });
      expect(json.length, 4);
      expect(json.containsKey('visemes'), isFalse);
      expect(data.visemes, same(visemes));
    });

    test('visemes is optional and defaults to null', () {
      const data = LipSyncRmsData(
        actorId: 'a',
        level: 0.1,
        seq: 1,
        tsMs: 2,
      );
      expect(data.visemes, isNull);
    });

    test('fromJson drops visemes because it is not a wire key', () {
      final json = <String, dynamic>{
        'actor_id': 'a',
        'level': 0.5,
        'seq': 1,
        'ts_ms': 2,
        'visemes': {'aa': 0.5},
      };
      final data = LipSyncRmsData.fromJson(json);
      expect(data.visemes, isNull);
      expect(data.toJson().length, 4);
    });

    test('equality is identity-based, not value-based', () {
      final actor = String.fromCharCodes('a'.codeUnits);
      const level = 0.1;
      final a = LipSyncRmsData(actorId: actor, level: level, seq: 1, tsMs: 2);
      final b = LipSyncRmsData(actorId: actor, level: level, seq: 1, tsMs: 2);
      expect(a, isNot(equals(b)));
      expect(a, equals(a));
    });

    test('boundary RMS, seq and tsMs values are stored verbatim', () {
      const zero = LipSyncRmsData(
        actorId: 'a', level: 0.0, seq: 0, tsMs: 0,
      );
      expect(zero.level, 0.0);
      expect(zero.seq, 0);
      expect(zero.tsMs, 0);

      const extreme = LipSyncRmsData(
        actorId: 'a',
        level: 1.0,
        seq: 2147483647,
        tsMs: 9223372036854775807,
      );
      expect(extreme.level, 1.0);
      expect(extreme.seq, 2147483647);
      expect(extreme.tsMs, 9223372036854775807);
    });

    test('fromJson coerces int level to double and num seq/ts_ms to int', () {
      final data = LipSyncRmsData.fromJson(<String, dynamic>{
        'actor_id': 'a',
        'level': 1,
        'seq': 3,
        'ts_ms': 1700000000000,
      });
      expect(data.level, 1.0);
      expect(data.level, isA<double>());
      expect(data.seq, 3);
      expect(data.seq, isA<int>());
      expect(data.tsMs, 1700000000000);
      expect(data.tsMs, isA<int>());
    });
  });
}
