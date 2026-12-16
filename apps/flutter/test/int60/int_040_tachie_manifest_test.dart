// SPDX-License-Identifier: MIT

// Deterministic tests for `TachieManifest.parse` in
// `lib/features/stage/tachie_manifest.dart` (public API:
// `TachieManifest.parse`, `TachieManifest`, `TachieOutfitLayer`,
// `TachieManifestException`).
import 'package:anima_control/features/stage/tachie_manifest.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('TachieManifest.parse', () {
    test('1. valid manifest JSON parses base sprite, expressions, mouths, blink, outfits, and metrics', () {
      final manifest = TachieManifest.parse(
        <String, Object?>{
          'baseSprite': 'base.png',
          'expressions': <String, Object?>{'happy': 'happy.png', 'angry': 'angry.webp'},
          'mouthSprites': <String, Object?>{'open': 'mouth_open.jpg'},
          'blinkSprite': 'blink.png',
          'outfitLayers': <Object?>[
            <String, Object?>{'id': 'coat', 'path': 'coat.png', 'zIndex': 2, 'defaultEnabled': true},
            <String, Object?>{'id': 'hat', 'path': 'hat.png', 'zIndex': 1, 'defaultEnabled': false},
          ],
          'scale': 1.5,
          'offsetX': 10,
          'offsetY': -5,
        },
        baseUri: Uri.parse('file:///manifests/char1/'),
      );

      expect(manifest.baseSprite, 'file:///manifests/char1/base.png');
      expect(manifest.expressions, <String, String>{
        'happy': 'file:///manifests/char1/happy.png',
        'angry': 'file:///manifests/char1/angry.webp',
      });
      expect(manifest.mouthSprites, <String, String>{
        'open': 'file:///manifests/char1/mouth_open.jpg',
      });
      expect(manifest.blinkSprite, 'file:///manifests/char1/blink.png');
      expect(manifest.outfitLayers.length, 2);
      expect(manifest.outfitLayers[0].id, 'hat');
      expect(manifest.outfitLayers[0].zIndex, 1);
      expect(manifest.outfitLayers[0].defaultEnabled, isFalse);
      expect(manifest.outfitLayers[1].id, 'coat');
      expect(manifest.outfitLayers[1].zIndex, 2);
      expect(manifest.outfitLayers[1].defaultEnabled, isTrue);
      expect(manifest.scale, 1.5);
      expect(manifest.offsetX, 10.0);
      expect(manifest.offsetY, -5.0);
    });

    test('2. fallback field lookup: file and url serve as base sprite, baseSprite wins', () {
      final byFile = TachieManifest.parse(
        <String, Object?>{'file': 'portrait.png'},
        baseUri: Uri.parse('file:///m/'),
      );
      expect(byFile.baseSprite, 'file:///m/portrait.png');

      final byUrl = TachieManifest.parse(
        <String, Object?>{'url': 'portrait.png'},
        baseUri: Uri.parse('file:///m/'),
      );
      expect(byUrl.baseSprite, 'file:///m/portrait.png');

      final precedence = TachieManifest.parse(
        <String, Object?>{'baseSprite': 'base.png', 'file': 'portrait.png'},
        baseUri: Uri.parse('file:///m/'),
      );
      expect(precedence.baseSprite, 'file:///m/base.png');
    });

    test('3. missing required base sprite throws missing-sprite', () {
      expect(
        () => TachieManifest.parse(<String, Object?>{'expressions': <String, Object?>{}}),
        throwsA(
          isA<TachieManifestException>()
              .having((e) => e.code, 'code', 'missing-sprite')
              .having((e) => e.message, 'message', contains('baseSprite')),
        ),
      );
    });

    test('4. non-map, non-string descriptor throws missing-sprite', () {
      expect(
        () => TachieManifest.parse(42),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'missing-sprite')),
      );
      expect(
        () => TachieManifest.parse(<Object?>['a', 'b']),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'missing-sprite')),
      );
    });

    test('5. malformed JSON string throws invalid-manifest', () {
      expect(
        () => TachieManifest.parse('{not valid json'),
        throwsA(
          isA<TachieManifestException>()
              .having((e) => e.code, 'code', 'invalid-manifest')
              .having((e) => e.message, 'message', contains('valid JSON')),
        ),
      );
    });

    test('6. invalid sprite values throw invalid-sprite', () {
      expect(
        () => TachieManifest.parse(<String, Object?>{'baseSprite': 'portrait.txt'}),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'invalid-sprite')),
      );
      expect(
        () => TachieManifest.parse(<String, Object?>{'baseSprite': '   '}),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'missing-sprite')),
      );
      expect(
        () => TachieManifest.parse(<String, Object?>{'baseSprite': 123}),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'invalid-sprite')),
      );
      expect(
        () => TachieManifest.parse(
          <String, Object?>{'baseSprite': 'a.png', 'expressions': <Object?>['x']},
        ),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'invalid-sprite')),
      );
      expect(
        () => TachieManifest.parse(
          <String, Object?>{'baseSprite': 'a.png', 'expressions': <String, Object?>{'': 'x.png'}},
        ),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'invalid-sprite')),
      );
    });

    test('7. relative paths resolve against the manifest baseUri; ../ traversal is resolved, not rejected', () {
      final manifest = TachieManifest.parse(
        <String, Object?>{'baseSprite': 'portrait.png'},
        baseUri: Uri.parse('file:///manifests/char1/'),
      );
      expect(manifest.baseSprite, 'file:///manifests/char1/portrait.png');

      final traversal = TachieManifest.parse(
        <String, Object?>{'baseSprite': '../shared/base.png'},
        baseUri: Uri.parse('file:///manifests/char1/'),
      );
      expect(traversal.baseSprite, 'file:///manifests/shared/base.png');
    });

    test('8. http/https sprites pass through unchanged; empty host and unsupported schemes throw', () {
      final http = TachieManifest.parse(
        <String, Object?>{'baseSprite': 'http://example.com/img.png'},
        baseUri: Uri.parse('file:///m/'),
      );
      expect(http.baseSprite, 'http://example.com/img.png');

      expect(
        () => TachieManifest.parse(<String, Object?>{'baseSprite': 'https:///img.png'}),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'invalid-sprite')),
      );
      expect(
        () => TachieManifest.parse(<String, Object?>{'baseSprite': 'ftp://example.com/img.png'}),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'invalid-sprite')),
      );
    });

    test('9. outfit layer map form uses mapId as id, sorts by zIndex, defaults flags', () {
      final manifest = TachieManifest.parse(
        <String, Object?>{
          'baseSprite': 'base.png',
          'outfitLayers': <String, Object?>{
            'hat': <String, Object?>{'path': 'hat.png', 'zIndex': 1},
            'coat': <String, Object?>{'path': 'coat.png', 'zIndex': 2, 'defaultEnabled': true},
          },
        },
        baseUri: Uri.parse('file:///m/'),
      );

      expect(manifest.outfitLayers.length, 2);
      expect(manifest.outfitLayers[0].id, 'hat');
      expect(manifest.outfitLayers[0].zIndex, 1);
      expect(manifest.outfitLayers[0].defaultEnabled, isFalse);
      expect(manifest.outfitLayers[0].path, 'file:///m/hat.png');
      expect(manifest.outfitLayers[1].id, 'coat');
      expect(manifest.outfitLayers[1].zIndex, 2);
      expect(manifest.outfitLayers[1].defaultEnabled, isTrue);
      expect(manifest.outfitLayers[1].path, 'file:///m/coat.png');
    });

    test('10. duplicate outfit layer ids, non-map entries, and wrong outfitLayers type throw', () {
      expect(
        () => TachieManifest.parse(<String, Object?>{
          'baseSprite': 'base.png',
          'outfitLayers': <Object?>[
            <String, Object?>{'id': 'a', 'path': 'a.png'},
            <String, Object?>{'id': 'a', 'path': 'a.png'},
          ],
        }),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'invalid-sprite')),
      );
      expect(
        () => TachieManifest.parse(<String, Object?>{
          'baseSprite': 'base.png',
          'outfitLayers': <Object?>['not a map'],
        }),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'invalid-sprite')),
      );
      expect(
        () => TachieManifest.parse(<String, Object?>{
          'baseSprite': 'base.png',
          'outfitLayers': 'not a list or map',
        }),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'invalid-sprite')),
      );
    });

    test('11. scale is positive-required with default 1; offsets default to zero and accept negatives', () {
      final defaults = TachieManifest.parse(<String, Object?>{'baseSprite': 'a.png'});
      expect(defaults.scale, 1.0);
      expect(defaults.offsetX, 0.0);
      expect(defaults.offsetY, 0.0);

      expect(
        () => TachieManifest.parse(<String, Object?>{'baseSprite': 'a.png', 'scale': 0}),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'invalid-sprite')),
      );
      expect(
        () => TachieManifest.parse(<String, Object?>{'baseSprite': 'a.png', 'scale': -1.5}),
        throwsA(isA<TachieManifestException>().having((e) => e.code, 'code', 'invalid-sprite')),
      );

      final offsets = TachieManifest.parse(
        <String, Object?>{'baseSprite': 'a.png', 'offsetX': -3, 'offsetY': 7.5},
      );
      expect(offsets.offsetX, -3.0);
      expect(offsets.offsetY, 7.5);
    });

    test('12. missing blinkSprite is null and absent optional maps are empty', () {
      final manifest = TachieManifest.parse(<String, Object?>{'baseSprite': 'a.png'});

      expect(manifest.blinkSprite, isNull);
      expect(manifest.expressions, isEmpty);
      expect(manifest.mouthSprites, isEmpty);
      expect(manifest.outfitLayers, isEmpty);
    });
  });
}
