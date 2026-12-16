// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';

void main() {
  group('LipSyncRmsData', () {
    test('toJson uses snake_case keys with exact values', () {
      const data = LipSyncRmsData(
        actorId: 'char-1',
        level: 0.42,
        seq: 7,
        tsMs: 1700000000000,
      );

      expect(data.toJson(), {
        'actor_id': 'char-1',
        'level': 0.42,
        'seq': 7,
        'ts_ms': 1700000000000,
      });
    });

    test('fromJson round-trip preserves all fields', () {
      const data = LipSyncRmsData(
        actorId: 'char-2',
        level: 0.75,
        seq: 42,
        tsMs: 1700000001234,
      );

      final restored = LipSyncRmsData.fromJson(data.toJson());

      expect(restored.actorId, 'char-2');
      expect(restored.level, 0.75);
      expect(restored.seq, 42);
      expect(restored.tsMs, 1700000001234);
      expect(restored.toJson(), data.toJson());
    });

    test('fromJson coerces int level and num seq/ts_ms', () {
      final data = LipSyncRmsData.fromJson({
        'actor_id': 'char-3',
        'level': 1,
        'seq': 3.0,
        'ts_ms': 1700000000000.0,
      });

      expect(data.actorId, 'char-3');
      expect(data.level, 1.0);
      expect(data.level, isA<double>());
      expect(data.seq, 3);
      expect(data.tsMs, 1700000000000);
    });

    test('toString contains actorId, level, seq and tsMs', () {
      const data = LipSyncRmsData(
        actorId: 'char-4',
        level: 0.5,
        seq: 9,
        tsMs: 1700000005555,
      );

      final text = data.toString();

      expect(text, contains('char-4'));
      expect(text, contains('0.5'));
      expect(text, contains('9'));
      expect(text, contains('1700000005555'));
      expect(text, contains('actorId'));
      expect(text, contains('level'));
      expect(text, contains('seq'));
      expect(text, contains('tsMs'));
    });

    test('two const instances with equal fields have equal toJson maps', () {
      const a = LipSyncRmsData(
        actorId: 'char-5',
        level: 0.33,
        seq: 11,
        tsMs: 1700000009999,
      );
      const b = LipSyncRmsData(
        actorId: 'char-5',
        level: 0.33,
        seq: 11,
        tsMs: 1700000009999,
      );

      expect(a.toJson(), b.toJson());
      expect(a.toJson(), {
        'actor_id': 'char-5',
        'level': 0.33,
        'seq': 11,
        'ts_ms': 1700000009999,
      });
    });

    test('fromJson reads golden-shape wire keys only', () {
      final data = LipSyncRmsData.fromJson({
        'actor_id': 'actor-xyz',
        'level': 0.0,
        'seq': 0,
        'ts_ms': 0,
      });

      expect(data.actorId, 'actor-xyz');
      expect(data.level, 0.0);
      expect(data.seq, 0);
      expect(data.tsMs, 0);
    });
  });
}
