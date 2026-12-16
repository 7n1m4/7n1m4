// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:genui/genui.dart';

import 'package:anima_control/features/chat/genui_catalog.dart';
import 'package:anima_control/features/chat/genui_surface_controller.dart';

const _catalogId =
    'https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json';
const _fallback = 'A dynamic widget could not be displayed.';

String _a2ui({
  required String surfaceId,
  required String text,
  String component = 'Text',
  String catalogId = _catalogId,
}) =>
    '''
```json
{"version":"v0.9","createSurface":{"surfaceId":"$surfaceId","catalogId":"$catalogId"}}
```
```json
{"version":"v0.9","updateComponents":{"surfaceId":"$surfaceId","components":[{"id":"root","component":"$component","text":"$text"}]}}
```
''';

/// Session whose surfaceContext throws (real SurfaceController's contextFor
/// never throws, so the Object catch at 170 is only reachable through this
/// seam).
class _ThrowingSession extends AiriGenUiSession {
  _ThrowingSession()
      : super(controller: SurfaceController(catalogs: [airiGenUiCatalog()]));

  @override
  SurfaceContext? surfaceContext(String surfaceId) => throw StateError('boom');
}

/// Fake controller: handleMessage throws on every message (line 67 catch),
/// contextFor throws (lines 115/134 catches).
class _ThrowingController implements SurfaceController {
  _ThrowingController();

  @override
  Iterable<String> get activeSurfaceIds => const <String>['x'];

  @override
  List<Catalog> get catalogs =>
      <Catalog>[airiGenUiCatalog()];

  @override
  Duration get pendingUpdateTimeout => const Duration(minutes: 1);

  @override
  Stream<SurfaceUpdate> get surfaceUpdates => const Stream<SurfaceUpdate>.empty();

  @override
  Stream<ChatMessage> get onSubmit => const Stream<ChatMessage>.empty();

  @override
  A2UiClientCapabilities get clientCapabilities =>
      throw UnimplementedError();

  @override
  SurfaceRegistry get registry => throw UnimplementedError();

  @override
  SurfaceContext contextFor(String surfaceId) => throw StateError('ctx boom');

  @override
  void handleMessage(message) => throw StateError('handle boom');

  @override
  void handleUiEvent(UiEvent event) {}

  @override
  void reportError(Object error, StackTrace? stack) {}

  @override
  void dispose() {}
}

class _FakeContext implements SurfaceContext {
  _FakeContext({
    required this.surfaceId,
    required this.catalog,
    required this.definition,
  });

  @override
  final String surfaceId;

  @override
  final Catalog? catalog;

  @override
  final ValueListenable<SurfaceDefinition?> definition;

  @override
  DataModel get dataModel => throw UnimplementedError();

  @override
  void handleUiEvent(UiEvent event) {}

  @override
  void reportError(Object error, StackTrace? stack) {}
}

class _FakeController implements SurfaceController {
  _FakeController({required this.contextsById, required this.activeIds});

  final Map<String, SurfaceContext> contextsById;
  final List<String> activeIds;

  @override
  Iterable<String> get activeSurfaceIds => activeIds;

  @override
  List<Catalog> get catalogs => <Catalog>[airiGenUiCatalog()];

  @override
  Duration get pendingUpdateTimeout => const Duration(minutes: 1);

  @override
  Stream<SurfaceUpdate> get surfaceUpdates => const Stream<SurfaceUpdate>.empty();

  @override
  Stream<ChatMessage> get onSubmit => const Stream<ChatMessage>.empty();

  @override
  A2UiClientCapabilities get clientCapabilities => throw UnimplementedError();

  @override
  SurfaceRegistry get registry => throw UnimplementedError();

  @override
  SurfaceContext contextFor(String surfaceId) {
    final ctx = contextsById[surfaceId];
    if (ctx == null) throw StateError('no surface $surfaceId');
    return ctx;
  }

  @override
  void handleMessage(message) {}

  @override
  void handleUiEvent(UiEvent event) {}

  @override
  void reportError(Object error, StackTrace? stack) {}

  @override
  void dispose() {}
}

