// SPDX-License-Identifier: MIT
// Intentional non-const instances exercise identity equality.
// ignore_for_file: prefer_const_constructors, unrelated_type_equality_checks
import 'package:anima_control/speech/amplitude_frame.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('AmplitudeLevel.toString (line 20)', () {
    test('formats level value', () {
      expect(const AmplitudeLevel(0.5).toString(), 'AmplitudeLevel(0.5)');
    });

    test('formats zero and one', () {
      expect(const AmplitudeLevel(0.0).toString(), 'AmplitudeLevel(0.0)');
      expect(const AmplitudeLevel(1.0).toString(), 'AmplitudeLevel(1.0)');
    });

    test('formats fractional level matches double rendering', () {
      expect(const AmplitudeLevel(0.25).toString(), 'AmplitudeLevel(0.25)');
      expect(const AmplitudeLevel(0.123456).toString(),
          'AmplitudeLevel(0.123456)');
    });

    test('exposes level field verbatim', () {
      expect(const AmplitudeLevel(0.75).level, 0.75);
      expect(const AmplitudeLevel(0.0).level, 0.0);
    });
  });

  group('AmplitudeDone.toString (line 27)', () {
    test('is constant string', () {
      expect(const AmplitudeDone().toString(), 'AmplitudeDone()');
    });

    test('string interpolation uses it', () {
      expect('${const AmplitudeDone()} done', 'AmplitudeDone() done');
    });
  });

  group('sealed AmplitudeFrame hierarchy', () {
    test('both subtypes are AmplitudeFrame', () {
      expect(const AmplitudeLevel(0.1), isA<AmplitudeFrame>());
      expect(const AmplitudeDone(), isA<AmplitudeFrame>());
    });

    test('exhaustive switch without default', () {
      String describe(AmplitudeFrame f) => switch (f) {
            AmplitudeLevel(:final level) => 'level:$level',
            AmplitudeDone() => 'done',
          };
      expect(describe(const AmplitudeLevel(0.3)), 'level:0.3');
      expect(describe(const AmplitudeDone()), 'done');
    });

    test('type tests discriminate subtypes', () {
      const AmplitudeFrame level = AmplitudeLevel(0.2);
      const AmplitudeFrame done = AmplitudeDone();
      expect(level is AmplitudeLevel, isTrue);
      expect(level is AmplitudeDone, isFalse);
      expect(done is AmplitudeDone, isTrue);
      expect(done is AmplitudeLevel, isFalse);
    });
  });

  group('constructor, toString, equality, hashCode', () {
    test('constructor stores level verbatim', () {
      expect(AmplitudeLevel(0.0).level, 0.0);
      expect(AmplitudeLevel(0.42).level, 0.42);
      expect(AmplitudeLevel(1.0).level, 1.0);
    });

    test('toString exact format for several values', () {
      expect(AmplitudeLevel(0.0).toString(), 'AmplitudeLevel(0.0)');
      expect(AmplitudeLevel(0.5).toString(), 'AmplitudeLevel(0.5)');
      expect(AmplitudeLevel(1.0).toString(), 'AmplitudeLevel(1.0)');
      expect(AmplitudeLevel(0.123).toString(), 'AmplitudeLevel(0.123)');
      expect(AmplitudeDone().toString(), 'AmplitudeDone()');
    });

    test('equal: const-canonical instances are ==', () {
      // No == override in prod; equality holds for identical (canonical const) instances.
      expect(const AmplitudeLevel(0.5) == const AmplitudeLevel(0.5), isTrue);
      expect(const AmplitudeDone() == const AmplitudeDone(), isTrue);
      final a = AmplitudeLevel(0.5);
      expect(a == a, isTrue);
    });

    test('not equal: different level, distinct instances, cross-type', () {
      expect(const AmplitudeLevel(0.5) == const AmplitudeLevel(0.6), isFalse);
      expect(const AmplitudeLevel(0.5) != const AmplitudeLevel(0.6), isTrue);
      expect(AmplitudeLevel(0.5) == AmplitudeLevel(0.5), isFalse);
      expect(AmplitudeLevel(0.0) == AmplitudeDone(), isFalse);
      expect(AmplitudeDone() == AmplitudeDone(), isFalse);
      expect(AmplitudeDone() == AmplitudeLevel(0.0), isFalse);
    });

    test('hashCode consistent for equal objects and stable per instance', () {
      expect(const AmplitudeLevel(0.5).hashCode,
          const AmplitudeLevel(0.5).hashCode);
      expect(const AmplitudeDone().hashCode, const AmplitudeDone().hashCode);
      final a = AmplitudeLevel(0.7);
      expect(a.hashCode, a.hashCode);
    });
  });

  group('equality/hash (no override: identity semantics)', () {
    test('same instance equals itself and has stable hash', () {
      final a = AmplitudeLevel(0.5);
      expect(a == a, isTrue);
      expect(a.hashCode, a.hashCode);
      final d = AmplitudeDone();
      expect(d == d, isTrue);
      expect(d.hashCode, d.hashCode);
    });

    test('distinct instances with same payload are not equal', () {
      final a = AmplitudeLevel(0.5);
      final b = AmplitudeLevel(0.5);
      expect(identical(a, b), isFalse);
      expect(a == b, isFalse);
    });

    test('level frame is not equal to done frame', () {
      expect(AmplitudeLevel(0.0) == AmplitudeDone(), isFalse);
      expect(AmplitudeDone() == AmplitudeLevel(0.0), isFalse);
    });

    test('const canonicalization: identical const instances', () {
      expect(identical(const AmplitudeLevel(0.5), const AmplitudeLevel(0.5)),
          isTrue);
      expect(identical(const AmplitudeDone(), const AmplitudeDone()), isTrue);
    });

    test('frames usable as distinct map/set keys by identity', () {
      final a = AmplitudeLevel(0.5);
      final b = AmplitudeLevel(0.5);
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

    test('not equal to null or unrelated objects', () {
      const Object levelObj = AmplitudeLevel(0.5);
      const Object doneObj = AmplitudeDone();
      expect(_nullableLevel() == null, isFalse);
      expect(doneObj == 'AmplitudeDone()', isFalse);
      expect(levelObj == 0.5, isFalse);
    });
  });
}

final _amplitudeLevels = <Object?>[const AmplitudeLevel(0.5)];

Object? _nullableLevel() => _amplitudeLevels.first;

