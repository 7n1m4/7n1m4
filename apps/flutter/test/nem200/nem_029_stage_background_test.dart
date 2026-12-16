// SPDX-License-Identifier: MIT
// nem200: edge cases for StageBackground / StageBackgroundResolver public API.

import 'dart:io';

import 'package:anima_control/features/stage/model_failure.dart';
import 'package:anima_control/features/stage/stage_background.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('StageBackground.none', () {
    test('is the absent backdrop with no tint, path, or fingerprint', () {
      expect(StageBackground.none.kind, StageBackgroundKind.none);
      expect(StageBackground.none.tint, isNull);
      expect(StageBackground.none.imagePath, isNull);
      expect(StageBackground.none.fingerprint, isNull);
    });

    test('toString names the kind', () {
      expect(StageBackground.none.toString(), 'StageBackground(none)');
    });
  });

  group('StageBackgroundKind', () {
    test('exposes none, tint, and image', () {
      expect(StageBackgroundKind.values,
          equals(<StageBackgroundKind>[
            StageBackgroundKind.none,
            StageBackgroundKind.tint,
            StageBackgroundKind.image,
          ]));
    });
  });

  group('StageBackground.tintFromHex', () {
    test('null returns none instead of inventing a color', () {
      expect(StageBackground.tintFromHex(null), StageBackground.none);
    });

    test('empty string returns none', () {
      expect(StageBackground.tintFromHex(''), StageBackground.none);
    });

    test('whitespace-only returns none', () {
      expect(StageBackground.tintFromHex('   '), StageBackground.none);
    });

    test('#RRGGBB parses to opaque tint', () {
      final bg = StageBackground.tintFromHex('#ff0000');
      expect(bg.kind, StageBackgroundKind.tint);
      expect(bg.tint, 0xFFFF0000);
    });

    test('#AARRGGBB preserves the alpha channel', () {
      final bg = StageBackground.tintFromHex('#80ff0000');
      expect(bg.kind, StageBackgroundKind.tint);
      expect(bg.tint, 0x80FF0000);
    });

    test('hex without leading # is accepted', () {
      final bg = StageBackground.tintFromHex('00ff00');
      expect(bg.kind, StageBackgroundKind.tint);
      expect(bg.tint, 0xFF00FF00);
    });

    test('lowercase hex is accepted', () {
      final bg = StageBackground.tintFromHex('#abcd12');
      expect(bg.kind, StageBackgroundKind.tint);
      expect(bg.tint, 0xFFABCD12);
    });

    test('whitespace around the hex is trimmed', () {
      final bg = StageBackground.tintFromHex('  #0000ff  ');
      expect(bg.kind, StageBackgroundKind.tint);
      expect(bg.tint, 0xFF0000FF);
    });

    test('5-digit hex returns none', () {
      expect(StageBackground.tintFromHex('#ff000'), StageBackground.none);
    });

    test('7-digit hex returns none', () {
      expect(StageBackground.tintFromHex('#ff00000'), StageBackground.none);
    });

    test('non-hex characters return none', () {
      expect(StageBackground.tintFromHex('#gggggg'), StageBackground.none);
    });

    test('non-hex 8-digit returns none', () {
      expect(StageBackground.tintFromHex('#zzzzzzzz'), StageBackground.none);
    });

    test('returned none has a null tint', () {
      expect(StageBackground.tintFromHex('not-a-color').tint, isNull);
    });

    test('toString renders the tint in hex', () {
      final bg = StageBackground.tintFromHex('#ff0000');
      expect(bg.toString(), 'StageBackground(tint, ffff0000)');
    });
  });

  group('StageBackgroundException', () {
    test('carries code and message and implements ModelFailure', () {
      const e = StageBackgroundException('missing-background', 'no file');
      expect(e, isA<ModelFailure>());
      expect(e.code, 'missing-background');
      expect(e.message, 'no file');
      expect(e.toString(), 'StageBackgroundException(missing-background): no file');
    });
  });

  group('StageBackgroundResolver.resolve with no image', () {
    const resolver = StageBackgroundResolver();

    test('no tint and no image resolves to none', () async {
      final bg = await resolver.resolve();
      expect(bg, StageBackground.none);
    });

    test('null tint resolves to none', () async {
      final bg = await resolver.resolve(tint: null);
      expect(bg, StageBackground.none);
    });

    test('valid #RRGGBB tint resolves to a tint backdrop', () async {
      final bg = await resolver.resolve(tint: '#00ff00');
      expect(bg.kind, StageBackgroundKind.tint);
      expect(bg.tint, 0xFF00FF00);
      expect(bg.imagePath, isNull);
      expect(bg.fingerprint, isNull);
    });

    test('valid #AARRGGBB tint preserves alpha', () async {
      final bg = await resolver.resolve(tint: '#7f0000ff');
      expect(bg.kind, StageBackgroundKind.tint);
      expect(bg.tint, 0x7F0000FF);
    });

    test('invalid non-null tint throws invalid-tint', () async {
      expect(() async => await resolver.resolve(tint: 'not-a-color'),
          throwsA(isA<StageBackgroundException>().having(
            (e) => e.code, 'code', 'invalid-tint')));
    });

    test('invalid tint message quotes the input', () async {
      try {
        await resolver.resolve(tint: 'zzz');
      } on StageBackgroundException catch (e) {
        expect(e.message, contains('"zzz"'));
        return;
      }
      fail('expected StageBackgroundException');
    });
  });

  group('StageBackgroundResolver.resolve with image', () {
    const resolver = StageBackgroundResolver();
    late Directory dir;
    late File existing;

    setUp(() async {
      dir = await Directory.systemTemp.createTemp('stage-bg-test-');
      existing = File('${dir.path}/bg.png');
      await existing.writeAsBytes(<int>[0x89, 0x50, 0x4e, 0x47]);
    });

    tearDown(() async {
      await dir.delete(recursive: true);
    });

    test('remote http URL throws remote-background', () async {
      expect(
        () async => await resolver.resolve(imagePath: 'http://example.com/bg.png'),
        throwsA(isA<StageBackgroundException>().having(
          (e) => e.code, 'code', 'remote-background')),
      );
    });

    test('remote https URL throws remote-background', () async {
      expect(
        () async => await resolver.resolve(imagePath: 'https://example.com/bg.png'),
        throwsA(isA<StageBackgroundException>().having(
          (e) => e.code, 'code', 'remote-background')),
      );
    });

    test('missing local file throws missing-background', () async {
      expect(
        () async => await resolver.resolve(imagePath: '${dir.path}/does-not-exist.png'),
        throwsA(isA<StageBackgroundException>().having(
          (e) => e.code, 'code', 'missing-background')),
      );
    });

    test('existing local file resolves to image with absolute path and fingerprint', () async {
      final bg = await resolver.resolve(imagePath: existing.path);
      expect(bg.kind, StageBackgroundKind.image);
      expect(bg.imagePath, existing.absolute.path);
      expect(bg.fingerprint, '${existing.absolute.path}:${await existing.length()}');
      expect(bg.tint, isNull);
    });

    test('whitespace-only image path with a tint resolves to the tint', () async {
      final bg = await resolver.resolve(tint: '#ff0000', imagePath: '   ');
      expect(bg.kind, StageBackgroundKind.tint);
      expect(bg.tint, 0xFFFF0000);
    });

    test('image wins over a supplied tint', () async {
      final bg = await resolver.resolve(tint: '#ff0000', imagePath: existing.path);
      expect(bg.kind, StageBackgroundKind.image);
      expect(bg.imagePath, existing.absolute.path);
    });
  });

  group('StageBackgroundResolver is stateless (clean dispose)', () {
    test('repeated resolves produce independent results with no leftover state', () async {
      const resolver = StageBackgroundResolver();
      final dir = await Directory.systemTemp.createTemp('stage-bg-dispose-');
      try {
        final file = File('${dir.path}/bg.png');
        await file.writeAsBytes(<int>[1, 2, 3]);

        final a = await resolver.resolve(tint: '#ff0000');
        final b = await resolver.resolve(imagePath: file.path);
        final c = await resolver.resolve();

        expect(a.kind, StageBackgroundKind.tint);
        expect(b.kind, StageBackgroundKind.image);
        expect(c, StageBackground.none);
      } finally {
        await dir.delete(recursive: true);
      }
    });
  });
}