void main() {
  group('parseTurn basics', () {
    test('empty output returns clean empty turn', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final turn = await session.parseTurn('');
      expect(turn.text, '');
      expect(turn.surfaceIds, isEmpty);
      expect(turn.failed, isFalse);
    });

    test('plain text passes through with no surfaces', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final turn = await session.parseTurn('hello world');
      expect(turn.text, contains('hello world'));
      expect(turn.surfaceIds, isEmpty);
      expect(turn.failed, isFalse);
    });

    test('text around fenced A2UI is sanitized, surface renderable', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final turn = await session.parseTurn(
        'before ${_a2ui(surfaceId: 's1', text: 'Widget text')} after',
      );
      expect(turn.failed, isFalse);
      expect(turn.surfaceIds, <String>['s1']);
      expect(turn.text, contains('before'));
      expect(turn.text, contains('after'));
      expect(turn.text, isNot(contains('createSurface')));
    });

    test('raw unfenced JSON A2UI parses', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final turn = await session.parseTurn(
        '{"version":"v0.9","createSurface":{"surfaceId":"raw1","catalogId":"$_catalogId"}}'
        '{"version":"v0.9","updateComponents":{"surfaceId":"raw1","components":[{"id":"root","component":"Text","text":"Raw"}]}}',
      );
      expect(turn.failed, isFalse);
      expect(turn.surfaceIds, <String>['raw1']);
    });
  });

  group('malformed and error paths', () {
    test('malformed versioned A2UI sets failed, no surfaces, no throw', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      // Valid JSON, invalid A2UI shape: transformer emits parser error on
      // the pipeline (line 61 onError and/or line 80 zone guard).
      final turn = await session.parseTurn(
        '```json\n{"version":"v0.9","createSurface":{"surfaceId":42}}\n```\nkept',
      );
      expect(turn.failed, isTrue);
      expect(turn.surfaceIds, isEmpty);
    });

    test('malformed create in fenced block keeps surrounding text', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final turn = await session.parseTurn(
        'before ```json\n{"version":"v0.9","createSurface": nope}\n``` after',
      );
      // Invalid JSON in fence falls back to plain text in transformer.
      expect(turn.surfaceIds, isEmpty);
      expect(turn.text, contains('before'));
    });

    test('unsupported component type is not renderable, failed=true', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final turn = await session.parseTurn(
        _a2ui(
          surfaceId: 'bad1',
          text: 'Invisible',
          component: 'DefinitelyNotAnAiriComponent',
        ),
      );
      expect(turn.failed, isTrue);
      expect(turn.surfaceIds, isEmpty);
    });

    test('createSurface only (no root) is not renderable', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final turn = await session.parseTurn(
        '```json\n{"version":"v0.9","createSurface":{"surfaceId":"noroot","catalogId":"$_catalogId"}}\n```',
      );
      expect(turn.failed, isTrue);
      expect(turn.surfaceIds, isEmpty);
    });

    test('unknown catalogId with root is not renderable (catalog null)', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final turn = await session.parseTurn(
        _a2ui(
          surfaceId: 'unknowncat',
          text: 'Hi',
          catalogId: 'https://example.invalid/not-real-catalog.json',
        ),
      );
      expect(turn.failed, isTrue);
      expect(turn.surfaceIds, isEmpty);
    });

    test('handleMessage throwing is contained (Object catch, line 67)', () async {
      final session = AiriGenUiSession(controller: _ThrowingController());
      addTearDown(session.dispose);
      final turn = await session.parseTurn(
        _a2ui(surfaceId: 'x', text: 'Hi'),
      );
      // handleMessage threw -> malformed; _isRenderable contextFor threw ->
      // _failed. Either way failed must be true and nothing escapes.
      expect(turn.failed, isTrue);
      expect(turn.surfaceIds, isEmpty);
    });

    test('_isRenderable Object catch sets failed (line 115)', () async {
      final session = AiriGenUiSession(controller: _ThrowingController());
      addTearDown(session.dispose);
      final turn = await session.parseTurn('plain only');
      // attempted=[x] from fake, contextFor throws -> _failed=true.
      expect(turn.failed, isTrue);
      expect(turn.surfaceIds, isEmpty);
    });

    test('catalog-null context is not renderable (line 109)', () async {
      final fake = _FakeController(
        activeIds: <String>['c1'],
        contextsById: <String, SurfaceContext>{
          'c1': _FakeContext(
            surfaceId: 'c1',
            catalog: null,
            definition: ValueNotifier<SurfaceDefinition?>(
              SurfaceDefinition(
                surfaceId: 'c1',
                components: <String, Component>{
                  'root': const Component(
                    id: 'root',
                    type: 'Text',
                    properties: <String, Object?>{'text': 'hi'},
                  ),
                },
              ),
            ),
          ),
        },
      );
      final session = AiriGenUiSession(controller: fake);
      addTearDown(session.dispose);
      final turn = await session.parseTurn('hello');
      expect(turn.failed, isTrue);
      expect(turn.surfaceIds, isEmpty);
    });

    test('definition null is not renderable', () async {
      final fake = _FakeController(
        activeIds: <String>['d1'],
        contextsById: <String, SurfaceContext>{
          'd1': _FakeContext(
            surfaceId: 'd1',
            catalog: airiGenUiCatalog(),
            definition: ValueNotifier<SurfaceDefinition?>(null),
          ),
        },
      );
      final session = AiriGenUiSession(controller: fake);
      addTearDown(session.dispose);
      final turn = await session.parseTurn('hello');
      expect(turn.failed, isTrue);
      expect(turn.surfaceIds, isEmpty);
    });

    test('missing root key is not renderable', () async {
      final fake = _FakeController(
        activeIds: <String>['r1'],
        contextsById: <String, SurfaceContext>{
          'r1': _FakeContext(
            surfaceId: 'r1',
            catalog: airiGenUiCatalog(),
            definition: ValueNotifier<SurfaceDefinition?>(
              SurfaceDefinition(
                surfaceId: 'r1',
                components: <String, Component>{
                  'child': const Component(
                    id: 'child',
                    type: 'Text',
                    properties: <String, Object?>{'text': 'hi'},
                  ),
                },
              ),
            ),
          ),
        },
      );
      final session = AiriGenUiSession(controller: fake);
      addTearDown(session.dispose);
      final turn = await session.parseTurn('hello');
      expect(turn.failed, isTrue);
      expect(turn.surfaceIds, isEmpty);
    });

    test('renderable fake context passes _isRenderable', () async {
      final fake = _FakeController(
        activeIds: <String>['ok1'],
        contextsById: <String, SurfaceContext>{
          'ok1': _FakeContext(
            surfaceId: 'ok1',
            catalog: airiGenUiCatalog(),
            definition: ValueNotifier<SurfaceDefinition?>(
              SurfaceDefinition(
                surfaceId: 'ok1',
                components: <String, Component>{
                  'root': const Component(
                    id: 'root',
                    type: 'Text',
                    properties: <String, Object?>{'text': 'hi'},
                  ),
                },
              ),
            ),
          ),
        },
      );
      final session = AiriGenUiSession(controller: fake);
      addTearDown(session.dispose);
      final turn = await session.parseTurn('hello');
      expect(turn.failed, isFalse);
      expect(turn.surfaceIds, <String>['ok1']);
    });
  });

  group('dedup across turns', () {
    test('second turn updating same surface returns no new ids', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final t1 = await session.parseTurn(_a2ui(surfaceId: 'dup', text: 'One'));
      expect(t1.surfaceIds, <String>['dup']);
      expect(t1.failed, isFalse);
      final t2 = await session.parseTurn(_a2ui(surfaceId: 'dup', text: 'Two'));
      expect(t2.surfaceIds, isEmpty);
      expect(t2.failed, isFalse);
    });

    test('mixed renderable and unrenderable in one turn', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final turn = await session.parseTurn(
        '${_a2ui(surfaceId: 'good', text: 'Good')}'
        '${_a2ui(surfaceId: 'bad', text: 'Bad', component: 'NopeNope')}',
      );
      expect(turn.surfaceIds, <String>['good']);
      // Prod formula: failed only when no attempted surface rendered
      // (attempted.isNotEmpty && surfaces.isEmpty), or _failed/malformed.
      expect(turn.failed, isFalse);
    });
  });

  group('surfaceWidget / surfaceContext / dispose', () {
    test('surfaceWidget default key is genui-<id>', () {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final w = session.surfaceWidget('abc');
      expect(w.key, const ValueKey<String>('genui-abc'));
      expect(w, isA<AiriGenUiSurface>());
      final s = w as AiriGenUiSurface;
      expect(s.surfaceId, 'abc');
      expect(s.session, same(session));
    });

    test('surfaceWidget custom key passes through', () {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final w = session.surfaceWidget('abc', key: const ValueKey<String>('k1'));
      expect(w.key, const ValueKey<String>('k1'));
    });

    test('surfaceContext for created surface is non-null with id', () async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      await session.parseTurn(_a2ui(surfaceId: 'ctx1', text: 'Hi'));
      final ctx = session.surfaceContext('ctx1');
      expect(ctx, isNotNull);
      expect(ctx!.surfaceId, 'ctx1');
    });

    test('surfaceContext throwing controller returns null (line 134 catch)', () async {
      final session = AiriGenUiSession(controller: _ThrowingController());
      addTearDown(session.dispose);
      // _ThrowingController.contextFor throws -> session returns null.
      expect(session.surfaceContext('anything'), isNull);
    });

    test('dispose then empty parseTurn still clean', () async {
      final session = AiriGenUiSession();
      session.dispose();
      final turn = await session.parseTurn('');
      expect(turn.text, '');
      expect(turn.failed, isFalse);
      expect(turn.surfaceIds, isEmpty);
    });
  });

  group('AiriGenUiSurface widget', () {
    testWidgets('valid surface renders Surface with component text', (tester) async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      final turn = await tester.runAsync(
        () => session.parseTurn(_a2ui(surfaceId: 'w1', text: 'WidgetBody')),
      );
      expect(turn!.failed, isFalse);
      expect(turn.surfaceIds, <String>['w1']);
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: session.surfaceWidget('w1'),
        ),
      );
      await tester.pump();
      expect(find.byType(Surface), findsOneWidget);
      expect(find.text('WidgetBody'), findsOneWidget);
      expect(find.text(_fallback), findsNothing);
      expect(tester.takeException(), isNull);
    });

    testWidgets('missing surface (real session) renders empty, no fallback, no throw', (tester) async {
      final session = AiriGenUiSession();
      addTearDown(session.dispose);
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: session.surfaceWidget('does-not-exist'),
        ),
      );
      await tester.pump();
      // Real SurfaceController.contextFor never returns null; Surface widget
      // shrinks on null definition. Pins current behaviour: no fallback text.
      expect(find.text(_fallback), findsNothing);
      expect(tester.takeException(), isNull);
    });

    testWidgets('null surfaceContext shows exact fallback (line 168)',
        (tester) async {
      final session = _ThrowingControllerSession();
      addTearDown(session.dispose);
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: session.surfaceWidget('whatever'),
        ),
      );
      await tester.pump();
      expect(find.text(_fallback), findsOneWidget);
      expect(find.byType(Surface), findsNothing);
      expect(tester.takeException(), isNull);
    });

    testWidgets('throwing surfaceContext shows exact fallback (line 170)',
        (tester) async {
      final session = _ThrowingSession();
      addTearDown(session.dispose);
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: session.surfaceWidget('whatever'),
        ),
      );
      await tester.pump();
      expect(find.text(_fallback), findsOneWidget);
      expect(find.byType(Surface), findsNothing);
      expect(tester.takeException(), isNull);
    });

    testWidgets('failed state is sticky on rebuild (line 165)',
        (tester) async {
      final session = _ThrowingControllerSession();
      addTearDown(session.dispose);
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: AiriGenUiSurface(
            key: const ValueKey<String>('sticky'),
            session: session,
            surfaceId: 'whatever',
          ),
        ),
      );
      await tester.pump();
      expect(find.text(_fallback), findsOneWidget);
      // Rebuild same widget type/key: _failed already true, early return.
      await tester.pumpWidget(
        Directionality(
          textDirection: TextDirection.ltr,
          child: AiriGenUiSurface(
            key: const ValueKey<String>('sticky'),
            session: session,
            surfaceId: 'whatever',
          ),
        ),
      );
      await tester.pump();
      expect(find.text(_fallback), findsOneWidget);
      expect(tester.takeException(), isNull);
    });
  });
}

/// Session whose surfaceContext returns null explicitly; the widget's
/// StateError path (line 168) then fires.
class _ThrowingControllerSession extends AiriGenUiSession {
  _ThrowingControllerSession()
      : super(controller: SurfaceController(catalogs: [airiGenUiCatalog()]));

  @override
  SurfaceContext? surfaceContext(String surfaceId) => null;
}
