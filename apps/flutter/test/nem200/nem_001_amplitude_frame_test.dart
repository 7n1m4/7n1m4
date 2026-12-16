// SPDX-License-Identifier: MIT
import 'package:anima_control/speech/amplitude_frame.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('AmplitudeFrame', () {
    test('construction stores level verbatim (no clamping)', () {
      expect(const AmplitudeLevel(0.0).level, 0.0);
      expect(const AmplitudeLevel(1.0).level, 1.0);
      expect(const AmplitudeLevel(-0.5).level, -0.5);
      expect(const AmplitudeLevel(2.0).level, 2.0);
      expect(const AmplitudeDone(), isA<AmplitudeDone>());
    });

    test('toString exact format', () {
      expect(const AmplitudeLevel(0.0).toString(), 'AmplitudeLevel(0.0)');
      expect(const AmplitudeLevel(1.0).toString(), 'AmplitudeLevel(1.0)');
      expect(const AmplitudeLevel(0.5).toString(), 'AmplitudeLevel(0.5)');
      expect(const AmplitudeDone().toString(), 'AmplitudeDone()');
    });

    test('sealed hierarchy and subtype discrimination', () {
      const AmplitudeFrame level = AmplitudeLevel(0.3);
      const AmplitudeFrame done = AmplitudeDone();
      expect(level, isA<AmplitudeLevel>());
      expect(done, isA<AmplitudeDone>());
      expect(level is AmplitudeDone, isFalse);
      expect(done is AmplitudeLevel, isFalse);

      String describe(AmplitudeFrame f) => switch (f) {
            AmplitudeLevel(:final level) => 'level:$level',
            AmplitudeDone() => 'done',
          };
      expect(describe(level), 'level:0.3');
      expect(describe(done), 'done');
    });

    test('identity equality (no == override)', () {
      final a = AmplitudeLevel(double.parse('0.5'));
      final b = AmplitudeLevel(double.parse('0.5'));
      expect(a == a, isTrue);
      expect(a == b, isFalse);
      expect(identical(a, b), isFalse);
      expect(identical(const AmplitudeLevel(0.5), const AmplitudeLevel(0.5)),
          isTrue);
      expect(identical(const AmplitudeDone(), const AmplitudeDone()), isTrue);
    });

    test('hashCode stable per instance', () {
      final a = AmplitudeLevel(double.parse('0.7'));
      const d = AmplitudeDone();
      expect(a.hashCode, a.hashCode);
      expect(d.hashCode, d.hashCode);
      expect(const AmplitudeLevel(0.5).hashCode,
          const AmplitudeLevel(0.5).hashCode);
    });

    test('frames usable as distinct map/set keys by identity', () {
      final a = AmplitudeLevel(double.parse('0.5'));
      final b = AmplitudeLevel(double.parse('0.5'));
      final set = <AmplitudeFrame>{a, b};
      expect(set.length, 2);
      expect(set.contains(a), isTrue);
      final map = <AmplitudeFrame, String>{};
      map[a] = 'first';
      map[b] = 'second';
      expect(map.length, 2);
      expect(map[a], 'first');
      expect(map[b], 'second');
    });
  });
}
