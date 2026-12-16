// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';
import 'package:genui/genui.dart';

import 'package:anima_control/features/chat/genui_catalog.dart';
import 'package:anima_control/features/chat/genui_surface_controller.dart';

/// Catalog id of the curated basic (no-asset) catalog used by [airiGenUiCatalog].
const _basicCatalogId =
    'https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json';

/// A two-message A2UI turn that creates surface `[id]` and fills it with
/// catalog-allowed components (Column + Text), so it renders cleanly.
String _validSurfaceTurn(String id) => '''
{
  "version": "v0.9",
  "createSurface": {
    "surfaceId": "$id",
    "catalogId": "$_basicCatalogId",
    "sendDataModel": true
  }
}
{
  "version": "v0.9",
  "updateComponents": {
    "surfaceId": "$id",
    "components": [
      {"id": "root", "component": "Column", "children": ["t1"]},
      {"id": "t1", "component": "Text", "text": "hello world"}
    ]
  }
}
''';

void main() {
  group('AiriGenUiSession', () {
    test('empty output resets to an empty, non-failed turn', () async {
      final session = AiriGenUiSession();

      final turn = await session.parseTurn('');

      expect(turn.text, '');
      expect(turn.surfaceIds, isEmpty);
      expect(turn.failed, isFalse);
      session.dispose();
    });

    test('valid A2UI creates a renderable surface recorded in creation order',
        () async {
      final session = AiriGenUiSession();

      final turn = await session.parseTurn(_validSurfaceTurn('surface-a'));

      expect(turn.text.trim(), isEmpty);
      expect(turn.surfaceIds, equals(['surface-a']));
      expect(turn.failed, isFalse);
      session.dispose();
    });

    test('versioned A2UI with an unknown catalog id marks the turn failed',
        () async {
      final session = AiriGenUiSession();

      final turn = await session.parseTurn('''
{
  "version": "v0.9",
  "createSurface": {
    "surfaceId": "surface-x",
    "catalogId": "https://example.org/unknown-catalog.json",
    "sendDataModel": true
  }
}
''');

      expect(turn.surfaceIds, isEmpty);
      expect(turn.failed, isTrue);
      session.dispose();
    });

    test('surfaceUpdates emits SurfaceAdded when a surface is created',
        () async {
      final controller = SurfaceController(
        catalogs: [airiGenUiCatalog()],
      );
      final session = AiriGenUiSession(controller: controller);

      final events = <SurfaceUpdate>[];
      final sub = controller.surfaceUpdates.listen(events.add);

      await session.parseTurn(_validSurfaceTurn('surface-c'));

      await sub.cancel();
      expect(
        events.whereType<SurfaceAdded>().map((e) => e.surfaceId),
        equals(['surface-c']),
      );

      session.dispose();
      controller.dispose();
    });

    test('dispose disposes the underlying controller without throwing',
        () async {
      final session = AiriGenUiSession();

      await session.parseTurn(_validSurfaceTurn('surface-e'));
      session.dispose();

      // Calling dispose twice must not throw.
      session.dispose();
    });
  });
}
