// Deterministic unit tests for `TachieManifest.parse` in
// `lib/features/stage/tachie_manifest.dart` (public API:
// `TachieManifest.parse`, `TachieManifest`, `TachieOutfitLayer`,
// `TachieManifestException`).
import 'package:anima_control/features/stage/tachie_manifest.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('TachieManifest.parse', () {
    test('1. valid manifest JSON parses base sprite, expressions, mouths, and outfits cleanly', () {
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

    test('2. missing required base sprite field throws the expected validation error', () {
      expect(
        () => TachieManifest.parse(<String, Object?>{'expressions': <String, Object?>{}}),
        throwsA(
          isA<TachieManifestException>()
              .having((e) => e.code, 'code', 'missing-sprite')
              .having((e) => e.message, 'message', contains('baseSprite')),
        ),
      );
    });

    test('3. malformed JSON throws cleanly', () {
      expect(
        () => TachieManifest.parse('{not valid json'),
        throwsA(
          isA<TachieManifestException>()
              .having((e) => e.code, 'code', 'invalid-manifest')
              .having((e) => e.message, 'message', contains('valid JSON')),
        ),
      );
    });

    test('4. relative sprite paths resolve relative to the manifest directory; '
        'unsafe path traversal (../) is not rejected because the source has no traversal guard', () {
      final manifest = TachieManifest.parse(
        <String, Object?>{'baseSprite': 'portrait.png'},
        baseUri: Uri.parse('file:///manifests/char1/'),
      );
      expect(manifest.baseSprite, 'file:///manifests/char1/portrait.png');

      // Source resolves `../` via Uri.resolve rather than rejecting it.
      final traversal = TachieManifest.parse(
        <String, Object?>{'baseSprite': '../shared/base.png'},
        baseUri: Uri.parse('file:///manifests/char1/'),
      );
      expect(traversal.baseSprite, 'file:///manifests/shared/base.png');
    });

    test('5. outfit layers preserve declared order and defaultEnabled flags', () {
      final manifest = TachieManifest.parse(
        <String, Object?>{
          'baseSprite': 'base.png',
          'outfitLayers': <Object?>[
            <String, Object?>{'id': 'z', 'path': 'z.png', 'zIndex': 5, 'defaultEnabled': true},
            <String, Object?>{'id': 'a', 'path': 'a.png', 'zIndex': 1, 'defaultEnabled': false},
            <String, Object?>{'id': 'm', 'path': 'm.png', 'zIndex': 3, 'defaultEnabled': true},
          ],
        },
      );

      final ids = manifest.outfitLayers.map((l) => l.id).toList();
      expect(ids, <String>['a', 'm', 'z']);
      expect(manifest.outfitLayers.map((l) => l.defaultEnabled).toList(),
          <bool>[false, true, true]);
      expect(manifest.outfitLayers.map((l) => l.zIndex).toList(), <int>[1, 3, 5]);
    });

    test('6. optional empty maps parse safely without crashing', () {
      final manifest = TachieManifest.parse(
        <String, Object?>{'baseSprite': 'base.png'},
      );

      expect(manifest.baseSprite, 'base.png');
      expect(manifest.expressions, isEmpty);
      expect(manifest.mouthSprites, isEmpty);
      expect(manifest.blinkSprite, isNull);
      expect(manifest.outfitLayers, isEmpty);
      expect(manifest.scale, 1.0);
      expect(manifest.offsetX, 0.0);
      expect(manifest.offsetY, 0.0);
    });
  });
}
