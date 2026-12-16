// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/model_failure.dart';
import 'package:anima_control/features/stage/stage_background.dart';

void main() {
  group('StageBackground.toString (uncovered 56-61)', () {
    test('none kind renders exact string', () {
      expect(StageBackground.none.toString(), 'StageBackground(none)');
      const bg = StageBackground(kind: StageBackgroundKind.none);
      expect(bg.toString(), 'StageBackground(none)');
      expect(bg.tint, isNull);
      expect(bg.imagePath, isNull);
      expect(bg.fingerprint, isNull);
    });

    test('tint kind renders lowercase hex of tint value', () {
      const bg = StageBackground(kind: StageBackgroundKind.tint, tint: 0xFF1010AB);
      expect(bg.toString(), 'StageBackground(tint, ff1010ab)');
      const zero = StageBackground(kind: StageBackgroundKind.tint, tint: 0);
      expect(zero.toString(), 'StageBackground(tint, 0)');
    });

    test('tint kind with null tint renders null suffix', () {
      const bg = StageBackground(kind: StageBackgroundKind.tint);
      expect(bg.toString(), 'StageBackground(tint, null)');
    });

    test('image kind renders exact path, empty and null paths', () {
      const bg = StageBackground(
        kind: StageBackgroundKind.image,
        imagePath: '/tmp/bg.png',
        fingerprint: '/tmp/bg.png:4',
      );
      expect(bg.toString(), 'StageBackground(image, /tmp/bg.png)');
      const empty = StageBackground(kind: StageBackgroundKind.image, imagePath: '');
      expect(empty.toString(), 'StageBackground(image, )');
      const nul = StageBackground(kind: StageBackgroundKind.image);
      expect(nul.toString(), 'StageBackground(image, null)');
    });
  });

  group('StageBackgroundException.toString (uncovered 75-76)', () {
    test('exact format code colon message', () {
      const e = StageBackgroundException('invalid-tint', 'bad hex');
      expect(e.toString(), 'StageBackgroundException(invalid-tint): bad hex');
      expect(e.code, 'invalid-tint');
      expect(e.message, 'bad hex');
      expect(e, isA<ModelFailure>());
    });

    test('empty code and message still follow format exactly', () {
      const e = StageBackgroundException('', '');
      expect(e.toString(), 'StageBackgroundException(): ');
    });
  });

  group('identity equality and hashCode (no override in prod)', () {
    test('const canonical instances are identical with equal hash', () {
      const a = StageBackground(kind: StageBackgroundKind.tint, tint: 0xFF102030);
      const b = StageBackground(kind: StageBackgroundKind.tint, tint: 0xFF102030);
      expect(identical(a, b), isTrue);
      expect(a, equals(b));
      expect(a.hashCode, b.hashCode);
      expect(identical(StageBackground.none, StageBackground.none), isTrue);
    });

    test('separately constructed equal-field instances are not identical/equal', () {
      // ignore: prefer_const_constructors - non-const to prove no == override
      final a = StageBackground(kind: StageBackgroundKind.tint, tint: 0xFF102030);
      // ignore: prefer_const_constructors
      final b = StageBackground(kind: StageBackgroundKind.tint, tint: 0xFF102030);
      expect(identical(a, b), isFalse);
      expect(a == b, isFalse);
      expect(a.toString(), b.toString());
    });

    test('distinct kinds have distinct toString and kind', () {
      expect(StageBackground.none.kind, StageBackgroundKind.none);
      const tint = StageBackground(kind: StageBackgroundKind.tint, tint: 1);
      const img = StageBackground(kind: StageBackgroundKind.image, imagePath: 'x');
      expect({StageBackground.none.toString(), tint.toString(), img.toString()}.length, 3);
      expect(StageBackground.none == tint, isFalse);
    });
  });

  group('tintFromHex / resolver edge branches feeding toString', () {
    test('duplicate tint parsing yields same tint value and toString', () {
      final a = StageBackground.tintFromHex('#A0B0C0');
      final b = StageBackground.tintFromHex('a0b0c0');
      expect(a.tint, 0xFFA0B0C0);
      expect(b.tint, a.tint);
      expect(a.toString(), 'StageBackground(tint, ffa0b0c0)');
      expect(b.toString(), a.toString());
    });

    test('whitespace trimmed; whitespace-only and empty select none', () {
      expect(StageBackground.tintFromHex('  #010203  ').tint, 0xFF010203);
      expect(StageBackground.tintFromHex('   ').kind, StageBackgroundKind.none);
      expect(StageBackground.tintFromHex('').toString(), 'StageBackground(none)');
      expect(StageBackground.tintFromHex(null).toString(), 'StageBackground(none)');
    });

    test('8-digit tint preserves alpha in toString; invalid digit selects none', () {
      expect(StageBackground.tintFromHex('#80101010').toString(), 'StageBackground(tint, 80101010)');
      expect(StageBackground.tintFromHex('#8010101G').toString(), 'StageBackground(none)');
      expect(StageBackground.tintFromHex('#8010101').kind, StageBackgroundKind.none);
    });

    test('resolver whitespace/empty image path falls back to tint or none', () async {
      const r = StageBackgroundResolver();
      final withTint = await r.resolve(imagePath: '   ', tint: '#171717');
      expect(withTint.kind, StageBackgroundKind.tint);
      expect(withTint.tint, 0xFF171717);
      expect(withTint.toString(), 'StageBackground(tint, ff171717)');
      final noTint = await r.resolve(imagePath: '');
      expect(noTint.toString(), 'StageBackground(none)');
      final wsOnly = await r.resolve(tint: '  #020304 ');
      expect(wsOnly.tint, 0xFF020304);
    });

    test('resolver bad tint throws exception whose toString is exact', () async {
      const r = StageBackgroundResolver();
      await expectLater(
        r.resolve(tint: '#bad!'),
        throwsA(isA<StageBackgroundException>()
            .having((e) => e.code, 'code', 'invalid-tint')
            .having((e) => e.toString(), 'toString',
                'StageBackgroundException(invalid-tint): The stage background tint "#bad!" is not a hex color.')),
      );
    });
  });
}
